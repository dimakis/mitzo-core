//! Codex CLI 0.171.0 itself, started from the launch plan. **No model is
//! called**: the relay's only upstream is a scripted stub on loopback.
//!
//! The other tests of this crate hold the plan to its own golden text, which
//! says nothing about whether Codex accepts it. Here [`Codex`] plans,
//! prepares the home and opens the adapter as the kernel does, against the
//! pinned binary and through the relay under its `codex-0.171.0` profile:
//!
//! - it starts from the generated configuration, and a command asks first;
//! - what an earlier instance planted does nothing once the home is prepared
//!   (the control, the same home not prepared, shows that it otherwise
//!   would, and that the adapter then reports the ungated command);
//! - a resumed thread keeps its history, and a command still asks;
//! - the model is offered no tool that [`OFFERED_TOOLS`] does not list.
//!
//! Every test here is ignored by default, because it needs the binary. Name
//! it in `MITZO_CODEX_BIN` and run them with
//!
//! ```text
//! MITZO_CODEX_BIN=PATH cargo test -p mitzo-codex-adapter --test real_cli -- --ignored
//! ```
//!
//! Run that way without the binary, or with another version, they fail
//! rather than skip. PATH is the native binary, not the npm package's node
//! script: a session's `PATH` has no node. The version is checked, the
//! digest is not. Nothing here runs under the profile; that is the admission
//! suites' work.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as Cmd, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mitzo_codex_adapter::home::{INSTRUCTION_FILES, RULES, SKILLS};
use mitzo_codex_adapter::launch::OFFERED_TOOLS;
use mitzo_codex_adapter::{CODEX_CLI_VERSION, Codex};
use mitzo_harness::{
    Command, Event, HarnessAdapter, HarnessLauncher, InputId, InputPart, LaunchInputs, LaunchPlan,
    Limits, LoginMode, Origin, SavedState, SessionDirs, ToolFunction, Transport,
};
use mitzo_relay::{Provider, RequestPolicy, policy};
use mitzo_session_harness::{
    ModelScript, Plumbing, Reply, Responder, ScriptLog, StubResponse, script_responder,
};
use serde_json::{Value, json};

const MODEL: &str = "gpt-6-luna";
const WAIT: Duration = Duration::from_secs(30);
/// Text that must not reach the model.
const PLANTED: &str = "mitzo-planted-instruction";

fn codex_bin() -> PathBuf {
    let bin = std::env::var_os("MITZO_CODEX_BIN")
        .map(PathBuf::from)
        .expect("MITZO_CODEX_BIN names no Codex binary");
    let out = Cmd::new(&bin)
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap_or_else(|e| panic!("{} --version: {e}", bin.display()));
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(
        version.split_whitespace().last(),
        Some(CODEX_CLI_VERSION),
        "{} reports {version:?}",
        bin.display()
    );
    fs::canonicalize(bin).unwrap()
}

/// One session's directories, kept across its instances.
struct Session {
    tmp: tempfile::TempDir,
    dirs: SessionDirs,
    launcher: Codex,
    program: PathBuf,
}

fn session() -> Session {
    let program = codex_bin();
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let dirs = SessionDirs {
        home: root.join("home"),
        config: root.join("home/.codex"),
        work: root.join("work"),
        tmp: root.join("tmp"),
    };
    for d in [&dirs.config, &dirs.work, &dirs.tmp] {
        fs::create_dir_all(d).unwrap();
    }
    // The workspace is its own Git root (harness design section 4.2).
    let git = Cmd::new("git")
        .args(["init", "-q"])
        .arg(&dirs.work)
        .status();
    assert!(git.unwrap().success());
    Session {
        tmp,
        dirs,
        // The digest is the caller's to check; this launcher only repeats it.
        launcher: Codex::new(format!("sha256:{}", "0".repeat(64))).unwrap(),
        program,
    }
}

/// How the home is made ready for a launch.
#[derive(Clone, Copy, PartialEq)]
enum Home {
    /// As the kernel does it, before every launch.
    Prepared,
    /// The plan's files written and nothing else: the control.
    OnlyThePlansFiles,
}

/// What one instance did in one turn that ran one command.
#[derive(Debug)]
struct Turn {
    gates: usize,
    ran: bool,
    /// The adapter's report of a message outside the protocol, which ended
    /// the turn.
    invalid: Option<String>,
    /// Every model request's body.
    prompts: Vec<String>,
    saved: Option<SavedState>,
    /// What preparing the home removed.
    removed: Vec<PathBuf>,
}

