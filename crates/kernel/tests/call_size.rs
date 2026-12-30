//! Revision 24: the size of one tool call (`LIM-call-size`), what one turn's
//! tools may write (`LIM-tool-content`), and that a larger call sets nothing
//! more aside (`STO-call`, trace F8).

mod common;

use common::{CANCEL_DEADLINE, NATIVE_DEADLINE, Rig, config, open_config, receipt};
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport, Recorder};
use mitzo_kernel::ids::{InstanceNo, SessionId, ToolName, TurnId};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::op::{CancelCause, OpState, TurnCancelCause, TurnEndReason, TurnState};
use mitzo_kernel::ports::{
    ContainOutcome, DenyCode, HarnessAction, HarnessEvent, Oversize, ProviderAction,
};
use mitzo_kernel::record::{ContentKind, Digest, Mode, Record, StopCause};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Config, Kernel, Ports, Refusal, StartError};
use serde_json::{Value, json};

/// The default call limit: 256 KiB (section 3.8).
const CALL_LIMIT: u64 = 262_144;
/// A control record's bound.
const RECORD_BOUND: u64 = 2_048;

/// The canonical operation, as its digest is taken over it (section 2).
fn canonical(tool: &str, args: &Value) -> String {
    json!({"tool": tool, "args": args}).to_string()
}

/// Arguments whose canonical operation is exactly `size` bytes.
fn args_of(tool: &str, member: &str, size: u64) -> Value {
    let empty = canonical(tool, &json!({member: ""})).len();
    let args = json!({member: "w".repeat(size as usize - empty)});
    assert_eq!(canonical(tool, &args).len() as u64, size);
    args
}

fn ready_with(f: impl FnOnce(&mut Config)) -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::start_with_config(SimStorage::new(), f);
    rig.connect();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    (rig, s, t)
}

/// A roomy log, so that a few calls at the limit fit.
fn ready() -> (Rig, SessionId, TurnId) {
    ready_with(|c| c.capacity = 32 << 20)
}

fn hook(rig: &mut Rig, s: SessionId, call: &str, tool: &str, args: &Value) {
    rig.ev(
        s,
        HarnessEvent::Hook {
            tool_call: call.into(),
            tool: ToolName::new(tool),
            args: args.clone(),
        },
    );
}

fn inband(rig: &mut Rig, s: SessionId, call: &str, tool: &str, args: &Value) {
    rig.ev(
        s,
        HarnessEvent::InBand {
            call: call.into(),
            tool: ToolName::new(tool),
            args: args.clone(),
        },
    );
}

fn reason(rig: &Rig, call: &str) -> Option<DenyCode> {
    rig.harness_sent().into_iter().rev().find_map(|a| match a {
        HarnessAction::Answer {
            tool_call,
            allow: false,
            reason,
            ..
        } if tool_call == call => reason,
        HarnessAction::InBandNotRun { call: c, reason } if c == call => Some(reason),
        _ => None,
    })
}

fn over(size: u64) -> DenyCode {
    DenyCode::TooLarge {
        what: Oversize::Call,
        size,
        limit: CALL_LIMIT,
    }
}

fn records(rig: &Rig) -> Vec<Record> {
    let steps = rig.events.steps();
    steps.into_iter().flat_map(|(_, s)| s.records).collect()
}

fn proposed(rig: &Rig) -> Record {
    let last = records(rig).into_iter().rev();
    let mut calls = last.filter(|r| matches!(r, Record::OpProposed { .. }));
    calls.next().expect("a call")
}

// ---- The call limit -----------------------------------------------------------

/// A native write exactly at the limit is recorded whole and allowed. One
/// byte more is denied with both sizes, nothing of it is recorded, and the
/// turn goes on.
#[test]
fn a_native_call_at_the_limit_is_recorded_whole_and_one_byte_more_is_too_large() {
    let (mut rig, s, t) = ready();
    let args = args_of("Bash", "command", CALL_LIMIT);
    hook(&mut rig, s, "at", "Bash", &args);
    assert_eq!(rig.allows("at"), 1);
    let digest_at = Digest::of(canonical("Bash", &args).as_bytes());
    match proposed(&rig) {
        Record::OpProposed {
            args: a, digest, ..
        } => {
            assert_eq!(a, args);
            assert_eq!(digest, digest_at);
        }
        _ => unreachable!(),
    }

    let steps = rig.events.steps().len();
    let over_args = args_of("Bash", "command", CALL_LIMIT + 1);
    hook(&mut rig, s, "over", "Bash", &over_args);
    assert_eq!(reason(&rig, "over"), Some(over(CALL_LIMIT + 1)));
    assert_eq!(rig.events.steps().len(), steps, "nothing is recorded");
    assert_eq!(rig.turn_state(t), TurnState::Running);
    let counted = rig.kernel.diagnostics();
    assert!(counted.iter().any(|d| d.code == "too_large"));
}

