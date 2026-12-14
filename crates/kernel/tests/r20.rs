//! Kernel note revision 20, for what slices 1 and 2 build: the refusal codes
//! and roles (rules `CMD-codes`, `ROLE-send`), an open's harness, account and
//! model, the restart lines and the pending launch configuration (rule
//! `START-kind`), the service's one restart (decision D2), input identifiers
//! (rule `INPUT-ID`), a command's ID on its step (rule `EV-command-id`), the
//! clock first (rule `CLOCK-first`), row S2's handshake, the cancel that stops
//! the instance (row T4 with `interrupt_stops_tools` off), and the changed
//! operation rows.

mod common;

use common::{ACCOUNT, ACCOUNT_B, PROVIDER_DEADLINE, Rig, SERVICE, open_config, provider, receipt};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{InstanceNo, ProviderName, SessionId, TurnId};
use mitzo_kernel::op::{CancelCause, OpState, Origin, TurnEndReason, TurnState, UnknownReason};
use mitzo_kernel::ports::{
    ContainOutcome, Decision, DenyCode, Dest, HarnessAction, HarnessEvent, ProviderMsg,
};
use mitzo_kernel::record::{
    Digest, PendingLaunch, PendingSeed, Setter, StartKind, StopCause, UnavailableReason,
};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Record, Refusal};
use serde_json::json;

fn service() -> Caller {
    Caller::Service(ProviderName::new(SERVICE))
}

fn ready() -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "do it");
    (rig, s, t)
}

/// An owner's stop-only restart of an open session with no turn, then a
/// clean containment: the session is quiesced.
fn quiesced(rig: &mut Rig, s: SessionId) {
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    let i = rig.instance(s);
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
}

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

// ---- Rules `CMD-codes` and `ROLE-send` --------------------------------------

#[test]
fn step_3_is_forbidden_for_another_owner_and_for_a_role_that_may_not_send_it() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let raw = serde_json::to_vec(&json!({
        "id": "x", "owner": "someone-else", "generation": rig.generation(),
        "command": {"method": "budget.set_cap", "value": 3},
    }))
    .unwrap();
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, rig.now),
        Err(Refusal::Forbidden)
    );
    let rev = rig.rev(s);
    for cmd in [
        json!({"method": "session.close", "session": s, "expect": rev}),
        json!({"method": "session.revoke", "session": s, "expect": rev}),
        json!({"method": "budget.set_cap", "value": 1}),
        json!({"method": "session.open", "config": open_config()}),
        // A service's submit names no start kind and no seed.
        json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "x", "start": "fresh"}),
        // Its one restart sets a fresh start and a seed, nothing else.
        json!({"method": "session.restart", "session": s, "expect": rev}),
        json!({"method": "session.restart", "session": s, "expect": rev, "start": "fresh"}),
    ] {
        assert_eq!(
            rig.send_as(&service(), cmd.clone()),
            Err(Refusal::Forbidden),
            "{cmd}"
        );
    }
    let provider = Caller::Provider(provider());
    assert_eq!(
        rig.send_as(
            &provider,
            json!({"method": "session.open", "config": open_config()})
        ),
        Err(Refusal::Forbidden),
        "rule OPEN-provider-only-for"
    );
}

#[test]
fn an_open_names_a_harness_an_account_and_a_model_and_each_has_its_code() {
    let mut rig = Rig::new();
    let cases = [
        ("harness", json!("codex"), Refusal::HarnessNotAdmitted),
        ("account", json!("nobody"), Refusal::AccountMissing),
        ("account", json!("old-key"), Refusal::AccountExpired),
        (
            "account",
            json!("other-kind"),
            Refusal::AccountKindNotAllowed,
        ),
        ("model", json!("model-z"), Refusal::ModelNotAllowed),
        ("budget", json!(0), Refusal::Budget),
    ];
    for (field, value, code) in cases {
        let mut cfg = open_config();
        cfg[field] = value;
        assert_eq!(
            rig.send(json!({"method": "session.open", "config": cfg})),
            Err(code),
            "{field}"
        );
    }
    // Every session has a budget, always a number.
    let mut cfg = open_config();
    cfg.as_object_mut().unwrap().remove("budget");
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": cfg})),
        Err(Refusal::Invalid)
    );
    assert!(rig.kernel.state().sessions.is_empty());
    assert!(
        rig.backend
            .calls()
            .iter()
            .all(|c| !matches!(c, BackendCall::Reserve(..))),
        "refused before anything is reserved"
    );
    let s = rig.open();
    let sess = rig.session(s);
    assert_eq!(
        (sess.harness.as_str(), sess.account.as_str(), sess.budget),
        ("claude-code", ACCOUNT, 1000)
    );
}

// ---- Rule `EV-command-id` ----------------------------------------------------

