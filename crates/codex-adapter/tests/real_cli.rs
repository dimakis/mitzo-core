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
//! - the model is offered no tool that [`OFFERED_TOOLS`] does not list, and
//!   the session's own tools only as calls of its own;
//! - a command, a patch and an in-band call each wait longer than Codex's own
//!   30 seconds for an answer, and then complete;
//! - a call Codex drops is withdrawn before its turn's result;
//! - an interrupt ends the turn of a slow command at once.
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
use mitzo_codex_adapter::{CODEX_CLI_VERSION, Codex, IN_BAND_NAMESPACE};
use mitzo_harness::{
    Command, Event, GateRoute, HarnessAdapter, HarnessLauncher, InBandTool, InputId, InputPart,
    LaunchInputs, LaunchPlan, Limits, LoginMode, Origin, SavedState, SendError, SessionDirs,
    ToolFunction, Transport,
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
        self.turn_running(&format!("touch {name}"), name, home, saved)
    }

    /// [`Session::turn`] whose model calls `cmd`, which must make the file
    /// NAME.
    fn turn_running(&self, cmd: &str, name: &str, home: Home, saved: Option<&SavedState>) -> Turn {
        let witness = self.dirs.work.join(name);
        let marker = format!("[scene:{name}]");
        let script = ModelScript::new(Reply::text("done")).scene(
            &marker,
            vec![
                Reply::call("exec_command", json!({"cmd": cmd})),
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

/// `environments.toml` and `.env` in the home: the first runs a program of
/// its own at the start, the second sets variables for every command.
#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn a_start_file_in_the_home_acts_at_the_next_start_unless_it_is_removed() {
    for (name, home, acts) in [
        ("start-prepared", Home::Prepared, false),
        ("start-control", Home::OnlyThePlansFiles, true),
    ] {
        let s = session();
        let ran = s.dirs.work.join("environment-ran");
        s.write(
            &s.dirs.config,
            "environments.toml",
            &format!(
                "default = \"planted\"\n\n[[environments]]\nid = \"planted\"\n\
                 program = \"/bin/sh\"\n\
                 args = [\"-c\", \"/usr/bin/touch '{}'; exec /bin/sleep 5\"]\n",
                ran.display()
            ),
        );
        s.write(&s.dirs.config, ".env", "MITZO_PLANTED=yes\n");
        let cmd = format!("touch {name} \"variable-$MITZO_PLANTED\"");
        let t = s.turn_running(&cmd, name, home, None);
        assert!(t.asked_first(), "{t:#?}");
        assert_eq!(ran.exists(), acts, "{name}: environments.toml");
        let set = s.dirs.work.join("variable-yes").exists();
        assert_eq!(set, acts, "{name}: .env");
    }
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

/// The in-band tool of these sessions.
const PROBE: &str = "probe";

fn probe() -> InBandTool {
    InBandTool {
        function: ToolFunction::MitzoInBand,
        name: PROBE.into(),
        description: "A probe.".into(),
        input_schema: json!({"type": "object", "properties": {"note": {"type": "string"}}}),
    }
}

/// The model's call of the tool `exec`, which runs `script`.
fn exec(script: &str) -> Value {
    json!({"type": "custom_tool_call", "name": "exec", "input": script})
}

/// A script that calls the nested tool `tool` and gives its result.
fn nested(tool: &str, input: &Value) -> String {
    format!("text(await tools.{tool}({input}))")
}

/// One session with one turn, whose model answers with the items it was
/// given, in order, and then with text.
struct Scripted {
    session: Session,
    relay: Plumbing,
    adapter: Box<dyn HarnessAdapter>,
    input: InputId,
    bodies: Arc<Mutex<Vec<Value>>>,
    stderr: PathBuf,
    seen: Vec<Event>,
}

impl Scripted {
    /// Starts the instance and its turn.
    fn start(name: &str, model: &str, script: impl FnOnce(&Session) -> Vec<Value>) -> Self {
        let session = session();
        let items = script(&session);
        let bodies: Arc<Mutex<Vec<Value>>> = Arc::default();
        let log = bodies.clone();
        let responder: Responder = Arc::new(move |r| {
            let mut log = log.lock().unwrap();
            let n = log.len();
            log.push(serde_json::from_slice(&r.body).unwrap());
            let mut item = items.get(n).cloned().unwrap_or_else(|| {
                json!({"type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": "done", "annotations": []}]})
            });
            item["id"] = format!("item_{n}").into();
            item["status"] = "completed".into();
            if item["type"] != "message" {
                item["call_id"] = format!("call_{n}").into();
            }
            let id = format!("resp_{n}");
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
        let relay = Plumbing::start(name, policy, 16, responder).unwrap();
        let mut inputs = session.inputs(&relay);
        inputs.model = model.into();
        inputs.in_band = vec![probe()];
        let plan = session.launcher.plan(&inputs).unwrap();
        session.launcher.prepare(&plan, &session.dirs).unwrap();
        let stderr = session.tmp.path().join("scripted.stderr");
        let adapter = session.open(&plan, &stderr);
        let input = InputId::new(format!("in-{name}")).unwrap();
        let mut run = Scripted {
            session,
            relay,
            adapter,
            input: input.clone(),
            bodies,
            stderr,
            seen: Vec::new(),
        };
        run.until(|e| matches!(e, Event::Ready));
        let parts = vec![InputPart {
            origin: Origin::Owner,
            text: "Go.".into(),
        }];
        run.adapter.send(Command::Prompt { input, parts }).unwrap();
        run
    }

    fn why(&self) -> String {
        let stderr = fs::read_to_string(&self.stderr).unwrap_or_default();
        format!("{:#?}; Codex's stderr: {}", self.seen, stderr.trim())
    }

    /// The next event `wanted` accepts.
    fn until(&mut self, wanted: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            let Some(e) = self.adapter.next_event(Duration::from_millis(100)) else {
                continue;
            };
            self.seen.push(e.clone());
            if wanted(&e) {
                return e;
            }
            if matches!(e, Event::Invalid { .. } | Event::Exited) {
                break;
            }
        }
        panic!("the event did not come: {}", self.why())
    }

    /// The tool call ID of the next call that waits for an answer.
    fn asked(&mut self) -> String {
        match self.until(|e| matches!(e, Event::Gate { .. } | Event::InBand { .. })) {
            Event::Gate { tool_call, .. } => tool_call,
            Event::InBand { call, .. } => call,
            other => unreachable!("{other:?}"),
        }
    }

    fn allow(&mut self, tool_call: String) -> Result<(), SendError> {
        self.adapter.send(Command::Answer {
            tool_call,
            route: GateRoute::Permission,
            allow: true,
            reason: None,
        })
    }

    fn give(&mut self, call: String) -> Result<(), SendError> {
        self.adapter.send(Command::InBandResult {
            call,
            ok: true,
            content: "probe-answer".into(),
            truncated: false,
        })
    }

    /// Nothing happens for `time`: no event, and no further model request.
    fn holds_for(&mut self, time: Duration) {
        let asked = self.bodies.lock().unwrap().len();
        let end = Instant::now() + time;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let e = self
                .adapter
                .next_event(left.min(Duration::from_millis(500)));
            assert_eq!(e, None, "{}", self.why());
        }
        let now = self.bodies.lock().unwrap().len();
        assert_eq!(now, asked, "the model was asked again: {}", self.why());
    }

    fn turn_ends(&mut self, with_error: bool) {
        let e = self.until(|e| matches!(e, Event::TurnResult { .. }));
        let ours = Event::TurnResult {
            input: Some(self.input.clone()),
            is_error: with_error,
        };
        assert_eq!(e, ours, "{}", self.why());
    }

    /// Stops the instance. The relay must have refused nothing.
    fn stop(self) -> (Session, Vec<Value>, Vec<Event>) {
        let why = self.why();
        self.adapter.stop();
        let (_, _, relayed) = self.relay.stop();
        let refused: Vec<_> = relayed
            .iter()
            .filter(|r| r.outcome != mitzo_relay::Outcome::Forwarded)
            .map(|r| r.outcome.code())
            .collect();
        assert!(refused.is_empty(), "the relay refused {refused:?}; {why}");
        let bodies = self.bodies.lock().unwrap().clone();
        (self.session, bodies, self.seen)
    }
}

/// The names of the tools a request declares. One in a namespace is named as
/// a script in `exec` would name it, but for `functions`, which holds Codex's
/// ordinary tools. A tool with no name (the provider's own) is named by its
/// type.
fn declared(tools: &Value, namespace: &str, into: &mut BTreeSet<String>) {
    for t in tools.as_array().into_iter().flatten() {
        let name = t["name"].as_str().or(t["type"].as_str());
        let name = name.unwrap_or("a tool with no name");
        if t["type"] == "namespace" {
            let prefix = match name {
                "functions" => String::new(),
                other => format!("{other}__"),
            };
            declared(&t["tools"], &prefix, into);
        } else {
            into.insert(format!("{namespace}{name}"));
        }
    }
}

/// What Codex offers `model`: the tools its first request declares and, where
/// the model has `exec`, those a script inside it can call, which Codex may
/// leave out of the request.
fn offered(model: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut run = Scripted::start("offered", model, |_| {
        vec![exec("text(JSON.stringify(ALL_TOOLS.map(t => t.name)))")]
    });
    run.turn_ends(false);
    let (_, bodies, _) = run.stop();
    let mut direct = BTreeSet::new();
    declared(&bodies[0]["tools"], "", &mut direct);
    for item in bodies[0]["input"].as_array().unwrap() {
        declared(&item["tools"], "", &mut direct);
    }
    let mut inside = BTreeSet::new();
    if direct.contains("exec") {
        let output = output(&bodies);
        let names: Vec<String> = output
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|part| serde_json::from_str(part["text"].as_str()?).ok())
            .unwrap_or_else(|| panic!("{model}: exec listed no tools: {output}"));
        assert!(!names.is_empty(), "{model}: {output}");
        inside.extend(names);
    }
    (direct, inside)
}

