//! The kernel: start-up (steps R0, R1 and R5a), command admission (section
//! 3.6) and the session rows that need no turn (section 3.5).
//!
//! Every row has the same shape: check the guard against [`State`], build the
//! step's records, [`commit`](Kernel::commit) them, and only then act through
//! a port. A failed commit acts on nothing.

mod flow;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;

use mitzo_journal::{FailStop, Funding, Storage};

use crate::admission::{Answer, Caller, Command, CommandEnvelope, Refusal};
use crate::gate::Gate;
use crate::ids::{
    Epoch, Generation, InstanceNo, OwnerId, Position, ProviderName, SessionId, ToolName,
};
use crate::log::{CommitError, DataDirLock, KernelLog, OpenError};
use crate::op::{
    ConnectionId, OpId, OpKind, OpState, ReportKind, TurnEndReason, TurnState, UnknownReason,
};
use crate::ports::{
    Backend, ContainOutcome, Policy, SelfTestReport, StepObserver, ToolSpec, Transport,
};
use crate::record::{
    Admitted, Digest, Opener, Receipt, Record, Step, StopCause, UnavailableReason, Unit,
};
use crate::reserve::{Ledger, Payer, ReserveConfig};
use crate::state::{Session, SessionState, State};

/// The kernel's configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// The installation's one owner.
    pub owner: OwnerId,
    /// The log's bound, in bytes. Raising it grows the log at the next start.
    pub capacity: u64,
    /// The reserve formula's constants.
    pub reserve: ReserveConfig,
    /// Launch manifests that passed admission (section 4.6).
    pub admitted_manifests: BTreeSet<Digest>,
    /// Row S3: how long a launch may take, in milliseconds.
    pub launch_deadline_ms: u64,
    /// The launch manifest's tool table: every tool's kind and class
    /// (sections 3.11 and 4.6). A tool it does not name is refused (row 1a).
    pub tools: BTreeMap<ToolName, ToolSpec>,
    /// The fixed set of providers (section 1).
    pub providers: BTreeSet<ProviderName>,
    /// Rows 12 and 13: how long a provider has, in milliseconds.
    pub provider_deadline_ms: u64,
    /// Row 23: how long a native tool may run, in milliseconds.
    pub native_deadline_ms: u64,
    /// Rows T5 and T6: how long a cancel may take, in milliseconds.
    pub cancel_deadline_ms: u64,
    /// Row 9: approval expiry, a policy value (section 3.8).
    pub approval_expiry_ms: u64,
    /// Row 28: how long to wait before asking again after `still_running`.
    pub query_interval_ms: u64,
    /// Section 3.8: operations in flight for one session.
    pub max_in_flight: usize,
    /// Section 3.8: pending approvals for one session.
    pub max_pending_approvals: usize,
}

/// The ports a kernel is started with.
pub struct Ports {
    /// Runs and contains sessions.
    pub backend: Box<dyn Backend>,
    /// Told of every durable step.
    pub observer: Box<dyn StepObserver>,
    /// Carries actions out of the send gates.
    pub transport: Box<dyn Transport>,
    /// The policy table.
    pub policy: Box<dyn Policy>,
}

impl fmt::Debug for Ports {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ports").finish_non_exhaustive()
    }
}

/// What a start found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartReport {
    /// The new epoch.
    pub epoch: Epoch,
    /// A torn tail was discarded (step R0 counts it).
    pub torn_tail: bool,
    /// The self-test's result (step R1).
    pub self_test: SelfTestReport,
}

/// Why a start admitted nothing.
#[derive(Debug)]
pub enum StartError {
    /// Step R0: the log cannot be trusted.
    Untrusted(String),
    /// Step R0: the store could not be opened, or the epoch write failed
    /// (trace F5). Every earlier session's processes were ended.
    StorageFailed(String),
    /// Step R1 could not record a recovery outcome, for a reason other than
    /// storage. Every earlier session's processes were ended.
    Recovery(String),
    /// Section 3.10: this start cannot pay for its own recovery pass. Every
    /// earlier session's processes were ended; raise the bound.
    NoRoom {
        /// Bytes the start needs.
        needed: u64,
        /// Bytes free.
        free: u64,
    },
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted(why) => write!(f, "the log cannot be trusted: {why}"),
            Self::StorageFailed(why) => write!(f, "storage failed at start: {why}"),
            Self::Recovery(why) => write!(f, "recovery could not be recorded: {why}"),
            Self::NoRoom { needed, free } => write!(
                f,
                "the start needs {needed} bytes for its recovery pass and {free} are free; raise the bound"
            ),
        }
    }
}

impl std::error::Error for StartError {}

/// What a command's plan is, once steps 1 to 6 have passed.
enum Plan {
    NoEffect,
    Refuse(Refusal),
    Write {
        records: Vec<Record>,
        then: Then,
    },
    /// Close, restart or revoke of an open session: the turn and operation
    /// rows decide (rows T4, S4, 24 and 29).
    Control,
}

/// The external action that follows a command's step.
enum Then {
    Nothing,
    Stop(SessionId, InstanceNo),
}

/// Something the kernel counted rather than recorded: a sanitized,
/// structured diagnostic with the failing stage and a stable code. Nothing
/// here is a durable record or decides anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Where it happened.
    pub stage: &'static str,
    /// A stable code.
    pub code: &'static str,
    /// The session, if any.
    pub session: Option<SessionId>,
    /// The cause, as reported by the component that failed.
    pub detail: String,
}

