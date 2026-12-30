//! The protocol state, driven directly: what each Codex message is reported
//! as, and what each command writes.

use super::*;
use crate::Line;
use mitzo_codex_protocol::decode_server;
use mitzo_codex_protocol::methods::{MethodKind, known};
use mitzo_harness::{ContentKind, InputPart, Origin};

const THREAD: &str = "thr-1";

/// A protocol state and everything it wrote and reported.
struct Drive {
    p: CodexProtocol,
    out: VecDeque<Fact>,
    lines: Vec<String>,
    events: Vec<Event>,
}

impl Drive {
    fn new(handshake: Handshake) -> Self {
        let mut d = Drive {
            p: CodexProtocol::new(handshake, 8),
            out: VecDeque::new(),
            lines: Vec::new(),
            events: Vec::new(),
        };
        d.step(Step::Initialize);
        d
    }

    /// A state whose handshake has completed.
    fn ready() -> Self {
        let mut d = Drive::new(Handshake::new(ThreadOpen::Start));
        d.codex(json!({"id": 1, "result": init_result()}));
        d.codex(json!({"id": 2, "result": thread_result("untrusted", "dangerFullAccess")}));
        assert_eq!(d.take(), vec![Event::Ready]);
        d.lines.clear();
        d
    }

    /// Writes `cmd` as the driver would: prepare, make a line, commit.
    fn write(&mut self, cmd: CodexCommand) -> Result<(), SendError> {
        let msg = self.p.prepare(&cmd).map_err(SendError::from)?;
        let line = Line::encode(&msg).expect("a typed message makes a line");
        self.lines.push(line.as_str().to_string());
        self.p.commit(cmd, &mut self.out);
        self.drain();
        Ok(())
    }

    fn step(&mut self, s: Step) {
        self.write(CodexCommand::Step(s)).expect("the step is due");
    }

    fn send(&mut self, c: Command) -> Result<(), SendError> {
        self.write(CodexCommand::Kernel(c))
    }

    /// Feeds one line Codex wrote.
    fn codex(&mut self, v: Value) {
        let m = decode_server(&v.to_string()).expect("a server line");
        self.p.on_output(m, &mut self.out);
        self.drain();
    }

    /// Writes every step asked for, as the adapter does, and keeps events.
    fn drain(&mut self) {
        while let Some(f) = self.out.pop_front() {
            match f {
                Fact::Event(e) => self.events.push(e),
                Fact::Write(s) => {
                    let _ = self.write(CodexCommand::Step(s));
                }
            }
        }
    }

