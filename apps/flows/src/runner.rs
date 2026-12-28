//! The runner's outside actions and their recovery (docs/flows.md sections
//! 6.2 to 6.4; slice 4b of section 11). It writes an intent with a stable
//! ID to the run [`Ledger`] before each action outside it, settles every
//! intent without an outcome at recovery before anything new starts, and
//! stops a run with a final stop intent whose hand-overs are cancelled by
//! key and settled before the stop is claimed.
//!
//! It talks to the outside through three narrow interfaces, so tests run it
//! against fakes: the application's inbox ([`Inbox`]), the kernel's restart
//! and turn state ([`Kernel`]), and pull-request watch ([`Watch`]).
//!
//! What it may and may not do (section 6.3):
//! - It **never opens a session or grants anything**: [`Kernel`] has no such
//!   call. At the start it records the start intent with a stable ID for each
//!   open and grant ([`Runner::start`]); the gateway sends those commands and
//!   reports each outcome ([`Runner::report_start`]). The run is `running`
//!   only when every one is confirmed, ends `failed {start_incomplete}` on a
//!   refusal, and is `waiting {start_unconfirmed}` while an outcome is
//!   missing after an interruption.
//! - It **hands over one message per execution**, keyed by the execution ID
//!   ([`Runner::deliver`]); a repeat of one execution is one hand-over.
//! - It **restarts** a run's session only when that session has no turn
//!   ([`Runner::restart`]).
//! - **A stop intent is final** ([`Runner::stop`]): after it nothing of the
//!   run is handed over or restarted, by recovery or anything else. Every
//!   hand-over not known to be delivered is cancelled by key; the run is
//!   `stopped` or `cancelled` only when every answer is prevented or
//!   delivered, and `waiting {delivery_unknown}` until then.
//! - **A failed write stops the runner.** After a device failure, or a
//!   record that settles work and still does not fit, every call is refused
//!   with [`RunnerError::Halted`] and nothing more is sent.
//! - **A full ledger refuses new work, not settling.** A record that creates
//!   work (a start, a step and its hand-over, a fresh start) is refused for
//!   capacity before it would touch the reserve; the runner then refuses
//!   only that action ([`RunnerError::NoCapacity`]), sends nothing for it,
//!   and leaves the run as it was, so the owner or a rule can still stop it:
//!   the stop intent, the cancel answers, the outcomes and the run states are
//!   funded by the reserve.
//! - **Outcomes are recorded whenever they arrive.** An open's or grant's
//!   outcome reported after the run ended is still written, so a session the
//!   gateway opened is never untracked (section 6.2 lists the opened
//!   sessions in Needs you for the owner to close); only the run's state is
//!   left as it is.
//!
//! The step machine ([`crate::machine`]) decides what to do; [`Runner::perform`]
//! carries out its actions. Rebuilding the machine's position from the
//! ledger needs the step records (`report_accepted`, `step_ended`,
//! `gate_read`), which later slices write; recovery here returns the gate
//! facts read again from pull-request watch for the machine to read.

use std::collections::BTreeMap;

use mitzo_journal::StorageDevice;

use crate::definition::{Definition, Role};
use crate::ledger::{
    Assignment, CancelAnswer, Entry, HandoverOutcome, Ledger, LedgerError, Opens, Record,
    RestartOutcome, RunStarted, RunState, StartOutcome, StopCause, WaitingReason,
};
use crate::lists::{StepKindName, TaskClass};
use crate::machine::{Action, Event, Terminal};

/// What the inbox knows of a hand-over, asked by its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The inbox has no row for the key: it was never handed over.
    NotHandedOver,
    /// The inbox took it (it may be queued or delivered).
    Accepted,
    /// The inbox cannot say yet.
    Unknown,
}

/// The application's inbox (`docs/app.md`, section 5.1), as the runner uses it.
pub trait Inbox {
    /// Hands one message over to `session` under `key`. The same key again
    /// has one effect.
    fn hand_over(&mut self, key: &str, session: &str) -> HandoverOutcome;
    /// What the inbox knows of the hand-over under `key`.
    fn status(&mut self, key: &str) -> Delivery;
    /// Cancels the hand-over under `key`. A key never handed over is
    /// prevented, and a later hand-over under it is refused.
    fn cancel(&mut self, key: &str) -> CancelAnswer;
}