/// The kernel.
pub struct Kernel<S: Storage> {
    cfg: Config,
    log: KernelLog<S>,
    state: State,
    epoch: Epoch,
    backend: Box<dyn Backend>,
    observer: Box<dyn StepObserver>,
    transport: Box<dyn Transport>,
    policy: Box<dyn Policy>,
    failed: Option<String>,
    /// The newest diagnostics, at most [`DIAGNOSTICS_BOUND`].
    diagnostics: VecDeque<Diagnostic>,
    /// How many diagnostics there have been, by stage and code, including
    /// those no longer kept.
    diagnostic_counts: BTreeMap<(&'static str, &'static str), u64>,
    /// Tool calls the kernel answered without creating an operation (a row
    /// 1a deny, or the allow for a Mitzo tool's hook or permission request),
    /// by session and instance: their error echo is expected (row 20a's
    /// reasoning). Bounded by [`ANSWERED_BOUND`] for each instance.
    answered: BTreeMap<(SessionId, InstanceNo), Answered>,
    /// The send gates, by session. Not durable (section 3.9).
    gates: BTreeMap<SessionId, Gate>,
    /// Reports waiting for an operation's answer (row 1b), by operation.
    waiters: HashMap<OpId, Vec<ReportKind>>,
    /// Reports answered allow for each native operation: answered deny if
    /// row 29 takes the allow back.
    allowed: HashMap<OpId, Vec<ReportKind>>,
    /// Reports seen for each operation (row 1b: one of each kind).
    seen: HashMap<OpId, BTreeSet<ReportKind>>,
    /// K operations whose in-band call is still open (row 12).
    inband_open: BTreeSet<OpId>,
    /// Providers connected now, with their current connection.
    connected: BTreeMap<ProviderName, ConnectionId>,
    /// The connection each invoke left on (row 13).
    sent_on: BTreeMap<OpId, ConnectionId>,
    /// Row 28: when to ask again.
    next_query: BTreeMap<OpId, u64>,
    _lock: DataDirLock,
}

impl<S: Storage> fmt::Debug for Kernel<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kernel")
            .field("epoch", &self.epoch)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl<S: Storage + Clone> Kernel<S> {
    /// Start: steps R0, R1 (containment) and R5a, in order, before any work
    /// is admitted.
    pub fn start(
        storage: S,
        lock: DataDirLock,
        latch: FailStop,
        mut cfg: Config,
        ports: Ports,
        now: u64,
    ) -> Result<(Self, StartReport), StartError> {
        let Ports {
            mut backend,
            observer,
            transport,
            policy,
        } = ports;
        // Section 3.10: every charge includes a step's framing for this owner.
        cfg.reserve.step_framing = Step::framing(&cfg.owner);
        // Step R0: the lock is held (the caller took it); read the log.
        let (log, replayed) = match KernelLog::open(storage, latch, cfg.capacity) {
            Ok(x) => x,
            // Interim, see r20 question: the note says only that nothing is
            // admitted. Nothing can manage the earlier sessions either, so
            // their processes are ended, as for every other failed start.
            Err(OpenError::Untrusted(why)) => {
                backend.kill_all();
                return Err(StartError::Untrusted(why));
            }
            Err(OpenError::Storage(why)) => {
                backend.kill_all();
                return Err(StartError::StorageFailed(why));
            }
        };
        let mut state = State::new(cfg.owner.clone());
        for (pos, step) in &replayed.steps {
            if step.owner != cfg.owner {
                backend.kill_all();
                return Err(StartError::Untrusted(format!(
                    "step {pos} names another owner"
                )));
            }
            state.apply_step(&cfg.reserve, *pos, step);
        }
        let start = start_diagnostics(&replayed);
        let mut kernel = Self {
            epoch: Epoch(state.max_epoch.0 + 1),
            cfg,
            log,
            state,
            backend,
            observer,
            transport,
            policy,
            failed: None,
            diagnostics: VecDeque::new(),
            diagnostic_counts: BTreeMap::new(),
            answered: BTreeMap::new(),
            gates: BTreeMap::new(),
            waiters: HashMap::new(),
            allowed: HashMap::new(),
            seen: HashMap::new(),
            inband_open: BTreeSet::new(),
            connected: BTreeMap::new(),
            sent_on: BTreeMap::new(),
            next_query: BTreeMap::new(),
            _lock: lock,
        };
        for d in start {
            kernel.diagnose(d);
        }
        // Section 3.10: a start that cannot pay for its own recovery pass
        // ends every session's processes, records nothing and admits nothing.
        let needed = kernel.cfg.reserve.start(kernel.state.live_sessions());
        let free = kernel.log.capacity().free;
        if free < needed {
            kernel.backend.kill_all();
            return Err(StartError::NoRoom { needed, free });
        }
        // Step R0: a new epoch, higher than any in the log (trace F5 if the
        // write fails).
        let epoch = kernel.epoch;
        if let Err(e) = kernel.commit(vec![Record::KernelStarted { epoch }], now) {
            return Err(StartError::StorageFailed(format!("epoch write: {e:?}")));
        }
        let self_test = match kernel.recover_sessions(now) {
            Ok(report) => report,
            Err(Refusal::StorageFailed) => {
                return Err(StartError::StorageFailed(
                    kernel.failed.clone().unwrap_or_default(),
                ));
            }
            Err(other) => {
                kernel.backend.kill_all();
                return Err(StartError::Recovery(format!("{other:?}")));
            }
        };
        Ok((
            kernel,
            StartReport {
                epoch,
                torn_tail: replayed.torn_tail,
                self_test,
            },
        ))
    }
}

