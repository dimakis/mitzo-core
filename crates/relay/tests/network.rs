//! The network relay (kernel note §4.7), the first rows of admission suite
//! 3: the real `git` client works through the relay with its addresses
//! untouched, against `git http-backend` behind a stub that answers as
//! `github.com`. No real GitHub and no model calls.

mod git_server;
mod github;

use base64::Engine;
use git_server::{GitHub, git, ok, repositories};
use github::auth;
use mitzo_crypto_provider::rcgen;
use mitzo_relay::network::{
    GithubProfile, GrantedRepository, NetworkConfig, NetworkHandle, NetworkRelay,
};
use mitzo_relay::{AccessLog, Credential, CredentialKind, MemoryLog, Outcome, StandIn, Upstream};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const TOKEN: &str = "ghs_relaytestinstallationtokenAAAA";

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
            repositories: vec![GrantedRepository::new("Acme", "Widgets", 1001)],
            credential,
            git: Upstream::at_address("github.com", github.addr, github.roots.clone()).unwrap(),
            api: Upstream::at_address("api.github.com", github.addr, github.roots.clone()).unwrap(),
            redirects: Vec::new(),
        };
        let config = NetworkConfig::new("net-test", stand_in.clone(), Some(profile), None);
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

/// CONNECT to `target`, then speak TLS with SNI `sni`, then send `request`.
fn tunnel(f: &Fixture, target: &str, sni: &str, request: &str) -> String {
    let addr = f.relay.local_addr();
    github::tunnel(addr, &f.stand_in, target, sni, request.as_bytes())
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
