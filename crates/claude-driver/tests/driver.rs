//! The driver over real pipes, with a scripted Claude Code on the other end
//! and a recording kernel: what it writes for the kernel's actions, and what
//! it reports for the harness's messages.

use std::io::Write;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mitzo_claude_driver::{Diagnostic, Driver, DriverConfig, InstanceIo, KernelGone, KernelSink};
use mitzo_harness::{InBandTool, LaunchPlan, ToolFunction};
use mitzo_kernel::ids::{InstanceNo, SessionId, ToolName, TurnId};
use mitzo_kernel::op::ReportKind;
use mitzo_kernel::ports::{
    Delivery, Dest, HarnessAction, HarnessEvent, Outbound, ProviderAction, Transport,
};
use mitzo_kernel::record::ContentKind;
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(10);
const S: SessionId = SessionId(7);
const I: InstanceNo = InstanceNo(1);
const T: TurnId = TurnId(0x00112233_44556677_8899aabb_ccddeeff);
const T2: TurnId = TurnId(0xffeeddcc_bbaa9988_77665544_33221100);

#[derive(Default)]
struct Recorded {
    events: Vec<(SessionId, InstanceNo, HarnessEvent)>,
    ready: Vec<SessionId>,
    diagnostics: Vec<Diagnostic>,
    /// Everything the kernel was told, in order: `event`, `ready` or
    /// `diag:<code>`.
    order: Vec<String>,
}

/// A kernel that records what it is told.
#[derive(Default)]
struct Kernel {
    rec: Mutex<Recorded>,
    changed: Condvar,
    gone: std::sync::atomic::AtomicBool,
}

impl KernelSink for Kernel {
    fn harness(
        &self,
        session: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
    ) -> Result<(), KernelGone> {
        if self.gone.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KernelGone);
        }
        let mut rec = self.rec.lock().unwrap();
        rec.events.push((session, instance, event));
        rec.order.push("event".into());
        self.changed.notify_all();
        Ok(())
    }

    fn transport_ready(&self, session: SessionId) -> Result<(), KernelGone> {
        let mut rec = self.rec.lock().unwrap();
        rec.ready.push(session);
        rec.order.push("ready".into());
        self.changed.notify_all();
        Ok(())
    }

    fn diagnostic(&self, d: Diagnostic) {
        let mut rec = self.rec.lock().unwrap();
        rec.order.push(format!("diag:{}", d.code));
        rec.diagnostics.push(d);
        self.changed.notify_all();
    }
}

impl Kernel {
    /// Wait until `f` holds of what was recorded.
    fn until<R>(&self, what: &str, f: impl Fn(&Recorded) -> Option<R>) -> R {
        let end = Instant::now() + WAIT;
        let mut rec = self.rec.lock().unwrap();
        loop {
            if let Some(r) = f(&rec) {
                return r;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for {what}; events {:?}, diagnostics {:?}",
                rec.events,
                rec.diagnostics
            );
            rec = self.changed.wait_timeout(rec, left).unwrap().0;
        }
    }

    fn events(&self) -> Vec<HarnessEvent> {
        let rec = self.rec.lock().unwrap();
        rec.events.iter().map(|(_, _, e)| e.clone()).collect()
    }

    /// Wait for the `n`th event (from 1).
    fn event(&self, n: usize) -> HarnessEvent {
        self.until(&format!("event {n}"), |r| {
            r.events.get(n - 1).map(|(s, i, e)| {
                assert_eq!((*s, *i), (S, I));
                e.clone()
            })
        })
    }
}