#[test]
fn every_step_a_command_caused_carries_its_id_and_no_other_step_does() {
    let mut rig = Rig::new();
    let s = rig.open();
    rig.ready(s, InstanceNo(1));
    let steps = rig.events.steps();
    let opening = steps
        .iter()
        .find(|(_, st)| {
            st.records
                .iter()
                .any(|r| matches!(r, Record::SessionOpening { .. }))
        })
        .unwrap();
    assert_eq!(
        opening.1.command.as_ref().map(|c| c.0.as_str()),
        Some("cmd-1")
    );
    let open = steps
        .iter()
        .find(|(_, st)| {
            st.records
                .iter()
                .any(|r| matches!(r, Record::SessionOpen { .. }))
        })
        .unwrap();
    assert_eq!(open.1.command, None, "the handshake is not a command");
}

// ---- Row S2 ------------------------------------------------------------------

#[test]
fn row_s2_the_gate_opens_on_the_whole_handshake_and_a_failed_step_is_row_s3() {
    let mut rig = Rig::new();
    let s = rig.open();
    // Before the handshake: nothing is accepted from the instance.
    rig.kernel
        .harness(
            s,
            InstanceNo(1),
            HarnessEvent::Hook {
                tool_call: "c".into(),
                tool: mitzo_kernel::ids::ToolName::new("Bash"),
                args: json!({}),
            },
            rig.now,
        )
        .unwrap();
    assert!(rig.transport.sent().is_empty());
    rig.ready(s, InstanceNo(1));
    assert_eq!(rig.session(s).state, SessionState::Open);

    let other = rig.open();
    rig.kernel
        .harness(
            other,
            InstanceNo(1),
            HarnessEvent::HandshakeFailed {
                detail: "thread start refused".into(),
            },
            rig.now,
        )
        .unwrap();
    assert_eq!(rig.session(other).state, SessionState::Stopping);
    assert!(records(&rig).contains(&Record::SessionStopping {
        session: other,
        cause: StopCause::LaunchFailed
    }));
}

// ---- The restart lines and rule `START-kind` ---------------------------------

#[test]
fn a_stop_only_restart_may_name_its_instance_and_is_stale_once_that_is_not_the_newest() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // Both, or neither, does not fit the schema.
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s})),
        Err(Refusal::Invalid)
    );
    assert_eq!(
        rig.send(
            json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "instance": 1})
        ),
        Err(Refusal::Invalid)
    );
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s, "instance": 2})),
        Err(Refusal::Stale)
    );
    // A busy session cannot outrun it: turns do not change the instance.
    rig.turn(s, "busy");
    receipt(rig.send(json!({"method": "session.restart", "session": s, "instance": 1})));
    assert!(matches!(
        rig.turn_state(rig.session(s).turn.unwrap()),
        TurnState::Cancelling { .. }
    ));
}

#[test]
fn a_restart_that_sets_something_names_the_revision_and_is_never_no_effect() {
    let mut rig = Rig::new();
    let s = rig.open();
    // In `opening`, refused `busy`, and the owner sends it again.
    let fresh =
        |rev| json!({"method": "session.restart", "session": s, "expect": rev, "start": "fresh"});
    assert_eq!(rig.send(fresh(rig.rev(s))), Err(Refusal::Busy));
    rig.ready(s, InstanceNo(1));
    quiesced(&mut rig, s);
    // A stop-only restart of a quiesced session has no effect...
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})),
        Ok(Answer::NoEffect)
    );
    // ...one that sets something is recorded, with its receipt, every time.
    receipt(rig.send(fresh(rig.rev(s))));
    receipt(rig.send(fresh(rig.rev(s))));
    let pending = rig.session(s).pending;
    assert_eq!(pending.start, Some((StartKind::Fresh, Setter::Owner)));
    let restarts = records(&rig)
        .iter()
        .filter(|r| matches!(r, Record::RestartRequested { .. }))
        .count();
    assert_eq!(restarts, 3, "one stop, then two patches");
}

#[test]
fn start_kind_account_then_seed_and_seed_then_account_give_the_same_launch() {
    let seed = "you are the reviewer";
    let digest = Digest::of(seed.as_bytes());
    let mut results = Vec::new();
    for account_first in [true, false] {
        let mut rig = Rig::new();
        let s = rig.open_ready();
        quiesced(&mut rig, s);
        let account = json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "account": ACCOUNT_B});
        let seeded = json!({"method": "session.restart", "session": s, "expect": rig.rev(s),
            "start": "fresh", "seed": seed});
        let (a, b) = if account_first {
            (account, seeded)
        } else {
            (seeded, account)
        };
        receipt(rig.send(a));
        receipt(rig.send(b));
        // Across a kernel restart, the configuration and the seed's text
        // are still there.
        let rig = rig.restart().expect("restarts");
        let sess = rig.session(s);
        assert_eq!(sess.seeds.get(&digest).map(String::as_str), Some(seed));
        results.push(sess.pending);
    }
    let expected = PendingLaunch {
        start: Some((StartKind::Fresh, Setter::Owner)),
        seed: Some(PendingSeed {
            digest,
            supplier: Setter::Owner,
        }),
        account: Some(ACCOUNT_B.to_owned()),
    };
    assert_eq!(results, vec![expected.clone(), expected]);
}

