//! Section 4.7: the session's network grant. The open makes it from the
//! installation's configuration, reduced by rule `GRANT-ruleset`;
//! `session.opening` records it with each repository's numeric ID; every
//! launch asks the custodian for the GitHub block with that grant. A session
//! whose manifest names no network profile has none of it.

mod common;

use common::{
    ACCOUNT, ACCOUNT_KIND, APP, APP_LABEL, INSTALLATION, PROVIDER, REPO_READ, REPO_REDUCED,
    REPO_WRITE, ROOMY, Rig, SERVICE, config, network, open_config, provider, receipt, with_network,
};
use mitzo_journal::FailStop;
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{
    BackendCall, FakeBackend, FakeRandom, FakeScript, FakeTransport, Recorder,
};
use mitzo_kernel::ids::{InstanceNo, SessionId, ToolName};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::network::{AppId, GITHUB_APP_TOKEN, NetworkGrant, Permission, RepositoryId};
use mitzo_kernel::ports::{Account, ContainOutcome, CredentialProfile, HarnessEvent};
use mitzo_kernel::record::{Admitted, StopCause};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Caller, Config, Kernel, OPEN_CHOICES_ROOM, Ports, Record, Refusal, StartError};
use serde_json::json;

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

/// The grant each `session.opening` of `s` recorded, by instance.
fn openings(rig: &Rig, s: SessionId) -> Vec<(InstanceNo, Option<NetworkGrant>)> {
    records(rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::SessionOpening {
                session,
                instance,
                network,
                ..
            } if session == s => Some((instance, network.map(|n| *n))),
            _ => None,
        })
        .collect()
}

/// The label, kind and profile of each `relay.credential_issued` of `s`.
fn issued(rig: &Rig, s: SessionId) -> Vec<(String, String, CredentialProfile)> {
    records(rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::CredentialIssued {
                session,
                label,
                credential_kind,
                profile,
                ..
            } if session == s => Some((label, credential_kind, profile)),
            _ => None,
        })
        .collect()
}

/// The scopes the custodian was asked to issue for, GitHub's only.
fn scopes(rig: &Rig) -> Vec<(SessionId, InstanceNo, Option<NetworkGrant>)> {
    rig.backend
        .issues()
        .into_iter()
        .filter(|r| r.profile == CredentialProfile::Github)
        .map(|r| (r.session, r.instance, r.scope))
        .collect()
}

fn quiesce(rig: &mut Rig, s: SessionId) {
    let i = rig.instance(s);
    let expect = rig.rev(s);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": expect})));
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Quiesced, rig.now)
        .expect("quiesced");
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
}

/// Start again on the same storage with `f`'s configuration, the test App
/// still enrolled.
fn restart(rig: Rig, f: impl FnOnce(&mut Config)) -> Rig {
    let storage = rig.storage.clone();
    let (next_id, now) = (rig.next_id, rig.now);
    drop(rig);
    let mut rig = Rig::start_with_config(storage, f);
    rig.backend.script(|s| {
        s.accounts
            .insert(APP_LABEL.to_owned(), Account::usable("github-app"));
    });
    rig.next_id = next_id;
    rig.now = now;
    rig
}

// ---- What the open records and the custodian is asked for ------------------

#[test]
fn grant_ruleset_the_opening_records_each_repository_by_id_with_its_reduced_permission() {
    let mut rig = Rig::with_network();
    let s = rig.open_ready();
    let recorded = openings(&rig, s);
    assert_eq!(recorded.len(), 1);
    let (InstanceNo(1), Some(grant)) = &recorded[0] else {
        panic!("no grant on instance 1: {recorded:?}")
    };
    assert_eq!((grant.app, grant.installation), (APP, INSTALLATION));
    assert_eq!(grant.permission(REPO_WRITE), Some(Permission::Write));
    assert_eq!(grant.permission(REPO_READ), Some(Permission::Read));
    // Write was asked for, and no check record counts.
    assert_eq!(grant.permission(REPO_REDUCED), Some(Permission::Read));
    assert_eq!(grant.permission(RepositoryId(999)), None);
    // The state every later check reads is what was recorded, and the
    // custodian is asked for exactly that.
    assert_eq!(rig.session(s).network.as_ref(), Some(grant));
    assert_eq!(scopes(&rig), vec![(s, InstanceNo(1), Some(grant.clone()))]);
}

