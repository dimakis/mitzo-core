//! Capture what a Claude Code version sends, and prove its widening profile.
//!
//! Ignored by default: it needs a Claude Code binary. Run it with
//!
//! ```text
//! MITZO_RELAY_CLAUDE_BIN=/path/to/claude MITZO_RELAY_CAPTURE_OUT=/some/dir \
//!   cargo test -p mitzo-relay --test claude_code_capture -- --ignored --nocapture
//! ```
//!
//! No model is called and no credential is used: Claude Code talks to a local
//! stub that imitates the Messages API, with a random stand-in as its key.
//! Run it where outbound network is limited to loopback.
//!
//! Phase 1 points Claude Code straight at a plain-HTTP stub and records every
//! request: paths, header names, `anthropic-*` headers, betas, top-level
//! fields, models, tool types, content-block types and source types. The
//! report is written to `MITZO_RELAY_CAPTURE_OUT/claude-code-capture.json`.
//!
//! Phase 2 runs the same scenarios through the relay, with the default-deny
//! policy widened by [`policy::CLAUDE_CODE_2_1_322`], to a TLS stub upstream,
//! and requires every request to be forwarded.
//!
//! Scenarios, each under an API-key and a bearer-token login: a plain turn,
//! a turn with a `Bash` tool call, a resumed session and `/compact`.

mod common;