/// The same for a Mitzo tool: it is asked, approved and sent to its provider
/// with the same arguments.
#[test]
fn a_mitzo_call_at_the_limit_is_asked_approved_and_sent_whole() {
    let (mut rig, s, _) = ready();
    let args = args_of("publish", "text", CALL_LIMIT);
    inband(&mut rig, s, "at", "publish", &args);
    let op = rig.op(s, "at");
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    receipt(rig.approve(s, op));
    let sent = rig.provider_sent().into_iter().find_map(|a| match a {
        ProviderAction::Invoke { op: o, args, .. } if o == op => Some(args),
        _ => None,
    });
    assert_eq!(sent, Some(args));

    let over_args = args_of("publish", "text", CALL_LIMIT + 1);
    inband(&mut rig, s, "over", "publish", &over_args);
    assert_eq!(reason(&rig, "over"), Some(over(CALL_LIMIT + 1)));
    assert_eq!(rig.invokes(), 1);
}

/// The size is in bytes of the encoding the digest is taken over: a line
/// break takes two.
#[test]
fn the_size_is_measured_as_the_digest_encodes_it() {
    let (mut rig, s, _) = ready();
    let lines = json!({"command": "\n".repeat(CALL_LIMIT as usize / 2)});
    let size = canonical("Bash", &lines).len() as u64;
    assert!(size > CALL_LIMIT);
    hook(&mut rig, s, "c", "Bash", &lines);
    assert_eq!(reason(&rig, "c"), Some(over(size)));
}

/// Row 1a's order: `no_running_turn` and `unknown_tool`, then `too_large`,
/// then `limit` and `capacity`.
#[test]
fn row_1a_denies_too_large_after_unknown_tool_and_before_limit_and_capacity() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| c.reserve.call_limit = 1_000);
    let s = rig.open_ready();
    let large = args_of("Bash", "command", 1_001);
    hook(&mut rig, s, "no-turn", "Bash", &large);
    assert_eq!(reason(&rig, "no-turn"), Some(DenyCode::NoRunningTurn));
    rig.turn(s, "x");
    hook(&mut rig, s, "unknown", "Nothing", &large);
    assert_eq!(reason(&rig, "unknown"), Some(DenyCode::UnknownTool));

    // Four approvals pend: one more call is over that limit too.
    rig.set_mode(s, Mode::Agent);
    for i in 0..4 {
        rig.hook(s, &format!("p{i}"), "Bash");
    }
    rig.hook(s, "small", "Bash");
    assert_eq!(reason(&rig, "small"), Some(DenyCode::Limit));
    hook(&mut rig, s, "large", "Bash", &large);
    let denied = Some(DenyCode::TooLarge {
        what: Oversize::Call,
        size: 1_001,
        limit: 1_000,
    });
    assert_eq!(reason(&rig, "large"), denied);

    // A log with no room for a call at the limit says `capacity` for it,
    // and `too_large` for a larger one.
    let (mut rig, s, _) = ready_with(|_| {});
    let mut n = 0;
    while reason(&rig, &format!("f{n}")).is_none() {
        n += 1;
        let args = args_of("Read", "path", CALL_LIMIT);
        hook(&mut rig, s, &format!("f{n}"), "Read", &args);
        if reason(&rig, &format!("f{n}")).is_none() {
            rig.tool_result(s, &format!("f{n}"), false);
        }
    }
    assert_eq!(reason(&rig, &format!("f{n}")), Some(DenyCode::Capacity));
    let args = args_of("Read", "path", CALL_LIMIT + 1);
    hook(&mut rig, s, "large", "Read", &args);
    assert_eq!(reason(&rig, "large"), Some(over(CALL_LIMIT + 1)));
}

/// The rest of the record keeps a control record's bound: an absurd
/// tool-call ID is `too_large`, however small the arguments are.
#[test]
fn a_call_with_an_absurd_tool_call_id_is_too_large() {
    let (mut rig, s, t) = ready();
    let id = "i".repeat(RECORD_BOUND as usize);
    let steps = rig.events.steps().len();
    hook(&mut rig, s, &id, "Bash", &json!({"command": "ls"}));
    match reason(&rig, &id) {
        Some(DenyCode::TooLarge {
            what: Oversize::Record,
            size,
            limit: RECORD_BOUND,
        }) => assert!(size > RECORD_BOUND),
        other => panic!("{other:?}"),
    }
    assert_eq!(rig.events.steps().len(), steps);
    assert_eq!(rig.turn_state(t), TurnState::Running);
}

