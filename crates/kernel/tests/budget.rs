//! Section 4.3, rows B1 to B5, and step R1's resumed counts, over the
//! relay's control channel (`mitzo-relay-control`), to kernel note
//! revision 20; with both histories the note names.

mod common;

use std::sync::{Arc, Barrier, Mutex};

use common::{BUDGET_INTERVAL, Rig, open_config, receipt};
use mitzo_kernel::ids::{InstanceNo, SessionId, TurnId};
use mitzo_kernel::record::{Admitted, Record, StopCause, UpstreamReason};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Clock, RelayLink};
use mitzo_relay_control::{
    Answer, Ask, FinalReport, LocalReason, LocalRefusal, NoReason, NotForwarded, Outcome,
    RelayHost, Report, Route, UpstreamRefusal,
};
use serde_json::json;

const N: u64 = BUDGET_INTERVAL;
const DAY: u64 = 86_400_000;

/// An open session with `budget` requests and a running turn.
fn ready(budget: u64) -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::new();
    let mut cfg = open_config();
    cfg["budget"] = json!(budget);
    let r = receipt(rig.send(json!({"method": "session.open", "config": cfg})));
    let Admitted::Opened { session: s } = r.admitted else {
        panic!("opened")
    };
    rig.ready(s, InstanceNo(1));
    let t = rig.turn(s, "go");
    (rig, s, t)
}

/// The relay's channel for one launch, as the kernel sees it: asks numbered
/// from 1.
struct Relay {
    session: SessionId,
    instance: InstanceNo,
    next: u64,
}

impl Relay {
    fn of(rig: &Rig, session: SessionId) -> Self {
        Self {
            session,
            instance: rig.instance(session),
            next: 0,
        }
    }

    fn ask(&mut self, rig: &mut Rig) -> Answer {
        self.next += 1;
        let ask = Ask::request(self.next, Route::Messages);
        rig.kernel
            .relay_ask(self.session, self.instance, &ask, rig.now)
    }

    fn report(&self, rig: &mut Rig, id: u64, outcome: Outcome) {
        rig.kernel.relay_report(
            self.session,
            self.instance,
            &Report::request(id, outcome),
            rig.now,
        );
    }

    fn expired(&self, rig: &mut Rig) {
        rig.kernel.relay_refused_locally(
            self.session,
            self.instance,
            &LocalRefusal {
                reason: LocalReason::CredentialExpired,
            },
            rig.now,
        );
    }
}

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

fn refused(rig: &Rig) -> Vec<(Option<TurnId>, NoReason)> {
    records(rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::BudgetRefused { turn, reason, .. } => Some((turn, reason)),
            _ => None,
        })
        .collect()
}

fn upstream(rig: &Rig) -> Vec<(Option<TurnId>, UpstreamReason)> {
    records(rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::UpstreamRefused { turn, reason, .. } => Some((turn, reason)),
            _ => None,
        })
        .collect()
}

fn days(rig: &Rig) -> Vec<(String, u64)> {
    records(rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::BudgetDay {
                day,
                previous_count,
                ..
            } => Some((day, previous_count)),
            _ => None,
        })
        .collect()
}

fn set_cap(rig: &mut Rig, value: Option<u64>) {
    receipt(rig.send(json!({"method": "budget.set_cap", "value": value})));
}

// ---- Row B1 ----------------------------------------------------------------

#[test]
fn b1_a_yes_moves_the_count_and_a_count_is_written_every_n() {
    let (mut rig, s, _) = ready(100);
    let mut relay = Relay::of(&rig, s);
    let before = rig.events.steps().len();
    for _ in 0..N {
        assert_eq!(relay.ask(&mut rig), Answer::Yes);
    }
    assert_eq!(rig.kernel.session_count(s), N);
    assert_eq!(rig.kernel.day_count(), N);
    // Two steps: the first yes with the day's record (row B4), and the Nth
    // with its count. The yes in between wrote nothing.
    let steps = rig.events.steps()[before..].to_vec();
    assert_eq!(steps.len(), 2);
    assert!(matches!(
        &steps[0].1.records[..],
        [Record::BudgetDay { day, previous_count: 0, .. }] if day == "1970-01-01"
    ));
    assert!(matches!(
        &steps[1].1.records[..],
        [Record::BudgetCount { session: x, session_count: c, day_count, resumed: false, .. }]
            if *x == s && *c == N && *day_count == N
    ));
    // Every budget record names its unit.
    let unit = serde_json::to_value(&steps[1].1.records[0]).unwrap();
    assert_eq!(unit["unit"], "requests");
}