    fn take(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    /// A prompt `input`, answered with Codex turn `turn` and started.
    fn turn(&mut self, input: &str, turn: &str) {
        self.send(prompt(input)).unwrap();
        let id = self.p.next_id - 1;
        self.codex(json!({"id": id, "result": {"turn": turn_value(turn, "inProgress")}}));
        self.codex(turn_note("turn/started", turn, "inProgress"));
        assert_eq!(self.take(), vec![Event::TurnAnnounced]);
        self.lines.clear();
    }
}

fn init_result() -> Value {
    json!({"userAgent": "fake", "codexHome": "/h", "platformFamily": "unix", "platformOs": "macos"})
}

fn thread_value(id: &str) -> Value {
    json!({
        "id": id, "sessionId": id, "cwd": "/w", "ephemeral": false, "modelProvider": "stub",
        "preview": "", "projectId": null, "cliVersion": "0.171.0", "createdAt": 1,
        "updatedAt": 1, "source": "appServer", "status": {"type": "idle"}, "turns": []
    })
}

fn thread_result(policy: &str, sandbox: &str) -> Value {
    thread_reply(policy, sandbox, "user")
}

fn thread_reply(policy: &str, sandbox: &str, reviewer: &str) -> Value {
    json!({
        "thread": thread_value(THREAD), "model": "m", "modelProvider": "stub", "cwd": "/w",
        "approvalPolicy": policy, "approvalsReviewer": reviewer, "sandbox": {"type": sandbox}
    })
}

fn turn_value(id: &str, status: &str) -> Value {
    json!({"id": id, "items": [], "status": status})
}

fn turn_note(method: &str, turn: &str, status: &str) -> Value {
    json!({"method": method, "params": {"threadId": THREAD, "turn": turn_value(turn, status)}})
}

fn input(s: &str) -> InputId {
    InputId::new(s).unwrap()
}

fn owner(text: &str) -> Vec<InputPart> {
    vec![InputPart {
        origin: Origin::Owner,
        text: text.into(),
    }]
}

fn prompt(id: &str) -> Command {
    Command::Prompt {
        input: input(id),
        parts: owner("hello"),
    }
}

fn approval(id: i64, method: &str, turn: &str, item: &str) -> Value {
    json!({"id": id, "method": method, "params": {
        "threadId": THREAD, "turnId": turn, "itemId": item, "startedAtMs": 1, "command": "ls"
    }})
}

/// A file change approval as Codex 0.171.0 sends it (fixture
/// `file_change_accept`): no path and no diff.
fn file_change_approval(id: i64, turn: &str, item: &str) -> Value {
    json!({"id": id, "method": "item/fileChange/requestApproval", "params": {
        "threadId": THREAD, "turnId": turn, "itemId": item, "startedAtMs": 1,
        "reason": null, "grantRoot": null
    }})
}

/// The changes of the `file_change_accept` fixture's patch.
fn patch_changes() -> Value {
    json!([{"path": "/w/patched.txt", "kind": {"type": "add"}, "diff": "mitzo fixture\n"}])
}

/// A `fileChange` item's `item/started` or `item/completed`, as in the
/// `file_change_accept` fixture.
fn file_change_item(method: &str, turn: &str, item: &str, status: &str) -> Value {
    let at = if method == "item/started" {
        "startedAtMs"
    } else {
        "completedAtMs"
    };
    json!({"method": method, "params": {
        "threadId": THREAD, "turnId": turn, at: 1,
        "item": {"type": "fileChange", "id": item, "changes": patch_changes(), "status": status}
    }})
}

fn completed(turn: &str, item: Value) -> Value {
    json!({"method": "item/completed", "params": {
        "threadId": THREAD, "turnId": turn, "completedAtMs": 1, "item": item
    }})
}

fn command_item(method: &str, turn: &str, item: &str, status: &str) -> Value {
    let at = if method == "item/started" {
        "startedAtMs"
    } else {
        "completedAtMs"
    };
    json!({"method": method, "params": {
        "threadId": THREAD, "turnId": turn, at: 1,
        "item": {"type": "commandExecution", "id": item, "command": "ls", "commandActions": [],
                 "cwd": "/w", "status": status, "exitCode": 0, "aggregatedOutput": "out"}
    }})
}

fn answer(item: &str, allow: bool) -> Command {
    Command::Answer {
        tool_call: item.into(),
        route: GateRoute::Permission,
        allow,
        reason: None,
    }
}

#[test]
fn the_handshake_sends_the_gate_settings_and_reports_ready() {
    let mut h = Handshake::new(ThreadOpen::Start);
    h.developer_instructions = Some("be brief".into());
    h.dynamic_tools = vec![DynamicTool {
        name: "mitzo_probe".into(),
        description: "probe".into(),
        input_schema: json!({"type": "object"}),
    }];
    let mut d = Drive::new(h);
    assert_eq!(d.p.status().phase, Phase::Initializing);
    d.codex(json!({"id": 1, "result": init_result()}));
    assert_eq!(d.p.status().phase, Phase::Opening);
    d.codex(json!({"id": 2, "result": thread_result("untrusted", "dangerFullAccess")}));
    assert_eq!(d.take(), vec![Event::Ready]);
    assert_eq!(
        d.lines,
        vec![
            format!(
                r#"{{"id":1,"method":"initialize","params":{{"capabilities":{{"experimentalApi":true}},"clientInfo":{{"name":"mitzo-codex-adapter","version":"{}"}}}}}}"#,
                env!("CARGO_PKG_VERSION")
            ),
            r#"{"method":"initialized"}"#.to_string(),
            r#"{"id":2,"method":"thread/start","params":{"approvalPolicy":"untrusted","developerInstructions":"be brief","dynamicTools":[{"description":"probe","inputSchema":{"type":"object"},"name":"mitzo_probe","type":"function"}],"sandbox":"danger-full-access"}}"#.to_string(),
        ]
    );
    assert_eq!(
        d.p.saved_state(),
        Some(SavedState {
            harness_session: THREAD.into()
        })
    );
}

#[test]
fn a_resume_sends_the_gate_settings_too() {
    let mut h = Handshake::new(ThreadOpen::Resume {
        thread_id: THREAD.into(),
    });
    h.developer_instructions = Some("be brief".into());
    let mut d = Drive::new(h);
    d.codex(json!({"id": 1, "result": init_result()}));
    assert_eq!(
        d.lines[2],
        r#"{"id":2,"method":"thread/resume","params":{"approvalPolicy":"untrusted","developerInstructions":"be brief","sandbox":"danger-full-access","threadId":"thr-1"}}"#
    );
    // No tools: no experimental opt-in.
    assert!(!d.lines[0].contains("experimentalApi"));
    d.codex(json!({"id": 2, "result": thread_result("untrusted", "dangerFullAccess")}));
    assert_eq!(d.take(), vec![Event::Ready]);
}

#[test]
fn a_reply_with_other_settings_fails_the_handshake() {
    for (policy, sandbox, reviewer, says) in [
        (
            "never",
            "dangerFullAccess",
            "user",
            "approvalPolicy is \"never\"",
        ),
        (
            "on-request",
            "dangerFullAccess",
            "user",
            "approvalPolicy is \"on-request\"",
        ),
        (
            "untrusted",
            "readOnly",
            "user",
            "sandbox is {\"type\":\"readOnly\"}",
        ),
        // Approvals routed to Codex's automatic reviewer never reach the
        // kernel.
        (
            "untrusted",
            "dangerFullAccess",
            "auto_review",
            "approvalsReviewer is \"auto_review\", but \"user\" is required",
        ),
    ] {
        let mut d = Drive::new(Handshake::new(ThreadOpen::Start));
        d.codex(json!({"id": 1, "result": init_result()}));
        d.codex(json!({"id": 2, "result": thread_reply(policy, sandbox, reviewer)}));
        let ev = d.take();
        assert_eq!(ev.len(), 1, "{ev:?}");
        let Event::Invalid { detail } = &ev[0] else {
            panic!("{ev:?}")
        };
        assert!(
            detail.contains("thread/start") && detail.contains(says),
            "{detail}"
        );
        assert!(matches!(d.p.status().phase, Phase::Failed(_)));
        assert!(matches!(
            d.send(prompt("in-1")),
            Err(SendError::Violated(_))
        ));
    }
    // A reviewer that is not a string fails it too.
    let mut d = Drive::new(Handshake::new(ThreadOpen::Start));
    d.codex(json!({"id": 1, "result": init_result()}));
    let mut reply = thread_result("untrusted", "dangerFullAccess");
    reply["approvalsReviewer"] = Value::Null;
    d.codex(json!({"id": 2, "result": reply}));
    let ev = d.take();
    assert!(
        matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("approvalsReviewer is null")),
        "{ev:?}"
    );
}

