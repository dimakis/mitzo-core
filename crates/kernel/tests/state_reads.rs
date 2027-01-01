//! Revision 21: the current-state reads (section 3.12, `READ-state`) and
//! the optional policy revision on a submit and a steer (section 3.6, step
//! 6).

mod common;

use std::collections::BTreeSet;

use common::{
    ACCOUNT, ACCOUNT_KIND, HARNESS, Rig, SERVICE, manifest_with, open_config, provider, receipt,
};
use mitzo_kernel::admission::Caller;
use mitzo_kernel::ids::{InstanceNo, PolicyRevision, ProviderName, SessionId, ToolName, TurnId};
use mitzo_kernel::op::{OpState, TurnState};
use mitzo_kernel::ports::{Account, AccountState, Added, AddedBy, Capabilities, HarnessEvent};
use mitzo_kernel::read::{PowerSource, ReadRefusal, SessionFilter};
use mitzo_kernel::record::{Admitted, Mode, Setter, StartKind, UpstreamReason};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Refusal};
use serde_json::json;

fn service(name: &str) -> Caller {
    Caller::Service(ProviderName::new(name))
}

fn submit(rig: &mut Rig, s: SessionId, policy: Option<PolicyRevision>) -> Result<Answer, Refusal> {
    let mut cmd =
        json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": "go"});
    if let Some(p) = policy {
        cmd["expect_policy"] = json!(p);
    }
    rig.send(cmd)
}

fn steering() -> Rig {
    Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.manifests.insert(
            HARNESS.to_owned(),
            manifest_with(Capabilities {
                interrupt_stops_tools: true,
                steering: true,
                resume_across_accounts: false,
            }),
        );
    })
}

fn steer(
    rig: &mut Rig,
    s: SessionId,
    t: TurnId,
    policy: Option<PolicyRevision>,
) -> Result<Answer, Refusal> {
    let mut cmd = json!({"method": "turn.steer", "session": s, "turn": t,
        "instance": rig.instance(s), "text": "also"});
    if let Some(p) = policy {
        cmd["expect_policy"] = json!(p);
    }
    rig.send(cmd)
}

/// The newest durable step's position.
fn last_position(rig: &Rig) -> mitzo_kernel::ids::Position {
    rig.events.steps().last().expect("a step").0
}

// ---- The optional policy revision (section 3.6, step 6) ------------------------

#[test]
fn step_6_a_submit_naming_a_policy_revision_a_mode_change_passed_is_stale() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let decided = rig.session(s).policy;
    let rev = rig.rev(s);
    // A mode change moves the policy revision, not the session revision.
    rig.set_mode(s, Mode::Ask);
    assert_eq!(rig.rev(s), rev);
    assert_ne!(rig.session(s).policy, decided);
    let steps = rig.events.steps().len();
    assert_eq!(submit(&mut rig, s, Some(decided)), Err(Refusal::Stale));
    assert_eq!(rig.events.steps().len(), steps, "a refusal writes nothing");
    // Named and current: admitted. Not named: admitted, as before.
    let now = rig.session(s).policy;
    receipt(submit(&mut rig, s, Some(now)));
    let t = rig.session(s).turn.expect("a turn");
    rig.turn_result(s, t, false);
    receipt(submit(&mut rig, s, None));
}

#[test]
fn step_6_a_steer_naming_a_policy_revision_an_override_change_passed_is_stale() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "go");
    rig.ev(s, HarnessEvent::InputStarted { input: t });
    let decided = rig.session(s).policy;
    receipt(
        rig.send(json!({"method": "session.set_overrides", "session": s,
        "expect_policy": decided, "tools": ["search"]})),
    );
    assert_eq!(steer(&mut rig, s, t, Some(decided)), Err(Refusal::Stale));
    let now = rig.session(s).policy;
    receipt(steer(&mut rig, s, t, Some(now)));
}

// ---- Who may read (section 3.12) --------------------------------------------------

