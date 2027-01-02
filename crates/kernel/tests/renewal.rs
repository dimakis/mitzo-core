//! Section 4.7.4 (`RENEW`): the kernel renews a launch's GitHub tokens
//! before they expire, with the same scope; records each renewal before it
//! passes the block; and tries a failed one again while the session is open.

mod common;

use common::{APP_LABEL, Rig, receipt, with_network};
use mitzo_journal::sim::{SimStorage, WriteFault};
use mitzo_kernel::Record;
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::network::Renewal;
use mitzo_kernel::ports::{Account, ContainOutcome, CredentialProfile, IssueError, IssueRequest};
use mitzo_kernel::state::SessionState;
use mitzo_relay_control::{Answer, Ask, LocalReason, LocalRefusal, Outcome, Report, Route};
use serde_json::json;

const I1: InstanceNo = InstanceNo(1);
const MINUTE: u64 = 60_000;
/// When the launch's own tokens expire.
const FIRST_EXPIRY: u64 = 60 * MINUTE;
/// The default lead is 15 minutes.
const DUE: u64 = FIRST_EXPIRY - 15 * MINUTE;

/// A session with a grant, open and idle, its tokens expiring at
/// [`FIRST_EXPIRY`] and later ones an hour after that.
fn open() -> (Rig, SessionId) {
    let mut rig = Rig::with_network();
    rig.backend.script(|s| s.token_expiry = Some(FIRST_EXPIRY));
    let s = rig.open_ready();
    rig.backend
        .script(|s| s.token_expiry = Some(2 * FIRST_EXPIRY));
    (rig, s)
}

/// The GitHub blocks the custodian was asked for, in order.
fn asked(rig: &Rig) -> Vec<IssueRequest> {
    let mut all = rig.backend.issues();
    all.retain(|r| r.profile == CredentialProfile::Github);
    all
}

/// The expiry of each recorded renewal, in order.
fn renewals(rig: &Rig) -> Vec<Option<u64>> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .filter_map(|r| match r {
            Record::CredentialIssued {
                reenrolment: true,
                expiry,
                ..
            } => Some(expiry),
            _ => None,
        })
        .collect()
}

fn failures(rig: &Rig, code: &'static str) -> u64 {
    rig.kernel
        .diagnostic_counts()
        .get(&("credential_renewal", code))
        .copied()
        .unwrap_or(0)
}

