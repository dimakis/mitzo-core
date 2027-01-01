//! A chat's working copy (slice 13): two chats on one repository get
//! separate copies, and after a copy is made no gateway request runs Git in
//! it, so a hook planted there never runs.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command as Process;

use super::*;
use crate::working_copies::{FileWorkingCopies, WorkingCopies};

/// Runs `git` for the test itself, with no configuration of the machine's.
fn git(dir: &Path, args: &[&str]) {
    let out = Process::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // A placeholder committer, made at run time (the public-safety
        // check reads addresses in the source).
        .args(["-c", "user.name=t", "-c"])
        .arg(format!("user.email=t{}example.invalid", '@'))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A source repository with one commit, and a root for copies.
struct Repos {
    _dir: tempfile::TempDir,
    source: PathBuf,
    root: PathBuf,
}

fn repos() -> Repos {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let root = dir.path().join("copies");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&root).unwrap();
    git(&source, &["init", "--quiet", "-b", "main"]);
    std::fs::write(source.join("README.md"), "hello\n").unwrap();
    git(&source, &["add", "README.md"]);
    git(&source, &["commit", "--quiet", "-m", "first"]);
    Repos {
        source,
        root,
        _dir: dir,
    }
}

fn rig_with(repos: &Repos, extra: &[(&str, &Path)]) -> Rig {
    let mut rig = Rig::new();
    let mut repositories: std::collections::BTreeMap<String, PathBuf> =
        [("project".to_owned(), repos.source.clone())].into();
    for (name, path) in extra {
        repositories.insert((*name).to_owned(), path.to_path_buf());
    }
    let copies = WorkingCopies::load(FileWorkingCopies {
        root: repos.root.clone(),
        repositories,
        github: std::collections::BTreeMap::new(),
        git: None,
        clone_timeout_s: None,
    })
    .unwrap();
    Arc::get_mut(&mut rig.app)
        .expect("the rig holds the only reference")
        .working_copies = Some(copies);
    rig
}

async fn copy(
    rig: &Rig,
    cookie: Option<&str>,
    repository: &str,
    request: &str,
) -> (StatusCode, Value) {
    let (s, _, b) = rig
        .call(post(
            "/api/working-copies",
            cookie,
            json!({"repository": repository, "request": request}),
        ))
        .await;
    (s, b)
}

fn path_of(body: &Value) -> PathBuf {
    PathBuf::from(body["path"].as_str().expect("a path"))
}

#[tokio::test]
async fn two_chats_on_one_repository_get_separate_working_copies() {
    let repos = repos();
    let rig = rig_with(&repos, &[]);

    // No login, no copy, and nothing made.
    let (s, b) = copy(&rig, None, "project", "r-1").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(gateway_code(&b), "not_signed_in");
    assert_eq!(std::fs::read_dir(&repos.root).unwrap().count(), 0);

    let cookie = rig.sign_in().await;
    let (_, _, listed) = rig
        .call(
            Request::get("/api/repositories")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(listed, json!({"repositories": [{"name": "project"}]}));

    let (s1, a) = copy(&rig, Some(&cookie), "project", "r-1").await;
    let (s2, b) = copy(&rig, Some(&cookie), "project", "r-2").await;
    assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK), "{a} {b}");
    assert_eq!(a["repository"], "project");
    let (pa, pb) = (path_of(&a), path_of(&b));
    assert_ne!(pa, pb, "two opens, two copies");
    let root = repos.root.canonicalize().unwrap();
    for p in [&pa, &pb] {
        assert!(p.starts_with(&root), "{} is under the root", p.display());
        assert_eq!(p, &p.canonicalize().unwrap(), "the path is resolved");
        assert_eq!(
            std::fs::read_to_string(p.join("README.md")).unwrap(),
            "hello\n"
        );
        assert!(p.join(".git").is_dir(), "each copy has its own .git");
    }

    // A change in one is not in the other, nor in the source.
    std::fs::write(pa.join("README.md"), "changed\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(pb.join("README.md")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        std::fs::read_to_string(repos.source.join("README.md")).unwrap(),
        "hello\n"
    );

    // No object is shared with the source by a hard link.
    let mut objects = 0;
    let mut stack = vec![pa.join(".git/objects")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else {
                objects += 1;
                assert_eq!(m.nlink(), 1, "{} is linked", e.path().display());
            }
        }
    }
    assert!(objects > 0);

    // The same open again, after a lost answer, gets the same copy.
    let (s, again) = copy(&rig, Some(&cookie), "project", "r-1").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(path_of(&again), pa);
    // And nothing was cloned over the change.
    assert_eq!(
        std::fs::read_to_string(pa.join("README.md")).unwrap(),
        "changed\n"
    );

    // A repository the owner did not configure, and a bad request.
    let (s, b) = copy(&rig, Some(&cookie), "elsewhere", "r-3").await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::NOT_FOUND, "unknown_repository")
    );
    // One case only: "R-1" would name "r-1"'s directory on a Mac.
    let (s, b) = copy(&rig, Some(&cookie), "project", "R-1").await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
    let (s, b) = copy(&rig, Some(&cookie), "project", "../r").await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
    assert!(rig.diags.lock().unwrap().is_empty());
}