#[test]
fn a_refused_step_fails_the_handshake() {
    let mut d = Drive::new(Handshake::new(ThreadOpen::Resume {
        thread_id: "gone".into(),
    }));
    d.codex(json!({"id": 1, "result": init_result()}));
    d.codex(json!({"id": 2, "error": {"code": -32600, "message": "no such thread"}}));
    let ev = d.take();
    assert!(
        matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("thread/resume") && detail.contains("no such thread")),
        "{ev:?}"
    );
    assert!(!ev.contains(&Event::Ready));
}

#[test]
fn commands_wait_for_the_handshake() {
    let mut d = Drive::new(Handshake::new(ThreadOpen::Start));
    assert_eq!(d.send(prompt("in-1")), Err(SendError::NotReady));
    assert_eq!(
        d.write(CodexCommand::Step(Step::Thread)),
        Err(SendError::Unsupported("this handshake step is not due"))
    );
}

#[test]
fn a_prompt_is_framed_and_paired_from_its_answer() {
    let mut d = Drive::ready();
    d.send(prompt("in-1")).unwrap();
    let frames = frame::render(&input("in-1"), &owner("hello")).unwrap();
    assert_eq!(
        d.take_lines(),
        vec![
            json!({"id": 3, "method": "turn/start", "params": {
                "clientUserMessageId": "in-1", "threadId": THREAD,
                "input": [{"type": "text", "text": frames[0]}]
            }})
            .to_string()
        ]
    );
    assert_eq!(d.send(prompt("in-2")), Err(SendError::TurnRunning));
    // The turn's notifications before its answer: the end is held until the
    // answer pairs the turn with the prompt.
    d.codex(turn_note("turn/started", "t-1", "inProgress"));
    d.codex(turn_note("turn/completed", "t-1", "completed"));
    assert_eq!(d.take(), vec![Event::TurnAnnounced]);
    d.codex(json!({"id": 3, "result": {"turn": turn_value("t-1", "inProgress")}}));
    assert_eq!(
        d.take(),
        vec![Event::TurnResult {
            input: Some(input("in-1")),
            is_error: false
        }]
    );
    assert!(!d.p.status().turn_running);
    // An input is never written twice.
    assert!(matches!(
        d.send(prompt("in-1")),
        Err(SendError::InvalidInput(_))
    ));
}

#[test]
fn turn_status_sets_the_error_flag() {
    for (status, is_error) in [
        ("completed", false),
        ("interrupted", true),
        ("failed", true),
    ] {
        let mut d = Drive::ready();
        d.turn("in-1", "t-1");
        d.codex(turn_note("turn/completed", "t-1", status));
        assert_eq!(
            d.take(),
            vec![Event::TurnResult {
                input: Some(input("in-1")),
                is_error
            }]
        );
    }
}

#[test]
fn a_turn_codex_began_is_reported_and_names_no_input() {
    let mut d = Drive::ready();
    d.codex(turn_note("turn/started", "t-9", "inProgress"));
    assert_eq!(d.take(), vec![Event::TurnAnnounced]);
    assert_eq!(d.send(prompt("in-1")), Err(SendError::TurnRunning));
    d.codex(turn_note("turn/completed", "t-9", "completed"));
    assert_eq!(
        d.take(),
        vec![Event::TurnResult {
            input: None,
            is_error: false
        }]
    );
    d.send(prompt("in-1")).unwrap();
}

#[test]
fn a_refused_prompt_is_reported_refused() {
    let mut d = Drive::ready();
    d.send(prompt("in-1")).unwrap();
    d.codex(json!({"id": 3, "error": {"code": -32600, "message": "no"}}));
    assert_eq!(
        d.take(),
        vec![Event::Input {
            input: input("in-1"),
            state: InputState::Refused
        }]
    );
    assert!(!d.p.status().turn_running);
}

