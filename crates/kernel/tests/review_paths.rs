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
        rig.kernel.diagnostics().back().map(|d| d.code),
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
        rig.kernel.diagnostics().back().map(|d| d.code),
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
        SessionState::Unavailable(UnavailableReason::NotQuiesced)
    ));
    let other = rig.open_ready();
    let rig = rig
        .restart_with(|h| h.script(|f| f.recover = ContainOutcome::Rebooted))
        .expect("starts");
    assert!(matches!(
        rig.session(other).state,
        SessionState::Unavailable(UnavailableReason::NotQuiesced)
    ));
    assert!(matches!(
        rig.session(s).state,
        SessionState::Unavailable(UnavailableReason::NotQuiesced)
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
        json!({"method": "session.set_mode", "session": closed, "expect": rev, "mode": "agent"}),
        json!({"method": "session.set_overrides", "session": closed, "expect": rev, "tools": ["search"]}),
        json!({"method": "budget.set_session", "session": closed, "expect": rev, "value": 1}),
        json!({"method": "session.restart", "session": closed, "expect": rev}),
    ] {
        assert_eq!(rig.send(cmd), Err(Refusal::Closed));
    }
    // Revision 20 (kernel core Q14): the grant ended with the session, so a
    // revocation of a finished session has no effect and writes nothing.
    let steps = rig.events.steps().len();
    assert_eq!(
        rig.send(json!({"method": "session.revoke", "session": closed, "expect": rev})),
        Ok(Answer::NoEffect)
    );
    assert!(!rig.session(closed).revoked);
    assert_eq!(rig.events.steps().len(), steps);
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
    assert_eq!(
        rig.send(json!({"method": "session.revoke", "session": abandoned, "expect": rev})),
        Ok(Answer::NoEffect)
    );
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
    // Revision 20: the reason is from the closed list, and the backend's
    // text is a diagnostic, bounded.
    assert_eq!(
        rig.session(s).state,
        SessionState::Unavailable(UnavailableReason::NotQuiesced)
    );
    let why = &rig
        .kernel
        .diagnostics()
        .back()
        .expect("a diagnostic")
        .detail;
    assert!(why.len() <= mitzo_kernel::REASON_BOUND);
    assert!(why.ends_with("..."));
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
fn step_r0_an_untrusted_log_self_tests_then_ends_every_earlier_process_and_writes_nothing() {
    let mut rig = Rig::new();
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 9})));
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 10})));
    let storage = rig.storage.clone();
    let disk = storage.disk(&rig.log_name()).expect("disk");
    drop(rig);
    disk.corrupt(64 + 40, 0xff);
    let before = disk.durable_bytes();
    let (backend, handle) = FakeBackend::new();
    let err = Rig::start_on(storage.clone(), (backend, handle.clone()), common::ROOMY)
        .expect_err("refused");
    assert!(matches!(err, StartError::Untrusted(_)), "{err}");
    // Revision 20: the self-test, which needs no log, runs first; it passed,
    // so the processes of every marker pair are ended by membership.
    assert_eq!(
        handle.calls(),
        vec![BackendCall::SelfTest(vec![]), BackendCall::KillAll]
    );
    // Nothing was written, not even an epoch.
    assert_eq!(disk.durable_bytes(), before);

    // A failed self-test ends nothing: a membership check that has not been
    // shown to work is never used to kill.
    let (backend, handle) = FakeBackend::new();
    handle.script(|f| f.self_test_passes = false);
    let err =
        Rig::start_on(storage, (backend, handle.clone()), common::ROOMY).expect_err("refused");
    assert!(matches!(err, StartError::Untrusted(_)), "{err}");
    assert_eq!(handle.calls(), vec![BackendCall::SelfTest(vec![])]);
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

#[test]
fn an_open_whose_step_fails_after_the_reservation_gives_it_back_and_launches_nothing() {
    let mut rig = Rig::new();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    disk.fail_next_write(mitzo_journal::sim::WriteFault::BeforeWrite);
    let cfg = common::open_config();
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::StorageFailed)
    );
    let calls = rig.backend.calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, BackendCall::Reserve(_, _, Some(_))))
    );
    assert!(calls.contains(&BackendCall::Unreserve(Some("40000".into()))));
    assert!(!calls.iter().any(|c| matches!(c, BackendCall::Launch(..))));
}

