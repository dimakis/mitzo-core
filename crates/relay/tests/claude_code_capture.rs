//! Capture what a Claude Code version sends, and prove its widening profile.
//!
//! Ignored by default: it needs a Claude Code binary. The Admission workflow,
//! which installs the pinned one, runs it. `tests/claude_code_profile.rs` is
//! the equivalent that runs on every test run: it checks the profile against
//! this test's phase 1 output, recorded in
//! `tests/fixtures/claude-code-2.1.322.json`. This test fails if the binary
//! sends anything that file does not record. Run it with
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
//! request, tagged by scenario: paths, header names, `anthropic-*` headers,
//! betas, top-level fields, models, tool types, content-block types and
//! source types. For each scenario beyond the base set it reports what that
//! scenario adds. The report is `MITZO_RELAY_CAPTURE_OUT/claude-code-capture.json`.
//!
//! Phase 2 runs every scenario through the relay, with the default-deny
//! policy widened by [`policy::CLAUDE_CODE_2_1_322`] and the models phase 1
//! saw, to a TLS stub upstream, and requires every request to be forwarded.
//!
//! Scenarios:
//! - base, under an API-key and a bearer-token login: a plain turn, a `Bash`
//!   tool call, a resumed session and `/compact`;
//! - `sdk`: the stream-json control protocol the Agent SDK uses, with a tool
//!   call approved through `can_use_tool`, under both logins;
//! - `subagent`: a turn that starts a subagent;
//! - `model`: each non-Haiku main model with a `Bash` call, to show side
//!   calls;
//! - `compact`: `/compact` in that session, because what a compaction sends
//!   depends on the model;
//! - `image`: reading a local PNG, which returns an inline image block;
//! - `autocompact`: a turn that reports a nearly full context, then a resumed
//!   turn. It does not compact, because that needs
//!   `CLAUDE_CODE_AUTO_COMPACT_WINDOW`; the admission suites' `5.compaction`
//!   sets it;
//! - `tool-search`: a turn that loads a deferred tool with Claude Code's own
//!   `ToolSearch`, then a resumed turn and `/compact` with the result in the
//!   conversation.

mod common;

use common::*;
use mitzo_relay::{
    AccessLog, MemoryLog, Outcome, Relay, RelayConfig, RequestPolicy, StandIn, policy,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const MODEL: &str = "claude-haiku-5-5";
/// The other main models. The first is the installer's default.
const BIG_MODELS: [&str; 2] = ["claude-opus-5-5", "claude-sonnet-5-5"];

/// A 1x1 PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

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

/// Where Claude Code runs: its own home, config, temp and work directories.
struct Env<'a> {
    bin: &'a Path,
    dir: PathBuf,
    base_url: &'a str,
    login: Login,
    key: &'a str,
}

