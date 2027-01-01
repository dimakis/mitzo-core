//! Revision 21, section 4.3: the enrolment interface. The open's account
//! checks read the kernel's view of the custodian's `account.status` (R6);
//! the launch's `credential.issue` is the authority. Each issued block is
//! recorded as `relay.credential_issued`, durable **before** it is passed to
//! the relay, and an issue that fails stops the launch at row S3 with the
//! stop cause `credential_unavailable`, with nothing reaching the relay.

mod common;

use common::{ACCOUNT, ACCOUNT_KIND, Rig, open_config, receipt};
use mitzo_journal::sim::{FlushFault, PowerCut, WriteFault};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{CredentialRef, InstanceNo, SessionId};
use mitzo_kernel::op::{TurnEndReason, TurnState};
use mitzo_kernel::ports::{
    Account, AccountState, ContainOutcome, CredentialProfile, FileReason, IssueError,
};
use mitzo_kernel::record::{StopCause, UpstreamReason};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Record, Refusal};
use serde_json::json;

/// Every `relay.credential_issued` in the log, in order.
fn issued(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .filter(|r| matches!(r, Record::CredentialIssued { .. }))
        .collect()
}

/// The causes of every `session.stopping` for `s`, in order.
fn stop_causes(rig: &Rig, s: SessionId) -> Vec<StopCause> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .filter_map(|r| match r {
            Record::SessionStopping { session, cause } if session == s => Some(cause),
            _ => None,
        })
        .collect()
}

fn opened(a: Result<Answer, Refusal>) -> SessionId {
    match receipt(a).admitted {
        mitzo_kernel::record::Admitted::Opened { session } => session,
        other => panic!("expected an open, got {other:?}"),
    }
}

fn open_as(rig: &mut Rig, account: &str) -> Result<Answer, Refusal> {
    let mut cfg = open_config();
    cfg["account"] = json!(account);
    rig.send(json!({"method": "session.open", "config": cfg}))
}

fn position(calls: &[BackendCall], want: &BackendCall) -> usize {
    calls
        .iter()
        .position(|c| c == want)
        .unwrap_or_else(|| panic!("no {want:?} in {calls:?}"))
}

fn crash(rig: Rig) -> Rig {
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    disk.power_cut(PowerCut {
        keep_writes: usize::MAX,
        tear_bytes: 0,
    });
    rig.restart().expect("restarts")
}

// ---- The issue, its record, then the relay ------------------------------------

#[test]
fn enrol_row_s1_issues_records_then_passes_one_model_block() {
    let mut rig = Rig::new();
    let s = rig.open();
    let calls = rig.backend.calls();
    let issue = position(
        &calls,
        &BackendCall::Issue(s, InstanceNo(1), CredentialProfile::Model),
    );
    let launch = position(&calls, &BackendCall::Launch(s, InstanceNo(1)));
    assert!(issue < launch, "issued before the launch: {calls:?}");
    assert_eq!(
        issued(&rig),
        vec![Record::CredentialIssued {
            session: s,
            instance: InstanceNo(1),
            label: ACCOUNT.to_owned(),
            credential_kind: ACCOUNT_KIND.to_owned(),
            profile: CredentialProfile::Model,
            expiry: None,
            reenrolment: false,
            credential: CredentialRef::None,
        }]
    );
    let handed = rig.backend.handed();
    assert_eq!(handed.len(), 1);
    let (hs, hi, blocks) = &handed[0];
    assert_eq!((*hs, *hi), (s, InstanceNo(1)));
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].profile, CredentialProfile::Model);
    assert_eq!(blocks[0].kind, ACCOUNT_KIND);
    // Section 3.10: the first issue is paid by the launch's allowance.
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
    rig.ready(s, InstanceNo(1));
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn enrol_the_value_is_never_written_to_the_log() {
    let mut rig = Rig::new();
    rig.open();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    let bytes = disk.durable_bytes();
    let secret = format!("fake-value-{ACCOUNT}");
    assert!(
        !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
        "the credential's value is in the log"
    );
    // The fake did hand it to the backend, so the check above is not empty.
    assert_eq!(rig.backend.handed()[0].2[0].value.expose(), secret.as_str());
}

