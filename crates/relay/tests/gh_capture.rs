//! Capture what `gh` sends for its read commands, and prove the GitHub API
//! profile with the real client.
//!
//! Ignored by default: it needs the pinned `gh` (2.104). `tests/gh_profile.rs`
//! is the equivalent that runs on every test run: it checks the profile
//! against this test's phase 1 output, recorded in
//! `tests/fixtures/gh-2.104.0.json`. Run it with
//!
//! ```text
//! MITZO_RELAY_GH_BIN=/path/to/gh MITZO_RELAY_CAPTURE_OUT=/some/dir \
//!   cargo test -p mitzo-relay --test gh_capture -- --ignored --nocapture
//! ```
//!
//! No real GitHub and no credential: `gh` talks to a stub that answers for a
//! made-up repository, with a made-up token.
//!
//! Phase 1 points `gh` at a recording proxy with no relay, and writes every
//! request of every command to `MITZO_RELAY_CAPTURE_OUT/gh-2.104.0.json`.
//!
//! Phase 2 runs the same commands through the relay. Each must succeed with
//! the output it had in phase 1, and the relay must forward every request.
//! It then runs the `--json` commands the relay refuses: `gh` must print the
//! commands the refusal names, and each of those must pass.

mod github;

use github::*;
use mitzo_relay::network::{GithubProfile, GrantedRepository, NetworkConfig, NetworkRelay};
use mitzo_relay::{AccessLog, Credential, CredentialKind, MemoryLog, Outcome, StandIn, Upstream};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const VERSION: &str = "2.104.0";
const TOKEN: &str = "ghs_relaytestinstallationtokenBBBB";
/// What the session's `gh` holds: it is not a credential.
const SESSION_TOKEN: &str = "session-stand-in-not-a-token";
const HOSTS: &[&str] = &[API, RUN_LOG_HOST, JOB_LOG_HOST];

/// Each command, and whether it runs inside a clone and so finds the
/// repository and the branch for itself.
const COMMANDS: &[(&str, bool, &str)] = &[
    ("pr-view", false, "pr view 7"),
    ("pr-view-comments", false, "pr view 7 --comments"),
    ("pr-view-pages", false, "pr view 8 --comments"),
    ("pr-view-branch", true, "pr view"),
    ("pr-checks", false, "pr checks 7"),
    ("pr-checks-pages", false, "pr checks 8"),
    ("pr-checks-required", false, "pr checks 7 --required"),
    (
        "pr-checks-json",
        false,
        "pr checks 7 --json name,state,bucket,link",
    ),
    ("pr-checks-branch", true, "pr checks"),
    ("pr-diff", false, "pr diff 7"),
    ("pr-diff-names", false, "pr diff 7 --name-only"),
    ("pr-diff-branch", true, "pr diff"),
    ("pr-list", false, "pr list"),
    (
        "pr-list-filtered",
        false,
        "pr list --state all --base main --head feature --limit 5",
    ),
    ("run-list", false, "run list"),
    (
        "run-list-filtered",
        false,
        "run list --branch feature --event push --status failure --user octo --commit c0ffee --created >=2026-01-01",
    ),
    ("run-list-workflow", false, "run list --workflow ci.yml"),
    ("run-list-workflow-name", false, "run list --workflow CI"),
    ("run-list-all", false, "run list --all"),
    ("run-view", false, "run view 7001"),
    ("run-view-verbose", false, "run view 7001 --verbose"),
    ("run-view-attempt", false, "run view 7001 --attempt 1"),
    ("run-view-job", false, "run view --job 9001"),
    (
        "run-view-json",
        false,
        "run view 7001 --json status,conclusion,jobs",
    ),
    ("run-view-log", false, "run view 7001 --log"),
    ("run-view-log-failed", false, "run view 7001 --log-failed"),
    (
        "run-view-attempt-log",
        false,
        "run view 7001 --attempt 1 --log",
    ),
    ("run-view-job-log", false, "run view --job 9001 --log"),
    ("run-watch", false, "run watch 7001"),
    (
        "api-pulls",
        false,
        "api repos/acme/widgets/pulls?state=all&per_page=5&base=main&head=acme:feature",
    ),
    ("api-pull", false, "api repos/acme/widgets/pulls/7"),
    (
        "api-pull-comments",
        false,
        "api --paginate repos/acme/widgets/pulls/7/comments",
    ),
    (
        "api-pull-reviews",
        false,
        "api --paginate repos/acme/widgets/pulls/7/reviews",
    ),
    (
        "api-pull-files",
        false,
        "api --paginate repos/acme/widgets/pulls/7/files",
    ),
    (
        "api-pull-commits",
        false,
        "api --paginate repos/acme/widgets/pulls/7/commits",
    ),
    (
        "api-issue-comments",
        false,
        "api --paginate repos/acme/widgets/issues/7/comments",
    ),
    (
        "api-check-runs",
        false,
        "api --paginate repos/acme/widgets/commits/feature/check-runs",
    ),
    (
        "api-status",
        false,
        "api repos/acme/widgets/commits/feature/status",
    ),
    (
        "api-job-log",
        false,
        "api repos/acme/widgets/actions/jobs/9001/logs",
    ),
];

