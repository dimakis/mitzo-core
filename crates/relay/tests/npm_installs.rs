//! The real `npm` through the npm profile (kernel note §4.7.6): what a
//! project's own files can and cannot make it reach, and what its packages'
//! install scripts can do.
//!
//! These run with no sandbox, so they show what the relay does.
//! `tests/npm_contained.rs` runs npm under a session's Seatbelt profile.
//! The registry, GitHub and every package are made up.

mod git_server;
mod github;
mod npm;

use mitzo_relay::Outcome;
use npm::*;
use serde_json::{Value, json};

#[test]
fn install_scripts_run_unless_the_project_turns_them_off() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(Registry::usual());
    let package = project(json!({ "scripted": "1.0.0" }));
    s.fresh(&[("package.json", &package)]);
    s.npm_ok(&["install"]);
    assert_eq!(s.read("witness").as_deref(), Some("ran\n"));
    let lock = s.read("package-lock.json").unwrap();

    let files = [
        ("package.json", package.as_str()),
        ("package-lock.json", lock.as_str()),
    ];
    s.fresh(&files);
    s.npm_ok(&["ci"]);
    assert_eq!(s.read("witness").as_deref(), Some("ran\n"));

    for command in ["install", "ci"] {
        s.fresh(&files);
        std::fs::write(s.project.join(".npmrc"), "ignore-scripts=true\n").unwrap();
        s.npm_ok(&[command]);
        assert_eq!(s.installed("scripted").as_deref(), Some("1.0.0"));
        assert_eq!(s.read("witness"), None, "npm {command}");
    }
}

/// `tests/npm_contained.rs` has the case of a project that sets `noproxy`:
/// with no sandbox, a failure of it would reach the real registry.
#[test]
fn the_launch_settings_outrank_the_projects_own() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(Registry::usual());
    let other = s.unlisted.name();
    for npmrc in [
        format!("registry=https://{other}/\n"),
        format!("https-proxy=http://{other}/\nproxy=http://{other}/\n"),
        "strict-ssl=false\n".to_string(),
    ] {
        s.registry.clear();
        s.fresh(&[
            (
                "package.json",
                &project(json!({ "@acme/scoped": "^2.0.0" })),
            ),
            (".npmrc", &npmrc),
        ]);
        s.npm_ok(&["install"]);
        assert_eq!(s.installed("@acme/scoped").as_deref(), Some("2.0.0"));
        assert!(!s.registry.seen().is_empty(), "{npmrc}");
    }
    s.nothing_reached_the_unlisted_host();
}

#[test]
fn another_registry_or_an_unlisted_host_is_refused_and_never_reached() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(Registry::usual());
    let other = s.unlisted.name();
    let lock = json!({
        "name": "project", "version": "1.0.0", "lockfileVersion": 3, "requires": true,
        "packages": {
            "": { "name": "project", "version": "1.0.0", "dependencies": { "plain": "1.0.0" } },
            "node_modules/plain": {
                "version": "1.0.0",
                "resolved": format!("https://{other}/plain/-/plain-1.0.0.tgz"),
            },
        },
    })
    .to_string();
    let depends = |name: &str, on: String| project(json!({ name: on }));
    let registry_option = format!("--registry=https://{other}/");
    // What the project says, the command, and what npm is told.
    let plain = depends("plain", "1.0.0".into());
    let scoped = format!("@corp:registry=https://{other}/\n");
    let cases = [
        (
            "a scoped registry",
            vec![
                ("package.json", depends("@corp/x", "1.0.0".into())),
                (".npmrc", scoped),
            ],
            vec!["install"],
            "403",
        ),
        (
            "a registry on the command line",
            vec![("package.json", plain.clone())],
            vec!["install", registry_option.as_str()],
            "403",
        ),
        (
            "a lockfile",
            vec![("package.json", plain), ("package-lock.json", lock)],
            vec!["ci"],
            "403",
        ),
        (
            "a tarball",
            vec![(
                "package.json",
                depends("x", format!("https://{other}/x.tgz")),
            )],
            vec!["install"],
            "403",
        ),
        (
            "a tarball without TLS",
            vec![(
                "package.json",
                depends("x", format!("http://{other}/x.tgz")),
            )],
            vec!["install"],
            "405",
        ),
        (
            "git on another host",
            vec![(
                "package.json",
                depends("x", format!("git+https://{other}/x.git")),
            )],
            vec!["install"],
            "403",
        ),
    ];
    for (what, files, command, told) in cases {
        let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        s.fresh(&files);
        let said = s.npm_fails(&command);
        assert!(said.contains(told), "{what}: {said}");
        s.nothing_reached_the_unlisted_host();
    }
    assert!(
        !s.logged(|r| r.outcome == Outcome::HostNotAllowed)
            .is_empty()
    );
}

#[test]
fn a_git_dependency_is_read_from_a_granted_repository_only() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(Registry::usual());
    // npm first asks for an archive from a host no profile serves, and when
    // that is refused reads the repository with git.
    for form in [
        "github:acme/widgets",
        "git+https://github.com/acme/widgets.git",
    ] {
        s.fresh(&[("package.json", &project(json!({ "widgets": form })))]);
        s.npm_ok(&["install"]);
        assert_eq!(s.installed("widgets").as_deref(), Some("1.0.0"), "{form}");
        let files = ["package.json", "package-lock.json"].map(|f| (f, s.read(f).unwrap()));
        s.fresh(&files.each_ref().map(|(n, t)| (*n, t.as_str())));
        s.npm_ok(&["ci"]);
        assert_eq!(s.installed("widgets").as_deref(), Some("1.0.0"), "{form}");
    }
    let granted = s.github.seen().len();
    assert!(granted > 0);

    let commit = "0123456789abcdef0123456789abcdef01234567";
    for form in [
        "github:acme/secret".to_string(),
        "git+https://github.com/acme/secret.git".into(),
        format!("github:acme/secret#{commit}"),
        "https://github.com/acme/secret/archive/main.tar.gz".into(),
        "https://codeload.github.com/acme/secret/tar.gz/main".into(),
    ] {
        s.fresh(&[("package.json", &project(json!({ "secret": form })))]);
        let said = s.npm_fails(&["install"]);
        assert!(said.contains("403"), "{form}: {said}");
    }
    assert_eq!(s.github.seen().len(), granted, "nothing more was asked");
    let not_granted = s.logged(|r| r.outcome == Outcome::RepositoryNotGranted);
    assert!(!not_granted.is_empty());
}

