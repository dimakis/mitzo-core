//! The npm profile (kernel note §4.7.6) against what `npm` 11.21 was recorded
//! sending.
//!
//! `tests/npm_capture.rs` recorded every request in
//! `tests/fixtures/npm-11.21.json`. These tests replay them through the relay
//! to a stub registry, and check that:
//!
//! - **complete**: each recorded request is forwarded, with only the listed
//!   headers and no credential;
//! - **tight**: every route of the profile was recorded;
//! - nothing else passes, and what is refused never reaches the registry.
//!
//! No real registry and no `npm`.

mod git_server;
mod github;
mod npm;

use github::{Answer, REPOSITORY_ID, Seen, Stub, auth, tunnel};
use mitzo_relay::network::{
    GithubProfile, GrantedRepository, NetworkConfig, NetworkHandle, NetworkRelay, NpmProfile,
    npm as profile,
};
use mitzo_relay::{
    AccessLog, AccessRecord, Credential, CredentialKind, MemoryLog, Outcome, StandIn, Upstream,
};
use npm::{AUDIT, REGISTRY, Registry, TOKEN};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const FIXTURE: &str = include_str!("fixtures/npm-11.21.json");
const OK: &str = "HTTP/1.1 200 ";
/// What npm asks for a document with, when it installs.
const ACCEPT: &str = "accept: application/json\r\n";

fn npm_at(stub: &Stub) -> NpmProfile {
    NpmProfile {
        registry: Upstream::at_address(REGISTRY, stub.addr, stub.roots.clone()).unwrap(),
    }
}

fn github_at(stub: &Stub) -> GithubProfile {
    let at = |host: &str| Upstream::at_address(host, stub.addr, stub.roots.clone()).unwrap();
    GithubProfile {
        repositories: vec![GrantedRepository::new("acme", "widgets", REPOSITORY_ID)],
        credential: Credential::enrol(
            CredentialKind::GithubAppToken,
            TOKEN.as_bytes(),
            Some(SystemTime::now() + Duration::from_secs(3600)),
            SystemTime::now(),
        )
        .unwrap(),
        git: at("github.com"),
        api: at(github::API),
        redirects: Vec::new(),
    }
}

struct Relay {
    handle: NetworkHandle,
    stand_in: StandIn,
    log: Arc<MemoryLog>,
    stub: Stub,
}