impl<S: Storage> Kernel<S> {
    /// The state, for reading.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// This instance's epoch.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// The store generation commands must name.
    pub fn generation(&self) -> Generation {
        self.log.generation()
    }

    /// Bytes free in the log.
    pub fn free(&mut self) -> u64 {
        self.log.capacity().free
    }

    /// Bytes the reserve holds now.
    pub fn held(&self) -> u64 {
        self.state
            .ledger
            .held(&self.cfg.reserve, self.state.live_sessions())
    }

    /// What was counted rather than recorded, in order.
    /// The newest diagnostics, at most [`DIAGNOSTICS_BOUND`] of them.
    pub fn diagnostics(&self) -> &VecDeque<Diagnostic> {
        &self.diagnostics
    }

    /// How many diagnostics there have been, by stage and code.
    pub fn diagnostic_counts(&self) -> &BTreeMap<(&'static str, &'static str), u64> {
        &self.diagnostic_counts
    }

    /// Count a diagnostic and keep it, dropping the oldest past the bound, so
    /// a misbehaving session cannot grow the kernel's memory without limit.
    fn diagnose(&mut self, d: Diagnostic) {
        *self.diagnostic_counts.entry((d.stage, d.code)).or_default() += 1;
        if self.diagnostics.len() >= DIAGNOSTICS_BOUND {
            self.diagnostics.pop_front();
        }
        self.diagnostics.push_back(d);
    }

    /// How many in-memory entries the kernel holds for operations: reports
    /// seen and waiting, allows answered, open in-band calls, connections
    /// invokes left on, and actions that left a gate. Operations that reached
    /// a terminal state hold none.
    pub fn tracked_operations(&self) -> usize {
        self.seen.len()
            + self.waiters.len()
            + self.allowed.len()
            + self.inband_open.len()
            + self.sent_on.len()
            + self.gates.values().map(|g| g.tracked()).sum::<usize>()
    }

    /// Why the kernel is fail-stopped, if it is. The driver exits with a
    /// failure status (section 3.10, point 6).
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    // ---- Step R1 (containment) and R5a -----------------------------------

    fn recover_sessions(&mut self, now: u64) -> Result<SelfTestReport, Refusal> {
        let quarantined = self.state.quarantined();
        let report = self.backend.self_test(&quarantined);
        let record = self_test_record(
            report.passed,
            &report.unbound,
            self.cfg.reserve.record_bound,
        );
        self.commit(vec![record], now)?;
        let ids: Vec<SessionId> = self.state.sessions.keys().copied().collect();
        for id in ids {
            let Some(s) = self.state.sessions.get(&id).cloned() else {
                continue;
            };
            match s.state {
                // R1: every launch with no recorded quiescence. An abandoned
                // session's launch is left out (and row S10 is reserved).
                SessionState::Opening
                | SessionState::Open
                | SessionState::Stopping
                | SessionState::Unavailable(_) => {
                    let outcome = if report.passed {
                        self.backend.recover(id, s.instance, &s.launch)
                    } else {
                        ContainOutcome::Unavailable(String::new())
                    };
                    let record = match (report.passed, outcome) {
                        (false, _) => Record::SessionUnavailable {
                            session: id,
                            reason: UnavailableReason::SelfTest,
                        },
                        // R1/R5a: shown quiesced.
                        (true, ContainOutcome::Quiesced) => Record::SessionQuiesced {
                            session: id,
                            reboot: false,
                        },
                        // Row S10 is reserved until the boot identity has
                        // been checked: a reboot is not taken as evidence.
                        (true, ContainOutcome::Rebooted) => Record::SessionUnavailable {
                            session: id,
                            reason: UnavailableReason::Containment(
                                "restart evidence is not yet trusted (row S10 reserved)".into(),
                            ),
                        },
                        (true, ContainOutcome::Unavailable(why)) => Record::SessionUnavailable {
                            session: id,
                            reason: UnavailableReason::Containment(bounded(&why)),
                        },
                    };
                    let quiesced = matches!(record, Record::SessionQuiesced { .. });
                    if record_changes(&s, &record) {
                        self.commit(vec![record], now)?;
                    }
                    if quiesced {
                        // Recorded quiesced: its reservation, bound again by
                        // the self-test, leaves the quarantine (section 3.5).
                        self.backend.release(&s.launch);
                        self.retry_cleanup(id, now)?;
                    }
                }
                // R1: a launch recorded quiesced whose clean-up is not
                // recorded. Its requested close waits for step R5a, after
                // steps R2 to R5.
                SessionState::Quiesced => self.retry_cleanup(id, now)?,
                // R1: a closed session's launch whose clean-up failed before
                // the close is still owed its removal.
                SessionState::Closed => self.retry_cleanup(id, now)?,
                SessionState::Abandoned => {}
            }
        }
        self.recover_operations(now)?;
        // R5a: a quiesced session closes if a close had been requested.
        let closing: Vec<SessionId> = self
            .state
            .sessions
            .values()
            .filter(|s| s.state == SessionState::Quiesced && s.close_requested)
            .map(|s| s.id)
            .collect();
        for id in closing {
            self.commit(vec![Record::SessionClosed { session: id }], now)?;
        }
        Ok(report)
    }

