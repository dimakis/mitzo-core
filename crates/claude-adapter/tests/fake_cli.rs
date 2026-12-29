//! The adapter over real pipes, against the scripted fake CLI
//! (`mitzo-fake-claude`). Deterministic: no Claude Code, no model.

use std::process::{Command as Cmd, Stdio};
use std::time::{Duration, Instant};

use mitzo_claude_adapter::{
    Adapter, CommandError, Config, Containment, Event, HostAnswer, Lifecycle, ProcessExit,
    RefusalRoute, RequestId, ToolOutcome, Transport, TurnOrigin, TurnOutcome, UncertainCause,
    UserContent, Violation, claude_argv,
};
use mitzo_claude_protocol::Extra;
use mitzo_claude_protocol::PermissionMode;
use mitzo_claude_protocol::control::{
    Allow, Deny, HookOutput, HookPermissionDecision, Initialize, PermissionResult,
};
use serde_json::json;

const WAIT: Duration = Duration::from_secs(10);

fn id(s: &str) -> RequestId {
    RequestId::new(s).unwrap()
}

fn start(perms: bool, init: Initialize) -> Adapter {
    let argv = claude_argv(env!("CARGO_BIN_EXE_mitzo-fake-claude"), perms, &[]);
    let mut cmd = Cmd::new(&argv[0]);
    cmd.args(&argv[1..]).stderr(Stdio::null());
    let mut a = Adapter::new(Transport::spawn(cmd).unwrap(), Config::default());
    a.initialize(id("init"), init).unwrap();
    let ready = until(&mut a, |e| matches!(e, Event::Ready { .. }));
    assert!(matches!(ready.last(), Some(Event::Ready { .. })));
    assert_eq!(a.status().lifecycle(), Lifecycle::Ready);
    a
}

/// Events up to and including the first that matches `stop`, within `WAIT`.
fn until(a: &mut Adapter, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        if let Some(e) = a.next_event(Duration::from_millis(100)) {
            let done = stop(&e);
            seen.push(e);
            if done {
                return seen;
            }
        }
    }
    panic!("no matching event within {WAIT:?}; saw {seen:#?}")
}

fn ended(e: &Event) -> bool {
    matches!(e, Event::TurnEnded { .. })
}

fn outcome(events: &[Event]) -> TurnOutcome {
    match events.last() {
        Some(Event::TurnEnded { outcome, .. }) => outcome.clone(),
        other => panic!("not a turn end: {other:?}"),
    }
}

fn tool_outcomes(events: &[Event]) -> Vec<ToolOutcome> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ToolFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .collect()
}

fn assistant_text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Assistant { message, .. } => Some(format!("{:?}", message.message.content)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_plain_turn_then_end_of_input() {
    let mut a = start(false, Initialize::default());
    let turn = a.submit(UserContent::text("hello")).unwrap();
    let ev = until(&mut a, ended);
    assert!(matches!(
        ev[0],
        Event::TurnStarted { turn: t, origin: TurnOrigin::Submitted } if t == turn
    ));
    assert!(ev.iter().any(|e| matches!(e, Event::SessionInit { .. })));
    assert!(assistant_text(&ev).contains("fake-reply: hello"));
    assert_eq!(outcome(&ev), TurnOutcome::Completed);
    // A second turn in the same process gets the next id and its own init.
    let second = a.submit(UserContent::text("again")).unwrap();
    assert!(second > turn);
    let ev = until(&mut a, ended);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::SessionInit { turn, .. } if *turn == second))
    );

    a.close_input();
    let ev = until(&mut a, |e| matches!(e, Event::Exited(_)));
    assert!(ev.contains(&Event::Exited(ProcessExit::Code(0))));
    assert_eq!(
        a.status().lifecycle(),
        Lifecycle::Exited(ProcessExit::Code(0))
    );
}

