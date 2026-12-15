//! Section 3.10's traces F1 to F4 and F7, each with both legal outcomes where
//! the record may or may not have survived; steps R2 to R5; and the checks
//! of section 3.4 that need a crash.

mod common;

use common::{Rig, provider, receipt};
use mitzo_journal::sim::{FlushFault, PowerCut, WriteFault};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{SessionId, TurnId};
use mitzo_kernel::op::{DenyReason, OpState, TurnEndReason, TurnState, UnknownReason};
use mitzo_kernel::ports::{ContainOutcome, DenyCode, HarnessAction, ProviderMsg};
use mitzo_kernel::record::Mode;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Refusal};
use serde_json::json;

fn ready() -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "do it");
    (rig, s, t)
}

/// The two ways a failed write can end: the record absent (it failed before
/// reaching the device) or present (written, and the flush reported an
/// error).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Absent,
    Present,
}

fn arm(rig: &Rig, fault: Fault) {
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    match fault {
        Fault::Absent => disk.fail_next_write(WriteFault::BeforeWrite),
        Fault::Present => disk.fail_next_flush(FlushFault::AfterPersist),
    }
}

fn crash(rig: Rig) -> Rig {
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    disk.power_cut(PowerCut {
        keep_writes: usize::MAX,
        tear_bytes: 0,
    });
    rig.restart().expect("restarts")
}

#[test]
fn trace_f1_the_dispatch_write_fails() {
    for fault in [Fault::Absent, Fault::Present] {
        let (mut rig, s, _) = ready();
        rig.set_mode(s, Mode::Agent);
        rig.hook(s, "c1", "Bash");
        let op = rig.op(s, "c1");
        arm(&rig, fault);
        assert_eq!(rig.approve(s, op), Err(Refusal::StorageFailed));
        // No allow, ever; the session's processes are ended.
        assert_eq!(rig.allows("c1"), 0);
        assert!(rig.backend.calls().contains(&BackendCall::KillAll));
        let rig = crash(rig);
        assert_eq!(rig.allows("c1"), 0);
        let expected = match fault {
            Fault::Absent => OpState::Denied {
                reason: DenyReason::KernelRestart,
            },
            // Nothing was sent, but the log cannot show that.
            Fault::Present => OpState::OutcomeUnknown {
                reason: UnknownReason::KernelRestart,
            },
        };
        assert_eq!(rig.op_state(op), expected, "{fault:?}");
    }
}

#[test]
fn trace_f2_the_result_write_fails_after_the_provider_returned() {
    for fault in [Fault::Absent, Fault::Present] {
        let (mut rig, s, _) = ready();
        rig.inband(s, "k1", "post");
        let op = rig.op(s, "k1");
        arm(&rig, fault);
        assert_eq!(
            rig.provider_msg(ProviderMsg::Result {
                op,
                ok: true,
                content: "done".into(),
                not_applied: false,
            }),
            Err(Refusal::StorageFailed)
        );
        assert_eq!(rig.invokes(), 1, "exactly one invoke");
        assert!(
            !rig.harness_sent()
                .iter()
                .any(|a| matches!(a, HarnessAction::InBandResult { .. })),
            "the harness gets no result"
        );
        let mut rig = crash(rig);
        match fault {
            Fault::Absent => {
                assert_eq!(
                    rig.op_state(op),
                    OpState::OutcomeUnknown {
                        reason: UnknownReason::KernelRestart
                    }
                );
                // Row 18 reconciles it from the provider's answer.
                rig.connect();
                rig.provider_msg(ProviderMsg::Result {
                    op,
                    ok: true,
                    content: "done".into(),
                    not_applied: false,
                })
                .unwrap();
                assert_eq!(rig.op_state(op), OpState::Completed);
            }
            Fault::Present => assert_eq!(rig.op_state(op), OpState::Completed),
        }
        assert_eq!(rig.invokes(), 0, "never sent again");
    }
}

#[test]
fn trace_f3_the_cancelling_write_fails() {
    for fault in [Fault::Absent, Fault::Present] {
        let (mut rig, s, t) = ready();
        rig.hook(s, "c1", "Bash");
        let op = rig.op(s, "c1");
        arm(&rig, fault);
        assert_eq!(rig.cancel(s, t), Err(Refusal::StorageFailed));
        assert!(
            !rig.harness_sent()
                .iter()
                .any(|a| matches!(a, HarnessAction::Interrupt { .. })),
            "no interrupt is sent"
        );
        assert!(rig.backend.calls().contains(&BackendCall::KillAll));
        let rig = crash(rig);
        assert_eq!(
            rig.turn_state(t),
            TurnState::Ended {
                reason: TurnEndReason::KernelRestart
            }
        );
        assert_eq!(
            rig.op_state(op),
            OpState::OutcomeUnknown {
                reason: UnknownReason::KernelRestart
            }
        );
    }
}