/// What the driver wrote to Claude Code's standard input.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Written {
    fn lines(&self) -> Vec<Value> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn wrote(&self, f: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + WAIT;
        loop {
            if let Some(l) = self.lines().into_iter().find(|l| f(l)) {
                return l;
            }
            assert!(
                Instant::now() < end,
                "not written; wrote {:?}",
                self.lines()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Claude {
    driver: Driver,
    kernel: Arc<Kernel>,
    out: Option<std::io::PipeWriter>,
    written: Written,
}

fn plan() -> LaunchPlan {
    LaunchPlan {
        argv: vec![],
        env: vec![],
        cwd: "/".into(),
        files: vec![],
        tools: vec![],
        in_band: vec![],
        instructions: None,
        resume: None,
    }
}

impl Claude {
    /// An instance attached, its `initialize` written and not yet answered.
    fn attached(queue: usize) -> Self {
        Self::attached_with(plan(), queue)
    }

    fn attached_with(plan: LaunchPlan, queue: usize) -> Self {
        let kernel = Arc::new(Kernel::default());
        let mut cfg = DriverConfig::new(plan);
        cfg.queue = queue;
        let driver = Driver::new(cfg, kernel.clone());
        let (read, out) = std::io::pipe().unwrap();
        let written = Written::default();
        driver.attach(
            S,
            I,
            InstanceIo {
                stdin: Box::new(written.clone()),
                stdout: Box::new(read),
                pid: None,
            },
        );
        let c = Claude {
            driver,
            kernel,
            out: Some(out),
            written,
        };
        c.written.wrote(|l| l["request"]["subtype"] == "initialize");
        c
    }

    /// An instance whose handshake is complete.
    fn ready() -> Self {
        Self::ready_with(plan())
    }

    fn ready_with(plan: LaunchPlan) -> Self {
        let mut c = Self::attached_with(plan, 64);
        c.say(
            json!({"type": "control_response", "response": {"subtype": "success",
            "request_id": "mitzo-initialize",
            "response": {"commands": [], "pid": 1, "hook_on_failure_supported": true}}}),
        );
        assert_eq!(c.kernel.event(1), HarnessEvent::Ready);
        c.kernel
            .until("transport ready", |r| r.ready.contains(&S).then_some(()));
        c
    }

    fn say(&mut self, v: Value) {
        let out = self.out.as_mut().unwrap();
        writeln!(out, "{v}").unwrap();
        out.flush().unwrap();
    }

    fn send(&self, action: HarnessAction) -> Delivery {
        self.driver
            .transport()
            .try_send(S, &Dest::Harness, &Outbound::Harness(action))
    }

    /// The worker has ended, and has said so.
    fn until_detached(&self) {
        self.kernel.until("the worker's end", |r| {
            r.diagnostics
                .iter()
                .any(|d| d.stage == "worker")
                .then_some(())
        });
        assert_eq!(self.driver.instances(), 0);
    }
}

fn lifecycle(uuid: &str, state: &str) -> Value {
    json!({"type": "command_lifecycle", "command_uuid": uuid, "state": state,
        "uuid": "u-x", "session_id": "fake-session"})
}

#[test]
fn a_turn_runs_end_to_end_by_the_kernels_identifier() {
    let mut c = Claude::ready();
    let frames = vec![
        format!(
            "<mitzo-input id=\"{}\" origin=\"owner\">\nhello\n</mitzo-input id=\"{}\">",
            T.hex(),
            T.hex()
        ),
        "second".to_string(),
    ];
    assert_eq!(
        c.send(HarnessAction::Prompt {
            input: T,
            frames: frames.clone()
        }),
        Delivery::Sent
    );
    // The kernel's frames, written as they are: one user message, one text
    // block per frame, under a uuid of the driver's own.
    let line = c.written.wrote(|l| l["type"] == "user");
    let blocks: Vec<&str> = line["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["text"].as_str().unwrap())
        .collect();
    assert_eq!(blocks, frames);
    let uuid = line["uuid"].as_str().unwrap().to_string();

    c.say(lifecycle(&uuid, "queued"));
    assert_eq!(c.kernel.event(2), HarnessEvent::InputQueued { input: T });
    c.say(
        json!({"type": "system", "subtype": "init", "session_id": "fake-session",
        "uuid": "u-init", "cwd": "/", "model": "m", "tools": [], "mcp_servers": [],
        "permissionMode": "default", "apiKeySource": "none",
        "claude_code_version": "2.1.322", "slash_commands": [], "output_style": "default",
        "skills": [], "plugins": []}),
    );
    assert_eq!(c.kernel.event(3), HarnessEvent::TurnAnnounced);
    c.say(lifecycle(&uuid, "started"));
    assert_eq!(c.kernel.event(4), HarnessEvent::InputStarted { input: T });

    // A tool call reaches the gate, and the kernel's answer is written.
    let args = json!({"command": "ls"});
    c.say(
        json!({"type": "control_request", "request_id": "req-1", "request": {
        "subtype": "hook_callback", "callback_id": "mitzo-gate", "tool_use_id": "toolu_1",
        "input": {"hook_event_name": "PreToolUse", "tool_name": "Bash",
            "tool_input": args, "tool_use_id": "toolu_1"}}}),
    );
    assert_eq!(
        c.kernel.event(5),
        HarnessEvent::Hook {
            tool_call: "toolu_1".into(),
            tool: ToolName::new("Bash"),
            args,
        }
    );
    assert_eq!(
        c.send(HarnessAction::Answer {
            tool_call: "toolu_1".into(),
            report: ReportKind::Hook,
            allow: false,
            reason: Some(mitzo_kernel::ports::DenyCode::Policy),
        }),
        Delivery::Sent
    );
    let answer = c
        .written
        .wrote(|l| l["type"] == "control_response" && l["response"]["request_id"] == "req-1");
    assert_eq!(
        answer["response"]["response"]["hookSpecificOutput"]["permissionDecision"],
        "deny"
    );
    assert_eq!(
        answer["response"]["response"]["hookSpecificOutput"]["permissionDecisionReason"],
        "policy"
    );

    c.say(
        json!({"type": "assistant", "message": {"id": "msg", "model": "m",
        "role": "assistant", "content": [{"type": "text", "text": "hi"}],
        "stop_reason": null, "type": "message",
        "usage": {"input_tokens": 1, "output_tokens": 1}},
        "parent_tool_use_id": null, "session_id": "fake-session", "uuid": "u-a"}),
    );
    assert!(matches!(
        c.kernel.event(6),
        HarnessEvent::Content {
            kind: ContentKind::Output,
            ..
        }
    ));
    // A compaction reaches the kernel as compaction content, in the turn.
    c.say(json!({"type": "system", "subtype": "compact_boundary",
        "session_id": "fake-session", "uuid": "u-c",
        "compact_metadata": {"trigger": "auto", "pre_tokens": 9}}));
    assert!(matches!(
        c.kernel.event(7),
        HarnessEvent::Content {
            kind: ContentKind::Compaction,
            ..
        }
    ));
    c.say(lifecycle(&uuid, "completed"));
    assert_eq!(c.kernel.event(8), HarnessEvent::InputCompleted { input: T });
    c.say(
        json!({"type": "result", "subtype": "success", "is_error": true,
        "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "stop_reason": null,
        "total_cost_usd": 0, "usage": {}, "permission_denials": [], "result": "done",
        "session_id": "fake-session", "uuid": "u-res"}),
    );
    // The error flag, never the subtype.
    assert_eq!(
        c.kernel.event(9),
        HarnessEvent::TurnResult {
            input: T,
            is_error: true
        }
    );

    // The output closing is the instance's exit, and the worker ends.
    c.out = None;
    assert_eq!(c.kernel.event(10), HarnessEvent::Exited);
    c.until_detached();
}

/// The kernel hears a Mitzo tool by the one name its manifest has, on every
/// route. Only a tool of the launch's plan loses the harness's prefix: any
/// other keeps it, so it is never taken for a native tool or another's.
#[test]
fn a_mitzo_tool_has_one_name_on_every_route() {
    let mut c = Claude::ready_with(LaunchPlan {
        in_band: vec![InBandTool {
            function: ToolFunction::MitzoInBand,
            name: "work_update".into(),
            description: "Updates a work item.".into(),
            input_schema: json!({"type": "object"}),
        }],
        ..plan()
    });
    let args = json!({"note": "n"});
    let mut n = 1;
    for (said, heard) in [
        ("mcp__mitzo__work_update", "work_update"),
        ("mcp__mitzo__Bash", "mcp__mitzo__Bash"),
        ("mcp__mitzo__work_update_all", "mcp__mitzo__work_update_all"),
        (
            "mcp__mitzo__mcp__mitzo__work_update",
            "mcp__mitzo__mcp__mitzo__work_update",
        ),
        ("mcp__other__work_update", "mcp__other__work_update"),
        ("Bash", "Bash"),
    ] {
        let (call, tool) = (format!("toolu_{n}"), ToolName::new(heard));
        c.say(
            json!({"type": "control_request", "request_id": format!("h-{n}"), "request": {
            "subtype": "hook_callback", "callback_id": "mitzo-gate", "tool_use_id": call,
            "input": {"hook_event_name": "PreToolUse", "tool_name": said,
                "tool_input": args, "tool_use_id": call}}}),
        );
        let hook = HarnessEvent::Hook {
            tool_call: call.clone(),
            tool: tool.clone(),
            args: args.clone(),
        };
        n += 1;
        assert_eq!(c.kernel.event(n), hook, "{said}");
        c.say(
            json!({"type": "control_request", "request_id": format!("p-{n}"), "request": {
            "subtype": "can_use_tool", "tool_name": said, "input": args,
            "tool_use_id": call}}),
        );
        let permission = HarnessEvent::Permission {
            tool_call: call,
            tool,
            args: args.clone(),
        };
        n += 1;
        assert_eq!(c.kernel.event(n), permission, "{said}");
    }
    // The in-band server is Mitzo's own, so a call to it names no server.
    for (said, heard) in [
        ("work_update", "work_update"),
        ("Bash", "mcp__mitzo__Bash"),
        (
            "mcp__mitzo__work_update",
            "mcp__mitzo__mcp__mitzo__work_update",
        ),
    ] {
        let call = format!("toolu_{n}");
        c.say(
            json!({"type": "control_request", "request_id": format!("m-{n}"), "request": {
            "subtype": "mcp_message", "server_name": "mitzo", "message": {
                "jsonrpc": "2.0", "id": n, "method": "tools/call", "params": {
                    "name": said, "arguments": args,
                    "_meta": {"claudecode/toolUseId": call}}}}}),
        );
        let in_band = HarnessEvent::InBand {
            call,
            tool: ToolName::new(heard),
            args: args.clone(),
        };
        n += 1;
        assert_eq!(c.kernel.event(n), in_band, "{said}");
    }
}

#[test]
fn a_steer_after_its_turn_ended_is_refused_unwritten() {
    let c = Claude::ready();
    assert_eq!(
        c.send(HarnessAction::Steer {
            steer: T2,
            frames: vec!["late".into()],
        }),
        Delivery::Sent
    );
    assert_eq!(c.kernel.event(2), HarnessEvent::InputRefused { input: T2 });
    assert!(!c.written.lines().iter().any(|l| l["type"] == "user"));
    // An interrupt with no turn running is only a diagnostic.
    assert_eq!(c.send(HarnessAction::Interrupt { turn: T }), Delivery::Sent);
    c.kernel.until("not_taken", |r| {
        r.diagnostics
            .iter()
            .any(|d| d.code == "not_taken" && d.detail.starts_with("interrupt"))
            .then_some(())
    });
    assert_eq!(c.kernel.events().len(), 2);
}

#[test]
fn an_answer_for_a_call_the_harness_never_asked_about_is_not_an_event() {
    let c = Claude::ready();
    c.send(HarnessAction::Answer {
        tool_call: "toolu_9".into(),
        report: ReportKind::Permission,
        allow: true,
        reason: None,
    });
    c.kernel.until("not_taken", |r| {
        r.diagnostics
            .iter()
            .any(|d| d.code == "not_taken" && d.detail.starts_with("answer"))
            .then_some(())
    });
    assert_eq!(c.kernel.events(), vec![HarnessEvent::Ready]);
}

#[test]
fn a_harness_that_exits_before_its_handshake_fails_the_launch_once() {
    let mut c = Claude::attached(64);
    c.out = None;
    assert!(matches!(
        c.kernel.event(1),
        HarnessEvent::HandshakeFailed { detail } if detail.contains("before its handshake")
    ));
    c.until_detached();
    assert_eq!(c.kernel.events().len(), 1);
}

#[test]
fn anything_said_before_the_handshake_fails_it_and_nothing_more_is_reported() {
    let mut c = Claude::attached(64);
    c.say(
        json!({"type": "control_response", "response": {"subtype": "error",
        "request_id": "mitzo-initialize", "error": "no"}}),
    );
    assert!(matches!(
        c.kernel.event(1),
        HarnessEvent::HandshakeFailed { .. }
    ));
    // The worker ends at once, and the kernel's later actions for the
    // failed instance are not taken: they stay queued in the kernel.
    c.until_detached();
    assert!(
        c.kernel
            .rec
            .lock()
            .unwrap()
            .diagnostics
            .iter()
            .any(|d| d.code == "handshake_failed")
    );
    assert_eq!(
        c.send(HarnessAction::Prompt {
            input: T,
            frames: vec!["x".into()],
        }),
        Delivery::Full
    );
    c.out = None;
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(c.kernel.events().len(), 1);
    assert!(c.kernel.rec.lock().unwrap().ready.is_empty());
    assert!(!c.written.lines().iter().any(|l| l["type"] == "user"));
}

#[test]
fn a_detached_worker_ends_and_reports_nothing_more() {
    let mut c = Claude::ready();
    c.driver.detach(S, I);
    c.until_detached();
    // Detaching another instance's number changes nothing; nothing said
    // after detaching is reported.
    c.driver.detach(S, InstanceNo(2));
    let _ = c
        .out
        .as_mut()
        .map(|o| writeln!(o, "{}", json!({"type": "system", "subtype": "init"})));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(c.kernel.events(), vec![HarnessEvent::Ready]);
    assert_eq!(c.send(HarnessAction::Interrupt { turn: T }), Delivery::Full);
}

#[test]
fn actions_for_no_instance_or_a_provider_stay_queued() {
    let kernel = Arc::new(Kernel::default());
    let driver = Driver::new(DriverConfig::new(plan()), kernel.clone());
    let mut t = driver.transport();
    let prompt = Outbound::Harness(HarnessAction::Interrupt { turn: T });
    assert_eq!(t.try_send(S, &Dest::Harness, &prompt), Delivery::Full);
    let provider = mitzo_kernel::ids::ProviderName::new("p");
    let invoke = Outbound::Provider(ProviderAction::Query {
        op: mitzo_kernel::op::OpId {
            generation: 0,
            n: 1,
        },
    });
    assert_eq!(
        t.try_send(S, &Dest::Provider(provider), &invoke),
        Delivery::Full
    );
    assert_eq!(t.try_send(S, &Dest::Harness, &invoke), Delivery::Full);
    assert!(
        kernel
            .rec
            .lock()
            .unwrap()
            .diagnostics
            .iter()
            .any(|d| d.code == "provider_action_for_harness")
    );
}

#[test]
fn a_full_queue_is_answered_full_and_the_kernel_is_told_when_it_drains() {
    // A queue of one, and an instance still in its handshake, so nothing
    // is written: the second action finds the queue full.
    let mut c = Claude::attached(1);
    let interrupt = HarnessAction::Interrupt { turn: T };
    assert_eq!(c.send(interrupt.clone()), Delivery::Sent);
    assert_eq!(c.send(interrupt), Delivery::Full);
    // While the handshake is pending nothing is drained, so the kernel is
    // never told there is room.
    std::thread::sleep(Duration::from_millis(100));
    assert!(c.kernel.rec.lock().unwrap().ready.is_empty());
    c.say(
        json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": "mitzo-initialize",
        "response": {"commands": [], "pid": 1, "hook_on_failure_supported": true}}}),
    );
    assert_eq!(c.kernel.event(1), HarnessEvent::Ready);
    c.kernel
        .until("transport ready", |r| r.ready.contains(&S).then_some(()));
    // In order: the handshake, the held action drained (an interrupt with
    // no turn is only a diagnostic), then room, once.
    let order = c.kernel.rec.lock().unwrap().order.clone();
    assert_eq!(order, vec!["event", "diag:not_taken", "ready"], "{order:?}");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(c.kernel.rec.lock().unwrap().ready.len(), 1);
}

/// Standard input that takes the given number of lines, then blocks until
/// opened.
#[derive(Clone)]
struct Gated {
    written: Written,
    state: Arc<(Mutex<(usize, bool)>, Condvar)>,
}

impl Write for Gated {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let (lock, cv) = &*self.state;
        let mut s = lock.lock().unwrap();
        while s.0 == 0 && !s.1 {
            s = cv.wait(s).unwrap();
        }
        if b.contains(&b'\n') {
            s.0 = s.0.saturating_sub(1);
        }
        drop(s);
        self.written.write(b)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn buffered_actions_of_an_instance_detached_after_its_handshake_are_not_written() {
    let kernel = Arc::new(Kernel::default());
    let mut cfg = DriverConfig::new(plan());
    cfg.limits.write_timeout = WAIT;
    let driver = Driver::new(cfg, kernel.clone());
    let (read, mut out) = std::io::pipe().unwrap();
    let written = Written::default();
    // Room for `initialize` and one prompt; the prompt's write blocks the
    // worker until the gate opens.
    let state = Arc::new((Mutex::new((1usize, false)), Condvar::new()));
    let stdin = Gated {
        written: written.clone(),
        state: state.clone(),
    };
    driver.attach(
        S,
        I,
        InstanceIo {
            stdin: Box::new(stdin),
            stdout: Box::new(read),
            pid: None,
        },
    );
    written.wrote(|l| l["request"]["subtype"] == "initialize");
    writeln!(
        out,
        "{}",
        json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": "mitzo-initialize",
        "response": {"commands": [], "pid": 1, "hook_on_failure_supported": true}}})
    )
    .unwrap();
    kernel.until("ready", |r| r.ready.contains(&S).then_some(()));
    let send = |a: HarnessAction| {
        driver
            .transport()
            .try_send(S, &Dest::Harness, &Outbound::Harness(a))
    };
    assert_eq!(
        send(HarnessAction::Prompt {
            input: T,
            frames: vec!["first".into()],
        }),
        Delivery::Sent
    );
    // The worker is now blocked writing the prompt. Queue two more actions
    // behind it, then detach.
    std::thread::sleep(Duration::from_millis(100));
    for _ in 0..2 {
        assert_eq!(
            send(HarnessAction::Steer {
                steer: T2,
                frames: vec!["queued".into()],
            }),
            Delivery::Sent
        );
    }
    driver.detach(S, I);
    {
        let (lock, cv) = &*state;
        lock.lock().unwrap().1 = true;
        cv.notify_all();
    }
    kernel.until("the worker's end", |r| {
        r.diagnostics
            .iter()
            .any(|d| d.stage == "worker" && d.code == "detached")
            .then_some(())
    });
    // Only the prompt reached the program; the buffered steers were neither
    // written nor reported.
    let users: Vec<Value> = written
        .lines()
        .into_iter()
        .filter(|l| l["type"] == "user")
        .collect();
    assert_eq!(users.len(), 1, "{users:?}");
    assert_eq!(kernel.events(), vec![HarnessEvent::Ready]);
}