#[test]
fn read_state_the_owner_reads_a_session_as_of_the_newest_step_and_writes_nothing() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "go");
    let steps = rig.events.steps().len();
    let read = rig.kernel.read_session(&Caller::Owner, s).expect("read");
    assert_eq!(rig.events.steps().len(), steps, "a read writes nothing");
    assert_eq!(read.cursor, last_position(&rig));
    let v = read.value;
    let sess = rig.session(s);
    assert_eq!(v.session, s);
    assert_eq!(v.state, SessionState::Open);
    assert_eq!(v.revision, sess.revision);
    assert_eq!(v.instance, InstanceNo(1));
    assert_eq!(v.policy, sess.policy);
    assert_eq!(v.mode, sess.mode);
    assert_eq!(v.budget, 1000);
    assert_eq!(v.spent, 0);
    assert_eq!(v.turn.map(|x| x.turn), Some(t));
    assert!(!v.steer_pending);
    assert!(!v.outcome_unknown && !v.awaiting_approval);
    // The cursor moves with the next step, and only then.
    rig.set_mode(s, Mode::Ask);
    let again = rig.kernel.read_session(&Caller::Owner, s).expect("read");
    assert!(again.cursor > read.cursor);
    assert_eq!(again.cursor, last_position(&rig));
    assert_eq!(again.value.mode, Mode::Ask);
}

#[test]
fn read_state_an_unknown_session_is_unknown_to_the_owner_and_forbidden_to_a_service() {
    let rig = Rig::new();
    assert_eq!(
        rig.kernel.read_session(&Caller::Owner, SessionId(99)),
        Err(ReadRefusal::UnknownSession)
    );
    assert_eq!(
        rig.kernel.read_session(&service(SERVICE), SessionId(99)),
        Err(ReadRefusal::Forbidden)
    );
}

#[test]
fn read_state_a_provider_reads_nothing() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let p = Caller::Provider(provider());
    assert_eq!(rig.kernel.read_session(&p, s), Err(ReadRefusal::Forbidden));
    assert_eq!(
        rig.kernel.read_sessions(&p, SessionFilter::default()),
        Err(ReadRefusal::Forbidden)
    );
    assert_eq!(rig.kernel.read_accounts(&p), Err(ReadRefusal::Forbidden));
    assert_eq!(rig.kernel.read_manifests(&p), Err(ReadRefusal::Forbidden));
    assert!(matches!(
        rig.kernel.read_installation(&p),
        Err(ReadRefusal::Forbidden)
    ));
}

#[test]
fn read_state_installation_accounts_and_manifests_are_the_owners_only() {
    let mut rig = Rig::new();
    let svc = service(SERVICE);
    assert!(matches!(
        rig.kernel.read_installation(&svc),
        Err(ReadRefusal::Forbidden)
    ));
    assert_eq!(rig.kernel.read_accounts(&svc), Err(ReadRefusal::Forbidden));
    assert_eq!(rig.kernel.read_manifests(&svc), Err(ReadRefusal::Forbidden));
}

/// A session the provider side of `mitzo` opened for an approved operation.
fn provider_opened(rig: &mut Rig) -> (SessionId, SessionId) {
    rig.connect();
    let parent = rig.open_ready();
    rig.turn(parent, "go");
    // The operation's arguments are the child's configuration (rule
    // `OPEN-config`).
    let child = open_config();
    rig.ev(
        parent,
        HarnessEvent::InBand {
            call: "open1".into(),
            tool: ToolName::new("open_session"),
            args: child.clone(),
        },
    );
    let op = rig.op(parent, "open1");
    receipt(rig.approve(parent, op));
    let mut cmd = json!({"method": "session.open", "config": child});
    cmd["opened_for"] = json!(op);
    let r = receipt(rig.send_as(&Caller::Provider(provider()), cmd));
    let Admitted::Opened { session } = r.admitted else {
        panic!("opened")
    };
    (parent, session)
}