struct Gh {
    bin: PathBuf,
    dir: PathBuf,
    clone: PathBuf,
}

impl Gh {
    fn run(&self, args: &str, in_clone: bool, proxy: &str, ca: &Path) -> Output {
        // A new cache each time: `gh` keeps run logs and schema answers.
        let home = tempfile::tempdir_in(&self.dir).unwrap();
        let mut cmd = Command::new(&self.bin);
        cmd.args(args.split(' '))
            .current_dir(if in_clone { &self.clone } else { &self.dir })
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", home.path())
            .env("GH_TOKEN", SESSION_TOKEN)
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_TELEMETRY", "false")
            .env("DO_NOT_TRACK", "1")
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1")
            .env("TZ", "UTC")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HTTPS_PROXY", proxy)
            .env("SSL_CERT_FILE", ca);
        if !in_clone && !args.starts_with("api") && !args.contains(" -R ") {
            cmd.args(["-R", "acme/widgets"]);
        }
        cmd.output().unwrap()
    }
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
}

/// The headers whose values the profile reads or forwards.
const VALUED: &[&str] = &[
    "accept",
    "content-type",
    "graphql-features",
    "x-github-api-version",
];

fn recorded(s: &Seen) -> Value {
    let values: BTreeMap<&str, &str> = s
        .headers
        .iter()
        .filter(|(n, _)| VALUED.contains(&n.as_str()))
        .map(|(n, v)| (n.as_str(), v.as_str()))
        .collect();
    json!({
        "method": s.method,
        "target": s.target,
        "headers": values,
        "body": String::from_utf8(s.body.clone()).unwrap(),
    })
}

/// A command's exit status and output, without the times it prints.
fn said(o: &Output) -> (Option<i32>, String) {
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into())
}