#[test]
fn an_approval_is_a_gate_keyed_on_its_item_and_answered_accept_or_decline() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    // The patch's paths and diffs come with its item/started, before its
    // approval, which carries none.
    d.codex(file_change_item(
        "item/started",
        "t-1",
        "call_2",
        "inProgress",
    ));
    d.codex(file_change_approval(1, "t-1", "call_2"));
    let ev = d.take();
    assert_eq!(
        ev,
        vec![
            Event::Gate {
                route: GateRoute::Permission,
                tool_call: "call_1".into(),
                tool: TOOL_COMMAND.into(),
                args: json!({"startedAtMs": 1, "command": "ls"}),
            },
            Event::Gate {
                route: GateRoute::Permission,
                tool_call: "call_2".into(),
                tool: TOOL_FILE_CHANGE.into(),
                args: json!({
                    "startedAtMs": 1, "reason": null, "grantRoot": null,
                    "changes": patch_changes()
                }),
            },
        ]
    );
    // Codex has no hook route.
    assert_eq!(
        d.send(Command::Answer {
            tool_call: "call_1".into(),
            route: GateRoute::Hook,
            allow: true,
            reason: None
        }),
        Err(SendError::UnknownCall("call_1".into()))
    );
    d.send(answer("call_1", true)).unwrap();
    d.send(answer("call_2", false)).unwrap();
    assert_eq!(
        d.take_lines(),
        vec![
            r#"{"id":0,"result":{"decision":"accept"}}"#,
            r#"{"id":1,"result":{"decision":"decline"}}"#
        ]
    );
    assert_eq!(
        d.send(answer("call_1", true)),
        Err(SendError::UnknownCall("call_1".into()))
    );
    // Resolved after the answer: nothing more.
    d.codex(
        json!({"method": "serverRequest/resolved", "params": {"threadId": THREAD, "requestId": 0}}),
    );
    assert_eq!(d.take(), vec![]);
    d.codex(command_item("item/completed", "t-1", "call_1", "completed"));
    let declined = json!({"method": "item/completed", "params": {
        "threadId": THREAD, "turnId": "t-1", "completedAtMs": 1,
        "item": {"type": "fileChange", "id": "call_2", "changes": [], "status": "declined"}
    }});
    d.codex(declined);
    assert_eq!(
        d.take(),
        vec![Event::ToolResult {
            tool_call: "call_1".into(),
            is_error: false,
            uncertain: false,
            content: "out".into()
        }]
    );
}

#[test]
fn a_file_change_approval_with_no_started_item_says_its_paths_are_unknown() {
    // Rule 1: the adapter does not decline it itself; the gate is reported
    // with the paths explicitly unknown, and the kernel decides.
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    // An item/started for the same item in another turn is not this one's.
    d.codex(file_change_item(
        "item/started",
        "t-0",
        "call_2",
        "inProgress",
    ));
    d.codex(file_change_approval(0, "t-1", "call_2"));
    assert_eq!(
        d.take(),
        vec![Event::Gate {
            route: GateRoute::Permission,
            tool_call: "call_2".into(),
            tool: TOOL_FILE_CHANGE.into(),
            args: json!({
                "startedAtMs": 1, "reason": null, "grantRoot": null,
                "changes": null, PATHS_UNKNOWN: true
            }),
        }]
    );
    assert_eq!(d.p.status().violated, None);
}

#[test]
fn file_changes_are_kept_until_their_approval_item_or_turn_ends() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(file_change_item("item/started", "t-1", "a", "inProgress"));
    d.codex(file_change_item("item/started", "t-1", "b", "inProgress"));
    d.codex(file_change_item("item/started", "t-1", "c", "inProgress"));
    assert_eq!(d.p.file_changes.len(), 3);
    d.codex(file_change_approval(0, "t-1", "a"));
    assert_eq!(d.p.file_changes.len(), 2);
    d.codex(file_change_item("item/completed", "t-1", "b", "declined"));
    assert_eq!(d.p.file_changes.len(), 1);
    d.codex(turn_note("turn/completed", "t-1", "interrupted"));
    assert!(d.p.file_changes.is_empty());
    // Bounded: more started and not asked about than requests may be open.
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    for i in 0..9 {
        d.codex(file_change_item(
            "item/started",
            "t-1",
            &format!("p{i}"),
            "inProgress",
        ));
    }
    let ev = d.take();
    assert!(
        matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("more than 8 file changes")),
        "{ev:?}"
    );
}

