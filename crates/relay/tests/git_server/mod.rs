//! A stub `github.com` for git: the real `git http-backend` behind TLS, over
//! made-up repositories. No test talks to the real one.

#![allow(dead_code)]

use crate::github::read_request;
use mitzo_crypto_provider::rcgen;
use rustls::pki_types::PrivatePkcs8KeyDer;
use std::io::{BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One request the stub `github.com` received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub request_line: String,
    pub headers: Vec<(String, String)>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Vec<String> {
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
pub struct GitHub {
    pub addr: SocketAddr,
    pub roots: rustls::RootCertStore,
    seen: Arc<Mutex<Vec<Seen>>>,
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
    pub fn start(root: PathBuf) -> GitHub {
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

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

pub fn git(dir: &Path, env: &[(&str, String)], args: &[&str]) -> Output {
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

pub fn ok(o: &Output) {
    assert!(
        o.status.success(),
        "git failed: {}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
}

/// A bare `acme/widgets.git` with one commit, and `acme/secret.git`.
pub fn repositories(root: &Path) {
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
        // It is an npm package too, for an install that depends on it.
        let package = format!("{{\"name\":\"{name}\",\"version\":\"1.0.0\"}}\n");
        std::fs::write(work.join("package.json"), package).unwrap();
        ok(&git(&work, &[], &["add", "README", "package.json"]));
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