/// The kernel, as the runner may use it: a fresh start of a session it holds
/// `restart` on, the outcome of such a command by its ID, and whether a
/// session has a turn. It has no open and no grant.
pub trait Kernel {
    /// Sends the restart under the command ID `id`. The same ID again has one
    /// effect.
    fn restart(&mut self, id: &str, session: &str) -> RestartOutcome;
    /// The outcome of the restart command `id`.
    fn restart_outcome(&mut self, id: &str) -> RestartOutcome;
    /// Whether `session` has a turn running, waiting or cancelling.
    fn has_turn(&mut self, session: &str) -> bool;
}

/// Pull-request watch: the run's current facts, as events for the machine.
pub trait Watch {
    fn read(&mut self, run: &str) -> Vec<Event>;
}

/// What the owner's start command gives a run, beyond its definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub run: String,
    pub work_item: String,
    pub task_class: TaskClass,
    pub repository: String,
    pub assignment: Assignment,
    pub deadline_at: u64,
}

/// Why the runner refused a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunnerError {
    /// A ledger write failed, now or earlier: the runner has stopped and
    /// sends nothing more.
    Halted { stage: &'static str, detail: String },
    /// The run has a stop intent: nothing is handed over or restarted.
    Stopped,
    /// The run has ended.
    Ended(RunState),
    /// The run is not running (it is starting or waiting).
    NotRunning(RunState),
    /// An outcome for an ID that is not one of the run's opens or grants.
    UnknownStartId(String),
    /// A role with no confirmed session.
    NoSession(String),
    /// The session has a turn, so it is not restarted.
    HasTurn(String),
    /// The ledger holds no start for a run.
    NotStarted,
    /// The ledger has no room for a record that creates work without
    /// touching the reserve: this action was refused and nothing was sent.
    /// The runner goes on; settling records still have the reserve.
    NoCapacity { stage: &'static str, detail: String },
    /// Recovery was given a definition other than the one the run is pinned
    /// to in its `run_started` record.
    DefinitionMismatch {
        pinned: (String, u64, String),
        given: (String, u64, String),
    },
}

impl std::fmt::Display for RunnerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunnerError::Halted { stage, detail } => {
                write!(f, "runner halted at {stage}: {detail}")
            }
            RunnerError::Stopped => f.write_str("the run has a stop intent"),
            RunnerError::Ended(s) => write!(f, "the run has ended: {s:?}"),
            RunnerError::NotRunning(s) => write!(f, "the run is not running: {s:?}"),
            RunnerError::UnknownStartId(id) => write!(f, "{id} is not an open or grant of the run"),
            RunnerError::NoSession(role) => write!(f, "role {role} has no confirmed session"),
            RunnerError::HasTurn(role) => write!(f, "role {role}'s session has a turn"),
            RunnerError::NotStarted => f.write_str("the ledger holds no run start"),
            RunnerError::NoCapacity { stage, detail } => {
                write!(f, "refused for ledger capacity at {stage}: {detail}")
            }
            RunnerError::DefinitionMismatch { pinned, given } => write!(
                f,
                "the run is pinned to {} version {} ({}), not {} version {} ({})",
                pinned.0, pinned.1, pinned.2, given.0, given.1, given.2
            ),
        }
    }
}

impl std::error::Error for RunnerError {}

#[derive(Clone, Debug)]
struct Handover {
    session: String,
    outcome: Option<HandoverOutcome>,
    cancel: Option<CancelAnswer>,
}

#[derive(Clone, Debug)]
struct Restart {
    session: String,
    outcome: Option<RestartOutcome>,
}

/// The runner of one run.
pub struct Runner<'d, D: StorageDevice> {
    def: &'d Definition,
    ledger: Ledger<D>,
    clock: Box<dyn FnMut() -> u64>,
    run: String,
    opens: Vec<Opens>,
    start_outcomes: BTreeMap<String, StartOutcome>,
    handovers: BTreeMap<String, Handover>,
    restarts: BTreeMap<String, Restart>,
    stop: Option<StopCause>,
    state: RunState,
    /// The step of the latest hand-over, for the `running` state.
    step: Option<String>,
    halted: Option<(&'static str, String)>,
}

impl<D: StorageDevice> std::fmt::Debug for Runner<'_, D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner")
            .field("run", &self.run)
            .field("state", &self.state)
            .field("stop", &self.stop)
            .field("halted", &self.halted)
            .finish_non_exhaustive()
    }
}