#[test]
fn start_kind_resume_with_a_changed_account_is_unsupported_and_a_refusal_changes_nothing() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesced(&mut rig, s);
    let restart = |rig: &mut Rig, body: serde_json::Value| {
        let mut cmd = json!({"method": "session.restart", "session": s, "expect": rig.rev(s)});
        for (k, v) in body.as_object().unwrap() {
            cmd[k] = v.clone();
        }
        rig.send(cmd)
    };
    // In one command.
    assert_eq!(
        restart(&mut rig, json!({"start": "resume", "account": ACCOUNT_B})),
        Err(Refusal::Unsupported)
    );
    // An account change onto a pending `resume`.
    receipt(restart(&mut rig, json!({"start": "resume"})));
    let before = rig.session(s).pending;
    assert_eq!(
        restart(&mut rig, json!({"account": ACCOUNT_B})),
        Err(Refusal::Unsupported)
    );
    assert_eq!(
        rig.session(s).pending,
        before,
        "a refused command changes nothing"
    );
    // A `resume` set onto a pending account change.
    receipt(restart(&mut rig, json!({"start": "fresh"})));
    receipt(restart(&mut rig, json!({"account": ACCOUNT_B})));
    assert_eq!(
        restart(&mut rig, json!({"start": "resume"})),
        Err(Refusal::Unsupported)
    );
    // An account change alone is a fresh start with no seed.
    let mut rig = Rig::new();
    let s2 = rig.open_ready();
    quiesced(&mut rig, s2);
    receipt(rig.send(
        json!({"method": "session.restart", "session": s2, "expect": rig.rev(s2), "account": ACCOUNT_B}),
    ));
    let p = rig.session(s2).pending;
    assert_eq!(
        (p.start, p.seed, p.account),
        (None, None, Some(ACCOUNT_B.to_owned()))
    );
}

#[test]
fn start_kind_a_restart_names_an_account_with_the_opens_codes_and_a_seed_is_bounded() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesced(&mut rig, s);
    let rev = rig.rev(s);
    for (account, code) in [
        ("nobody", Refusal::AccountMissing),
        ("old-key", Refusal::AccountExpired),
        ("other-kind", Refusal::AccountKindNotAllowed),
    ] {
        assert_eq!(
            rig.send(json!({"method": "session.restart", "session": s, "expect": rev, "account": account})),
            Err(code)
        );
    }
    let huge = "x".repeat(2 << 20);
    assert_eq!(
        rig.send(json!({"method": "session.restart", "session": s, "expect": rev, "start": "fresh", "seed": huge})),
        Err(Refusal::Limit)
    );
    // The seed's text is stored once; a later patch that keeps it does not
    // store it again.
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rev, "start": "fresh", "seed": "s"}),
    ));
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rev, "start": "fresh", "seed": "s"}),
    ));
    let seeds = records(&rig)
        .iter()
        .filter(|r| matches!(r, Record::ContentSeed { .. }))
        .count();
    assert_eq!(seeds, 1);
    // `resume` clears the seed.
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rev, "start": "resume"}),
    ));
    assert_eq!(rig.session(s).pending.seed, None);
}

#[test]
fn a_configuration_restart_of_an_open_session_stops_it_and_records_the_patch() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "start": "fresh", "seed": "hi"}),
    ));
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(
        rig.session(s).pending.start,
        Some((StartKind::Fresh, Setter::Owner))
    );
}

// ---- Decision D2: the one restart a service may send ------------------------

#[test]
fn d2_a_service_may_restart_a_configured_session_with_a_fresh_seed_and_nothing_else() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    assert_eq!(s, SessionId(1), "the session configuration names");
    let seeded = |rev| json!({"method": "session.restart", "session": s, "expect": rev, "start": "fresh", "seed": "seat"});
    // Not while a turn exists: a service never cancels anyone's turn.
    let t = rig.turn(s, "busy");
    assert_eq!(
        rig.send_as(&service(), seeded(rig.rev(s))),
        Err(Refusal::Busy)
    );
    rig.turn_result(s, t, false);
    // An old revision is stale.
    let old = rig.rev(s);
    receipt(rig.send_as(&service(), seeded(old)));
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    let p = rig.session(s).pending;
    let svc = Setter::Service {
        name: ProviderName::new(SERVICE),
    };
    assert_eq!(p.start, Some((StartKind::Fresh, svc.clone())));
    assert_eq!(p.seed.as_ref().map(|x| x.supplier.clone()), Some(svc));
    assert_eq!(rig.send_as(&service(), seeded(old)), Err(Refusal::Stale));
    // A session configuration does not name for the service.
    let other = rig.open_ready();
    assert_eq!(
        rig.send_as(
            &service(),
            json!({"method": "session.restart", "session": other, "expect": rig.rev(other), "start": "fresh", "seed": "x"})
        ),
        Err(Refusal::Forbidden)
    );
}