#[test]
fn read_state_a_service_reads_only_a_session_its_provider_side_opened() {
    let mut rig = Rig::new();
    let (parent, child) = provider_opened(&mut rig);
    let svc = Caller::Service(provider());
    let v = rig.kernel.read_session(&svc, child).expect("its own child");
    assert_eq!(v.value.session, child);
    // The opened-child case is shown with its source.
    let p = v
        .value
        .powers
        .iter()
        .find(|p| p.name == provider())
        .expect("its name");
    assert_eq!(p.deliver, Some(PowerSource::Opened));
    assert_eq!(p.restart, None);
    // Not a session the owner opened, though its input went there.
    assert_eq!(
        rig.kernel.read_session(&svc, parent),
        Err(ReadRefusal::Forbidden)
    );
    // Revision 21: a configured name is not a read either.
    assert_eq!(
        rig.kernel.read_session(&service(SERVICE), SessionId(1)),
        Err(ReadRefusal::Forbidden)
    );
    let listed: Vec<SessionId> = rig
        .kernel
        .read_sessions(&svc, SessionFilter::default())
        .expect("list")
        .value
        .iter()
        .map(|v| v.session)
        .collect();
    assert_eq!(listed, vec![child]);
    let all = rig
        .kernel
        .read_sessions(&Caller::Owner, SessionFilter::default())
        .expect("list")
        .value;
    assert_eq!(all.len(), 2);
}

#[test]
fn read_state_a_pending_seed_is_content_and_a_service_sees_only_who_set_it() {
    let mut rig = Rig::new();
    let (_, child) = provider_opened(&mut rig);
    rig.ready(child, InstanceNo(1));
    receipt(
        rig.send(json!({"method": "session.restart", "session": child,
        "expect": rig.rev(child), "start": "fresh", "seed": "secret plan"})),
    );
    let owner = rig
        .kernel
        .read_session(&Caller::Owner, child)
        .unwrap()
        .value;
    assert_eq!(owner.pending.seed_text.as_deref(), Some("secret plan"));
    assert_eq!(owner.pending.seed_set_by, Some(Setter::Owner));
    assert_eq!(
        owner.pending.start.as_ref().map(|(k, _)| *k),
        Some(StartKind::Fresh)
    );
    let svc = rig
        .kernel
        .read_session(&Caller::Service(provider()), child)
        .unwrap()
        .value;
    assert_eq!(svc.pending.seed_text, None, "content is the owner's");
    assert_eq!(svc.pending.seed_set_by, Some(Setter::Owner));
}

/// Revision 33: the owner reads the whole list with the policy revision a
/// change of it names. A service is not told of it, in either read.
#[test]
fn r33_the_overrides_are_the_owners_to_read() {
    let mut rig = Rig::new();
    let (_, child) = provider_opened(&mut rig);
    let owners = |rig: &Rig| {
        let v = rig.kernel.read_session(&Caller::Owner, child).unwrap();
        (v.value.policy, v.value.overrides)
    };
    let (before, none) = owners(&rig);
    assert_eq!(none, Some(BTreeSet::new()), "a new session allows nothing");
    receipt(
        rig.send(json!({"method": "session.set_overrides", "session": child,
        "expect_policy": before, "tools": ["mail", "post"]})),
    );
    let (after, allowed) = owners(&rig);
    assert!(after > before);
    let both = BTreeSet::from(["mail", "post"].map(ToolName::new));
    assert_eq!(allowed, Some(both));

    let svc = Caller::Service(provider());
    let one = rig.kernel.read_session(&svc, child).unwrap().value;
    assert_eq!(one.overrides, None);
    assert_eq!(one.policy, after);
    let listed = rig
        .kernel
        .read_sessions(&svc, SessionFilter::default())
        .unwrap()
        .value;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].overrides, None);
}

// ---- What the session read shows --------------------------------------------------

#[test]
fn read_state_shows_an_approval_waiting_and_a_steer_pending() {
    let mut rig = steering();
    rig.open_mode = Mode::Agent;
    let s = rig.open_ready();
    let t = rig.turn(s, "go");
    rig.ev(s, HarnessEvent::InputStarted { input: t });
    rig.hook(s, "c1", "Bash");
    assert_eq!(rig.op_state(rig.op(s, "c1")), OpState::AwaitingApproval);
    receipt(steer(&mut rig, s, t, None));
    let v = rig.kernel.read_session(&Caller::Owner, s).unwrap().value;
    assert!(v.awaiting_approval);
    assert!(v.steer_pending);
    assert_eq!(v.turn.map(|x| x.state), Some(TurnState::Running));
}