#[test]
fn trace_f4_the_quiesced_write_fails_after_a_clean_scan() {
    for fault in [Fault::Absent, Fault::Present] {
        let mut rig = Rig::new();
        let s = rig.open_ready();
        receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
        arm(&rig, fault);
        let i = rig.instance(s);
        assert_eq!(
            rig.kernel
                .containment_returned(s, i, ContainOutcome::Quiesced, rig.now),
            Err(Refusal::StorageFailed)
        );
        // Told unavailable {storage}, from memory.
        assert_eq!(rig.events.storage_failures(), vec![vec![s]]);
        let rig = crash(rig);
        // Absent: step R1 scans again and records quiescence. Present: it is
        // quiesced and R1 removes its markers. Either way the requested close
        // completes (step R5a).
        let recovered = rig.backend.calls().contains(&BackendCall::Recover(s, i));
        assert_eq!(recovered, fault == Fault::Absent, "{fault:?}");
        assert!(rig.backend.calls().contains(&BackendCall::Cleanup(s, i)));
        assert_eq!(rig.session(s).state, SessionState::Closed);
    }
}

/// Trace F7, and section 3.10's promise for a turn: at the bound a new
/// proposal is denied `capacity` with no record, and a cancel still succeeds.
#[test]
fn trace_f7_at_the_bound_a_proposal_is_refused_and_a_cancel_still_succeeds() {
    let mut rig = Rig::with_capacity(3 << 20);
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "x");
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": n})) {
            Ok(Answer::Admitted(_)) => n += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 100_000, "the store never filled");
    }
    rig.hook(s, "c1", "Bash");
    assert!(rig.kernel.state().ops.is_empty(), "no operation record");
    assert!(rig.harness_sent().contains(&HarnessAction::Answer {
        tool_call: "c1".into(),
        report: mitzo_kernel::op::ReportKind::Hook,
        allow: false,
        reason: Some(DenyCode::Capacity),
    }));
    // The harness echoes the deny as an error result: expected, counted, and
    // not a violation (review of slice 2).
    rig.tool_result(s, "c1", true);
    assert_eq!(rig.session(s).state, SessionState::Open);
    receipt(rig.cancel(s, t));
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn steps_r2_to_r5_after_a_crash_nothing_dispatched_is_denied_or_sent_again() {
    let (mut rig, s, t) = ready();
    // `publish` always asks (`POL-K-always-asks`).
    rig.inband(s, "pending", "publish");
    rig.hook(s, "native", "Bash");
    rig.inband(s, "mitzo", "post");
    let (pending, native, mitzo) = (
        rig.op(s, "pending"),
        rig.op(s, "native"),
        rig.op(s, "mitzo"),
    );
    let mut rig = rig.restart().expect("restarts");
    // R2.
    assert_eq!(
        rig.op_state(pending),
        OpState::Denied {
            reason: DenyReason::KernelRestart
        }
    );
    // R3 and R4.
    for op in [native, mitzo] {
        assert_eq!(
            rig.op_state(op),
            OpState::OutcomeUnknown {
                reason: UnknownReason::KernelRestart
            }
        );
    }
    // R5.
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::KernelRestart
        }
    );
    // Local and external are told apart.
    let steps = rig.events.steps();
    let locals: Vec<bool> = steps
        .iter()
        .flat_map(|(_, st)| st.records.iter())
        .filter_map(|r| match r {
            mitzo_kernel::Record::OpOutcomeUnknown { local, .. } => Some(*local),
            _ => None,
        })
        .collect();
    assert_eq!(locals, [true, false]);
    // Nothing is re-executed: the reconnecting provider is only asked.
    rig.connect();
    assert_eq!(rig.invokes(), 0);
    assert_eq!(rig.allows("native"), 0);
    // A late approval answer for the denied operation starts nothing.
    let a = rig.kernel.state().ops[&pending].approval.unwrap().0.0;
    assert_eq!(
        rig.send(json!({"method": "op.approve", "session": s, "op": pending, "approval": a})),
        Err(Refusal::Stale)
    );
    let _ = provider();
}