#[test]
fn b1_an_invalid_ask_is_the_relays_violation_and_the_session_stops() {
    let (mut rig, s, _) = ready(100);
    let i = rig.instance(s);
    let mut two = Ask::request(1, Route::Messages);
    two.amount = 2;
    assert_eq!(
        rig.kernel.relay_ask(s, i, &two, rig.now),
        Answer::No(NoReason::GateClosed)
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(records(&rig).iter().any(|r| matches!(
        r,
        Record::SessionStopping {
            cause: StopCause::RelayFailed,
            ..
        }
    )));

    // A repeat of an ID whose yes is still unreported is one too.
    let (mut rig, s, _) = ready(100);
    let i = rig.instance(s);
    let ask = Ask::request(5, Route::Messages);
    assert_eq!(rig.kernel.relay_ask(s, i, &ask, rig.now), Answer::Yes);
    assert_eq!(
        rig.kernel.relay_ask(s, i, &ask, rig.now),
        Answer::No(NoReason::GateClosed)
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn b1_a_relay_of_an_earlier_launch_is_told_no_and_nothing_is_recorded() {
    let (mut rig, s, _) = ready(100);
    let i = rig.instance(s);
    let before = rig.events.steps().len();
    let ask = Ask::request(1, Route::Messages);
    assert_eq!(
        rig.kernel.relay_ask(s, InstanceNo(i.0 + 7), &ask, rig.now),
        Answer::No(NoReason::GateClosed)
    );
    assert_eq!(rig.events.steps().len(), before);
}

// ---- Row B2 and its once-for-each-reason rule ------------------------------

#[test]
fn b2_session_budget_once_in_a_turn_and_again_in_the_next() {
    let (mut rig, s, t) = ready(2);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
    assert_eq!(refused(&rig), vec![(Some(t), NoReason::SessionBudget)]);
    // Outside a turn: once in the launch.
    rig.turn_result(s, t, false);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
    // The next turn: once again.
    let t2 = rig.turn(s, "again");
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
    assert_eq!(
        refused(&rig),
        vec![
            (Some(t), NoReason::SessionBudget),
            (None, NoReason::SessionBudget),
            (Some(t2), NoReason::SessionBudget),
        ]
    );
    assert_eq!(rig.kernel.session_count(s), 2);
}

#[test]
fn b2_daily_cap_across_sessions() {
    let (mut rig, s, _) = ready(100);
    set_cap(&mut rig, Some(3));
    let mut a = Relay::of(&rig, s);
    let other = rig.open_ready();
    rig.turn(other, "go");
    let mut b = Relay::of(&rig, other);
    assert_eq!(a.ask(&mut rig), Answer::Yes);
    assert_eq!(b.ask(&mut rig), Answer::Yes);
    assert_eq!(a.ask(&mut rig), Answer::Yes);
    assert_eq!(b.ask(&mut rig), Answer::No(NoReason::DailyCap));
    assert_eq!(a.ask(&mut rig), Answer::No(NoReason::DailyCap));
    // Row S1: a new open is refused `budget` while the cap is reached.
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": open_config()})),
        Err(mitzo_kernel::Refusal::Budget)
    );
}

#[test]
fn b2_gate_closed_after_a_stop_once_in_the_launch() {
    let (mut rig, s, t) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.turn_result(s, t, true);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::GateClosed));
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::GateClosed));
    assert_eq!(refused(&rig), vec![(None, NoReason::GateClosed)]);
    assert_eq!(rig.kernel.session_count(s), 1);
}

