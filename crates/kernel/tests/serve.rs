//! Revision 21, decision E1 (section 3.5, "What a name may do in a session";
//! rule `SERVE`): a service's or a provider's input goes only where the name
//! holds `deliver`; the owner grants `deliver` and `restart` separately, at
//! open (`serves`) or later (`session.serve`, recorded `session.served`);
//! the opened-child case gives read and deliver to the name in both roles;
//! no grant gives read; and revision 20's configured session list is
//! converted once at a start and grants nothing itself.

mod common;

use std::collections::BTreeSet;

use common::{MAX_SERVED_NAMES, PROVIDER, Rig, SERVICE, open_config, provider, receipt};
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::ids::{InstanceNo, ProviderName, SessionId};
use mitzo_kernel::op::{OpId, OpState};
use mitzo_kernel::ports::{ContainOutcome, HarnessEvent};
use mitzo_kernel::record::{Admitted, Mode};
use mitzo_kernel::serve::{Power, ServeEntry, Source};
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

fn served(rig: &Rig) -> Vec<Record> {
    records(rig)
        .into_iter()
        .filter(|r| matches!(r, Record::SessionServed { .. }))
        .collect()
}

/// The owner's open with `serves`, as JSON.
fn open_with(rig: &mut Rig, serves: Value) -> Result<Answer, Refusal> {
    rig.send(json!({"method": "session.open", "config": open_config(), "serves": serves}))
}

fn opened(a: Result<Answer, Refusal>) -> SessionId {
    match receipt(a).admitted {
        Admitted::Opened { session } => session,
        other => panic!("opened: {other:?}"),
    }
}

fn ready(rig: &mut Rig, s: SessionId) {
    rig.ready(s, InstanceNo(1));
    assert_eq!(rig.session(s).state, SessionState::Open);
}

