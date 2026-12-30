//! Captured Codex 0.171.0 scenarios (`crates/codex-protocol/fixtures`),
//! replayed through the adapter's protocol state.
//!
//! A fixture holds what the host wrote (`stdin.jsonl`) and what Codex wrote
//! (`stdout.jsonl`), but not how the two interleaved. The replay rebuilds an
//! order that respects causality: a request of the host's is written just
//! before its answer appears, and an answer to a request of Codex's once that
//! request has arrived. The handshake is not replayed from the capture: the
//! protocol state writes it itself, when it asks to. Every host line the
//! adapter writes is then compared with the captured line, byte for byte.
//!
//! Where the adapter by design does not write what the capture wrote, the
//! expected line is the captured line with exactly that difference made, and
//! nothing else:
//!
//! - `turn/start` and `turn/steer` carry the kernel's frame around the text
//!   (`mitzo_harness::frame`) and the input ID as `clientUserMessageId`.
//! - `thread/start` and `thread/resume` carry `approvalPolicy: "untrusted"`
//!   and `sandbox: "danger-full-access"`. Several captures started their
//!   thread with `never`, so that commands ran without approvals; for those
//!   the captured reply's `"approvalPolicy":"never"` is read as
//!   `"untrusted"` too, or the handshake would (rightly) fail. `resume_bare`
//!   keeps its second run's `never` reply, to show that it does fail.
//!
//! `approvalsReviewer` is not sent, so no captured line has to change for it:
//! the adapter only requires `"user"` in the reply, which every capture has.
//!
//! Replayed: `plain`, `approval_accept`, `approval_decline`,
//! `file_change_accept`, `file_change_decline`, `dynamic_tool`,
//! `interrupt_pending_approval`, `interrupt_streaming`, `steer_during_stream`,
//! `steer_after_content`, `api_error`, `resume`, `resume_bare`.
//!
//! Not replayed, and why:
//!
//! - `steer_idle`, `turn_start_while_active`: the adapter refuses the
//!   captured host line locally (no turn to steer; a turn running), so it
//!   never reaches Codex. `steers_and_prompts_the_adapter_refuses` checks it.
//! - `steer_stale_turn`: the adapter always names the running turn, so it
//!   cannot write a stale one.
//! - `approval_cancel`, `resume_accept_for_session`,
//!   `resume_execpolicy_amendment`: answers the adapter never sends.
//! - `approval_refused`, `dynamic_tool_refused`: JSON-RPC error answers; the
//!   adapter answers approvals `decline` and tool calls `success: false`.
//! - `tool_never`, `interrupt_running_tool`, `steer_during_tool`,
//!   `steer_race`, `approval_on_request`, `approval_granular`,
//!   `sandbox_external`: run commands with no approval request, under a
//!   policy the adapter never sends; read under `untrusted` they are a gate
//!   bypass, which `a_command_that_ran_without_an_accepted_approval_is_a_violation`
//!   (unit) checks.
//! - The rest (accounts, hooks, holds, home preparation, goals, queues,
//!   unknown and malformed input, tampered saved state) exercise Codex, its
//!   home or host methods the adapter does not use (`thread/queue/add`,
//!   `config/batchWrite`, `account/*`), not the adapter's mapping.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use mitzo_codex_adapter::{
    CodexCommand, CodexProtocol, DynamicTool, Fact, Handshake, Line, Step, ThreadOpen,
};
use mitzo_codex_protocol::decode_server;
use mitzo_harness::driver::Protocol;
use mitzo_harness::{Command, ContentKind, Event, GateRoute, InputId, InputPart, Origin, frame};
use mitzo_protocol_support::fixtures::{self, Scenario};
use serde_json::{Value, json};

fn load(name: &str) -> Scenario {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../codex-protocol/fixtures")
        .join(mitzo_codex_adapter::CODEX_CLI_VERSION);
    fixtures::load(&dir, name)
}

/// One process run's lines: `resume` and `resume_bare` start Codex twice.
fn runs(s: &Scenario) -> Vec<(Vec<String>, Vec<String>)> {
    let (mut i, mut o) = (0, 0);
    let mut out = Vec::new();
    for r in s.meta["runs"].as_array().expect("runs") {
        let n_in = r["stdin"].as_u64().expect("stdin count") as usize;
        let n_out = r["stdout"].as_u64().expect("stdout count") as usize;
        out.push((
            s.stdin[i..i + n_in].to_vec(),
            s.stdout[o..o + n_out].to_vec(),
        ));
        i += n_in;
        o += n_out;
    }
    out
}

