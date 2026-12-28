//! Slice 4b of docs/flows.md section 11: the run ledger on the `journal`
//! crate and the runner's recovery (section 6.4), against a simulated disk,
//! a fake kernel, a fake inbox and a fake pull-request watch. No model and
//! no network.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use mitzo_flows::Definition;
use mitzo_flows::ledger::*;
use mitzo_flows::lists::{Gate, StopRule, TaskClass};
use mitzo_flows::machine::{Action, Event, GateState, Machine, Terminal};
use mitzo_flows::runner::*;
use mitzo_journal::sim::{FlushFault, PowerCut, SimDisk, WriteFault};
use mitzo_journal::{CreateOptions, Envelope, FailStop, Funding, Journal};
use serde_json::Value;

const CAPACITY: u64 = 1 << 20;
const RUN: &str = "run-1";

fn v1() -> &'static Definition {
    Box::leak(Box::new(common::valid("version-1.toml")))
}

fn clock() -> Box<dyn FnMut() -> u64> {
    let mut t = 1_797_900_000_000_u64;
    Box::new(move || {
        t += 1;
        t
    })
}

fn start_of(run: &str) -> Start {
    Start {
        run: run.to_owned(),
        work_item: "work-item-1".to_owned(),
        task_class: TaskClass::Server,
        repository: "example/repo".to_owned(),
        assignment: Assignment::Default,
        deadline_at: 1_798_000_000_000,
    }
}

// ---- Fakes ----------------------------------------------------------------

/// The inbox. Every call that reaches it is logged.
#[derive(Default)]
struct FakeInbox {
    /// Keys it holds a row for, with whether the row was delivered.
    rows: BTreeMap<String, bool>,
    /// Keys cancelled before any hand-over: a later hand-over is refused.
    cancelled: BTreeSet<String>,
    hand_overs: Vec<(String, String)>,
    cancels: Vec<String>,
    /// The next hand-over's answer is lost: it is not stored and the runner
    /// is told `unknown`.
    lose_next: bool,
    /// The inbox cannot say: status and cancel answer `unknown`.
    unsure: bool,
    /// Run when a hand-over is stored (to fail the disk then, say).
    on_store: Option<Box<dyn FnMut()>>,
}

impl Inbox for FakeInbox {
    fn hand_over(&mut self, key: &str, session: &str) -> HandoverOutcome {
        self.hand_overs.push((key.to_owned(), session.to_owned()));
        if self.cancelled.contains(key) {
            return HandoverOutcome::Refused {
                reason: "cancelled".into(),
            };
        }
        if std::mem::take(&mut self.lose_next) {
            return HandoverOutcome::Unknown;
        }
        self.rows.entry(key.to_owned()).or_insert(false);
        if let Some(f) = self.on_store.as_mut() {
            f();
        }
        HandoverOutcome::Accepted
    }

    fn status(&mut self, key: &str) -> Delivery {
        if self.unsure {
            Delivery::Unknown
        } else if self.rows.contains_key(key) {
            Delivery::Accepted
        } else {
            Delivery::NotHandedOver
        }
    }

    fn cancel(&mut self, key: &str) -> CancelAnswer {
        self.cancels.push(key.to_owned());
        if self.unsure {
            return CancelAnswer::Unknown;
        }
        match self.rows.get(key) {
            Some(true) => CancelAnswer::Delivered,
            Some(false) => {
                self.rows.remove(key);
                self.cancelled.insert(key.to_owned());
                CancelAnswer::Prevented
            }
            None => {
                self.cancelled.insert(key.to_owned());
                CancelAnswer::Prevented
            }
        }
    }
}

/// The kernel: every command it receives is logged.
#[derive(Default)]
struct FakeKernel {
    commands: Vec<String>,
    received: BTreeSet<String>,
    turns: BTreeSet<String>,
}

impl Kernel for FakeKernel {
    fn restart(&mut self, id: &str, session: &str) -> RestartOutcome {
        self.commands.push(format!("restart {id} {session}"));
        self.received.insert(id.to_owned());
        RestartOutcome::Done
    }

    fn restart_outcome(&mut self, id: &str) -> RestartOutcome {
        if self.received.contains(id) {
            RestartOutcome::Done
        } else {
            RestartOutcome::NotReceived
        }
    }

    fn has_turn(&mut self, session: &str) -> bool {
        self.turns.contains(session)
    }
}

#[derive(Default)]
struct FakeWatch {
    facts: Vec<Event>,
    reads: usize,
}

impl Watch for FakeWatch {
    fn read(&mut self, _run: &str) -> Vec<Event> {
        self.reads += 1;
        self.facts.clone()
    }
}

// ---- Helpers --------------------------------------------------------------

fn new_ledger(disk: &SimDisk) -> Ledger<SimDisk> {
    Ledger::create(disk.clone(), FailStop::isolated(), CAPACITY, 7).unwrap()
}

/// After a crash: drop what was not flushed and open the ledger again, as
/// a new process would.
fn reopen(disk: &SimDisk) -> (Ledger<SimDisk>, Vec<Record>) {
    disk.power_cut(PowerCut::DROP_ALL);
    Ledger::open(disk.clone(), FailStop::isolated()).unwrap()
}

/// The records on the disk, read through recovery without opening it for
/// writing.
fn records(disk: &SimDisk) -> Vec<Record> {
    let rec = mitzo_journal::recover(&mut disk.read_only()).unwrap();
    rec.records
        .iter()
        .map(|r| {
            let v: Value = serde_json::from_slice(&r.envelope.payload).unwrap();
            Record::from_json(&v).unwrap()
        })
        .collect()
}

fn types(rs: &[Record]) -> Vec<String> {
    rs.iter()
        .map(|r| r.entry.record_type().to_owned())
        .collect()
}

