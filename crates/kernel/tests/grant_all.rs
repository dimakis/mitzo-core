//! Revision 21 (section 3.5, "A time-boxed grant across all sessions",
//! decided by Dimitri with E1; rule `GRANT-ALL`): `service.grant_all` and
//! `service.revoke_all`, the two installation events, expiry by the rule that
//! the clock goes first, the past-expiry check after duplicates, exclusion by
//! an explicit per-session false, recovery, and rotation refused while live.

mod common;

use common::{MAX_GRANT_ALL_MS, Rig, SERVICE, receipt};
use mitzo_kernel::ids::{InstanceNo, ProviderName, SessionId};
use mitzo_kernel::op::TurnState;
use mitzo_kernel::ports::ContainOutcome;
use mitzo_kernel::record::GrantAllEndCause;
use mitzo_kernel::serve::{Power, Source};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Record, Refusal};
use serde_json::{Value, json};

fn seat() -> ProviderName {
    ProviderName::new(SERVICE)
}

fn service() -> Caller {
    Caller::Service(seat())
}

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

fn grant_records(rig: &Rig) -> Vec<Record> {
    records(rig)
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Record::GrantAllStarted { .. } | Record::GrantAllEnded { .. }
            )
        })
        .collect()
}

fn started(deliver: bool, restart: bool, expires_at: u64) -> Record {
    Record::GrantAllStarted {
        name: seat(),
        deliver,
        restart,
        expires_at,
    }
}

fn ended(cause: GrantAllEndCause) -> Record {
    Record::GrantAllEnded {
        name: seat(),
        cause,
    }
}

fn grant_cmd(deliver: bool, restart: bool, expires_at: u64) -> Value {
    json!({"method": "service.grant_all", "name": SERVICE, "deliver": deliver,
        "restart": restart, "expires_at": expires_at})
}

fn submit(rig: &mut Rig, s: SessionId) -> Result<Answer, Refusal> {
    let rev = rig.rev(s);
    rig.send_as(
        &service(),
        json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "hi"}),
    )
}

fn service_restart(rig: &mut Rig, s: SessionId) -> Result<Answer, Refusal> {
    let rev = rig.rev(s);
    rig.send_as(
        &service(),
        json!({"method": "session.restart", "session": s, "expect": rev,
            "start": "fresh", "seed": "you are the seat"}),
    )
}

fn finish(rig: &mut Rig, s: SessionId) {
    if let Some(t) = rig.session(s).turn {
        rig.turn_result(s, t, false);
    }
}

fn power(rig: &Rig, s: SessionId, p: Power) -> Option<Source> {
    rig.kernel.state().power(s, &seat(), p)
}

// ---- The command ----------------------------------------------------------------

#[test]
fn a_grant_is_owner_only_names_a_configured_name_sets_a_power_and_needs_an_expiry() {
    let mut rig = Rig::new();
    let exp = rig.now + 10_000;
    let steps = rig.events.steps().len();
    // Step 3: only the owner grants.
    assert_eq!(
        rig.send_as(&service(), grant_cmd(true, false, exp)),
        Err(Refusal::Forbidden)
    );
    assert_eq!(
        rig.send_as(
            &service(),
            json!({"method": "service.revoke_all", "name": SERVICE})
        ),
        Err(Refusal::Forbidden)
    );
    // Step 2: a missing or malformed expiry; a name that is not configured;
    // a grant that sets neither power.
    for (cmd, what) in [
        (
            json!({"method": "service.grant_all", "name": SERVICE, "deliver": true, "restart": false}),
            "missing expiry",
        ),
        (
            json!({"method": "service.grant_all", "name": SERVICE, "deliver": true,
                "restart": false, "expires_at": "soon"}),
            "malformed expiry",
        ),
        (
            json!({"method": "service.grant_all", "name": "stranger", "deliver": true,
                "restart": false, "expires_at": exp}),
            "unconfigured name",
        ),
        (grant_cmd(false, false, exp), "neither power"),
    ] {
        assert_eq!(rig.send(cmd), Err(Refusal::Invalid), "{what}");
    }
    // Step 9: further ahead than the configured maximum.
    assert_eq!(
        rig.send(grant_cmd(true, false, rig.now + MAX_GRANT_ALL_MS + 1)),
        Err(Refusal::Limit)
    );
    assert_eq!(rig.events.steps().len(), steps);
    assert!(rig.kernel.state().grant_all.is_empty());
    // At the maximum it is admitted, as one installation step.
    receipt(rig.send(grant_cmd(true, false, rig.now + MAX_GRANT_ALL_MS)));
    let last = rig.events.steps().last().cloned().expect("a step").1;
    assert!(last.records.iter().all(|r| r.session().is_none()));
    assert_eq!(
        grant_records(&rig),
        vec![started(true, false, rig.now + MAX_GRANT_ALL_MS)]
    );
}