impl Env<'_> {
    fn command(&self, args: &[&str]) -> Command {
        for d in ["home", "cfg", "tmp", "work"] {
            std::fs::create_dir_all(self.dir.join(d)).unwrap();
        }
        let mut c = Command::new(self.bin);
        c.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.join("home"))
            .env("CLAUDE_CONFIG_DIR", self.dir.join("cfg"))
            .env("CLAUDE_CODE_TMPDIR", self.dir.join("tmp"))
            .env("TMPDIR", self.dir.join("tmp"))
            .env("ANTHROPIC_BASE_URL", self.base_url)
            .env(self.login.env(), self.key)
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .current_dir(self.dir.join("work"))
            .stderr(Stdio::null());
        c
    }

    /// `claude -p ...` with output as JSON. Killed after 60 seconds.
    fn print(&self, model: &str, extra: &[&str]) -> Run {
        let mut args = vec!["-p", "--output-format", "json", "--model", model];
        args.extend_from_slice(extra);
        let mut child = self
            .command(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let code = wait_or_kill(&mut child, Duration::from_secs(60));
        let mut stdout = String::new();
        let _ = child.stdout.take().unwrap().read_to_string(&mut stdout);
        Run { code, stdout }
    }

    /// The Agent SDK's stream-json control protocol: initialize, one user
    /// message, approve every `can_use_tool`, stop at the result.
    fn sdk(&self, prompt: &str) -> Run {
        let args = [
            "--output-format",
            "stream-json",
            "--verbose",
            "--input-format",
            "stream-json",
            "--permission-prompt-tool",
            "stdio",
            "--model",
            MODEL,
        ];
        let mut child = self
            .command(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let send = |w: &mut std::process::ChildStdin, v: Value| {
            let _ = writeln!(w, "{v}");
            let _ = w.flush();
        };
        send(
            &mut stdin,
            serde_json::json!({"type": "control_request", "request_id": "init",
                "request": {"subtype": "initialize"}}),
        );
        let mut result = String::new();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            let Ok(line) = rx.recv_timeout(Duration::from_millis(500)) else {
                if child.try_wait().ok().flatten().is_some() {
                    break;
                }
                continue;
            };
            let v: Value = serde_json::from_str(&line).unwrap_or_default();
            match v["type"].as_str() {
                Some("control_response") if v["response"]["request_id"] == "init" => send(
                    &mut stdin,
                    serde_json::json!({"type": "user", "session_id": "",
                        "parent_tool_use_id": null,
                        "message": {"role": "user", "content": [{"type": "text", "text": prompt}]}}),
                ),
                Some("control_request") => {
                    let reply = match v["request"]["subtype"].as_str() {
                        Some("can_use_tool") => {
                            serde_json::json!({"behavior": "allow", "updatedInput": v["request"]["input"]})
                        }
                        _ => serde_json::json!({}),
                    };
                    send(
                        &mut stdin,
                        serde_json::json!({"type": "control_response", "response": {"subtype": "success",
                            "request_id": v["request_id"], "response": reply}}),
                    );
                }
                Some("result") => {
                    result = line;
                    break;
                }
                _ => {}
            }
        }
        drop(stdin);
        let code = wait_or_kill(&mut child, Duration::from_secs(10));
        Run {
            code,
            stdout: result,
        }
    }
}

fn wait_or_kill(child: &mut std::process::Child, limit: Duration) -> Option<i32> {
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s.code();
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn session_id(run: &Run) -> String {
    let v: Value = serde_json::from_str(run.stdout.trim()).unwrap_or_default();
    v["session_id"].as_str().unwrap_or_default().to_string()
}

/// One scenario's runs and the range of recorded requests it produced.
struct Scenario {
    name: String,
    group: &'static str,
    runs: Vec<Run>,
    requests: std::ops::Range<usize>,
}

/// Every scenario against one base URL. `count` reports how many requests
/// the recording stub has seen so far (phase 1); phase 2 passes a constant.
fn scenarios(
    bin: &Path,
    root: &Path,
    base_url: &str,
    key: &str,
    count: &dyn Fn() -> usize,
) -> Vec<Scenario> {
    let mut out: Vec<Scenario> = Vec::new();
    let mut record = |name: String, group: &'static str, f: &mut dyn FnMut() -> Vec<Run>| {
        let before = count();
        let runs = f();
        out.push(Scenario {
            name,
            group,
            runs,
            requests: before..count(),
        });
    };
    for login in [Login::ApiKey, Login::BearerToken] {
        let env = Env {
            bin,
            dir: root.join(format!("{login:?}")),
            base_url,
            login,
            key,
        };
        let tool_prompt = format!("{TOOL_MARKER}: run the probe command.");
        let mut sid = String::new();
        record(format!("{login:?}/plain"), "base", &mut || {
            vec![env.print(MODEL, &["Reply with one word."])]
        });
        record(format!("{login:?}/tool"), "base", &mut || {
            // `--allowedTools` takes several values, so bind it with `=`.
            let r = env.print(MODEL, &["--allowedTools=Bash", &tool_prompt]);
            sid = session_id(&r);
            vec![r]
        });
        if !sid.is_empty() {
            record(format!("{login:?}/resume"), "base", &mut || {
                vec![env.print(MODEL, &["--resume", &sid, "Say done."])]
            });
            record(format!("{login:?}/compact"), "base", &mut || {
                vec![env.print(MODEL, &["--resume", &sid, "/compact"])]
            });
        }
        record(format!("{login:?}/sdk"), "sdk", &mut || {
            vec![env.sdk(&tool_prompt)]
        });
    }
    let env = Env {
        bin,
        dir: root.join("extra"),
        base_url,
        login: Login::ApiKey,
        key,
    };
    record("subagent".into(), "subagent", &mut || {
        vec![env.print(
            MODEL,
            &[
                "--allowedTools=Task,Agent",
                &format!("{SUBAGENT_MARKER}: delegate."),
            ],
        )]
    });
    for model in BIG_MODELS {
        let mut sid = String::new();
        record(format!("{model}/tool"), "model", &mut || {
            let r = env.print(
                model,
                &[
                    "--allowedTools=Bash",
                    &format!("{TOOL_MARKER}: run the probe command."),
                ],
            );
            sid = session_id(&r);
            vec![r]
        });
        // Without a session to resume, this fails the test by its exit code.
        record(format!("{model}/compact"), "compact", &mut || {
            vec![env.print(model, &["--resume", &sid, "/compact"])]
        });
    }
    let png = env.dir.join("work").join("probe.png");
    std::fs::create_dir_all(png.parent().unwrap()).unwrap();
    std::fs::write(&png, PNG).unwrap();
    record("image".into(), "image", &mut || {
        let prompt = format!("Look at {IMAGE_MARKER}{}", png.display());
        vec![env.print(MODEL, &["--allowedTools=Read", &prompt])]
    });
    record("autocompact".into(), "autocompact", &mut || {
        let first = env.print(MODEL, &[&format!("{HIGH_USAGE_MARKER}: say hi.")]);
        let sid = session_id(&first);
        let second = env.print(MODEL, &["--resume", &sid, "Say done."]);
        vec![first, second]
    });
    record("tool-search".into(), "tool-search", &mut || {
        let prompt = format!("{TOOL_SEARCH_MARKER}: load the tool.");
        let first = env.print(MODEL, &[&prompt]);
        let sid = session_id(&first);
        let second = env.print(MODEL, &["--resume", &sid, "Say done."]);
        let third = env.print(MODEL, &["--resume", &sid, "/compact"]);
        vec![first, second, third]
    });
    out
}