#[test]
fn read_state_the_list_can_leave_out_final_sessions() {
    let mut rig = Rig::new();
    let a = rig.open_ready();
    let b = rig.open_ready();
    receipt(rig.send(json!({"method": "session.close", "session": a, "expect": rig.rev(a)})));
    rig.kernel
        .containment_returned(
            a,
            InstanceNo(1),
            mitzo_kernel::ports::ContainOutcome::Quiesced,
            rig.now,
        )
        .unwrap();
    assert_eq!(rig.session(a).state, SessionState::Closed);
    let ids = |rig: &Rig, live_only| -> Vec<SessionId> {
        rig.kernel
            .read_sessions(&Caller::Owner, SessionFilter { live_only })
            .unwrap()
            .value
            .iter()
            .map(|v| v.session)
            .collect()
    };
    assert_eq!(ids(&rig, false), vec![a, b]);
    assert_eq!(ids(&rig, true), vec![b]);
}

#[test]
fn read_state_powers_show_the_owners_grants_and_an_all_sessions_grant_with_their_source() {
    let mut rig = Rig::new();
    let granted = rig.open_ready();
    let excluded = rig.open_ready();
    let plain = rig.open_ready();
    let seat = ProviderName::new(SERVICE);
    let powers = |rig: &Rig, s: SessionId| {
        rig.kernel
            .read_session(&Caller::Owner, s)
            .unwrap()
            .value
            .powers
            .into_iter()
            .map(|p| (p.name, p.deliver, p.restart))
            .collect::<Vec<_>>()
    };
    // No grant: no name is listed.
    assert_eq!(powers(&rig, granted), vec![]);
    // The owner's per-session grant: restart only.
    receipt(
        rig.send(json!({"method": "session.serve", "session": granted,
        "name": SERVICE, "deliver": false, "restart": true})),
    );
    assert_eq!(
        powers(&rig, granted),
        vec![(seat.clone(), None, Some(PowerSource::Owner))]
    );
    // An explicit false everywhere excludes that session from the
    // all-sessions grant, so it lists nothing.
    receipt(
        rig.send(json!({"method": "session.serve", "session": excluded,
        "name": SERVICE, "deliver": false, "restart": false})),
    );
    let exp = rig.now + 10_000;
    receipt(
        rig.send(json!({"method": "service.grant_all", "name": SERVICE,
        "deliver": true, "restart": true, "expires_at": exp})),
    );
    // A session with no per-session grant takes both powers from it.
    assert_eq!(
        powers(&rig, plain),
        vec![(
            seat.clone(),
            Some(PowerSource::GrantAll),
            Some(PowerSource::GrantAll)
        )]
    );
    // The owner's recorded values win where set: restart stays the
    // owner's, and the recorded deliver false keeps deliver out.
    assert_eq!(
        powers(&rig, granted),
        vec![(seat.clone(), None, Some(PowerSource::Owner))]
    );
    assert_eq!(powers(&rig, excluded), vec![]);
    // The read agrees with what admission checks.
    for s in [plain, granted, excluded] {
        for p in [
            mitzo_kernel::serve::Power::Deliver,
            mitzo_kernel::serve::Power::Restart,
        ] {
            let read = powers(&rig, s).first().and_then(|(_, d, r)| match p {
                mitzo_kernel::serve::Power::Deliver => *d,
                _ => *r,
            });
            assert_eq!(rig.kernel.state().power(s, &seat, p), read);
        }
    }
    // The grant shows in the installation read, with its powers and expiry.
    let all = rig
        .kernel
        .read_installation(&Caller::Owner)
        .unwrap()
        .value
        .grants_all;
    assert_eq!(all.len(), 1);
    assert_eq!(
        (
            &all[0].name,
            all[0].deliver,
            all[0].restart,
            all[0].expires_at
        ),
        (&seat, true, true, exp)
    );
    // Revoked: gone from both reads; the owner's grant stays.
    receipt(rig.send(json!({"method": "service.revoke_all", "name": SERVICE})));
    assert_eq!(powers(&rig, plain), vec![]);
    assert_eq!(
        powers(&rig, granted),
        vec![(seat, None, Some(PowerSource::Owner))]
    );
    assert!(
        rig.kernel
            .read_installation(&Caller::Owner)
            .unwrap()
            .value
            .grants_all
            .is_empty()
    );
}

