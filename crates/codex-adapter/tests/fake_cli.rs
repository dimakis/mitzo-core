//! The adapter over real pipes, against the scripted stand-in
//! (`mitzo-fake-codex`). Deterministic: no Codex, no model.

use std::path::PathBuf;
use std::process::{Command as Cmd, Stdio};
use std::time::{Duration, Instant};

use mitzo_codex_adapter::{CodexAdapter, Config, Handshake, Phase, ThreadOpen};
use mitzo_harness::{
    Command, Containment, ContentKind, Event, GateRoute, HarnessAdapter, InputId, InputPart,
    InputState, Origin, ProcessExit, SendError, Transport,
};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(10);
const THREAD: &str = "thr-1";

/// A started fake and where it logs the host's lines.
struct Fake {
    a: CodexAdapter,
    log: PathBuf,
}

fn spawn(name: &str, script: &[Value]) -> Fake {
    spawn_with(name, script, Config::default())
}

fn spawn_with(name: &str, script: &[Value], config: Config) -> Fake {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fake-codex");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.json"));
    let log = dir.join(format!("{name}.log"));
    std::fs::write(&path, serde_json::to_vec(script).unwrap()).unwrap();
    let _ = std::fs::remove_file(&log);
    let mut cmd = Cmd::new(env!("CARGO_BIN_EXE_mitzo-fake-codex"));
    cmd.arg(&path).arg(&log).stderr(Stdio::null());
    let a = CodexAdapter::new(
        Handshake::new(ThreadOpen::Start),
        Transport::spawn(cmd).unwrap(),
        config,
    );
    Fake { a, log }
}

impl Fake {
    /// The host lines the fake has read, as JSON.
    fn lines(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// Waits until the fake has read a host line that `f` accepts.
    fn wrote(&self, f: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            if let Some(v) = self.lines().into_iter().find(&f) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no such host line; read {:#?}", self.lines())
    }

    /// Events up to and including the first that matches `stop`.
    fn until(&mut self, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
        let deadline = Instant::now() + WAIT;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            if let Some(e) = self.a.next_event(Duration::from_millis(100)) {
                let done = stop(&e);
                seen.push(e);
                if done {
                    return seen;
                }
            }
        }
        panic!("no matching event within {WAIT:?}; saw {seen:#?}")
    }

    fn ready(&mut self) {
        let ev = self.until(|e| *e == Event::Ready);
        assert_eq!(ev, vec![Event::Ready]);
    }
}

fn thread_result(policy: &str) -> Value {
    json!({
        "thread": {
            "id": THREAD, "sessionId": THREAD, "cwd": "/w", "ephemeral": false,
            "modelProvider": "stub", "preview": "", "projectId": null, "cliVersion": "0.171.0",
            "createdAt": 1, "updatedAt": 1, "source": "appServer", "status": {"type": "idle"},
            "turns": []
        },
        "model": "m", "modelProvider": "stub", "cwd": "/w", "approvalPolicy": policy,
        "approvalsReviewer": "user", "sandbox": {"type": "dangerFullAccess"}
    })
}

/// The handshake, with the thread reply reporting `policy`.
fn handshake_as(policy: &str) -> Vec<Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"send": {"id": "$id", "result": {
            "userAgent": "fake", "codexHome": "/h", "platformFamily": "unix", "platformOs": "macos"
        }}}),
        json!({"expect": "initialized"}),
        json!({"expect": "thread/start"}),
        json!({"send": {"id": "$id", "result": thread_result(policy)}}),
    ]
}

fn turn(id: &str, status: &str) -> Value {
    json!({"id": id, "items": [], "status": status})
}

fn note(method: &str, params: Value) -> Value {
    json!({"send": {"method": method, "params": params}})
}

