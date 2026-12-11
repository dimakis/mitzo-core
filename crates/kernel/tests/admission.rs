//! Section 3.6: the admission pipeline, step by step, and the command table
//! of section 3.5 for the session commands that need no turn.

mod common;

use common::{Rig, receipt};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{InstanceNo, ProviderName};
use mitzo_kernel::ports::ContainOutcome;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Refusal};
use serde_json::json;

#[test]
fn step_1_an_unauthenticated_caller_learns_nothing() {
    let mut rig = Rig::new();
    // Not even whether the message parses.
    assert_eq!(
        rig.kernel.command(&Caller::Unauthenticated, b"not json", 0),
        Err(Refusal::Unauthenticated)
    );
}

#[test]
fn step_2_an_invalid_message_is_refused_invalid() {
    let mut rig = Rig::new();
    assert_eq!(
        rig.kernel.command(&Caller::Owner, b"{", 0),
        Err(Refusal::Invalid)
    );
    let r = rig.send(json!({"method": "session.set_mode", "session": 1}));
    assert_eq!(r, Err(Refusal::Invalid));
    let r = rig.send(json!({"method": "budget.set_cap", "value": 3, "extra": 1}));
    assert_eq!(r, Err(Refusal::Invalid));
}

#[test]
fn step_3_another_owner_and_a_provider_without_an_operation_are_refused() {
    let mut rig = Rig::new();
    let raw = serde_json::to_vec(&json!({
        "id": "x", "owner": "someone-else", "generation": rig.generation(),
        "command": {"method": "budget.set_cap", "value": 3},
    }))
    .unwrap();
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, 0),
        Err(Refusal::Unauthorized)
    );
    // Section 3.5, rule 4: a provider opens a session only for an approved
    // operation; without `opened_for` it is refused.
    let provider = Caller::Provider(ProviderName::new("mitzo"));
    let r = rig.send_as(&provider, json!({"method": "budget.set_cap", "value": 3}));
    assert_eq!(r, Err(Refusal::Unauthorized));
}

#[test]
fn steps_4_and_5_a_duplicate_gets_its_receipt_and_a_mismatch_is_refused() {
    let mut rig = Rig::new();
    let raw = rig.raw("same", json!({"method": "budget.set_cap", "value": 3}));
    let first = receipt(rig.kernel.command(&Caller::Owner, &raw, 0));
    let steps = rig.events.steps().len();
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, 0),
        Ok(Answer::Duplicate(first.clone()))
    );
    assert_eq!(
        rig.events.steps().len(),
        steps,
        "a duplicate writes nothing"
    );
    let other = rig.raw("same", json!({"method": "budget.set_cap", "value": 4}));
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &other, 0),
        Err(Refusal::Mismatch)
    );
    // The same ID in another scope is another command.
    let s = rig.open_ready();
    let in_session = rig.raw(
        "same",
        json!({"method": "session.set_mode", "session": s, "expect": rig.rev(s), "mode": "auto"}),
    );
    assert!(matches!(
        rig.kernel.command(&Caller::Owner, &in_session, 0),
        Ok(Answer::Admitted(_))
    ));
}

#[test]
fn step_6_a_stale_generation_or_revision_is_refused() {
    let mut rig = Rig::new();
    let raw = serde_json::to_vec(&json!({
        "id": "x", "owner": common::OWNER, "generation": rig.generation().0 + 1,
        "command": {"method": "budget.set_cap", "value": 3},
    }))
    .unwrap();
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, 0),
        Err(Refusal::Stale)
    );
    let s = rig.open();
    let old = rig.rev(s);
    rig.kernel.launch_ready(s, InstanceNo(1), 0).expect("ready");
    assert_ne!(rig.rev(s), old, "row S2 moves the session revision");
    let r = rig.send(json!({"method": "session.close", "session": s, "expect": old}));
    assert_eq!(r, Err(Refusal::Stale));
}

#[test]
fn step_7_no_effect_writes_nothing_and_a_retry_after_a_change_is_stale() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let rev = rig.rev(s);
    let steps = rig.events.steps().len();
    let same = json!({"method": "session.set_mode", "session": s, "expect": rev, "mode": "agent"});
    let raw = rig.raw("m1", same);
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, 0),
        Ok(Answer::NoEffect)
    );
    // No receipt is stored: the retry is computed again.
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, 0),
        Ok(Answer::NoEffect)
    );
    assert_eq!(rig.events.steps().len(), steps);
    // The session moves on; the same retry is now stale.
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rev})));
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, 0),
        Err(Refusal::Stale)
    );
}

#[test]
fn a_mode_change_makes_a_new_policy_revision_and_not_a_new_session_revision() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let (rev, policy) = (rig.rev(s), rig.session(s).policy);
    receipt(
        rig.send(
            json!({"method": "session.set_mode", "session": s, "expect": rev, "mode": "auto"}),
        ),
    );
    assert_eq!(rig.rev(s), rev);
    assert_eq!(rig.session(s).policy.0, policy.0 + 1);
    receipt(rig.send(json!({"method": "session.set_overrides", "session": s, "expect": rev, "tools": ["search"]})));
    assert_eq!(rig.session(s).policy.0, policy.0 + 2);
}