/// A call that opens a session is denied before the owner is asked if its
/// `session.opening` could not be recorded, and whatever is asked can be
/// opened.
#[test]
fn a_call_whose_session_could_not_be_opened_is_denied_before_the_owner_is_asked() {
    let child = |n: usize| {
        let mut c = open_config();
        let roots: Vec<String> = (0..n).map(|i| format!("/work/root-{i:03}")).collect();
        c["write_roots"] = json!(roots);
        c
    };
    // Far too many roots: the answer says by how many bytes, and so the
    // first number that is too many.
    let denied = |n: usize| {
        let (mut rig, s, _) = ready();
        inband(&mut rig, s, "o", "open_session", &child(n));
        assert!(rig.kernel.state().ops.is_empty(), "nothing is asked");
        match reason(&rig, "o") {
            Some(DenyCode::TooLarge {
                what: Oversize::Opening,
                size,
                limit: RECORD_BOUND,
            }) => size,
            other => panic!("{other:?}"),
        }
    };
    let size = denied(100);
    let one_root = denied(101) - size;
    let first_over = 100 - ((size - RECORD_BOUND - 1) / one_root) as usize;
    assert!(denied(first_over) > RECORD_BOUND);

    // One root fewer is asked, and once approved it opens.
    let (mut rig, s, _) = ready();
    let config = child(first_over - 1);
    inband(&mut rig, s, "o", "open_session", &config);
    let op = rig.op(s, "o");
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    receipt(rig.approve(s, op));
    let provider = mitzo_kernel::Caller::Provider(common::provider());
    let open = json!({"method": "session.open", "config": config, "opened_for": op});
    receipt(rig.send_as(&provider, open));
    assert_eq!(rig.kernel.state().sessions.len(), 2);

    // Another tool with the same arguments is held to the call limit only.
    inband(&mut rig, s, "p", "publish", &child(first_over));
    let op = rig.op(s, "p");
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
}

/// Replay never applies the limit: a call recorded under a larger one is
/// read back whole by a kernel with a smaller one.
#[test]
fn a_lower_limit_refuses_nothing_already_recorded() {
    let (mut rig, s, _) = ready();
    let args = args_of("Bash", "command", CALL_LIMIT);
    hook(&mut rig, s, "at", "Bash", &args);
    let op = rig.op(s, "at");
    let storage = rig.storage.clone();
    drop(rig);
    let rig = Rig::start_with_config(storage, |c| {
        c.capacity = 32 << 20;
        c.reserve.call_limit = 1_000;
    });
    let o = &rig.kernel.state().ops[&op];
    assert_eq!(o.digest, Digest::of(canonical("Bash", &args).as_bytes()));
}

/// The kernel refuses to start with a call limit its journal cannot carry,
/// before it reads anything.
#[test]
fn a_call_limit_the_journal_cannot_carry_is_refused_at_start() {
    let start = |call_limit: u64| {
        let mut cfg = config(64 << 20);
        cfg.reserve.call_limit = call_limit;
        let (backend, handle) = FakeBackend::new();
        common::enrol_default(&handle);
        let (transport, _) = FakeTransport::new();
        Kernel::start(
            SimStorage::new(),
            DataDirLock::simulated(),
            mitzo_journal::FailStop::isolated(),
            cfg,
            Ports {
                custodian: Box::new(handle.custodian()),
                backend: Box::new(backend),
                observer: Box::new(Recorder::default()),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
            },
            1_000,
        )
        .map(|_| ())
    };
    let most = u64::from(mitzo_journal::MAX_PAYLOAD);
    assert!(start(most / 2).is_ok());
    for limit in [most, u64::MAX] {
        match start(limit) {
            Err(StartError::Config(why)) => assert!(why.contains("call limit"), "{why}"),
            other => panic!("{other:?}"),
        }
    }
}