#[test]
fn an_open_with_a_record_over_its_bound_is_refused_before_anything_is_reserved() {
    let mut rig = Rig::new();
    let tools: Vec<String> = (0..200).map(|i| format!("tool-{i:04}")).collect();
    let mut cfg = common::open_config();
    cfg["overrides"] = json!(tools);
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::Invalid)
    );
    assert!(
        !rig.backend
            .calls()
            .iter()
            .any(|c| matches!(c, BackendCall::Reserve(..)))
    );
}

#[test]
fn a_long_owner_is_charged_in_every_record_so_f6_still_holds() {
    use mitzo_kernel::ids::OwnerId;
    let storage = mitzo_journal::sim::SimStorage::new();
    let owner = "o".repeat(400);
    let mut cfg = common::config(160 * 1024);
    cfg.owner = OwnerId::new(owner.clone());
    let (backend, handle) = FakeBackend::new();
    common::enrol_default(&handle);
    let (mut kernel, _) = mitzo_kernel::Kernel::start(
        storage,
        mitzo_kernel::log::DataDirLock::simulated(),
        mitzo_journal::FailStop::isolated(),
        cfg,
        mitzo_kernel::Ports {
            custodian: Box::new(handle.custodian()),
            backend: Box::new(backend),
            observer: Box::new(mitzo_kernel::fake::Recorder::default()),
            transport: Box::new(mitzo_kernel::fake::FakeTransport::new().0),
            random: Box::new(mitzo_kernel::fake::FakeRandom::default()),
        },
        0,
    )
    .expect("starts");
    let mut n = 0u64;
    let mut send = |kernel: &mut mitzo_kernel::Kernel<mitzo_journal::sim::SimStorage>,
                    cmd: serde_json::Value| {
        n += 1;
        let raw = serde_json::to_vec(&json!({"id": format!("c{n}"), "owner": owner,
            "generation": kernel.generation(), "command": cmd}))
        .unwrap();
        kernel.command(&mitzo_kernel::Caller::Owner, &raw, 0)
    };
    let open = json!({"method": "session.open", "config": common::open_config()});
    let Ok(Answer::Admitted(r)) = send(&mut kernel, open) else {
        panic!("opened")
    };
    let mitzo_kernel::record::Admitted::Opened { session: s } = r.admitted else {
        panic!()
    };
    kernel
        .harness(
            s,
            InstanceNo(1),
            mitzo_kernel::ports::HarnessEvent::Ready,
            0,
        )
        .unwrap();
    let mut v = 0u64;
    loop {
        v += 1;
        match send(&mut kernel, json!({"method": "budget.set_cap", "value": v})) {
            Ok(Answer::Admitted(_)) => {}
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(v < 10_000);
    }
    let rev = |k: &mitzo_kernel::Kernel<_>| k.state().sessions[&s].revision;
    let r = rev(&kernel);
    assert!(matches!(
        send(
            &mut kernel,
            json!({"method": "session.revoke", "session": s, "expect": r})
        ),
        Ok(Answer::Admitted(_))
    ));
    let r = rev(&kernel);
    assert!(matches!(
        send(
            &mut kernel,
            json!({"method": "session.close", "session": s, "expect": r})
        ),
        Ok(Answer::Admitted(_))
    ));
    kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    assert_eq!(kernel.state().sessions[&s].state, SessionState::Closed);
    assert_eq!(kernel.state().ledger.overdrawn(), 0);
    drop(handle);
}

#[test]
fn step_r0_counts_what_it_discarded() {
    let mut rig = Rig::new();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    disk.fail_next_write(mitzo_journal::sim::WriteFault::Partial(40));
    assert_eq!(
        rig.send(json!({"method": "budget.set_cap", "value": 9})),
        Err(Refusal::StorageFailed)
    );
    disk.power_cut(mitzo_journal::sim::PowerCut {
        keep_writes: 1,
        tear_bytes: 0,
    });
    let rig = rig.restart().expect("restarts");
    assert!(
        rig.kernel
            .diagnostics()
            .iter()
            .any(|d| d.code == "torn_tail_discarded")
    );
}