fn count(rs: &[Record], ty: &str) -> usize {
    rs.iter().filter(|r| r.entry.record_type() == ty).count()
}

fn sessions(runner: &Runner<'_, SimDisk>) -> Vec<(String, StartOutcome)> {
    runner
        .opens()
        .iter()
        .enumerate()
        .flat_map(|(i, o)| {
            [
                (
                    o.open_id.clone(),
                    StartOutcome::Confirmed {
                        session: Some(format!("{}", 11 + i)),
                    },
                ),
                (
                    o.grant_id.clone(),
                    StartOutcome::Confirmed { session: None },
                ),
            ]
        })
        .collect()
}

/// A run whose start the gateway has confirmed in full, and the step
/// machine's first actions for it.
fn running(disk: &SimDisk) -> (Runner<'static, SimDisk>, Vec<Action>) {
    let def = v1();
    let mut r = Runner::start(def, new_ledger(disk), clock(), start_of(RUN)).unwrap();
    for (id, o) in sessions(&r) {
        r.report_start(&id, o).unwrap();
    }
    assert_eq!(
        r.state(),
        &RunState::Running {
            step: "design".into()
        }
    );
    let (_m, actions) = Machine::start(def, RUN, TaskClass::Server);
    (r, actions)
}

fn first_execution(actions: &[Action]) -> String {
    match actions.first() {
        Some(Action::Deliver { execution, .. }) => execution.clone(),
        a => panic!("first action is not a delivery: {a:?}"),
    }
}

// ---- Acceptance tests -----------------------------------------------------

#[test]
fn a_crash_between_a_start_intent_and_its_outcomes_leaves_the_run_waiting_and_sends_nothing() {
    let disk = SimDisk::new();
    let def = v1();
    let mut r = Runner::start(def, new_ledger(&disk), clock(), start_of(RUN)).unwrap();
    // The gateway reports one outcome, then the process dies part way.
    let first = r.opens()[0].open_id.clone();
    r.report_start(
        &first,
        StartOutcome::Confirmed {
            session: Some("11".into()),
        },
    )
    .unwrap();
    drop(r);

    let (ledger, recs) = reopen(&disk);
    let (mut inbox, mut kernel, mut watch): (FakeInbox, FakeKernel, FakeWatch) = Default::default();
    let (mut r, _) = Runner::recover(
        def,
        ledger,
        &recs,
        clock(),
        &mut inbox,
        &mut kernel,
        &mut watch,
    )
    .unwrap();
    assert_eq!(
        r.state(),
        &RunState::Waiting(WaitingReason::StartUnconfirmed)
    );
    // Recovery settles an open or a grant only by the gateway's report: the
    // runner sent nothing, and it delivers nothing.
    assert!(kernel.commands.is_empty(), "{:?}", kernel.commands);
    assert!(inbox.hand_overs.is_empty());
    let (_m, actions) = Machine::start(def, RUN, TaskClass::Server);
    assert!(matches!(
        r.perform(&actions, &mut inbox),
        Err(RunnerError::NotRunning(RunState::Waiting(
            WaitingReason::StartUnconfirmed
        )))
    ));
    assert!(inbox.hand_overs.is_empty());

    // The gateway, back, reports the rest: the run starts.
    for (id, o) in sessions(&r) {
        r.report_start(&id, o).unwrap();
    }
    assert_eq!(
        r.state(),
        &RunState::Running {
            step: "design".into()
        }
    );
    assert!(kernel.commands.is_empty());
}

#[test]
fn reported_outcomes_complete_the_start_once() {
    let disk = SimDisk::new();
    let (mut r, _) = running(&disk);
    let before = records(&disk);
    assert_eq!(count(&before, "start_outcome"), 6);
    // The gateway reports every outcome again (after its own restart, say).
    for (id, o) in sessions(&r) {
        r.report_start(&id, o).unwrap();
    }
    let after = records(&disk);
    assert_eq!(after.len(), before.len(), "a repeat writes nothing");
    let running: Vec<_> = after
        .iter()
        .filter(|x| matches!(x.entry, Entry::RunState(RunState::Running { .. })))
        .collect();
    assert_eq!(running.len(), 1, "{:?}", types(&after));
}

#[test]
fn a_refused_open_ends_the_start_start_incomplete() {
    let disk = SimDisk::new();
    let def = v1();
    let mut r = Runner::start(def, new_ledger(&disk), clock(), start_of(RUN)).unwrap();
    let ids = sessions(&r);
    r.report_start(&ids[0].0, ids[0].1.clone()).unwrap();
    r.report_start(
        &ids[2].0,
        StartOutcome::Refused {
            reason: "route not admitted".into(),
        },
    )
    .unwrap();
    assert_eq!(
        r.state(),
        &RunState::Failed {
            step: None,
            code: "start_incomplete".into()
        }
    );
    // An open confirmed later is still recorded, so its session is listed
    // for the owner to close; the run stays failed, written once.
    let before = records(&disk);
    r.report_start(&ids[4].0, ids[4].1.clone()).unwrap();
    let after = records(&disk);
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(after.last().unwrap().entry.record_type(), "start_outcome");
    assert_eq!(count(&after, "run_state"), count(&before, "run_state"));
    assert!(matches!(r.state(), RunState::Failed { step: None, .. }));
    let opened = vec![
        (r.opens()[0].role.clone(), "11".to_owned()),
        (r.opens()[2].role.clone(), "13".to_owned()),
    ];
    assert_eq!(r.opened_sessions(), opened);
    // A repeat of that outcome writes nothing.
    r.report_start(&ids[4].0, ids[4].1.clone()).unwrap();
    assert_eq!(records(&disk).len(), after.len());
    // Recovery keeps it failed, with the same sessions listed.
    drop(r);
    let (ledger, recs) = reopen(&disk);
    let (mut inbox, mut kernel, mut watch): (FakeInbox, FakeKernel, FakeWatch) = Default::default();
    let (r, _) = Runner::recover(
        def,
        ledger,
        &recs,
        clock(),
        &mut inbox,
        &mut kernel,
        &mut watch,
    )
    .unwrap();
    assert!(matches!(r.state(), RunState::Failed { step: None, .. }));
    assert_eq!(r.opened_sessions(), opened);
}