/// The stable IDs of a run's intents.
fn open_id(run: &str, role: &str) -> String {
    format!("{run}/open/{role}")
}
fn grant_id(run: &str, role: &str) -> String {
    format!("{run}/grant/{role}")
}
fn stop_id(run: &str) -> String {
    format!("{run}/stop")
}

/// The round of an execution ID (`<run>/<step>/e<entry>/r<round>/...`).
fn round_of(execution: &str) -> Option<u64> {
    execution.split('/').nth(3)?.strip_prefix('r')?.parse().ok()
}

impl<'d, D: StorageDevice> Runner<'d, D> {
    /// Records the start intent (section 6.2, step 0): the run pinned to
    /// its definition's version and digest, with a stable ID for the open
    /// and the grant of each role that has a session (kind `session` or a
    /// consultant; none for an external role). Nothing outside the ledger
    /// happens; the gateway sends the opens and grants under these IDs.
    pub fn start(
        def: &'d Definition,
        ledger: Ledger<D>,
        clock: Box<dyn FnMut() -> u64>,
        start: Start,
    ) -> Result<Self, RunnerError> {
        let opens: Vec<Opens> = def
            .roles
            .iter()
            .filter(|(_, r)| matches!(r, Role::Opened(_)))
            .map(|(role, _)| Opens {
                role: role.clone(),
                open_id: open_id(&start.run, role),
                grant_id: grant_id(&start.run, role),
            })
            .collect();
        let mut runner = Runner {
            def,
            ledger,
            clock,
            run: start.run.clone(),
            opens: opens.clone(),
            start_outcomes: BTreeMap::new(),
            handovers: BTreeMap::new(),
            restarts: BTreeMap::new(),
            stop: None,
            state: RunState::Starting,
            step: None,
            halted: None,
        };
        runner.write(Entry::RunStarted(RunStarted {
            flow_id: def.flow_id.clone(),
            version: def.version,
            digest: crate::digest(def),
            work_item: start.work_item,
            task_class: start.task_class,
            repository: start.repository,
            assignment: start.assignment,
            deadline_at: start.deadline_at,
            opens,
        }))?;
        runner.write(Entry::RunState(RunState::Starting))?;
        Ok(runner)
    }

    /// Recovers a run from its ledger records and settles every intent
    /// without an outcome (section 6.4's table) before anything new starts.
    /// Returns the runner and the run's facts read again from pull-request
    /// watch.
    #[allow(clippy::too_many_arguments)]
    pub fn recover(
        def: &'d Definition,
        ledger: Ledger<D>,
        records: &[Record],
        clock: Box<dyn FnMut() -> u64>,
        inbox: &mut dyn Inbox,
        kernel: &mut dyn Kernel,
        watch: &mut dyn Watch,
    ) -> Result<(Self, Vec<Event>), RunnerError> {
        let (run, started) = records
            .iter()
            .find_map(|r| match &r.entry {
                Entry::RunStarted(s) => Some((r.run.clone(), s)),
                _ => None,
            })
            .ok_or(RunnerError::NotStarted)?;
        // The run is pinned to its version: recovering it against another
        // would take that version's steps.
        let pinned = (
            started.flow_id.clone(),
            started.version,
            started.digest.clone(),
        );
        let given = (def.flow_id.clone(), def.version, crate::digest(def));
        if pinned != given {
            return Err(RunnerError::DefinitionMismatch { pinned, given });
        }
        let opens = started.opens.clone();
        let mut runner = Runner {
            def,
            ledger,
            clock,
            run: run.clone(),
            opens,
            start_outcomes: BTreeMap::new(),
            handovers: BTreeMap::new(),
            restarts: BTreeMap::new(),
            stop: None,
            state: RunState::Starting,
            step: None,
            halted: None,
        };
        for r in records.iter().filter(|r| r.run == run) {
            runner.replay(&r.entry);
        }
        if !runner.state.is_terminal() {
            runner.settle_start(true)?;
            runner.settle_restarts(kernel)?;
            runner.settle(inbox)?;
        }
        let facts = watch.read(&run);
        Ok((runner, facts))
    }