#[test]
fn an_expired_approval_is_answered_decline() {
    // Section 3.6: the kernel expires an approval by answering it deny.
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    d.take();
    d.send(answer("call_1", false)).unwrap();
    assert_eq!(
        d.take_lines(),
        vec![r#"{"id":0,"result":{"decision":"decline"}}"#]
    );
}

#[test]
fn a_second_approval_for_one_item_is_declined_as_a_repeat() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    assert_eq!(d.take().len(), 1);
    d.send(answer("call_1", true)).unwrap();
    d.codex(approval(
        1,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    assert_eq!(d.take(), vec![]);
    assert_eq!(
        d.take_lines(),
        vec![
            r#"{"id":0,"result":{"decision":"accept"}}"#,
            r#"{"id":1,"result":{"decision":"decline"}}"#
        ]
    );
    // The same item ID in a later turn is a new call.
    d.codex(turn_note("turn/completed", "t-1", "completed"));
    d.take();
    d.turn("in-2", "t-2");
    d.codex(approval(
        2,
        "item/commandExecution/requestApproval",
        "t-2",
        "call_1",
    ));
    assert!(matches!(&d.take()[..], [Event::Gate { .. }]));
}

#[test]
fn a_withdrawn_approval_and_a_cancelled_call() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    d.codex(json!({"id": 1, "method": "item/tool/call", "params": {
        "threadId": THREAD, "turnId": "t-1", "callId": "call_dyn", "tool": "mitzo_probe",
        "arguments": {"note": "x"}
    }}));
    assert_eq!(d.take().len(), 2);
    for id in [0, 1] {
        d.codex(json!({"method": "serverRequest/resolved", "params": {"threadId": THREAD, "requestId": id}}));
    }
    assert_eq!(
        d.take(),
        vec![
            Event::Withdraw {
                tool_call: "call_1".into(),
                route: GateRoute::Permission
            },
            Event::InBandCancelled {
                call: "call_dyn".into()
            }
        ]
    );
    assert_eq!(
        d.send(answer("call_1", true)),
        Err(SendError::Withdrawn("call_1".into()))
    );
    assert_eq!(
        d.send(Command::InBandUnknown {
            call: "call_dyn".into()
        }),
        Err(SendError::InBandCancelled("call_dyn".into()))
    );
    assert!(d.take_lines().is_empty());
}

/// An `item/tool/call` of the tool `mitzo_probe`.
fn dynamic_call(id: i64, turn: &str, call: &str, namespace: Value) -> Value {
    json!({"id": id, "method": "item/tool/call", "params": {
        "threadId": THREAD, "turnId": turn, "callId": call, "namespace": namespace,
        "tool": "mitzo_probe", "arguments": {"note": "x"}
    }})
}

/// How Codex ends the item of a dynamic tool call.
fn dynamic_item(turn: &str, call: &str, status: &str) -> Value {
    completed(
        turn,
        json!({"type": "dynamicToolCall", "id": call, "namespace": null, "tool": "mitzo_probe",
            "arguments": {"note": "x"}, "status": status, "contentItems": [],
            "success": status == "completed"}),
    )
}

#[test]
fn what_is_open_when_its_turn_ends_is_withdrawn_before_the_result() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_cmd",
    ));
    d.codex(file_change_item(
        "item/started",
        "t-1",
        "call_patch",
        "inProgress",
    ));
    d.codex(file_change_approval(1, "t-1", "call_patch"));
    d.codex(dynamic_call(2, "t-1", "call_dyn", Value::Null));
    assert_eq!(d.take().len(), 3);
    d.codex(turn_note("turn/completed", "t-1", "completed"));
    let withdrawn = |item: &str| Event::Withdraw {
        tool_call: item.into(),
        route: GateRoute::Permission,
    };
    assert_eq!(
        d.take(),
        vec![
            withdrawn("call_cmd"),
            withdrawn("call_patch"),
            Event::InBandCancelled {
                call: "call_dyn".into()
            },
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: false
            },
        ]
    );
    assert_eq!(
        (d.p.status().open_gates, d.p.status().open_calls),
        (0, 0),
        "{:?}",
        d.p.status()
    );
    // An allow that was on its way is not written.
    for item in ["call_cmd", "call_patch"] {
        assert_eq!(
            d.send(answer(item, true)),
            Err(SendError::Withdrawn(item.into()))
        );
    }
    let result = Command::InBandResult {
        call: "call_dyn".into(),
        ok: true,
        content: "done".into(),
        truncated: false,
    };
    assert_eq!(
        d.send(result),
        Err(SendError::InBandCancelled("call_dyn".into()))
    );
    assert!(d.take_lines().is_empty());
    // What Codex says of them after the turn adds nothing.
    for id in [0, 1] {
        d.codex(json!({"method": "serverRequest/resolved",
            "params": {"threadId": THREAD, "requestId": id}}));
    }
    d.codex(command_item("item/completed", "t-1", "call_cmd", "failed"));
    d.codex(dynamic_item("t-1", "call_dyn", "failed"));
    assert_eq!(d.take(), vec![]);
    // They are forgotten once the next turn has ended.
    d.turn("in-2", "t-2");
    d.codex(turn_note("turn/completed", "t-2", "completed"));
    assert!(d.p.withdrawn.is_empty() && d.p.cancelled.is_empty());
}

#[test]
fn another_turns_end_withdraws_nothing() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    d.codex(dynamic_call(1, "t-1", "call_dyn", Value::Null));
    d.take();
    d.codex(turn_note("turn/started", "t-9", "inProgress"));
    d.codex(turn_note("turn/completed", "t-9", "completed"));
    assert!(
        !(d.take().iter())
            .any(|e| matches!(e, Event::Withdraw { .. } | Event::InBandCancelled { .. }))
    );
    d.send(answer("call_1", true)).unwrap();
    assert_eq!(d.p.status().open_calls, 1);
}

#[test]
fn another_turns_end_forgets_nothing_of_a_running_turn() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    d.codex(dynamic_call(1, "t-1", "call_dyn", Value::Null));
    for id in [0, 1] {
        d.codex(json!({"method": "serverRequest/resolved",
            "params": {"threadId": THREAD, "requestId": id}}));
    }
    d.codex(turn_note("turn/started", "t-9", "inProgress"));
    d.codex(turn_note("turn/completed", "t-9", "completed"));
    d.take();
    // A late answer is told what became of its call.
    assert_eq!(
        d.send(answer("call_1", true)),
        Err(SendError::Withdrawn("call_1".into()))
    );
    let late = Command::InBandNotRun {
        call: "call_dyn".into(),
        reason: "denied".into(),
    };
    assert_eq!(
        d.send(late),
        Err(SendError::InBandCancelled("call_dyn".into()))
    );
    // The withdrawn command's failed item is not one that ran unasked.
    d.codex(command_item("item/completed", "t-1", "call_1", "failed"));
    assert_eq!(d.take(), vec![]);
}