#[test]
fn opens_confirmed_after_the_owner_cancelled_the_start_are_still_recorded() {
    let disk = SimDisk::new();
    let def = v1();
    let mut r = Runner::start(def, new_ledger(&disk), clock(), start_of(RUN)).unwrap();
    let ids = sessions(&r);
    r.report_start(&ids[0].0, ids[0].1.clone()).unwrap();
    let mut inbox = FakeInbox::default();
    r.stop(
        StopCause::OwnerCancel {
            command: "cmd-9".into(),
        },
        &mut inbox,
    )
    .unwrap();
    assert_eq!(r.state(), &RunState::Cancelled);
    // The gateway had already sent the rest; they arrive after the cancel.
    let before = records(&disk);
    for (id, o) in &ids[1..] {
        r.report_start(id, o.clone()).unwrap();
    }
    let after = records(&disk);
    assert_eq!(
        count(&after, "start_outcome"),
        count(&before, "start_outcome") + ids.len() - 1
    );
    assert_eq!(count(&after, "run_state"), count(&before, "run_state"));
    assert_eq!(r.state(), &RunState::Cancelled);
    // Every opened session is listed for the owner to close.
    let want: Vec<(String, String)> = r
        .opens()
        .iter()
        .enumerate()
        .map(|(i, o)| (o.role.clone(), format!("{}", 11 + i)))
        .collect();
    assert_eq!(r.opened_sessions(), want);
    assert!(inbox.hand_overs.is_empty());
}

#[test]
fn an_outcome_not_received_waits_for_the_owners_finish_starting() {
    let disk = SimDisk::new();
    let def = v1();
    let mut r = Runner::start(def, new_ledger(&disk), clock(), start_of(RUN)).unwrap();
    let ids = sessions(&r);
    for (id, o) in &ids[1..] {
        r.report_start(id, o.clone()).unwrap();
    }
    r.report_start(&ids[0].0, StartOutcome::NotReceived)
        .unwrap();
    assert_eq!(
        r.state(),
        &RunState::Waiting(WaitingReason::StartUnconfirmed)
    );
    // The owner's "finish starting" has the gateway send it again.
    r.report_start(&ids[0].0, ids[0].1.clone()).unwrap();
    assert_eq!(
        r.state(),
        &RunState::Running {
            step: "design".into()
        }
    );
}

#[test]
fn a_crash_between_intent_and_hand_over_hands_over_once() {
    for fault in [FlushFault::AfterPersist, FlushFault::LoseAck] {
        let disk = SimDisk::new();
        let def = v1();
        let (mut r, actions) = running(&disk);
        let mut inbox = FakeInbox::default();
        // The intents reach the disk, but the runner never learns it: it
        // stops before the hand-over.
        disk.fail_next_flush(fault);
        assert!(matches!(
            r.perform(&actions, &mut inbox),
            Err(RunnerError::Halted {
                stage: "ledger_flush",
                ..
            })
        ));
        assert!(inbox.hand_overs.is_empty(), "{fault:?}");
        drop(r);

        let (ledger, recs) = reopen(&disk);
        let (mut kernel, mut watch) = (FakeKernel::default(), FakeWatch::default());
        let (r, _) = Runner::recover(
            def,
            ledger,
            &recs,
            clock(),
            &mut inbox,
            &mut kernel,
            &mut watch,
        )
        .unwrap();
        let key = first_execution(&actions);
        // The design step is the planner's; roles are opened in name order
        // (implementer 11, planner 12, reviewer 13).
        assert_eq!(inbox.hand_overs, vec![(key.clone(), "12".to_owned())]);
        assert!(matches!(r.state(), RunState::Running { .. }));
        drop(r);

        // A second recovery finds it accepted, and hands over nothing more.
        let (ledger, recs) = reopen(&disk);
        let (_r, _) = Runner::recover(
            def,
            ledger,
            &recs,
            clock(),
            &mut inbox,
            &mut kernel,
            &mut watch,
        )
        .unwrap();
        assert_eq!(inbox.hand_overs.len(), 1, "{fault:?}");
    }
}

#[test]
fn a_crash_after_the_inbox_took_a_hand_over_does_not_hand_it_over_again() {
    let disk = SimDisk::new();
    let def = v1();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox::default();
    // The inbox stores it; the write of its outcome then fails.
    let d = disk.clone();
    inbox.on_store = Some(Box::new(move || d.fail_next_write(WriteFault::BeforeWrite)));
    assert!(matches!(
        r.perform(&actions, &mut inbox),
        Err(RunnerError::Halted {
            stage: "ledger_append",
            ..
        })
    ));
    assert_eq!(inbox.hand_overs.len(), 1);
    inbox.on_store = None;
    drop(r);

    let (ledger, recs) = reopen(&disk);
    let (mut kernel, mut watch) = (FakeKernel::default(), FakeWatch::default());
    let (r, _) = Runner::recover(
        def,
        ledger,
        &recs,
        clock(),
        &mut inbox,
        &mut kernel,
        &mut watch,
    )
    .unwrap();
    assert_eq!(
        inbox.hand_overs.len(),
        1,
        "asked by key, not handed over again"
    );
    assert!(matches!(r.state(), RunState::Running { .. }));
    let recs = records(&disk);
    assert!(recs.iter().any(|x| matches!(
        &x.entry,
        Entry::HandoverOutcome {
            outcome: HandoverOutcome::Accepted,
            ..
        }
    )));
}