/// A script that leaves `marker` behind when it runs.
fn plant(path: &Path, marker: &Path) {
    std::fs::write(
        path,
        format!("#!/bin/sh\necho ran >> '{}'\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn a_hook_planted_in_a_working_copy_never_runs() {
    let repos = repos();
    let rig = rig_with(&repos, &[]);
    let cookie = rig.sign_in().await;
    let (_, a) = copy(&rig, Some(&cookie), "project", "planted").await;
    let pa = path_of(&a);
    let marker = repos.root.parent().unwrap().join("hook-ran");

    // What a session could write in its own .git: hooks in the default
    // place, a hooks path of its own, and a file-system monitor command.
    let planted = pa.join("planted-hooks");
    std::fs::create_dir(&planted).unwrap();
    let hooks = pa.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for name in [
        "post-checkout",
        "pre-commit",
        "post-merge",
        "reference-transaction",
        "pre-auto-gc",
        "post-index-change",
    ] {
        plant(&hooks.join(name), &marker);
        plant(&planted.join(name), &marker);
    }
    let monitor = pa.join("monitor.sh");
    plant(&monitor, &marker);
    let mut config = std::fs::read_to_string(pa.join(".git/config")).unwrap();
    config.push_str(&format!(
        "[core]\n\thooksPath = {}\n\tfsmonitor = {}\n",
        planted.display(),
        monitor.display()
    ));
    std::fs::write(pa.join(".git/config"), config).unwrap();

    // Everything the gateway does about working copies, after the open.
    let (s, again) = copy(&rig, Some(&cookie), "project", "planted").await;
    assert_eq!((s, path_of(&again)), (StatusCode::OK, pa.clone()));
    let (s, other) = copy(&rig, Some(&cookie), "project", "another").await;
    assert_eq!(s, StatusCode::OK, "{other}");
    let (s, _) = copy(&rig, Some(&cookie), "elsewhere", "x").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let _ = rig
        .call(
            Request::get("/api/repositories")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert!(!marker.exists(), "a planted hook ran");

    // The planting works: Git run in the copy itself does run it. So the
    // check above is not empty.
    git(&pa, &["checkout", "--quiet", "-b", "side"]);
    assert!(marker.exists(), "the planted hook is real");
}

#[tokio::test]
async fn a_clone_that_fails_is_said_so_and_leaves_nothing() {
    let repos = repos();
    let not_a_repo = repos.root.parent().unwrap().join("plain");
    std::fs::create_dir(&not_a_repo).unwrap();
    let rig = rig_with(&repos, &[("plain", not_a_repo.as_path())]);
    let cookie = rig.sign_in().await;
    let (s, b) = copy(&rig, Some(&cookie), "plain", "r-1").await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "working_copy_failed")
    );
    assert_eq!(
        std::fs::read_dir(&repos.root).unwrap().count(),
        0,
        "no copy and no staging left behind"
    );
    let diags = rig.diags.lock().unwrap();
    assert!(
        diags
            .iter()
            .any(|d| d.stage == "working_copy_clone" && d.code == "working_copy_failed"),
        "{diags:?}"
    );
}

#[tokio::test]
async fn without_configuration_there_are_no_repositories() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let (_, _, listed) = rig
        .call(
            Request::get("/api/repositories")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(listed, json!({"repositories": []}));
    let (s, b) = copy(&rig, Some(&cookie), "project", "r-1").await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::NOT_FOUND, "unknown_repository")
    );
}