#[test]
fn enrol_a_failed_write_of_the_record_passes_no_block_and_is_fail_stop() {
    for fault in ["before_write", "after_persist"] {
        let mut rig = Rig::new();
        let disk = rig.storage.disk(&rig.log_name()).expect("disk");
        // Armed as the custodian answers: the open's own step is durable,
        // and the step that records the issue is the one that fails.
        let armed = disk.clone();
        rig.backend.before_next_issue(move || match fault {
            "before_write" => armed.fail_next_write(WriteFault::BeforeWrite),
            _ => armed.fail_next_flush(FlushFault::AfterPersist),
        });
        assert_eq!(
            open_as(&mut rig, ACCOUNT),
            Err(Refusal::StorageFailed),
            "{fault}"
        );
        let calls = rig.backend.calls();
        assert!(calls.iter().any(|c| matches!(c, BackendCall::Issue(..))));
        assert!(
            !calls.iter().any(|c| matches!(c, BackendCall::Launch(..))),
            "{fault}: the relay was launched: {calls:?}"
        );
        assert!(rig.backend.handed().is_empty(), "{fault}: a block passed");
        assert!(calls.contains(&BackendCall::KillAll), "{fault}");
        assert!(rig.kernel.failed().is_some(), "{fault}");
        // Crash and start again: recovery ends the launch, and no block is
        // ever passed for it.
        let rig = crash(rig);
        // Read from the log itself: the observer of the new start sees only
        // its own steps.
        let log = rig
            .storage
            .disk(&rig.log_name())
            .expect("disk")
            .durable_bytes();
        let kind = b"relay.credential_issued";
        let recorded = log.windows(kind.len()).filter(|w| w == kind).count();
        match fault {
            "before_write" => assert_eq!(recorded, 0, "absent from the log"),
            // Whole on disk, though the caller was told it failed: the
            // record says what the custodian issued, and still nothing
            // was passed.
            _ => assert_eq!(recorded, 1, "followed at the next start"),
        }
        assert!(
            rig.backend.handed().is_empty(),
            "{fault}: passed after start"
        );
        let s = SessionId(1);
        assert!(
            rig.backend
                .calls()
                .contains(&BackendCall::Recover(s, InstanceNo(1)))
        );
        assert_eq!(rig.session(s).state, SessionState::Quiesced, "{fault}");
    }
}

// ---- credential_unavailable -------------------------------------------------------

#[test]
fn enrol_an_issue_the_custodian_refuses_stops_the_launch_credential_unavailable() {
    for failure in [
        IssueError::Refused(UpstreamReason::CredentialExpired),
        IssueError::Unavailable("helper did not answer".into()),
    ] {
        let mut rig = Rig::new();
        rig.backend
            .script(|sc| sc.issue_fails = Some(failure.clone()));
        // The open is admitted on the view; the launch is the authority.
        let s = opened(open_as(&mut rig, ACCOUNT));
        assert_eq!(rig.session(s).state, SessionState::Stopping);
        assert_eq!(stop_causes(&rig, s), vec![StopCause::CredentialUnavailable]);
        assert!(issued(&rig).is_empty(), "nothing issued, nothing recorded");
        let calls = rig.backend.calls();
        assert!(!calls.contains(&BackendCall::Launch(s, InstanceNo(1))));
        assert!(rig.backend.handed().is_empty());
        // Row S3's action: stop the relay and contain.
        assert!(calls.contains(&BackendCall::Stop(s, InstanceNo(1))));
        assert!(
            rig.kernel
                .diagnostics()
                .iter()
                .any(|d| d.stage == "credential_issue" && d.session == Some(s))
        );
        rig.kernel
            .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
            .unwrap();
        assert_eq!(rig.session(s).state, SessionState::Quiesced);
    }
}