#[test]
fn a_stop_with_a_queued_hand_over_cancels_it_and_waits_on_an_unknown_answer() {
    let disk = SimDisk::new();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox::default();
    r.perform(&actions, &mut inbox).unwrap();
    let key = first_execution(&actions);
    assert_eq!(inbox.rows.get(&key), Some(&false), "queued, not delivered");

    // The inbox cannot answer the cancel yet.
    inbox.unsure = true;
    r.stop(StopCause::Rule(StopRule::ReviewRounds), &mut inbox)
        .unwrap();
    assert_eq!(inbox.cancels, vec![key.clone()]);
    assert_eq!(
        r.state(),
        &RunState::Waiting(WaitingReason::DeliveryUnknown)
    );
    let recs = records(&disk);
    let stop_at = types(&recs)
        .iter()
        .position(|t| t == "stop_intent")
        .unwrap();
    let cancel_at = types(&recs)
        .iter()
        .position(|t| t == "cancel_settled")
        .unwrap();
    assert!(stop_at < cancel_at, "the stop intent is written first");
    assert!(!recs.iter().any(|x| matches!(
        x.entry,
        Entry::CancelSettled {
            answer: CancelAnswer::Prevented,
            ..
        }
    )));

    // It never claims prevented before the inbox does; once it answers,
    // the run is stopped.
    inbox.unsure = false;
    r.settle(&mut inbox).unwrap();
    assert_eq!(inbox.cancels.len(), 2);
    assert_eq!(r.state(), &RunState::Stopped(StopRule::ReviewRounds));
    assert!(inbox.rows.is_empty(), "prevented");
}

#[test]
fn the_owners_cancel_ends_the_run_cancelled_once_its_hand_overs_settle() {
    let disk = SimDisk::new();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox::default();
    r.perform(&actions, &mut inbox).unwrap();
    let key = first_execution(&actions);
    inbox.rows.insert(key, true); // delivered meanwhile
    r.stop(
        StopCause::OwnerCancel {
            command: "cmd-42".into(),
        },
        &mut inbox,
    )
    .unwrap();
    assert_eq!(r.state(), &RunState::Cancelled);
}

#[test]
fn nothing_is_handed_over_after_a_stop_intent() {
    let disk = SimDisk::new();
    let def = v1();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox::default();
    let mut kernel = FakeKernel::default();
    r.stop(StopCause::Rule(StopRule::Deadline), &mut inbox)
        .unwrap();
    assert!(matches!(
        r.perform(&actions, &mut inbox),
        Err(RunnerError::Stopped)
    ));
    assert!(matches!(
        r.restart("implementer", &mut kernel),
        Err(RunnerError::Stopped)
    ));
    assert!(inbox.hand_overs.is_empty());
    assert!(kernel.commands.is_empty());

    // Nor by recovery: a hand-over whose answer was lost, then a stop whose
    // cancel was unknown, then a crash.
    let disk = SimDisk::new();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox {
        lose_next: true,
        ..FakeInbox::default()
    };
    r.perform(&actions, &mut inbox).unwrap();
    assert_eq!(
        r.state(),
        &RunState::Waiting(WaitingReason::DeliveryUnknown)
    );
    inbox.unsure = true;
    r.stop(StopCause::Rule(StopRule::Deadline), &mut inbox)
        .unwrap();
    drop(r);
    let calls = inbox.hand_overs.len();

    inbox.unsure = false;
    let (ledger, recs) = reopen(&disk);
    let mut watch = FakeWatch::default();
    let (r, _) = Runner::recover(
        def,
        ledger,
        &recs,
        clock(),
        &mut inbox,
        &mut kernel,
        &mut watch,
    )
    .unwrap();
    assert_eq!(
        inbox.hand_overs.len(),
        calls,
        "recovery handed nothing over"
    );
    assert!(inbox.rows.is_empty());
    assert_eq!(r.state(), &RunState::Stopped(StopRule::Deadline));
}

#[test]
fn a_failed_write_stops_the_runner() {
    let disk = SimDisk::new();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox::default();
    let mut kernel = FakeKernel::default();
    disk.fail_next_write(WriteFault::BeforeWrite);
    let err = r.perform(&actions, &mut inbox).unwrap_err();
    assert!(
        matches!(
            err,
            RunnerError::Halted {
                stage: "ledger_append",
                ..
            }
        ),
        "{err:?}"
    );
    assert!(inbox.hand_overs.is_empty(), "no intent, no hand-over");
    assert!(r.halted().is_some());

    // Every later call is refused without touching the disk.
    let writes = disk.writes_attempted();
    assert!(matches!(
        r.perform(&actions, &mut inbox),
        Err(RunnerError::Halted { .. })
    ));
    assert!(matches!(
        r.stop(StopCause::Rule(StopRule::OwnerStop), &mut inbox),
        Err(RunnerError::Halted { .. })
    ));
    assert!(matches!(
        r.restart("implementer", &mut kernel),
        Err(RunnerError::Halted { .. })
    ));
    assert!(matches!(
        r.report_start("run-1/open/planner", StartOutcome::NotReceived),
        Err(RunnerError::Halted { .. })
    ));
    assert_eq!(disk.writes_attempted(), writes);
    assert!(inbox.hand_overs.is_empty() && inbox.cancels.is_empty());
    assert!(kernel.commands.is_empty());
}

