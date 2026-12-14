//! Section 3.10: log rotation with the closed carried list, and steps R0
//! and R1 over a rotated log, to kernel note revision 20; with both
//! histories the note names.

mod common;

use common::{BUDGET_INTERVAL, Rig, provider, receipt};
use mitzo_journal::sim::{NameFault, PowerCut};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::op::OpState;
use mitzo_kernel::ports::{ContainOutcome, ProviderMsg};
use mitzo_kernel::record::{Digest, Record};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Refusal};
use mitzo_relay_control::{Answer as RelayAnswer, Ask, Route};
use serde_json::json;

const N: u64 = BUDGET_INTERVAL;

fn rotate(rig: &mut Rig) -> Result<Answer, Refusal> {
    rig.send(json!({"method": "store.rotate"}))
}

/// Close an open session with no turn: the close, a clean containment, and
/// the clean-up recorded.
fn close(rig: &mut Rig, s: SessionId) {
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    let i = rig.instance(s);
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Closed);
    assert!(rig.session(s).cleaned);
}

/// Abandon an open session with no turn: a close whose containment cannot
/// show quiescence, then row S11. Its markers are not removed.
fn abandon(rig: &mut Rig, s: SessionId) {
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    let i = rig.instance(s);
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Unavailable("scan".into()), rig.now)
        .unwrap();
    receipt(rig.send(json!({"method": "session.abandon", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Abandoned);
    assert!(!rig.session(s).cleaned);
}

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

// ---- When a rotation is allowed (`ROT-allowed`) -----------------------------

#[test]
fn a_rotation_is_refused_while_a_session_is_not_closed_or_abandoned() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let generation = rig.generation();
    assert_eq!(rotate(&mut rig), Err(Refusal::Busy));
    assert_eq!(rig.generation(), generation);
    close(&mut rig, s);
    receipt(rotate(&mut rig));
    assert_eq!(rig.generation().0, generation.0 + 1);
}

#[test]
fn a_rotation_is_refused_while_an_operation_is_not_terminal() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "go");
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.turn_result(s, t, false);
    // A close does not wait for a Mitzo operation still at its provider
    // (section 3.5); a rotation does.
    close(&mut rig, s);
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert_eq!(rotate(&mut rig), Err(Refusal::Busy));
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .unwrap();
    receipt(rotate(&mut rig));
}

#[test]
fn an_unacknowledged_unknown_outcome_blocks_a_rotation_and_an_acknowledged_one_does_not() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "go");
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.at(rig.now + common::PROVIDER_DEADLINE);
    assert!(matches!(rig.op_state(op), OpState::OutcomeUnknown { .. }));
    rig.turn_result(s, t, false);
    close(&mut rig, s);
    assert_eq!(rotate(&mut rig), Err(Refusal::Busy));
    receipt(rig.send(json!({"method": "op.acknowledge", "session": s, "op": op})));
    receipt(rotate(&mut rig));
}

// ---- What is carried (`ROT-carried`) --------------------------------------

#[test]
fn the_new_generation_starts_with_the_closed_carried_list() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    close(&mut rig, s);
    let last = rig.events.steps().last().unwrap().1.encode();
    let before = rig.events.steps().len();
    receipt(rotate(&mut rig));
    let carried: Vec<Record> = rig.events.steps()[before..]
        .iter()
        .flat_map(|(_, st)| st.records.clone())
        .collect();
    assert!(
        matches!(
            &carried[..],
            [
                Record::StoreRotated { generation: 2, previous_digest },
                Record::CarriedEpoch { .. },
                Record::CarriedBudget { cap: None, day: None, day_count: 0, .. },
            ] if *previous_digest == Digest::of(&last)
        ),
        "{carried:?}"
    );
    // Nothing else is carried: the closed session is not in the new state,
    // and its ID is not used again.
    assert!(rig.kernel.state().sessions.is_empty());
    let next = rig.open_ready();
    assert!(next.0 > s.0, "{next} after {s}");
}