    /// Steps R2 to R5, applied once after R1: nothing was sent for a
    /// proposal or a pending approval; a dispatched operation may have been;
    /// every open turn ends.
    fn recover_operations(&mut self, now: u64) -> Result<(), Refusal> {
        let sessions: BTreeSet<SessionId> = self
            .state
            .ops
            .values()
            .filter(|o| !o.state.is_terminal())
            .map(|o| o.session)
            .chain(
                self.state
                    .turns
                    .values()
                    .filter(|t| !matches!(t.state, TurnState::Ended { .. }))
                    .map(|t| t.session),
            )
            .collect();
        for sid in sessions {
            let mut records = Vec::new();
            for o in self.state.session_ops(sid) {
                match o.state {
                    // R2.
                    OpState::Proposed | OpState::AwaitingApproval => {
                        records.push(Record::OpDenied {
                            op: o.id,
                            session: sid,
                            reason: crate::op::DenyReason::KernelRestart,
                            rule: None,
                        })
                    }
                    // R3 and R4: never denied and never sent again.
                    OpState::Dispatching => records.push(Record::OpOutcomeUnknown {
                        op: o.id,
                        session: sid,
                        reason: UnknownReason::KernelRestart,
                        local: o.kind == OpKind::N,
                    }),
                    _ => {}
                }
            }
            // R5.
            for t in self.state.turns.values().filter(|t| t.session == sid) {
                if !matches!(t.state, TurnState::Ended { .. }) {
                    records.push(Record::TurnEnded {
                        session: sid,
                        turn: t.id,
                        reason: TurnEndReason::KernelRestart,
                    });
                }
            }
            if !records.is_empty() {
                self.commit(records, now)?;
            }
        }
        Ok(())
    }

    // ---- Section 3.6 ----------------------------------------------------

    /// Admit a command (section 3.6). `raw` is the message as received.
    pub fn command(&mut self, caller: &Caller, raw: &[u8], now: u64) -> Result<Answer, Refusal> {
        // Step 1. An unauthenticated caller learns nothing else.
        if *caller == Caller::Unauthenticated {
            return Err(Refusal::Unauthenticated);
        }
        if self.failed.is_some() {
            return Err(Refusal::StorageFailed);
        }
        // Step 2.
        let env: CommandEnvelope = serde_json::from_slice(raw).map_err(|_| Refusal::Invalid)?;
        // Step 3. Version 1 gives a provider no method that is built yet: a
        // provider opens a session only for an approved operation (section
        // 3.5, rule 4), which needs the operation rows.
        if env.owner != self.cfg.owner || *caller != Caller::Owner {
            return Err(Refusal::Unauthorized);
        }
        // Steps 4 and 5.
        let scope = env.command.scope();
        let digest = Digest::of(&env.command.canonical());
        if let Some((d, receipt)) = self.state.dedup.get(&(scope, env.id.clone())) {
            return if *d == digest {
                Ok(Answer::Duplicate(receipt.clone()))
            } else {
                Err(Refusal::Mismatch)
            };
        }
        // Step 6.
        if env.generation != self.log.generation() {
            return Err(Refusal::Stale);
        }
        if let Some(sid) = env.command.session_id() {
            let s = self.state.sessions.get(&sid).ok_or(Refusal::Invalid)?;
            if env.command.expected().is_some_and(|e| e != s.revision) {
                return Err(Refusal::Stale);
            }
            // A cancel names the turn's ID, not a revision (section 2): it
            // is stale only if another turn is now the session's turn.
            if let Some(t) = env.command.turn()
                && s.turn.is_some_and(|cur| cur != t)
            {
                return Err(Refusal::Stale);
            }
        }
        // Steps 7 and 8, and the command table.
        let at = self.log.next_position();
        let method = env.command.method();
        let subject = env.command.subject();
        let admitted = |admitted: Admitted| Record::CommandAdmitted {
            scope,
            method,
            digest,
            receipt: Receipt {
                command: env.id.clone(),
                at,
                admitted,
            },
            subject,
        };
        let plan = match &env.command {
            Command::SessionOpen { config } => {
                return self.open_session(config, admitted, now);
            }
            Command::SubmitTurn { .. }
            | Command::CancelTurn { .. }
            | Command::Approve { .. }
            | Command::Reject { .. }
            | Command::Acknowledge { .. } => {
                return self.turn_or_op_command(&env.command, admitted(Admitted::Applied), now);
            }
            other => self.plan(other, admitted(Admitted::Applied)),
        };
        match plan {
            Plan::NoEffect => Ok(Answer::NoEffect),
            Plan::Control => self.control(&env.command, admitted(Admitted::Applied), now),
            Plan::Refuse(r) => Err(r),
            // Steps 9 and 10: commit decides capacity from each record's payer.
            Plan::Write { records, then } => {
                let receipt = receipt_of(&records);
                let closes = records.iter().find_map(|r| match r {
                    Record::SessionClosed { session } => Some(*session),
                    _ => None,
                });
                self.commit(records, now)?;
                self.then(then);
                if let Some(session) = closes {
                    self.retry_cleanup(session, now)?;
                }
                Ok(Answer::Admitted(receipt))
            }
        }
    }