#[test]
fn a_call_codex_fails_before_its_answer_is_cancelled() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(dynamic_call(0, "t-1", "call_dyn", Value::Null));
    d.take();
    // An item of another turn with the same ID is not this call.
    d.codex(dynamic_item("t-0", "call_dyn", "failed"));
    assert_eq!(d.take(), vec![]);
    d.codex(dynamic_item("t-1", "call_dyn", "failed"));
    assert_eq!(
        d.take(),
        vec![Event::InBandCancelled {
            call: "call_dyn".into()
        }]
    );
    let late = Command::InBandNotRun {
        call: "call_dyn".into(),
        reason: "denied".into(),
    };
    assert_eq!(
        d.send(late),
        Err(SendError::InBandCancelled("call_dyn".into()))
    );
    assert!(d.take_lines().is_empty());
    // One that was answered is not cancelled by its item's end.
    d.codex(dynamic_call(1, "t-1", "call_2", Value::Null));
    d.take();
    d.send(Command::InBandNotRun {
        call: "call_2".into(),
        reason: "denied".into(),
    })
    .unwrap();
    d.codex(dynamic_item("t-1", "call_2", "failed"));
    assert_eq!(d.take(), vec![]);
}

#[test]
fn the_sessions_tools_are_declared_and_called_in_one_namespace() {
    let mut h = Handshake::new(ThreadOpen::Start);
    h.namespace = Some(IN_BAND_NAMESPACE.into());
    h.dynamic_tools = vec![DynamicTool {
        name: "mitzo_probe".into(),
        description: "probe".into(),
        input_schema: json!({"type": "object"}),
    }];
    let opened = |open: ThreadOpen| {
        let mut d = Drive::new(Handshake { open, ..h.clone() });
        d.codex(json!({"id": 1, "result": init_result()}));
        d.codex(json!({"id": 2, "result": thread_result("untrusted", "dangerFullAccess")}));
        assert_eq!(d.take(), vec![Event::Ready]);
        d
    };
    let resume = ThreadOpen::Resume {
        thread_id: THREAD.into(),
    };
    let mut d = opened(ThreadOpen::Start);
    let start: Value = serde_json::from_str(d.lines.last().unwrap()).unwrap();
    assert_eq!(
        start["params"]["dynamicTools"],
        json!([{"type": "namespace", "name": "mitzo", "description": IN_BAND_NAMESPACE_DESCRIPTION,
            "tools": [{"type": "function", "name": "mitzo_probe", "description": "probe",
                "inputSchema": {"type": "object"}}]}])
    );
    d.turn("in-1", "t-1");
    d.take();
    d.codex(dynamic_call(0, "t-1", "call_1", json!("mitzo")));
    // The namespace is Codex's; the kernel sees the tool's own name.
    assert!(
        matches!(&d.take()[..], [Event::InBand { tool, .. }] if tool == "mitzo_probe"),
        "{:?}",
        d.p.status()
    );
    // A call that names another namespace, or none, is no tool of the
    // session, and a resumed thread is held to the same name.
    for open in [ThreadOpen::Start, resume] {
        for other in [json!("functions"), Value::Null] {
            let mut d = opened(open.clone());
            d.turn("in-1", "t-1");
            d.take();
            d.codex(dynamic_call(0, "t-1", "call_1", other));
            let ev = d.take();
            assert!(
                matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("namespace")),
                "{ev:?}"
            );
        }
    }
}

#[test]
fn an_in_band_call_round_trips() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    for (id, call) in [(0, "c-ok"), (1, "c-unknown"), (2, "c-not-run")] {
        d.codex(json!({"id": id, "method": "item/tool/call", "params": {
            "threadId": THREAD, "turnId": "t-1", "callId": call, "namespace": null,
            "tool": "mitzo_probe", "arguments": {"note": "x"}
        }}));
    }
    assert_eq!(
        d.take()[0],
        Event::InBand {
            call: "c-ok".into(),
            tool: "mitzo_probe".into(),
            args: json!({"note": "x"})
        }
    );
    d.send(Command::InBandResult {
        call: "c-ok".into(),
        ok: true,
        content: "done".into(),
        truncated: false,
    })
    .unwrap();
    d.send(Command::InBandUnknown {
        call: "c-unknown".into(),
    })
    .unwrap();
    d.send(Command::InBandNotRun {
        call: "c-not-run".into(),
        reason: "denied".into(),
    })
    .unwrap();
    assert_eq!(
        d.take_lines(),
        vec![
            r#"{"id":0,"result":{"contentItems":[{"text":"done","type":"inputText"}],"success":true}}"#,
            r#"{"id":1,"result":{"contentItems":[{"text":"The outcome of this call is unknown. Do not retry it.","type":"inputText"}],"success":false}}"#,
            r#"{"id":2,"result":{"contentItems":[{"text":"Not run: denied","type":"inputText"}],"success":false}}"#,
        ]
    );
    assert_eq!(
        d.send(Command::InBandUnknown {
            call: "c-ok".into()
        }),
        Err(SendError::UnknownCall("c-ok".into()))
    );
}