#[test]
fn commands_are_checked_against_the_state() {
    let argv = claude_argv(env!("CARGO_BIN_EXE_mitzo-fake-claude"), false, &[]);
    let mut cmd = Cmd::new(&argv[0]);
    cmd.args(&argv[1..]);
    let mut a = Adapter::new(Transport::spawn(cmd).unwrap(), Config::default());
    assert_eq!(
        a.submit(UserContent::text("too early")),
        Err(CommandError::NotReady)
    );
    a.initialize(id("init"), Initialize::default()).unwrap();
    assert_eq!(
        a.initialize(id("init-2"), Initialize::default()),
        Err(CommandError::AlreadyInitialized)
    );
    until(&mut a, |e| matches!(e, Event::Ready { .. }));
    assert_eq!(
        a.steer(UserContent::text("nothing to steer")),
        Err(CommandError::NoTurnRunning)
    );
    let turn = a.submit(UserContent::text("[fake:sleep:300]")).unwrap();
    assert_eq!(
        a.submit(UserContent::text("second")),
        Err(CommandError::TurnRunning(turn))
    );
    assert_eq!(
        a.answer_permission(
            id("nobody-asked"),
            PermissionResult::Allow(Allow::default())
        ),
        Err(CommandError::UnknownRequest(id("nobody-asked")))
    );
    until(&mut a, ended);
}

#[test]
fn permission_answers_are_the_callers() {
    let mut a = start(true, Initialize::default());
    a.submit(UserContent::text("[fake:tool] allow this"))
        .unwrap();
    let ev = until(&mut a, |e| matches!(e, Event::PermissionRequested { .. }));
    let Some(Event::PermissionRequested {
        request_id,
        request,
    }) = ev.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(request.tool_name, "Bash");
    a.answer_permission(
        request_id.clone(),
        PermissionResult::Allow(Allow::default()),
    )
    .unwrap();
    assert_eq!(
        a.answer_permission(
            request_id.clone(),
            PermissionResult::Allow(Allow::default())
        ),
        Err(CommandError::AlreadyAnswered(request_id))
    );
    let ev = until(&mut a, ended);
    assert_eq!(tool_outcomes(&ev), vec![ToolOutcome::Succeeded]);

    a.submit(UserContent::text("[fake:tool] deny this"))
        .unwrap();
    let ev = until(&mut a, |e| matches!(e, Event::PermissionRequested { .. }));
    let Some(Event::PermissionRequested { request_id, .. }) = ev.last().cloned() else {
        unreachable!()
    };
    let deny = Deny {
        message: "not today".into(),
        interrupt: None,
        extra: Extra::new(),
    };
    a.answer_permission(request_id, PermissionResult::Deny(deny))
        .unwrap();
    let ev = until(&mut a, ended);
    assert_eq!(
        tool_outcomes(&ev),
        vec![ToolOutcome::RefusedByCaller(RefusalRoute::Permission)]
    );
    assert_eq!(outcome(&ev), TurnOutcome::Completed);
}

#[test]
fn a_hook_deny_refuses_the_call() {
    let mut init = Initialize::default();
    init.extra.insert(
        "hooks".into(),
        json!({"PreToolUse": [{"matcher": "Bash", "hookCallbackIds": ["gate"]}]}),
    );
    let mut a = start(false, init);
    a.submit(UserContent::text("[fake:tool]")).unwrap();
    let ev = until(&mut a, |e| matches!(e, Event::HookRequested { .. }));
    let Some(Event::HookRequested {
        request_id,
        request,
    }) = ev.last().cloned()
    else {
        unreachable!()
    };
    assert_eq!(request.callback_id, "gate");
    a.answer_hook(
        request_id,
        HookOutput::pre_tool_use(HookPermissionDecision::Deny, Some("no".into())),
    )
    .unwrap();
    let ev = until(&mut a, ended);
    assert_eq!(
        tool_outcomes(&ev),
        vec![ToolOutcome::RefusedByCaller(RefusalRoute::Hook)]
    );
}

#[test]
fn an_interrupt_mid_tool_is_uncertain_and_the_process_stays_up() {
    let mut a = start(false, Initialize::default());
    let turn = a.submit(UserContent::text("[fake:sleep:5000]")).unwrap();
    until(&mut a, |e| matches!(e, Event::ToolRequested { .. }));
    a.interrupt(id("stop-1")).unwrap();
    let ev = until(&mut a, ended);
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Answered { request_id, answer: HostAnswer::InterruptAcknowledged(_), .. }
            if request_id.as_str() == "stop-1"
    )));
    assert_eq!(
        tool_outcomes(&ev),
        vec![ToolOutcome::Uncertain(UncertainCause::ResultSaysPartial)]
    );
    assert_eq!(outcome(&ev), TurnOutcome::Interrupted);
    // The process is still there, ready, and runs the next prompt.
    assert_eq!(a.status().lifecycle(), Lifecycle::Ready);
    let next = a.submit(UserContent::text("after the interrupt")).unwrap();
    assert!(next > turn);
    let ev = until(&mut a, ended);
    assert_eq!(outcome(&ev), TurnOutcome::Completed);
}