#[test]
fn b2_capacity_when_a_due_count_cannot_be_paid_for() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.capacity = 192 * 1024;
        c.reserve.content_limit = 8 * 1024;
    });
    let s = rig.open_ready();
    let t = rig.turn(s, "go");
    let mut relay = Relay::of(&rig, s);
    // The first yes writes the day; then fill the store.
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": 1_000_000 + n})) {
            Ok(_) => n += 1,
            Err(mitzo_kernel::Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 10_000, "the store never filled");
    }
    // Asks whose count is not due write nothing and are answered yes; the
    // first due count that cannot be paid for is refused `capacity`, and
    // the count does not move.
    let mut asked = 0;
    let before = loop {
        let before = rig.kernel.session_count(s);
        match relay.ask(&mut rig) {
            Answer::Yes => {
                if !(before + 1).is_multiple_of(N) {
                    continue;
                }
            }
            Answer::No(NoReason::Capacity) => break before,
            other => panic!("{other:?}"),
        }
        asked += 1;
        assert!(asked < 1_000, "the store never refused a count");
    };
    assert!(
        (before + 1).is_multiple_of(N),
        "only a due count is refused"
    );
    assert_eq!(rig.kernel.session_count(s), before);
    // The refusal itself is paid for by the turn's allowance.
    assert_eq!(refused(&rig), vec![(Some(t), NoReason::Capacity)]);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- Row B3 ------------------------------------------------------------

#[test]
fn b3_upstream_refused_once_for_each_reason_in_a_turn_and_in_a_launch() {
    let (mut rig, s, t) = ready(100);
    let mut relay = Relay::of(&rig, s);
    for id in 1..=4 {
        assert_eq!(relay.ask(&mut rig), Answer::Yes);
        let reason = if id <= 2 {
            UpstreamRefusal::CredentialRefused
        } else {
            UpstreamRefusal::PermissionRefused
        };
        relay.report(
            &mut rig,
            id,
            Outcome::UpstreamRefused {
                reason,
                upstream_status: 401,
                reset_at: None,
            },
        );
    }
    rig.turn_result(s, t, false);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    relay.report(
        &mut rig,
        5,
        Outcome::UpstreamRefused {
            reason: UpstreamRefusal::CredentialRefused,
            upstream_status: 401,
            reset_at: None,
        },
    );
    assert_eq!(
        upstream(&rig),
        vec![
            (Some(t), UpstreamReason::CredentialRefused),
            (Some(t), UpstreamReason::PermissionRefused),
            (None, UpstreamReason::CredentialRefused),
        ]
    );
    // No reset time: section 3.12 allows it only with `limit_reached`.
    assert!(records(&rig).iter().all(|r| !matches!(
        r,
        Record::UpstreamRefused {
            resets_at: Some(_),
            ..
        }
    )));
}

#[test]
fn b3_limit_reached_carries_its_reset_time() {
    let (mut rig, s, t) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    relay.report(
        &mut rig,
        1,
        Outcome::UpstreamRefused {
            reason: UpstreamRefusal::LimitReached,
            upstream_status: 429,
            reset_at: Some(1_800_000_000),
        },
    );
    assert_eq!(
        upstream(&rig),
        vec![(Some(t), UpstreamReason::LimitReached)]
    );
    assert!(records(&rig).iter().any(|r| matches!(
        r,
        Record::UpstreamRefused {
            reason: UpstreamReason::LimitReached,
            resets_at: Some(1_800_000_000),
            ..
        }
    )));
}