    /// Row S1.
    fn open_session(
        &mut self,
        config: &crate::record::SessionConfig,
        admitted: impl Fn(Admitted) -> Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        // Row S1's guard.
        if self.state.self_test != Some((self.epoch, true)) {
            return Err(Refusal::SelfTest);
        }
        if !self.cfg.admitted_manifests.contains(&config.manifest) {
            return Err(Refusal::Manifest);
        }
        let session = self.state.next_session();
        let instance = InstanceNo(1);
        // Step 9 before the reservation, so a refusal binds nothing. The
        // launch parameters are not known yet; they are bounded by the record
        // bound, which the check adds.
        let probe = vec![
            admitted(Admitted::Opened { session }),
            Record::SessionOpening {
                session,
                instance,
                backend: self.backend.kind().to_owned(),
                manifest: config.manifest,
                launch: Default::default(),
                instructions: config.instructions,
                opener: Some(Opener::Owner),
                config: Some(Box::new(config.clone())),
            },
        ];
        // A record over its bound (a long command ID, a large overrides
        // list) is refused before anything is reserved.
        if probe
            .iter()
            .any(|r| r.encoded_len() > self.cfg.reserve.record_bound)
        {
            return Err(Refusal::Invalid);
        }
        if !self.fits(&probe, self.cfg.reserve.record_bound) {
            return Err(Refusal::Capacity);
        }
        let quarantined = self.state.quarantined();
        let launch = self
            .backend
            .reserve(session, instance, &quarantined)
            .map_err(|_| Refusal::Reservation)?;
        let records = vec![
            admitted(Admitted::Opened { session }),
            Record::SessionOpening {
                session,
                instance,
                backend: self.backend.kind().to_owned(),
                manifest: config.manifest,
                launch: launch.clone(),
                instructions: config.instructions,
                opener: Some(Opener::Owner),
                config: Some(Box::new(config.clone())),
            },
        ];
        let receipt = receipt_of(&records);
        if let Err(r) = self.commit(records, now) {
            self.backend.unreserve(&launch);
            return Err(r);
        }
        self.backend.launch(session, instance, &launch);
        Ok(Answer::Admitted(receipt))
    }

    /// The command table of section 3.5, for every command but open.
    fn plan(&self, cmd: &Command, receipt: Record) -> Plan {
        use SessionState as St;
        let with = |mut records: Vec<Record>, then| {
            records.insert(0, receipt.clone());
            Plan::Write { records, then }
        };
        if let Command::SetDailyCap { value } = cmd {
            // Row B5.
            return if self.state.daily_cap == *value {
                Plan::NoEffect
            } else {
                with(
                    vec![Record::BudgetCap {
                        value: *value,
                        unit: Unit::Requests,
                    }],
                    Then::Nothing,
                )
            };
        }
        let Some(sid) = cmd.session_id() else {
            return Plan::Refuse(Refusal::Invalid);
        };
        let Some(s) = self.state.sessions.get(&sid) else {
            return Plan::Refuse(Refusal::Invalid);
        };
        let stop = |cause| Record::SessionStopping {
            session: sid,
            cause,
        };
        let policy = crate::ids::PolicyRevision(s.policy.0 + 1);
        match cmd {
            // Mode and overrides: recorded in every state but final; in force
            // at the next step (or from row S2 while opening).
            Command::SetMode { mode, .. } => match &s.state {
                St::Closed | St::Abandoned => Plan::Refuse(Refusal::Closed),
                _ if s.mode == *mode => Plan::NoEffect,
                _ => with(
                    vec![Record::ModeChanged {
                        session: sid,
                        mode: *mode,
                        policy,
                    }],
                    Then::Nothing,
                ),
            },
            Command::SetOverrides { tools, .. } => match &s.state {
                St::Closed | St::Abandoned => Plan::Refuse(Refusal::Closed),
                _ if s.overrides == *tools => Plan::NoEffect,
                _ => with(
                    vec![Record::OverridesChanged {
                        session: sid,
                        tools: tools.clone(),
                        policy,
                    }],
                    Then::Nothing,
                ),
            },
            // Row B5.
            Command::SetSessionBudget { value, .. } => match &s.state {
                St::Closed | St::Abandoned => Plan::Refuse(Refusal::Closed),
                _ if s.budget == *value => Plan::NoEffect,
                _ => with(
                    vec![Record::BudgetSession {
                        session: sid,
                        value: *value,
                        unit: Unit::Requests,
                    }],
                    Then::Nothing,
                ),
            },
            // Close: S3 while opening; S4 at once when open with no turn;
            // recorded while stopping or unavailable; S9 when quiesced.
            Command::Close { .. } => match &s.state {
                St::Closed | St::Abandoned => Plan::NoEffect,
                _ if s.close_requested => Plan::NoEffect,
                St::Opening => with(
                    vec![
                        Record::CloseRequested { session: sid },
                        stop(StopCause::Close),
                    ],
                    Then::Stop(sid, s.instance),
                ),
                St::Open => Plan::Control,
                St::Stopping | St::Unavailable(_) => {
                    with(vec![Record::CloseRequested { session: sid }], Then::Nothing)
                }
                St::Quiesced => with(vec![Record::SessionClosed { session: sid }], Then::Nothing),
            },
            // Revoke: S3 while opening; S4 at once when open; recorded
            // otherwise, once.
            Command::Revoke { .. } => {
                let revoked = Record::GrantRevoked {
                    session: sid,
                    expired: false,
                    policy,
                };
                // Closed or abandoned and not yet revoked: recorded, as the
                // command table says. Its allowance is gone, so the step is
                // paid from free space (Ledger::payer) and can be refused
                // `capacity` at the bound.
                match &s.state {
                    _ if s.revoked => Plan::NoEffect,
                    St::Opening => with(
                        vec![revoked, stop(StopCause::Revoked)],
                        Then::Stop(sid, s.instance),
                    ),
                    St::Open => Plan::Control,
                    _ => with(vec![revoked], Then::Nothing),
                }
            }
            // Restart: as a close without the close.
            Command::Restart { .. } => match &s.state {
                St::Opening => Plan::Refuse(Refusal::Busy),
                St::Open if s.restart_requested => Plan::NoEffect,
                St::Open => Plan::Control,
                St::Stopping | St::Quiesced => Plan::NoEffect,
                St::Unavailable(_) => Plan::Refuse(Refusal::Unavailable),
                St::Closed | St::Abandoned => Plan::Refuse(Refusal::Closed),
            },
            // Row S7.
            Command::RetryContainment { .. } => match &s.state {
                // Section 3.8: containment retries per session are limited,
                // and the session's allowance pays for that many.
                St::Unavailable(_) if s.retries >= self.cfg.reserve.containment_retries => {
                    Plan::Refuse(Refusal::Limit)
                }
                St::Unavailable(_) => {
                    with(vec![stop(StopCause::Retry)], Then::Stop(sid, s.instance))
                }
                _ => Plan::NoEffect,
            },
            // Row S11.
            Command::Abandon { .. } => match &s.state {
                St::Unavailable(_) => with(
                    vec![Record::SessionAbandoned { session: sid }],
                    Then::Nothing,
                ),
                St::Closed | St::Abandoned => Plan::NoEffect,
                _ => Plan::Refuse(Refusal::NotUnavailable),
            },
            _ => Plan::Refuse(Refusal::Invalid),
        }
    }