    fn replay(&mut self, entry: &Entry) {
        match entry {
            Entry::StartOutcome { id, outcome } => {
                self.start_outcomes.insert(id.clone(), outcome.clone());
            }
            Entry::StepIntent { step, .. } => self.step = Some(step.clone()),
            Entry::HandoverIntent { execution, session } => {
                self.handovers.insert(
                    execution.clone(),
                    Handover {
                        session: session.clone(),
                        outcome: None,
                        cancel: None,
                    },
                );
            }
            Entry::HandoverOutcome { execution, outcome } => {
                if let Some(h) = self.handovers.get_mut(execution) {
                    h.outcome = Some(outcome.clone());
                }
            }
            Entry::RestartIntent {
                restart_id,
                session,
                ..
            } => {
                self.restarts.insert(
                    restart_id.clone(),
                    Restart {
                        session: session.clone(),
                        outcome: None,
                    },
                );
            }
            Entry::RestartOutcome {
                restart_id,
                outcome,
            } => {
                if let Some(r) = self.restarts.get_mut(restart_id) {
                    r.outcome = Some(outcome.clone());
                }
            }
            Entry::StopIntent { cause, .. } => {
                // The first stop is the run's; it is final.
                if self.stop.is_none() {
                    self.stop = Some(cause.clone());
                }
            }
            Entry::CancelSettled { execution, answer } => {
                if let Some(h) = self.handovers.get_mut(execution) {
                    h.cancel = Some(*answer);
                }
            }
            Entry::RunState(s) => self.state = s.clone(),
            Entry::RunStarted(_) | Entry::Other { .. } => {}
        }
    }

    /// The run's state.
    pub fn state(&self) -> &RunState {
        &self.state
    }

    /// The run's stop, once its intent is written.
    pub fn stop_cause(&self) -> Option<&StopCause> {
        self.stop.as_ref()
    }

    /// The opens and grants of the start intent, with their stable IDs.
    pub fn opens(&self) -> &[Opens] {
        &self.opens
    }

    /// The sessions the gateway reported opened, by role, whatever the run's
    /// state: what Needs you lists for the owner to close when a start ends
    /// incomplete or is cancelled (section 6.2), since the runner cannot
    /// close a session.
    pub fn opened_sessions(&self) -> Vec<(String, String)> {
        self.opens
            .iter()
            .filter_map(|o| match self.start_outcomes.get(&o.open_id) {
                Some(StartOutcome::Confirmed {
                    session: Some(session),
                }) => Some((o.role.clone(), session.clone())),
                _ => None,
            })
            .collect()
    }

    /// The run's ID.
    pub fn run(&self) -> &str {
        &self.run
    }

    /// Why the runner stopped, if a ledger write failed.
    pub fn halted(&self) -> Option<&str> {
        self.halted.as_ref().map(|(_, d)| d.as_str())
    }

    /// Closes the runner and returns its ledger's device.
    pub fn into_device(self) -> D {
        self.ledger.into_device()
    }

    fn check_halted(&self) -> Result<(), RunnerError> {
        match &self.halted {
            Some((stage, detail)) => Err(RunnerError::Halted {
                stage,
                detail: detail.clone(),
            }),
            None => Ok(()),
        }
    }

    /// Writes one record, or stops the runner.
    fn write(&mut self, entry: Entry) -> Result<(), RunnerError> {
        self.write_all(vec![entry])
    }

    /// Writes records durable together, or stops the runner. A capacity
    /// refusal of records that create work refuses only that action: nothing
    /// was written and the reserve is kept for settling.
    fn write_all(&mut self, entries: Vec<Entry>) -> Result<(), RunnerError> {
        self.check_halted()?;
        let at = (self.clock)();
        match self.ledger.write_all(at, &self.run, entries) {
            Ok(_) => Ok(()),
            Err(e) if e.is_work_capacity() => Err(RunnerError::NoCapacity {
                stage: e.stage(),
                detail: e.to_string(),
            }),
            Err(e) => Err(self.halt(&e)),
        }
    }

    fn halt(&mut self, e: &LedgerError) -> RunnerError {
        let stage = e.stage();
        let detail = e.to_string();
        self.halted = Some((stage, detail.clone()));
        RunnerError::Halted { stage, detail }
    }

    fn set_state(&mut self, s: RunState) -> Result<(), RunnerError> {
        if self.state != s {
            self.write(Entry::RunState(s.clone()))?;
            self.state = s;
        }
        Ok(())
    }

    /// Ends the run as the step machine says. Refused, writing nothing, once
    /// the run has a stop intent (its end is the stop's settling, section
    /// 6.4) or has already ended, as [`Runner::deliver`] is.
    fn end(&mut self, s: RunState) -> Result<(), RunnerError> {
        if self.stop.is_some() {
            return Err(RunnerError::Stopped);
        }
        if self.state.is_terminal() {
            return Err(RunnerError::Ended(self.state.clone()));
        }
        self.set_state(s)
    }