#[test]
fn queued_actions_of_an_instance_detached_before_its_handshake_are_not_written() {
    // A queue of eight, filled while the handshake is pending; the
    // instance is detached before it completes, so nothing is written.
    let mut c = Claude::attached(8);
    for _ in 0..8 {
        c.send(HarnessAction::Steer {
            steer: T2,
            frames: vec!["late".into()],
        });
    }
    c.driver.detach(S, I);
    c.say(
        json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": "mitzo-initialize",
        "response": {"commands": [], "pid": 1, "hook_on_failure_supported": true}}}),
    );
    c.until_detached();
    std::thread::sleep(Duration::from_millis(100));
    assert!(c.kernel.events().is_empty());
    assert!(c.kernel.rec.lock().unwrap().ready.is_empty());
}

#[test]
fn a_later_instance_replaces_the_earlier_one_which_reports_nothing_more() {
    let mut c = Claude::ready();
    let (read, _out2) = std::io::pipe().unwrap();
    c.driver.attach(
        S,
        InstanceNo(2),
        InstanceIo {
            stdin: Box::new(Written::default()),
            stdout: Box::new(read),
            pid: None,
        },
    );
    c.kernel.until("the old worker's end", |r| {
        r.diagnostics
            .iter()
            .any(|d| d.stage == "worker" && d.instance == Some(I))
            .then_some(())
    });
    assert!(
        c.kernel
            .rec
            .lock()
            .unwrap()
            .diagnostics
            .iter()
            .any(|d| d.code == "instance_replaced" && d.instance == Some(I))
    );
    c.out = None;
    std::thread::sleep(Duration::from_millis(100));
    // The old instance's exit is not reported; the new one is driven.
    assert_eq!(c.kernel.events(), vec![HarnessEvent::Ready]);
    assert_eq!(c.driver.instances(), 1);
}

#[test]
fn a_kernel_that_has_gone_ends_the_worker() {
    let mut c = Claude::ready();
    c.kernel
        .gone
        .store(true, std::sync::atomic::Ordering::SeqCst);
    c.say(
        json!({"type": "system", "subtype": "init", "session_id": "fake-session",
        "uuid": "u-init", "cwd": "/", "model": "m", "tools": [], "mcp_servers": [],
        "permissionMode": "default", "apiKeySource": "none",
        "claude_code_version": "2.1.322", "slash_commands": [], "output_style": "default",
        "skills": [], "plugins": []}),
    );
    c.until_detached();
    c.kernel.until("kernel_gone", |r| {
        r.diagnostics
            .iter()
            .any(|d| d.code == "kernel_gone")
            .then_some(())
    });
}