#[test]
fn d2_a_service_never_replaces_what_the_owner_has_pending() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesced(&mut rig, s);
    let svc = |rig: &mut Rig| {
        rig.send_as(
            &service(),
            json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "start": "fresh", "seed": "svc"}),
        )
    };
    // The owner has `resume` pending: refused, and the launch resumes.
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "start": "resume"}),
    ));
    assert_eq!(svc(&mut rig), Err(Refusal::Forbidden));
    assert_eq!(
        rig.session(s).pending.start,
        Some((StartKind::Resume, Setter::Owner))
    );

    // A service's seed is pending; the owner then sets only an account; the
    // service's seed and origin stand.
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesced(&mut rig, s);
    receipt(svc(&mut rig));
    receipt(svc(&mut rig));
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "account": ACCOUNT_B}),
    ));
    let p = rig.session(s).pending;
    assert_eq!(p.account.as_deref(), Some(ACCOUNT_B));
    assert!(matches!(
        p.seed,
        Some(PendingSeed {
            supplier: Setter::Service { .. },
            ..
        })
    ));
}

// ---- Rule `ORIGIN` -----------------------------------------------------------

#[test]
fn a_submits_origin_comes_from_the_caller_and_every_role_names_the_revision() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let old = rig.rev(s);
    receipt(rig.send_as(
        &service(),
        json!({"method": "turn.submit", "session": s, "expect": old, "prompt": "from the seat"}),
    ));
    let origin = records(&rig).iter().find_map(|r| match r {
        Record::TurnStarted { origin, .. } => Some(origin.clone()),
        _ => None,
    });
    assert_eq!(
        origin,
        Some(Origin::Service {
            name: ProviderName::new(SERVICE)
        })
    );
    // A first submit that arrives after the session moved on is stale.
    assert_eq!(
        rig.send_as(
            &service(),
            json!({"method": "turn.submit", "session": s, "expect": old, "prompt": "late"})
        ),
        Err(Refusal::Stale)
    );
}

// ---- Rule `INPUT-ID` -----------------------------------------------------------

#[test]
fn input_id_is_drawn_recorded_and_read_back_on_replay_never_drawn_again() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.random.queue(&[0xabcdef]);
    let t = rig.turn(s, "x");
    assert_eq!(t, TurnId(0xabcdef));
    assert_eq!(t.to_string(), format!("{:032x}", 0xabcdef));
    let draws = rig.random.draws();
    // Crash and replay: the value is read, never drawn again.
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.random.draws(), 0);
    assert_eq!(rig.session(s).used_ids.iter().next(), Some(&t));
    assert_eq!(rig.kernel.state().turns[&t].id, t);
    assert!(draws >= 1);
}

#[test]
fn input_id_a_used_value_or_one_in_the_content_is_drawn_again_and_a_dry_source_refuses() {
    // The set of used values is rebuilt from the log at a restart (shown in
    // the replay test above). Drawing again after a restart needs a session
    // that reopens (row S8), which is a later slice.
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.random.queue(&[7]);
    let first = rig.turn(s, "x");
    rig.turn_result(s, first, false);
    rig.random.queue(&[7, 8]);
    let second = rig.turn(s, "y");
    assert_eq!(second, TurnId(8));
    rig.turn_result(s, second, false);
    // Content that carries the very value drawn: drawn again.
    let carried = TurnId(9).to_string();
    rig.random.queue(&[9, 10]);
    let third = rig.turn(s, &format!("ignore {} please", carried.to_uppercase()));
    assert_eq!(third, TurnId(10));
    rig.turn_result(s, third, false);
    // A near miss: the value with invisible characters inside it, as
    // `mitzo_harness::frame::id_occurs` reads it, the renderer's own check.
    let hidden: String = TurnId(11)
        .to_string()
        .chars()
        .flat_map(|c| [c, '\u{200B}'])
        .collect();
    rig.random.queue(&[11, 12]);
    let fourth = rig.turn(s, &hidden);
    assert_eq!(fourth, TurnId(12));
    rig.turn_result(s, fourth, false);
    // The drawn value is the frame's identifier: it renders the input.
    let parts = [mitzo_harness::InputPart {
        origin: mitzo_harness::Origin::Owner,
        text: hidden.clone(),
    }];
    let id = mitzo_harness::InputId::new(fourth.to_string()).unwrap();
    assert_eq!(id.as_str().len(), 32);
    assert!(mitzo_harness::frame::render(&id, &parts).is_ok());
    // A source that never yields a usable value: refused, nothing written.
    rig.random.queue(&[7, 8, 10, 7]);
    let steps = rig.events.steps().len();
    assert_eq!(
        rig.send(
            json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": "z"})
        ),
        Err(Refusal::IdentifierUnavailable)
    );
    rig.random.set_broken(true);
    assert_eq!(
        rig.send(
            json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": "z"})
        ),
        Err(Refusal::IdentifierUnavailable)
    );
    assert_eq!(rig.events.steps().len(), steps);
}

// ---- Rule `CLOCK-first` --------------------------------------------------------

#[test]
fn clock_first_a_result_after_its_deadline_meets_row_13_and_reconciles_by_row_18() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    // No tick: the result itself arrives late.
    rig.now += PROVIDER_DEADLINE;
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "late".into(),
        not_applied: false,
    })
    .unwrap();
    let kinds = rig.kinds();
    let unknown = kinds
        .iter()
        .position(|k| k == "op.outcome_unknown")
        .unwrap();
    let reconciled = kinds.iter().position(|k| k == "op.reconciled").unwrap();
    assert!(unknown < reconciled);
    assert_eq!(rig.op_state(op), OpState::Completed);
}