#[test]
fn read_state_an_opened_child_shows_its_opener_as_the_source_of_deliver() {
    let mut rig = Rig::new();
    let (_, child) = provider_opened(&mut rig);
    let read = rig
        .kernel
        .read_session(&Caller::Owner, child)
        .unwrap()
        .value;
    assert_eq!(read.powers.len(), 1);
    assert_eq!(read.powers[0].deliver, Some(PowerSource::Opened));
    // Opening a session never gives restart.
    assert_eq!(read.powers[0].restart, None);
}

// ---- The installation, accounts and manifests reads -------------------------------

#[test]
fn read_state_the_installation_read() {
    let mut rig = Rig::new();
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 7})));
    let read = rig.kernel.read_installation(&Caller::Owner).unwrap();
    assert_eq!(read.cursor, last_position(&rig));
    let v = read.value;
    assert_eq!(v.generation, rig.generation());
    assert_eq!(v.epoch, rig.kernel.epoch());
    assert!(v.self_test_passed);
    assert_eq!(v.daily_cap, Some(7));
    assert_eq!(v.day_count, 0);
    assert_eq!(v.reserve_free, rig.kernel.free() - rig.kernel.held());
    // A failed self-test shows.
    let mut rig = rig
        .restart_with(|h| h.script(|s| s.self_test_passes = false))
        .unwrap();
    assert!(
        !rig.kernel
            .read_installation(&Caller::Owner)
            .unwrap()
            .value
            .self_test_passed
    );
}

#[test]
fn read_state_the_accounts_read_is_the_view_of_the_custodian_and_never_a_secret() {
    let mut rig = Rig::new();
    let v = rig.kernel.read_accounts(&Caller::Owner).unwrap().value;
    assert!(v.refreshed);
    let accounts = v.accounts;
    let a = accounts
        .iter()
        .find(|a| a.label == ACCOUNT)
        .expect("listed");
    assert_eq!(a.kind, ACCOUNT_KIND);
    assert_eq!(a.state, AccountState::Usable);
    assert_eq!(a.reason, None);
    assert!(!a.renews);
    let old = accounts.iter().find(|a| a.label == "old-key").unwrap();
    assert_eq!(old.state, AccountState::Expired);
    assert_eq!(old.reason, Some(UpstreamReason::CredentialExpired));
    let shown = format!("{accounts:?}");
    assert!(!shown.contains("fake-value-"), "{shown}");
}

/// Revision 24, `ENROL-key`: the read asks the custodian first, so it shows
/// an account nothing told the kernel of, one removed since, and when and
/// how each was added; and it says when the custodian did not answer.
#[test]
fn read_state_the_accounts_read_asks_the_custodian_first() {
    let mut rig = Rig::new();
    let added = Added {
        at: 1_798_000_000_000,
        by: AddedBy::Client,
    };
    rig.backend.script(|sc| {
        sc.accounts.remove("old-key");
        sc.accounts.insert(
            "phone".into(),
            Account {
                added: Some(added),
                ..Account::usable(ACCOUNT_KIND)
            },
        );
    });
    // A service is refused, and nothing is asked on its behalf.
    let svc = Caller::Service(ProviderName::new("flows"));
    assert_eq!(rig.kernel.read_accounts(&svc), Err(ReadRefusal::Forbidden));
    assert!(!rig.kernel.accounts().contains_key("phone"));

    let v = rig.kernel.read_accounts(&Caller::Owner).unwrap().value;
    assert!(v.refreshed);
    let find = |label: &str| v.accounts.iter().find(|a| a.label == label).unwrap();
    assert_eq!(find("phone").state, AccountState::Usable);
    assert_eq!(find("phone").added, Some(added));
    assert_eq!(find("old-key").state, AccountState::NotEnrolled);
    assert_eq!(find(ACCOUNT).added, None);

    // The custodian does not answer: what was known, marked as such.
    rig.backend.script(|sc| {
        sc.accounts.clear();
        sc.status_fails = true;
    });
    let old = rig.kernel.read_accounts(&Caller::Owner).unwrap().value;
    assert!(!old.refreshed);
    assert_eq!(old.accounts, v.accounts);
    // The next read that is answered is whole again.
    rig.backend.script(|sc| sc.status_fails = false);
    let v = rig.kernel.read_accounts(&Caller::Owner).unwrap().value;
    assert!(v.refreshed);
    assert!(
        v.accounts
            .iter()
            .all(|a| a.state == AccountState::NotEnrolled)
    );
}