#[test]
fn enrol_an_account_removed_after_the_view_fails_the_launch_not_the_open() {
    let mut rig = Rig::new();
    // Removed at the Mac; the kernel's view has not been refreshed.
    rig.backend.script(|sc| {
        sc.accounts.remove(ACCOUNT);
    });
    let s = opened(open_as(&mut rig, ACCOUNT));
    assert_eq!(stop_causes(&rig, s), vec![StopCause::CredentialUnavailable]);
    assert!(rig.backend.handed().is_empty());
    // Once the view is refreshed, the open itself is refused.
    rig.kernel.account_changed(ACCOUNT);
    assert_eq!(open_as(&mut rig, ACCOUNT), Err(Refusal::AccountMissing));
}

#[test]
fn enrol_a_block_of_a_kind_the_manifest_does_not_allow_is_not_passed() {
    let mut rig = Rig::new();
    rig.backend
        .script(|sc| sc.issue_kind = Some("chatgpt-oauth".into()));
    let s = opened(open_as(&mut rig, ACCOUNT));
    assert_eq!(stop_causes(&rig, s), vec![StopCause::CredentialUnavailable]);
    assert!(issued(&rig).is_empty());
    assert!(rig.backend.handed().is_empty());
}

/// An open, ready session stopped and contained: quiesced.
fn quiesced(rig: &mut Rig) -> SessionId {
    let s = rig.open_ready();
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    s
}

#[test]
fn enrol_row_s8_a_reopen_issues_its_own_block_for_its_own_launch() {
    let mut rig = Rig::new();
    let s = quiesced(&mut rig);
    let t = rig.turn(s, "again");
    assert_eq!(rig.session(s).instance, InstanceNo(2));
    let handed = rig.backend.handed();
    assert_eq!(handed.len(), 2);
    assert_eq!((handed[1].0, handed[1].1), (s, InstanceNo(2)));
    assert!(matches!(
        issued(&rig).last(),
        Some(Record::CredentialIssued {
            instance: InstanceNo(2),
            ..
        })
    ));
    assert_eq!(rig.turn_state(t), TurnState::Waiting);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

/// Revision 26: each launch's record names the credential the custodian
/// issued to it, even if the kernel's view does not have that one yet.
#[test]
fn enrol_each_launch_records_the_credential_it_was_issued() {
    let mut rig = Rig::new();
    let holds = |rig: &Rig, id| {
        rig.backend.script(|sc| {
            sc.accounts.get_mut(ACCOUNT).expect("enrolled").credential = CredentialRef::Id(id);
        });
    };
    holds(&rig, 1);
    let s = quiesced(&mut rig);
    holds(&rig, 2);
    receipt(rig.send(
        json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": "again"}),
    ));
    let recorded: Vec<CredentialRef> = issued(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::CredentialIssued { credential, .. } => Some(credential),
            _ => None,
        })
        .collect();
    assert_eq!(recorded, [CredentialRef::Id(1), CredentialRef::Id(2)]);
    let handed = rig.backend.handed();
    assert_eq!(
        handed.iter().map(|h| h.2[0].credential).collect::<Vec<_>>(),
        recorded
    );
    assert_ne!(
        rig.kernel.accounts()[ACCOUNT].credential,
        CredentialRef::Id(2),
        "the view was not refreshed"
    );
}

#[test]
fn enrol_row_s8_a_refused_issue_stops_the_reopen_and_ends_its_waiting_turn() {
    let mut rig = Rig::new();
    let s = quiesced(&mut rig);
    rig.backend
        .script(|sc| sc.issue_fails = Some(IssueError::Refused(UpstreamReason::CredentialRefused)));
    // The submit is admitted; its launch fails at row S3.
    receipt(rig.send(
        json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": "again"}),
    ));
    let t = rig
        .events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .find_map(|r| match r {
            Record::TurnWaiting { turn, .. } => Some(turn),
            _ => None,
        })
        .expect("the submit's turn waited");
    assert_eq!(rig.session(s).instance, InstanceNo(2));
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(
        stop_causes(&rig, s).last(),
        Some(&StopCause::CredentialUnavailable)
    );
    // Row T7: the waiting turn ends with the stop.
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
    assert!(
        !rig.backend
            .calls()
            .contains(&BackendCall::Launch(s, InstanceNo(2)))
    );
    assert_eq!(rig.backend.handed().len(), 1, "only the first launch's");
}

// ---- The view (R6) -----------------------------------------------------------------

