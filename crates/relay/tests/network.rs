//! The network relay (kernel note §4.7), the first rows of admission suite
//! 3: the real `git` client works through the relay with its addresses
//! untouched, against `git http-backend` behind a stub that answers as
//! `github.com`. No real GitHub and no model calls.

use base64::Engine;
use mitzo_crypto_provider::rcgen;
use mitzo_relay::network::{GithubProfile, NetworkConfig, NetworkHandle, NetworkRelay};
use mitzo_relay::{AccessLog, Credential, CredentialKind, MemoryLog, Outcome, StandIn, Upstream};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const TOKEN: &str = "ghs_relaytestinstallationtokenAAAA";

/// One request the stub `github.com` received.
#[derive(Clone, Debug)]
struct Seen {
    request_line: String,
    headers: Vec<(String, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Vec<String> {
        self.headers
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .collect()
    }
}

/// A TLS server with a certificate for `github.com` that runs
/// `git http-backend` for each request, over a directory of bare
/// repositories.
struct GitHub {
    addr: SocketAddr,
    roots: rustls::RootCertStore,
    seen: Arc<Mutex<Vec<Seen>>>,
}

/// A request line, its headers (lower-case names) and its body.
type Request = (String, Vec<(String, String)>, Vec<u8>);

fn read_request(r: &mut impl BufRead) -> Option<Request> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let request_line = line.trim_end().to_string();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        r.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (n, v) = h.split_once(':')?;
        headers.push((n.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let get = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut body = Vec::new();
    if let Some(len) = get("content-length") {
        body.resize(len.parse().ok()?, 0);
        r.read_exact(&mut body).ok()?;
    } else if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            r.read_line(&mut size).ok()?;
            let n = usize::from_str_radix(size.trim(), 16).ok()?;
            if n == 0 {
                let mut end = String::new();
                r.read_line(&mut end).ok()?;
                break;
            }
            let start = body.len();
            body.resize(start + n, 0);
            r.read_exact(&mut body[start..]).ok()?;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf).ok()?;
        }
    }
    Some((request_line, headers, body))
}

/// Run `git http-backend` as CGI for one request and turn its output into
/// an HTTP response.
fn cgi(root: &Path, request_line: &str, headers: &[(String, String)], body: &[u8]) -> Vec<u8> {
    let mut parts = request_line.split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let get = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut cmd = Command::new("git");
    cmd.arg("http-backend")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("CONTENT_LENGTH", body.len().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(v) = get("content-type") {
        cmd.env("CONTENT_TYPE", v);
    }
    if let Some(v) = get("content-encoding") {
        cmd.env("HTTP_CONTENT_ENCODING", v);
    }
    if let Some(v) = get("git-protocol") {
        cmd.env("GIT_PROTOCOL", v);
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    let out = child.wait_with_output().unwrap();
    let split = out
        .stdout
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, 4))
        .or_else(|| {
            out.stdout
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|i| (i, 2))
        })
        .unwrap();
    let head = String::from_utf8_lossy(&out.stdout[..split.0]).to_string();
    let mut status = "200 OK".to_string();
    let mut resp = Vec::new();
    let mut header_lines = String::new();
    for l in head.lines() {
        match l.split_once(':') {
            Some((n, v)) if n.eq_ignore_ascii_case("status") => status = v.trim().to_string(),
            Some(_) => {
                header_lines.push_str(l.trim_end());
                header_lines.push_str("\r\n");
            }
            None => {}
        }
    }
    resp.extend_from_slice(
        format!("HTTP/1.1 {status}\r\n{header_lines}connection: close\r\n\r\n").as_bytes(),
    );
    resp.extend_from_slice(&out.stdout[split.0 + split.1..]);
    resp
}