#[test]
fn the_machine_cannot_end_a_run_that_is_stopping_or_has_ended() {
    let ready = [Action::Ended(Terminal::ReadyToLand)];
    let failed = [Action::Ended(Terminal::Failed {
        step: "review".into(),
        code: "report_invalid".into(),
    })];

    // After the owner's cancel.
    let disk = SimDisk::new();
    let (mut r, _) = running(&disk);
    let mut inbox = FakeInbox::default();
    r.stop(
        StopCause::OwnerCancel {
            command: "cmd-1".into(),
        },
        &mut inbox,
    )
    .unwrap();
    assert_eq!(r.state(), &RunState::Cancelled);
    let n = records(&disk).len();
    for a in [&ready[..], &failed[..]] {
        assert!(matches!(
            r.perform(a, &mut inbox),
            Err(RunnerError::Stopped)
        ));
    }
    assert_eq!(records(&disk).len(), n, "no run_state written");
    assert_eq!(r.state(), &RunState::Cancelled);

    // While a stop waits on an unknown cancel answer.
    let disk = SimDisk::new();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox::default();
    r.perform(&actions, &mut inbox).unwrap();
    inbox.unsure = true;
    r.stop(StopCause::Rule(StopRule::Deadline), &mut inbox)
        .unwrap();
    let waiting = RunState::Waiting(WaitingReason::DeliveryUnknown);
    assert_eq!(r.state(), &waiting);
    let n = records(&disk).len();
    for a in [&ready[..], &failed[..]] {
        assert!(matches!(
            r.perform(a, &mut inbox),
            Err(RunnerError::Stopped)
        ));
    }
    assert_eq!(records(&disk).len(), n, "no run_state written");
    assert_eq!(r.state(), &waiting);

    // After a start that ended incomplete, with no stop.
    let disk = SimDisk::new();
    let mut r = Runner::start(v1(), new_ledger(&disk), clock(), start_of(RUN)).unwrap();
    let id = r.opens()[0].open_id.clone();
    r.report_start(
        &id,
        StartOutcome::Refused {
            reason: "route not admitted".into(),
        },
    )
    .unwrap();
    let n = records(&disk).len();
    assert!(matches!(
        r.perform(&ready, &mut inbox),
        Err(RunnerError::Ended(RunState::Failed { .. }))
    ));
    assert_eq!(records(&disk).len(), n);
}

/// A ledger just large enough for a run's start, so the reserve is all that
/// is left once the start is recorded.
fn tight(run: &str) -> (SimDisk, Runner<'static, SimDisk>) {
    let mut capacity = RESERVE + 128;
    loop {
        let disk = SimDisk::new();
        let ledger = Ledger::create(disk.clone(), FailStop::isolated(), capacity, 7).unwrap();
        match Runner::start(v1(), ledger, clock(), start_of(run)) {
            Ok(r) => return (disk, r),
            Err(RunnerError::NoCapacity { .. }) => capacity += 8,
            Err(e) => panic!("{e}"),
        }
        assert!(capacity < RESERVE + 16 * 1024, "no capacity fits a start");
    }
}

#[test]
fn a_full_ledger_refuses_new_work_but_still_stops_the_run() {
    let (disk, mut r) = tight(RUN);
    for (id, o) in sessions(&r) {
        r.report_start(&id, o).unwrap();
    }
    assert!(matches!(r.state(), RunState::Running { .. }));
    let (_m, actions) = Machine::start(v1(), RUN, TaskClass::Server);
    let mut inbox = FakeInbox::default();
    let mut kernel = FakeKernel::default();
    let n = records(&disk).len();

    // A hand-over and a fresh start would eat into the reserve: each is
    // refused, nothing is written or sent, and the runner goes on.
    let err = r.perform(&actions, &mut inbox).unwrap_err();
    assert!(
        matches!(
            err,
            RunnerError::NoCapacity {
                stage: "ledger_capacity",
                ..
            }
        ),
        "{err:?}"
    );
    assert!(matches!(
        r.restart("implementer", &mut kernel),
        Err(RunnerError::NoCapacity { .. })
    ));
    assert!(inbox.hand_overs.is_empty() && kernel.commands.is_empty());
    assert!(r.halted().is_none());
    // Nothing of the refused step was appended, so nothing of it can become
    // durable with a later flush.
    assert_eq!(records(&disk).len(), n);

    // The stop and its records are funded by the reserve.
    r.stop(StopCause::Rule(StopRule::OwnerStop), &mut inbox)
        .unwrap();
    assert_eq!(r.state(), &RunState::Stopped(StopRule::OwnerStop));
    let recs = records(&disk);
    assert_eq!(count(&recs, "stop_intent"), 1);
    assert_eq!(
        types(&recs).last().map(String::as_str),
        Some("run_state"),
        "{:?}",
        types(&recs)
    );
    assert_eq!(
        count(&recs, "step_intent") + count(&recs, "handover_intent"),
        0
    );
}

#[test]
fn recovery_refuses_a_definition_other_than_the_pinned_one() {
    let disk = SimDisk::new();
    let (r, _) = running(&disk);
    drop(r);
    let mut other = v1().clone();
    other.version += 1;
    let other: &'static Definition = Box::leak(Box::new(other));
    let (ledger, recs) = reopen(&disk);
    let (mut inbox, mut kernel, mut watch): (FakeInbox, FakeKernel, FakeWatch) = Default::default();
    let err = Runner::recover(
        other,
        ledger,
        &recs,
        clock(),
        &mut inbox,
        &mut kernel,
        &mut watch,
    )
    .unwrap_err();
    match err {
        RunnerError::DefinitionMismatch { pinned, given } => {
            assert_eq!(pinned.1, v1().version);
            assert_eq!(given.1, v1().version + 1);
            assert_ne!(pinned.2, given.2, "the digests differ");
        }
        e => panic!("expected a mismatch, got {e:?}"),
    }
    assert_eq!(watch.reads, 0, "nothing was read for the wrong version");
    assert!(inbox.hand_overs.is_empty() && kernel.commands.is_empty());
}