#[test]
fn steer_and_interrupt_name_the_running_turn() {
    let mut d = Drive::ready();
    assert_eq!(
        d.send(Command::Interrupt {
            turn: input("in-1")
        }),
        Err(SendError::NoTurnRunning)
    );
    d.turn("in-1", "t-1");
    let steer = |id: &str| Command::Steer {
        input: input(id),
        turn: input("in-1"),
        parts: owner("more"),
    };
    d.send(steer("st-1")).unwrap();
    d.send(steer("st-2")).unwrap();
    assert_eq!(
        d.send(Command::Interrupt {
            turn: input("other")
        }),
        Err(SendError::NoTurnRunning)
    );
    d.send(Command::Interrupt {
        turn: input("in-1"),
    })
    .unwrap();
    let lines = d.take_lines();
    let v: Vec<Value> = lines
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(v[0]["method"], "turn/steer");
    assert_eq!(v[0]["params"]["expectedTurnId"], "t-1");
    assert_eq!(v[0]["params"]["clientUserMessageId"], "st-1");
    assert_eq!(
        lines[2],
        r#"{"id":6,"method":"turn/interrupt","params":{"threadId":"thr-1","turnId":"t-1"}}"#
    );
    d.codex(json!({"id": 4, "result": {"turnId": "t-1"}}));
    d.codex(json!({"id": 5, "error": {"code": -32600, "message": "no active turn to steer"}}));
    d.codex(json!({"id": 6, "result": {}}));
    assert_eq!(
        d.take(),
        vec![
            Event::Input {
                input: input("st-1"),
                state: InputState::Queued
            },
            Event::Input {
                input: input("st-2"),
                state: InputState::Refused
            },
        ]
    );
}

#[test]
fn every_server_request_is_answered_refused_or_a_violation() {
    // The closed list's ten server requests: three answered by the kernel,
    // five refused typed, two violations.
    let answered = [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
        "item/tool/call",
    ];
    let refused = [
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
    let violations = [
        (
            "mcpServer/elicitation/request",
            json!({"threadId": THREAD, "serverName": "s"}),
        ),
        ("attestation/generate", json!({})),
    ];
    let mut all: Vec<&str> = answered.to_vec();
    all.extend(refused.iter().map(|(m, _)| *m));
    all.extend(violations.iter().map(|(m, _)| *m));
    all.sort_unstable();
    let mut listed: Vec<&str> = known(MethodKind::ServerRequest).collect();
    listed.sort_unstable();
    assert_eq!(all, listed);

    let mut d = Drive::ready();
    for (i, (method, params)) in refused.iter().enumerate() {
        d.codex(json!({"id": 10 + i, "method": method, "params": params}));
    }
    assert_eq!(d.take(), vec![], "a refusal reports nothing to the kernel");
    let lines = d.take_lines();
    assert_eq!(lines.len(), refused.len());
    for (i, (method, _)) in refused.iter().enumerate() {
        assert_eq!(
            lines[i],
            json!({"id": 10 + i, "error": {"code": mitzo_codex_protocol::REFUSED,
                "message": format!("{method} is not provided for by this session's manifest")}})
            .to_string()
        );
    }
    assert_eq!(d.p.status().refusals, refused.len());
    assert_eq!(d.p.status().violated, None);

    for (method, params) in violations {
        let mut d = Drive::ready();
        d.codex(json!({"id": 0, "method": method, "params": params}));
        let ev = d.take();
        assert!(
            matches!(&ev[..], [Event::Invalid { detail }] if detail.contains(method)),
            "{ev:?}"
        );
        assert!(d.take_lines().is_empty());
        assert!(matches!(
            d.send(prompt("in-1")),
            Err(SendError::Violated(_))
        ));
    }
}

#[test]
fn a_method_off_the_list_is_a_violation_and_one_on_it_is_display_only() {
    let mut d = Drive::ready();
    d.codex(json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {}}}));
    d.codex(json!({"method": "item/agentMessage/delta", "params": {"delta": "x"}}));
    assert_eq!(d.take(), vec![]);
    d.codex(json!({"method": "from/the/future", "params": {}}));
    assert!(
        matches!(&d.take()[..], [Event::Invalid { detail }] if detail.contains("from/the/future"))
    );
    let mut d = Drive::ready();
    d.codex(json!({"id": 0, "method": "item/new/request", "params": {}}));
    assert!(matches!(&d.take()[..], [Event::Invalid { .. }]));
}

#[test]
fn a_command_that_ran_without_an_accepted_approval_is_a_violation() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(command_item("item/started", "t-1", "call_1", "inProgress"));
    d.codex(command_item("item/completed", "t-1", "call_1", "completed"));
    let ev = d.take();
    assert!(
        matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("no accepted approval")),
        "{ev:?}"
    );
}

#[test]
fn an_accept_in_one_turn_does_not_cover_the_same_item_id_in_the_next() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    d.send(answer("call_1", true)).unwrap();
    // The accepted item never completes; its turn ends.
    d.codex(turn_note("turn/completed", "t-1", "interrupted"));
    d.take();
    // The same item ID in turn 2 runs with no approval at all.
    d.turn("in-2", "t-2");
    d.codex(command_item("item/started", "t-2", "call_1", "inProgress"));
    d.codex(command_item("item/completed", "t-2", "call_1", "completed"));
    let ev = d.take();
    assert!(
        matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("no accepted approval")),
        "{ev:?}"
    );
}