fn submit(rig: &mut Rig, caller: &Caller, s: SessionId) -> Result<Answer, Refusal> {
    let rev = rig.rev(s);
    rig.send_as(
        caller,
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

/// Ends the running turn of `s`, if any.
fn finish(rig: &mut Rig, s: SessionId) {
    if let Some(t) = rig.session(s).turn {
        rig.turn_result(s, t, false);
    }
}

// ---- `serves` on the owner's open ----------------------------------------------

#[test]
fn serves_on_the_owners_open_is_recorded_in_session_opening_and_grants_from_that_command() {
    let mut rig = Rig::new();
    let s = opened(open_with(
        &mut rig,
        json!([{"name": SERVICE, "deliver": true, "restart": false}]),
    ));
    let opening = records(&rig).into_iter().find_map(|r| match r {
        Record::SessionOpening { serves, .. } => Some(serves),
        _ => None,
    });
    assert_eq!(
        opening,
        Some(vec![ServeEntry {
            name: seat(),
            deliver: true,
            restart: false
        }])
    );
    ready(&mut rig, s);
    receipt(submit(&mut rig, &service(), s));
    finish(&mut rig, s);
    // `restart` was set false: the open does not give it.
    assert_eq!(service_restart(&mut rig, s), Err(Refusal::Forbidden));
    // And the grants are rebuilt from the log.
    let rig = rig.restart().expect("restarts");
    assert_eq!(
        rig.kernel.state().power(s, &seat(), Power::Deliver),
        Some(Source::Owner)
    );
    assert_eq!(rig.kernel.state().power(s, &seat(), Power::Restart), None);
}

#[test]
fn serves_names_only_configured_names_each_once_and_no_more_than_the_limit() {
    let mut rig = Rig::new();
    let entry = |n: &str| json!({"name": n, "deliver": true, "restart": false});
    let steps = rig.events.steps().len();
    // Step 2: not a configured name.
    assert_eq!(
        open_with(&mut rig, json!([entry("stranger")])),
        Err(Refusal::Invalid)
    );
    // Step 2: one name twice.
    assert_eq!(
        open_with(&mut rig, json!([entry(SERVICE), entry(SERVICE)])),
        Err(Refusal::Invalid)
    );
    // Step 9: over the configured number of names.
    let mut rig2 = Rig::start_with_config(SimStorage::new(), |c| {
        for n in ["a", "b", "c"] {
            c.services.insert(ProviderName::new(n), BTreeSet::new());
        }
    });
    let over: Vec<Value> = ["a", "b", "c"].into_iter().map(entry).collect();
    assert_eq!(over.len(), MAX_SERVED_NAMES + 1);
    assert_eq!(open_with(&mut rig2, json!(over)), Err(Refusal::Limit));
    assert!(rig2.kernel.state().sessions.is_empty());
    // At the limit it is admitted; a provider's name is a configured name.
    let at = json!([entry("a"), entry(PROVIDER)]);
    opened(open_with(&mut rig2, at));
    assert_eq!(rig.events.steps().len(), steps);
}

/// The role table: a provider changes no grant. Its open for an approved
/// operation carries no `serves`; one that does is refused `forbidden`, and
/// the operation can still open its one child.
#[test]
fn a_providers_open_that_carries_serves_is_forbidden() {
    let (mut rig, op, child) = approved_open();
    let steps = rig.events.steps().len();
    assert_eq!(
        rig.send_as(
            &Caller::Provider(provider()),
            json!({"method": "session.open", "config": child, "opened_for": op,
                "serves": [{"name": SERVICE, "deliver": true, "restart": true}]}),
        ),
        Err(Refusal::Forbidden)
    );
    assert_eq!(rig.events.steps().len(), steps);
    opened(rig.send_as(
        &Caller::Provider(provider()),
        json!({"method": "session.open", "config": child, "opened_for": op}),
    ));
}

// ---- `session.serve` -----------------------------------------------------------

#[test]
fn session_serve_is_owner_only_names_no_revision_and_moves_neither_revision() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let (rev, policy) = (rig.rev(s), rig.session(s).policy);
    let cmd = json!({"method": "session.serve", "session": s, "name": SERVICE,
        "deliver": true, "restart": true});
    // A service cannot grant itself, and a provider cannot grant.
    assert_eq!(
        rig.send_as(&service(), cmd.clone()),
        Err(Refusal::Forbidden)
    );
    assert_eq!(
        rig.send_as(&Caller::Provider(provider()), cmd.clone()),
        Err(Refusal::Forbidden)
    );
    assert_eq!(rig.kernel.state().power(s, &seat(), Power::Deliver), None);
    // The owner's: recorded, and neither revision moves.
    receipt(rig.send(cmd));
    assert_eq!(
        served(&rig),
        vec![Record::SessionServed {
            session: s,
            name: seat(),
            deliver: true,
            restart: true
        }]
    );
    assert_eq!(rig.rev(s), rev);
    assert_eq!(rig.session(s).policy, policy);
    // A revision is not part of the command: one that names it does not fit.
    assert_eq!(
        rig.send(
            json!({"method": "session.serve", "session": s, "expect": rev,
            "name": SERVICE, "deliver": true, "restart": true})
        ),
        Err(Refusal::Invalid)
    );
}

#[test]
fn session_serve_is_no_effect_only_for_the_values_recorded_and_unset_to_false_is_a_change() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // Unset to false: a change, recorded, though nothing was in effect.
    receipt(rig.serve(s, SERVICE, false, false));
    assert_eq!(served(&rig).len(), 1);
    // The values already recorded: `no_effect`, nothing written.
    let steps = rig.events.steps().len();
    assert_eq!(rig.serve(s, SERVICE, false, false), Ok(Answer::NoEffect));
    assert_eq!(rig.events.steps().len(), steps);
    // Any other value is a change.
    receipt(rig.serve(s, SERVICE, false, true));
    assert_eq!(served(&rig).len(), 2);
    let g = rig.session(s).served[&seat()];
    assert_eq!((g.deliver, g.restart), (Some(false), Some(true)));
}

#[test]
fn session_serve_refuses_an_unconfigured_name_a_closed_session_and_a_new_name_over_the_limit() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        c.services.insert(ProviderName::new("b"), BTreeSet::new());
    });
    let s = rig.open_ready();
    assert_eq!(rig.serve(s, "stranger", true, false), Err(Refusal::Invalid));
    // At the limit (two names), a third name is `limit`; an existing name
    // may still change.
    receipt(rig.serve(s, SERVICE, true, false));
    receipt(rig.serve(s, PROVIDER, true, false));
    assert_eq!(rig.session(s).served.len(), MAX_SERVED_NAMES);
    assert_eq!(rig.serve(s, "b", true, false), Err(Refusal::Limit));
    receipt(rig.serve(s, SERVICE, false, false));
    // A closed session: `closed`.
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Closed);
    assert_eq!(rig.serve(s, SERVICE, true, true), Err(Refusal::Closed));
}

#[test]
fn session_serve_while_opening_is_recorded_and_in_force_once_open() {
    let mut rig = Rig::new();
    let s = rig.open();
    assert_eq!(rig.session(s).state, SessionState::Opening);
    receipt(rig.serve(s, SERVICE, true, false));
    ready(&mut rig, s);
    receipt(submit(&mut rig, &service(), s));
}