/// A short, comparable form of an event. Content is left out.
fn shape(e: &Event) -> Option<String> {
    let ok = |is_error: bool| if is_error { "error" } else { "ok" };
    Some(match e {
        Event::Ready => "Ready".into(),
        Event::TurnAnnounced => "Announced".into(),
        Event::Gate {
            route: GateRoute::Permission,
            tool_call,
            tool,
            ..
        } => format!("Gate({tool_call},{tool})"),
        Event::Gate { tool_call, .. } => format!("HookGate({tool_call})"),
        Event::InBand { call, tool, .. } => format!("InBand({call},{tool})"),
        Event::ToolResult {
            tool_call,
            is_error,
            ..
        } => format!("ToolResult({tool_call},{})", ok(*is_error)),
        Event::Withdraw { tool_call, .. } => format!("Withdraw({tool_call})"),
        Event::InBandCancelled { call } => format!("Cancelled({call})"),
        Event::Input { input, state } => format!("Input({input},{state:?})"),
        Event::TurnResult { input, is_error } => format!(
            "TurnResult({},{})",
            input.as_ref().map_or("-", InputId::as_str),
            ok(*is_error)
        ),
        Event::InterruptLeftQueued { .. } => "LeftQueued".into(),
        Event::Exited => "Exited".into(),
        Event::Invalid { .. } => "Invalid".into(),
        Event::Content { .. } => return None,
    })
}

/// What one run produced.
#[derive(Default)]
struct RunResult {
    events: Vec<Event>,
    /// What the adapter wrote, and what it should have written.
    written: Vec<String>,
    expected: Vec<String>,
    /// Captured host lines the adapter refused to write, with why.
    unsendable: Vec<(String, String)>,
    saved: Option<String>,
}

struct Replay {
    p: CodexProtocol,
    out: VecDeque<Fact>,
    r: RunResult,
    /// Codex's requests seen in this run, by id.
    asked: HashMap<Value, Value>,
}

impl Replay {
    fn drain(&mut self) {
        while let Some(f) = self.out.pop_front() {
            match f {
                Fact::Event(e) => self.r.events.push(e),
                Fact::Write(s) => {
                    self.write(CodexCommand::Step(s))
                        .expect("a step the protocol asked for is written");
                }
            }
        }
    }

    fn write(&mut self, cmd: CodexCommand) -> Result<(), String> {
        let msg = self.p.prepare(&cmd).map_err(|e| e.to_string())?;
        let line = Line::encode(&msg).expect("a typed message makes a line");
        self.r.written.push(line.as_str().to_string());
        self.p.commit(cmd, &mut self.out);
        self.drain();
        Ok(())
    }