#[test]
fn enrol_the_view_is_read_at_start_and_refreshed_by_account_changed() {
    let mut rig = Rig::new();
    // Not configured and not enrolled: refused on the view.
    assert_eq!(open_as(&mut rig, "new-key"), Err(Refusal::AccountMissing));
    // Enrolled at the Mac; the host tells the kernel.
    rig.backend.script(|sc| {
        sc.accounts
            .insert("new-key".into(), Account::usable(ACCOUNT_KIND));
    });
    assert_eq!(open_as(&mut rig, "new-key"), Err(Refusal::AccountMissing));
    rig.kernel.account_changed("new-key");
    assert_eq!(rig.kernel.accounts()["new-key"].state, AccountState::Usable);
    let s = opened(open_as(&mut rig, "new-key"));
    assert!(matches!(
        issued(&rig).last(),
        Some(Record::CredentialIssued { session, label, .. }) if *session == s && label == "new-key"
    ));
    // Configured labels are read again at every start.
    let rig = rig.restart_with(|h| {
        h.script(|sc| {
            sc.accounts = common::enrolled();
            sc.accounts.insert(
                ACCOUNT.into(),
                Account {
                    state: AccountState::Expired,
                    ..Account::usable(ACCOUNT_KIND)
                },
            );
        })
    });
    let mut rig = rig.expect("restarts");
    assert_eq!(open_as(&mut rig, ACCOUNT), Err(Refusal::AccountExpired));
}

#[test]
fn enrol_an_expiry_in_the_view_that_has_passed_is_account_expired() {
    let mut rig = Rig::new();
    let now = rig.now;
    rig.backend.script(|sc| {
        sc.accounts.insert(
            "short".into(),
            Account {
                expiry: Some(now + 1_000),
                ..Account::usable(ACCOUNT_KIND)
            },
        );
    });
    rig.kernel.account_changed("short");
    opened(open_as(&mut rig, "short"));
    rig.at(now + 1_000);
    assert_eq!(open_as(&mut rig, "short"), Err(Refusal::AccountExpired));
}

#[test]
fn enrol_a_refused_account_passes_the_open_and_its_relay_reports_it() {
    // No step-7 code names `refused`; row B3 reports the upstream's answer.
    let mut rig = Rig::new();
    rig.backend.script(|sc| {
        sc.accounts.insert(
            "refused".into(),
            Account {
                state: AccountState::Refused,
                ..Account::usable(ACCOUNT_KIND)
            },
        );
    });
    rig.kernel.account_changed("refused");
    let s = opened(open_as(&mut rig, "refused"));
    // The fake custodian refuses to issue it, so the launch is the
    // authority here too.
    assert_eq!(stop_causes(&rig, s), vec![StopCause::CredentialUnavailable]);
}

// ---- An instance stopped before it launched (CEN-106F1DD39663) ----------------------

#[test]
fn enrol_a_stop_for_an_instance_never_launched_holds_its_reservation_until_the_backend_answers() {
    let mut rig = Rig::new();
    rig.backend
        .script(|sc| sc.issue_fails = Some(IssueError::Unavailable("down".into())));
    let s = opened(open_as(&mut rig, ACCOUNT));
    let calls = rig.backend.calls();
    let reservation = calls
        .iter()
        .find_map(|c| match c {
            BackendCall::Reserve(rs, InstanceNo(1), Some(r)) if *rs == s => Some(r.clone()),
            _ => None,
        })
        .expect("reserved");
    // The backend is asked to stop an instance it was never asked to launch.
    assert!(!calls.contains(&BackendCall::Launch(s, InstanceNo(1))));
    assert!(calls.contains(&BackendCall::Stop(s, InstanceNo(1))));
    // Until it answers, the session is stopping and the reservation held.
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(!calls.contains(&BackendCall::Release(Some(reservation.clone()))));
    let later = rig.now + 1_000;
    rig.at(later);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    // Containment that finds nothing answers quiesced: row S5 releases it.
    rig.kernel
        .containment_returned(s, InstanceNo(1), ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Release(Some(reservation)))
    );
}

// ---- A custodian that cannot be asked (CEN-00070C622A35) ---------------------------