    fn then(&mut self, then: Then) {
        match then {
            Then::Nothing => {}
            Then::Stop(s, i) => self.backend.stop(s, i),
        }
    }

    // ---- Backend reports: rows S2, S3, S5, S6, S9 -----------------------

    /// Row S2: the launch was released and the instance answered
    /// `initialize` within the deadline.
    pub fn launch_ready(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        now: u64,
    ) -> Result<(), Refusal> {
        self.live()?;
        let Some(s) = self.current(session, instance) else {
            self.diagnose(Diagnostic {
                stage: "backend_report",
                code: "stale_instance",
                session: Some(session),
                detail: format!("instance {instance}"),
            });
            return Ok(());
        };
        if s.state != SessionState::Opening {
            return Ok(());
        }
        self.commit(vec![Record::SessionOpen { session, instance }], now)?;
        // Row S2: open the send gate.
        self.gates.entry(session).or_default().open();
        Ok(())
    }

    /// Row S3: a launch step failed.
    pub fn launch_failed(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        now: u64,
    ) -> Result<(), Refusal> {
        self.live()?;
        let Some(s) = self.current(session, instance) else {
            self.diagnose(Diagnostic {
                stage: "backend_report",
                code: "stale_instance",
                session: Some(session),
                detail: format!("instance {instance}"),
            });
            return Ok(());
        };
        if s.state != SessionState::Opening {
            return Ok(());
        }
        self.stop(session, StopCause::LaunchFailed, now)
    }

    /// Rows S5 and S6: containment returned.
    pub fn containment_returned(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        outcome: ContainOutcome,
        now: u64,
    ) -> Result<(), Refusal> {
        self.live()?;
        let Some(s) = self.current(session, instance).cloned() else {
            self.diagnose(Diagnostic {
                stage: "backend_report",
                code: "stale_instance",
                session: Some(session),
                detail: format!("instance {instance}"),
            });
            return Ok(());
        };
        if s.state != SessionState::Stopping {
            return Ok(());
        }
        match outcome {
            ContainOutcome::Quiesced => {
                let launch = s.launch.clone();
                self.commit(
                    vec![Record::SessionQuiesced {
                        session,
                        reboot: false,
                    }],
                    now,
                )?;
                // Row S5: the launch is recorded quiesced, so its reservation
                // leaves the quarantine.
                self.backend.release(&launch);
                self.after_quiesced(session, now)
            }
            ContainOutcome::Rebooted => {
                self.unavailable(session, "restart evidence outside recovery".to_owned(), now)
            }
            ContainOutcome::Unavailable(why) => self.unavailable(session, bounded(&why), now),
        }
    }