#[test]
fn an_interrupt_withdraws_a_pending_permission_request() {
    let mut a = start(true, Initialize::default());
    a.submit(UserContent::text("[fake:tool]")).unwrap();
    let ev = until(&mut a, |e| matches!(e, Event::PermissionRequested { .. }));
    let Some(Event::PermissionRequested { request_id, .. }) = ev.last().cloned() else {
        unreachable!()
    };
    a.interrupt(id("stop-1")).unwrap();
    let ev = until(&mut a, ended);
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::RequestWithdrawn { request_id: w, answered: false, known: true } if *w == request_id
    )));
    assert_eq!(tool_outcomes(&ev), vec![ToolOutcome::WithdrawnBeforeAnswer]);
    assert_eq!(outcome(&ev), TurnOutcome::Interrupted);
    // An answer after the withdrawal is refused and never written.
    assert_eq!(
        a.answer_permission(
            request_id.clone(),
            PermissionResult::Allow(Allow::default())
        ),
        Err(CommandError::Withdrawn(request_id))
    );
}

#[test]
fn a_steer_reaches_the_running_turn() {
    let mut a = start(false, Initialize::default());
    let turn = a.submit(UserContent::text("[fake:sleep:800]")).unwrap();
    until(&mut a, |e| matches!(e, Event::ToolRequested { .. }));
    assert_eq!(a.steer(UserContent::text("turn left")), Ok(turn));
    let ev = until(&mut a, ended);
    assert!(assistant_text(&ev).contains("fake-steered: turn left"));
    assert!(matches!(ev.last(), Some(Event::TurnEnded { turn: t, .. }) if *t == turn));
    assert_eq!(outcome(&ev), TurnOutcome::Completed);
}

#[test]
fn a_failed_model_request_and_a_retry() {
    let mut a = start(false, Initialize::default());
    a.submit(UserContent::text("[fake:fail]")).unwrap();
    let ev = until(&mut a, ended);
    assert_eq!(
        outcome(&ev),
        TurnOutcome::ModelRequestFailed {
            error: Some("invalid_request".into())
        }
    );
    a.submit(UserContent::text("[fake:retry]")).unwrap();
    let ev = until(&mut a, ended);
    assert!(ev.iter().any(|e| matches!(e, Event::ApiRetry { .. })));
    assert_eq!(outcome(&ev), TurnOutcome::Completed);
    // A compaction is reported in its turn, and the turn still completes.
    a.submit(UserContent::text("[fake:compact]")).unwrap();
    let ev = until(&mut a, ended);
    assert!(
        ev.iter()
            .any(|e| matches!(e, Event::Compacted { turn: Some(_), .. })),
        "{ev:?}"
    );
    assert_eq!(outcome(&ev), TurnOutcome::Completed);
    // The last turn succeeded, so end of input exits 0.
    a.close_input();
    until(&mut a, |e| *e == Event::Exited(ProcessExit::Code(0)));
}

#[test]
fn permission_mode_changes() {
    let mut a = start(false, Initialize::default());
    a.set_permission_mode(id("mode-1"), PermissionMode::Plan)
        .unwrap();
    let ev = until(&mut a, |e| {
        matches!(e, Event::PermissionModeReported { .. })
    });
    assert!(ev.iter().any(|e| matches!(
        e,
        Event::Answered { answer: HostAnswer::PermissionModeSet(ack), withdrawn: false, .. }
            if ack.mode == Some(PermissionMode::Plan)
    )));
    a.set_permission_mode(id("mode-2"), PermissionMode::Other("nonsense".into()))
        .unwrap();
    until(&mut a, |e| {
        matches!(e, Event::Answered { request_id, answer: HostAnswer::Refused(_), .. }
            if request_id.as_str() == "mode-2")
    });
    // A withdrawn request is still answered, and reported as withdrawn.
    a.set_permission_mode(id("mode-3"), PermissionMode::Default)
        .unwrap();
    a.withdraw(id("mode-3")).unwrap();
    until(&mut a, |e| {
        matches!(e, Event::Answered { request_id, withdrawn: true, .. }
            if request_id.as_str() == "mode-3")
    });
    assert_eq!(
        a.set_permission_mode(id("mode-1"), PermissionMode::Plan),
        Ok(())
    );
}