    fn first_step(&self) -> String {
        self.def
            .steps
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_default()
    }

    fn start_ids(&self) -> Vec<String> {
        self.opens
            .iter()
            .flat_map(|o| [o.open_id.clone(), o.grant_id.clone()])
            .collect()
    }

    fn session_of(&self, role: &str) -> Option<String> {
        let id = open_id(&self.run, role);
        match self.start_outcomes.get(&id) {
            Some(StartOutcome::Confirmed { session }) => session.clone(),
            _ => None,
        }
    }

    /// Records the gateway's report of one open's or grant's outcome
    /// (section 6.2, step 3). Each ID settles once: a repeat of a confirmed
    /// or refused outcome writes nothing. The run becomes `running` when
    /// every one is confirmed, and ends `failed {start_incomplete}` on the
    /// first refusal; `not_received` keeps it `waiting {start_unconfirmed}`
    /// until the owner's "finish starting" has the gateway send it again.
    /// An outcome that arrives after the run ended (a refusal ended it, or
    /// the owner cancelled during the start) is still recorded, from the
    /// reserve, so the session is in [`Runner::opened_sessions`]; the run's
    /// state is left as it is.
    pub fn report_start(&mut self, id: &str, outcome: StartOutcome) -> Result<(), RunnerError> {
        self.check_halted()?;
        if !self.start_ids().iter().any(|i| i == id) {
            return Err(RunnerError::UnknownStartId(id.to_owned()));
        }
        if matches!(
            self.start_outcomes.get(id),
            Some(StartOutcome::Confirmed { .. } | StartOutcome::Refused { .. })
        ) {
            return Ok(());
        }
        self.write(Entry::StartOutcome {
            id: id.to_owned(),
            outcome: outcome.clone(),
        })?;
        self.start_outcomes.insert(id.to_owned(), outcome);
        self.settle_start(false)
    }

    /// Moves the run on from what the start outcomes say. Sends nothing:
    /// an open or grant is settled by the gateway's report, never by the
    /// runner. At recovery a missing outcome means the start was
    /// interrupted.
    fn settle_start(&mut self, recovering: bool) -> Result<(), RunnerError> {
        if !matches!(
            self.state,
            RunState::Starting | RunState::Waiting(WaitingReason::StartUnconfirmed)
        ) {
            return Ok(());
        }
        let ids = self.start_ids();
        let refused = ids.iter().any(|i| {
            matches!(
                self.start_outcomes.get(i),
                Some(StartOutcome::Refused { .. })
            )
        });
        let confirmed = ids.iter().all(|i| {
            matches!(
                self.start_outcomes.get(i),
                Some(StartOutcome::Confirmed { .. })
            )
        });
        if refused {
            self.set_state(RunState::Failed {
                step: None,
                code: "start_incomplete".into(),
            })
        } else if confirmed && self.stop.is_none() {
            let step = self.first_step();
            self.set_state(RunState::Running { step })
        } else if confirmed {
            Ok(())
        } else {
            // An outcome is missing or not received. During a start the
            // gateway is still reporting; at recovery, or after a command
            // the kernel never received, the run waits for the gateway.
            let interrupted = recovering
                || self.state == RunState::Waiting(WaitingReason::StartUnconfirmed)
                || ids
                    .iter()
                    .any(|i| matches!(self.start_outcomes.get(i), Some(StartOutcome::NotReceived)));
            if interrupted {
                self.set_state(RunState::Waiting(WaitingReason::StartUnconfirmed))
            } else {
                Ok(())
            }
        }
    }

    /// Carries out the step machine's actions: each delivery as a hand-over,
    /// and the run's end. Asking the owner and the hand-off to an external
    /// role are the gateway's to show; they need no outside action here.
    pub fn perform(
        &mut self,
        actions: &[Action],
        inbox: &mut dyn Inbox,
    ) -> Result<(), RunnerError> {
        for a in actions {
            match a {
                Action::Deliver {
                    execution,
                    step,
                    role,
                    head,
                } => self.deliver(execution, step, role, head.as_deref(), inbox)?,
                Action::Ended(Terminal::ReadyToLand) => self.end(RunState::ReadyToLand)?,
                Action::Ended(Terminal::Failed { step, code }) => self.end(RunState::Failed {
                    step: Some(step.clone()),
                    code: code.clone(),
                })?,
                Action::Ended(Terminal::Stopped { rule }) => {
                    self.stop(StopCause::Rule(*rule), inbox)?;
                }
                Action::AskOwner { .. } | Action::HandOff { .. } => {}
            }
        }
        Ok(())
    }

