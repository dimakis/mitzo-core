//! Steps R0, R1 and R5a; section 3.10's failed writes and traces F5 and F6;
//! and replay: recovery follows the valid records and nothing else.

mod common;

use common::{Rig, receipt};
use mitzo_journal::sim::{FlushFault, PowerCut, WriteFault};
use mitzo_kernel::fake::{BackendCall, FakeBackend};
use mitzo_kernel::ids::{Epoch, InstanceNo};
use mitzo_kernel::ports::{ContainOutcome, HarnessEvent};
use mitzo_kernel::record::UnavailableReason;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Refusal, StartError};
use serde_json::json;

#[test]
fn step_r0_each_start_takes_a_higher_epoch() {
    let rig = Rig::new();
    assert_eq!(rig.report.epoch, Epoch(1));
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.report.epoch, Epoch(2));
    assert_eq!(rig.kernel.state().max_epoch, Epoch(2));
}

#[test]
fn trace_f5_the_epoch_write_fails_and_the_next_start_is_higher_either_way() {
    // The store's open flushes before the epoch is written, so a flush fault
    // cannot be aimed at the epoch write from outside; a torn write stands
    // for the second outcome here, and the present-record outcome of a failed
    // write is shown for commands below.
    for fault in [WriteFault::BeforeWrite, WriteFault::Partial(40)] {
        let rig = Rig::new();
        let storage = rig.storage.clone();
        let disk = storage.disk(&rig.log_name()).expect("disk");
        drop(rig);
        disk.fail_next_write(fault);
        let (backend, handle) = FakeBackend::new();
        let err = Rig::start_on(storage.clone(), (backend, handle.clone()), common::ROOMY)
            .expect_err("the start fails");
        assert!(matches!(err, StartError::StorageFailed(_)), "{err}");
        // Every process of earlier sessions is ended, with no record.
        assert!(handle.calls().contains(&BackendCall::KillAll));
        disk.power_cut(PowerCut {
            keep_writes: 1,
            tear_bytes: 0,
        });
        let rig = Rig::start_on(storage, FakeBackend::new(), common::ROOMY).expect("starts");
        // The failed epoch did not reach the log, so the next start takes a
        // higher one than every epoch in it.
        assert_eq!(rig.report.epoch, Epoch(2));
        assert_eq!(rig.report.torn_tail, fault != WriteFault::BeforeWrite);
    }
}

#[test]
fn step_r0_a_torn_tail_is_discarded_and_counted() {
    let mut rig = Rig::new();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    disk.fail_next_write(WriteFault::Partial(40));
    assert_eq!(
        rig.send(json!({"method": "budget.set_cap", "value": 9})),
        Err(Refusal::StorageFailed)
    );
    disk.power_cut(PowerCut {
        keep_writes: 1,
        tear_bytes: 0,
    });
    let rig = rig.restart().expect("restarts");
    assert!(rig.report.torn_tail);
    assert_eq!(rig.kernel.state().daily_cap, None);
}

#[test]
fn step_r0_a_damaged_acknowledged_record_means_the_log_cannot_be_trusted() {
    let mut rig = Rig::new();
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 9})));
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 10})));
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    // Inside the first record's payload, which later records acknowledge.
    disk.corrupt(64 + 40, 0xff);
    let err = rig.restart().expect_err("refused");
    assert!(matches!(err, StartError::Untrusted(_)), "{err}");
}

#[test]
fn a_failed_write_is_fail_stop_and_not_an_absent_record() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    // Written, and the flush reported an error: the record is whole on disk.
    disk.fail_next_flush(FlushFault::AfterPersist);
    assert_eq!(
        rig.send(json!({"method": "budget.set_cap", "value": 9})),
        Err(Refusal::StorageFailed)
    );
    assert!(rig.kernel.failed().is_some());
    assert!(rig.backend.calls().contains(&BackendCall::KillAll));
    assert_eq!(rig.events.storage_failures(), vec![vec![s]]);
    // Nothing more is admitted, for any caller or session.
    assert_eq!(
        rig.send(json!({"method": "budget.set_cap", "value": 1})),
        Err(Refusal::StorageFailed)
    );
    assert_eq!(
        rig.kernel.harness(s, InstanceNo(1), HarnessEvent::Ready, 0),
        Err(Refusal::StorageFailed)
    );
    // At the next start the whole record is followed, whatever the caller was
    // told.
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.kernel.state().daily_cap, Some(9));
}