/// Trace F8 and `STO-call`: the same history under two call limits leaves
/// the same space set aside after every step.
#[test]
fn what_is_set_aside_does_not_depend_on_the_call_limit() {
    let history = |call_limit: u64| {
        let (mut rig, s, t) = ready_with(|c| {
            c.capacity = 64 << 20;
            c.reserve.call_limit = call_limit;
        });
        let live = |r: &Rig| {
            let cfg = ReserveConfig {
                call_limit,
                ..ReserveConfig::default()
            };
            r.kernel.state().ledger.held(&cfg, 1)
        };
        let mut held = vec![live(&rig)];
        let args = args_of("Bash", "command", 1_900);
        hook(&mut rig, s, "n", "Bash", &args);
        held.push(live(&rig));
        inband(
            &mut rig,
            s,
            "k",
            "publish",
            &args_of("publish", "text", 1_900),
        );
        held.push(live(&rig));
        let op = rig.op(s, "k");
        receipt(rig.approve(s, op));
        held.push(live(&rig));
        rig.tool_result(s, "n", false);
        held.push(live(&rig));
        receipt(rig.cancel(s, t));
        held.push(live(&rig));
        assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
        held
    };
    assert_eq!(history(2_000), history(8 << 20));
}

/// A store at its bound, filled by calls at the call limit that are all still
/// live: native ones in flight, and Mitzo ones waiting for the owner. Commands
/// take the space that is left.
fn filled_by_large_calls() -> (Rig, SessionId, TurnId) {
    let (mut rig, s, t) = ready_with(|c| {
        c.capacity = 6 << 20;
        c.max_in_flight = 32;
    });
    let asking = config(0).max_pending_approvals;
    let mut n = 0;
    loop {
        let call = format!("c{n}");
        if n >= asking {
            let args = args_of("Bash", "command", CALL_LIMIT);
            hook(&mut rig, s, &call, "Bash", &args);
        } else {
            let args = args_of("publish", "text", CALL_LIMIT);
            inband(&mut rig, s, &call, "publish", &args);
        }
        match reason(&rig, &call) {
            None => n += 1,
            Some(DenyCode::Capacity) => break,
            other => panic!("{other:?}"),
        }
    }
    let live = |f: fn(&OpState) -> bool| {
        let ops = rig.kernel.state().ops.values();
        ops.filter(|o| f(&o.state)).count()
    };
    assert!(live(|s| matches!(s, OpState::Dispatching)) > 3, "{n} calls");
    assert_eq!(live(|s| matches!(s, OpState::AwaitingApproval)), asking);
    let mut cap = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": cap})) {
            Ok(Answer::Admitted(_)) => cap += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(cap < 100_000, "the store never filled");
    }
    assert!(rig.kernel.free() >= rig.kernel.held());
    (rig, s, t)
}

/// Section 3.10's promise with large calls: whichever of them comes first, a
/// cancel, a revoke and a close succeed in a store that large calls filled,
/// though the harness never answers. The next start has room for its recovery
/// pass.
#[test]
fn a_store_filled_by_large_calls_still_cancels_revokes_and_closes() {
    const { assert!(CANCEL_DEADLINE < NATIVE_DEADLINE) };
    for first in ["cancel", "revoke", "close"] {
        let (mut rig, s, t) = filled_by_large_calls();
        match first {
            "cancel" => receipt(rig.cancel(s, t)),
            "revoke" => receipt(rig.send(json!({"method": "session.revoke", "session": s}))),
            _ => receipt(
                rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})),
            ),
        };
        // A revoke stops the session at once. The others cancel the turn, and
        // the cancel's deadline stops it, before any other deadline passes.
        let cause = if first == "revoke" {
            StopCause::Revoked
        } else {
            assert_eq!(rig.session(s).state, SessionState::Open, "{first}");
            rig.at(rig.now + CANCEL_DEADLINE);
            StopCause::CancelDeadline
        };
        assert_eq!(rig.session(s).state, SessionState::Stopping, "{first}");
        let stopping = Record::SessionStopping { session: s, cause };
        assert!(records(&rig).contains(&stopping), "{first}");
        if first != "close" {
            let rev = rig.rev(s);
            receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rev})));
        }
        rig.kernel
            .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
            .unwrap();
        assert_eq!(rig.session(s).state, SessionState::Closed, "{first}");
        assert_eq!(rig.kernel.state().ledger.overdrawn(), 0, "{first}");
        let rig = rig.restart().expect("restarts");
        assert_eq!(rig.session(s).state, SessionState::Closed, "{first}");
    }
}