/// Section 3.5's two histories: an identical retry of an admitted grant,
/// arriving after its expiry, gets its original receipt and recreates
/// nothing; a fresh command with the same past expiry is refused and grants
/// nothing.
#[test]
fn histories_a_retry_after_expiry_gets_its_receipt_and_a_fresh_past_expiry_is_invalid() {
    let mut rig = Rig::new();
    let exp = rig.now + 1_000;
    let raw = rig.raw("grant-1", grant_cmd(true, false, exp));
    let first = match rig.kernel.command(&Caller::Owner, &raw, rig.now) {
        Ok(Answer::Admitted(r)) => r,
        other => panic!("admitted: {other:?}"),
    };
    // The expiry passes.
    rig.now = exp + 1;
    // History 1: the identical retry, after its expiry.
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, rig.now),
        Ok(Answer::Duplicate(first))
    );
    assert_eq!(
        grant_records(&rig),
        vec![started(true, false, exp), ended(GrantAllEndCause::Expired)],
        "the clock ended it first; the retry recreated nothing"
    );
    assert!(rig.kernel.state().grant_all.is_empty());
    // History 2: a fresh command with the same past expiry.
    let steps = rig.events.steps().len();
    assert_eq!(rig.send(grant_cmd(true, false, exp)), Err(Refusal::Invalid));
    // And an expiry equal to the time the command is decided.
    assert_eq!(
        rig.send(grant_cmd(true, false, rig.now)),
        Err(Refusal::Invalid)
    );
    assert_eq!(rig.events.steps().len(), steps);
    assert!(rig.kernel.state().grant_all.is_empty());
}

// ---- What it covers ---------------------------------------------------------------

#[test]
fn a_live_grant_gives_its_powers_in_every_live_session_including_ones_opened_later() {
    let mut rig = Rig::new();
    let before = rig.open_ready();
    assert_eq!(submit(&mut rig, before), Err(Refusal::Forbidden));
    receipt(rig.send(grant_cmd(true, false, rig.now + 60_000)));
    let during = rig.open_ready();
    for s in [before, during] {
        assert_eq!(power(&rig, s, Power::Deliver), Some(Source::GrantAll));
        // Never read; and only the powers it sets.
        assert_eq!(power(&rig, s, Power::Read), None);
        assert_eq!(power(&rig, s, Power::Restart), None);
        receipt(submit(&mut rig, s));
        finish(&mut rig, s);
        assert_eq!(service_restart(&mut rig, s), Err(Refusal::Forbidden));
    }
    // A `restart` grant gives D2's restart.
    receipt(rig.send(grant_cmd(false, true, rig.now + 60_000)));
    receipt(service_restart(&mut rig, before));
}

#[test]
fn it_never_reaches_a_closed_session() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Closed);
    receipt(rig.send(grant_cmd(true, true, rig.now + 60_000)));
    assert_eq!(power(&rig, s, Power::Deliver), None);
    assert_eq!(power(&rig, s, Power::Restart), None);
}

/// Each name and power is three-valued: an explicit false excludes the
/// session; unset leaves it covered; and setting false where it was unset is
/// a recorded change.
#[test]
fn an_explicit_false_excludes_a_session_and_unset_does_not() {
    let mut rig = Rig::new();
    let excluded = rig.open_ready();
    let covered = rig.open_ready();
    receipt(rig.send(grant_cmd(true, true, rig.now + 60_000)));
    // Withdrawn per session where nothing was in effect from the owner: a
    // change, recorded, that excludes the session.
    receipt(rig.serve(excluded, SERVICE, false, true));
    assert_eq!(submit(&mut rig, excluded), Err(Refusal::Forbidden));
    // `restart` was set true there: the owner's own grant.
    assert_eq!(power(&rig, excluded, Power::Restart), Some(Source::Owner));
    // The other session has nothing recorded, and stays covered.
    assert_eq!(power(&rig, covered, Power::Deliver), Some(Source::GrantAll));
    receipt(submit(&mut rig, covered));
}

// ---- Ending it --------------------------------------------------------------------