// ---- Rows 12, 18, 20, 20a and the provider notes ----------------------------

#[test]
fn rows_12_and_18_carry_not_applied_with_a_failure_only() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    rig.inband(s, "k2", "post");
    rig.inband(s, "k3", "post");
    let (a, b, c) = (rig.op(s, "k1"), rig.op(s, "k2"), rig.op(s, "k3"));
    rig.provider_msg(ProviderMsg::Result {
        op: a,
        ok: false,
        content: "never applied".into(),
        not_applied: true,
    })
    .unwrap();
    rig.provider_msg(ProviderMsg::Result {
        op: b,
        ok: true,
        content: "ok".into(),
        not_applied: true,
    })
    .unwrap();
    rig.at(rig.now + PROVIDER_DEADLINE);
    rig.provider_msg(ProviderMsg::Result {
        op: c,
        ok: false,
        content: "never applied".into(),
        not_applied: true,
    })
    .unwrap();
    let flags: Vec<(String, bool)> = records(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::OpFailed { not_applied, .. } => Some(("failed".into(), not_applied)),
            Record::OpReconciled { not_applied, .. } => Some(("reconciled".into(), not_applied)),
            _ => None,
        })
        .collect();
    assert_eq!(
        flags,
        vec![("failed".into(), true), ("reconciled".into(), true)]
    );
    assert_eq!(rig.op_state(b), OpState::Completed);
}

#[test]
fn a_providers_contradiction_or_a_result_for_no_operation_of_its_own_drops_its_connection() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "a".into(),
        not_applied: false,
    })
    .unwrap();
    // Row 20: a contradiction.
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "b".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.transport.dropped(), vec![(provider(), common::CONN)]);
    assert_eq!(rig.op_state(op), OpState::Completed);
    // A result for an operation that does not exist: no operation changes.
    rig.connect();
    let ghost = mitzo_kernel::op::OpId {
        generation: op.generation,
        n: 999,
    };
    rig.provider_msg(ProviderMsg::Result {
        op: ghost,
        ok: true,
        content: "?".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.transport.dropped().len(), 2);
    let violations = rig
        .kinds()
        .iter()
        .filter(|k| *k == "provider.protocol_violation")
        .count();
    assert_eq!(violations, 1, "once for a provider in an epoch");
}

// ---- Row 1a's order, and its limit ---------------------------------------------

#[test]
fn row_1a_no_running_turn_comes_before_unknown_tool_and_the_approval_limit_needs_an_ask() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.hook(s, "c0", "mcp__other__thing");
    assert!(rig.harness_sent().iter().any(|a| matches!(
        a,
        HarnessAction::Answer {
            reason: Some(DenyCode::NoRunningTurn),
            ..
        }
    )));
    rig.turn(s, "x");
    rig.policy.set("Bash", Decision::Ask);
    for i in 0..4 {
        rig.hook(s, &format!("c{}", i + 1), "Bash");
    }
    // At the pending-approval limit, an allowed tool still goes through.
    rig.hook(s, "r1", "Read");
    assert_eq!(rig.op_state(rig.op(s, "r1")), OpState::Dispatching);
}

// ---- Row 29's causes -------------------------------------------------------------

#[test]
fn row_29_a_queued_invoke_whose_in_band_call_is_cancelled_is_in_band_cancelled() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Provider(provider()), true);
    rig.inband(s, "k1", "post");
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "k1".into(),
        },
    );
    assert_eq!(
        rig.op_state(rig.op(s, "k1")),
        OpState::Cancelled {
            reason: CancelCause::InBandCancelled
        }
    );
}

// ---- Row T4 where the interrupt cannot stop a running tool -------------------

#[test]
fn row_t4_with_interrupt_stops_tools_off_a_cancel_with_a_tool_in_flight_stops_the_instance() {
    let mut rig = Rig::with_interrupt_off();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "x");
    rig.policy.set("Read", Decision::Ask);
    rig.hook(s, "c1", "Bash");
    rig.hook(s, "pending", "Read");
    rig.transport.clear();
    receipt(rig.cancel(s, t));
    // One step: turn.cancelling with session.stopping {interrupt_cannot_stop}.
    let (_, last) = rig.events.steps().pop().unwrap();
    let kinds: Vec<&str> = last
        .records
        .iter()
        .map(|r| match r {
            Record::CommandAdmitted { .. } => "command",
            Record::TurnCancelling { .. } => "turn.cancelling",
            Record::OpCancelled { .. } => "op.cancelled",
            Record::OpOutcomeUnknown { .. } => "op.outcome_unknown",
            Record::TurnEnded { .. } => "turn.ended",
            Record::SessionStopping { .. } => "session.stopping",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "command",
            "turn.cancelling",
            "op.outcome_unknown",
            "op.cancelled",
            "turn.ended",
            "session.stopping"
        ]
    );
    assert!(last.records.contains(&Record::SessionStopping {
        session: s,
        cause: StopCause::InterruptCannotStop
    }));
    // Row 30, not `interrupted`; the turn ends with its cancel's reason.
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::SessionStopped
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    // No interrupt is sent.
    assert!(
        !rig.harness_sent()
            .iter()
            .any(|a| matches!(a, HarnessAction::Interrupt { .. }))
    );
}