#[test]
fn read_state_the_manifests_read() {
    let rig = Rig::new();
    let m = rig.kernel.read_manifests(&Caller::Owner).unwrap().value;
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].harness, HARNESS);
    assert!(m[0].accounts.contains_key(ACCOUNT_KIND));
    assert!(!m[0].prototype);
    assert_eq!(m[0].approval_expiry_ms, common::APPROVAL_EXPIRY);
    // Its Mitzo tools, as the table has them, and no native one.
    let mut mitzo = common::tools();
    for native in ["Bash", "Read", "Edit", "Task"] {
        assert!(mitzo.remove(&ToolName::new(native)).is_some());
    }
    assert!(!mitzo.is_empty());
    assert_eq!(m[0].tools, mitzo);
}

/// Section 4.6 (decision D3): a prototype is marked, the mark is covered by
/// the digest, and the read shows it with the capped approval expiry.
#[test]
fn read_state_the_manifests_read_shows_a_prototype_and_its_capped_expiry() {
    let plain = common::test_manifest(true);
    let marked = plain.clone().prototype();
    assert!(marked.is_prototype());
    assert_ne!(plain.digest(), marked.digest());
    let hold = common::APPROVAL_EXPIRY / 2;
    let rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        let m = mitzo_kernel::ports::Manifest::new(
            common::manifest(),
            plain.accounts().clone(),
            plain.capabilities(),
            plain.tools().clone(),
            hold,
        )
        .prototype();
        c.manifests.insert(HARNESS.to_owned(), m);
    });
    let m = rig.kernel.read_manifests(&Caller::Owner).unwrap().value;
    assert!(m[0].prototype);
    assert_eq!(m[0].approval_expiry_ms, hold);
    assert!(m[0].approval_expiry_by_tool.is_empty());
}

/// Section 3.8: the read shows each tool's own expiry as it applies,
/// capped at the hold, beside the default.
#[test]
fn read_state_the_manifests_read_shows_each_tools_own_expiry_capped() {
    let rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.approval_expiry_by_tool = std::collections::BTreeMap::from([
            (ToolName::new("Bash"), common::APPROVAL_EXPIRY / 4),
            (ToolName::new("post"), common::APPROVAL_EXPIRY * 4),
        ]);
    });
    let m = rig.kernel.read_manifests(&Caller::Owner).unwrap().value;
    assert_eq!(m[0].approval_expiry_ms, common::APPROVAL_EXPIRY);
    assert_eq!(
        m[0].approval_expiry_by_tool,
        std::collections::BTreeMap::from([
            (ToolName::new("Bash"), common::APPROVAL_EXPIRY / 4),
            // The test manifest's hold is the default expiry.
            (ToolName::new("post"), common::APPROVAL_EXPIRY),
        ])
    );
}

#[test]
fn read_state_a_kernel_that_has_gone_fail_stop_answers_read_failed() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    disk.fail_next_write(mitzo_journal::sim::WriteFault::BeforeWrite);
    assert_eq!(
        rig.send(json!({"method": "budget.set_cap", "value": 9})),
        Err(Refusal::StorageFailed)
    );
    assert_eq!(
        rig.kernel.read_session(&Caller::Owner, s),
        Err(ReadRefusal::ReadFailed)
    );
}