#[test]
#[ignore = "needs the pinned gh: set MITZO_RELAY_GH_BIN"]
fn capture_and_prove_the_github_api_profile() {
    let bin = PathBuf::from(
        std::env::var("MITZO_RELAY_GH_BIN").expect("MITZO_RELAY_GH_BIN names the pinned gh"),
    );
    let version = Command::new(&bin).arg("--version").output().unwrap();
    let version = String::from_utf8_lossy(&version.stdout).to_string();
    assert!(
        version.starts_with(&format!("gh version {VERSION} ")),
        "the profile is for gh {VERSION}, not {version}"
    );
    let tmp = tempfile::tempdir().unwrap();
    let clone = tmp.path().join("clone");
    std::fs::create_dir(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", HEAD]);
    git(
        &clone,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/widgets.git",
        ],
    );
    let gh = Gh {
        bin,
        dir: tmp.path().to_path_buf(),
        clone,
    };

    // Phase 1: no relay.
    let stub = Stub::proxy(HOSTS, github);
    let ca = tmp.path().join("stub-ca.pem");
    std::fs::write(&ca, &stub.ca_pem).unwrap();
    let proxy = format!("http://{}", stub.addr);
    let mut requests: BTreeMap<String, Value> = BTreeMap::new();
    let mut header_names = BTreeSet::new();
    let mut commands = Vec::new();
    let mut before = BTreeMap::new();
    let mut failed = Vec::new();
    for (name, in_clone, args) in COMMANDS {
        stub.clear();
        let o = gh.run(args, *in_clone, &proxy, &ca);
        let seen = stub.seen();
        // `gh` exits 1 for a failed check or run; an error it reports itself
        // is on standard error.
        if !o.stderr.is_empty() || seen.is_empty() {
            failed.push(format!(
                "{name}: {}{:?}",
                String::from_utf8_lossy(&o.stderr),
                seen.iter()
                    .map(|s| format!("{} {}", s.target, String::from_utf8_lossy(&s.body)))
                    .collect::<Vec<_>>()
            ));
        }
        let mut keys = BTreeSet::new();
        for s in seen.iter().filter(|s| s.host() == API) {
            assert_eq!(
                s.header("authorization"),
                [format!("token {SESSION_TOKEN}")]
            );
            header_names.extend(s.headers.iter().map(|(n, _)| n.clone()));
            let r = recorded(s);
            keys.insert(r.to_string());
            requests.insert(r.to_string(), r);
        }
        commands.push((name, args, keys));
        before.insert(*name, said(&o));
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    // The documents the relay refuses. What the stub answers is no matter.
    let mut refused = Vec::new();
    for (args, in_clone, _) in REFUSED {
        stub.clear();
        gh.run(args, *in_clone, &proxy, &ca);
        refused.push(json!({ "gh": args, "request": recorded(&stub.seen()[0]) }));
    }
    let index: BTreeMap<&String, usize> =
        requests.keys().enumerate().map(|(i, k)| (k, i)).collect();
    let report = json!({
        "about": "What gh 2.104.0 sent to a stub GitHub API for its read commands, recorded by tests/gh_capture.rs (phase 1). The repository, the pull requests and the runs are made up. Re-record with that test when the profile changes.",
        "gh_version": VERSION,
        "header_names": header_names,
        "requests": requests.values().collect::<Vec<_>>(),
        "commands": commands.iter().map(|(name, args, keys)| json!({
            "name": name,
            "gh": args,
            "requests": keys.iter().map(|k| index[k]).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "refused": refused,
    });
    if let Ok(out) = std::env::var("MITZO_RELAY_CAPTURE_OUT") {
        let path = Path::new(&out).join(format!("gh-{VERSION}.json"));
        let text = serde_json::to_string_pretty(&report).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        println!("wrote {}", path.display());
    }

    // Phase 2: through the relay, with the session's proxy settings.
    let upstream = Stub::upstream(HOSTS, github);
    let at =
        |host: &str| Upstream::at_address(host, upstream.addr, upstream.roots.clone()).unwrap();
    let stand_in = StandIn::generate().unwrap();
    let log = Arc::new(MemoryLog::default());
    let profile = GithubProfile {
        repositories: vec![GrantedRepository::new("acme", "widgets", REPOSITORY_ID)],
        credential: Credential::enrol(
            CredentialKind::GithubAppToken,
            TOKEN.as_bytes(),
            Some(SystemTime::now() + Duration::from_secs(3600)),
            SystemTime::now(),
        )
        .unwrap(),
        git: at("github.com"),
        api: at(API),
        redirects: vec![at(RUN_LOG_HOST), at(JOB_LOG_HOST)],
    };
    let relay = NetworkRelay::bind(
        NetworkConfig::new("gh-capture", stand_in.clone(), Some(profile), None),
        log.clone() as Arc<dyn AccessLog>,
    )
    .unwrap()
    .spawn()
    .unwrap();
    let ca = tmp.path().join("relay-ca.pem");
    std::fs::write(&ca, relay.ca_certificate_pem()).unwrap();
    let proxy = format!("http://mitzo:{}@{}", stand_in.expose(), relay.local_addr());
    for (name, in_clone, args) in COMMANDS {
        let o = gh.run(args, *in_clone, &proxy, &ca);
        assert!(
            o.stderr.is_empty(),
            "{name}: {}\n{:?}",
            String::from_utf8_lossy(&o.stderr),
            log.records().last()
        );
        assert_eq!(said(&o), before[name], "{name}");
    }
    for r in log.records() {
        assert_eq!(r.outcome, Outcome::Forwarded, "{r:?}");
    }
    for (args, in_clone, instead) in REFUSED {
        let o = gh.run(args, *in_clone, &proxy, &ca);
        assert!(!o.status.success(), "{args}");
        let said = String::from_utf8_lossy(&o.stderr).to_string();
        assert_eq!(named_commands(&said), *instead, "{args}: {said}");
        for command in *instead {
            // No name in them needs more of a shell than its quotes.
            let command = command.strip_prefix("gh ").unwrap().replace('\'', "");
            let o = gh.run(&command, false, &proxy, &ca);
            assert!(o.stderr.is_empty(), "{command}: {o:?}");
        }
    }
    drop(relay);
    for s in upstream.seen() {
        let want = (s.host() == API).then(|| format!("Bearer {TOKEN}"));
        assert_eq!(s.header("authorization"), Vec::from_iter(want.as_deref()));
        assert!(!format!("{s:?}").contains(SESSION_TOKEN));
    }
}
