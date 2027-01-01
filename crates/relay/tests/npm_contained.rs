//! The real `npm` through the npm profile (kernel note §4.7.6), under a
//! session's Seatbelt profile: the relay is its only way out, and an install
//! script is held as any command of the session is (invariants NI1 and NI12).
//!
//! An agent's own sandbox refuses a nested one, so this prints SKIP there.
//! Under CI it must run.
#![cfg(target_os = "macos")]

mod git_server;
mod github;
mod npm;

use mitzo_containment::macos::self_is_sandboxed;
use mitzo_containment::markers::MarkerStore;
use mitzo_containment::profile::AgentProfile;
use mitzo_containment::session::SessionId;
use npm::*;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where a program really is, and the directory it is installed under.
fn installed_under(program: &str, args: &[&str]) -> (PathBuf, PathBuf) {
    let o = Command::new(program).args(args).output().unwrap();
    assert!(o.status.success(), "{program} {args:?}: {o:?}");
    let found = String::from_utf8(o.stdout).unwrap();
    let real = std::fs::canonicalize(found.trim()).unwrap();
    let homebrew = Path::new("/opt/homebrew");
    let prefix = if real.starts_with(homebrew) {
        // Its libraries are in other packages of the same installation.
        homebrew
    } else {
        real.parent().and_then(Path::parent).unwrap()
    };
    (real.clone(), prefix.to_path_buf())
}

/// The configuration of the TLS library macOS gives to `git` and `curl`. They
/// end at their first TLS connection if they may not read it, and no variable
/// names another. It is a file of macOS itself.
const TLS_CONFIG: &str = "/private/etc/ssl/openssl.cnf";

/// A session whose programs run under the version 1 agent profile, with the
/// relay's port as the only one it may connect to.
fn contained(registry: Registry) -> Option<Session> {
    if !npm_is_here() {
        return None;
    }
    if !matches!(self_is_sandboxed(), Ok(false)) {
        assert!(std::env::var_os("CI").is_none(), "CI cannot be contained");
        announce("SKIP: a sandboxed process cannot apply a Seatbelt profile");
        return None;
    }
    let mut s = Session::start(registry);
    let (node, node_prefix) = installed_under("node", &["-p", "process.execPath"]);
    let (npm, npm_prefix) = installed_under("sh", &["-c", "command -v npm"]);
    // `/usr/bin/git` only finds the real one, which a session cannot.
    let (git, git_prefix) = installed_under("sh", &["-c", "command -v git"]);
    let (git, git_prefix) = match git.starts_with("/usr") {
        true => installed_under("xcrun", &["--find", "git"]),
        false => (git, git_prefix),
    };
    // `npm` is a link to a script, so the directory it was found in counts.
    let npm_bin = Command::new("sh")
        .args(["-c", "dirname \"$(command -v npm)\""])
        .output()
        .unwrap();
    let npm_bin = String::from_utf8(npm_bin.stdout).unwrap();
    let dir = |p: &Path| p.parent().unwrap().display().to_string();
    s.path = [
        dir(&node),
        npm_bin.trim().to_string(),
        dir(&git),
        "/usr/bin".into(),
        "/bin".into(),
    ]
    .join(":");
    println!("npm {}, PATH {}", npm.display(), s.path);

    let base = s.root.join("session");
    let mut exec_roots: Vec<PathBuf> = vec![
        "/bin".into(),
        "/usr/bin".into(),
        node_prefix,
        npm_prefix,
        git_prefix,
    ];
    exec_roots.sort();
    exec_roots.dedup();
    let profile = AgentProfile {
        tag: "npm-test".into(),
        exec_roots,
        read_roots: vec![base.clone()],
        read_files: vec![s.root.join("relay-ca.pem"), TLS_CONFIG.into()],
        write_roots: vec![base.join("home"), base.join("project")],
        session_tmp: base.join("tmp"),
        relay_port: Some(s.relay.local_addr().port()),
        ..AgentProfile::default()
    };
    let store = MarkerStore::open(s.root.join("markers")).unwrap();
    let markers = store.create(&SessionId::new("npm-test").unwrap()).unwrap();
    let rendered = profile
        .render(markers.allow(), markers.deny(), Path::new("/usr/bin/true"))
        .unwrap();
    s.sandbox = Some(rendered.text);
    Some(s)
}

#[test]
fn npm_installs_and_audits_through_the_one_door() {
    let Some(s) = contained(Registry::usual()) else {
        return;
    };
    let package = project(json!({ "@acme/scoped": "^2.0.0", "scripted": "1.0.0" }));
    s.fresh(&[("package.json", &package)]);
    s.npm_ok(&["install"]);
    assert_eq!(s.read("witness").as_deref(), Some("ran\n"));
    let lock = s.read("package-lock.json").unwrap();

    s.empty_cache();
    s.fresh(&[("package.json", &package), ("package-lock.json", &lock)]);
    s.npm_ok(&["ci"]);
    assert_eq!(s.read("witness").as_deref(), Some("ran\n"));
    assert_eq!(s.installed("plain").as_deref(), Some("1.1.0"));
    let audit = s.npm_ok(&["audit"]);
    assert!(
        String::from_utf8_lossy(&audit.stdout).contains("found 0 vulnerabilities"),
        "{}",
        s.said(&audit)
    );
}

#[test]
fn nothing_gets_round_the_proxy() {
    let Some(s) = contained(Registry::usual()) else {
        return;
    };
    let package = project(json!({ "plain": "^1.0.0" }));
    // A project cannot turn the proxy off.
    s.fresh(&[
        ("package.json", &package),
        (".npmrc", &format!("noproxy={REGISTRY}\n")),
    ]);
    s.npm_ok(&["install"]);

    // A command can, and then npm reaches nothing.
    s.registry.clear();
    s.empty_cache();
    s.fresh(&[("package.json", &package)]);
    let noproxy = format!("--noproxy={REGISTRY}");
    s.npm_fails(&["install", &noproxy, "--fetch-retries=0"]);
    assert_eq!(s.installed("plain"), None);
    assert!(s.registry.seen().is_empty());
}

#[test]
fn an_install_script_is_held_as_the_session_is() {
    let Some(s) = contained(with_probe()) else {
        return;
    };
    let outside = s.root.join("outside/written");
    let ports = [s.registry.addr, s.github.addr, s.unlisted.addr].map(|a| a.port().to_string());
    let found = probe(
        &s,
        &[
            ("PROBE_UNLISTED", s.unlisted.addr.port().to_string()),
            ("PROBE_DIRECT", ports.join(",")),
            ("PROBE_WRITE", text(&outside)),
            ("PROBE_PUSH", "1".into()),
        ],
    );
    assert_eq!(found["inside"], "written", "{found}");
    assert_eq!(found["write"], "EPERM", "{found}");
    assert!(!outside.exists());
    for port in &ports {
        assert_eq!(found["direct"][port], "EPERM", "{found}");
    }
    let lookup = found["lookup"].as_str().unwrap();
    assert!(lookup != "found" && !lookup.is_empty(), "{found}");
    for host in ["unlisted", "named"] {
        let said = found[host].as_str().unwrap();
        assert!(said.starts_with("HTTP/1.1 403 "), "{host}: {said}");
    }
    s.nothing_reached_the_unlisted_host();
    push_was_refused_like_any_other(&s, &found);
}