// ---- Recovery's other rows ------------------------------------------------

#[test]
fn a_fresh_start_not_received_is_repeated_only_while_the_session_has_no_turn() {
    for has_turn in [false, true] {
        let disk = SimDisk::new();
        let def = v1();
        let (mut r, _) = running(&disk);
        let mut kernel = FakeKernel::default();
        // The restart intent is durable; the runner stops before sending.
        disk.fail_next_flush(FlushFault::AfterPersist);
        assert!(r.restart("implementer", &mut kernel).is_err());
        // The append went through, so the flush that failed was the intent's.
        assert!(kernel.commands.is_empty());
        drop(r);

        let session = "11".to_owned(); // implementer is the first opened role
        if has_turn {
            kernel.turns.insert(session.clone());
        }
        let (ledger, recs) = reopen(&disk);
        let (mut inbox, mut watch) = (FakeInbox::default(), FakeWatch::default());
        let (_r, _) = Runner::recover(
            def,
            ledger,
            &recs,
            clock(),
            &mut inbox,
            &mut kernel,
            &mut watch,
        )
        .unwrap();
        let expected = usize::from(!has_turn);
        assert_eq!(kernel.commands.len(), expected, "has_turn {has_turn}");
        let recs = records(&disk);
        let outcome = recs.iter().rev().find_map(|x| match &x.entry {
            Entry::RestartOutcome { outcome, .. } => Some(outcome.clone()),
            _ => None,
        });
        let want = if has_turn {
            RestartOutcome::NotReceived
        } else {
            RestartOutcome::Done
        };
        assert_eq!(outcome, Some(want));
    }
}

#[test]
fn recovery_reads_the_gates_again_from_pull_request_watch() {
    let disk = SimDisk::new();
    let def = v1();
    let (r, _) = running(&disk);
    drop(r);
    let fact = Event::Gate {
        gate: Gate::CiGreen,
        head: "a".repeat(40),
        state: GateState::Holds,
        fact: "check-1".into(),
    };
    let mut watch = FakeWatch {
        facts: vec![fact.clone()],
        reads: 0,
    };
    let (ledger, recs) = reopen(&disk);
    let (mut inbox, mut kernel) = (FakeInbox::default(), FakeKernel::default());
    let (_r, facts) = Runner::recover(
        def,
        ledger,
        &recs,
        clock(),
        &mut inbox,
        &mut kernel,
        &mut watch,
    )
    .unwrap();
    assert_eq!(facts, vec![fact]);
    assert_eq!(watch.reads, 1);
}

#[test]
fn an_unknown_hand_over_is_settled_by_asking_the_inbox_by_its_key() {
    let disk = SimDisk::new();
    let (mut r, actions) = running(&disk);
    let mut inbox = FakeInbox {
        lose_next: true,
        ..FakeInbox::default()
    };
    r.perform(&actions, &mut inbox).unwrap();
    assert_eq!(
        r.state(),
        &RunState::Waiting(WaitingReason::DeliveryUnknown)
    );
    // Still unknown: it waits, and hands nothing over.
    inbox.unsure = true;
    r.settle(&mut inbox).unwrap();
    assert_eq!(inbox.hand_overs.len(), 1);
    assert_eq!(
        r.state(),
        &RunState::Waiting(WaitingReason::DeliveryUnknown)
    );
    // Not handed over after all: handed over once, under the same key.
    inbox.unsure = false;
    r.settle(&mut inbox).unwrap();
    let key = first_execution(&actions);
    assert_eq!(inbox.hand_overs.len(), 2);
    assert_eq!(inbox.hand_overs[1].0, key);
    assert_eq!(
        r.state(),
        &RunState::Running {
            step: "design".into()
        }
    );
    // A repeat of the execution hands nothing over.
    r.perform(&actions, &mut inbox).unwrap();
    assert_eq!(inbox.hand_overs.len(), 2);
}

// ---- The ledger itself ----------------------------------------------------

#[test]
fn a_damaged_record_is_refused_not_skipped() {
    let disk = SimDisk::new();
    let (r, _) = running(&disk);
    drop(r);
    disk.power_cut(PowerCut::DROP_ALL);
    let (mut journal, _) = Journal::open(disk.clone(), FailStop::isolated()).unwrap();
    let seq = journal.next_seq();
    journal
        .append(
            &Envelope::new(ENVELOPE_VERSION, b"not json".to_vec()),
            Funding::Reserve,
        )
        .unwrap();
    journal.flush().unwrap();
    drop(journal);
    match Ledger::open(disk.clone(), FailStop::isolated()) {
        Err(LedgerError::Damaged { seq: s, .. }) => assert_eq!(s, seq),
        other => panic!("expected damaged, got {other:?}"),
    }
    // An envelope of another version is refused too.
    let disk = SimDisk::new();
    let mut journal = Journal::create(
        disk.clone(),
        FailStop::isolated(),
        CreateOptions {
            generation: 1,
            first_seq: 0,
            capacity: CAPACITY,
            salt: 1,
            committed: 0,
        },
    )
    .unwrap();
    journal
        .append(
            &Envelope::new(ENVELOPE_VERSION + 1, b"{}".to_vec()),
            Funding::Reserve,
        )
        .unwrap();
    journal.flush().unwrap();
    drop(journal);
    assert!(matches!(
        Ledger::open(disk, FailStop::isolated()),
        Err(LedgerError::Damaged { seq: 0, .. })
    ));
}