#[test]
fn row_s1_opens_and_row_s2_makes_it_open() {
    let mut rig = Rig::new();
    let s = rig.open();
    assert_eq!(rig.session(s).state, SessionState::Opening);
    let calls = rig.backend.calls();
    assert!(calls.contains(&BackendCall::Launch(s, InstanceNo(1))));
    // The launch comes after its record.
    assert_eq!(
        rig.kinds().last().map(String::as_str),
        Some("session.opening")
    );
    rig.kernel.launch_ready(s, InstanceNo(1), 0).unwrap();
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn row_s1_refuses_an_unadmitted_manifest_and_a_failed_reservation() {
    let mut rig = Rig::new();
    let cfg = json!({"manifest": mitzo_kernel::record::Digest::of(b"other"),
        "instructions": mitzo_kernel::record::Digest::of(b"i"), "mode": "ask"});
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::Manifest)
    );
    rig.backend.script(|s| s.reserve_fails = true);
    let cfg = json!({"manifest": common::manifest(),
        "instructions": mitzo_kernel::record::Digest::of(b"i"), "mode": "ask"});
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::Reservation)
    );
    assert!(rig.kernel.state().sessions.is_empty());
}

#[test]
fn close_when_open_stops_then_quiesces_cleans_releases_and_closes() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Stop(s, InstanceNo(1)))
    );
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Closed);
    let kinds = rig.kinds();
    let tail: Vec<&str> = kinds
        .iter()
        .rev()
        .take(4)
        .rev()
        .map(String::as_str)
        .collect();
    assert_eq!(
        tail,
        [
            "session.stopping",
            "session.quiesced",
            "session.cleanup",
            "session.closed"
        ]
    );
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Release(Some("40000".into())))
    );
    // Closing a closed session has no effect.
    assert_eq!(
        rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})),
        Ok(Answer::NoEffect)
    );
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn row_s3_a_close_while_opening_stops_the_launch() {
    let mut rig = Rig::new();
    let s = rig.open();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    // A late launch report for the stopping instance changes nothing.
    rig.kernel.launch_ready(s, InstanceNo(1), 0).unwrap();
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn a_revocation_stops_an_open_session_once() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let rev = rig.rev(s);
    receipt(rig.send(json!({"method": "session.revoke", "session": s, "expect": rev})));
    assert!(rig.session(s).revoked);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    let rev = rig.rev(s);
    assert_eq!(
        rig.send(json!({"method": "session.revoke", "session": s, "expect": rev})),
        Ok(Answer::NoEffect)
    );
}

#[test]
fn an_unavailable_session_can_be_retried_then_abandoned_and_nothing_else() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(
            s,
            InstanceNo(1),
            ContainOutcome::Unavailable("scan".into()),
            0,
        )
        .unwrap();
    assert!(matches!(rig.session(s).state, SessionState::Unavailable(_)));
    // Row S6: the reservation stays quarantined.
    assert_eq!(rig.kernel.state().quarantined(), vec!["40000".to_owned()]);
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})),
        Err(Refusal::Unavailable)
    );
    // Row S7.
    receipt(
        rig.send(
            json!({"method": "session.retry_containment", "session": s, "expect": rig.rev(s)}),
        ),
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    rig.kernel
        .containment_returned(
            s,
            InstanceNo(1),
            ContainOutcome::Unavailable("scan".into()),
            0,
        )
        .unwrap();
    // Row S11.
    receipt(rig.send(json!({"method": "session.abandon", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Abandoned);
    // Its reservation stays quarantined until a reboot.
    assert_eq!(rig.kernel.state().quarantined(), vec!["40000".to_owned()]);
    let next = rig.open();
    assert!(rig.backend.calls().contains(&BackendCall::Reserve(
        next,
        InstanceNo(1),
        Some("40001".into())
    )));
}

#[test]
fn abandon_and_restart_follow_the_command_table() {
    let mut rig = Rig::new();
    let s = rig.open();
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})),
        Err(Refusal::Busy)
    );
    assert_eq!(
        rig.send(json!({"method": "session.abandon", "session": s, "expect": rig.rev(s)})),
        Err(Refusal::NotUnavailable)
    );
    rig.kernel.launch_ready(s, InstanceNo(1), 0).unwrap();
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, 0)
        .unwrap();
    // As close, without the close: quiesced, ready for its next turn.
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    assert!(rig.session(s).cleaned);
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})),
        Ok(Answer::NoEffect)
    );
}

#[test]
fn the_grants_own_expiry_is_a_revocation_by_the_clock() {
    let mut rig = Rig::new();
    let cfg = json!({"manifest": common::manifest(),
        "instructions": mitzo_kernel::record::Digest::of(b"i"), "mode": "auto",
        "grant_expiry": 5_000});
    let r = receipt(rig.send(json!({"method": "session.open", "config": cfg})));
    let mitzo_kernel::record::Admitted::Opened { session: s } = r.admitted else {
        panic!("opened")
    };
    rig.kernel.launch_ready(s, InstanceNo(1), 0).unwrap();
    rig.kernel.tick(4_999).unwrap();
    assert!(!rig.session(s).revoked);
    rig.kernel.tick(5_000).unwrap();
    assert!(rig.session(s).revoked);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn row_s3_the_launch_deadline_stops_the_launch() {
    let mut rig = Rig::new();
    let s = rig.open();
    rig.kernel.tick(2_000 + 9_999).unwrap();
    assert_eq!(rig.session(s).state, SessionState::Opening);
    rig.kernel.tick(2_000 + 10_000).unwrap();
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn the_daily_cap_and_a_session_budget_are_set_by_command() {
    let mut rig = Rig::new();
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 100})));
    assert_eq!(rig.kernel.state().daily_cap, Some(100));
    assert_eq!(
        rig.send(json!({"method": "budget.set_cap", "value": 100})),
        Ok(Answer::NoEffect)
    );
    receipt(rig.send(json!({"method": "budget.set_cap", "value": null})));
    assert_eq!(rig.kernel.state().daily_cap, None);
    let s = rig.open_ready();
    receipt(rig.send(
        json!({"method": "budget.set_session", "session": s, "expect": rig.rev(s), "value": 7}),
    ));
    assert_eq!(rig.session(s).budget, Some(7));
}
