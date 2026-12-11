//! Paths the first review found without tests: row S3 on a failed launch,
//! row S5 with a failed clean-up, restart evidence outside step R1, finished
//! sessions, the retry limit, long backend reasons and an untrusted log.

mod common;

use common::{Rig, receipt};
use mitzo_kernel::fake::{BackendCall, FakeBackend};
use mitzo_kernel::ids::InstanceNo;
use mitzo_kernel::ports::ContainOutcome;
use mitzo_kernel::record::{StopCause, UnavailableReason};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Refusal, StartError};
use serde_json::json;

#[test]
fn row_s3_a_failed_launch_stops_the_session() {
    let mut rig = Rig::new();
    let s = rig.open();
    rig.kernel.launch_failed(s, InstanceNo(1), 0).unwrap();
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Stop(s, InstanceNo(1)))
    );
    let last = rig.events.steps().last().cloned().expect("a step");
    assert_eq!(
        last.1.records,
        vec![mitzo_kernel::Record::SessionStopping {
            session: s,
            cause: StopCause::LaunchFailed
        }]
    );
    // A report for another instance is counted, not applied.
    rig.kernel.launch_failed(s, InstanceNo(2), 0).unwrap();
    assert_eq!(
        rig.kernel.diagnostics().last().map(|d| d.code),
        Some("stale_instance")
    );
}

#[test]
fn row_s5_a_failed_clean_up_leaves_it_owed_after_the_close_until_a_start_removes_it() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.backend.script(|f| f.cleanup_fails = true);
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    // The session can still be closed; the removal is still owed.
    assert_eq!(rig.session(s).state, SessionState::Closed);
    assert!(!rig.session(s).cleaned);
    assert_eq!(
        rig.kernel.diagnostics().last().map(|d| d.code),
        Some("markers_not_removed")
    );
    // The reservation left the quarantine when quiescence was recorded.
    assert!(rig.kernel.state().quarantined().is_empty());
    let rig = rig.restart().expect("restarts");
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Cleanup(s, InstanceNo(1)))
    );
    assert!(rig.session(s).cleaned);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn closing_a_quiesced_session_tries_the_clean_up_it_owes() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.backend.script(|f| f.cleanup_fails = true);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    assert!(!rig.session(s).cleaned);
    rig.backend.script(|f| f.cleanup_fails = false);
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Closed);
    assert!(rig.session(s).cleaned);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn restart_evidence_is_not_taken_as_quiescence_while_row_s10_is_reserved() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Rebooted, 0)
        .unwrap();
    assert!(matches!(
        rig.session(s).state,
        SessionState::Unavailable(UnavailableReason::Containment(_))
    ));
    let other = rig.open_ready();
    let rig = rig
        .restart_with(|h| h.script(|f| f.recover = ContainOutcome::Rebooted))
        .expect("starts");
    assert!(matches!(
        rig.session(other).state,
        SessionState::Unavailable(UnavailableReason::Containment(_))
    ));
    assert!(matches!(
        rig.session(s).state,
        SessionState::Unavailable(UnavailableReason::Containment(_))
    ));
}