/// Everything observed across a set of captured requests.
#[derive(Default, Debug, Clone)]
struct Shape {
    requests: usize,
    routes: BTreeSet<String>,
    header_names: BTreeSet<String>,
    anthropic_headers: BTreeMap<String, BTreeSet<String>>,
    betas: BTreeSet<String>,
    fields: BTreeSet<String>,
    models: BTreeSet<String>,
    tool_types: BTreeSet<String>,
    tool_names: BTreeSet<String>,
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
        let Some(o) = body.as_object() else { continue };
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
            if let Some(n) = t["name"].as_str() {
                s.tool_names.insert(n.to_string());
            }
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
    s
}

fn set(s: &BTreeSet<String>) -> Vec<String> {
    s.iter().cloned().collect()
}

fn shape_json(shape: &Shape) -> Value {
    serde_json::json!({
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

/// What `s` has that `base` does not, for each policy-relevant dimension.
fn added(s: &Shape, base: &Shape) -> Value {
    let diff =
        |a: &BTreeSet<String>, b: &BTreeSet<String>| a.difference(b).cloned().collect::<Vec<_>>();
    let ah = |x: &Shape| x.anthropic_headers.keys().cloned().collect::<BTreeSet<_>>();
    serde_json::json!({
        "requests": s.requests,
        "routes": diff(&s.routes, &base.routes),
        "header_names": diff(&s.header_names, &base.header_names),
        "anthropic_headers": diff(&ah(s), &ah(base)),
        "betas": diff(&s.betas, &base.betas),
        "fields": diff(&s.fields, &base.fields),
        "models": set(&s.models),
        "tool_types": diff(&s.tool_types, &base.tool_types),
        "tool_names": diff(&s.tool_names, &base.tool_names),
        "block_types": diff(&s.block_types, &base.block_types),
        "source_types": diff(&s.source_types, &base.source_types),
        "roles": diff(&s.roles, &base.roles),
    })
}

fn runs_json(scenarios: &[Scenario]) -> Value {
    Value::Array(
        scenarios
            .iter()
            .map(|s| {
                serde_json::json!({
                    "scenario": s.name,
                    "requests": s.requests.len(),
                    "exits": s.runs.iter().map(|r| r.code).collect::<Vec<_>>(),
                    "answered": s.runs.iter().all(|r| r.stdout.contains("capture-ok")),
                })
            })
            .collect(),
    )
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
    let count = || direct.seen().len();
    let captured = scenarios(
        &bin,
        &work.path().join("direct"),
        &url,
        key.expose(),
        &count,
    );
    let seen = direct.seen();
    let of = |pred: &dyn Fn(&Scenario) -> bool| -> Shape {
        let picked: Vec<Seen> = captured
            .iter()
            .filter(|s| pred(s))
            .flat_map(|s| seen[s.requests.clone()].to_vec())
            .collect();
        analyse(&picked)
    };
    let all = analyse(&seen);
    let base = of(&|s| s.group == "base");
    let groups = [
        "sdk",
        "subagent",
        "model",
        "compact",
        "image",
        "autocompact",
        "tool-search",
    ];
    let report = serde_json::json!({
        "runs": runs_json(&captured),
        "all": shape_json(&all),
        "base": shape_json(&base),
        "added_by": groups.iter().map(|g| (g.to_string(), added(&of(&|s| s.group == *g), &base)))
            .collect::<BTreeMap<_, _>>(),
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    std::fs::write(out_dir.join("claude-code-capture.json"), &text).unwrap();
    println!("{text}");
    // Otherwise the scenario did not load a tool, and phase 2 shows nothing
    // about it.
    assert!(
        of(&|s| s.group == "tool-search")
            .block_types
            .contains("tool_reference"),
        "the tool-search scenario sent no tool_reference"
    );
    // The recorded shape that `tests/claude_code_profile.rs` checks on every
    // run must still cover what this binary sends.
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/claude-code-2.1.322.json")).unwrap();
    let recorded = |k: &str| -> BTreeSet<String> {
        fixture[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    };
    for (k, now) in [
        ("routes", &all.routes),
        ("header_names", &all.header_names),
        ("betas", &all.betas),
        ("fields", &all.fields),
        ("tool_types", &all.tool_types),
        ("block_types", &all.block_types),
        ("source_types", &all.source_types),
    ] {
        let known = recorded(k);
        let new: Vec<_> = now.difference(&known).collect();
        assert!(
            new.is_empty(),
            "{k} not in tests/fixtures/claude-code-2.1.322.json: {new:?}; re-record it from {}",
            out_dir.join("claude-code-capture.json").display()
        );
    }
    for s in &captured {
        for r in &s.runs {
            assert_eq!(
                r.code,
                Some(0),
                "{} did not complete against the stub",
                s.name
            );
        }
    }

    // Phase 2: the same scenarios through the relay with the profile.
    let upstream = Stub::start();
    upstream.set(Mode::Model);
    let stand_in = StandIn::generate().unwrap();
    let cred = mitzo_relay::Credential::enrol(
        mitzo_relay::CredentialKind::AnthropicApiKey,
        API_KEY_SECRET.as_bytes(),
        None,
        std::time::SystemTime::now(),
    )
    .unwrap();
    let models: Vec<&str> = all.models.iter().map(String::as_str).collect();
    let policy = RequestPolicy::new(&models).apply(&policy::CLAUDE_CODE_2_1_322);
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
    let relayed = scenarios(
        &bin,
        &work.path().join("relay"),
        &url,
        stand_in.expose(),
        &|| 0,
    );
    std::thread::sleep(Duration::from_millis(300));
    let refused: Vec<_> = log
        .records()
        .into_iter()
        .filter(|r| r.outcome != Outcome::Forwarded)
        .collect();
    let summary = serde_json::json!({
        "models_allowed": models,
        "relayed_runs": relayed.iter().map(|s| serde_json::json!({"scenario": s.name,
            "exits": s.runs.iter().map(|r| r.code).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "forwarded": relay.forwarded(),
        "refused": refused.iter().map(|r| serde_json::json!({"method": r.method, "path": r.path,
            "status": r.status, "outcome": r.outcome.code()})).collect::<Vec<_>>(),
    });
    let text = serde_json::to_string_pretty(&summary).unwrap();
    std::fs::write(out_dir.join("claude-code-relay-proof.json"), &text).unwrap();
    println!("{text}");
    assert!(
        refused.is_empty(),
        "the profile refused part of a Claude Code turn"
    );
    for s in &relayed {
        for r in &s.runs {
            assert_eq!(
                r.code,
                Some(0),
                "{} did not complete through the relay",
                s.name
            );
        }
    }
}