// ---- Where input may go --------------------------------------------------------

#[test]
fn deliver_withdrawn_refuses_later_input_and_cancels_nothing_already_started() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    assert_eq!(submit(&mut rig, &service(), s), Err(Refusal::Forbidden));
    receipt(rig.serve(s, SERVICE, true, false));
    receipt(submit(&mut rig, &service(), s));
    let t = rig.session(s).turn.expect("the service's turn");
    // Withdrawn while its turn runs: the turn is not touched.
    receipt(rig.serve(s, SERVICE, false, false));
    assert_eq!(rig.session(s).turn, Some(t));
    assert_eq!(
        rig.turn_state(t),
        mitzo_kernel::op::TurnState::Running,
        "withdrawal is not a cancel"
    );
    rig.turn_result(s, t, false);
    let steps = rig.events.steps().len();
    assert_eq!(submit(&mut rig, &service(), s), Err(Refusal::Forbidden));
    assert_eq!(rig.events.steps().len(), steps);
    // The owner's own input is unaffected.
    rig.turn(s, "the owner");
}

#[test]
fn deliver_and_restart_are_separate_and_neither_is_a_read() {
    let mut rig = Rig::new();
    // `deliver` alone: no restart.
    let a = rig.open_ready();
    receipt(rig.serve(a, SERVICE, true, false));
    receipt(submit(&mut rig, &service(), a));
    finish(&mut rig, a);
    assert_eq!(service_restart(&mut rig, a), Err(Refusal::Forbidden));
    // `restart` alone: no input.
    let b = rig.open_ready();
    receipt(rig.serve(b, SERVICE, false, true));
    assert_eq!(submit(&mut rig, &service(), b), Err(Refusal::Forbidden));
    receipt(service_restart(&mut rig, b));
    // Neither gives read (D1 stands).
    for s in [a, b] {
        assert_eq!(rig.kernel.state().power(s, &seat(), Power::Read), None);
    }
}

// ---- The opened-child case -----------------------------------------------------

/// A session with an approved `open_session` operation dispatched to the
/// provider, and the child's configuration.
fn approved_open() -> (Rig, OpId, Value) {
    let mut rig = Rig::new();
    rig.open_mode = Mode::Auto;
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "go");
    let child = open_config();
    rig.ev(
        s,
        HarnessEvent::InBand {
            call: "open1".into(),
            tool: mitzo_kernel::ids::ToolName::new("open_session"),
            args: child.clone(),
        },
    );
    let op = rig.op(s, "open1");
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    receipt(rig.approve(s, op));
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    (rig, op, child)
}

/// The child a provider opened gives its name read and deliver, as a
/// provider and as the service of the same name, for the child's life; the
/// owner cannot withdraw them; it gives no restart.
#[test]
fn the_opened_child_case_gives_read_and_deliver_to_both_roles_and_is_not_withdrawable() {
    let (mut rig, op, child) = approved_open();
    let c = opened(rig.send_as(
        &Caller::Provider(provider()),
        json!({"method": "session.open", "config": child, "opened_for": op}),
    ));
    ready(&mut rig, c);
    let name = provider();
    let state = rig.kernel.state();
    assert_eq!(state.power(c, &name, Power::Read), Some(Source::Opened));
    assert_eq!(state.power(c, &name, Power::Deliver), Some(Source::Opened));
    assert_eq!(state.power(c, &name, Power::Restart), None);
    // `service:x` delivers with no grant: a timer or a wake to a worker.
    let as_service = Caller::Service(name.clone());
    receipt(submit(&mut rig, &as_service, c));
    finish(&mut rig, c);
    // The owner's withdrawal does not remove it.
    receipt(rig.serve(c, PROVIDER, false, false));
    receipt(submit(&mut rig, &as_service, c));
    finish(&mut rig, c);
    // It never gives restart.
    let rev = rig.rev(c);
    assert_eq!(
        rig.send_as(
            &as_service,
            json!({"method": "session.restart", "session": c, "expect": rev,
                "start": "fresh", "seed": "x"}),
        ),
        Err(Refusal::Forbidden)
    );
}

// ---- Revision 20's configured list -----------------------------------------------