#[test]
fn a_launch_with_a_grant_is_issued_a_model_block_and_a_github_block() {
    let mut rig = Rig::with_network();
    let s = rig.open_ready();
    assert_eq!(
        issued(&rig, s),
        vec![
            (
                ACCOUNT.to_owned(),
                ACCOUNT_KIND.to_owned(),
                CredentialProfile::Model
            ),
            (
                APP_LABEL.to_owned(),
                GITHUB_APP_TOKEN.to_owned(),
                CredentialProfile::Github
            ),
        ]
    );
    let handed = rig.backend.handed();
    assert_eq!(handed.len(), 1);
    let profiles: Vec<_> = handed[0].2.iter().map(|b| b.profile).collect();
    assert_eq!(
        profiles,
        vec![CredentialProfile::Model, CredentialProfile::Github]
    );
    // Section 3.10: the launch's allowance pays for a record of each.
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn a_later_launch_and_a_restarted_kernel_use_the_recorded_grant() {
    let mut rig = Rig::with_network();
    let s = rig.open_ready();
    let grant = rig.session(s).network.expect("a grant");
    quiesce(&mut rig, s);
    let t = rig.turn(s, "again");
    // Only instance 1 records it; the second launch is asked for the same.
    assert_eq!(
        openings(&rig, s),
        vec![(InstanceNo(1), Some(grant.clone())), (InstanceNo(2), None)]
    );
    assert_eq!(
        scopes(&rig).last(),
        Some(&(s, InstanceNo(2), Some(grant.clone())))
    );
    rig.ready(s, InstanceNo(2));
    rig.turn_result(s, t, false);
    // The configuration now has fewer repositories. The session's grant is
    // fixed at its open, so its next launch still uses the recorded one.
    let mut rig = restart(rig, |c| {
        with_network(c);
        if let Some(n) = &mut c.network {
            n.repositories.truncate(1);
        }
    });
    assert_eq!(rig.session(s).network, Some(grant.clone()));
    rig.turn(s, "after the restart");
    assert_eq!(scopes(&rig), vec![(s, InstanceNo(3), Some(grant))]);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- A session with no network ------------------------------------------------

/// A session with no grant records none, asks for no GitHub block and is
/// handed none.
fn has_no_network(rig: &mut Rig) {
    let s = rig.open_ready();
    assert_eq!(openings(rig, s), vec![(InstanceNo(1), None)]);
    assert_eq!(rig.session(s).network, None);
    assert!(scopes(rig).is_empty());
    let handed = rig.backend.handed();
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0].2.len(), 1);
    assert_eq!(handed[0].2[0].profile, CredentialProfile::Model);
}

#[test]
fn a_manifest_that_names_no_network_profile_gives_no_grant_whatever_is_configured() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| c.network = Some(network()));
    has_no_network(&mut rig);
}

#[test]
fn a_manifest_that_names_the_profile_gives_no_grant_with_nothing_configured() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        with_network(c);
        c.network = None;
    });
    has_no_network(&mut rig);
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        with_network(c);
        if let Some(n) = &mut c.network {
            n.repositories.clear();
        }
    });
    has_no_network(&mut rig);
}

#[test]
fn a_recorded_grant_is_issued_nothing_once_its_manifest_names_no_profile() {
    let mut rig = Rig::with_network();
    let s = rig.open_ready();
    let mut rig = restart(rig, |_| {});
    rig.turn(s, "again");
    assert_eq!(rig.session(s).instance, InstanceNo(2));
    assert!(rig.session(s).network.is_some(), "the record stands");
    assert!(scopes(&rig).is_empty(), "and nothing is issued for it");
}

/// The approval a provider's open answers shows no repositories, because an
/// open cannot name them yet.
#[test]
fn a_session_a_provider_opens_is_given_no_network() {
    let mut rig = Rig::with_network();
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "go");
    let child = open_config();
    rig.ev(
        s,
        HarnessEvent::InBand {
            call: "open1".into(),
            tool: ToolName::new("open_session"),
            args: child.clone(),
        },
    );
    let op = rig.op(s, "open1");
    receipt(rig.approve(s, op));
    let opened = receipt(rig.send_as(
        &Caller::Provider(provider()),
        json!({"method": "session.open", "config": child, "opened_for": op}),
    ));
    let Admitted::Opened { session: c } = opened.admitted else {
        panic!("expected an open, got {opened:?}")
    };
    assert_eq!(openings(&rig, c), vec![(InstanceNo(1), None)]);
    assert!(scopes(&rig).iter().all(|(session, ..)| *session == s));
}

// ---- A GitHub block that cannot be used -------------------------------------

#[test]
fn a_github_block_that_fails_stops_the_launch_and_passes_neither_block() {
    type Break = fn(&mut FakeScript);
    let broken: [(&str, Break); 4] = [
        ("the App is not enrolled", |s| {
            s.accounts.remove(APP_LABEL);
        }),
        ("a token with no expiry", |s| s.token_expiry = None),
        ("a token already expired", |s| s.token_expiry = Some(1)),
        // The model block keeps its own kind, so only the other is wrong.
        ("a block of another kind", |s| {
            s.issue_kind = Some(ACCOUNT_KIND.to_owned());
        }),
    ];
    for (what, f) in broken {
        let mut rig = Rig::with_network();
        rig.backend.script(f);
        let s = rig.open();
        assert_eq!(scopes(&rig).len(), 1, "{what}: asked for");
        assert_eq!(rig.session(s).state, SessionState::Stopping, "{what}");
        assert!(
            records(&rig).contains(&Record::SessionStopping {
                session: s,
                cause: StopCause::CredentialUnavailable,
            }),
            "{what}"
        );
        assert!(issued(&rig, s).is_empty(), "{what}: recorded");
        assert!(rig.backend.handed().is_empty(), "{what}: passed");
        let launched = BackendCall::Launch(s, InstanceNo(1));
        assert!(!rig.backend.calls().contains(&launched), "{what}: launched");
    }
}