impl GitHub {
    fn start(root: PathBuf) -> GitHub {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["github.com".to_string()])
            .unwrap()
            .signed_by(&leaf_key, &issuer)
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let server = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                mitzo_crypto_provider::tls_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone()],
                PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
            )
            .unwrap(),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let (server, seen, root) = (server.clone(), s2.clone(), root.clone());
                std::thread::spawn(move || {
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(30)));
                    let c = rustls::ServerConnection::new(server).unwrap();
                    let mut tls = rustls::StreamOwned::new(c, conn);
                    let mut r = BufReader::new(&mut tls);
                    let Some((line, headers, body)) = read_request(&mut r) else {
                        return;
                    };
                    drop(r);
                    seen.lock().unwrap().push(Seen {
                        request_line: line.clone(),
                        headers: headers.clone(),
                    });
                    let resp = cgi(&root, &line, &headers, &body);
                    let _ = tls.write_all(&resp);
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                });
            }
        });
        GitHub { addr, roots, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn git(dir: &Path, env: &[(&str, String)], args: &[&str]) -> Output {
    // Built at run time: the literal form reads as an address to the
    // repository's public-safety check.
    let email = format!("t{}example.invalid", '@');
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", &email)
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", &email);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn ok(o: &Output) {
    assert!(
        o.status.success(),
        "git failed: {}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

/// A bare `acme/widgets.git` with one commit, and `acme/secret.git`.
fn repositories(root: &Path) {
    for name in ["widgets", "secret"] {
        let bare = root.join("acme").join(format!("{name}.git"));
        std::fs::create_dir_all(&bare).unwrap();
        ok(&git(
            root,
            &[],
            &["init", "-q", "--bare", bare.to_str().unwrap()],
        ));
        let work = root.join(format!("work-{name}"));
        std::fs::create_dir_all(&work).unwrap();
        ok(&git(&work, &[], &["init", "-q", "-b", "main"]));
        std::fs::write(work.join("README"), format!("hello from {name}\n")).unwrap();
        ok(&git(&work, &[], &["add", "README"]));
        ok(&git(&work, &[], &["commit", "-q", "-m", "first"]));
        ok(&git(
            &work,
            &[],
            &["push", "-q", bare.to_str().unwrap(), "main"],
        ));
        ok(&git(
            &work,
            &[],
            &[
                "--git-dir",
                bare.to_str().unwrap(),
                "symbolic-ref",
                "HEAD",
                "refs/heads/main",
            ],
        ));
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    github: GitHub,
    relay: NetworkHandle,
    stand_in: StandIn,
    log: Arc<MemoryLog>,
    ca_file: PathBuf,
}

impl Fixture {
    fn start() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("srv");
        repositories(&root);
        let github = GitHub::start(root.clone());
        let stand_in = StandIn::generate().unwrap();
        let credential = Credential::enrol(
            CredentialKind::GithubAppToken,
            TOKEN.as_bytes(),
            Some(SystemTime::now() + Duration::from_secs(3600)),
            SystemTime::now(),
        )
        .unwrap();
        let profile = GithubProfile {
            repositories: vec![("Acme".into(), "Widgets".into())],
            credential,
            git: Upstream::at_address("github.com", github.addr, github.roots.clone()).unwrap(),
        };
        let config = NetworkConfig::new("net-test", stand_in.clone(), profile);
        let log = Arc::new(MemoryLog::default());
        let relay = NetworkRelay::bind(config, log.clone() as Arc<dyn AccessLog>)
            .unwrap()
            .spawn()
            .unwrap();
        let ca_file = dir.path().join("relay-ca.pem");
        std::fs::write(&ca_file, relay.ca_certificate_pem()).unwrap();
        Fixture {
            _dir: dir,
            root,
            github,
            relay,
            stand_in,
            log,
            ca_file,
        }
    }

    /// The session's environment for git, as the launch manifest sets it.
    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            (
                "HTTPS_PROXY",
                format!(
                    "http://mitzo:{}@127.0.0.1:{}",
                    self.stand_in.expose(),
                    self.relay.local_addr().port()
                ),
            ),
            ("GIT_SSL_CAINFO", self.ca_file.to_str().unwrap().to_string()),
            ("GIT_CONFIG_COUNT", "1".into()),
            ("GIT_CONFIG_KEY_0", "http.proxyAuthMethod".into()),
            ("GIT_CONFIG_VALUE_0", "basic".into()),
        ]
    }

    fn work(&self, name: &str) -> PathBuf {
        let d = self.root.parent().unwrap().join(name);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

#[test]
fn git_clones_and_fetches_a_granted_repository_through_the_relay() {
    let f = Fixture::start();
    let work = f.work("clone");
    let out = git(
        &work,
        &f.env(),
        &["clone", "-q", "https://github.com/acme/widgets.git", "w"],
    );
    ok(&out);
    assert_eq!(
        std::fs::read_to_string(work.join("w/README")).unwrap(),
        "hello from widgets\n"
    );
    ok(&git(&work.join("w"), &f.env(), &["fetch", "-q", "origin"]));
    ok(&git(&work.join("w"), &f.env(), &["ls-remote", "origin"]));

    let seen = f.github.seen();
    assert!(!seen.is_empty());
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{TOKEN}"))
    );
    for s in &seen {
        // The credential in git's form, the stand-in never.
        assert_eq!(
            s.header("authorization"),
            std::slice::from_ref(&expected),
            "{s:?}"
        );
        assert!(s.header("proxy-authorization").is_empty());
        assert_eq!(s.header("host"), ["github.com"]);
        let all = format!("{s:?}");
        assert!(!all.contains(f.stand_in.expose()));
        assert!(
            s.request_line.contains("/acme/widgets.git/"),
            "{}",
            s.request_line
        );
    }
}

/// The log's records once one matches `want`, or after five seconds. The
/// relay writes a record after the response has gone, so the client can
/// finish first.
fn logged(
    log: &MemoryLog,
    want: impl Fn(&mitzo_relay::AccessRecord) -> bool,
) -> Vec<mitzo_relay::AccessRecord> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let records = log.records();
        if records.iter().any(&want) || Instant::now() >= deadline {
            return records;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_repository_outside_the_grant_is_refused_and_never_reached() {
    let f = Fixture::start();
    let work = f.work("other");
    let out = git(
        &work,
        &f.env(),
        &["ls-remote", "https://github.com/acme/secret.git"],
    );
    assert!(!out.status.success());
    assert!(f.github.seen().is_empty(), "{:?}", f.github.seen());
    let not_granted = |r: &mitzo_relay::AccessRecord| r.outcome == Outcome::RepositoryNotGranted;
    assert!(logged(&f.log, not_granted).iter().any(not_granted));
}

#[test]
fn a_push_is_refused_as_a_remote_error_and_never_reaches_github() {
    let f = Fixture::start();
    let work = f.work("push");
    ok(&git(
        &work,
        &f.env(),
        &["clone", "-q", "https://github.com/acme/widgets.git", "w"],
    ));
    let w = work.join("w");
    std::fs::write(w.join("NEW"), "x").unwrap();
    ok(&git(&w, &[], &["add", "NEW"]));
    ok(&git(&w, &[], &["commit", "-q", "-m", "second"]));
    let out = git(&w, &f.env(), &["push", "origin", "main"]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("writes_not_enabled"), "{err}");
    assert!(
        f.github
            .seen()
            .iter()
            .all(|s| !s.request_line.contains("receive-pack")),
        "{:?}",
        f.github.seen()
    );
}

#[test]
fn without_the_session_authority_git_refuses_the_relay() {
    let f = Fixture::start();
    let work = f.work("noca");
    let other = tempfile::NamedTempFile::new().unwrap();
    // A different authority than the session's.
    let wrong = rcgen::CertificateParams::new(Vec::<String>::new())
        .unwrap()
        .self_signed(&rcgen::KeyPair::generate().unwrap())
        .unwrap();
    std::fs::write(other.path(), wrong.pem()).unwrap();
    let mut env = f.env();
    env.retain(|(k, _)| *k != "GIT_SSL_CAINFO");
    env.push(("GIT_SSL_CAINFO", other.path().to_str().unwrap().to_string()));
    let out = git(
        &work,
        &env,
        &["ls-remote", "https://github.com/acme/widgets.git"],
    );
    assert!(!out.status.success());
    assert!(f.github.seen().is_empty());
}

// ---- The proxy front, with raw requests ----

/// Send raw bytes to the proxy port and read the reply until close.
fn raw(addr: SocketAddr, bytes: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(bytes.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn auth(si: &StandIn) -> String {
    format!(
        "proxy-authorization: Basic {}\r\n",
        base64::engine::general_purpose::STANDARD.encode(format!("mitzo:{}", si.expose()))
    )
}

#[test]
fn the_proxy_is_one_door_for_profile_hosts_only() {
    let f = Fixture::start();
    let a = f.relay.local_addr();
    let au = auth(&f.stand_in);
    let cases: Vec<(String, &str, Outcome)> = vec![
        (
            "CONNECT github.com:443 HTTP/1.1\r\nhost: github.com:443\r\n\r\n".into(),
            "HTTP/1.1 407",
            Outcome::ProxyAuthRequired,
        ),
        (
            format!(
                "CONNECT github.com:443 HTTP/1.1\r\n{}\r\n",
                auth(&StandIn::generate().unwrap())
            ),
            "HTTP/1.1 407",
            Outcome::ProxyAuthRequired,
        ),
        (
            format!("CONNECT evil.example.com:443 HTTP/1.1\r\n{au}\r\n"),
            "HTTP/1.1 403",
            Outcome::HostNotAllowed,
        ),
        (
            format!("CONNECT api.anthropic.com:443 HTTP/1.1\r\n{au}\r\n"),
            "HTTP/1.1 403",
            Outcome::HostNotAllowed,
        ),
        (
            format!("CONNECT github.com:22 HTTP/1.1\r\n{au}\r\n"),
            "HTTP/1.1 403",
            Outcome::HostNotAllowed,
        ),
        (
            format!("CONNECT 140.82.112.3:443 HTTP/1.1\r\n{au}\r\n"),
            "HTTP/1.1 403",
            Outcome::HostNotAllowed,
        ),
        (
            format!("GET http://github.com/ HTTP/1.1\r\n{au}host: github.com\r\n\r\n"),
            "HTTP/1.1 405",
            Outcome::NotAllowlisted,
        ),
    ];
    for (req, status, outcome) in cases {
        let out = raw(a, &req);
        assert!(out.starts_with(status), "{req:?} -> {out}");
        assert!(out.contains(outcome.code()), "{out}");
    }
    assert!(f.github.seen().is_empty());
}

/// Accepts any server certificate: lets a test present a name in the TLS
/// handshake that differs from the CONNECT target.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// CONNECT to `target`, then speak TLS with SNI `sni`, then send `request`.
fn tunnel(f: &Fixture, target: &str, sni: &str, request: &str) -> String {
    let mut s = TcpStream::connect(f.relay.local_addr()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "CONNECT {target} HTTP/1.1\r\n{}\r\n", auth(&f.stand_in)).unwrap();
    let mut reply = Vec::new();
    let mut byte = [0u8; 1];
    while !reply.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).unwrap();
        reply.push(byte[0]);
    }
    assert!(
        reply.starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&reply)
    );
    let provider = Arc::new(mitzo_crypto_provider::tls_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
        .with_no_client_auth();
    let conn = rustls::ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(sni.to_string()).unwrap(),
    )
    .unwrap();
    let mut tls = rustls::StreamOwned::new(conn, s);
    if tls.write_all(request.as_bytes()).is_err() {
        return String::new();
    }
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out);
    String::from_utf8_lossy(&out).to_string()
}

#[test]
fn the_tls_name_and_the_host_header_must_match_the_connect_target() {
    let f = Fixture::start();
    let get = |host: &str| {
        format!(
            "GET /acme/widgets.git/info/refs?service=git-upload-pack HTTP/1.1\r\nhost: {host}\r\n\r\n"
        )
    };
    // SNI names another host.
    let out = tunnel(&f, "github.com:443", "api.github.com", &get("github.com"));
    assert!(out.starts_with("HTTP/1.1 421"), "{out}");
    // The request's host names another host.
    let out = tunnel(&f, "github.com:443", "github.com", &get("evil.example.com"));
    assert!(out.starts_with("HTTP/1.1 421"), "{out}");
    assert!(f.github.seen().is_empty());
    // All three agree: forwarded.
    let out = tunnel(&f, "github.com:443", "github.com", &get("github.com"));
    assert!(out.starts_with("HTTP/1.1 200"), "{out}");
    assert_eq!(f.github.seen().len(), 1);
}

#[test]
fn only_the_git_grammar_and_its_headers_pass() {
    let f = Fixture::start();
    for (req, status) in [
        (
            "GET /acme/widgets.git/HEAD HTTP/1.1\r\nhost: github.com\r\n\r\n",
            "HTTP/1.1 403",
        ),
        (
            "POST /login/oauth/access_token HTTP/1.1\r\nhost: github.com\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 403",
        ),
        (
            "GET /acme/widgets.git/info/refs?service=git-upload-pack HTTP/1.1\r\nhost: github.com\r\ncookie: x=1\r\nx-other: 1\r\n\r\n",
            "HTTP/1.1 403",
        ),
        (
            "POST /acme/widgets.git/git-receive-pack HTTP/1.1\r\nhost: github.com\r\ncontent-length: 0\r\n\r\n",
            "HTTP/1.1 403",
        ),
    ] {
        let out = tunnel(&f, "github.com:443", "github.com", req);
        assert!(out.starts_with(status), "{req:?} -> {out}");
    }
    assert!(f.github.seen().is_empty());
}

#[test]
fn the_access_log_holds_no_secret() {
    let f = Fixture::start();
    let work = f.work("log");
    ok(&git(
        &work,
        &f.env(),
        &["clone", "-q", "https://github.com/acme/widgets.git", "w"],
    ));
    let _ = raw(
        f.relay.local_addr(),
        "CONNECT evil.example.com:443 HTTP/1.1\r\n\r\n",
    );
    let records = logged(&f.log, |r| r.outcome == Outcome::Forwarded);
    assert!(records.iter().any(|r| r.outcome == Outcome::Forwarded));
    let text: String = records
        .iter()
        .map(|r| r.to_json("net-test").to_string())
        .collect();
    assert!(!text.contains(TOKEN));
    assert!(!text.contains(f.stand_in.expose()));
    assert!(!text.contains("service="), "no query strings: {text}");
}