fn diagnosed(rig: &Rig, stage: &str, code: &str) -> bool {
    rig.kernel
        .diagnostics()
        .iter()
        .any(|d| d.stage == stage && d.code == code)
}

#[test]
fn enrol_a_status_that_fails_is_reported_and_never_taken_for_not_enrolled() {
    // At start: nothing in the view, and a diagnostic says why.
    let rig = Rig::new();
    let mut rig = rig
        .restart_with(|h| {
            h.script(|sc| {
                sc.accounts = common::enrolled();
                sc.status_fails = true;
            })
        })
        .expect("restarts");
    assert!(diagnosed(&rig, "account_status", "custodian_unavailable"));
    assert!(rig.kernel.accounts().is_empty());
    assert_eq!(open_as(&mut rig, ACCOUNT), Err(Refusal::AccountMissing));
    // Once it answers, the view is filled.
    rig.backend.script(|sc| sc.status_fails = false);
    rig.kernel.account_changed(ACCOUNT);
    opened(open_as(&mut rig, ACCOUNT));
    // A later failure keeps the entry it had, rather than erasing it.
    rig.backend.script(|sc| sc.status_fails = true);
    rig.kernel.account_changed(ACCOUNT);
    assert_eq!(rig.kernel.accounts()[ACCOUNT].state, AccountState::Usable);
    opened(open_as(&mut rig, ACCOUNT));
}

// ---- An account whose file cannot be used (revision 27, ENROL-unreadable) ----------

/// Nothing starts on one, whatever was known of it before; the read says
/// why, and that the custodian answered; and it is reported once.
#[test]
fn enrol_nothing_starts_on_an_account_whose_file_cannot_be_used() {
    for (reason, kind) in [
        (FileReason::Exposed, Some(ACCOUNT_KIND)),
        (FileReason::Newer, None),
        (FileReason::Damaged, None),
    ] {
        let mut rig = Rig::new();
        let s = opened(open_as(&mut rig, ACCOUNT));
        rig.ready(s, InstanceNo(1));
        rig.backend.script(|sc| {
            sc.accounts
                .insert(ACCOUNT.into(), Account::unusable(reason, kind));
        });
        for _ in 0..2 {
            let v = rig.kernel.read_accounts(&Caller::Owner).unwrap().value;
            assert!(v.refreshed);
            let a = v.accounts.iter().find(|a| a.label == ACCOUNT).unwrap();
            assert_eq!(a.state, AccountState::Unusable(reason));
            assert_eq!(a.kind.as_deref(), kind);
        }
        let told: Vec<_> = rig
            .kernel
            .diagnostics()
            .iter()
            .filter(|d| d.code == "account_unusable")
            .map(|d| d.detail.clone())
            .collect();
        assert_eq!(told, [format!("{ACCOUNT}: {}", reason.as_str())]);
        // The chat that runs on it goes on.
        let live = &rig.kernel.state().sessions[&s];
        assert_eq!(live.state, SessionState::Open);
        assert_eq!(open_as(&mut rig, ACCOUNT), Err(Refusal::AccountMissing));

        // And once it can be used again, so can a chat.
        rig.backend.script(|sc| sc.accounts = common::enrolled());
        rig.kernel.account_changed(ACCOUNT);
        opened(open_as(&mut rig, ACCOUNT));
    }
}

/// One that could not be read just now is shown so, even if nothing was
/// known of it, and opens go by what was known.
#[test]
fn enrol_an_account_that_cannot_be_read_is_shown_and_its_earlier_view_serves() {
    let mut rig = Rig::new();
    rig.backend.script(|sc| sc.status_fails = true);
    rig.kernel.account_changed("never-read");
    let v = rig.kernel.read_accounts(&Caller::Owner).unwrap().value;
    assert!(!v.refreshed);
    for label in [ACCOUNT, "never-read"] {
        let a = v.accounts.iter().find(|a| a.label == label).unwrap();
        assert_eq!(a.state, AccountState::Unusable(FileReason::ReadFailed));
        assert_eq!(a.kind, None);
    }
    opened(open_as(&mut rig, ACCOUNT));
    assert_eq!(
        open_as(&mut rig, "never-read"),
        Err(Refusal::AccountMissing)
    );
}