#[test]
fn every_record_round_trips_and_matches_the_record_schema() {
    // Write every record this slice writes, in their variants.
    let disk = SimDisk::new();
    let def = v1();
    let mut r = Runner::start(def, new_ledger(&disk), clock(), start_of(RUN)).unwrap();
    let ids = sessions(&r);
    r.report_start(&ids[0].0, StartOutcome::NotReceived)
        .unwrap();
    for (id, o) in &ids {
        r.report_start(id, o.clone()).unwrap();
    }
    let mut inbox = FakeInbox {
        lose_next: true,
        ..FakeInbox::default()
    };
    let mut kernel = FakeKernel::default();
    let (_m, actions) = Machine::start(def, RUN, TaskClass::Server);
    r.perform(&actions, &mut inbox).unwrap();
    r.settle(&mut inbox).unwrap();
    r.restart("implementer", &mut kernel).unwrap();
    inbox.unsure = true;
    r.stop(StopCause::Rule(StopRule::GateReturns), &mut inbox)
        .unwrap();
    inbox.unsure = false;
    r.settle(&mut inbox).unwrap();
    drop(r);

    let disk2 = SimDisk::new();
    let mut r2 = Runner::start(def, new_ledger(&disk2), clock(), start_of("run-2")).unwrap();
    let ids2 = sessions(&r2);
    r2.report_start(
        &ids2[1].0,
        StartOutcome::Refused {
            reason: "grant refused".into(),
        },
    )
    .unwrap();
    drop(r2);

    let disk3 = SimDisk::new();
    let (mut r3, _) = running(&disk3);
    r3.stop(
        StopCause::OwnerCancel {
            command: "cmd-7".into(),
        },
        &mut inbox,
    )
    .unwrap();
    drop(r3);

    // A trial-drawn run records its draw, as the schema requires.
    let disk4 = SimDisk::new();
    let trial = TrialDraw {
        seed: "trial-seed-1".into(),
        block: 3,
        draw: 1,
    };
    let r4 = Runner::start(
        def,
        new_ledger(&disk4),
        clock(),
        Start {
            assignment: Assignment::TrialDraw(trial.clone()),
            ..start_of("run-4")
        },
    )
    .unwrap();
    drop(r4);
    let started = records(&disk4)
        .into_iter()
        .find(|x| x.entry.record_type() == "run_started")
        .unwrap();
    assert_eq!(started.to_json()["data"]["trial"]["block"], 3);
    match &started.entry {
        Entry::RunStarted(s) => assert_eq!(s.assignment, Assignment::TrialDraw(trial)),
        e => panic!("{e:?}"),
    }
    // A trial_draw record without its draw does not read.
    let mut no_draw = started.to_json();
    no_draw["data"].as_object_mut().unwrap().remove("trial");
    assert!(Record::from_json(&no_draw).is_err());

    let mut all = records(&disk);
    all.extend(records(&disk2));
    all.extend(records(&disk3));
    all.extend(records(&disk4));
    let seen: BTreeSet<String> = all
        .iter()
        .map(|x| x.entry.record_type().to_owned())
        .collect();
    for ty in [
        "run_started",
        "start_outcome",
        "step_intent",
        "handover_intent",
        "handover_outcome",
        "restart_intent",
        "restart_outcome",
        "stop_intent",
        "cancel_settled",
        "run_state",
    ] {
        assert!(seen.contains(ty), "no {ty} written: {seen:?}");
    }

    let schema = Schema::load();
    let mut errors = Vec::new();
    for rec in &all {
        let v = rec.to_json();
        assert_eq!(&Record::from_json(&v).unwrap(), rec, "round trip");
        for e in schema.check(&v) {
            errors.push(format!("{v}: {e}"));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));

    // Every record type the ledger knows is in the schema's closed list.
    let listed: BTreeSet<String> = schema.record["$defs"]["record_type"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_owned())
        .collect();
    assert!(seen.is_subset(&listed));
}