#[test]
fn b3_other_outcomes_are_counted_in_memory_and_not_forwarded_refunds_nothing() {
    let (mut rig, s, _) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    let before = rig.events.steps().len();
    relay.report(
        &mut rig,
        1,
        Outcome::Completed {
            upstream_status: 200,
        },
    );
    relay.report(
        &mut rig,
        2,
        Outcome::NotForwarded {
            reason: NotForwarded::AnswerLate,
        },
    );
    assert_eq!(rig.events.steps().len(), before);
    assert_eq!(rig.kernel.session_count(s), 2);
    assert_eq!(rig.kernel.relay_outcomes().get("completed"), Some(&1));
    assert_eq!(rig.kernel.relay_outcomes().get("not_forwarded"), Some(&1));
    // A second report for the same yes is the relay's violation.
    relay.report(
        &mut rig,
        2,
        Outcome::Completed {
            upstream_status: 200,
        },
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn b3_credential_expired_is_recorded_once_in_a_launch_whatever_turns_follow() {
    let (mut rig, s, t) = ready(100);
    let relay = Relay::of(&rig, s);
    relay.expired(&mut rig);
    relay.expired(&mut rig);
    rig.turn_result(s, t, false);
    rig.turn(s, "again");
    relay.expired(&mut rig);
    assert_eq!(
        upstream(&rig),
        vec![(None, UpstreamReason::CredentialExpired)]
    );
    // A new launch records it once again.
    let t2 = rig.session(s).turn.expect("a turn");
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.turn_result(s, t2, true);
    rig.kernel
        .containment_returned(
            s,
            rig.instance(s),
            mitzo_kernel::ports::ContainOutcome::Quiesced,
            rig.now,
        )
        .expect("quiesced");
    rig.turn(s, "relaunch");
    let i2 = rig.instance(s);
    rig.ready(s, i2);
    let relay2 = Relay::of(&rig, s);
    relay2.expired(&mut rig);
    relay2.expired(&mut rig);
    assert_eq!(
        upstream(&rig),
        vec![
            (None, UpstreamReason::CredentialExpired),
            (None, UpstreamReason::CredentialExpired),
        ]
    );
    let instances: Vec<InstanceNo> = records(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::UpstreamRefused { instance, .. } => Some(instance),
            _ => None,
        })
        .collect();
    assert_eq!(instances, vec![InstanceNo(1), i2]);
}

// ---- Row B4 ----------------------------------------------------------------

#[test]
fn b4_the_day_moves_forward_only_and_a_day_with_no_requests_writes_nothing() {
    let (mut rig, s, _) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    // Two days later: one new day, with the last day's count.
    rig.now += 2 * DAY;
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(rig.kernel.day_count(), 1);
    // A clock set back starts nothing and gives no new allowance.
    rig.now -= DAY + 1;
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(rig.kernel.day_count(), 2);
    assert_eq!(
        days(&rig),
        vec![("1970-01-01".to_owned(), 0), ("1970-01-03".to_owned(), 2)]
    );
    // The session's count does not start again.
    assert_eq!(rig.kernel.session_count(s), 4);
}

#[test]
fn b4_a_new_day_gives_the_cap_room_again() {
    let (mut rig, s, _) = ready(100);
    set_cap(&mut rig, Some(1));
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::DailyCap));
    rig.now += DAY;
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(days(&rig).last(), Some(&("1970-01-02".to_owned(), 1)));
}

#[test]
fn b4_the_day_follows_the_configured_time_zone() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.utc_offset_minutes = 120;
    });
    let s = rig.open_ready();
    rig.turn(s, "go");
    let mut relay = Relay::of(&rig, s);
    // 22:30 UTC on 1970-01-01 is 00:30 on 1970-01-02 at UTC+2.
    rig.now = 22 * 3_600_000 + 30 * 60_000;
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(days(&rig), vec![("1970-01-02".to_owned(), 0)]);
}

// ---- Row B5 ----------------------------------------------------------------

#[test]
fn b5_the_cap_set_changed_and_removed_is_in_force_for_the_next_request() {
    let (mut rig, s, _) = ready(100);
    let mut relay = Relay::of(&rig, s);
    set_cap(&mut rig, Some(1));
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::DailyCap));
    set_cap(&mut rig, Some(2));
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::DailyCap));
    set_cap(&mut rig, None);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    let caps: Vec<Option<u64>> = records(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::BudgetCap { value, .. } => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(caps, vec![Some(1), Some(2), None]);
}

#[test]
fn b5_a_session_budget_change_is_in_force_for_the_next_request() {
    let (mut rig, s, _) = ready(1);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
    let rev = rig.rev(s);
    receipt(
        rig.send(json!({"method": "budget.set_session", "session": s, "expect": rev, "value": 2})),
    );
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(relay.ask(&mut rig), Answer::No(NoReason::SessionBudget));
}

// ---- Step R1, and the first history the note names ------------------------

/// Restart, reopen the session and start a turn on its new instance.
fn restart_and_reopen(rig: Rig, s: SessionId) -> Rig {
    let mut rig = rig.restart().expect("restarts");
    rig.turn(s, "resume");
    let i = rig.instance(s);
    rig.ready(s, i);
    rig
}