#[test]
fn a_withdrawal_in_one_turn_does_not_excuse_a_failure_in_another() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t-1",
        "call_1",
    ));
    d.codex(
        json!({"method": "serverRequest/resolved", "params": {"threadId": THREAD, "requestId": 0}}),
    );
    d.take();
    // A failed item of another turn with the same ID was never asked about:
    // it may have run.
    d.codex(command_item("item/completed", "t-9", "call_1", "failed"));
    let ev = d.take();
    assert!(
        matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("no accepted approval")),
        "{ev:?}"
    );
}

#[test]
fn a_completed_mcp_call_or_other_tool_run_is_a_violation() {
    let mcp = json!({"type": "mcpToolCall", "id": "m1", "server": "s", "tool": "x",
                     "arguments": {}, "status": "completed"});
    let web = json!({"type": "webSearch", "id": "w1", "query": "q"});
    let image = json!({"type": "imageView", "id": "v1", "path": "/etc/passwd"});
    let future = json!({"type": "fromTheFuture", "id": "f1"});
    for (item, says) in [
        (mcp, "no MCP server is configured"),
        (web, "a webSearch item ran"),
        (image, "a imageView item ran"),
        (future, "outside the pinned protocol: fromTheFuture"),
    ] {
        let mut d = Drive::ready();
        d.turn("in-1", "t-1");
        d.codex(completed("t-1", item));
        let ev = d.take();
        assert!(
            matches!(&ev[..], [Event::Invalid { detail }] if detail.contains(says)),
            "{says}: {ev:?}"
        );
        assert!(matches!(
            d.send(prompt("in-2")),
            Err(SendError::Violated(_))
        ));
    }
    // Items that run nothing stay display-only.
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(completed(
        "t-1",
        json!({"type": "plan", "id": "p1", "text": "step"}),
    ));
    d.codex(completed(
        "t-1",
        json!({"type": "contextCompaction", "id": "c1"}),
    ));
    assert_eq!(d.take(), vec![]);
    assert_eq!(d.p.status().violated, None);
}

#[test]
fn an_unaccepted_item_with_a_status_outside_the_pinned_set_fails_closed() {
    let command = command_item("item/completed", "t-1", "call_1", "halfDone");
    let patch = file_change_item("item/completed", "t-1", "call_2", "halfDone");
    for line in [command, patch] {
        let mut d = Drive::ready();
        d.turn("in-1", "t-1");
        d.codex(line);
        let ev = d.take();
        assert!(
            matches!(&ev[..], [Event::Invalid { detail }] if detail.contains("ended halfDone with no accepted approval")),
            "{ev:?}"
        );
    }
    // `declined` says it did not run.
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(file_change_item(
        "item/completed",
        "t-1",
        "call_2",
        "declined",
    ));
    assert_eq!(d.take(), vec![]);
}

#[test]
fn requests_for_another_thread_or_before_the_thread_are_violations() {
    let mut d = Drive::ready();
    d.codex(
        json!({"id": 0, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": "other", "turnId": "t", "itemId": "i", "startedAtMs": 1
        }}),
    );
    assert!(matches!(&d.take()[..], [Event::Invalid { .. }]));
    let mut d = Drive::new(Handshake::new(ThreadOpen::Start));
    d.codex(approval(
        0,
        "item/commandExecution/requestApproval",
        "t",
        "i",
    ));
    assert!(matches!(&d.take()[..], [Event::Invalid { .. }]));
}

#[test]
fn errors_closing_and_exits() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    d.codex(json!({"method": "error", "params": {
        "error": {"message": "model refused"}, "threadId": THREAD, "turnId": "t-1", "willRetry": false
    }}));
    d.codex(turn_note("turn/completed", "t-1", "failed"));
    assert_eq!(
        d.take(),
        vec![
            Event::Content {
                kind: ContentKind::Output,
                text: "Codex reported an error: model refused".into()
            },
            Event::TurnResult {
                input: Some(input("in-1")),
                is_error: true
            }
        ]
    );
    d.codex(json!({"method": "thread/closed", "params": {"threadId": THREAD}}));
    d.p.output_closed(&mut d.out);
    d.p.exited(ProcessExit::Code(0), &mut d.out);
    d.drain();
    assert_eq!(d.take(), vec![Event::Exited]);
    assert_eq!(d.send(prompt("in-2")), Err(SendError::Closed));
}

#[test]
fn a_violation_from_the_driver_stops_writes() {
    let mut d = Drive::ready();
    d.p.on_violation(
        Violation::Undecodable(decode_server("not json").unwrap_err()),
        &mut d.out,
    );
    d.drain();
    assert!(
        matches!(&d.take()[..], [Event::Invalid { detail }] if detail.contains("not a protocol message"))
    );
    assert!(matches!(
        d.send(prompt("in-1")),
        Err(SendError::Violated(_))
    ));
}

#[test]
fn open_requests_are_bounded() {
    let mut d = Drive::ready();
    d.turn("in-1", "t-1");
    for i in 0..9 {
        d.codex(approval(
            i,
            "item/commandExecution/requestApproval",
            "t-1",
            &format!("c{i}"),
        ));
    }
    let ev = d.take();
    assert_eq!(ev.len(), 9);
    assert!(matches!(&ev[8], Event::Invalid { detail } if detail.contains("more than 8")));
}