/// The first history the note names: the owner sets a cap, the log rotates
/// and the kernel restarts; the cap is still in force and the day's count is
/// not started again.
#[test]
fn history_a_cap_survives_a_rotation_and_a_restart_and_the_days_count_is_kept() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.turn(s, "go");
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 50})));
    let i = rig.instance(s);
    for id in 1..=N + 1 {
        let ask = Ask::request(id, Route::Messages);
        assert_eq!(rig.kernel.relay_ask(s, i, &ask, rig.now), RelayAnswer::Yes);
    }
    let charged = rig.kernel.day_count();
    assert_eq!(charged, N + 1);
    let t = rig.session(s).turn.unwrap();
    rig.turn_result(s, t, false);
    close(&mut rig, s);
    receipt(rotate(&mut rig));
    assert!(records(&rig).iter().any(|r| matches!(
        r,
        Record::CarriedBudget { cap: Some(50), day: Some(_), day_count, .. } if *day_count == charged
    )));
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.kernel.state().daily_cap, Some(50));
    // Step R1 resumes the carried count N past it, as after any start; it
    // never starts again at zero (see r21 question on "unchanged").
    assert_eq!(rig.kernel.day_count(), charged + N);
}

/// The second history the note names: the first start after a rotation
/// takes an epoch higher than the one the rotation happened in.
#[test]
fn history_the_first_start_after_a_rotation_takes_a_higher_epoch() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    close(&mut rig, s);
    let mut rig = rig.restart().expect("restarts");
    let rotated_in = rig.kernel.epoch();
    receipt(rotate(&mut rig));
    let rig = rig.restart().expect("restarts");
    assert!(rig.kernel.epoch().0 > rotated_in.0);
    assert_eq!(rig.kernel.state().max_epoch.0, rig.kernel.epoch().0);
}

#[test]
fn an_abandoned_sessions_markers_are_carried_and_still_owed() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let reservation = rig.session(s).launch.reservation.clone();
    assert!(reservation.is_some());
    abandon(&mut rig, s);
    receipt(rotate(&mut rig));
    assert!(records(&rig).iter().any(|r| matches!(
        r,
        Record::CarriedAbandoned { session, instance: InstanceNo(1), .. } if *session == s
    )));
    let rig = rig.restart().expect("restarts");
    let carried = rig.session(s);
    assert_eq!(carried.state, SessionState::Abandoned);
    assert!(!carried.cleaned);
    assert_eq!(carried.launch.reservation, reservation);
    // Its reservation is still quarantined: the self-test binds it again.
    assert_eq!(
        rig.backend.calls().first(),
        Some(&BackendCall::SelfTest(reservation.into_iter().collect()))
    );
    // It keeps room for its one owed record, the markers' removal.
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- What is not carried (`ROT-not-carried`) ------------------------------

#[test]
fn a_command_for_the_old_generation_is_stale_after_a_rotation() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    close(&mut rig, s);
    let old = rig.raw("again", json!({"method": "budget.set_cap", "value": 3}));
    receipt(rig.kernel.command(&Caller::Owner, &old, rig.now));
    let rotation = rig.raw("rotate-1", json!({"method": "store.rotate"}));
    receipt(rig.kernel.command(&Caller::Owner, &rotation, rig.now));
    // Deduplication is not carried: the old command, and the rotation
    // itself, name the old generation and are told to read the state again.
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &old, rig.now),
        Err(Refusal::Stale)
    );
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &rotation, rig.now),
        Err(Refusal::Stale)
    );
    // The same ID for the new generation is a new command.
    let fresh = rig.raw("again", json!({"method": "budget.set_cap", "value": 4}));
    assert!(matches!(
        rig.kernel.command(&Caller::Owner, &fresh, rig.now),
        Ok(Answer::Admitted(_))
    ));
}

#[test]
fn a_late_result_for_an_operation_of_the_old_generation_is_dropped_and_counted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "go");
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    let result = ProviderMsg::Result {
        op,
        ok: true,
        content: "done".into(),
        not_applied: false,
    };
    rig.provider_msg(result.clone()).unwrap();
    rig.turn_result(s, t, false);
    close(&mut rig, s);
    receipt(rotate(&mut rig));
    let steps = rig.events.steps().len();
    // A repeat of the result: no violation, the connection is kept.
    rig.provider_msg(result).unwrap();
    rig.provider_msg(ProviderMsg::QueryAnswer {
        op,
        answer: mitzo_kernel::op::QueryAnswer::NotFound,
    })
    .unwrap();
    assert_eq!(rig.events.steps().len(), steps);
    assert!(rig.transport.dropped().is_empty());
    let counted = rig
        .kernel
        .diagnostics()
        .iter()
        .filter(|d| d.code == "other_generation")
        .count();
    assert_eq!(counted, 2);
}