use common::*;
use mitzo_relay::{
    AccessLog, MemoryLog, Outcome, Relay, RelayConfig, RequestPolicy, StandIn, policy,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MODEL: &str = "claude-haiku-5-5";

#[derive(Clone, Copy, Debug)]
enum Login {
    ApiKey,
    BearerToken,
}

impl Login {
    fn env(self) -> &'static str {
        match self {
            Login::ApiKey => "ANTHROPIC_API_KEY",
            Login::BearerToken => "ANTHROPIC_AUTH_TOKEN",
        }
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
}

/// Run Claude Code once with a clean environment and its own config, home
/// and temp directories. It is killed if it runs longer than 90 seconds.
fn claude(bin: &Path, dir: &Path, base_url: &str, login: Login, key: &str, args: &[&str]) -> Run {
    for d in ["home", "cfg", "tmp", "work"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let mut child = Command::new(bin)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.join("home"))
        .env("CLAUDE_CONFIG_DIR", dir.join("cfg"))
        .env("CLAUDE_CODE_TMPDIR", dir.join("tmp"))
        .env("TMPDIR", dir.join("tmp"))
        .env("ANTHROPIC_BASE_URL", base_url)
        .env(login.env(), key)
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .current_dir(dir.join("work"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let code = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s.code();
        }
        if start.elapsed() > Duration::from_secs(90) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stdout = String::new();
    use std::io::Read;
    let _ = child.stdout.take().unwrap().read_to_string(&mut stdout);
    Run { code, stdout }
}

fn session_id(run: &Run) -> String {
    let v: Value = serde_json::from_str(run.stdout.trim()).unwrap_or_default();
    v["session_id"].as_str().unwrap_or_default().to_string()
}

/// The four scenarios against one base URL. Returns (scenario, run) pairs.
fn scenarios(
    bin: &Path,
    root: &Path,
    base_url: &str,
    login: Login,
    key: &str,
) -> Vec<(String, Run)> {
    let dir = root.join(format!("{login:?}"));
    let base = ["--output-format", "json", "--model", MODEL];
    let mut out = Vec::new();
    let mut run = |name: &str, extra: &[&str]| -> String {
        let mut args: Vec<&str> = vec!["-p"];
        args.extend_from_slice(&base);
        args.extend_from_slice(extra);
        let r = claude(bin, &dir, base_url, login, key, &args);
        let id = session_id(&r);
        out.push((format!("{login:?}/{name}"), r));
        id
    };
    run("plain", &["Reply with one word."]);
    let sid = run(
        "tool",
        // `--allowedTools` takes several values, so bind it with `=`.
        &[
            "--allowedTools=Bash",
            &format!("{TOOL_MARKER}: run the probe command."),
        ],
    );
    if !sid.is_empty() {
        run("resume", &["--resume", &sid, "Say done."]);
        run("compact", &["--resume", &sid, "/compact"]);
    }
    out
}

/// Everything observed across the captured requests.
#[derive(Default, Debug)]
struct Shape {
    requests: usize,
    routes: BTreeSet<String>,
    header_names: BTreeSet<String>,
    anthropic_headers: BTreeMap<String, BTreeSet<String>>,
    betas: BTreeSet<String>,
    fields: BTreeSet<String>,
    models: BTreeSet<String>,
    tool_types: BTreeSet<String>,
    block_types: BTreeSet<String>,
    source_types: BTreeSet<String>,
    roles: BTreeSet<String>,
    /// Distinct values of the non-content configuration fields.
    samples: BTreeMap<String, BTreeSet<String>>,
}

/// Fields whose values are recorded, to show what each one asks for.
const SAMPLED: &[&str] = &[
    "context_management",
    "output_config",
    "thinking",
    "metadata",
    "tool_choice",
];

fn walk_blocks(v: &Value, shape: &mut Shape) {
    let Some(items) = v.as_array() else { return };
    for b in items {
        if let Some(t) = b["type"].as_str() {
            shape.block_types.insert(t.to_string());
        }
        if let Some(st) = b["source"]["type"].as_str() {
            shape.source_types.insert(st.to_string());
            walk_blocks(&b["source"]["content"], shape);
        }
        walk_blocks(&b["content"], shape);
    }
}

fn analyse(seen: &[Seen]) -> Shape {
    let mut s = Shape::default();
    for r in seen {
        s.requests += 1;
        let line: Vec<&str> = r.request_line().split(' ').collect();
        s.routes
            .insert(format!("{} {}", line[0], line.get(1).unwrap_or(&"")));
        for n in r.header_names() {
            if n.starts_with("anthropic-") && n != "anthropic-beta" {
                for v in r.header(&n) {
                    s.anthropic_headers.entry(n.clone()).or_default().insert(v);
                }
            }
            s.header_names.insert(n);
        }
        for v in r.header("anthropic-beta") {
            for b in v.split(',').map(str::trim).filter(|b| !b.is_empty()) {
                s.betas.insert(b.to_string());
            }
        }
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        if let Some(o) = body.as_object() {
            s.fields.extend(o.keys().cloned());
            for f in SAMPLED {
                if let Some(v) = o.get(*f) {
                    s.samples
                        .entry(f.to_string())
                        .or_default()
                        .insert(v.to_string());
                }
            }
            if let Some(m) = o.get("model").and_then(Value::as_str) {
                s.models.insert(m.to_string());
            }
            for t in o
                .get("tools")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                s.tool_types
                    .insert(t["type"].as_str().unwrap_or("<none>").to_string());
            }
            walk_blocks(&body["system"], &mut s);
            for m in o
                .get("messages")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(role) = m["role"].as_str() {
                    s.roles.insert(role.to_string());
                }
                walk_blocks(&m["content"], &mut s);
            }
        }
    }
    s
}

fn report(shape: &Shape, runs: &[(String, Run)]) -> Value {
    let set = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>();
    serde_json::json!({
        "claude_code_runs": runs.iter().map(|(n, r)| serde_json::json!({
            "scenario": n, "exit": r.code,
            "answered": r.stdout.contains("capture-ok") || r.stdout.contains("capture-tool-ok"),
        })).collect::<Vec<_>>(),
        "requests": shape.requests,
        "routes": set(&shape.routes),
        "header_names": set(&shape.header_names),
        "anthropic_headers": shape.anthropic_headers.iter()
            .map(|(k, v)| (k.clone(), set(v))).collect::<BTreeMap<_, _>>(),
        "betas": set(&shape.betas),
        "fields": set(&shape.fields),
        "models": set(&shape.models),
        "tool_types": set(&shape.tool_types),
        "block_types": set(&shape.block_types),
        "source_types": set(&shape.source_types),
        "roles": set(&shape.roles),
        "samples": shape.samples.iter()
            .map(|(k, v)| (k.clone(), set(v))).collect::<BTreeMap<_, _>>(),
    })
}