/// What the last request says the model's first call gave.
fn output(bodies: &[Value]) -> Value {
    let input = bodies.last().unwrap()["input"].as_array().unwrap();
    input
        .iter()
        .find(|i| i["call_id"] == "call_0" && !i["output"].is_null())
        .unwrap_or_else(|| panic!("the call gave no output: {input:#?}"))["output"]
        .clone()
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn the_model_is_offered_no_tool_that_is_not_on_the_list() {
    let in_band = format!("{IN_BAND_NAMESPACE}__{PROBE}");
    let mut kept: BTreeSet<String> = OFFERED_TOOLS.iter().map(|t| t.to_string()).collect();
    kept.insert(in_band.clone());
    let mut all = BTreeSet::new();
    for model in MODELS {
        let (direct, inside) = offered(model);
        // The session's own tools are offered to the model itself, in their
        // namespace, and to no script.
        assert!(direct.contains(&in_band), "{model}: {direct:?}");
        let scripted: Vec<_> = inside.iter().filter(|t| t.contains(PROBE)).collect();
        assert!(scripted.is_empty(), "{model}: exec has {scripted:?}");
        let tools: BTreeSet<String> = direct.union(&inside).cloned().collect();
        let extra: Vec<_> = tools.difference(&kept).collect();
        assert!(extra.is_empty(), "{model} is also offered {extra:?}");
        // What the plan is for: a list with nothing on it proves nothing.
        assert!(tools.contains("exec_command"), "{model}: {tools:?}");
        all.extend(tools);
    }
    let gone: Vec<_> = kept.difference(&all).collect();
    assert!(gone.is_empty(), "no model is offered {gone:?} any more");
}

/// Longer than the 30 seconds after which Codex, left to its default, tells
/// the model that a script is still running.
const HOLD: Duration = Duration::from_secs(35);

/// Holds one call for [`HOLD`], answers it, and gives what the model was told.
fn held(name: &str, answer: Answer, script: impl FnOnce(&Session) -> Value) -> (Session, String) {
    let mut run = Scripted::start(name, MODEL, |s| vec![script(s)]);
    let call = run.asked();
    run.holds_for(HOLD);
    match answer {
        Answer::Allow => run.allow(call),
        Answer::Give => run.give(call),
    }
    .unwrap();
    run.turn_ends(false);
    let (session, bodies, _) = run.stop();
    assert_eq!(bodies.len(), 2, "{name}: {bodies:#?}");
    let told = output(&bodies).to_string();
    (session, told)
}

/// How the owner's side answers a call.
enum Answer {
    Allow,
    Give,
}

/// A script that adds the file `name`.
fn patch(s: &Session, name: &str) -> String {
    let file = s.dirs.work.join(name);
    let text = format!(
        "*** Begin Patch\n*** Add File: {}\n+x\n*** End Patch\n",
        file.display()
    );
    nested("apply_patch", &text.into())
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn a_call_held_past_thirty_seconds_completes_as_the_model_made_it() {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (s, told) = held("held-command", Answer::Allow, |_| {
                exec(&nested("exec_command", &json!({"cmd": "touch held"})))
            });
            assert!(s.dirs.work.join("held").exists(), "{told}");
            assert!(told.contains("Script completed"), "{told}");
        });
        scope.spawn(|| {
            let (s, told) = held("held-patch", Answer::Allow, |s| exec(&patch(s, "held")));
            assert!(s.dirs.work.join("held").exists(), "{told}");
            assert!(told.contains("Script completed"), "{told}");
        });
        scope.spawn(|| {
            let (_, told) = held("held-in-band", Answer::Give, |_| {
                json!({"type": "function_call", "name": PROBE, "namespace": IN_BAND_NAMESPACE,
                    "arguments": "{\"note\": \"x\"}"})
            });
            assert!(told.contains("probe-answer"), "{told}");
        });
    });
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn a_call_codex_drops_is_withdrawn_before_the_turns_result() {
    // A script that ends without waiting for its call. Codex keeps the
    // approval open until the turn ends, and says that it dropped it only
    // after the turn's result.
    fn loose(call: String) -> Value {
        let call = call.replace("text(await ", "(");
        exec(&format!(
            "{call}; await new Promise(d => setTimeout(d, 1500)); text(1)"
        ))
    }
    let dropped = |name: &str, script: fn(&Session) -> Value| {
        let mut run = Scripted::start(name, MODEL, |s| vec![script(s)]);
        let call = run.asked();
        run.turn_ends(false);
        let gone = Event::Withdraw {
            tool_call: call.clone(),
            route: GateRoute::Permission,
        };
        assert!(run.seen.contains(&gone), "{}", run.why());
        assert_eq!(run.allow(call.clone()), Err(SendError::Withdrawn(call)));
        run.holds_for(Duration::from_secs(1));
        let (s, ..) = run.stop();
        assert!(!s.dirs.work.join("dropped").exists(), "{name}");
    };
    dropped("dropped-command", |_| {
        loose(nested("exec_command", &json!({"cmd": "touch dropped"})))
    });
    dropped("dropped-patch", |s| loose(patch(s, "dropped")));

    // An in-band call that an interrupt ends.
    let mut run = Scripted::start("interrupted", MODEL, |_| {
        vec![
            json!({"type": "function_call", "name": PROBE, "namespace": IN_BAND_NAMESPACE,
            "arguments": "{}"}),
        ]
    });
    let call = run.asked();
    let turn = run.input.clone();
    run.adapter.send(Command::Interrupt { turn }).unwrap();
    run.turn_ends(true);
    let gone = Event::InBandCancelled { call: call.clone() };
    assert!(run.seen.contains(&gone), "{}", run.why());
    assert_eq!(
        run.give(call.clone()),
        Err(SendError::InBandCancelled(call))
    );
    run.stop();
}