impl Relay {
    /// A relay with the npm profile only, before a stub registry.
    fn with(answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> Relay {
        let stub = Stub::upstream(&[REGISTRY], answer);
        let npm = Some(npm_at(&stub));
        Self::before(stub, None, npm)
    }

    fn usual() -> Relay {
        let registry = Registry::usual();
        Self::with(move |s| registry.answer(s))
    }

    fn before(stub: Stub, github: Option<GithubProfile>, npm: Option<NpmProfile>) -> Relay {
        let stand_in = StandIn::generate().unwrap();
        let log = Arc::new(MemoryLog::default());
        let config = NetworkConfig::new("npm-test", stand_in.clone(), github, npm);
        let handle = NetworkRelay::bind(config, log.clone() as Arc<dyn AccessLog>)
            .unwrap()
            .spawn()
            .unwrap();
        Relay {
            handle,
            stand_in,
            log,
            stub,
        }
    }

    /// Send one request to the registry through the relay. `headers` are
    /// whole lines.
    fn send(&self, method: &str, target: &str, headers: &str, body: &[u8]) -> String {
        let mut request = format!("{method} {target} HTTP/1.1\r\nhost: {REGISTRY}\r\n{headers}");
        if method != "GET" {
            request.push_str(&format!("content-length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        let mut request = request.into_bytes();
        request.extend_from_slice(body);
        let target = format!("{REGISTRY}:443");
        let addr = self.handle.local_addr();
        tunnel(addr, &self.stand_in, &target, REGISTRY, &request)
    }

    /// Ask for a tunnel to `target`, and give the answer.
    fn connect(&self, target: &str) -> String {
        let mut s = TcpStream::connect(self.handle.local_addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let auth = auth(&self.stand_in);
        write!(s, "CONNECT {target} HTTP/1.1\r\n{auth}\r\n").unwrap();
        let mut answer = [0u8; 512];
        let n = s.read(&mut answer).unwrap();
        String::from_utf8_lossy(&answer[..n]).to_string()
    }

    /// The last of `count` records. A record is written after its response
    /// has gone, so this waits for it.
    fn last_of(&self, count: usize) -> AccessRecord {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let records = self.log.records();
            if records.len() >= count {
                assert_eq!(records.len(), count, "{records:?}");
                return records.last().unwrap().clone();
            }
            assert!(Instant::now() < deadline, "{records:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn gzip(text: &str) -> Vec<u8> {
    let mut gzip = Command::new("gzip")
        .arg("-c")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    gzip.stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let out = gzip.wait_with_output().unwrap();
    assert!(out.status.success());
    out.stdout
}

#[test]
fn every_recorded_request_passes_and_every_route_was_recorded() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let version = fixture["npm_version"].as_str().unwrap();
    assert!(version.starts_with("11.21."), "{version}");
    let names: Vec<&str> = fixture["header_names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    let relay = Relay::usual();
    let mut labels = BTreeSet::new();
    for (i, r) in fixture["requests"].as_array().unwrap().iter().enumerate() {
        let (method, target) = (r["method"].as_str().unwrap(), r["target"].as_str().unwrap());
        let body = match &r["body"] {
            Value::Null => Vec::new(),
            body => gzip(&body.to_string()),
        };
        // Every header npm sends: those with a recorded value, and the rest
        // with a made-up one.
        let values = r["headers"].as_object().unwrap();
        let mut headers = String::new();
        for name in &names {
            match *name {
                "host" | "connection" | "content-length" | "transfer-encoding" => {}
                "if-none-match" if r["if_current"] == false => {}
                "if-none-match" => headers.push_str("if-none-match: \"another\"\r\n"),
                "accept" | "content-encoding" | "content-type" => {
                    if let Some(v) = values.get(*name) {
                        headers.push_str(&format!("{name}: {}\r\n", v.as_str().unwrap()));
                    }
                }
                other => headers.push_str(&format!("{other}: made-up\r\n")),
            }
        }
        relay.stub.clear();
        let out = relay.send(method, target, &headers, &body);
        assert!(out.starts_with(OK), "{method} {target}: {out}");
        let rec = relay.last_of(i + 1);
        assert_eq!(rec.outcome, Outcome::Forwarded, "{rec:?}");
        labels.insert(rec.path);

        let seen = relay.stub.seen();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert_eq!(
            (seen[0].method.as_str(), seen[0].host()),
            (method, REGISTRY)
        );
        assert_eq!(seen[0].target, target);
        assert_eq!(seen[0].body, body);
        for (n, _) in &seen[0].headers {
            let own = ["host", "connection", "content-length"].contains(&n.as_str());
            assert!(own || profile::NPM_HEADERS.contains(&n.as_str()), "{n}");
        }
        for (n, v) in values {
            assert_eq!(seen[0].header(n), [v.as_str().unwrap()]);
        }
    }
    assert_eq!(labels, profile::profile_labels().into_iter().collect());
}

#[test]
fn what_the_grammar_does_not_list_never_reaches_the_registry() {
    let relay = Relay::usual();
    let json = "content-type: application/json\r\n";
    let gz = "content-encoding: gzip\r\n";
    let short = profile::DOCUMENT_ACCEPTS[0];
    let cases: Vec<(&str, &str, String, &str, Outcome)> = vec![
        // Writes, and what npm reads before one.
        (
            "PUT",
            "/plain",
            json.into(),
            "HTTP/1.1 403 ",
            Outcome::NotAllowlisted,
        ),
        (
            "GET",
            "/plain?write=true",
            ACCEPT.into(),
            "HTTP/1.1 403 ",
            Outcome::NotAllowlisted,
        ),
        (
            "GET",
            "/-/whoami",
            ACCEPT.into(),
            "HTTP/1.1 403 ",
            Outcome::NotAllowlisted,
        ),
        // A document is asked for in one of the two ways npm does.
        (
            "GET",
            "/plain",
            String::new(),
            "HTTP/1.1 403 ",
            Outcome::HeaderNotAllowed,
        ),
        (
            "GET",
            "/plain",
            "accept: text/html\r\n".into(),
            "HTTP/1.1 403 ",
            Outcome::HeaderNotAllowed,
        ),
        (
            "GET",
            "/plain",
            format!("{ACCEPT}accept: {short}\r\n"),
            "HTTP/1.1 403 ",
            Outcome::HeaderNotAllowed,
        ),
        // A read has no body.
        (
            "GET",
            "/plain",
            format!("{ACCEPT}content-length: 1\r\n"),
            "HTTP/1.1 413 ",
            Outcome::RequestTooLarge,
        ),
        // An audit is compressed JSON, and has a limit.
        (
            "POST",
            AUDIT,
            json.into(),
            "HTTP/1.1 400 ",
            Outcome::BadRequest,
        ),
        (
            "POST",
            AUDIT,
            format!("{json}content-encoding: br\r\n"),
            "HTTP/1.1 400 ",
            Outcome::BadRequest,
        ),
        (
            "POST",
            AUDIT,
            format!("{gz}content-type: text/plain\r\n"),
            "HTTP/1.1 400 ",
            Outcome::BadRequest,
        ),
    ];
    let count = cases.len();
    for (i, (method, target, headers, status, outcome)) in cases.into_iter().enumerate() {
        let out = relay.send(method, target, &headers, b"");
        assert!(out.starts_with(status), "{method} {target}: {out}");
        // In the registry's shape, so that npm prints it.
        let body = out.split_once("\r\n\r\n").unwrap().1;
        let said: Value = serde_json::from_str(body).unwrap();
        let want = format!("mitzo-relay refused the request: {}", outcome.code());
        assert_eq!(said["error"], want);
        assert_eq!(relay.last_of(i + 1).outcome, outcome);
    }

    let too_long = profile::MAX_AUDIT_BODY + 1;
    let request = format!(
        "POST {AUDIT} HTTP/1.1\r\nhost: {REGISTRY}\r\n{json}{gz}content-length: {too_long}\r\n\r\n"
    );
    let out = tunnel(
        relay.handle.local_addr(),
        &relay.stand_in,
        &format!("{REGISTRY}:443"),
        REGISTRY,
        request.as_bytes(),
    );
    assert!(out.starts_with("HTTP/1.1 413 "), "{out}");
    relay.last_of(count + 1);
    assert!(relay.stub.seen().is_empty(), "{:?}", relay.stub.seen());
}

#[test]
fn a_token_is_dropped_the_drop_is_logged_and_the_request_passes() {
    let relay = Relay::usual();
    let token = "made-up-token-of-a-project";
    let headers = format!("{ACCEPT}authorization: Bearer {token}\r\n");
    let out = relay.send("GET", "/plain", &headers, b"");
    assert!(out.starts_with(OK), "{out}");
    let rec = relay.last_of(1);
    assert!(rec.authorization_dropped);
    let line = rec.to_json("npm-test");
    assert_eq!(line["authorization_dropped"], true);
    assert!(!line.to_string().contains(token));
    assert!(!format!("{:?}", relay.stub.seen()).contains(token));
    assert_eq!(relay.stub.seen().len(), 1);

    relay.send("GET", "/plain", ACCEPT, b"");
    let rec = relay.last_of(2);
    assert!(!rec.authorization_dropped);
    assert!(
        rec.to_json("npm-test")
            .get("authorization_dropped")
            .is_none()
    );
}

#[test]
fn no_redirect_is_followed_and_not_modified_is_an_answer() {
    let relay = Relay::with(|s| match s.target.as_str() {
        "/current" => Answer {
            status: 304,
            headers: Vec::new(),
            body: Vec::new(),
        },
        _ => Answer::redirect(302, "https://registry.npmjs.org/plain"),
    });
    let out = relay.send("GET", "/moved", ACCEPT, b"");
    assert!(out.starts_with("HTTP/1.1 502 "), "{out}");
    assert!(!out.to_lowercase().contains("location:"), "{out}");
    let rec = relay.last_of(1);
    assert_eq!(rec.outcome, Outcome::UpstreamRedirectRefused);
    assert_eq!(rec.upstream_status, Some(302));

    let asked = format!("{ACCEPT}if-none-match: \"x\"\r\n");
    let out = relay.send("GET", "/current", &asked, b"");
    assert!(out.starts_with("HTTP/1.1 304 "), "{out}");
    assert_eq!(relay.last_of(2).outcome, Outcome::Forwarded);

    // Nobody asked whether it was current, so it is no answer.
    let out = relay.send("GET", "/current", ACCEPT, b"");
    assert!(out.starts_with("HTTP/1.1 502 "), "{out}");
    relay.last_of(3);
    assert_eq!(relay.stub.seen().len(), 3, "nothing was followed");
}

#[test]
fn a_profile_serves_its_own_hosts_only() {
    let npm_only = Relay::usual();
    let stub = Stub::upstream(&["github.com", github::API], github::github);
    let github = Some(github_at(&stub));
    let github_only = Relay::before(stub, github, None);
    let established = "HTTP/1.1 200 Connection Established";
    for (relay, served, others) in [
        (
            &npm_only,
            &[REGISTRY][..],
            &["github.com", github::API, "www.npmjs.com", "npmjs.org"][..],
        ),
        (
            &github_only,
            &["github.com", github::API],
            &[REGISTRY, "codeload.github.com"],
        ),
    ] {
        for host in served {
            let out = relay.connect(&format!("{host}:443"));
            assert!(out.starts_with(established), "{host}: {out}");
        }
        for host in others {
            let out = relay.connect(&format!("{host}:443"));
            assert!(out.starts_with("HTTP/1.1 403 "), "{host}: {out}");
            assert!(out.contains("host_not_allowed"), "{host}: {out}");
        }
    }
    let out = npm_only.connect(&format!("{REGISTRY}:80"));
    assert!(out.starts_with("HTTP/1.1 403 "), "{out}");
}

#[test]
fn the_names_agree_and_the_registry_proves_its_own() {
    let stub = Stub::upstream(&[REGISTRY, "github.com", github::API], |_| {
        Answer::json(json!({}))
    });
    let (github, npm) = (github_at(&stub), npm_at(&stub));
    let relay = Relay::before(stub, Some(github), Some(npm));
    let ask = |target: &str, sni: &str, host: &str| {
        let request = format!("GET /plain HTTP/1.1\r\nhost: {host}\r\n{ACCEPT}\r\n");
        let addr = relay.handle.local_addr();
        tunnel(addr, &relay.stand_in, target, sni, request.as_bytes())
    };
    let door = format!("{REGISTRY}:443");
    assert!(ask(&door, REGISTRY, REGISTRY).starts_with(OK));
    for (target, sni, host) in [
        (door.as_str(), "github.com", REGISTRY),
        (door.as_str(), REGISTRY, "github.com"),
        ("github.com:443", REGISTRY, REGISTRY),
        ("github.com:443", "github.com", REGISTRY),
    ] {
        let out = ask(target, sni, host);
        assert!(out.starts_with("HTTP/1.1 421 "), "{target} {sni}: {out}");
    }
    assert_eq!(relay.stub.seen().len(), 1);

    // A server whose certificate names another host is not the registry.
    let stub = Stub::upstream(&["github.com"], |_| Answer::json(json!({})));
    let npm = Some(npm_at(&stub));
    let relay = Relay::before(stub, None, npm);
    let out = relay.send("GET", "/plain", ACCEPT, b"");
    assert!(out.starts_with("HTTP/1.1 502 "), "{out}");
    assert!(relay.stub.seen().is_empty());
}

#[test]
fn a_relay_needs_a_profile_and_the_registry_itself() {
    let stub = Stub::upstream(&[REGISTRY], |_| Answer::json(json!({})));
    let bind = |npm: Option<NpmProfile>| {
        let config = NetworkConfig::new("npm-test", StandIn::generate().unwrap(), None, npm);
        NetworkRelay::bind(config, Arc::new(MemoryLog::default()))
            .map(drop)
            .map_err(|e| e.to_string())
    };
    assert_eq!(bind(None), Err("no_network_profile".into()));
    assert_eq!(bind(Some(npm_at(&stub))), Ok(()));
    let other = Upstream::at_address("npm.example.invalid", stub.addr, stub.roots.clone());
    let other = NpmProfile {
        registry: other.unwrap(),
    };
    assert_eq!(bind(Some(other)), Err("upstream_not_npm".into()));
    assert!(NpmProfile::public().is_ok());
}