    /// Hands one message for `execution` to its role's session: the step
    /// intent and the hand-over intent are written and flushed first, then
    /// the inbox is asked, then its answer is recorded. A repeat of one
    /// execution hands over nothing more.
    pub fn deliver(
        &mut self,
        execution: &str,
        step: &str,
        role: &str,
        head: Option<&str>,
        inbox: &mut dyn Inbox,
    ) -> Result<(), RunnerError> {
        self.check_halted()?;
        if self.stop.is_some() {
            return Err(RunnerError::Stopped);
        }
        if self.state.is_terminal() {
            return Err(RunnerError::Ended(self.state.clone()));
        }
        if !matches!(self.state, RunState::Running { .. }) {
            return Err(RunnerError::NotRunning(self.state.clone()));
        }
        if self.handovers.contains_key(execution) {
            return Ok(());
        }
        let session = self
            .session_of(role)
            .ok_or_else(|| RunnerError::NoSession(role.to_owned()))?;
        // Both intents are durable together before the inbox is asked.
        self.write_all(vec![
            Entry::StepIntent {
                execution: execution.to_owned(),
                step: step.to_owned(),
                kind: StepKindName::RoleTurn,
                round: round_of(execution),
                head: head.map(str::to_owned),
            },
            Entry::HandoverIntent {
                execution: execution.to_owned(),
                session: session.clone(),
            },
        ])?;
        self.step = Some(step.to_owned());
        self.handovers.insert(
            execution.to_owned(),
            Handover {
                session: session.clone(),
                outcome: None,
                cancel: None,
            },
        );
        let outcome = inbox.hand_over(execution, &session);
        self.record_handover(execution, outcome)
    }

    fn record_handover(
        &mut self,
        execution: &str,
        outcome: HandoverOutcome,
    ) -> Result<(), RunnerError> {
        self.write(Entry::HandoverOutcome {
            execution: execution.to_owned(),
            outcome: outcome.clone(),
        })?;
        if let Some(h) = self.handovers.get_mut(execution) {
            h.outcome = Some(outcome.clone());
        }
        if outcome == HandoverOutcome::Unknown && self.stop.is_none() {
            self.set_state(RunState::Waiting(WaitingReason::DeliveryUnknown))?;
        }
        Ok(())
    }

    /// Asks the kernel for a fresh start of `role`'s session (section 6.3),
    /// only when the session has no turn, with an intent written first.
    pub fn restart(&mut self, role: &str, kernel: &mut dyn Kernel) -> Result<(), RunnerError> {
        self.check_halted()?;
        if self.stop.is_some() {
            return Err(RunnerError::Stopped);
        }
        if self.state.is_terminal() {
            return Err(RunnerError::Ended(self.state.clone()));
        }
        let session = self
            .session_of(role)
            .ok_or_else(|| RunnerError::NoSession(role.to_owned()))?;
        if kernel.has_turn(&session) {
            return Err(RunnerError::HasTurn(role.to_owned()));
        }
        let n = self
            .restarts
            .values()
            .filter(|r| r.session == session)
            .count()
            + 1;
        let restart_id = format!("{}/restart/{role}/{n}", self.run);
        self.write(Entry::RestartIntent {
            restart_id: restart_id.clone(),
            role: role.to_owned(),
            session: session.clone(),
        })?;
        self.restarts.insert(
            restart_id.clone(),
            Restart {
                session: session.clone(),
                outcome: None,
            },
        );
        let outcome = kernel.restart(&restart_id, &session);
        self.write(Entry::RestartOutcome {
            restart_id: restart_id.clone(),
            outcome: outcome.clone(),
        })?;
        if let Some(r) = self.restarts.get_mut(&restart_id) {
            r.outcome = Some(outcome);
        }
        Ok(())
    }