    /// Deadlines and the grant's own expiry, by the kernel's clock.
    pub fn tick(&mut self, now: u64) -> Result<(), Refusal> {
        self.live()?;
        let due: Vec<(SessionId, bool, bool)> = self
            .state
            .sessions
            .values()
            .filter(|s| !s.state.is_final())
            .map(|s| {
                let expired = !s.revoked && s.grant_expiry.is_some_and(|e| e <= now);
                let late = s.state == SessionState::Opening
                    && now >= s.opening_at.saturating_add(self.cfg.launch_deadline_ms);
                (s.id, expired, late)
            })
            .filter(|(_, e, l)| *e || *l)
            .collect();
        for (sid, expired, late) in due {
            if expired {
                // A grant's own expiry is a revocation made by the clock.
                let Some(s) = self.state.sessions.get(&sid) else {
                    continue;
                };
                let instance = s.instance;
                let revoked = Record::GrantRevoked {
                    session: sid,
                    expired: true,
                    policy: crate::ids::PolicyRevision(s.policy.0 + 1),
                };
                if matches!(s.state, SessionState::Opening | SessionState::Open) {
                    // Rows 10, 14, 24 and 29, row T7 and row S3 or S4.
                    let _ = instance;
                    self.stop_session(sid, StopCause::GrantExpired, vec![revoked], now)?;
                } else {
                    self.commit(vec![revoked], now)?;
                }
            } else if late {
                // Row S3: the launch deadline passed.
                self.stop(sid, StopCause::LaunchDeadline, now)?;
            }
        }
        self.tick_operations(now)
    }

    fn stop(&mut self, session: SessionId, cause: StopCause, now: u64) -> Result<(), Refusal> {
        self.stop_session(session, cause, Vec::new(), now)
    }

    fn unavailable(&mut self, session: SessionId, why: String, now: u64) -> Result<(), Refusal> {
        // Row S6: the clean-up is not done and the reservation stays.
        self.commit(
            vec![Record::SessionUnavailable {
                session,
                reason: UnavailableReason::Containment(why),
            }],
            now,
        )?;
        Ok(())
    }

    /// Row S5's action and row S9: clean up, then close if a close was
    /// requested. A close does not wait for the clean-up: the session can
    /// still be closed (section 3.5), and the removal stays owed.
    fn after_quiesced(&mut self, session: SessionId, now: u64) -> Result<(), Refusal> {
        self.retry_cleanup(session, now)?;
        let close = self
            .state
            .sessions
            .get(&session)
            .is_some_and(|s| s.close_requested);
        if close {
            self.commit(vec![Record::SessionClosed { session }], now)?;
        }
        Ok(())
    }

    /// The backend's clean-up for the current launch, if it is owed: tried
    /// at row S5, again at each start (step R1) and, once built, at the next
    /// submit (row S8). A failure is counted and the session's state does
    /// not change.
    fn retry_cleanup(&mut self, session: SessionId, now: u64) -> Result<(), Refusal> {
        let Some(s) = self.state.sessions.get(&session) else {
            return Ok(());
        };
        if s.cleaned || !matches!(s.state, SessionState::Quiesced | SessionState::Closed) {
            return Ok(());
        }
        let instance = s.instance;
        match self.backend.cleanup(session, instance) {
            Ok(()) => {
                self.commit(vec![Record::SessionCleanup { session, instance }], now)?;
            }
            Err(e) => self.diagnose(Diagnostic {
                stage: "cleanup",
                code: "markers_not_removed",
                session: Some(session),
                detail: bounded(&e.0),
            }),
        }
        Ok(())
    }

    fn current(&self, session: SessionId, instance: InstanceNo) -> Option<&Session> {
        self.state
            .sessions
            .get(&session)
            .filter(|s| s.instance == instance)
    }

    fn live(&self) -> Result<(), Refusal> {
        match self.failed {
            Some(_) => Err(Refusal::StorageFailed),
            None => Ok(()),
        }
    }

    // ---- The one write path ---------------------------------------------

    /// Write `records` as one durable step, then apply them and tell the
    /// observer. A step with a record paid from free space is an admission:
    /// it must leave every allowance free after it (section 3.10).
    fn commit(&mut self, records: Vec<Record>, now: u64) -> Result<Position, Refusal> {
        if self.failed.is_some() {
            return Err(Refusal::StorageFailed);
        }
        // Section 3.10: every record has a maximum size.
        if records
            .iter()
            .any(|r| r.encoded_len() > r.bound(&self.cfg.reserve))
        {
            return Err(Refusal::Invalid);
        }
        let funding = self.funding(&records);
        let step = Step {
            owner: self.cfg.owner.clone(),
            epoch: self.epoch,
            at: now,
            records,
        };
        match self.log.commit(&step, funding) {
            Ok(pos) => {
                self.state.apply_step(&self.cfg.reserve, pos, &step);
                self.observer.durable(pos, &step);
                self.forget_finished(&step);
                Ok(pos)
            }
            Err(CommitError::Capacity) => Err(Refusal::Capacity),
            Err(CommitError::TooLarge(_)) => Err(Refusal::Invalid),
            Err(CommitError::Storage(why)) => {
                self.fail_stop(why);
                Err(Refusal::StorageFailed)
            }
        }
    }