#[test]
fn a_token_in_the_project_is_dropped_and_the_drop_is_logged() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(Registry::usual());
    let token = "made-up-token-of-a-project";
    let npmrc = format!("//{REGISTRY}/:_authToken={token}\n");
    s.fresh(&[
        ("package.json", &project(json!({ "plain": "^1.0.0" }))),
        (".npmrc", &npmrc),
    ]);
    s.npm_ok(&["install"]);
    let files = ["package.json", "package-lock.json"].map(|f| (f, s.read(f).unwrap()));
    s.fresh(&files.each_ref().map(|(n, t)| (*n, t.as_str())));
    std::fs::write(s.project.join(".npmrc"), &npmrc).unwrap();
    s.npm_ok(&["ci"]);
    let dropped = s.logged(|r| r.authorization_dropped);
    assert!(
        dropped.iter().any(|r| r.outcome == Outcome::Forwarded),
        "{dropped:?}"
    );

    // The commands that write reach nothing either, with that token.
    s.registry.clear();
    for command in [
        &["publish", "--access=public"][..],
        &["dist-tag", "add", "plain@1.0.0", "old"],
        &["deprecate", "plain@1.0.0", "x"],
        &["unpublish", "plain@1.0.0", "--force"],
    ] {
        let said = s.npm_fails(command);
        assert!(said.contains("not_allowlisted"), "{command:?}: {said}");
    }
    let seen = s.registry.seen();
    assert!(seen.iter().all(|r| r.method == "GET"), "{seen:?}");
    assert!(!format!("{seen:?}").contains(token));
    let text: String = s.log.records().iter().fold(String::new(), |t, r| {
        t + &r.to_json("npm-test").to_string() + "\n"
    });
    assert!(
        text.contains(r#""authorization_dropped":true"#)
            && !text.contains(token)
            && !text.contains("plain"),
        "{text}"
    );
}

#[test]
fn an_install_script_gets_only_what_the_session_has() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(with_probe());
    let found = probe(
        &s,
        &[
            ("PROBE_UNLISTED", s.unlisted.addr.port().to_string()),
            ("PROBE_PUSH", "1".into()),
        ],
    );
    for host in ["unlisted", "named"] {
        let said = found[host].as_str().unwrap();
        assert!(said.starts_with("HTTP/1.1 403 "), "{host}: {said}");
        assert!(said.contains("host_not_allowed"), "{host}: {said}");
    }
    s.nothing_reached_the_unlisted_host();
    push_was_refused_like_any_other(&s, &found);
}

/// A package that downloads a program from a vendor's server when it is
/// installed fails, and the install with it: it is shown as that package's.
#[test]
fn a_script_that_downloads_from_an_unlisted_host_fails_the_install() {
    if !npm_is_here() {
        return;
    }
    let download = "const p = new URL(process.env.HTTPS_PROXY)
require('http').request({ host: p.hostname, port: p.port, method: 'CONNECT',
  path: `localhost:${process.env.PROBE_UNLISTED}`,
  headers: { 'proxy-authorization': 'Basic ' + Buffer.from(`${p.username}:${p.password}`).toString('base64') } })
  .on('connect', r => { console.error(`download refused: ${r.statusCode}`); process.exit(1) })
  .end()
";
    let registry = Registry::usual().with(
        "downloads",
        "1.0.0",
        json!({ "scripts": { "postinstall": "node download.js" } }),
        &[("download.js", download)],
    );
    let s = Session::start(registry);
    s.fresh(&[(
        "package.json",
        &project(json!({ "downloads": "1.0.0", "plain": "1.0.0" })),
    )]);
    let port = s.unlisted.addr.port().to_string();
    let o = s.run("npm", &["install"], &[("PROBE_UNLISTED", port)]);
    let said = s.said(&o);
    assert!(!o.status.success(), "{said}");
    assert!(said.contains("download refused: 403"), "{said}");
    assert!(said.contains("node_modules/downloads"), "{said}");
    s.nothing_reached_the_unlisted_host();
}

#[test]
fn the_lockfile_an_install_writes_names_the_registry() {
    if !npm_is_here() {
        return;
    }
    let s = Session::start(Registry::usual());
    s.fresh(&[(
        "package.json",
        &project(json!({ "@acme/scoped": "^2.0.0" })),
    )]);
    s.npm_ok(&["install"]);
    let lock: Value = serde_json::from_str(&s.read("package-lock.json").unwrap()).unwrap();
    for (package, file) in [
        ("@acme/scoped", "scoped-2.0.0.tgz"),
        ("plain", "plain-1.1.0.tgz"),
    ] {
        let entry = &lock["packages"][format!("node_modules/{package}")];
        let want = format!("https://{REGISTRY}/{package}/-/{file}");
        assert_eq!(entry["resolved"], want, "{lock}");
        // npm checks it on the next install: the relay does not.
        assert!(
            entry["integrity"].as_str().unwrap().starts_with("sha512-"),
            "{lock}"
        );
    }
}