#[test]
fn step_r1_writes_each_resumed_count_before_any_ask_is_answered() {
    let (mut rig, s, _) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    let rig = rig.restart().expect("restarts");
    // One step: the day's count, kernel-internal, and each session's count,
    // its own `budget.count` (a client event, so it names its session).
    let resumed: Vec<Record> = records(&rig)
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Record::BudgetCount { resumed: true, .. } | Record::BudgetDayCount { .. }
            )
        })
        .collect();
    assert!(matches!(
        &resumed[..],
        [
            Record::BudgetDayCount { day_count: d, .. },
            Record::BudgetCount { session: x, session_count: c, .. },
        ] if *d == N && *x == s && *c == N
    ));
    let step = rig
        .events
        .steps()
        .into_iter()
        .find(|(_, st)| {
            st.records
                .iter()
                .any(|r| matches!(r, Record::BudgetDayCount { .. }))
        })
        .expect("the resumed counts' step");
    assert_eq!(step.1.records.len(), 2, "written in one step");
    let kind = serde_json::to_value(&step.1.records[0]).unwrap();
    assert_eq!(kind["kind"], "budget.day_count");
    assert_eq!(rig.kernel.session_count(s), N);
    assert_eq!(rig.kernel.day_count(), N);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

#[test]
fn history_two_crashes_in_a_row_each_before_the_next_written_count() {
    let cap = 3 * N;
    let (mut rig, s, _) = ready(1_000);
    set_cap(&mut rig, Some(cap));
    let mut ran = 0u64;
    let mut relay = Relay::of(&rig, s);
    // Fewer than N requests, so no count is written; then a crash.
    for _ in 0..N - 1 {
        assert_eq!(relay.ask(&mut rig), Answer::Yes);
        ran += 1;
    }
    let mut rig = restart_and_reopen(rig, s);
    let first = rig.kernel.session_count(s);
    let mut relay = Relay::of(&rig, s);
    for _ in 0..N - 1 {
        if relay.ask(&mut rig) == Answer::Yes {
            ran += 1;
        }
    }
    let mut rig = restart_and_reopen(rig, s);
    let second = rig.kernel.session_count(s);
    // The count after the second start is higher than after the first.
    assert!(second > first, "{second} > {first}");
    assert!(second >= ran);
    // Spend what is left: the requests really run never pass the cap, and
    // the count passes what was run by at most N for each start.
    let mut relay = Relay::of(&rig, s);
    loop {
        match relay.ask(&mut rig) {
            Answer::Yes => ran += 1,
            Answer::No(NoReason::DailyCap) => break,
            other => panic!("{other:?}"),
        }
    }
    assert!(ran <= cap, "ran {ran}, cap {cap}");
    assert!(rig.kernel.day_count() <= ran + 2 * N);
}

// ---- The second history: two asks at once, one request left ---------------