/// The handshake, then a `turn/start` answered as turn `t-1` and started.
fn with_turn(mut steps: Vec<Value>) -> Vec<Value> {
    let mut s = handshake_as("untrusted");
    s.push(json!({"expect": "turn/start"}));
    s.push(json!({"send": {"id": "$id", "result": {"turn": turn("t-1", "inProgress")}}}));
    s.push(note(
        "turn/started",
        json!({"threadId": THREAD, "turn": turn("t-1", "inProgress")}),
    ));
    s.append(&mut steps);
    s
}

fn turn_completed(status: &str) -> Value {
    note(
        "turn/completed",
        json!({"threadId": THREAD, "turn": turn("t-1", status)}),
    )
}

fn approval(id: i64, item: &str) -> Value {
    json!({"send": {"id": id, "method": "item/commandExecution/requestApproval", "params": {
        "threadId": THREAD, "turnId": "t-1", "itemId": item, "startedAtMs": 1, "command": "touch x"
    }}})
}

fn command_item(method: &str, item: &str, status: &str, output: &str) -> Value {
    let at = if method == "item/started" {
        "startedAtMs"
    } else {
        "completedAtMs"
    };
    note(
        method,
        json!({"threadId": THREAD, "turnId": "t-1", at: 1, "item": {
            "type": "commandExecution", "id": item, "command": "touch x", "commandActions": [],
            "cwd": "/w", "status": status, "exitCode": 0, "aggregatedOutput": output
        }}),
    )
}

fn agent_message(text: &str) -> Value {
    note(
        "item/completed",
        json!({"threadId": THREAD, "turnId": "t-1", "completedAtMs": 1,
               "item": {"type": "agentMessage", "id": "msg_1", "text": text}}),
    )
}

fn resolved(id: i64) -> Value {
    note(
        "serverRequest/resolved",
        json!({"threadId": THREAD, "requestId": id}),
    )
}

fn input(s: &str) -> InputId {
    InputId::new(s).unwrap()
}

fn prompt(id: &str, text: &str) -> Command {
    Command::Prompt {
        input: input(id),
        parts: vec![InputPart {
            origin: Origin::Owner,
            text: text.into(),
        }],
    }
}

fn answer(item: &str, allow: bool) -> Command {
    Command::Answer {
        tool_call: item.into(),
        route: GateRoute::Permission,
        allow,
        reason: None,
    }
}

fn result(e: &Event) -> bool {
    matches!(e, Event::TurnResult { .. })
}

#[test]
fn a_plain_turn_then_end_of_input() {
    let mut f = spawn(
        "plain",
        &with_turn(vec![
            agent_message("hello back"),
            turn_completed("completed"),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "hello")).unwrap();
    let ev = f.until(result);
    assert_eq!(
        ev,
        vec![
            Event::TurnAnnounced,
            Event::Content {
                kind: ContentKind::Output,
                text: "hello back".into()
            },
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: false
            }
        ]
    );
    let start = f.wrote(|v| v["method"] == "turn/start");
    assert_eq!(start["params"]["clientUserMessageId"], "in-1");
    assert_eq!(start["params"]["threadId"], THREAD);
    let text = start["params"]["input"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("<mitzo-input id=\"in-1\" origin=\"owner\">\nhello\n"));
    let open = f.wrote(|v| v["method"] == "thread/start");
    assert_eq!(open["params"]["approvalPolicy"], "untrusted");
    assert_eq!(open["params"]["sandbox"], "danger-full-access");
    f.a.close_input();
    f.until(|e| *e == Event::Exited);
    assert!(f.a.status().exited);
}