#[test]
#[ignore = "needs a Claude Code binary: set MITZO_RELAY_CLAUDE_BIN"]
fn capture_and_prove_the_claude_code_profile() {
    let bin =
        PathBuf::from(std::env::var("MITZO_RELAY_CLAUDE_BIN").expect("MITZO_RELAY_CLAUDE_BIN"));
    let out_dir =
        PathBuf::from(std::env::var("MITZO_RELAY_CAPTURE_OUT").expect("MITZO_RELAY_CAPTURE_OUT"));
    std::fs::create_dir_all(&out_dir).unwrap();
    let work = tempfile::tempdir().unwrap();
    let key = StandIn::generate().unwrap();

    // Phase 1: straight to a recording stub.
    let direct = Stub::start_plain();
    direct.set(Mode::Model);
    let url = format!("http://127.0.0.1:{}", direct.addr.port());
    let mut runs = Vec::new();
    for login in [Login::ApiKey, Login::BearerToken] {
        runs.extend(scenarios(
            &bin,
            &work.path().join("direct"),
            &url,
            login,
            key.expose(),
        ));
    }
    let shape = analyse(&direct.seen());
    let rep = report(&shape, &runs);
    std::fs::write(
        out_dir.join("claude-code-capture.json"),
        serde_json::to_string_pretty(&rep).unwrap(),
    )
    .unwrap();
    println!("{}", serde_json::to_string_pretty(&rep).unwrap());
    for (name, r) in &runs {
        assert_eq!(r.code, Some(0), "{name} did not complete against the stub");
    }

    // Phase 2: the same scenarios through the relay with the profile.
    let upstream = Stub::start();
    upstream.set(Mode::Model);
    let stand_in = StandIn::generate().unwrap();
    let cred = mitzo_relay::Credential::enrol(
        mitzo_relay::CredentialKind::ApiKey,
        API_KEY_SECRET.as_bytes(),
        None,
        std::time::SystemTime::now(),
    )
    .unwrap();
    let policy = RequestPolicy::new(&[MODEL]).widen(&policy::CLAUDE_CODE_2_1_322);
    let cfg = RelayConfig::new(
        "capture",
        stand_in.clone(),
        cred,
        upstream.upstream(),
        1000,
        policy,
    );
    let log = Arc::new(MemoryLog::default());
    let relay = Relay::bind(cfg, log.clone() as Arc<dyn AccessLog>)
        .unwrap()
        .spawn()
        .unwrap();
    let url = format!("http://127.0.0.1:{}", relay.local_addr().port());
    let mut relayed = Vec::new();
    for login in [Login::ApiKey, Login::BearerToken] {
        relayed.extend(scenarios(
            &bin,
            &work.path().join("relay"),
            &url,
            login,
            stand_in.expose(),
        ));
    }
    std::thread::sleep(Duration::from_millis(300));
    let refused: Vec<_> = log
        .records()
        .into_iter()
        .filter(|r| r.outcome != Outcome::Forwarded)
        .collect();
    let summary = serde_json::json!({
        "relayed_runs": relayed.iter().map(|(n, r)| serde_json::json!({"scenario": n, "exit": r.code})).collect::<Vec<_>>(),
        "forwarded": relay.forwarded(),
        "refused": refused.iter().map(|r| serde_json::json!({"method": r.method, "path": r.path, "status": r.status, "outcome": r.outcome.code()})).collect::<Vec<_>>(),
    });
    std::fs::write(
        out_dir.join("claude-code-relay-proof.json"),
        serde_json::to_string_pretty(&summary).unwrap(),
    )
    .unwrap();
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    assert!(
        refused.is_empty(),
        "the profile refused part of a Claude Code turn"
    );
    for (name, r) in &relayed {
        assert_eq!(r.code, Some(0), "{name} did not complete through the relay");
    }
}