/// A start converts the configured list once into `session.served` records
/// with `deliver` and `restart`, for sessions that exist and are live and have
/// no owner grant for that name; the list grants nothing itself.
#[test]
fn a_start_converts_the_configured_list_once_and_never_over_the_owner() {
    let mut rig = Rig::new();
    let live = rig.open_ready();
    let withdrawn = rig.open_ready();
    let closed = rig.open_ready();
    receipt(rig.serve(withdrawn, SERVICE, false, false));
    receipt(
        rig.send(json!({"method": "session.close", "session": closed, "expect": rig.rev(closed)})),
    );
    rig.kernel
        .containment_returned(closed, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(closed).state, SessionState::Closed);
    // The next ID a session will be opened under is listed too
    // (CEN-5FE30685169F).
    let later = SessionId(closed.0 + 1);
    let listed: BTreeSet<SessionId> = [live, withdrawn, closed, later].into();
    let storage = rig.storage.clone();
    drop(rig);
    let start = |storage: SimStorage| {
        let listed = listed.clone();
        Rig::start_with_config(storage, move |c| {
            c.services.insert(seat(), listed);
        })
    };
    let rig = start(storage.clone());
    let conversions: Vec<SessionId> = served(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::SessionServed {
                session,
                deliver: true,
                restart: true,
                ..
            } => Some(session),
            _ => None,
        })
        .collect();
    assert_eq!(conversions, vec![live], "only the live, unset session");
    let state = rig.kernel.state();
    assert_eq!(
        state.power(live, &seat(), Power::Restart),
        Some(Source::Owner)
    );
    assert_eq!(state.power(withdrawn, &seat(), Power::Deliver), None);
    // The conversion carries no read.
    assert_eq!(state.power(live, &seat(), Power::Read), None);
    // Recorded as done, once.
    assert_eq!(
        records(&rig)
            .iter()
            .filter(|r| matches!(r, Record::ServeListConverted {}))
            .count(),
        1
    );
    // A session opened afterwards under a listed ID, then a further start:
    // the list grants it nothing, and is reported as still configured.
    let mut rig = rig;
    // Command IDs are never reused: the dedup table outlives a start.
    rig.next_id = 1_000;
    let opened_later = rig.open_ready();
    assert_eq!(opened_later, later);
    drop(rig);
    let again = start(storage);
    assert!(served(&again).is_empty(), "converted only once");
    assert!(
        !records(&again)
            .iter()
            .any(|r| matches!(r, Record::ServeListConverted {}))
    );
    assert_eq!(
        again.kernel.state().power(later, &seat(), Power::Deliver),
        None
    );
    assert!(
        again
            .kernel
            .diagnostics()
            .iter()
            .any(|d| d.stage == "serve_conversion" && d.code == "list_not_read")
    );
}

/// Section 3.8: a conversion that would take a session past the configured
/// number of names is not written, and is reported (CEN-3BBA39A2DAD0).
#[test]
fn a_conversion_never_takes_a_session_past_the_names_limit() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        c.services.insert(ProviderName::new("b"), BTreeSet::new());
    });
    let s = rig.open_ready();
    receipt(rig.serve(s, PROVIDER, true, false));
    receipt(rig.serve(s, "b", true, false));
    assert_eq!(rig.session(s).served.len(), MAX_SERVED_NAMES);
    let storage = rig.storage.clone();
    drop(rig);
    let rig = Rig::start_with_config(storage, move |c| {
        c.services.insert(ProviderName::new("b"), BTreeSet::new());
        c.services.insert(seat(), [s].into());
    });
    assert!(served(&rig).is_empty());
    assert_eq!(rig.session(s).served.len(), MAX_SERVED_NAMES);
    assert!(
        rig.kernel
            .diagnostics()
            .iter()
            .any(|d| d.stage == "serve_conversion"
                && d.code == "not_converted"
                && d.session == Some(s))
    );
}

/// A generation that began with a rotation converts nothing: a rotation
/// needs every session closed, so none of its sessions predates revision
/// 21.
#[test]
fn a_generation_that_began_with_a_rotation_converts_nothing() {
    let mut rig = Rig::new();
    receipt(rig.send(json!({"method": "store.rotate"})));
    let s = rig.open_ready();
    let storage = rig.storage.clone();
    drop(rig);
    let rig = Rig::start_with_config(storage, move |c| {
        c.services.insert(seat(), [s].into());
    });
    assert!(served(&rig).is_empty());
    assert_eq!(rig.kernel.state().power(s, &seat(), Power::Deliver), None);
}

/// A configured name with no listed session grants nothing: the list is no
/// longer read for reach or restart.
#[test]
fn the_configured_list_alone_grants_nothing_to_a_session_opened_after_the_start() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        c.services.insert(seat(), [SessionId(1)].into());
    });
    let s = rig.open_ready();
    assert_eq!(s, SessionId(1));
    assert_eq!(submit(&mut rig, &service(), s), Err(Refusal::Forbidden));
    assert_eq!(service_restart(&mut rig, s), Err(Refusal::Forbidden));
}