#[test]
fn history_two_asks_at_once_with_one_request_left_get_one_yes() {
    let (mut rig, s, _) = ready(2);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    let instance = rig.instance(s);
    let now = rig.now;
    let Rig { kernel, .. } = rig;
    let kernel = Arc::new(Mutex::new(kernel));
    let clock: Clock = Arc::new(move || now);
    let link = Arc::new(RelayLink::new(kernel.clone(), s, instance, clock));
    let barrier = Arc::new(Barrier::new(2));
    let answers: Vec<Answer> = [2u64, 3]
        .into_iter()
        .map(|id| {
            let (link, barrier) = (link.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                link.ask(&Ask::request(id, Route::Messages))
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().expect("joins"))
        .collect();
    let yes = answers.iter().filter(|a| **a == Answer::Yes).count();
    assert_eq!(yes, 1, "{answers:?}");
    assert!(answers.contains(&Answer::No(NoReason::SessionBudget)));
    let k = kernel.lock().unwrap();
    assert_eq!(k.session_count(s), 2);
    drop(k);
    // The rest of the channel goes through the same link.
    link.report(&Report::request(1, Outcome::ClientGone));
    link.finish(&FinalReport::default());
    assert_eq!(
        link.ask(&Ask::request(9, Route::Messages)),
        Answer::No(NoReason::GateClosed)
    );
}

// ---- A relay call after its launch has ended (CEN-BCFEE1802FF6) ----------

/// Every relay call on `relay`'s launch, which has ended: an ask, the
/// report of `unreported` (a yes from before the end) as refused upstream,
/// and a local refusal. Each is answered no or ignored, nothing is
/// recorded, and nothing is overdrawn.
fn calls_on_an_ended_launch(rig: &mut Rig, relay: &mut Relay, unreported: u64) {
    let before = rig.events.steps().len();
    assert_eq!(relay.ask(rig), Answer::No(NoReason::GateClosed));
    relay.report(
        rig,
        unreported,
        Outcome::UpstreamRefused {
            reason: UpstreamRefusal::CredentialRefused,
            upstream_status: 401,
            reset_at: None,
        },
    );
    relay.expired(rig);
    assert_eq!(rig.events.steps().len(), before, "nothing is recorded");
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
    assert!(
        rig.kernel
            .diagnostic_counts()
            .get(&("relay", "launch_ended"))
            .is_some_and(|n| *n >= 3)
    );
    // Its channel state is not kept, and a finish adds none.
    assert_eq!(rig.kernel.relay_launches(), 0);
    rig.kernel.relay_finish(
        relay.session,
        relay.instance,
        &FinalReport::default(),
        rig.now,
    );
    assert_eq!(rig.kernel.relay_launches(), 0);
}

#[test]
fn b2_b3_a_relay_call_after_its_session_quiesced_records_nothing() {
    let (mut rig, s, t) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    assert_eq!(rig.kernel.relay_launches(), 1);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.turn_result(s, t, true);
    rig.kernel
        .containment_returned(
            s,
            relay.instance,
            mitzo_kernel::ports::ContainOutcome::Quiesced,
            rig.now,
        )
        .expect("quiesced");
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    calls_on_an_ended_launch(&mut rig, &mut relay, 1);
}

#[test]
fn b2_b3_a_relay_call_after_its_session_closed_records_nothing() {
    let (mut rig, s, t) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    rig.turn_result(s, t, false);
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(
            s,
            relay.instance,
            mitzo_kernel::ports::ContainOutcome::Quiesced,
            rig.now,
        )
        .expect("quiesced");
    assert_eq!(rig.session(s).state, SessionState::Closed);
    calls_on_an_ended_launch(&mut rig, &mut relay, 1);
}

#[test]
fn b2_b3_a_relay_call_after_its_session_was_abandoned_records_nothing() {
    let (mut rig, s, t) = ready(100);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.ask(&mut rig), Answer::Yes);
    rig.turn_result(s, t, false);
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(
            s,
            relay.instance,
            mitzo_kernel::ports::ContainOutcome::Unavailable("scan".into()),
            rig.now,
        )
        .expect("unavailable");
    receipt(rig.send(json!({"method": "session.abandon", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Abandoned);
    calls_on_an_ended_launch(&mut rig, &mut relay, 1);
}

#[test]
fn a_finish_from_an_earlier_launch_keeps_no_channel_state() {
    let (mut rig, s, _) = ready(100);
    let i = rig.instance(s);
    rig.kernel
        .relay_finish(s, InstanceNo(i.0 + 7), &FinalReport::default(), rig.now);
    assert_eq!(rig.kernel.relay_launches(), 0);
    assert!(
        rig.kernel
            .diagnostic_counts()
            .contains_key(&("relay", "stale_launch"))
    );
}

// ---- A poisoned lock (CEN-AB49964E4CB5) ------------------------------------

#[test]
fn a_poisoned_lock_fail_stops_the_kernel_visibly() {
    let (rig, s, _) = ready(100);
    let instance = rig.instance(s);
    let now = rig.now;
    let Rig { kernel, .. } = rig;
    let kernel = Arc::new(Mutex::new(kernel));
    let clock: Clock = Arc::new(move || now);
    let link = RelayLink::new(kernel.clone(), s, instance, clock);
    let poisoner = kernel.clone();
    let panicked = std::thread::spawn(move || {
        let _held = poisoner.lock().expect("locks");
        panic!("a call panics while holding the kernel");
    })
    .join();
    assert!(panicked.is_err());
    assert_eq!(
        link.ask(&Ask::request(1, Route::Messages)),
        Answer::No(NoReason::GateClosed)
    );
    // Later calls are answered no too, and the failure is reported once.
    assert_eq!(
        link.ask(&Ask::request(2, Route::Messages)),
        Answer::No(NoReason::GateClosed)
    );
    let k = kernel.lock().unwrap_or_else(|p| p.into_inner());
    assert!(k.failed().is_some());
    assert_eq!(
        k.diagnostic_counts().get(&("relay", "lock_poisoned")),
        Some(&1)
    );
    assert_eq!(k.session_count(s), 0);
}