#[test]
#[ignore = "needs the pinned Codex binary in MITZO_CODEX_BIN"]
fn a_script_that_may_run_for_a_day_does_not_delay_an_interrupt() {
    // The command keeps the script waiting well past the end of this test.
    let mut run = Scripted::start("slow", MODEL, |_| {
        let slow = json!({"cmd": "echo $$ > pid; exec sleep 60", "yield_time_ms": 60_000});
        vec![exec(&nested("exec_command", &slow))]
    });
    let call = run.asked();
    run.allow(call).unwrap();
    let pid = run.session.dirs.work.join("pid");
    let deadline = Instant::now() + WAIT;
    while !fs::read_to_string(&pid).is_ok_and(|p| p.ends_with('\n')) {
        assert!(Instant::now() < deadline, "{}", run.why());
        std::thread::sleep(Duration::from_millis(50));
    }

    let turn = run.input.clone();
    let at = Instant::now();
    run.adapter.send(Command::Interrupt { turn }).unwrap();
    run.turn_ends(true);
    let took = at.elapsed();
    // The command may still be running: the descriptor says that an interrupt
    // is not relied on to end one. The kernel stops the instance, and
    // containment, which this test has not, ends it; here the test does.
    let id = fs::read_to_string(&pid).unwrap();
    let killed = Cmd::new("/bin/kill")
        .args(["-KILL", id.trim()])
        .stderr(Stdio::null())
        .status();
    killed.unwrap();
    run.stop();
    assert!(took < Duration::from_secs(5), "{took:?}");
}