#[test]
fn renew_at_the_lead_with_the_same_scope_recorded_and_then_passed() {
    let (mut rig, s) = open();
    rig.at(DUE - 1);
    assert_eq!(asked(&rig).len(), 1, "the launch's own");
    rig.at(DUE);
    let asked_for = asked(&rig);
    assert_eq!(asked_for.len(), 2);
    assert_eq!(
        asked_for[0], asked_for[1],
        "the same label, launch and grant"
    );
    assert_eq!(renewals(&rig), vec![Some(2 * FIRST_EXPIRY)]);
    assert_eq!(rig.session(s).github_expiry, Some(2 * FIRST_EXPIRY));
    let passed = rig.backend.reenrolled();
    assert_eq!(passed.len(), 1);
    assert_eq!((passed[0].0, passed[0].1), (s, I1));
    assert_eq!(passed[0].2.profile, CredentialProfile::Github);
    assert_eq!(passed[0].2.expiry, Some(2 * FIRST_EXPIRY));
    // Nothing else moved: the session is open, and the next renewal is the
    // lead before the new expiry.
    assert_eq!(rig.session(s).state, SessionState::Open);
    rig.at(2 * FIRST_EXPIRY - 15 * MINUTE - 1);
    assert_eq!(renewals(&rig).len(), 1);
    rig.at(2 * FIRST_EXPIRY - 15 * MINUTE);
    assert_eq!(renewals(&rig).len(), 2);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

/// A relay's calls have a deadline, and the relay that waits on one may be
/// the one the block is for. A renewal that is due waits for the next tick.
#[test]
fn a_renewal_never_runs_inside_a_call_the_relay_waits_on() {
    let (mut rig, s) = open();
    let untouched = |rig: &Rig, call: &str| {
        assert_eq!(asked(rig).len(), 1, "{call} asked the custodian");
        assert!(rig.backend.reenrolled().is_empty(), "{call} passed a block");
    };
    let ask = Ask::request(1, Route::Messages);
    assert_eq!(rig.kernel.relay_ask(s, I1, &ask, DUE), Answer::Yes);
    untouched(&rig, "an ask");
    let completed = Outcome::Completed {
        upstream_status: 200,
    };
    let report = Report::request(1, completed);
    rig.kernel.relay_report(s, I1, &report, DUE);
    untouched(&rig, "a report");
    let refusal = LocalRefusal {
        reason: LocalReason::CredentialExpired,
    };
    rig.kernel.relay_refused_locally(s, I1, &refusal, DUE);
    untouched(&rig, "a local refusal");
    rig.at(DUE);
    assert_eq!(asked(&rig).len(), 2);
    assert_eq!(rig.backend.reenrolled().len(), 1);
}

#[test]
fn a_renewal_that_cannot_be_recorded_passes_no_block_and_is_fail_stop() {
    let (mut rig, _) = open();
    let disk = rig.storage.disk(&rig.log_name()).expect("disk");
    rig.backend
        .before_next_issue(move || disk.fail_next_write(WriteFault::BeforeWrite));
    assert!(rig.kernel.tick(DUE).is_err());
    assert!(rig.kernel.failed().is_some());
    assert!(rig.backend.reenrolled().is_empty());
}

#[test]
fn a_failed_renewal_writes_nothing_and_is_tried_each_minute_then_every_five() {
    let (mut rig, s) = open();
    rig.backend
        .script(|s| s.issue_fails = Some(IssueError::Unavailable("down".into())));
    let steps = rig.events.steps().len();
    rig.at(DUE);
    assert_eq!(asked(&rig).len(), 2);
    rig.at(DUE + MINUTE - 1);
    assert_eq!(asked(&rig).len(), 2);
    rig.at(DUE + MINUTE);
    assert_eq!(asked(&rig).len(), 3);
    // The old tokens have expired: every five minutes from here.
    rig.at(FIRST_EXPIRY);
    assert_eq!(asked(&rig).len(), 4);
    rig.at(FIRST_EXPIRY + 5 * MINUTE - 1);
    assert_eq!(asked(&rig).len(), 4);
    rig.at(FIRST_EXPIRY + 5 * MINUTE);
    assert_eq!(asked(&rig).len(), 5);
    assert_eq!(failures(&rig, "unavailable"), 4);
    assert_eq!(rig.events.steps().len(), steps, "nothing written");
    assert!(rig.backend.reenrolled().is_empty());
    assert_eq!(rig.session(s).state, SessionState::Open);
    // A success restores the network, and the lead applies again.
    rig.backend.script(|s| s.issue_fails = None);
    rig.at(FIRST_EXPIRY + 10 * MINUTE);
    assert_eq!(renewals(&rig).len(), 1);
    assert_eq!(rig.backend.reenrolled().len(), 1);
    rig.at(2 * FIRST_EXPIRY - 15 * MINUTE - 1);
    assert_eq!(asked(&rig).len(), 6);
}

#[test]
fn a_block_that_does_not_fit_is_a_failed_renewal() {
    let (mut rig, s) = open();
    rig.backend.script(|s| s.token_expiry = None);
    rig.at(DUE);
    assert_eq!(failures(&rig, "block_mismatch"), 1);
    rig.backend.script(|s| s.token_expiry = Some(DUE));
    rig.at(DUE + MINUTE);
    assert_eq!(failures(&rig, "block_expired"), 1);
    assert!(renewals(&rig).is_empty());
    assert!(rig.backend.reenrolled().is_empty());
    assert_eq!(rig.session(s).github_expiry, Some(FIRST_EXPIRY));
}

#[test]
fn tokens_that_live_for_less_than_the_lead_are_renewed_once_a_minute_at_most() {
    let (mut rig, _) = open();
    rig.backend
        .script(|s| s.token_expiry = Some(FIRST_EXPIRY + MINUTE));
    rig.at(DUE);
    assert_eq!(renewals(&rig).len(), 1);
    rig.backend
        .script(|s| s.token_expiry = Some(DUE + 2 * MINUTE));
    rig.at(DUE + MINUTE);
    assert_eq!(renewals(&rig).len(), 2);
    rig.at(DUE + 2 * MINUTE - 1);
    assert_eq!(renewals(&rig).len(), 2);
}

#[test]
fn the_number_of_renewals_in_a_launch_is_limited_and_a_new_launch_starts_again() {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        with_network(c);
        if let Some(n) = &mut c.network {
            n.renewal = Renewal {
                max_in_launch: 1,
                ..Renewal::default()
            };
        }
    });
    rig.backend.script(|s| {
        s.accounts
            .insert(APP_LABEL.to_owned(), Account::usable("github-app"));
        s.token_expiry = Some(FIRST_EXPIRY);
    });
    let s = rig.open_ready();
    rig.at(DUE);
    assert_eq!((renewals(&rig).len(), rig.session(s).reenrolments), (1, 1));
    // The renewed tokens expire when the first did, so one is due a minute
    // later. It is over the limit: the custodian is not asked.
    rig.at(DUE + MINUTE);
    assert_eq!(failures(&rig, "limit"), 1);
    assert_eq!(asked(&rig).len(), 2);
    assert_eq!(renewals(&rig).len(), 1);
    // A new launch is issued its own first block, and counts from nothing.
    let expect = rig.rev(s);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": expect})));
    rig.kernel
        .containment_returned(s, I1, ContainOutcome::Quiesced, rig.now)
        .expect("quiesced");
    rig.backend
        .script(|s| s.token_expiry = Some(2 * FIRST_EXPIRY));
    rig.turn(s, "again");
    rig.ready(s, InstanceNo(2));
    let after = rig.session(s);
    assert_eq!(after.github_expiry, Some(2 * FIRST_EXPIRY));
    assert_eq!(after.reenrolments, 0);
}

#[test]
fn only_an_open_session_that_was_issued_tokens_is_renewed() {
    // Stopped, and not launched again.
    let (mut rig, s) = open();
    let expect = rig.rev(s);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": expect})));
    rig.at(DUE);
    rig.kernel
        .containment_returned(s, I1, ContainOutcome::Quiesced, rig.now)
        .expect("quiesced");
    rig.at(2 * FIRST_EXPIRY);
    assert_eq!(asked(&rig).len(), 1);
    // No network: nothing to renew.
    let mut rig = Rig::new();
    rig.open_ready();
    rig.at(2 * FIRST_EXPIRY);
    let calls = rig.backend.calls();
    assert!(
        !calls.iter().any(|c| matches!(c, BackendCall::Reenrol(..))),
        "{calls:?}"
    );
    assert!(asked(&rig).is_empty());
}