// ---- What the epoch keeps across a rotation -------------------------------

#[test]
fn a_providers_violation_is_recorded_once_in_an_epoch_across_a_rotation() {
    // CEN-43138A4F408C: section 3.7's one violation record for a provider
    // in an epoch holds across a rotation in that epoch.
    let mut rig = Rig::new();
    rig.connect();
    let invalid = |detail: &str| ProviderMsg::Invalid {
        op: None,
        detail: detail.into(),
    };
    rig.provider_msg(invalid("garbage")).unwrap();
    assert_eq!(rig.transport.dropped(), vec![(provider(), common::CONN)]);
    receipt(rotate(&mut rig));
    rig.connect();
    rig.provider_msg(invalid("again")).unwrap();
    let violations = rig
        .kinds()
        .iter()
        .filter(|k| *k == "provider.protocol_violation")
        .count();
    assert_eq!(violations, 1);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
    // A new epoch records it again (the rig's recorder sees this start's
    // steps only).
    let mut rig = rig.restart().expect("restarts");
    rig.connect();
    rig.provider_msg(invalid("later")).unwrap();
    let violations = rig
        .kinds()
        .iter()
        .filter(|k| *k == "provider.protocol_violation")
        .count();
    assert_eq!(violations, 1);
}

#[test]
fn an_abandoned_sessions_revisions_do_not_go_back_across_a_rotation() {
    // CEN-9B4CE78DA399.
    let mut rig = Rig::new();
    let s = rig.open_ready();
    abandon(&mut rig, s);
    let (revision, policy) = (rig.session(s).revision, rig.session(s).policy);
    assert!(revision.0 > 1);
    receipt(rotate(&mut rig));
    assert_eq!(rig.session(s).revision, revision);
    assert_eq!(rig.session(s).policy, policy);
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.session(s).revision, revision);
    assert_eq!(rig.session(s).policy, policy);
}

// ---- A storage failure during the rotation (CEN-1A8F7543938F) ---------------

/// A rotation whose namespace sync fails with `fault`, then a power cut
/// that keeps only what was made durable: the kernel fail-stops, and the
/// next start settles which generation is the log.
fn rotation_fails(fault: NameFault) -> (Rig, u64) {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    abandon(&mut rig, s);
    let before = rig.generation().0;
    rig.storage.fail_next(fault);
    assert_eq!(rotate(&mut rig), Err(Refusal::StorageFailed));
    assert!(rig.kernel.failed().is_some());
    // A failing kernel answers nothing but storage_failed.
    assert_eq!(rotate(&mut rig), Err(Refusal::StorageFailed));
    rig.storage.power_cut(
        0,
        PowerCut {
            keep_writes: usize::MAX,
            tear_bytes: 0,
        },
    );
    let rig = rig.restart().expect("restarts");
    // Whichever generation the start reads, the abandoned session and its
    // owed clean-up are there, and nothing is overdrawn.
    assert_eq!(rig.session(s).state, SessionState::Abandoned);
    assert!(!rig.session(s).cleaned);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
    (rig, before)
}

#[test]
fn history_a_rotation_whose_handoff_is_not_made_durable_leaves_the_old_generation() {
    let (mut rig, before) = rotation_fails(NameFault::SyncBeforePersist);
    assert_eq!(rig.generation().0, before);
    // The rotation can be asked for again, and succeeds.
    receipt(rotate(&mut rig));
    assert_eq!(rig.generation().0, before + 1);
}

#[test]
fn history_a_rotation_made_durable_before_its_error_is_the_new_generation() {
    let (mut rig, before) = rotation_fails(NameFault::SyncAfterPersist);
    assert_eq!(rig.generation().0, before + 1);
    // The new generation is in force: a further rotation starts the next.
    receipt(rotate(&mut rig));
    assert_eq!(rig.generation().0, before + 2);
}

// ---- The reserve -------------------------------------------------------

#[test]
fn a_rotation_works_at_the_stores_bound() {
    let mut rig = Rig::with_capacity(160 * 1024);
    let s = rig.open_ready();
    close(&mut rig, s);
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": n})) {
            Ok(_) => n += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 10_000, "the store never filled");
    }
    // The old generation is not written during a rotation.
    receipt(rotate(&mut rig));
    assert_eq!(rig.kernel.state().daily_cap, Some(n - 1));
    // The new generation has room again.
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 7})));
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}