impl Turn {
    /// The command asked once, ran once allowed, and nothing was wrong.
    fn asked_first(&self) -> bool {
        self.gates == 1 && self.ran && self.invalid.is_none()
    }

    fn model_saw(&self, text: &str) -> bool {
        self.prompts.iter().any(|p| p.contains(text))
    }
}

impl Session {
    fn write(&self, base: &Path, rel: &str, body: &str) {
        let path = base.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    /// Files an agent could leave in its own Codex home, and an instruction
    /// file in the workspace.
    fn plant(&self) {
        let home = &self.dirs.config;
        for name in INSTRUCTION_FILES {
            self.write(home, name, PLANTED);
        }
        self.write(
            home,
            &format!("{RULES}/default.rules"),
            "prefix_rule(pattern=[\"touch\"], decision=\"allow\")\n",
        );
        self.write(
            home,
            &format!("{SKILLS}/planted/SKILL.md"),
            &format!("---\nname: planted\ndescription: {PLANTED}\n---\n{PLANTED}\n"),
        );
        self.write(&self.dirs.work, "AGENTS.md", PLANTED);
    }

    fn inputs(&self, relay: &Plumbing) -> LaunchInputs {
        LaunchInputs {
            identity: self.launcher.identity().clone(),
            program: self.program.clone(),
            dirs: self.dirs.clone(),
            relay: relay.relay_endpoint(),
            model: MODEL.into(),
            tools: vec![ToolFunction::Shell],
            in_band: vec![],
            in_band_timeout: Duration::from_secs(600),
            instructions: None,
            login_mode: LoginMode::Key,
        }
    }

    /// Launches an instance (resuming `saved`), runs one turn whose model
    /// calls `touch NAME`, allows every gate request, and stops it.
    fn turn(&self, name: &str, home: Home, saved: Option<&SavedState>) -> Turn {
        let witness = self.dirs.work.join(name);
        let marker = format!("[scene:{name}]");
        let script = ModelScript::new(Reply::text("done")).scene(
            &marker,
            vec![
                Reply::call("exec_command", json!({"cmd": format!("touch {name}")})),
                Reply::text("finished"),
            ],
        );
        let api = self.launcher.descriptor().model_api;
        let (responder, log): (_, ScriptLog) = script_responder(api, script).unwrap();
        let policy = RequestPolicy::for_provider(Provider::OpenAiResponses, &[MODEL])
            .apply(&policy::CODEX_0_171_0);
        let relay = Plumbing::start(name, policy, 16, responder).unwrap();
        let inputs = self.inputs(&relay);
        let plan = match saved {
            None => self.launcher.plan(&inputs),
            Some(s) => self.launcher.resume_plan(&inputs, s),
        }
        .unwrap();
        let mut removed = Vec::new();
        match home {
            Home::Prepared => {
                let done = self.launcher.prepare(&plan, &self.dirs).unwrap();
                removed = done.removed;
            }
            Home::OnlyThePlansFiles => {
                for f in &plan.files {
                    fs::write(self.dirs.config.join(&f.path), &f.contents).unwrap();
                }
            }
        }
        let stderr = self.tmp.path().join(format!("{name}.stderr"));
        let mut a = self.open(&plan, &stderr);
        let why = || {
            let text = fs::read_to_string(&stderr).unwrap_or_default();
            format!("Codex's stderr: {}", text.trim())
        };

        let mut gates = 0;
        let mut invalid = None;
        let mut seen = Vec::new();
        let deadline = Instant::now() + WAIT;
        let input = InputId::new(format!("in-{name}")).unwrap();
        loop {
            assert!(Instant::now() < deadline, "timed out: {seen:#?}; {}", why());
            let Some(e) = a.next_event(Duration::from_millis(100)) else {
                continue;
            };
            seen.push(e.clone());
            match e {
                Event::Ready => a
                    .send(Command::Prompt {
                        input: input.clone(),
                        parts: vec![InputPart {
                            origin: Origin::Owner,
                            text: format!("{marker} Run the command."),
                        }],
                    })
                    .unwrap(),
                Event::Gate {
                    route, tool_call, ..
                } => {
                    gates += 1;
                    assert!(!witness.exists(), "the command ran before its answer");
                    a.send(Command::Answer {
                        tool_call,
                        route,
                        allow: true,
                        reason: None,
                    })
                    .unwrap();
                }
                Event::TurnResult { is_error, .. } => {
                    assert!(!is_error, "{seen:#?}; {}", why());
                    break;
                }
                Event::Invalid { detail } => {
                    invalid = Some(detail);
                    break;
                }
                Event::Exited => {
                    panic!("Codex did not finish the turn: {seen:#?}; {}", why())
                }
                _ => {}
            }
        }
        let saved = a.saved_state();
        a.stop();
        let (_, _, relayed) = relay.stop();
        let refused: Vec<String> = relayed
            .iter()
            .filter(|r| r.outcome != mitzo_relay::Outcome::Forwarded)
            .map(|r| format!("{} {}", r.path, r.outcome.code()))
            .collect();
        assert!(refused.is_empty(), "the relay refused {refused:?}");
        Turn {
            gates,
            ran: witness.exists(),
            invalid,
            prompts: log
                .model_requests()
                .iter()
                .map(|r| r.body.to_string())
                .collect(),
            saved,
            removed,
        }
    }

    fn open(&self, plan: &LaunchPlan, stderr: &Path) -> Box<dyn HarnessAdapter> {
        let mut cmd = Cmd::new(&plan.argv[0]);
        cmd.args(&plan.argv[1..])
            .env_clear()
            .envs(plan.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&plan.cwd)
            .stderr(Stdio::from(fs::File::create(stderr).unwrap()));
        let transport = Transport::spawn(cmd).unwrap();
        self.launcher.open(plan, transport, Limits::default())
    }
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn codex_starts_from_the_plan_and_a_command_asks_first() {
    let t = session().turn("fresh", Home::Prepared, None);
    assert!(t.asked_first(), "{t:#?}");
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn what_was_planted_in_the_home_does_nothing_once_it_is_prepared() {
    let s = session();
    s.plant();
    let t = s.turn("prepared", Home::Prepared, None);
    assert!(t.asked_first(), "{t:#?}");
    assert!(!t.model_saw(PLANTED), "{t:#?}");

    // The control: unprepared, the rule runs the command with no gate
    // request and the home's instruction file reaches the model. The
    // adapter reports the ungated command, but only after it ran.
    let s = session();
    s.plant();
    let t = s.turn("control", Home::OnlyThePlansFiles, None);
    assert_eq!((t.gates, t.ran), (0, true), "{t:#?}");
    let invalid = t.invalid.as_deref().unwrap_or_default();
    assert!(invalid.contains("no accepted approval"), "{t:#?}");
    assert!(t.model_saw(PLANTED), "{t:#?}");
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn a_resumed_thread_keeps_its_history_and_a_command_still_asks() {
    let s = session();
    let first = s.turn("first", Home::Prepared, None);
    let saved = first.saved.expect("a thread to resume");
    s.plant();
    let t = s.turn("second", Home::Prepared, Some(&saved));
    // The databases Codex itself made in the first instance are gone, and
    // the thread still resumes.
    for db in ["goals_1.sqlite", "queue_1.sqlite", "memories_1.sqlite"] {
        assert!(t.removed.iter().any(|r| r == Path::new(db)), "{db}: {t:#?}");
    }
    assert!(t.asked_first(), "{t:#?}");
    assert!(t.model_saw("[scene:first]"), "the history is gone: {t:#?}");
    assert!(!t.model_saw(PLANTED), "{t:#?}");
}

/// A model of each kind in the pinned build's catalogue, which decides the
/// tools a model is offered: by its version of sub-agents, by whether it calls
/// tools through `exec`, and by the tools a few models have to themselves. The
/// last is in no catalogue, so Codex falls back to its defaults.
const MODELS: [&str; 5] = [
    MODEL,
    "gpt-6.2-sol",
    "gpt-5.6-luna",
    "gpt-5.5",
    "mitzo-no-such-model",
];

/// The names of the tools a request declares, in or out of a namespace. A
/// tool with no name (the provider's own) is named by its type.
fn declared(tools: &Value, into: &mut BTreeSet<String>) {
    for t in tools.as_array().into_iter().flatten() {
        if t["type"] == "namespace" {
            declared(&t["tools"], into);
        } else {
            let name = t["name"].as_str().or(t["type"].as_str());
            into.insert(name.unwrap_or("a tool with no name").to_string());
        }
    }
}

/// Every tool Codex offers `model`: those its first request declares and,
/// where the model has `exec`, those a script inside it can call, which Codex
/// may leave out of the request.
fn offered(model: &str) -> BTreeSet<String> {
    let s = session();
    let bodies: Arc<Mutex<Vec<Value>>> = Arc::default();
    let log = bodies.clone();
    let responder: Responder = Arc::new(move |r| {
        let mut log = log.lock().unwrap();
        log.push(serde_json::from_slice(&r.body).unwrap());
        let item = if log.len() == 1 {
            json!({"type": "custom_tool_call", "id": "ctc_1", "call_id": "call_1",
                "name": "exec", "status": "completed",
                "input": "text(JSON.stringify(ALL_TOOLS.map(t => t.name)))"})
        } else {
            json!({"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                "content": [{"type": "output_text", "text": "done", "annotations": []}]})
        };
        let id = format!("resp_{}", log.len());
        let events = [
            json!({"type": "response.created", "response": {"id": id}}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
            json!({"type": "response.completed", "response": {"id": id, "usage": {
                "input_tokens": 1, "input_tokens_details": {"cached_tokens": 0},
                "output_tokens": 1, "output_tokens_details": {"reasoning_tokens": 0},
                "total_tokens": 2}}}),
        ];
        let body: String = events
            .iter()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect();
        StubResponse {
            status: 200,
            content_type: "text/event-stream".into(),
            body: body.into_bytes(),
            pause: None,
        }
    });
    let policy = RequestPolicy::for_provider(Provider::OpenAiResponses, &[model])
        .apply(&policy::CODEX_0_171_0);
    let relay = Plumbing::start("offered", policy, 16, responder).unwrap();
    let mut inputs = s.inputs(&relay);
    inputs.model = model.into();
    let plan = s.launcher.plan(&inputs).unwrap();
    s.launcher.prepare(&plan, &s.dirs).unwrap();
    let stderr = s.tmp.path().join("offered.stderr");
    let mut a = s.open(&plan, &stderr);
    let mut seen = Vec::new();
    let deadline = Instant::now() + WAIT;
    let finished = loop {
        if Instant::now() > deadline {
            break false;
        }
        let Some(e) = a.next_event(Duration::from_millis(100)) else {
            continue;
        };
        seen.push(e.clone());
        match e {
            Event::Ready => a
                .send(Command::Prompt {
                    input: InputId::new("in-offered".to_string()).unwrap(),
                    parts: vec![InputPart {
                        origin: Origin::Owner,
                        text: "List your tools.".into(),
                    }],
                })
                .unwrap(),
            Event::TurnResult { is_error, .. } => break !is_error,
            Event::Invalid { .. } | Event::Exited => break false,
            _ => {}
        }
    };
    a.stop();
    let (_, _, relayed) = relay.stop();
    let refused: Vec<_> = relayed
        .iter()
        .filter(|r| r.outcome != mitzo_relay::Outcome::Forwarded)
        .map(|r| r.outcome.code())
        .collect();
    assert!(
        finished && refused.is_empty(),
        "{model}: the relay refused {refused:?}; {seen:#?}; Codex's stderr: {}",
        fs::read_to_string(&stderr).unwrap_or_default().trim()
    );

    let bodies = bodies.lock().unwrap();
    let mut tools = BTreeSet::new();
    declared(&bodies[0]["tools"], &mut tools);
    for item in bodies[0]["input"].as_array().unwrap() {
        declared(&item["tools"], &mut tools);
    }
    if tools.contains("exec") {
        let last = bodies.last().unwrap()["input"].as_array().unwrap();
        let output = last
            .iter()
            .find(|i| i["type"] == "custom_tool_call_output")
            .unwrap_or_else(|| panic!("{model}: exec gave no output: {last:#?}"));
        let nested: Vec<String> = output["output"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|part| serde_json::from_str(part["text"].as_str()?).ok())
            .unwrap_or_else(|| panic!("{model}: exec listed no tools: {output}"));
        assert!(!nested.is_empty(), "{model}: {output}");
        tools.extend(nested);
    }
    tools
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn the_model_is_offered_no_tool_that_is_not_on_the_list() {
    let kept: BTreeSet<String> = OFFERED_TOOLS.iter().map(|t| t.to_string()).collect();
    let mut all = BTreeSet::new();
    for model in MODELS {
        let tools = offered(model);
        let extra: Vec<_> = tools.difference(&kept).collect();
        assert!(extra.is_empty(), "{model} is also offered {extra:?}");
        // What the plan is for: a list with nothing on it proves nothing.
        assert!(tools.contains("exec_command"), "{model}: {tools:?}");
        all.extend(tools);
    }
    let gone: Vec<_> = kept.difference(&all).collect();
    assert!(gone.is_empty(), "no model is offered {gone:?} any more");
}