#[test]
fn allow_runs_the_command_and_reports_its_result() {
    let mut f = spawn(
        "allow",
        &with_turn(vec![
            command_item("item/started", "call_1", "inProgress", ""),
            approval(0, "call_1"),
            json!({"expect_answer": 0}),
            resolved(0),
            command_item("item/completed", "call_1", "completed", "ran"),
            turn_completed("completed"),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    let ev = f.until(|e| matches!(e, Event::Gate { .. }));
    assert_eq!(
        ev.last(),
        Some(&Event::Gate {
            route: GateRoute::Permission,
            tool_call: "call_1".into(),
            tool: "commandExecution".into(),
            args: json!({"startedAtMs": 1, "command": "touch x"}),
        })
    );
    f.a.execute(answer("call_1", true)).unwrap();
    let ev = f.until(result);
    assert_eq!(
        ev,
        vec![
            Event::ToolResult {
                tool_call: "call_1".into(),
                is_error: false,
                uncertain: false,
                content: "ran".into()
            },
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: false
            }
        ]
    );
    assert_eq!(
        f.wrote(|v| v["id"] == 0 && v.get("result").is_some()),
        json!({"id": 0, "result": {"decision": "accept"}})
    );
}

#[test]
fn deny_declines_and_reports_no_result() {
    let mut f = spawn(
        "deny",
        &with_turn(vec![
            approval(0, "call_1"),
            json!({"expect_answer": 0}),
            resolved(0),
            command_item("item/completed", "call_1", "declined", ""),
            turn_completed("completed"),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    f.until(|e| matches!(e, Event::Gate { .. }));
    // The kernel's expiry of an approval is the same answer (section 3.6).
    f.a.execute(answer("call_1", false)).unwrap();
    let ev = f.until(result);
    assert!(
        !ev.iter().any(|e| matches!(e, Event::ToolResult { .. })),
        "{ev:?}"
    );
    assert_eq!(
        f.wrote(|v| v["id"] == 0 && v.get("result").is_some()),
        json!({"id": 0, "result": {"decision": "decline"}})
    );
}

#[test]
fn an_interrupt_mid_tool_ends_the_turn_and_the_command_carries_on() {
    // Codex 0.171.0 does not stop a running command (section 4.5): the turn
    // ends interrupted, and the command's item completes after it.
    let mut f = spawn(
        "interrupt",
        &with_turn(vec![
            approval(0, "call_1"),
            json!({"expect_answer": 0}),
            resolved(0),
            command_item("item/started", "call_1", "inProgress", ""),
            json!({"expect": "turn/interrupt"}),
            json!({"send": {"id": "$id", "result": {}}}),
            turn_completed("interrupted"),
            command_item("item/completed", "call_1", "completed", "late"),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    f.until(|e| matches!(e, Event::Gate { .. }));
    f.a.execute(answer("call_1", true)).unwrap();
    f.a.execute(Command::Interrupt {
        turn: input("in-1"),
    })
    .unwrap();
    let ev = f.until(|e| matches!(e, Event::ToolResult { .. }));
    assert_eq!(
        ev,
        vec![
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: true
            },
            Event::ToolResult {
                tool_call: "call_1".into(),
                is_error: false,
                uncertain: false,
                content: "late".into()
            }
        ]
    );
    let interrupt = f.wrote(|v| v["method"] == "turn/interrupt");
    assert_eq!(
        interrupt["params"],
        json!({"threadId": THREAD, "turnId": "t-1"})
    );
}

#[test]
fn a_withdrawn_approval_and_a_cancelled_call() {
    let mut f = spawn(
        "withdraw",
        &with_turn(vec![
            approval(0, "call_1"),
            json!({"send": {"id": 1, "method": "item/tool/call", "params": {
                "threadId": THREAD, "turnId": "t-1", "callId": "call_dyn", "tool": "mitzo_probe",
                "arguments": {}
            }}}),
            json!({"expect": "turn/interrupt"}),
            json!({"send": {"id": "$id", "result": {}}}),
            turn_completed("interrupted"),
            resolved(0),
            resolved(1),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    f.until(|e| matches!(e, Event::InBand { .. }));
    f.a.execute(Command::Interrupt {
        turn: input("in-1"),
    })
    .unwrap();
    // Reported before the turn's result, though Codex says so only after it.
    let ev = f.until(|e| matches!(e, Event::TurnResult { .. }));
    assert_eq!(
        ev,
        vec![
            Event::Withdraw {
                tool_call: "call_1".into(),
                route: GateRoute::Permission
            },
            Event::InBandCancelled {
                call: "call_dyn".into()
            },
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: true
            },
        ]
    );
    assert_eq!(
        f.a.execute(answer("call_1", true)),
        Err(SendError::Withdrawn("call_1".into()))
    );
    assert_eq!(
        f.a.execute(Command::InBandResult {
            call: "call_dyn".into(),
            ok: true,
            content: "x".into(),
            truncated: false
        }),
        Err(SendError::InBandCancelled("call_dyn".into()))
    );
}

#[test]
fn an_in_band_call_round_trips() {
    let mut f = spawn(
        "in_band",
        &with_turn(vec![
            json!({"send": {"id": 0, "method": "item/tool/call", "params": {
                "threadId": THREAD, "turnId": "t-1", "callId": "call_dyn", "tool": "mitzo_probe",
                "arguments": {"note": "x"}
            }}}),
            json!({"expect_answer": 0}),
            turn_completed("completed"),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    let ev = f.until(|e| matches!(e, Event::InBand { .. }));
    assert_eq!(
        ev.last(),
        Some(&Event::InBand {
            call: "call_dyn".into(),
            tool: "mitzo_probe".into(),
            args: json!({"note": "x"})
        })
    );
    f.a.execute(Command::InBandResult {
        call: "call_dyn".into(),
        ok: false,
        content: "tool failed".into(),
        truncated: false,
    })
    .unwrap();
    f.until(result);
    assert_eq!(
        f.wrote(|v| v["id"] == 0 && v.get("result").is_some()),
        json!({"id": 0, "result": {
            "contentItems": [{"type": "inputText", "text": "tool failed"}], "success": false
        }})
    );
}

#[test]
fn a_failed_model_request() {
    let mut f = spawn(
        "model_failure",
        &with_turn(vec![
            note(
                "error",
                json!({"error": {"message": "stub: refused"}, "threadId": THREAD,
                       "turnId": "t-1", "willRetry": false}),
            ),
            turn_completed("failed"),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    let ev = f.until(result);
    assert!(ev.contains(&Event::Content {
        kind: ContentKind::Output,
        text: "Codex reported an error: stub: refused".into()
    }));
    assert_eq!(
        ev.last(),
        Some(&Event::TurnResult {
            input: Some(input("in-1")),
            is_error: true
        })
    );
    // The instance takes the next prompt.
    assert_eq!(f.a.status().violated, None);
}

#[test]
fn output_that_is_not_json_is_a_violation_and_stops_writes() {
    let mut f = spawn(
        "garbage",
        &with_turn(vec![
            json!({"raw": "this is not json"}),
            turn_completed("completed"),
            // `stop` closes the input first. A fake that ended there could be
            // gone before `stop` looks at whether it was running.
            json!({"hang": true}),
        ]),
    );
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    let ev = f.until(|e| matches!(e, Event::Invalid { .. }));
    assert!(
        matches!(ev.last(), Some(Event::Invalid { detail }) if detail.contains("not a protocol message")),
        "{ev:?}"
    );
    // Facts still arrive; commands are refused.
    f.until(result);
    assert!(matches!(
        f.a.execute(prompt("in-2", "more")),
        Err(SendError::Violated(_))
    ));
    let stopped = f.a.stop().unwrap();
    assert!(stopped.was_running);
    assert_eq!(stopped.containment, Containment::NotContained);
    assert!(f.a.stop().is_none());
}

#[test]
fn an_exit_mid_turn_is_reported_once() {
    let mut f = spawn("exit", &with_turn(vec![json!({"exit": 7})]));
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    let ev = f.until(|e| *e == Event::Exited);
    assert!(!ev.iter().any(result), "{ev:?}");
    // Nothing more arrives, not even a second exit.
    assert_eq!(f.a.next_event(Duration::from_secs(3)), None);
    assert!(f.a.status().exited);
    assert_eq!(f.a.execute(prompt("in-2", "go")), Err(SendError::Closed));
}

#[test]
fn a_hung_process_is_stopped_within_bounds() {
    let mut f = spawn("hang", &with_turn(vec![json!({"hang": true})]));
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    f.until(|e| *e == Event::TurnAnnounced);
    // Every wait has a limit.
    let t = Instant::now();
    assert_eq!(f.a.next_event(Duration::from_millis(200)), None);
    assert!(t.elapsed() < Duration::from_secs(2));
    let t = Instant::now();
    let stopped = f.a.stop().unwrap();
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(stopped.was_running);
    assert_eq!(stopped.exit, Some(ProcessExit::Signal(9)));
}

#[test]
fn dropping_the_adapter_ends_the_process() {
    let mut f = spawn("drop", &with_turn(vec![json!({"hang": true})]));
    f.ready();
    let pid = f.a.pid().unwrap().to_string();
    drop(f);
    let alive = Cmd::new("/bin/kill")
        .args(["-0", &pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(!alive, "process {pid} outlived its adapter");
}

#[test]
fn a_reply_reporting_never_does_not_report_ready() {
    let mut steps = handshake_as("never");
    steps.push(json!({"hang": true}));
    let mut f = spawn("mismatch", &steps);
    let ev = f.until(|e| matches!(e, Event::Invalid { .. }));
    assert_eq!(ev.len(), 1, "{ev:?}");
    let Event::Invalid { detail } = &ev[0] else {
        unreachable!()
    };
    assert!(
        detail.contains("thread/start")
            && detail.contains(r#"approvalPolicy is "never""#)
            && detail.contains("untrusted"),
        "{detail}"
    );
    assert!(matches!(f.a.status().phase, Phase::Failed(_)));
    // Through the seam: a prompt is refused with what failed, nothing more is
    // written, and no Ready ever comes.
    let a: &mut dyn HarnessAdapter = &mut f.a;
    assert!(matches!(
        a.send(prompt("in-1", "go")),
        Err(SendError::Violated(d)) if d.contains("approvalPolicy")
    ));
    assert_eq!(f.a.next_event(Duration::from_millis(300)), None);
    assert_eq!(f.lines().len(), 3);
}

#[test]
fn server_requests_the_manifest_does_not_provide_for_are_refused_typed() {
    let requests = [
        (
            "item/permissions/requestApproval",
            json!({"threadId": THREAD, "turnId": "t-1", "itemId": "i", "startedAtMs": 1, "cwd": "/w", "permissions": {}}),
        ),
        (
            "item/tool/requestUserInput",
            json!({"threadId": THREAD, "turnId": "t-1", "itemId": "i", "isBlocking": true, "questions": []}),
        ),
        (
            "account/chatgptAuthTokens/refresh",
            json!({"reason": "unauthorized"}),
        ),
        (
            "applyPatchApproval",
            json!({"conversationId": THREAD, "callId": "c", "fileChanges": {}}),
        ),
        (
            "execCommandApproval",
            json!({"conversationId": THREAD, "callId": "c", "command": ["ls"], "cwd": "/w", "parsedCmd": []}),
        ),
    ];
    let mut steps = Vec::new();
    for (i, (method, params)) in requests.iter().enumerate() {
        steps.push(json!({"send": {"id": i, "method": method, "params": params}}));
        steps.push(json!({"expect_answer": i}));
    }
    steps.push(turn_completed("completed"));
    let mut f = spawn("refusals", &with_turn(steps));
    f.ready();
    f.a.execute(prompt("in-1", "go")).unwrap();
    let ev = f.until(result);
    // Nothing for the kernel to decide: the refusals are the adapter's.
    assert_eq!(
        ev,
        vec![
            Event::TurnAnnounced,
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: false
            }
        ]
    );
    for (i, (method, _)) in requests.iter().enumerate() {
        let answer = f.wrote(|v| v["id"] == i && v.get("method").is_none());
        assert_eq!(
            answer,
            json!({"id": i, "error": {"code": -32000,
                "message": format!("{method} is not provided for by this session's manifest")}})
        );
    }
    assert_eq!(f.a.status().refusals, requests.len());
}

#[test]
fn a_turn_codex_began_is_reported() {
    let mut steps = handshake_as("untrusted");
    steps.push(note(
        "turn/started",
        json!({"threadId": THREAD, "turn": turn("t-9", "inProgress")}),
    ));
    steps.push(json!({"sleep_ms": 300}));
    steps.push(note(
        "turn/completed",
        json!({"threadId": THREAD, "turn": turn("t-9", "completed")}),
    ));
    let mut f = spawn("unrequested", &steps);
    f.ready();
    assert_eq!(f.until(|_| true), vec![Event::TurnAnnounced]);
    assert_eq!(
        f.a.execute(prompt("in-1", "go")),
        Err(SendError::TurnRunning)
    );
    assert_eq!(
        f.until(result),
        vec![Event::TurnResult {
            input: None,
            is_error: false
        }]
    );
}

/// The kernel's driver writes inputs it has already rendered: each frame
/// becomes one text item, verbatim, under the input's ID; a steer goes into
/// the running turn and is refused, with nothing written, when none runs.
#[test]
fn rendered_inputs_are_written_frame_for_frame() {
    let mut f = spawn(
        "rendered",
        &with_turn(vec![
            json!({"expect": "turn/steer"}),
            json!({"send": {"id": "$id", "result": {"turnId": "t-1"}}}),
            turn_completed("completed"),
        ]),
    );
    f.ready();
    let a: &mut dyn HarnessAdapter = &mut f.a;
    assert_eq!(
        a.steer_rendered(input("early"), vec!["too soon".into()]),
        Err(SendError::NoTurnRunning)
    );
    assert!(matches!(
        a.prompt_rendered(input("in-1"), vec![]),
        Err(SendError::InvalidInput(_))
    ));
    a.prompt_rendered(input("in-1"), vec!["frame one".into(), "frame two".into()])
        .unwrap();
    f.until(|e| *e == Event::TurnAnnounced);
    let a: &mut dyn HarnessAdapter = &mut f.a;
    assert!(matches!(
        a.prompt_rendered(input("in-2"), vec!["x".into()]),
        Err(SendError::TurnRunning)
    ));
    a.steer_rendered(input("st-1"), vec!["steered".into()])
        .unwrap();
    f.until(result);
    let start = f.wrote(|v| v["method"] == "turn/start");
    assert_eq!(start["params"]["clientUserMessageId"], "in-1");
    assert_eq!(
        start["params"]["input"],
        json!([
            {"type": "text", "text": "frame one"},
            {"type": "text", "text": "frame two"}
        ])
    );
    let steer = f.wrote(|v| v["method"] == "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "t-1");
    assert_eq!(steer["params"]["clientUserMessageId"], "st-1");
    assert_eq!(steer["params"]["input"][0]["text"], "steered");
    assert!(
        !f.lines()
            .iter()
            .any(|v| v["params"]["clientUserMessageId"] == "early")
    );
}

/// Between `turn/start` and its answer the turn has no Codex ID. A steer or
/// an interrupt sent then waits for the answer; it is not refused as if no
/// turn ran, and the events read meanwhile are kept, in order.
#[test]
fn a_steer_or_interrupt_right_after_the_prompt_waits_for_the_turn() {
    type Write = fn(&mut dyn HarnessAdapter) -> Result<(), SendError>;
    let cases: [(&str, &str, Write); 3] = [
        ("rendered-steer", "turn/steer", |a| {
            a.steer_rendered(input("st-1"), vec!["steered".into()])
        }),
        ("steer", "turn/steer", |a| {
            a.send(Command::Steer {
                input: input("st-1"),
                turn: input("in-1"),
                parts: vec![InputPart {
                    origin: Origin::Owner,
                    text: "steered".into(),
                }],
            })
        }),
        ("interrupt", "turn/interrupt", |a| {
            a.send(Command::Interrupt {
                turn: input("in-1"),
            })
        }),
    ];
    for (name, method, write) in cases {
        let mut script = handshake_as("untrusted");
        script.extend([
            json!({"expect": "turn/start"}),
            json!({"sleep_ms": 100}),
            json!({"send": {"id": "$id", "result": {"turn": turn("t-1", "inProgress")}}}),
            note(
                "turn/started",
                json!({"threadId": THREAD, "turn": turn("t-1", "inProgress")}),
            ),
            json!({"expect": method}),
            json!({"send": {"id": "$id", "result":
                if method == "turn/steer" { json!({"turnId": "t-1"}) } else { json!({}) }}}),
            turn_completed("completed"),
        ]);
        let mut f = spawn(&format!("starting-{name}"), &script);
        f.ready();
        f.a.prompt_rendered(input("in-1"), vec!["go".into()])
            .unwrap();
        assert!(f.a.status().turn_starting, "{name}");
        write(&mut f.a).unwrap_or_else(|e| panic!("{name}: {e}"));
        let written = f.wrote(|v| v["method"] == method);
        let of = if method == "turn/steer" {
            "expectedTurnId"
        } else {
            "turnId"
        };
        assert_eq!(written["params"][of], "t-1", "{name}");
        let seen = f.until(result);
        let at = |e: &Event| seen.iter().position(|x| x == e);
        let announced = at(&Event::TurnAnnounced);
        assert!(announced.is_some(), "{name}: {seen:#?}");
        assert!(announced < seen.iter().position(result), "{name}");
    }
}

/// Codex refuses the `turn/start`: the waiting steer then has no turn, is
/// refused as such, and is not written.
#[test]
fn a_steer_waiting_on_a_refused_turn_has_no_turn() {
    let mut script = handshake_as("untrusted");
    script.extend([
        json!({"expect": "turn/start"}),
        json!({"sleep_ms": 100}),
        json!({"send": {"id": "$id", "error": {"code": -32600, "message": "no"}}}),
    ]);
    let mut f = spawn("starting-refused", &script);
    f.ready();
    f.a.prompt_rendered(input("in-1"), vec!["go".into()])
        .unwrap();
    assert_eq!(
        f.a.steer_rendered(input("st-1"), vec!["steered".into()]),
        Err(SendError::NoTurnRunning)
    );
    f.until(|e| {
        *e == Event::Input {
            input: input("in-1"),
            state: InputState::Refused,
        }
    });
    assert!(!f.lines().iter().any(|v| v["method"] == "turn/steer"));
}

/// Codex never answers the `turn/start`: the wait has a bound, and the
/// refusal does not claim that no turn runs.
#[test]
fn a_steer_waits_for_the_turn_only_so_long() {
    let mut script = handshake_as("untrusted");
    script.push(json!({"expect": "turn/start"}));
    let mut f = spawn_with(
        "starting-unanswered",
        &script,
        Config {
            turn_start_wait: Duration::from_millis(200),
            ..Config::default()
        },
    );
    f.ready();
    f.a.prompt_rendered(input("in-1"), vec!["go".into()])
        .unwrap();
    let from = Instant::now();
    assert_eq!(
        f.a.steer_rendered(input("st-1"), vec!["steered".into()]),
        Err(SendError::NotReady)
    );
    assert!(from.elapsed() >= Duration::from_millis(200));
    assert!(!f.lines().iter().any(|v| v["method"] == "turn/steer"));
}