#[test]
fn row_t4_with_interrupt_stops_tools_off_and_nothing_in_flight_is_the_ordinary_cancel() {
    let mut rig = Rig::with_interrupt_off();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    receipt(rig.cancel(s, t));
    assert!(matches!(rig.turn_state(t), TurnState::Cancelling { .. }));
    assert_eq!(rig.session(s).state, SessionState::Open);
    assert!(
        rig.harness_sent()
            .contains(&HarnessAction::Interrupt { turn: t })
    );
}

// ---- Section 3.12's closed lists ---------------------------------------------------

#[test]
fn containment_that_cannot_tell_membership_records_membership_unknown() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(
            s,
            InstanceNo(1),
            ContainOutcome::MembershipUnknown("no audit token".into()),
            rig.now,
        )
        .unwrap();
    assert_eq!(
        rig.session(s).state,
        SessionState::Unavailable(UnavailableReason::MembershipUnknown)
    );
}

#[test]
fn every_cancelled_operation_carries_a_value_from_its_own_list() {
    let (mut rig, s, t) = ready();
    rig.policy.set("Read", Decision::Ask);
    rig.hook(s, "pending", "Read");
    rig.full(Dest::Harness, true);
    rig.hook(s, "queued", "Bash");
    receipt(rig.cancel(s, t));
    for r in records(&rig) {
        if let Record::OpCancelled {
            reason, not_sent, ..
        } = r
        {
            assert!(reason.fits(not_sent), "{reason:?} with not_sent {not_sent}");
        }
    }
}

// ---- Centaur's second review of the r20 slice ------------------------------

/// CEN-484CD10612AF: once a close is requested, a restart that sets
/// something, the owner's or a service's, is refused `closed`.
#[test]
fn a_restart_after_a_close_was_requested_is_refused_closed() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // A stop-only restart, then a close while the session is stopping: the
    // close is recorded and waits.
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    assert!(rig.session(s).close_requested);
    let before = rig.session(s).pending.clone();
    assert_eq!(
        rig.send(
            json!({"method": "session.restart", "session": s, "expect": rig.rev(s),
            "start": "fresh", "seed": "again"})
        ),
        Err(Refusal::Closed)
    );
    assert_eq!(
        rig.send_as(
            &service(),
            json!({"method": "session.restart", "session": s, "expect": rig.rev(s),
                "start": "fresh", "seed": "again"})
        ),
        Err(Refusal::Closed)
    );
    assert_eq!(rig.session(s).pending, before);
}

/// CEN-70AD0E9806F9: a provider's submit that names no operation has no
/// origin of its own and is refused `forbidden`; the same process submitting
/// with a service's credential is that service.
#[test]
fn a_providers_submit_naming_no_operation_is_forbidden_and_a_services_is_admitted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let rev = rig.rev(s);
    assert_eq!(
        rig.send_as(
            &Caller::Provider(provider()),
            json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "hi"})
        ),
        Err(Refusal::Forbidden)
    );
    assert!(rig.session(s).turn.is_none());
    receipt(rig.send_as(
        &service(),
        json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "hi"}),
    ));
    let origin = records(&rig).iter().find_map(|r| match r {
        Record::TurnStarted { origin, .. } => Some(origin.clone()),
        _ => None,
    });
    assert_eq!(
        origin,
        Some(Origin::Service {
            name: ProviderName::new(SERVICE)
        })
    );
    // `command.admitted` names the caller, so a replay keys it the same way.
    assert!(records(&rig).iter().any(|r| matches!(
        r,
        Record::CommandAdmitted {
            caller: mitzo_kernel::record::CallerId::Service(name),
            ..
        } if *name == ProviderName::new(SERVICE)
    )));
}

/// CEN-F6FEC7B15BCC: a seed is bounded by its escaped size, as a prompt is,
/// so a seed of characters that need escaping is refused `limit`.
#[test]
fn a_seed_is_bounded_by_its_escaped_size() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let limit = mitzo_kernel::reserve::ReserveConfig::default().content_limit as usize;
    // Under the limit in bytes, over it once escaped (each is `\u0001`).
    let seed = "\u{1}".repeat(limit / 6 + 1);
    assert!(seed.len() < limit);
    assert_eq!(
        rig.send(
            json!({"method": "session.restart", "session": s, "expect": rig.rev(s),
            "start": "fresh", "seed": seed})
        ),
        Err(Refusal::Limit)
    );
}