    fn feed(&mut self, line: &str) {
        let v: Value = serde_json::from_str(line).unwrap();
        if v.get("method").is_some()
            && let Some(id) = v.get("id")
        {
            self.asked.insert(id.clone(), v.clone());
        }
        let m = decode_server(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        self.p.on_output(m, &mut self.out);
        self.drain();
    }
}

/// The answer to request `id` in `line`, if it is one.
fn answers(line: &str, id: &Value) -> bool {
    let v: Value = serde_json::from_str(line).unwrap();
    v.get("method").is_none() && v.get("id") == Some(id)
}

fn owner(text: &str) -> Vec<InputPart> {
    vec![InputPart {
        origin: Origin::Owner,
        text: text.into(),
    }]
}

/// The captured `turn/start` or `turn/steer` as the adapter writes it: the
/// frame around the text, the input ID as `clientUserMessageId`.
fn framed(captured: &Value, input: &InputId, text: &str) -> String {
    let mut v = captured.clone();
    let frames = frame::render(input, &owner(text)).unwrap();
    v["params"]["input"] = Value::Array(
        frames
            .into_iter()
            .map(|f| json!({"type": "text", "text": f}))
            .collect(),
    );
    v["params"]["clientUserMessageId"] = Value::String(input.to_string());
    v.to_string()
}

struct Case {
    name: &'static str,
    /// Runs whose reply to the thread request is read as `untrusted`.
    untrusted_reply: &'static [usize],
    tools: Vec<DynamicTool>,
}

fn replay(case: &Case) -> Vec<RunResult> {
    let s = load(case.name);
    let mut results: Vec<RunResult> = Vec::new();
    let mut n_inputs = 0;
    for (run, (stdin, stdout)) in runs(&s).into_iter().enumerate() {
        let open = match results.last().and_then(|r| r.saved.clone()) {
            Some(thread_id) => ThreadOpen::Resume { thread_id },
            None => ThreadOpen::Start,
        };
        let handshake = Handshake {
            client_name: "mitzo-capture".into(),
            client_version: "0".into(),
            open,
            developer_instructions: None,
            dynamic_tools: case.tools.clone(),
            // The captures declared their tool bare.
            namespace: None,
        };
        let stdout: Vec<String> = if case.untrusted_reply.contains(&run) {
            stdout
                .iter()
                .map(|l| {
                    l.replace(
                        r#""approvalPolicy":"never""#,
                        r#""approvalPolicy":"untrusted""#,
                    )
                })
                .collect()
        } else {
            stdout
        };
        let mut rp = Replay {
            p: CodexProtocol::new(handshake, 256),
            out: VecDeque::new(),
            r: RunResult::default(),
            asked: HashMap::new(),
        };
        rp.write(CodexCommand::Step(Step::Initialize)).unwrap();
        let mut o = 0;
        let mut prompt: Option<InputId> = None;
        for line in &stdin {
            let v: Value = serde_json::from_str(line).expect("a captured host line is JSON");
            let method = v.get("method").and_then(Value::as_str);
            // The handshake: written by the protocol state itself.
            match method {
                Some("initialize" | "initialized") => {
                    rp.r.expected.push(line.clone());
                    continue;
                }
                Some("thread/start" | "thread/resume") => {
                    let mut e = v.clone();
                    e["params"]["approvalPolicy"] = json!("untrusted");
                    e["params"]["sandbox"] = json!("danger-full-access");
                    rp.r.expected.push(e.to_string());
                    continue;
                }
                _ => {}
            }
            // Wait until the line is due.
            let id = v.get("id").cloned().unwrap_or(Value::Null);
            loop {
                let due = match method {
                    Some(_) => stdout.get(o).is_none_or(|l| answers(l, &id)),
                    None => rp.asked.contains_key(&id),
                };
                if due || o == stdout.len() {
                    break;
                }
                rp.feed(&stdout[o]);
                o += 1;
            }
            let text = || {
                v["params"]["input"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            };
            let mut next_input = |v: &Value| {
                n_inputs += 1;
                let id = v["params"]["clientUserMessageId"]
                    .as_str()
                    .map_or_else(|| format!("in-{n_inputs}"), str::to_string);
                InputId::new(id).unwrap()
            };
            let (cmd, expected) = match method {
                Some("turn/start") => {
                    let input = next_input(&v);
                    prompt = Some(input.clone());
                    let e = framed(&v, &input, &text());
                    (
                        Command::Prompt {
                            input,
                            parts: owner(&text()),
                        },
                        e,
                    )
                }
                Some("turn/steer") => {
                    let input = next_input(&v);
                    let e = framed(&v, &input, &text());
                    (
                        Command::Steer {
                            input,
                            turn: prompt.clone().expect("a prompt before a steer"),
                            parts: owner(&text()),
                        },
                        e,
                    )
                }
                Some("turn/interrupt") => (
                    Command::Interrupt {
                        turn: prompt.clone().expect("a prompt before an interrupt"),
                    },
                    line.clone(),
                ),
                None if v.get("result").is_some() => {
                    let asked = &rp.asked[&id];
                    let result = &v["result"];
                    let cmd = match asked["method"].as_str() {
                        Some("item/tool/call") => Command::InBandResult {
                            call: asked["params"]["callId"].as_str().unwrap().into(),
                            ok: result["success"].as_bool().unwrap(),
                            content: result["contentItems"][0]["text"].as_str().unwrap().into(),
                            truncated: false,
                        },
                        _ => Command::Answer {
                            tool_call: asked["params"]["itemId"].as_str().unwrap().into(),
                            route: GateRoute::Permission,
                            allow: result["decision"] == "accept",
                            reason: None,
                        },
                    };
                    (cmd, line.clone())
                }
                _ => {
                    rp.r.unsendable
                        .push((line.clone(), "no command writes this".into()));
                    continue;
                }
            };
            match rp.write(CodexCommand::Kernel(cmd)) {
                Ok(()) => rp.r.expected.push(expected),
                Err(e) => rp.r.unsendable.push((line.clone(), e)),
            }
        }
        while o < stdout.len() {
            rp.feed(&stdout[o]);
            o += 1;
        }
        rp.r.saved = rp.p.saved_state().map(|s| s.harness_session);
        results.push(rp.r);
    }
    results
}

fn shapes(r: &RunResult) -> Vec<String> {
    r.events.iter().filter_map(shape).collect()
}

/// Replays `case`, checks every host line byte for byte and that nothing
/// was unsendable, and returns each run's event shapes.
fn check(case: Case) -> Vec<Vec<String>> {
    let results = replay(&case);
    for (i, r) in results.iter().enumerate() {
        assert!(
            r.unsendable.is_empty(),
            "{} run {i}: unsendable {:#?}",
            case.name,
            r.unsendable
        );
        assert_eq!(
            r.written, r.expected,
            "{} run {i}: host lines differ",
            case.name
        );
    }
    results.iter().map(shapes).collect()
}

fn plain_case(name: &'static str) -> Case {
    Case {
        name,
        untrusted_reply: &[],
        tools: vec![],
    }
}

fn never_case(name: &'static str) -> Case {
    Case {
        name,
        untrusted_reply: &[0],
        tools: vec![],
    }
}

#[test]
fn plain_two_text_turns() {
    let results = replay(&never_case("plain"));
    assert_eq!(results[0].written, results[0].expected);
    assert_eq!(
        shapes(&results[0]),
        [
            "Ready",
            "Announced",
            "TurnResult(in-1,ok)",
            "Announced",
            "TurnResult(in-2,ok)"
        ]
    );
    let content: Vec<&Event> = results[0]
        .events
        .iter()
        .filter(|e| matches!(e, Event::Content { .. }))
        .collect();
    assert_eq!(
        content,
        [
            &Event::Content {
                kind: ContentKind::Output,
                text: "stub-reply-ok".into()
            },
            &Event::Content {
                kind: ContentKind::Output,
                text: "stub-reply-ok".into()
            }
        ]
    );
    assert_eq!(results[0].written.len(), 5);
}

#[test]
fn approval_accept() {
    assert_eq!(
        check(plain_case("approval_accept")),
        [[
            "Ready",
            "Announced",
            "Gate(call_stub_1,commandExecution)",
            "ToolResult(call_stub_1,ok)",
            "TurnResult(in-1,ok)"
        ]]
    );
}

#[test]
fn approval_decline() {
    // A declined command did not run: no tool result.
    assert_eq!(
        check(plain_case("approval_decline")),
        [[
            "Ready",
            "Announced",
            "Gate(call_stub_1,commandExecution)",
            "TurnResult(in-1,ok)"
        ]]
    );
}

#[test]
fn file_change_accept_and_decline() {
    assert_eq!(
        check(plain_case("file_change_accept")),
        [[
            "Ready",
            "Announced",
            "Gate(call_stub_patch,fileChange)",
            "ToolResult(call_stub_patch,ok)",
            "TurnResult(in-1,ok)"
        ]]
    );
    assert_eq!(
        check(plain_case("file_change_decline")),
        [[
            "Ready",
            "Announced",
            "Gate(call_stub_patch,fileChange)",
            "TurnResult(in-1,ok)"
        ]]
    );
}

#[test]
fn a_file_change_gate_carries_the_paths_from_its_started_item() {
    // The captured approval names no file; its item/started, earlier, does.
    for name in ["file_change_accept", "file_change_decline"] {
        let results = replay(&plain_case(name));
        let args: Vec<&Value> = results[0]
            .events
            .iter()
            .filter_map(|e| match e {
                Event::Gate { args, .. } => Some(args),
                _ => None,
            })
            .collect();
        assert_eq!(args.len(), 1, "{name}");
        assert_eq!(
            args[0],
            &json!({
                "startedAtMs": args[0]["startedAtMs"], "reason": null, "grantRoot": null,
                "changes": [{
                    "path": "/fixture/work/mitzo-fixture-patched.txt",
                    "kind": {"type": "add"},
                    "diff": "mitzo fixture\n"
                }]
            }),
            "{name}"
        );
        assert!(args[0].get(mitzo_codex_adapter::PATHS_UNKNOWN).is_none());
    }
}

#[test]
fn dynamic_tool_call() {
    let case = Case {
        name: "dynamic_tool",
        untrusted_reply: &[],
        tools: vec![DynamicTool {
            name: "mitzo_probe".into(),
            description: "A probe tool the host serves.".into(),
            input_schema: json!({"properties": {"note": {"type": "string"}}, "type": "object"}),
        }],
    };
    // No approval precedes the call; it is keyed on the ID Codex gives it.
    assert_eq!(
        check(case),
        [[
            "Ready",
            "Announced",
            "InBand(call_stub_dyn,mitzo_probe)",
            "TurnResult(in-1,ok)"
        ]]
    );
}

#[test]
fn interrupt_with_an_approval_pending() {
    // The captured late `accept` is due as soon as its request has arrived,
    // so the replay writes it before the interrupted turn ends; Codex ignores
    // it (section 4.5) and no item completes.
    assert_eq!(
        check(plain_case("interrupt_pending_approval")),
        [[
            "Ready",
            "Announced",
            "Gate(call_stub_1,commandExecution)",
            "TurnResult(in-1,error)"
        ]]
    );
}

#[test]
fn interrupt_while_streaming_then_another_turn() {
    assert_eq!(
        check(never_case("interrupt_streaming")),
        [[
            "Ready",
            "Announced",
            "TurnResult(in-1,error)",
            "Announced",
            "TurnResult(in-2,ok)"
        ]]
    );
}

#[test]
fn steer_into_the_running_turn() {
    for name in ["steer_during_stream", "steer_after_content"] {
        assert_eq!(
            check(never_case(name)),
            [[
                "Ready",
                "Announced",
                "Input(mitzo-steer,Queued)",
                "TurnResult(mitzo-first,ok)"
            ]],
            "{name}"
        );
    }
}

#[test]
fn a_failed_model_request() {
    let results = replay(&never_case("api_error"));
    assert_eq!(results[0].written, results[0].expected);
    assert_eq!(
        shapes(&results[0]),
        ["Ready", "Announced", "TurnResult(in-1,error)"]
    );
    assert!(results[0].events.iter().any(
        |e| matches!(e, Event::Content { text, .. } if text.starts_with("Codex reported an error"))
    ));
}

#[test]
fn resume_after_a_crash_sends_the_gate_settings() {
    let shapes = check(Case {
        name: "resume",
        untrusted_reply: &[0],
        tools: vec![],
    });
    assert_eq!(
        shapes,
        [
            vec!["Ready", "Announced"],
            vec![
                "Ready",
                "Announced",
                "Gate(call_stub_1,commandExecution)",
                "ToolResult(call_stub_1,ok)",
                "TurnResult(in-2,ok)"
            ]
        ]
    );
}

#[test]
fn a_resumed_thread_that_reports_never_is_not_ready() {
    // `resume_bare` resumed with the thread ID only; the adapter has no such
    // path and sends the gate settings. Its reply still said `never` (the
    // capture's Codex was given no settings), which fails the handshake.
    let results = replay(&Case {
        name: "resume_bare",
        untrusted_reply: &[0],
        tools: vec![],
    });
    assert_eq!(results[0].written, results[0].expected);
    let second = &results[1];
    // initialize, initialized and the resume with the settings; nothing more.
    assert_eq!(second.written.len(), 3);
    assert_eq!(second.written, second.expected);
    assert!(second.written[2].contains(r#""approvalPolicy":"untrusted""#));
    let Some(Event::Invalid { detail }) = second.events.first() else {
        panic!("{:?}", second.events)
    };
    assert!(
        detail.contains("thread/resume") && detail.contains(r#"approvalPolicy is "never""#),
        "{detail}"
    );
    assert!(!second.events.contains(&Event::Ready));
    assert_eq!(second.unsendable.len(), 1, "{:?}", second.unsendable);
    assert!(second.unsendable[0].0.contains("turn/start"));
}

#[test]
fn steers_and_prompts_the_adapter_refuses() {
    // `steer_idle`: the turn has ended, so there is no turn to steer.
    let results = replay(&never_case("steer_idle"));
    assert_eq!(results[0].unsendable.len(), 1);
    assert!(results[0].unsendable[0].1.contains("NoTurnRunning"));
    // `turn_start_while_active`: a second prompt while a turn runs.
    let results = replay(&never_case("turn_start_while_active"));
    assert_eq!(results[0].unsendable.len(), 1);
    assert!(results[0].unsendable[0].1.contains("TurnRunning"));
    // Neither refused line reached the pipe.
    for name in ["steer_idle", "turn_start_while_active"] {
        let r = &replay(&never_case(name))[0];
        assert_eq!(r.written, r.expected, "{name}");
        assert_eq!(r.written.len(), 4, "{name}");
    }
}