#[test]
fn finished_sessions_follow_the_command_table() {
    let mut rig = Rig::new();
    let closed = rig.open_ready();
    receipt(
        rig.send(json!({"method": "session.close", "session": closed, "expect": rig.rev(closed)})),
    );
    rig.kernel
        .containment_returned(closed, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    let rev = rig.rev(closed);
    for cmd in [
        json!({"method": "session.set_mode", "session": closed, "expect": rev, "mode": "auto"}),
        json!({"method": "session.set_overrides", "session": closed, "expect": rev, "tools": ["x"]}),
        json!({"method": "budget.set_session", "session": closed, "expect": rev, "value": 1}),
        json!({"method": "session.restart", "session": closed, "expect": rev}),
    ] {
        assert_eq!(rig.send(cmd), Err(Refusal::Closed));
    }
    // A revocation of a finished session that was never revoked is recorded,
    // paid from free space and not from what the session kept.
    let held = rig.kernel.held();
    receipt(rig.send(json!({"method": "session.revoke", "session": closed, "expect": rev})));
    assert!(rig.session(closed).revoked);
    assert_eq!(rig.kernel.held(), held);
    assert_eq!(
        rig.send(json!({"method": "session.revoke", "session": closed, "expect": rev})),
        Ok(Answer::NoEffect)
    );
    assert_eq!(
        rig.send(json!({"method": "session.close", "session": closed, "expect": rev})),
        Ok(Answer::NoEffect)
    );

    let abandoned = rig.open_ready();
    receipt(rig.send(
        json!({"method": "session.close", "session": abandoned, "expect": rig.rev(abandoned)}),
    ));
    rig.kernel
        .containment_returned(
            abandoned,
            InstanceNo(1),
            ContainOutcome::Unavailable("x".into()),
            0,
        )
        .unwrap();
    receipt(rig.send(
        json!({"method": "session.abandon", "session": abandoned, "expect": rig.rev(abandoned)}),
    ));
    let rev = rig.rev(abandoned);
    let held = rig.kernel.held();
    receipt(rig.send(json!({"method": "session.revoke", "session": abandoned, "expect": rev})));
    assert_eq!(rig.kernel.held(), held, "what it kept is untouched");
    assert_eq!(
        rig.send(json!({"method": "session.abandon", "session": abandoned, "expect": rev})),
        Ok(Answer::NoEffect)
    );
    assert_eq!(
        rig.send(
            json!({"method": "session.retry_containment", "session": abandoned, "expect": rev})
        ),
        Ok(Answer::NoEffect)
    );
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn containment_retries_are_limited_and_paid_for() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    let fail = || ContainOutcome::Unavailable("scan".into());
    rig.kernel
        .containment_returned(s, InstanceNo(1), fail(), 0)
        .unwrap();
    let held = rig.kernel.held();
    for _ in 0..3 {
        receipt(rig.send(
            json!({"method": "session.retry_containment", "session": s, "expect": rig.rev(s)}),
        ));
        rig.kernel
            .containment_returned(s, InstanceNo(1), fail(), 0)
            .unwrap();
    }
    // Paid by the session's retries: nothing came out of free space.
    assert!(rig.kernel.held() < held);
    assert_eq!(
        rig.send(
            json!({"method": "session.retry_containment", "session": s, "expect": rig.rev(s)})
        ),
        Err(Refusal::Limit)
    );
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn a_long_backend_reason_is_bounded_and_still_recorded() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    let long = "é".repeat(10_000);
    rig.kernel
        .containment_returned(
            s,
            InstanceNo(1),
            ContainOutcome::Unavailable(long.clone()),
            0,
        )
        .unwrap();
    match rig.session(s).state {
        SessionState::Unavailable(UnavailableReason::Containment(why)) => {
            assert!(why.len() <= mitzo_kernel::REASON_BOUND);
            assert!(why.ends_with("..."));
        }
        other => panic!("{other:?}"),
    }
    // The same at start-up, from step R1.
    let other = rig.open_ready();
    let rig = rig
        .restart_with(|h| h.script(|f| f.recover = ContainOutcome::Unavailable(long)))
        .expect("starts");
    assert!(matches!(
        rig.session(other).state,
        SessionState::Unavailable(_)
    ));
}

#[test]
fn an_untrusted_log_ends_every_earlier_process_and_admits_nothing() {
    let mut rig = Rig::new();
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 9})));
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 10})));
    let storage = rig.storage.clone();
    let disk = storage.disk(&rig.log_name()).expect("disk");
    drop(rig);
    disk.corrupt(64 + 40, 0xff);
    let (backend, handle) = FakeBackend::new();
    let err =
        Rig::start_on(storage, (backend, handle.clone()), common::ROOMY).expect_err("refused");
    assert!(matches!(err, StartError::Untrusted(_)), "{err}");
    assert_eq!(handle.calls(), vec![BackendCall::KillAll]);
}

#[test]
fn a_long_unbound_list_with_control_characters_is_cut_to_the_record_bound() {
    let rig = Rig::new();
    let unbound: Vec<String> = (0..100)
        .map(|i| format!("{i}:{}", "\u{1}\n\"".repeat(150)))
        .collect();
    let rig = rig
        .restart_with(|h| h.script(|f| f.unbound = unbound.clone()))
        .expect("the start is not stopped by the list");
    let bound = common::config(common::ROOMY).reserve.record_bound;
    let record = rig
        .events
        .steps()
        .iter()
        .flat_map(|(_, st)| st.records.clone())
        .find(|r| matches!(r, mitzo_kernel::Record::SelfTest { .. }))
        .expect("the self-test is recorded");
    assert!(record.encoded_len() <= bound);
    let mitzo_kernel::Record::SelfTest { unbound: items, .. } = record else {
        unreachable!()
    };
    let more = items.last().expect("a more entry");
    let dropped: usize = more
        .strip_prefix("... and ")
        .and_then(|m| m.strip_suffix(" more"))
        .and_then(|n| n.parse().ok())
        .expect("counts what was dropped");
    assert_eq!(items.len() - 1 + dropped, 100);
    assert!(items.iter().all(|i| !i.chars().any(char::is_control)));
}