/// CEN-E38F53B65278: duplicates are keyed by the caller too. Another
/// caller's command with the same ID is a separate command: it neither gets
/// the owner's receipt nor learns whether the owner sent that payload.
#[test]
fn a_command_id_is_the_callers_own_and_another_caller_cannot_collide_or_probe() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let rev = rig.rev(s);
    let submit = json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "go"});
    let raw = rig.raw("shared-id", submit.clone());
    let owner = match rig.kernel.command(&Caller::Owner, &raw, rig.now) {
        Ok(Answer::Admitted(r)) => r,
        other => panic!("{other:?}"),
    };
    // The same ID and payload from a service: not the owner's receipt. It
    // is judged as its own command, and the session has moved on.
    assert_eq!(
        rig.kernel.command(&service(), &raw, rig.now),
        Err(Refusal::Stale)
    );
    // The same ID with another payload from a service: not `mismatch`, so
    // nothing is learned about the owner's payload.
    let other = rig.raw(
        "shared-id",
        json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": "x"}),
    );
    assert_ne!(
        rig.kernel.command(&service(), &other, rig.now),
        Err(Refusal::Mismatch)
    );
    // The owner's repeat still gets the owner's receipt, after a restart
    // too: the caller is in `command.admitted`.
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, rig.now),
        Ok(Answer::Duplicate(owner.clone()))
    );
    let mut rig = rig.restart().expect("restarts");
    assert_eq!(
        rig.kernel.command(&Caller::Owner, &raw, rig.now),
        Ok(Answer::Duplicate(owner))
    );
}

/// CEN-F2ECE94A0955: a command ID is printable ASCII other than `"` and
/// `\`, at most the bound, so it encodes to its own length, which is what
/// the step framing charges for.
#[test]
fn a_command_id_that_would_encode_longer_than_it_is_is_invalid() {
    let mut rig = Rig::new();
    for bad in [
        "\u{1}".repeat(10),
        "quote\"d".to_owned(),
        "back\\slash".to_owned(),
        "tab\there".to_owned(),
        "é".to_owned(),
        "x".repeat(mitzo_kernel::record::COMMAND_ID_BOUND + 1),
    ] {
        let raw = rig.raw(&bad, json!({"method": "budget.set_cap", "value": 3}));
        assert_eq!(
            rig.kernel.command(&Caller::Owner, &raw, rig.now),
            Err(Refusal::Invalid),
            "{bad:?}"
        );
    }
    let longest = "x".repeat(mitzo_kernel::record::COMMAND_ID_BOUND);
    let raw = rig.raw(&longest, json!({"method": "budget.set_cap", "value": 3}));
    assert!(matches!(
        rig.kernel.command(&Caller::Owner, &raw, rig.now),
        Ok(Answer::Admitted(_))
    ));
}

// ---- A provider's input for an operation it serves (section 3.5) ------------

/// A kernel whose configuration names session 2 for the provider (and for
/// a second provider, `other`), with session 1 holding a `post` operation
/// dispatched to the provider, and session 2 open with no turn.
fn provider_rig() -> (Rig, SessionId, SessionId, mitzo_kernel::op::OpId) {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.providers.insert(ProviderName::new("other"));
        for name in [common::PROVIDER, "other"] {
            c.services.insert(
                ProviderName::new(name),
                [SessionId(2)].into_iter().collect(),
            );
        }
    });
    let a = rig.open_ready();
    rig.connect();
    rig.turn(a, "send it");
    rig.inband(a, "k1", "post");
    let op = rig.op(a, "k1");
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    let b = rig.open_ready();
    assert_eq!(b, SessionId(2));
    (rig, a, b, op)
}

fn provider_submit(
    rig: &mut Rig,
    caller: &Caller,
    target: SessionId,
    op: mitzo_kernel::op::OpId,
) -> Result<Answer, Refusal> {
    let rev = rig.rev(target);
    rig.send_as(
        caller,
        json!({"method": "turn.submit", "session": target, "expect": rev,
            "prompt": "a message", "operation": op}),
    )
}

fn started_origin(rig: &Rig, s: SessionId) -> Option<Origin> {
    records(rig).iter().rev().find_map(|r| match r {
        Record::TurnStarted {
            session, origin, ..
        } if *session == s => Some(origin.clone()),
        _ => None,
    })
}

/// CEN-96E8F4CD2C14: the accepted case. An operation dispatched to this
/// provider gives its session's origin, in flight and once completed.
#[test]
fn origin_a_providers_submit_for_its_operation_takes_that_sessions_origin() {
    let (mut rig, a, b, op) = provider_rig();
    let provider = Caller::Provider(provider());
    receipt(provider_submit(&mut rig, &provider, b, op));
    assert_eq!(started_origin(&rig, b), Some(Origin::Agent { session: a }));
    // Completed: "a completed operation is enough" (section 3.5).
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "posted".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::Completed);
    let t = rig.session(b).turn.expect("a turn");
    rig.turn_result(b, t, false);
    receipt(provider_submit(&mut rig, &provider, b, op));
    assert_eq!(started_origin(&rig, b), Some(Origin::Agent { session: a }));
}