#[test]
fn the_clock_goes_first_a_submit_after_the_expiry_is_judged_without_the_grant() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let exp = rig.now + 5_000;
    receipt(rig.send(grant_cmd(true, false, exp)));
    receipt(submit(&mut rig, s));
    finish(&mut rig, s);
    // At the expiry time exactly, it has lapsed.
    rig.now = exp;
    let steps = rig.events.steps().len();
    assert_eq!(submit(&mut rig, s), Err(Refusal::Forbidden));
    let new: Vec<Record> = rig.events.steps()[steps..]
        .iter()
        .flat_map(|(_, st)| st.records.clone())
        .collect();
    assert_eq!(new, vec![ended(GrantAllEndCause::Expired)]);
    // The end carries no command ID: the clock wrote it.
    assert!(rig.events.steps()[steps].1.command.is_none());
}

#[test]
fn a_revocation_ends_it_and_cancels_nothing_in_flight() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // Nothing live: `no_effect`.
    assert_eq!(
        rig.send(json!({"method": "service.revoke_all", "name": SERVICE})),
        Ok(Answer::NoEffect)
    );
    receipt(rig.send(grant_cmd(true, false, rig.now + 60_000)));
    receipt(submit(&mut rig, s));
    let t = rig.session(s).turn.expect("the service's turn");
    receipt(rig.send(json!({"method": "service.revoke_all", "name": SERVICE})));
    assert_eq!(
        grant_records(&rig).last(),
        Some(&ended(GrantAllEndCause::Revoked))
    );
    // The turn the service started runs on.
    assert_eq!(rig.turn_state(t), TurnState::Running);
    rig.turn_result(s, t, false);
    assert_eq!(submit(&mut rig, s), Err(Refusal::Forbidden));
}

#[test]
fn a_new_grant_replaces_the_live_one_in_one_step() {
    let mut rig = Rig::new();
    receipt(rig.send(grant_cmd(true, false, rig.now + 60_000)));
    let steps = rig.events.steps().len();
    receipt(rig.send(grant_cmd(false, true, rig.now + 30_000)));
    let step = &rig.events.steps()[steps].1;
    let grant: Vec<&Record> = step
        .records
        .iter()
        .filter(|r| !matches!(r, Record::CommandAdmitted { .. }))
        .collect();
    assert_eq!(
        grant,
        vec![
            &ended(GrantAllEndCause::Replaced),
            &started(false, true, rig.now + 30_000)
        ]
    );
    assert_eq!(rig.events.steps().len(), steps + 1);
    let live = rig.kernel.state().grant_all[&seat()];
    assert_eq!((live.deliver, live.restart), (false, true));
}

/// Section 3.10's reserve table: the grant's end is paid for when it is
/// admitted, so the reserve holds room for it while it is live, and gives it
/// back when it ends.
#[test]
fn the_grants_end_is_held_in_the_reserve_while_it_is_live() {
    let mut rig = Rig::new();
    let held = rig.kernel.held();
    receipt(rig.send(grant_cmd(true, false, rig.now + 60_000)));
    assert!(rig.kernel.held() > held, "room for its end is held");
    receipt(rig.send(json!({"method": "service.revoke_all", "name": SERVICE})));
    assert_eq!(rig.kernel.held(), held);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- Recovery and rotation -----------------------------------------------------

#[test]
fn a_live_grant_is_rebuilt_from_the_log_at_a_start() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(grant_cmd(true, false, rig.now + 60_000)));
    let rig = rig.restart().expect("restarts");
    assert_eq!(power(&rig, s, Power::Deliver), Some(Source::GrantAll));
    assert!(
        grant_records(&rig).is_empty(),
        "nothing written at the start"
    );
}

#[test]
fn a_grant_that_lapsed_while_the_kernel_was_down_is_recorded_ended_at_the_start() {
    let mut rig = Rig::new();
    let exp = rig.now + 5_000;
    receipt(rig.send(grant_cmd(true, false, exp)));
    let rig = rig.restart_at(exp + 1).expect("restarts");
    assert_eq!(
        grant_records(&rig),
        vec![ended(GrantAllEndCause::Expired)],
        "recorded at the start, before any command"
    );
    assert!(rig.kernel.state().grant_all.is_empty());
}

#[test]
fn a_rotation_is_refused_busy_while_a_grant_is_live() {
    let mut rig = Rig::new();
    receipt(rig.send(grant_cmd(true, false, rig.now + 60_000)));
    assert_eq!(
        rig.send(json!({"method": "store.rotate"})),
        Err(Refusal::Busy)
    );
    receipt(rig.send(json!({"method": "service.revoke_all", "name": SERVICE})));
    receipt(rig.send(json!({"method": "store.rotate"})));
}