#[test]
fn step_r1_ends_every_unquiesced_launch_and_r5a_closes_a_requested_close() {
    let mut rig = Rig::new();
    let open = rig.open_ready();
    let closing = rig.open_ready();
    receipt(
        rig.send(
            json!({"method": "session.close", "session": closing, "expect": rig.rev(closing)}),
        ),
    );
    let rig = rig.restart().expect("restarts");
    let calls = rig.backend.calls();
    assert!(calls.contains(&BackendCall::Recover(open, InstanceNo(1))));
    assert!(calls.contains(&BackendCall::Recover(closing, InstanceNo(1))));
    assert_eq!(rig.session(open).state, SessionState::Quiesced);
    assert!(rig.session(open).cleaned);
    assert_eq!(rig.session(closing).state, SessionState::Closed);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn step_r1_a_failed_self_test_makes_every_unquiesced_session_unavailable() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let mut rig = rig
        .restart_with(|h| h.script(|s| s.self_test_passes = false))
        .expect("starts");
    assert_eq!(
        rig.session(s).state,
        SessionState::Unavailable(UnavailableReason::SelfTest)
    );
    assert!(
        !rig.backend
            .calls()
            .contains(&BackendCall::Recover(s, InstanceNo(1)))
    );
    // Row S1: no local session starts.
    let cfg = common::open_config();
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::SelfTest)
    );
}

#[test]
fn step_r1_binds_the_quarantine_again_before_any_session_opens() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Unavailable("x".into()), 0)
        .unwrap();
    let rig = rig
        .restart_with(|h| h.script(|s| s.recover = ContainOutcome::Unavailable("x".into())))
        .expect("starts");
    assert_eq!(
        rig.backend.calls().first(),
        Some(&BackendCall::SelfTest(vec!["40000".into()]))
    );
}

#[test]
fn replay_rebuilds_the_same_state() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(
        json!({"method": "session.set_mode", "session": s, "expect_policy": rig.session(s).policy, "mode": "agent"}),
    ));
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 5})));
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    let before = rig.kernel.state().clone();
    let rig = rig.restart().expect("restarts");
    let after = rig.kernel.state();
    assert_eq!(after.sessions, before.sessions);
    assert_eq!(after.dedup, before.dedup);
    assert_eq!(after.daily_cap, before.daily_cap);
    assert_eq!(after.ledger, before.ledger);
}

/// Trace F6 for the commands built so far, and section 3.6's order: at the
/// bound, work is refused with `capacity`, while a duplicate still gets its
/// receipt, and a revoke and a close still succeed because their records
/// were paid for when the session was admitted.
#[test]
fn trace_f6_at_the_bound_revoke_and_close_still_succeed() {
    let mut rig = Rig::with_capacity(160 * 1024);
    let s = rig.open_ready();
    let first = rig.raw("first", json!({"method": "budget.set_cap", "value": 0}));
    let first_receipt = receipt(rig.kernel.command(&Caller::Owner, &first, 0));
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": n})) {
            Ok(Answer::Admitted(_)) => n += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 10_000, "the store never filled");
    }
    assert!(rig.kernel.free() >= rig.kernel.held());
    // Creating work is refused.
    let cfg = common::open_config();
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::Capacity)
    );
    assert_eq!(
        rig.send(json!({"method": "session.set_mode", "session": s, "expect_policy": rig.session(s).policy, "mode": "agent"})),
        Err(Refusal::Capacity)
    );
    // Revision 20's code table puts `reservation` above `capacity` in step
    // 9, so the reservation is tried first; a refused open gives it back.
    let calls = rig.backend.calls();
    let reserved = calls
        .iter()
        .filter(|c| matches!(c, BackendCall::Reserve(..)))
        .count();
    let unreserved = calls
        .iter()
        .filter(|c| matches!(c, BackendCall::Unreserve(..)))
        .count();
    assert_eq!(
        (reserved, unreserved),
        (2, 1),
        "a refused open binds nothing"
    );
    // Step 4 before step 9.
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &first, 0),
        Ok(Answer::Duplicate(first_receipt))
    );
    // Revoke, then close, then the stop to closed: all paid for.
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Closed);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
    // And the next start still has room for its recovery pass.
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.report.epoch, Epoch(2));
}

#[test]
fn a_start_that_cannot_pay_for_its_recovery_pass_admits_nothing() {
    // Too small for even one start's records: refused before anything is
    // written, and every earlier session's processes are ended.
    let storage = mitzo_journal::sim::SimStorage::new();
    let (backend, handle) = FakeBackend::new();
    let err = Rig::start_on(storage, (backend, handle.clone()), 4 * 1024).expect_err("refused");
    assert!(matches!(err, StartError::NoRoom { .. }), "{err}");
    assert_eq!(handle.calls(), vec![BackendCall::KillAll]);
}