/// A finished operation keeps its digest and not its arguments.
#[test]
fn a_finished_operation_does_not_keep_its_arguments_in_memory() {
    let (mut rig, s, _) = ready();
    let args = args_of("Bash", "command", 10_000);
    hook(&mut rig, s, "c", "Bash", &args);
    let op = rig.op(s, "c");
    assert_eq!(rig.kernel.state().ops[&op].args, args);
    rig.tool_result(s, "c", false);
    assert_eq!(rig.op_state(op), OpState::Completed);
    assert_eq!(rig.kernel.state().ops[&op].args, Value::Null);
    // A late report is still compared with the call by its digest: the same
    // call is a repeat, and nothing more happens.
    hook(&mut rig, s, "c", "Bash", &args);
    assert_eq!(reason(&rig, "c"), Some(DenyCode::Repeat));
}

// ---- The tool limit -------------------------------------------------------------

/// What the kernel charges for a record.
fn charge(record: &Record) -> u64 {
    let cfg = ReserveConfig {
        step_framing: mitzo_kernel::Step::framing(&mitzo_kernel::ids::OwnerId::new(common::OWNER)),
        ..Default::default()
    };
    cfg.charge(record)
}

fn tool_content(rig: &Rig, t: TurnId) -> u64 {
    rig.kernel.state().turns[&t].tool_content
}

fn cancelled_by_tools(rig: &Rig, t: TurnId) -> bool {
    matches!(
        rig.turn_state(t),
        TurnState::Cancelling {
            cause: TurnCancelCause::ToolLimit,
            ..
        }
    )
}

fn ends_limit(rig: &mut Rig, s: SessionId, t: TurnId) {
    rig.turn_result(s, t, true);
    let reason = TurnEndReason::Limit;
    assert_eq!(rig.turn_state(t), TurnState::Ended { reason });
}

/// One call and its result, and what a turn is charged for them: the first
/// for the call alone, then for both.
fn one_call_costs() -> (u64, u64) {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    let call = tool_content(&rig, t);
    assert_eq!(call, charge(&proposed(&rig)));
    rig.tool_result(s, "c1", false);
    let both = tool_content(&rig, t);
    let done = records(&rig).pop().expect("a record");
    assert_eq!(both, call + charge(&done));
    (call, both)
}

/// Calls and results count against the tool limit and not the content
/// limit, and what the harness streams the other way round.
#[test]
fn calls_and_results_count_apart_from_content() {
    let (mut rig, s, t) = ready();
    let content = rig.kernel.state().turns[&t].content;
    rig.hook(s, "c1", "Bash");
    rig.tool_result(s, "c1", false);
    assert_eq!(rig.kernel.state().turns[&t].content, content);
    let tools = tool_content(&rig, t);
    assert!(tools > 0);
    let text = "hello".into();
    let kind = ContentKind::Output;
    rig.ev(s, HarnessEvent::Content { kind, text });
    assert!(rig.kernel.state().turns[&t].content > content);
    assert_eq!(tool_content(&rig, t), tools);
}

/// Four calls at the call limit, which would have ended a turn before
/// revision 24, do not end it now.
#[test]
fn a_turn_may_make_several_calls_at_the_call_limit() {
    let (mut rig, s, t) = ready();
    for i in 0..8 {
        let args = args_of("Bash", "command", CALL_LIMIT);
        hook(&mut rig, s, &format!("c{i}"), "Bash", &args);
        rig.tool_result(s, &format!("c{i}"), false);
    }
    assert!(tool_content(&rig, t) > 8 * CALL_LIMIT);
    assert_eq!(rig.turn_state(t), TurnState::Running);
}

/// A call that takes the turn past the limit is recorded, then cancelled in
/// the turn's own cancel: never decided, never sent, and answered deny. At
/// the limit exactly, it runs.
#[test]
fn the_call_that_passes_the_tool_limit_is_recorded_and_never_run() {
    let (call, _) = one_call_costs();

    let (mut rig, s, t) = ready_with(|c| c.reserve.tool_limit = call);
    rig.hook(s, "c1", "Bash");
    assert_eq!(tool_content(&rig, t), call);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Running,
        "at it is not past it"
    );
    assert_eq!(rig.allows("c1"), 1);

    let (mut rig, s, t) = ready_with(|c| c.reserve.tool_limit = call - 1);
    let before = rig.events.steps().len();
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    let reason = CancelCause::TurnCancelled;
    assert_eq!(rig.op_state(op), OpState::Cancelled { reason });
    assert!(cancelled_by_tools(&rig, t));
    assert_eq!((rig.allows("c1"), rig.denies("c1")), (0, 1));
    // Two durable writes: the call, then the cancel with the call's own.
    let steps = rig.events.steps().split_off(before);
    let kinds: Vec<Vec<bool>> = steps
        .iter()
        .map(|(_, st)| {
            let r = st.records.iter();
            r.map(|r| matches!(r, Record::OpProposed { .. })).collect()
        })
        .collect();
    assert_eq!(kinds, [vec![true], vec![false, false]]);
    assert!(matches!(
        steps[1].1.records[..],
        [Record::TurnCancelling { .. }, Record::OpCancelled { .. }]
    ));
    ends_limit(&mut rig, s, t);
}