#[test]
fn output_that_is_not_json_is_a_violation_and_stops_writes() {
    let mut a = start(false, Initialize::default());
    // `stop` closes the input first. A fake that ended there could be gone
    // before `stop` looks at whether it was running.
    a.submit(UserContent::text("[fake:garbage] [fake:then-hang]"))
        .unwrap();
    let ev = until(&mut a, |e| matches!(e, Event::ProtocolViolation(_)));
    assert!(matches!(
        ev.last(),
        Some(Event::ProtocolViolation(Violation::Undecodable(_)))
    ));
    // Facts still arrive; commands are refused.
    until(&mut a, ended);
    assert_eq!(a.status().lifecycle(), Lifecycle::Violated);
    assert!(matches!(
        a.submit(UserContent::text("more")),
        Err(CommandError::Violated(_))
    ));
    let stopped = a.stop().unwrap();
    assert!(stopped.was_running);
    assert_eq!(stopped.containment, Containment::NotContained);
    assert_eq!(a.status().lifecycle(), Lifecycle::Stopped);
    assert!(a.stop().is_none());
}

#[test]
fn an_exit_mid_turn_is_reported() {
    let mut a = start(false, Initialize::default());
    a.submit(UserContent::text("[fake:exit:7]")).unwrap();
    let ev = until(&mut a, |e| matches!(e, Event::Exited(_)));
    assert!(ev.contains(&Event::Exited(ProcessExit::Code(7))));
    assert!(!ev.iter().any(ended));
    assert_eq!(
        a.status().lifecycle(),
        Lifecycle::Exited(ProcessExit::Code(7))
    );
    // Nothing more can arrive.
    let deadline = Instant::now() + WAIT;
    while !a.status().output_closed && Instant::now() < deadline {
        a.next_event(Duration::from_millis(50));
    }
    assert!(a.status().output_closed);
    assert_eq!(a.next_event(Duration::from_secs(5)), None);
}

#[test]
fn a_hung_process_is_stopped_within_bounds() {
    let mut a = start(false, Initialize::default());
    a.submit(UserContent::text("[fake:hang]")).unwrap();
    until(&mut a, |e| matches!(e, Event::SessionInit { .. }));
    assert_eq!(a.next_event(Duration::from_millis(200)), None);
    // Hung means end of input does not end it either: only the kill does.
    // (Without this wait the outcome raced stop's own close of input.)
    a.close_input();
    assert_eq!(a.next_event(Duration::from_millis(300)), None);
    let t = Instant::now();
    let stopped = a.stop().unwrap();
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(stopped.was_running);
    assert_eq!(stopped.exit, Some(ProcessExit::Signal(9)));
}

#[test]
fn dropping_the_adapter_ends_the_process() {
    let mut a = start(false, Initialize::default());
    let pid = a.pid().unwrap().to_string();
    a.submit(UserContent::text("[fake:hang]")).unwrap();
    drop(a);
    let alive = Cmd::new("/bin/kill")
        .args(["-0", &pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(!alive, "process {pid} outlived its adapter");
}

#[test]
fn an_exit_is_reported_after_the_output_written_before_it() {
    // The fake writes the turn's result and exits at once; the exit must
    // never overtake the result. Repeated, since the race is timing-bound.
    for _ in 0..20 {
        let mut a = start(false, Initialize::default());
        a.submit(UserContent::text("bye [fake:then-exit:0]"))
            .unwrap();
        let ev = until(&mut a, |e| matches!(e, Event::Exited(_)));
        let ended_at = ev.iter().position(ended);
        let exited_at = ev.iter().position(|e| matches!(e, Event::Exited(_)));
        assert!(
            ended_at.is_some() && ended_at < exited_at,
            "exit before the turn's end: {ev:#?}"
        );
    }
}

#[test]
fn a_dropped_transport_ends_its_child() {
    let mut cmd = Cmd::new(env!("CARGO_BIN_EXE_mitzo-fake-claude"));
    cmd.stderr(Stdio::null());
    let t = Transport::spawn(cmd).unwrap();
    let pid = t.pid().unwrap().to_string();
    drop(t);
    let alive = Cmd::new("/bin/kill")
        .args(["-0", &pid])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(!alive, "process {pid} outlived its dropped transport");
}