// ---- A configuration that cannot be used --------------------------------------

/// The test network with one protected ref of `len` more bytes, so that the
/// grant takes as many bytes as a test wants.
fn padded(c: &mut Config, len: usize) {
    with_network(c);
    if let Some(n) = &mut c.network {
        n.repositories.truncate(1);
        n.repositories[0]
            .protected_refs
            .insert(format!("refs/heads/{}", "p".repeat(len)));
    }
}

/// The largest grant a start accepts still leaves room for an owner's open
/// that uses everything the configuration allows it and all the room kept
/// for what it chooses.
#[test]
fn the_largest_grant_a_start_accepts_still_opens_a_session() {
    let accepted = |len: usize| start(|c| padded(c, len)).is_ok();
    let largest = (1..=ReserveConfig::default().record_bound as usize)
        .collect::<Vec<_>>()
        .partition_point(|len| accepted(*len));
    assert!(largest > 0, "no grant of this shape is accepted");
    assert!(!accepted(largest + 1));
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| padded(c, largest));
    rig.backend.script(|s| {
        s.accounts
            .insert(APP_LABEL.to_owned(), Account::usable("github-app"));
    });
    let mut config = open_config();
    config["mode"] = json!("agent");
    config["budget"] = json!(u64::MAX);
    config["grant_expiry"] = json!(u64::MAX);
    // The member's name, its brackets and the path's quotes are paid from
    // the same room as the account's label.
    let taken = ACCOUNT.len() + r#","write_roots":[""]"#.len();
    let root = OPEN_CHOICES_ROOM as usize - taken;
    config["write_roots"] = json!([format!("/{}", "w".repeat(root - 1))]);
    let serves: Vec<_> = [SERVICE, PROVIDER]
        .iter()
        .map(|name| json!({"name": name, "deliver": false, "restart": false}))
        .collect();
    let opened = receipt(rig.send(json!({
        "method": "session.open", "config": config, "serves": serves
    })));
    let Admitted::Opened { session: s } = opened.admitted else {
        panic!("expected an open, got {opened:?}")
    };
    assert!(rig.session(s).network.is_some());
    assert_eq!(scopes(&rig).len(), 1);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

/// An opening over its bound is refused before a port is reserved for it:
/// each write root from far too long down to the first that fits.
#[test]
fn an_open_that_passes_the_records_bound_reserves_nothing() {
    let mut rig = Rig::with_network();
    let mut refused = 0;
    for len in (1..=ReserveConfig::default().record_bound as usize).rev() {
        let mut config = open_config();
        config["write_roots"] = json!([format!("/{}", "w".repeat(len))]);
        match rig.send(json!({"method": "session.open", "config": config})) {
            Err(Refusal::Invalid) => refused += 1,
            Ok(_) => break,
            other => panic!("{len}: {other:?}"),
        }
    }
    assert!(refused > 0);
    let reservations: Vec<_> = rig
        .backend
        .calls()
        .into_iter()
        .filter(|c| matches!(c, BackendCall::Reserve(..) | BackendCall::Unreserve(_)))
        .collect();
    assert!(
        matches!(reservations[..], [BackendCall::Reserve(..)]),
        "{reservations:?}"
    );
}

/// Start a kernel with the test network, changed by `f`.
fn start(f: impl FnOnce(&mut Config)) -> Result<(), StartError> {
    let (backend, handle) = FakeBackend::new();
    let mut cfg = config(ROOMY);
    with_network(&mut cfg);
    f(&mut cfg);
    Kernel::start(
        SimStorage::new(),
        DataDirLock::simulated(),
        FailStop::isolated(),
        cfg,
        Ports {
            custodian: Box::new(handle.custodian()),
            backend: Box::new(backend),
            observer: Box::new(Recorder::default()),
            transport: Box::new(FakeTransport::new().0),
            random: Box::new(FakeRandom::default()),
        },
        1_000,
    )
    .map(|_| ())
}

#[test]
fn a_network_configuration_that_cannot_be_used_stops_the_start() {
    assert!(start(|_| {}).is_ok());
    let no_app = start(|c| {
        if let Some(n) = &mut c.network {
            n.app = AppId(0);
        }
    });
    assert!(matches!(no_app, Err(StartError::Config(_))), "{no_app:?}");
    // More than `session.opening` has room for: refused here, and not at
    // every open.
    let too_many = start(|c| {
        if let Some(n) = &mut c.network {
            let one = n.repositories[0].clone();
            n.repositories = (1..=40)
                .map(|i| {
                    let mut r = one.clone();
                    r.id = RepositoryId(i);
                    r.name = format!("repository-{i}");
                    r
                })
                .collect();
        }
    });
    assert!(
        matches!(too_many, Err(StartError::Config(_))),
        "{too_many:?}"
    );
}