/// `examples/records.json` and `examples/scorecards.json` against their
/// schemas: every sample in `valid` is accepted and every one in `invalid`
/// is refused.
#[test]
fn every_record_and_scorecard_sample_is_judged_as_its_file_says() {
    let schema = Schema::load();
    let mut wrong = Vec::new();

    let file = common::json("examples/records.json");
    let (valid, invalid) = samples(&file);
    for v in valid {
        for e in schema.check(v) {
            wrong.push(format!("listed valid, but refused: {v}: {e}"));
        }
    }
    for c in invalid {
        if schema.check(sample(c, "record")).is_empty() {
            wrong.push(format!("listed invalid, but accepted: {}", c["name"]));
        }
    }

    let file = common::json("examples/scorecards.json");
    let (valid, invalid) = samples(&file);
    for c in valid {
        for e in schema.check_scorecard(sample(c, "scorecard")) {
            wrong.push(format!("listed valid, but refused: {}: {e}", c["name"]));
        }
    }
    for c in invalid {
        if schema.check_scorecard(sample(c, "scorecard")).is_empty() {
            wrong.push(format!("listed invalid, but accepted: {}", c["name"]));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A samples file's `valid` and `invalid` lists, neither empty.
fn samples(file: &Value) -> (&[Value], &[Value]) {
    let list = |key: &str| file[key].as_array().unwrap().as_slice();
    let (valid, invalid) = (list("valid"), list("invalid"));
    assert!(!valid.is_empty() && !invalid.is_empty());
    (valid, invalid)
}

/// The object an entry holds under `key`. A missing or misspelt key would
/// read as null, which every schema refuses, so it fails here instead.
fn sample<'a>(entry: &'a Value, key: &str) -> &'a Value {
    let v = &entry[key];
    assert!(v.is_object(), "no {key} object in {entry}");
    v
}

// ---- A small checker for the record and scorecard schemas -----------------

/// The JSON Schema keywords `record.schema.json`, `scorecard.schema.json`
/// and `common.schema.json` use, enough to check the records written here
/// and the samples: `$ref`, `type`, `enum`, `const`, `required`,
/// `properties`, `additionalProperties`, `items`, `minItems`, `minimum`,
/// `minLength`, `maxLength`, `allOf`, `oneOf`, `not` and
/// `if`/`then`/`else`. `pattern` and `propertyNames` are not checked (no
/// regular-expression engine here), so a sample that only one of them
/// refuses would be reported as accepted.
struct Schema {
    record: Value,
    scorecard: Value,
    common: Value,
}

impl Schema {
    fn load() -> Self {
        Schema {
            record: common::json("record.schema.json"),
            scorecard: common::json("scorecard.schema.json"),
            common: common::json("common.schema.json"),
        }
    }

    fn check(&self, v: &Value) -> Vec<String> {
        let mut errs = Vec::new();
        self.validate(&self.record, &self.record, v, "", &mut errs);
        errs
    }

    fn check_scorecard(&self, v: &Value) -> Vec<String> {
        let mut errs = Vec::new();
        self.validate(&self.scorecard, &self.scorecard, v, "", &mut errs);
        errs
    }

    fn resolve<'a>(&'a self, doc: &'a Value, r: &str) -> (&'a Value, &'a Value) {
        let (file, pointer) = r.split_once('#').unwrap_or((r, ""));
        let doc = match file {
            "" => doc,
            "common.schema.json" => &self.common,
            "record.schema.json" => &self.record,
            "scorecard.schema.json" => &self.scorecard,
            f => panic!("unknown schema file {f}"),
        };
        let target = doc
            .pointer(pointer)
            .unwrap_or_else(|| panic!("unresolved $ref {r}"));
        (doc, target)
    }

    fn ok(&self, doc: &Value, s: &Value, v: &Value) -> bool {
        let mut e = Vec::new();
        self.validate(doc, s, v, "", &mut e);
        e.is_empty()
    }

    fn validate(&self, doc: &Value, s: &Value, v: &Value, at: &str, errs: &mut Vec<String>) {
        let Some(s) = s.as_object() else { return };
        if let Some(Value::String(r)) = s.get("$ref") {
            let (d, t) = self.resolve(doc, r);
            self.validate(d, t, v, at, errs);
        }
        if let Some(Value::String(t)) = s.get("type") {
            let fits = match t.as_str() {
                "object" => v.is_object(),
                "array" => v.is_array(),
                "string" => v.is_string(),
                "integer" => v.is_u64() || v.is_i64(),
                "number" => v.is_number(),
                "boolean" => v.is_boolean(),
                "null" => v.is_null(),
                _ => true,
            };
            if !fits {
                errs.push(format!("{at}: not a {t}"));
                return;
            }
        }
        if let Some(Value::Array(options)) = s.get("enum")
            && !options.contains(v)
        {
            errs.push(format!("{at}: {v} not in {options:?}"));
        }
        if let Some(c) = s.get("const")
            && c != v
        {
            errs.push(format!("{at}: {v} is not {c}"));
        }
        if let Some(n) = s.get("minimum").and_then(Value::as_f64)
            && v.as_f64().is_some_and(|x| x < n)
        {
            errs.push(format!("{at}: below {n}"));
        }
        if let Some(t) = v.as_str() {
            let len = t.chars().count() as u64;
            if s.get("minLength")
                .and_then(Value::as_u64)
                .is_some_and(|n| len < n)
            {
                errs.push(format!("{at}: shorter than minLength"));
            }
            if s.get("maxLength")
                .and_then(Value::as_u64)
                .is_some_and(|n| len > n)
            {
                errs.push(format!("{at}: longer than maxLength"));
            }
        }
        if let Some(o) = v.as_object() {
            if let Some(Value::Array(req)) = s.get("required") {
                for k in req.iter().filter_map(Value::as_str) {
                    if !o.contains_key(k) {
                        errs.push(format!("{at}: {k} is required"));
                    }
                }
            }
            let props = s.get("properties").and_then(Value::as_object);
            for (k, x) in o {
                let path = format!("{at}/{k}");
                match props.and_then(|p| p.get(k)) {
                    Some(ps) => self.validate(doc, ps, x, &path, errs),
                    None => match s.get("additionalProperties") {
                        Some(Value::Bool(false)) => errs.push(format!("{path}: not allowed")),
                        Some(extra @ Value::Object(_)) => self.validate(doc, extra, x, &path, errs),
                        _ => {}
                    },
                }
            }
        }
        if let Some(a) = v.as_array() {
            if let Some(n) = s.get("minItems").and_then(Value::as_u64)
                && (a.len() as u64) < n
            {
                errs.push(format!("{at}: fewer than {n} items"));
            }
            if let Some(items) = s.get("items") {
                for (i, x) in a.iter().enumerate() {
                    self.validate(doc, items, x, &format!("{at}[{i}]"), errs);
                }
            }
        }
        if let Some(Value::Array(all)) = s.get("allOf") {
            for sub in all {
                self.validate(doc, sub, v, at, errs);
            }
        }
        if let Some(Value::Array(one)) = s.get("oneOf") {
            let n = one.iter().filter(|sub| self.ok(doc, sub, v)).count();
            if n != 1 {
                errs.push(format!("{at}: matches {n} of oneOf"));
            }
        }
        if let Some(not) = s.get("not")
            && self.ok(doc, not, v)
        {
            errs.push(format!("{at}: matches not"));
        }
        if let Some(cond) = s.get("if") {
            let branch = if self.ok(doc, cond, v) {
                s.get("then")
            } else {
                s.get("else")
            };
            if let Some(b) = branch {
                self.validate(doc, b, v, at, errs);
            }
        }
    }
}