    /// Recovery's row for a fresh start: the kernel is asked for the
    /// command's outcome by its ID; one it never received is repeated only
    /// if the session still has no turn, and never after a stop intent.
    fn settle_restarts(&mut self, kernel: &mut dyn Kernel) -> Result<(), RunnerError> {
        let open: Vec<(String, String)> = self
            .restarts
            .iter()
            .filter(|(_, r)| r.outcome.is_none())
            .map(|(id, r)| (id.clone(), r.session.clone()))
            .collect();
        for (id, session) in open {
            let mut outcome = kernel.restart_outcome(&id);
            if outcome == RestartOutcome::NotReceived
                && self.stop.is_none()
                && !kernel.has_turn(&session)
            {
                outcome = kernel.restart(&id, &session);
            }
            self.write(Entry::RestartOutcome {
                restart_id: id.clone(),
                outcome: outcome.clone(),
            })?;
            if let Some(r) = self.restarts.get_mut(&id) {
                r.outcome = Some(outcome);
            }
        }
        Ok(())
    }

    /// Stops the run (section 6.4): the stop intent is written first and is
    /// final, then each hand-over not known to be delivered is cancelled by
    /// key and its answer recorded. The run is `stopped` (a rule) or
    /// `cancelled` (the owner) only when every answer is prevented or
    /// delivered; until then it is `waiting {delivery_unknown}`. A second
    /// stop changes nothing but settles again. A running turn is not
    /// cancelled: that is the owner's Stop.
    pub fn stop(&mut self, cause: StopCause, inbox: &mut dyn Inbox) -> Result<(), RunnerError> {
        self.check_halted()?;
        if self.state.is_terminal() {
            return Err(RunnerError::Ended(self.state.clone()));
        }
        if self.stop.is_none() {
            self.write(Entry::StopIntent {
                stop_id: stop_id(&self.run),
                cause: cause.clone(),
            })?;
            self.stop = Some(cause);
        }
        self.settle_stop(inbox)
    }

    fn settle_stop(&mut self, inbox: &mut dyn Inbox) -> Result<(), RunnerError> {
        let Some(cause) = self.stop.clone() else {
            return Ok(());
        };
        let pending: Vec<String> = self
            .handovers
            .iter()
            .filter(|(_, h)| !h.cancel.is_some_and(CancelAnswer::settles))
            .map(|(k, _)| k.clone())
            .collect();
        for key in pending {
            let answer = inbox.cancel(&key);
            self.write(Entry::CancelSettled {
                execution: key.clone(),
                answer,
            })?;
            if let Some(h) = self.handovers.get_mut(&key) {
                h.cancel = Some(answer);
            }
        }
        let settled = self
            .handovers
            .values()
            .all(|h| h.cancel.is_some_and(CancelAnswer::settles));
        if settled {
            match cause {
                StopCause::Rule(rule) => self.set_state(RunState::Stopped(rule)),
                StopCause::OwnerCancel { .. } => self.set_state(RunState::Cancelled),
            }
        } else {
            self.set_state(RunState::Waiting(WaitingReason::DeliveryUnknown))
        }
    }

    /// Settles what is unknown: after a stop, its cancels; otherwise each
    /// hand-over without a known outcome, asked of the inbox by its key (not
    /// handed over: hand it over; accepted: wait for the report; unknown:
    /// stay `waiting {delivery_unknown}`). The run is `running` again once
    /// nothing is unknown.
    pub fn settle(&mut self, inbox: &mut dyn Inbox) -> Result<(), RunnerError> {
        self.check_halted()?;
        if self.state.is_terminal() {
            return Ok(());
        }
        if self.stop.is_some() {
            return self.settle_stop(inbox);
        }
        let unsettled: Vec<(String, String)> = self
            .handovers
            .iter()
            .filter(|(_, h)| matches!(h.outcome, None | Some(HandoverOutcome::Unknown)))
            .map(|(k, h)| (k.clone(), h.session.clone()))
            .collect();
        for (key, session) in unsettled {
            let outcome = match inbox.status(&key) {
                Delivery::NotHandedOver => inbox.hand_over(&key, &session),
                Delivery::Accepted => HandoverOutcome::Accepted,
                Delivery::Unknown => HandoverOutcome::Unknown,
            };
            self.record_handover(&key, outcome)?;
        }
        let unknown = self
            .handovers
            .values()
            .any(|h| matches!(h.outcome, None | Some(HandoverOutcome::Unknown)));
        if !unknown && self.state == RunState::Waiting(WaitingReason::DeliveryUnknown) {
            let step = self.step.clone().unwrap_or_else(|| self.first_step());
            self.set_state(RunState::Running { step })?;
        }
        Ok(())
    }
}