// ---- Live sessions' labels at start (CEN-80F43E9F84A6) -----------------------------

#[test]
fn enrol_a_start_refreshes_the_labels_live_sessions_run_under() {
    let mut rig = Rig::new();
    rig.backend.script(|sc| {
        sc.accounts
            .insert("new-key".into(), Account::usable(ACCOUNT_KIND));
    });
    rig.kernel.account_changed("new-key");
    let s = opened(open_as(&mut rig, "new-key"));
    rig.ready(s, InstanceNo(1));
    // Not in the configuration; the start reads it because a live session
    // runs under it, so its reopen passes step 7 with no host call.
    let mut rig = rig
        .restart_with(|h| {
            h.script(|sc| {
                sc.accounts = common::enrolled();
                sc.accounts
                    .insert("new-key".into(), Account::usable(ACCOUNT_KIND));
            })
        })
        .expect("restarts");
    assert_eq!(
        rig.kernel.accounts().get("new-key").map(|a| a.state),
        Some(AccountState::Usable)
    );
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    rig.turn(s, "again");
    assert_eq!(rig.session(s).instance, InstanceNo(2));
    assert!(matches!(
        issued(&rig).last(),
        Some(Record::CredentialIssued { label, .. }) if label == "new-key"
    ));
}

// ---- A block that does not fit the launch (CEN-01123DC0EC6C, CEN-03FD97130B74) ----

/// A kernel whose manifest allows a second kind, `kind`, with the test model.
fn two_kinds(kind: &str) -> Rig {
    let kind = kind.to_owned();
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.manifests.insert(
            common::HARNESS.to_owned(),
            mitzo_kernel::ports::Manifest::new(
                common::manifest(),
                std::collections::BTreeMap::from([
                    (ACCOUNT_KIND.to_owned(), [common::MODEL.to_owned()].into()),
                    (kind.clone(), [common::MODEL.to_owned()].into()),
                ]),
                Default::default(),
                common::tools(),
                common::APPROVAL_EXPIRY,
            ),
        );
    });
    rig.backend.script(|sc| {
        sc.accounts.insert("second".into(), Account::usable(&kind));
    });
    rig.kernel.account_changed("second");
    rig
}

fn refused_with(rig: &mut Rig, account: &str, code: &str) {
    let s = opened(open_as(rig, account));
    assert_eq!(
        stop_causes(rig, s),
        vec![StopCause::CredentialUnavailable],
        "{code}"
    );
    assert!(diagnosed(rig, "credential_issue", code), "{code}");
    assert!(rig.backend.handed().is_empty(), "{code}: a block passed");
    assert!(issued(rig).is_empty(), "{code}: recorded");
}

#[test]
fn enrol_a_block_for_another_profile_is_not_passed() {
    let mut rig = Rig::new();
    rig.backend
        .script(|sc| sc.issue_profile = Some(CredentialProfile::Github));
    refused_with(&mut rig, ACCOUNT, "block_mismatch");
}

#[test]
fn enrol_a_block_already_expired_at_the_launch_is_not_passed() {
    let mut rig = Rig::new();
    let now = rig.now;
    rig.backend.script(|sc| sc.issue_expiry = Some(now));
    refused_with(&mut rig, ACCOUNT, "block_expired");
}

#[test]
fn enrol_a_block_of_another_allowed_kind_than_the_view_admitted_is_not_passed() {
    // Both kinds are allowed and both list the model; the view said
    // `anthropic-api`, so a block of the other kind is not what step 7
    // admitted.
    let mut rig = two_kinds("other-allowed");
    rig.backend
        .script(|sc| sc.issue_kind = Some("other-allowed".into()));
    refused_with(&mut rig, ACCOUNT, "block_mismatch");
}

#[test]
fn enrol_a_block_whose_record_is_over_its_bound_is_not_passed() {
    let long = "k".repeat(4096);
    let mut rig = two_kinds(&long);
    refused_with(&mut rig, "second", "not_recorded");
    assert!(rig.kernel.failed().is_none(), "not a storage failure");
}
