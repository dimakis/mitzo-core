//! Capture what `npm` sends for `npm install`, `npm ci` and `npm audit`, and
//! prove the npm profile with the real client.
//!
//! Phase 1 points `npm` at a recording proxy with no relay, and checks that
//! it sends what `tests/fixtures/npm-11.21.json` holds. Phase 2 runs the same
//! commands through the relay: each must do what it did in phase 1, and the
//! relay must forward every request. `tests/npm_profile.rs` checks the
//! profile against the fixture.
//!
//! It uses the `npm` it finds, and compares whatever its version is: CI's
//! machines choose theirs, and an `npm` that sends something else must fail
//! here, not pass unseen. Then see what changed, decide whether the profile
//! takes it, and record again:
//!
//! ```text
//! MITZO_RELAY_CAPTURE_OUT=/some/dir \
//!   cargo test -p mitzo-relay --test npm_capture -- --nocapture
//! ```
//!
//! No real registry and no credential: the packages are made up, and nothing
//! recorded depends on the machine it was recorded on.

mod git_server;
mod github;
mod npm;

use github::{Seen, Stub};
use mitzo_relay::Outcome;
use npm::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::process::{Command, Stdio};

const FIXTURE: &str = include_str!("fixtures/npm-11.21.json");

/// The headers whose values the profile reads, or that say what was asked.
const VALUED: &[&str] = &["accept", "content-encoding", "content-type"];

/// A registry where one package has a known vulnerability, so that `npm
/// audit` asks for its document too.
fn registry() -> Registry {
    let mut r = Registry::usual();
    r.advisories.insert(
        "plain".into(),
        json!([{
            "id": 1,
            "url": "https://example.invalid/advisory",
            "title": "A made-up weakness",
            "severity": "low",
            "vulnerable_versions": "<=1.1.0",
            "cwe": [],
            "cvss": { "score": 0, "vectorString": null },
        }]),
    );
    r
}

/// Run each command, and give what came of each.
fn run(s: &Session, env: &[(&str, String)]) -> Vec<(Option<i32>, Value)> {
    let package = project(json!({ "@acme/scoped": "^2.0.0", "scripted": "1.0.0" }));
    let mut outcomes = Vec::new();
    let mut npm = |args: &[&str], code: i32| {
        let o = s.run("npm", args, env);
        assert_eq!(o.status.code(), Some(code), "{args:?}: {}", s.said(&o));
        let installed = ["@acme/scoped", "plain", "scripted"].map(|p| s.installed(p));
        outcomes.push((
            o.status.code(),
            json!([installed, s.read("witness"), s.read("package-lock.json")]),
        ));
    };
    s.fresh(&[("package.json", &package)]);
    npm(&["install"], 0);
    let lock = s.read("package-lock.json").unwrap();
    s.empty_cache();
    s.fresh(&[("package.json", &package), ("package-lock.json", &lock)]);
    npm(&["ci"], 0);
    // It exits 1 because it finds the vulnerability.
    npm(&["audit"], 1);
    // Now npm has the documents, and asks whether they are still current.
    s.empty_cache();
    s.fresh(&[("package.json", &package)]);
    npm(&["install"], 0);
    s.fresh(&[("package.json", &package)]);
    npm(&["install"], 0);
    s.empty_cache();
    outcomes
}

fn gunzip(body: &[u8]) -> String {
    let mut gzip = Command::new("gzip")
        .arg("-dc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    gzip.stdin.take().unwrap().write_all(body).unwrap();
    let mut out = String::new();
    gzip.stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    assert!(gzip.wait().unwrap().success());
    out
}

fn recorded(s: &Seen) -> Value {
    let values: BTreeMap<&str, &str> = s
        .headers
        .iter()
        .filter(|(n, _)| VALUED.contains(&n.as_str()))
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    let body: Value = match s.body.is_empty() {
        true => Value::Null,
        false => serde_json::from_str(&gunzip(&s.body)).unwrap(),
    };
    json!({
        "method": s.method,
        "target": s.target,
        "headers": values,
        "if_current": !s.header("if-none-match").is_empty(),
        "body": body,
    })
}

#[test]
fn capture_and_prove_the_npm_profile() {
    if !npm_is_here() {
        return;
    }
    // One registry for both phases: a tarball made again has another hash.
    let answers = registry();
    let s = Session::start(answers.clone());

    // Phase 1: no relay.
    let stub = Stub::proxy(&[REGISTRY], move |r| answers.answer(r));
    let ca = s.root.join("stub-ca.pem");
    std::fs::write(&ca, &stub.ca_pem).unwrap();
    let proxy = format!("http://{}", stub.addr);
    let before = run(
        &s,
        &[
            ("HTTPS_PROXY", proxy.clone()),
            ("npm_config_https_proxy", proxy),
            ("NODE_EXTRA_CA_CERTS", text(&ca)),
        ],
    );
    assert!(s.log.records().is_empty(), "the relay was not used");
    let seen = stub.seen();
    let names: BTreeSet<&str> = seen
        .iter()
        .flat_map(|r| r.headers.iter().map(|(n, _)| n.as_str()))
        .collect();
    assert!(!names.contains("authorization"));
    let requests: BTreeMap<String, Value> = seen
        .iter()
        .map(recorded)
        .map(|r| (r.to_string(), r))
        .collect();
    let version = npm_version();
    let report = json!({
        "about": "What npm 11.21 sent to a stub registry for npm install, npm ci and npm audit, recorded by tests/npm_capture.rs (phase 1). The packages are made up; an audit's body is shown uncompressed. Re-record with that test when the profile changes.",
        "npm_version": version,
        "header_names": names,
        "requests": requests.values().collect::<Vec<_>>(),
    });
    let report_text = serde_json::to_string_pretty(&report).unwrap() + "\n";
    if let Ok(out) = std::env::var("MITZO_RELAY_CAPTURE_OUT") {
        std::fs::write(
            std::path::Path::new(&out).join("npm-11.21.json"),
            &report_text,
        )
        .unwrap();
    }
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for part in ["header_names", "requests"] {
        assert_eq!(
            report[part], fixture[part],
            "npm {version} does not send what the fixture holds. It sent:\n{report_text}"
        );
    }
    announce(&format!("npm {version} sent what the fixture holds"));

    // Phase 2: through the relay, with the session's settings.
    assert_eq!(run(&s, &[]), before);
    let records = s.logged(|_| true);
    assert!(!records.is_empty());
    for r in records {
        assert_eq!(r.outcome, Outcome::Forwarded, "{r:?}");
    }
    let statuses: BTreeSet<u16> = s.log.records().iter().map(|r| r.status).collect();
    assert_eq!(statuses, BTreeSet::from([200, 304]));
}