    /// How a step of `records` is paid for. A step with a record paid from
    /// free space is an admission: it must leave every allowance, as they
    /// will be after it, free.
    fn funding(&self, records: &[Record]) -> Funding {
        let mut admission = false;
        let mut ledger: Ledger = self.state.ledger.clone();
        let mut live = self.state.live_sessions();
        for r in records {
            let instance = r
                .session()
                .and_then(|s| self.state.sessions.get(&s))
                .map(|s| s.instance);
            admission |= ledger.payer(r, instance) == Payer::Admission;
            match r {
                Record::SessionOpening {
                    instance: InstanceNo(1),
                    ..
                } => live += 1,
                Record::SessionClosed { .. } | Record::SessionAbandoned { .. } => {
                    live = live.saturating_sub(1)
                }
                _ => {}
            }
            ledger.account(&self.cfg.reserve, r, instance);
        }
        if admission {
            Funding::Admission {
                reserve_after: ledger.held(&self.cfg.reserve, live),
            }
        } else {
            Funding::Reserve
        }
    }

    /// Whether a step of `records`, plus `slack` bytes, would be accepted.
    fn fits(&mut self, records: &[Record], slack: u64) -> bool {
        let step = Step {
            owner: self.cfg.owner.clone(),
            epoch: self.epoch,
            at: 0,
            records: records.to_vec(),
        };
        let len = step.encode().len() as u64 + slack;
        let funding = self.funding(records);
        self.log.capacity().fits(len, funding)
    }

    /// Section 3.10, "at the time": latch (the journal has), close every
    /// gate, end every session's processes, tell clients, and record
    /// nothing. The driver then exits.
    fn fail_stop(&mut self, why: String) {
        self.failed = Some(why);
        // Point 2: every gate closes and every queued action is dropped.
        for g in self.gates.values_mut() {
            g.drop_all();
        }
        self.backend.kill_all();
        let sessions: Vec<SessionId> = self
            .state
            .sessions
            .values()
            .filter(|s| !s.state.is_final())
            .map(|s| s.id)
            .collect();
        self.observer.storage_failed(&sessions);
    }
}

/// The most diagnostics kept in memory.
pub const DIAGNOSTICS_BOUND: usize = 1024;

/// The most tool calls remembered as answered without an operation, for one
/// harness instance. Past it the oldest is forgotten, and an echo of it is
/// then judged as a result that no allow explains.
pub const ANSWERED_BOUND: usize = 1024;

/// Tool calls answered without an operation, for one instance, oldest first.
#[derive(Debug, Default)]
struct Answered {
    order: VecDeque<String>,
    /// For each call: `true` if it was allowed (a Mitzo tool's pre-allow),
    /// `false` if row 1a denied it.
    calls: HashMap<String, bool>,
}

impl Answered {
    fn insert(&mut self, call: &str, allowed: bool) {
        if self.calls.insert(call.to_owned(), allowed).is_none() {
            self.order.push_back(call.to_owned());
            if self.order.len() > ANSWERED_BOUND
                && let Some(old) = self.order.pop_front()
            {
                self.calls.remove(&old);
            }
        }
    }
}

/// Whether recording `r` would change `s` (step R1 writes nothing for an
/// outcome already recorded).
fn record_changes(s: &Session, r: &Record) -> bool {
    match r {
        Record::SessionUnavailable { reason, .. } => {
            s.state != SessionState::Unavailable(reason.clone())
        }
        _ => true,
    }
}

fn receipt_of(records: &[Record]) -> Receipt {
    match records.first() {
        Some(Record::CommandAdmitted { receipt, .. }) => receipt.clone(),
        _ => unreachable!("a command's step starts with its receipt"),
    }
}

/// The longest reason text a record carries from another component, in
/// bytes. Longer text is cut at a character boundary and marked, so a long
/// error can never stop its outcome from being recorded. Control characters
/// are replaced first, so JSON escaping cannot grow the text past six times
/// this bound.
pub const REASON_BOUND: usize = 256;

fn bounded(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { '\u{FFFD}' } else { c })
        .collect();
    if clean.len() <= REASON_BOUND {
        return clean;
    }
    let mut end = REASON_BOUND - 3;
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &clean[..end])
}

/// Step R1's self-test record, with its list of unbound reservations cut
/// until the record's encoding fits `record_bound`. Dropped entries are
/// counted in a last "more" entry, so the record always says how many there
/// were, and the start is never stopped by a long list.
fn self_test_record(passed: bool, unbound: &[String], record_bound: u64) -> Record {
    let make = |items: Vec<String>| Record::SelfTest {
        passed,
        unbound: items,
    };
    let mut kept: Vec<String> = unbound.iter().map(|i| bounded(i)).collect();
    loop {
        let dropped = unbound.len() - kept.len();
        let mut items = kept.clone();
        if dropped > 0 {
            items.push(format!("... and {dropped} more"));
        }
        let record = make(items);
        if record.encoded_len() <= record_bound || kept.is_empty() {
            return record;
        }
        kept.pop();
    }
}

/// Step R0's store clean-up, counted rather than recorded.
fn start_diagnostics(replayed: &crate::log::Replayed) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if replayed.torn_tail {
        out.push(Diagnostic {
            stage: "start",
            code: "torn_tail_discarded",
            session: None,
            detail: String::new(),
        });
    }
    for g in &replayed.removed_uncommitted {
        out.push(Diagnostic {
            stage: "start",
            code: "uncommitted_generation_removed",
            session: None,
            detail: format!("generation {g}"),
        });
    }
    for (name, why) in &replayed.cleanup_failures {
        out.push(Diagnostic {
            stage: "start",
            code: "store_cleanup_failed",
            session: None,
            detail: bounded(&format!("{name}: {why}")),
        });
    }
    out
}