/// The same for a Mitzo tool that policy would have asked about: the owner
/// is not asked and the provider is sent nothing.
#[test]
fn a_mitzo_call_that_passes_the_tool_limit_is_not_asked_and_not_sent() {
    let (mut rig, s, t) = ready_with(|c| c.reserve.tool_limit = 8);
    rig.inband(s, "c1", "publish");
    assert!(cancelled_by_tools(&rig, t));
    assert_eq!(reason(&rig, "c1"), Some(DenyCode::Cancelled));
    assert_eq!(rig.invokes(), 0);
    let asked = |r: &Record| matches!(r, Record::OpAwaitingApproval { .. });
    assert!(!records(&rig).iter().any(asked));
}

/// A result that takes the turn past the limit is recorded in full and its
/// operation keeps it; then the turn is cancelled. One that arrives while
/// the turn is cancelling cancels nothing again.
#[test]
fn the_result_that_passes_the_tool_limit_is_kept_and_then_the_turn_ends() {
    let (_, both) = one_call_costs();
    let (mut rig, s, t) = ready_with(|c| c.reserve.tool_limit = both);
    rig.hook(s, "c1", "Bash");
    rig.tool_result(s, "c1", false);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Running,
        "at it is not past it"
    );

    let (mut rig, s, t) = ready_with(|c| c.reserve.tool_limit = both + 600);
    rig.hook(s, "c1", "Bash");
    rig.hook(s, "c2", "Bash");
    let (one, two) = (rig.op(s, "c1"), rig.op(s, "c2"));
    assert_eq!(rig.turn_state(t), TurnState::Running);
    rig.ev(
        s,
        HarnessEvent::ToolResult {
            tool_call: "c1".into(),
            is_error: false,
            content: "r".repeat(2_000),
        },
    );
    assert_eq!(rig.op_state(one), OpState::Completed);
    assert!(cancelled_by_tools(&rig, t));
    rig.tool_result(s, "c2", false);
    assert!(rig.op_state(two).is_terminal());
    let cancels = |r: &&Record| matches!(r, Record::TurnCancelling { .. });
    assert_eq!(records(&rig).iter().filter(cancels).count(), 1);
    ends_limit(&mut rig, s, t);
}

/// A Mitzo tool's result is answered to the harness before the turn is
/// cancelled for it.
#[test]
fn a_mitzo_result_that_passes_the_tool_limit_still_reaches_the_harness() {
    let (mut rig, s, t) = ready_with(|c| c.reserve.tool_limit = 4_000);
    rig.inband(s, "c1", "post");
    let op = rig.op(s, "c1");
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    rig.provider_msg(mitzo_kernel::ports::ProviderMsg::Result {
        op,
        ok: true,
        content: "r".repeat(4_000),
        not_applied: false,
    })
    .expect("result");
    let answered = rig.harness_sent().into_iter().position(
        |a| matches!(a, HarnessAction::InBandResult { call, ok: true, .. } if call == "c1"),
    );
    assert!(answered.is_some());
    assert!(cancelled_by_tools(&rig, t));
    assert_eq!(rig.op_state(op), OpState::Completed);
    ends_limit(&mut rig, s, t);
}

/// Every record a turn's tools write is paid for, whatever ended it.
#[test]
fn a_turn_ended_by_its_tools_overdraws_nothing() {
    let (mut rig, s, t) = ready_with(|c| {
        c.capacity = 32 << 20;
        c.reserve.tool_limit = 1 << 20;
    });
    let mut n = 0;
    while rig.turn_state(t) == TurnState::Running {
        let args = args_of("Bash", "command", 100_000);
        hook(&mut rig, s, &format!("c{n}"), "Bash", &args);
        if rig.turn_state(t) == TurnState::Running {
            rig.tool_result(s, &format!("c{n}"), false);
        }
        n += 1;
        assert!(n < 50, "the limit never came");
    }
    assert!(cancelled_by_tools(&rig, t));
    ends_limit(&mut rig, s, t);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}