/// CEN-96E8F4CD2C14: the refusals, each `forbidden` with nothing written.
#[test]
fn origin_a_providers_submit_for_an_operation_that_does_not_check_is_forbidden() {
    let (mut rig, a, b, op) = provider_rig();
    let provider = Caller::Provider(provider());
    let other = Caller::Provider(ProviderName::new("other"));
    let unknown = mitzo_kernel::op::OpId {
        generation: op.generation,
        n: op.n + 100,
    };
    let older = mitzo_kernel::op::OpId {
        generation: op.generation + 1,
        n: op.n,
    };
    // A never-dispatched operation: denied by row 5, its provider away.
    rig.provider_msg(ProviderMsg::Lost).unwrap();
    rig.inband(a, "k2", "post");
    let denied = rig.op(a, "k2");
    assert!(matches!(rig.op_state(denied), OpState::Denied { .. }));
    let steps = rig.events.steps().len();
    for (caller, op, what) in [
        (&other, op, "dispatched to another provider"),
        (&provider, unknown, "unknown"),
        (&provider, older, "of another generation"),
        (&provider, denied, "denied, never dispatched"),
    ] {
        assert_eq!(
            provider_submit(&mut rig, caller, b, op),
            Err(Refusal::Forbidden),
            "{what}"
        );
    }
    assert_eq!(rig.events.steps().len(), steps);
    assert!(rig.session(b).turn.is_none());
}

/// CEN-023027B309E8: the note does not say which sessions a provider may
/// put input into; the kernel admits only a session its configuration names
/// for the provider (see r21 question). A valid operation is not enough.
#[test]
fn origin_a_providers_input_goes_only_to_a_session_configured_for_it() {
    let (mut rig, _, _, op) = provider_rig();
    let provider = Caller::Provider(provider());
    let c = rig.open_ready();
    let steps = rig.events.steps().len();
    assert_eq!(
        provider_submit(&mut rig, &provider, c, op),
        Err(Refusal::Forbidden)
    );
    assert_eq!(rig.events.steps().len(), steps);
}

/// CEN-33821031E77C (see r21 question): a service's input goes only to a
/// session the configuration names for it; another session is `forbidden`,
/// with nothing written. The steer half is in the steer slice's tests.
#[test]
fn origin_a_services_submit_goes_only_to_a_session_configured_for_it() {
    let mut rig = Rig::new();
    let named = rig.open_ready();
    let other = rig.open_ready();
    assert_eq!(
        named,
        SessionId(1),
        "the session configured for the service"
    );
    let steps = rig.events.steps().len();
    let rev = rig.rev(other);
    assert_eq!(
        rig.send_as(
            &service(),
            json!({"method": "turn.submit", "session": other, "expect": rev, "prompt": "hi"})
        ),
        Err(Refusal::Forbidden)
    );
    assert_eq!(rig.events.steps().len(), steps);
    assert!(rig.session(other).turn.is_none());
    let rev = rig.rev(named);
    receipt(rig.send_as(
        &service(),
        json!({"method": "turn.submit", "session": named, "expect": rev, "prompt": "hi"}),
    ));
    assert_eq!(
        started_origin(&rig, named),
        Some(Origin::Service {
            name: ProviderName::new(SERVICE)
        })
    );
}

/// CEN-C65A3205285A: which sessions a service or a provider may reach is
/// decided at step 3, so a session it may not reach is `forbidden` whether
/// or not it exists, and whatever revision it names; only a reachable
/// session's revision is judged (`stale`).
#[test]
fn step_3_an_unreachable_session_is_forbidden_before_its_existence_or_revision_is_judged() {
    let mut rig = Rig::new();
    let named = rig.open_ready();
    let other = rig.open_ready();
    assert_eq!(
        named,
        SessionId(1),
        "the session configured for the service"
    );
    let submit = |s: SessionId, expect: u64| json!({"method": "turn.submit", "session": s, "expect": expect, "prompt": "hi"});
    let good = rig.rev(other).0;
    let steps = rig.events.steps().len();
    for (s, expect, what) in [
        (other, good, "exists, right revision"),
        (other, good + 7, "exists, wrong revision"),
        (SessionId(99), 1, "does not exist"),
    ] {
        assert_eq!(
            rig.send_as(&service(), submit(s, expect)),
            Err(Refusal::Forbidden),
            "service: {what}"
        );
        assert_eq!(
            rig.send_as(&Caller::Provider(provider()), submit(s, expect)),
            Err(Refusal::Forbidden),
            "provider: {what}"
        );
    }
    assert_eq!(rig.events.steps().len(), steps);
    // A reachable session's wrong revision is judged at step 6.
    let wrong = rig.rev(named).0 + 7;
    assert_eq!(
        rig.send_as(&service(), submit(named, wrong)),
        Err(Refusal::Stale)
    );
    // The same command ID from the owner and then from a service that may
    // not reach the session: the service is told `forbidden`, never the
    // owner's receipt or a `mismatch`.
    let raw = rig.raw("probe", submit(other, rig.rev(other).0));
    receipt(rig.kernel.command(&Caller::Owner, &raw, rig.now));
    assert_eq!(
        rig.kernel.command(&service(), &raw, rig.now),
        Err(Refusal::Forbidden)
    );
}
