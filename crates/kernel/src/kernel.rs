//! The kernel: start-up (steps R0, R1 and R5a), command admission (section
//! 3.6) and the session rows that need no turn (section 3.5).
//!
//! Every row has the same shape: check the guard against [`State`], build the
//! step's records, [`commit`](Kernel::commit) them, and only then act through
//! a port. A failed commit acts on nothing.

mod flow;
mod reads;
mod relay;
mod renewal;
mod rotation;
mod writes;

pub use relay::{Clock, RelayLink};

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;

use mitzo_journal::{FailStop, Funding, Storage};

use crate::admission::{Answer, Caller, Command, CommandEnvelope, Refusal};
use crate::gate::Gate;
use crate::ids::{
    Epoch, Generation, InstanceNo, OwnerId, Position, ProviderName, SessionId, ToolName, TurnId,
};
use crate::log::{CommitError, DataDirLock, KernelLog, OpenError};
use crate::network::{
    AppId, GITHUB_APP_TOKEN, InstallationId, NetworkConfig, NetworkGrant, NetworkProfile,
};
use crate::op::{
    ConnectionId, OpId, OpKind, OpState, ReportKind, TurnEndReason, TurnState, UnknownReason,
};
use crate::ports::{
    Account, AccountState, Backend, ContainOutcome, CredentialBlock, CredentialProfile, Custodian,
    IssueError, IssueRequest, Manifest, RandomSource, SelfTestReport, StepObserver, Transport,
};
use crate::record::{
    Admitted, Digest, LaunchParams, Mode, Opener, Receipt, Record, SessionConfig, Step, StopCause,
    UnavailableReason, Unit,
};
use crate::reserve::{Ledger, Payer, ReserveConfig};
use crate::serve::ServeEntry;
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
    /// Admitted launch manifests, by harness kind (sections 2 and 4.6;
    /// revision 20, "What an open names").
    pub manifests: BTreeMap<String, Manifest>,
    /// Section 4.7: the repositories sessions may reach, and the App they
    /// reach them through. None: no session is given a network grant. Given
    /// only to sessions of a manifest that names a network profile.
    pub network: Option<NetworkConfig>,
    /// Labels of the owner's enrolled credentials that the kernel asks the
    /// custodian about at each start (revision 21, section 4.3 and R6). The
    /// kernel's view of each comes from `account.status`, refreshed at each
    /// start and by [`Kernel::account_changed`]; the launch's
    /// `credential.issue` is the authority.
    pub accounts: BTreeSet<String>,
    /// The configured service names (section 3.5, "What a name may do in a
    /// session"). Revision 21: configuration no longer names sessions for a
    /// service. Each name's set is revision 20's configured list, read only
    /// to be converted once, at a start, into `session.served` records with
    /// `deliver` and `restart` (section 3.5, "The installation's
    /// configuration no longer names sessions"); it grants nothing itself,
    /// and is empty once the operator has dropped it.
    pub services: BTreeMap<ProviderName, BTreeSet<SessionId>>,
    /// Section 3.8 (revision 21): the number of names one session's grants
    /// may hold; over it, the open or `session.serve` is refused `limit`.
    pub max_served_names: usize,
    /// Section 3.8 (revision 21): the longest an all-sessions grant may last,
    /// in milliseconds from the time it is decided; longer is `limit`.
    pub max_grant_all_ms: u64,
    /// Section 2, "Turn ID": how many draws an input's identifier may take
    /// before the command is refused `identifier_unavailable`.
    pub max_id_draws: u32,
    /// Row S3: how long a launch may take, in milliseconds.
    pub launch_deadline_ms: u64,
    /// The fixed set of providers (section 1).
    pub providers: BTreeSet<ProviderName>,
    /// Rows 12 and 13: how long a provider has, in milliseconds.
    pub provider_deadline_ms: u64,
    /// Row 23: how long a native tool may run, in milliseconds.
    pub native_deadline_ms: u64,
    /// Rows T5 and T6: how long a cancel may take, in milliseconds.
    pub cancel_deadline_ms: u64,
    /// Row 9: approval expiry, a policy value (section 3.8): the default.
    pub approval_expiry_ms: u64,
    /// Section 3.8 (the owner's decision of 2026-12-17, note section 14.22):
    /// the expiry for named tools, by their exact name in a manifest's tool
    /// table, in place of the default. A name no admitted manifest has is
    /// refused at the start ([`StartError::Config`]). Every value, like the
    /// default, is capped at the session's manifest's admitted hold.
    pub approval_expiry_by_tool: BTreeMap<ToolName, u64>,
    /// Section 3.8: operations in flight for one session.
    pub max_in_flight: usize,
    /// Section 3.8: pending approvals for one session.
    pub max_pending_approvals: usize,
    /// Section 3.8: steers in one turn (row T9).
    pub max_steers_per_turn: usize,
    /// Section 3.8: how long a turn begun by row T10 may take to be reported
    /// started for its steer (row T10a), in milliseconds.
    pub steer_deadline_ms: u64,
    /// Section 4.3 (rows B1 and R1): a count is written each time it
    /// reaches a multiple of this many requests, and resumes this many past
    /// its last written value after a start. At least 1.
    pub budget_interval: u64,
    /// Section 4.3: the installation's time zone, as minutes east of UTC.
    /// The accounting day is a calendar day there.
    pub utc_offset_minutes: i32,
    /// Sections 3.8 and 4.7.2: the caps on writes.
    pub writes: WriteLimits,
}

/// The caps on the writes that sessions' relays hold (sections 3.8 and
/// 4.7.2). The caps on one body, on a push's commands and on one session's
/// held bodies belong to the network profile, and so to the launch
/// manifest's digest: they move there with the write grammars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteLimits {
    /// The largest body of one push, in bytes.
    pub push_body: u64,
    /// The largest body of one API write, in bytes.
    pub api_body: u64,
    /// The most commands in one push.
    pub push_commands: usize,
    /// All of one session's held bodies, in bytes.
    pub held_session: u64,
    /// All of the installation's held bodies, in bytes.
    pub held_installation: u64,
    /// Writes of one session in any hour.
    pub per_hour: usize,
}

impl Default for WriteLimits {
    fn default() -> Self {
        Self {
            push_body: 128 << 20,
            api_body: 256 << 10,
            push_commands: 32,
            held_session: 512 << 20,
            held_installation: 2 << 30,
            per_hour: 60,
        }
    }
}

/// The ports a kernel is started with.
pub struct Ports {
    /// Runs and contains sessions.
    pub backend: Box<dyn Backend + Send>,
    /// Told of every durable step.
    pub observer: Box<dyn StepObserver + Send>,
    /// Carries actions out of the send gates.
    pub transport: Box<dyn Transport + Send>,
    /// Draws input identifiers (section 2, "Turn ID").
    pub random: Box<dyn RandomSource + Send>,
    /// The enrolment interface (revision 21, section 4.3).
    pub custodian: Box<dyn Custodian + Send>,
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
    /// The configuration is refused before anything is read or ended: a
    /// per-tool approval expiry names a tool no admitted manifest has, or
    /// the journal cannot carry a call at the call limit (section 3.8).
    Config(String),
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
            Self::Config(why) => write!(f, "the configuration is refused: {why}"),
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
    backend: Box<dyn Backend + Send>,
    observer: Box<dyn StepObserver + Send>,
    transport: Box<dyn Transport + Send>,
    random: Box<dyn RandomSource + Send>,
    custodian: Box<dyn Custodian + Send>,
    /// Section 4.3 (R6): the kernel's view of the custodian's
    /// `account.status`, by label. The open's account checks read it.
    accounts: BTreeMap<String, Account>,
    /// The labels the custodian could not answer for when it was last
    /// asked. The accounts read shows them so; opens go by the earlier
    /// entry in `accounts`, if there is one (`ENROL-unreadable`).
    unread: BTreeSet<String>,
    /// The clock of the newest step, for records written as an action
    /// leaves the gate (`steer.written`).
    last_now: u64,
    /// The command whose step is being written, for rule `EV-command-id`.
    command_id: Option<crate::ids::CommandId>,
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
    /// Row T10: steers the adapter reported queued.
    steer_queued: BTreeSet<TurnId>,
    /// Row T10a: the input each session's instance reported started last.
    last_started: BTreeMap<SessionId, TurnId>,
    /// Row T10a: inputs reported started.
    started_inputs: BTreeMap<TurnId, SessionId>,
    /// Providers connected now, with their current connection.
    connected: BTreeMap<ProviderName, ConnectionId>,
    /// The connection each invoke left on (row 13).
    sent_on: BTreeMap<OpId, ConnectionId>,
    /// Section 4.3: the budget counts, kept in memory and written every
    /// `budget_interval` requests.
    budget: relay::Counts,
    /// Section 4.7.4: when each session's GitHub tokens are next to be
    /// renewed, once a renewal of the instance was tried.
    renewals: renewal::Next,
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
            random,
            custodian,
        } = ports;
        // Section 3.8: a per-tool expiry names a tool of an admitted
        // manifest, or the configuration is refused before the log is read.
        if let Some(tool) = cfg
            .approval_expiry_by_tool
            .keys()
            .find(|t| !cfg.manifests.values().any(|m| m.tools().contains_key(*t)))
        {
            return Err(StartError::Config(format!(
                "approval_expiry_by_tool names {tool}, which no admitted manifest's tool table has"
            )));
        }
        // Section 4.7: a network configuration that cannot be used stops the
        // start, rather than every open.
        if let Some(network) = &cfg.network {
            network
                .check(grant_room(&cfg, backend.as_ref()))
                .map_err(StartError::Config)?;
        }
        // Section 3.10: every charge includes a step's framing for this owner.
        cfg.reserve.step_framing = Step::framing(&cfg.owner);
        // Section 3.8 (`LIM-call-size`): the journal must be able to carry a
        // call at the call limit.
        let largest_call = cfg
            .reserve
            .call_limit
            .saturating_add(cfg.reserve.record_bound)
            .saturating_add(cfg.reserve.step_framing);
        if largest_call > u64::from(mitzo_journal::MAX_PAYLOAD) {
            return Err(StartError::Config(format!(
                "the call limit of {} bytes makes a record of up to {largest_call} bytes, and the journal carries {}",
                cfg.reserve.call_limit,
                mitzo_journal::MAX_PAYLOAD
            )));
        }
        // Step R0: the lock is held (the caller took it); read the log.
        let (log, replayed) = match KernelLog::open(storage, latch, cfg.capacity) {
            Ok(x) => x,
            Err(OpenError::Untrusted(why)) => {
                untrusted_exit(backend.as_mut());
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
                untrusted_exit(backend.as_mut());
                return Err(StartError::Untrusted(format!(
                    "step {pos} names another owner"
                )));
            }
            state.apply_step(&cfg.reserve, *pos, step);
        }
        // Step R0: only a log every step of which passed is replayed to the
        // observer, so an untrusted start delivers nothing.
        let mut observer = observer;
        for (pos, step) in &replayed.steps {
            observer.replayed(*pos, step);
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
            random,
            custodian,
            accounts: BTreeMap::new(),
            unread: BTreeSet::new(),
            command_id: None,
            last_now: now,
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
            steer_queued: BTreeSet::new(),
            last_started: BTreeMap::new(),
            started_inputs: BTreeMap::new(),
            sent_on: BTreeMap::new(),
            budget: relay::Counts::default(),
            renewals: renewal::Next::new(),
            _lock: lock,
        };
        for d in start {
            kernel.diagnose(d);
        }
        // R6: the view of the custodian is refreshed at each kernel start,
        // for every configured label and every label a live session runs
        // under or has pending (an account enrolled while the kernel ran
        // is not in the configuration).
        let mut labels: BTreeSet<String> = kernel.cfg.accounts.clone();
        for s in kernel.state.sessions.values() {
            if !s.state.is_final() {
                labels.insert(s.account.clone());
                labels.extend(s.pending.account.clone());
            }
        }
        for label in labels {
            kernel.account_changed(&label);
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
        let recovered = kernel
            .recover_sessions(now)
            .and_then(|report| kernel.resume_counts(now).map(|()| report))
            // Revision 21 (section 3.5): an all-sessions grant whose expiry
            // passed while the kernel was down is recorded ended before any
            // command is admitted.
            .and_then(|report| kernel.expire_grants_all(now).map(|()| report))
            .and_then(|report| kernel.convert_configured_serves(now).map(|()| report));
        let self_test = match recovered {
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

    /// Row T10a: how many inputs are remembered as reported started. Bounded
    /// by the sessions' running turns and pending steers.
    pub fn started_inputs(&self) -> usize {
        self.started_inputs.len()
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
                        ContainOutcome::Unavailable("self-test failed".into())
                    };
                    if let ContainOutcome::Unavailable(why)
                    | ContainOutcome::MembershipUnknown(why) = &outcome
                    {
                        self.diagnose(Diagnostic {
                            stage: "recovery",
                            code: "not_quiesced",
                            session: Some(id),
                            detail: bounded(why),
                        });
                    }
                    let record = match (report.passed, outcome) {
                        (false, _) => Record::SessionUnavailable {
                            session: id,
                            reason: UnavailableReason::SelfTest,
                            marker_dir: s.launch.marker_dir.clone(),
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
                            reason: UnavailableReason::NotQuiesced,
                            marker_dir: s.launch.marker_dir.clone(),
                        },
                        (true, ContainOutcome::MembershipUnknown(_)) => {
                            Record::SessionUnavailable {
                                session: id,
                                reason: UnavailableReason::MembershipUnknown,
                                marker_dir: s.launch.marker_dir.clone(),
                            }
                        }
                        (true, ContainOutcome::Unavailable(_)) => Record::SessionUnavailable {
                            session: id,
                            reason: UnavailableReason::NotQuiesced,
                            marker_dir: s.launch.marker_dir.clone(),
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
            .chain(
                self.state
                    .steers
                    .values()
                    .filter(|st| st.state.pending())
                    .map(|st| st.session),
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
            // R5: a steer recorded and not recorded as written or as not
            // delivered gets `steer.delivery_unknown`, and is never sent
            // again; one written with no outcome is discarded.
            for st in self.state.steers.values().filter(|st| st.session == sid) {
                match st.state {
                    crate::op::SteerState::Accepted => records.push(Record::SteerDeliveryUnknown {
                        session: sid,
                        steer: st.id,
                    }),
                    crate::op::SteerState::Written => records.push(Record::SteerDiscarded {
                        session: sid,
                        steer: st.id,
                        cause: crate::op::DiscardCause::KernelRestart,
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
        // Rule `CLOCK-first` (revision 20): every due deadline and expiry is
        // applied before the command is judged.
        self.clock(now)?;
        let answer = self.admit(caller, raw, now);
        self.command_id = None;
        answer
    }

    fn admit(&mut self, caller: &Caller, raw: &[u8], now: u64) -> Result<Answer, Refusal> {
        // Step 2.
        let env: CommandEnvelope = serde_json::from_slice(raw).map_err(|_| Refusal::Invalid)?;
        // A command ID is bounded and of printable ASCII other than `"` and
        // `\`, so its encoded size is its length (section 3.10).
        if !crate::record::command_id_valid(&env.id.0) || !env.command.validate() {
            return Err(Refusal::Invalid);
        }
        // Revision 21 (section 3.5): a name in `serves`, or the name of a
        // `session.serve`, that is not a configured name is `invalid`.
        if !self.names_configured(&env.command) {
            return Err(Refusal::Invalid);
        }
        // Step 3 (rule `ROLE-send`).
        if env.owner != self.cfg.owner {
            return Err(Refusal::Forbidden);
        }
        self.authorise(caller, &env.command)?;
        // Steps 4 and 5.
        let scope = env.command.scope();
        let digest = Digest::of(&env.command.canonical());
        // Keyed by the authenticated caller: another caller's command with
        // the same ID is a separate command, and never learns of this one.
        let caller_id = match caller {
            Caller::Service(name) => crate::record::CallerId::Service(name.clone()),
            Caller::Provider(name) => crate::record::CallerId::Provider(name.clone()),
            Caller::Owner | Caller::Unauthenticated => crate::record::CallerId::Owner,
        };
        if let Some((d, receipt)) =
            self.state
                .dedup
                .get(&(caller_id.clone(), scope, env.id.clone()))
        {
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
            // A change of mode or of the overrides names the policy revision
            // (revision 23), and a submit or a steer may (revision 21). A
            // policy change since makes it stale, though the session revision
            // did not move; a turn does not. A revocation names neither, so
            // only the store generation above can make it stale.
            if env.command.expected_policy().is_some_and(|p| p != s.policy) {
                return Err(Refusal::Stale);
            }
            // A cancel names the turn's ID, not a revision (section 2): it
            // is stale only if another turn is now the session's turn.
            if let Some(t) = env.command.turn()
                && s.turn.is_some_and(|cur| cur != t)
            {
                return Err(Refusal::Stale);
            }
            // Revision 20: a restart that only stops may name the instance it
            // ends, and is stale once that is not the newest.
            if env.command.instance().is_some_and(|i| i != s.instance) {
                return Err(Refusal::Stale);
            }
        }
        // Section 3.11 (`POL-override`): an override list that names a tool
        // the manifest's table does not let an override name does not fit a
        // grant. It reads the session's manifest, so it is decided only after
        // the caller's authority and the session's revision (steps 3 to 6),
        // and tells nothing about a session to a caller that may not name it
        // (CEN-61413530DDD7). Interim, see r21 question: the note gives no
        // code of its own for it; it is `invalid`.
        if !self.overrides_fit(&env.command) {
            return Err(Refusal::Invalid);
        }
        // Rule `EV-command-id`: from here every step this command writes
        // carries its ID.
        self.command_id = Some(env.id.clone());
        // Steps 7 to 10, and the command table.
        let at = self.log.next_position();
        let method = env.command.method();
        let subject = env.command.subject();
        let admitted = |admitted: Admitted| Record::CommandAdmitted {
            caller: caller_id.clone(),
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
            Command::SessionOpen {
                config,
                opened_for,
                serves,
            } => {
                return self.open_session(caller, config, *opened_for, serves, admitted, now);
            }
            Command::Rotate {} => return self.rotate_store(&env.id, now),
            Command::GrantAll {
                name,
                deliver,
                restart,
                expires_at,
            } => {
                let grant = crate::serve::GrantAll {
                    deliver: *deliver,
                    restart: *restart,
                    expires_at: *expires_at,
                };
                return self.grant_all(name, grant, admitted(Admitted::Applied), now);
            }
            Command::RevokeAll { name } => {
                return self.revoke_all(name, admitted(Admitted::Applied), now);
            }
            Command::SubmitTurn { .. }
            | Command::SteerTurn { .. }
            | Command::CancelTurn { .. }
            | Command::Approve { .. }
            | Command::Reject { .. }
            | Command::Acknowledge { .. } => {
                return self.turn_or_op_command(
                    caller,
                    &env.command,
                    admitted(Admitted::Applied),
                    now,
                );
            }
            Command::Restart { .. } => {
                return self.restart(caller, &env.command, admitted(Admitted::Applied), now);
            }
            other => self.plan(other, admitted(Admitted::Applied)),
        };
        match plan {
            Plan::NoEffect => Ok(Answer::NoEffect),
            Plan::Control => {
                self.control(&env.command, admitted(Admitted::Applied), Vec::new(), now)
            }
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

    /// Step 3: the role table of section 3.5 (rule `ROLE-send`). What a
    /// command's state decides is left to step 7.
    fn authorise(&self, caller: &Caller, cmd: &Command) -> Result<(), Refusal> {
        match (caller, cmd) {
            // The owner's submit never names an operation: that field is a
            // provider's (rule `ORIGIN`). It does not fit the schema for this
            // caller.
            (
                Caller::Owner,
                Command::SubmitTurn {
                    operation: Some(_), ..
                }
                | Command::SteerTurn {
                    operation: Some(_), ..
                },
            ) => Err(Refusal::Invalid),
            // Section 3.5, rule 4: the owner's open never carries
            // `opened_for` (`invalid`); a provider opens a session only for
            // an operation it serves (rules 3 and 4).
            (
                Caller::Owner,
                Command::SessionOpen {
                    opened_for: Some(_),
                    ..
                },
            ) => Err(Refusal::Invalid),
            (Caller::Owner, _) => Ok(()),
            // Revision 21: `serves` is the owner's grant; a provider changes
            // no grant (the role table: a provider cannot change a grant).
            (
                Caller::Provider(_),
                Command::SessionOpen {
                    opened_for: Some(_),
                    serves,
                    ..
                },
            ) if serves.is_empty() => Ok(()),
            // Row T9 and rule `ROLE-send`: a service steers as itself, and
            // never names an operation; a provider may.
            (
                Caller::Service(_),
                Command::SteerTurn {
                    operation: Some(_), ..
                },
            ) => Err(Refusal::Invalid),
            // Its reach is decided here too, as for a submit (below).
            (
                Caller::Service(name) | Caller::Provider(name),
                Command::SteerTurn { session, .. },
            ) => self.reach(name, *session),
            // A service or a provider: a submit that names no start kind and
            // no seed. A service never names an operation.
            (
                Caller::Service(_),
                Command::SubmitTurn {
                    operation: Some(_), ..
                },
            ) => Err(Refusal::Invalid),
            // Which sessions a service's or a provider's input may go to is
            // role authority, decided here at step 3, before duplicates, the
            // revision or the session's existence are looked at: a session it
            // may not reach is `forbidden` whether or not it exists, and
            // nothing else about it is told (section 3.6, step 3; revision 21,
            // section 3.5, "Where such input may go": only where the name
            // holds `deliver`, in `provider_may_reach`).
            (
                Caller::Service(name) | Caller::Provider(name),
                Command::SubmitTurn {
                    session,
                    start: None,
                    seed: None,
                    ..
                },
            ) => self.reach(name, *session),
            // Decision D2: the one restart a service may send sets a fresh
            // start and a seed, nothing else, names the session revision, and
            // is for a session where the service holds `restart`, which only
            // the owner's grant gives (revision 21, section 3.5).
            (
                Caller::Service(name),
                Command::Restart {
                    session,
                    expect: Some(_),
                    instance: None,
                    start: Some(crate::record::StartKind::Fresh),
                    seed: Some(_),
                    account: None,
                },
            ) if self
                .state
                .power(*session, name, crate::serve::Power::Restart)
                .is_some() =>
            {
                Ok(())
            }
            // Everything else from a service or a provider, including a
            // provider's `session.open` with no `opened_for` (rule
            // `OPEN-provider-only-for`).
            _ => Err(Refusal::Forbidden),
        }
    }

    /// Step 3: whether `name` may put input into `session`.
    fn reach(&self, name: &ProviderName, session: SessionId) -> Result<(), Refusal> {
        if self.provider_may_reach(name, session) {
            Ok(())
        } else {
            Err(Refusal::Forbidden)
        }
    }

    /// Step 2 (revision 21, section 3.5): every name a command grants to is
    /// a configured name. A name acts in one namespace, as `service:x` and
    /// as `provider:x` alike, so a configured service or provider is one.
    fn names_configured(&self, cmd: &Command) -> bool {
        let configured =
            |n: &ProviderName| self.cfg.services.contains_key(n) || self.cfg.providers.contains(n);
        match cmd {
            Command::SessionOpen { serves, .. } => serves.iter().all(|e| configured(&e.name)),
            Command::Serve { name, .. }
            | Command::GrantAll { name, .. }
            | Command::RevokeAll { name } => configured(name),
            _ => true,
        }
    }

    /// Revision 21 (section 3.5, "A time-boxed grant across all sessions"):
    /// `service.grant_all`, decided after duplicate and mismatch handling
    /// (steps 4 and 5), so an identical retry of an admitted grant gets its
    /// original receipt even after its expiry. Step 7: an expiry at or
    /// before the time the command is decided is `invalid`. Step 9: one
    /// further ahead than the configured maximum is `limit`; and the start,
    /// its receipt and its one end must be paid for now (`capacity`). A live
    /// grant for the name is replaced in the same step, ended `replaced`
    /// with the end it already paid for.
    fn grant_all(
        &mut self,
        name: &ProviderName,
        grant: crate::serve::GrantAll,
        receipt: Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        if grant.expires_at <= now {
            return Err(Refusal::Invalid);
        }
        if grant.expires_at - now > self.cfg.max_grant_all_ms {
            return Err(Refusal::Limit);
        }
        let mut records = vec![receipt];
        if self.state.grant_all.contains_key(name) {
            records.push(Record::GrantAllEnded {
                name: name.clone(),
                cause: crate::record::GrantAllEndCause::Replaced,
            });
        }
        records.push(Record::GrantAllStarted {
            name: name.clone(),
            deliver: grant.deliver,
            restart: grant.restart,
            expires_at: grant.expires_at,
        });
        let answer = receipt_of(&records);
        self.commit(records, now)?;
        Ok(Answer::Admitted(answer))
    }

    /// Revision 21 (section 3.5): `service.revoke_all` ends a name's live
    /// all-sessions grant (`revoked`); its receipt is paid now, the end by
    /// the grant. With no live grant it is `no_effect`. Nothing in flight is
    /// cancelled: only later commands lose the power.
    fn revoke_all(
        &mut self,
        name: &ProviderName,
        receipt: Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        if !self.state.grant_all.contains_key(name) {
            return Ok(Answer::NoEffect);
        }
        let records = vec![
            receipt,
            Record::GrantAllEnded {
                name: name.clone(),
                cause: crate::record::GrantAllEndCause::Revoked,
            },
        ];
        let answer = receipt_of(&records);
        self.commit(records, now)?;
        Ok(Answer::Admitted(answer))
    }

    /// Revision 21 (section 3.5; rule `CLOCK-first`, section 3.9): every
    /// all-sessions grant whose expiry is due by `now` is recorded ended
    /// `expired`, in expiry order, before any step for a session and before
    /// any installation command is judged. Each end was paid for when its
    /// grant was admitted.
    pub(super) fn expire_grants_all(&mut self, now: u64) -> Result<(), Refusal> {
        let mut due: Vec<(u64, ProviderName)> = self
            .state
            .grant_all
            .iter()
            .filter(|(_, g)| g.expires_at <= now)
            .map(|(n, g)| (g.expires_at, n.clone()))
            .collect();
        due.sort();
        for (_, name) in due {
            self.commit(
                vec![Record::GrantAllEnded {
                    name,
                    cause: crate::record::GrantAllEndCause::Expired,
                }],
                now,
            )?;
        }
        Ok(())
    }

    /// Revision 21 (section 3.5, "The installation's configuration no
    /// longer names sessions"): revision 20's configured list is converted
    /// **once**, at the first start that finds it, into `session.served`
    /// records with `deliver` and `restart`, for each listed session that
    /// exists, is neither closed nor abandoned, and has no owner grant
    /// recorded for that name, so the list never overrides the owner. The
    /// conversion carries no read. Then `serve.list_converted` is recorded,
    /// and no later start converts anything: a session opened afterwards
    /// under an ID the list names gets nothing from it. A generation that
    /// began with a rotation converts nothing either: a rotation needs every
    /// session closed, so none of its sessions predates revision 21.
    ///
    /// A conversion that would take a session past the configured number
    /// of names (section 3.8), or that the free space cannot hold, is not
    /// written and is reported; the session is left without the grant. A
    /// list still configured after its conversion is reported at each start,
    /// so the operator drops it.
    fn convert_configured_serves(&mut self, now: u64) -> Result<(), Refusal> {
        let listed = self.cfg.services.values().any(|s| !s.is_empty());
        if !listed {
            return Ok(());
        }
        if self.state.serve_list_converted || self.state.rotated {
            self.diagnose(Diagnostic {
                stage: "serve_conversion",
                code: "list_not_read",
                session: None,
                detail: "the configured session list was converted at an earlier start, \
                         or this generation began with a rotation; drop it"
                    .to_owned(),
            });
            return Ok(());
        }
        let pending: Vec<(ProviderName, SessionId)> = self
            .cfg
            .services
            .iter()
            .flat_map(|(name, sessions)| sessions.iter().map(move |s| (name.clone(), *s)))
            .filter(|(name, sid)| {
                self.state
                    .sessions
                    .get(sid)
                    .is_some_and(|s| !s.state.is_final() && !s.served.contains_key(name))
            })
            .collect();
        for (name, session) in pending {
            // Section 3.8: the names one session's grants may hold.
            let full = self
                .state
                .sessions
                .get(&session)
                .is_some_and(|s| s.served.len() >= self.cfg.max_served_names);
            if full {
                self.diagnose(Diagnostic {
                    stage: "serve_conversion",
                    code: "not_converted",
                    session: Some(session),
                    detail: format!("{name}: {:?}", Refusal::Limit),
                });
                continue;
            }
            let served = Record::SessionServed {
                session,
                name: name.clone(),
                deliver: true,
                restart: true,
            };
            match self.commit(vec![served], now) {
                Ok(_) => {}
                Err(Refusal::StorageFailed) => return Err(Refusal::StorageFailed),
                Err(other) => self.diagnose(Diagnostic {
                    stage: "serve_conversion",
                    code: "not_converted",
                    session: Some(session),
                    detail: format!("{name}: {other:?}"),
                }),
            }
        }
        match self.commit(vec![Record::ServeListConverted {}], now) {
            Ok(_) => Ok(()),
            Err(Refusal::StorageFailed) => Err(Refusal::StorageFailed),
            // Not recorded: the next start converts again, and finds the
            // sessions converted now already granted.
            Err(other) => {
                self.diagnose(Diagnostic {
                    stage: "serve_conversion",
                    code: "marker_not_recorded",
                    session: None,
                    detail: format!("{other:?}"),
                });
                Ok(())
            }
        }
    }

    /// Row S1, with revision 20's open: a harness kind, an account and a
    /// model, and a budget that is always a number. A provider's open for an
    /// operation it serves is section 3.5's rules 3 and 5 (`OPEN-*`).
    fn open_session(
        &mut self,
        caller: &Caller,
        config: &crate::record::SessionConfig,
        opened_for: Option<OpId>,
        serves: &[crate::serve::ServeEntry],
        admitted: impl Fn(Admitted) -> Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        // Rule 3 (`OPEN-one-child`): a repeat of an open that already opened
        // its child, with the same configuration, is answered with the first
        // open's receipt, whatever its command ID, and nothing is written.
        // Interim, see r21 question: this is answered before step 7's state
        // codes, as a duplicate is (steps 4 and 5).
        if let Some(op) = opened_for
            && let Some(child) = self.state.children.get(&op)
        {
            // Only the provider the operation was dispatched to opened it, so
            // only that provider's repeat is the same open.
            let same_provider = matches!(
                (caller, self.state.sessions.get(&child.session).map(|c| &c.opener)),
                (Caller::Provider(name), Some(Opener::Provider { name: by, .. })) if name == by
            );
            return if same_provider && child.config == config.digest() {
                Ok(Answer::Duplicate(child.receipt.clone()))
            } else {
                Err(Refusal::NotApproved)
            };
        }
        // The provider's authority for this open comes first, as a service's
        // or a provider's reach does at step 3 (CEN-C65A3205285A): an open
        // that does not match an operation it serves is `not_approved` (the
        // code table's code, rule 3) before any other state is told. Interim,
        // see r21 question: the note decides `not_approved` at step 7 and
        // does not order it among step 7's codes.
        let opener = match (caller, opened_for) {
            (Caller::Provider(name), Some(op)) => {
                self.check_opened_for(name, op, config)?;
                Some((
                    op,
                    Opener::Provider {
                        name: name.clone(),
                        operation: op,
                    },
                ))
            }
            _ => None,
        };
        // Step 7, in the code table's order (rule `CMD-codes`).
        if self.state.self_test != Some((self.epoch, true)) {
            return Err(Refusal::SelfTest);
        }
        let Some(manifest) = self.cfg.manifests.get(&config.harness).cloned() else {
            return Err(Refusal::HarnessNotAdmitted);
        };
        self.check_account(&manifest, &config.account, &config.model, now)?;
        // Step 8, rule 5 (`OPEN-grant`): the opening operation's session must
        // still hold its grant.
        let opener = match opener {
            Some((op, opener)) => {
                self.check_parent_grant(op, now)?;
                opener
            }
            None => Opener::Owner,
        };
        // Step 9: the limits, budget, reservation, capacity, in that order.
        // Section 3.8 (revision 21): the names one session's grants may hold.
        if serves.len() > self.cfg.max_served_names {
            return Err(Refusal::Limit);
        }
        // Row S1: the session's budget and the daily cap have room (section
        // 4.3).
        if config.budget == 0 || !self.cap_has_room(now) {
            return Err(Refusal::Budget);
        }
        let session = self.state.next_session();
        let instance = InstanceNo(1);
        let backend = self.backend.kind().to_owned();
        let network = self.network_grant(&manifest, &opener);
        let opening = |launch: LaunchParams| Record::SessionOpening {
            session,
            instance,
            backend: backend.clone(),
            manifest: manifest.digest(),
            launch_digest: launch.digest(),
            launch,
            instructions: config.instructions,
            opener: Some(opener.clone()),
            config: Some(Box::new(config.clone())),
            launched: None,
            serves: serves.to_vec(),
            network: network.clone().map(Box::new),
        };
        let probe = vec![
            admitted(Admitted::Opened { session }),
            opening(Default::default()),
        ];
        // A record over its bound (a long command ID, a large overrides
        // list) does not fit the schema, and is refused before anything is
        // reserved: the opening is measured with the backend's launch
        // parameters at their largest, as row 1 measures a child's.
        let largest = opening(self.backend.largest_launch());
        if [&probe[0], &largest]
            .iter()
            .any(|r| r.encoded_len() > self.cfg.reserve.record_bound)
        {
            return Err(Refusal::Invalid);
        }
        let quarantined = self.state.quarantined();
        let launch = self
            .backend
            .reserve(session, instance, &quarantined)
            .map_err(|_| Refusal::Reservation)?;
        // The launch parameters are bounded by the record bound, which the
        // check adds. A refused open gives its reservation back.
        if !self.fits(&probe, self.cfg.reserve.record_bound) {
            self.backend.unreserve(&launch);
            return Err(Refusal::Capacity);
        }
        let records = vec![
            admitted(Admitted::Opened { session }),
            opening(launch.clone()),
        ];
        let receipt = receipt_of(&records);
        if let Err(r) = self.commit(records, now) {
            self.backend.unreserve(&launch);
            return Err(r);
        }
        self.launch(session, instance, &launch, now)?;
        Ok(Answer::Admitted(receipt))
    }

    /// Section 4.7: the network grant a session opened under `manifest` is
    /// given, already reduced by `GRANT-ruleset`. None without a network
    /// profile in the manifest, or a network in the configuration.
    ///
    /// Interim: an open cannot name repositories, so the approval that a
    /// provider's open answers never showed the owner any. Such a session
    /// is given none.
    fn network_grant(&self, manifest: &Manifest, opener: &Opener) -> Option<NetworkGrant> {
        if *opener != Opener::Owner || !manifest.network().contains(&NetworkProfile::Github) {
            return None;
        }
        self.cfg.network.as_ref()?.grant()
    }

    /// Section 3.5, rule 3: a provider's open names an operation of a tool
    /// marked "opens a session" (`OPEN-always-asks`), that the owner
    /// approved, that was dispatched to this provider and is still in flight,
    /// whose arguments are this open's configuration (`OPEN-config`), and
    /// that has opened no session yet (`OPEN-one-child`); anything else is
    /// `not_approved`. Rule 5 is [`check_parent_grant`](Self::check_parent_grant).
    fn check_opened_for(
        &self,
        provider: &ProviderName,
        op: OpId,
        config: &crate::record::SessionConfig,
    ) -> Result<(), Refusal> {
        let o = self.state.ops.get(&op).ok_or(Refusal::NotApproved)?;
        let opens = self
            .tool_spec(o.session, &o.tool)
            .is_some_and(|t| t.opens_session());
        let matches = opens
            && o.approved
            && o.state == OpState::Dispatching
            && o.provider.as_ref() == Some(provider)
            && crate::record::SessionConfig::digest_of_args(&o.args) == Some(config.digest())
            && !self.state.children.contains_key(&op);
        if !matches {
            return Err(Refusal::NotApproved);
        }
        Ok(())
    }

    /// Section 3.5, rule 5 (`OPEN-grant`, step 8): the session of the
    /// operation an open is for must still hold its grant.
    fn check_parent_grant(&self, op: OpId, now: u64) -> Result<(), Refusal> {
        let parent = self
            .state
            .ops
            .get(&op)
            .and_then(|o| self.state.sessions.get(&o.session))
            .ok_or(Refusal::NotApproved)?;
        if parent.revoked || parent.grant_expiry.is_some_and(|e| now >= e) {
            return Err(Refusal::Revoked);
        }
        Ok(())
    }

    /// The admitted manifest a session was launched under: the one for its
    /// harness kind whose digest its `session.opening` recorded. A session
    /// whose manifest is no longer admitted has none, and so no tools and no
    /// capabilities.
    pub(crate) fn manifest_of(&self, sid: SessionId) -> Option<&Manifest> {
        let s = self.state.sessions.get(&sid)?;
        self.cfg
            .manifests
            .get(&s.harness)
            .filter(|m| m.digest() == s.manifest)
    }

    /// How long an approval of a session's call to `tool` lasts (row 9):
    /// the configured policy value for that tool, or the default, capped at
    /// the hold its manifest's admission showed to work (sections 3.8 and
    /// 4.6). An operation reaches an approval only through its manifest's
    /// tool table, so a session with no admitted manifest has none to time;
    /// if one did, it would expire at once.
    pub(crate) fn approval_expiry_ms(&self, sid: SessionId, tool: &ToolName) -> u64 {
        self.manifest_of(sid)
            .map_or(0, |m| self.manifest_approval_expiry_ms(m, Some(tool)))
    }

    /// How long an approval lasts under `manifest`: the configured value
    /// for `tool` if it has one, else the default, capped at the manifest's
    /// admitted hold (sections 3.8 and 4.6). Row 9 and the manifests read
    /// both use it, so the owner is shown the expiry the kernel enforces.
    pub(crate) fn manifest_approval_expiry_ms(
        &self,
        manifest: &Manifest,
        tool: Option<&ToolName>,
    ) -> u64 {
        tool.and_then(|t| self.cfg.approval_expiry_by_tool.get(t))
            .copied()
            .unwrap_or(self.cfg.approval_expiry_ms)
            .min(manifest.approval_hold_ms())
    }

    /// A tool's entry in a session's manifest (row 1a: none is
    /// `unknown_tool`).
    pub(crate) fn tool_spec(
        &self,
        sid: SessionId,
        tool: &ToolName,
    ) -> Option<crate::policy::ToolSpec> {
        self.manifest_of(sid)?.tools().get(tool).cloned()
    }

    /// Step 2 for a grant's overrides (section 3.11, `POL-override`): named
    /// Mitzo tools of the manifest's table, never native and never marked
    /// "always asks". An open's manifest is the one its harness kind
    /// selects; when there is none, step 7 refuses it.
    fn overrides_fit(&self, cmd: &Command) -> bool {
        match cmd {
            Command::SessionOpen { config, .. } => self
                .cfg
                .manifests
                .get(&config.harness)
                .is_none_or(|m| crate::policy::overrides_valid(m.tools(), &config.overrides)),
            Command::SetOverrides { session, tools, .. } => match self.manifest_of(*session) {
                Some(m) => crate::policy::overrides_valid(m.tools(), tools),
                None => tools.is_empty(),
            },
            _ => true,
        }
    }

    /// Revision 20, "What an open names": the account must be enrolled and
    /// unexpired, of a kind the manifest allows, and the model on that
    /// kind's list. Revision 21 (R6): checked against the kernel's view of
    /// the custodian's `account.status`; the launch's issue is the
    /// authority. A `refused` account passes: no code names it, and the
    /// relay's upstream refusal reports it (row B3). Revision 27: one whose
    /// file cannot be used is `account_missing`, and one that could not be
    /// read just now goes by what was known before.
    fn check_account(
        &self,
        manifest: &Manifest,
        account: &str,
        model: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(a) = self.accounts.get(account).filter(|a| a.is_held()) else {
            return Err(Refusal::AccountMissing);
        };
        if a.expired_at(now) {
            return Err(Refusal::AccountExpired);
        }
        let Some(models) = manifest.accounts().get(&a.kind) else {
            return Err(Refusal::AccountKindNotAllowed);
        };
        if !models.contains(model) {
            return Err(Refusal::ModelNotAllowed);
        }
        Ok(())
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
            // Revision 21 (section 3.5, "The owner's grants"): decided by the
            // session's state alone, recorded in every state but final, and
            // paid from free space like a change of mode. Only a command that
            // sets exactly the values already recorded is `no_effect`; setting
            // false where the power was unset is a change.
            Command::Serve {
                name,
                deliver,
                restart,
                ..
            } => match &s.state {
                St::Closed | St::Abandoned => Plan::Refuse(Refusal::Closed),
                _ if s.served.get(name).is_some_and(|g| g.is(*deliver, *restart)) => Plan::NoEffect,
                // Section 3.8: a name new to the session's grants must fit.
                _ if !s.served.contains_key(name)
                    && s.served.len() >= self.cfg.max_served_names =>
                {
                    Plan::Refuse(Refusal::Limit)
                }
                _ => with(
                    vec![Record::SessionServed {
                        session: sid,
                        name: name.clone(),
                        deliver: *deliver,
                        restart: *restart,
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
                // Row S3, with row T7 for a waiting turn (row S8).
                St::Opening => Plan::Control,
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
                match &s.state {
                    // Revision 20 (kernel core Q14): the grant ended with the
                    // session, so a revocation of a closed or abandoned
                    // session has no effect and writes nothing.
                    _ if s.revoked || s.state.is_final() => Plan::NoEffect,
                    St::Opening | St::Open => Plan::Control,
                    _ => with(vec![revoked], Then::Nothing),
                }
            }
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
                    vec![Record::SessionAbandoned {
                        session: sid,
                        marker_dir: s.launch.marker_dir.clone(),
                    }],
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

    /// Row S3: a launch step failed.
    pub fn launch_failed(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        now: u64,
    ) -> Result<(), Refusal> {
        self.live()?;
        self.clock(now)?;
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

    /// R6 and section 4.3: refresh the kernel's view of one label from the
    /// custodian's `account.status`. Called at each kernel start for every
    /// configured label and every label a session that is neither closed
    /// nor abandoned runs under or has pending, by the host when the owner
    /// enrols or removes an account at the Mac or adds an API key from a
    /// client, and before each accounts read (the last two from revision
    /// 24). Writes nothing. Returns whether the custodian answered: that a
    /// file cannot be used is an answer (revision 27), and is reported when
    /// it is new.
    ///
    /// A custodian that cannot be asked, or cannot read the file just now,
    /// leaves the label's earlier entry, if any, and is reported as a
    /// diagnostic: it is never taken for "not enrolled". A label with no
    /// entry is refused `account_missing` at the open, and the diagnostic
    /// says why.
    pub fn account_changed(&mut self, label: &str) -> bool {
        match self.custodian.status(label) {
            Ok(status) => {
                self.unread.remove(label);
                let state = status.state;
                let before = self.accounts.insert(label.to_owned(), status);
                if let AccountState::Unusable(reason) = state
                    && before.is_none_or(|a| a.state != state)
                {
                    self.diagnose(Diagnostic {
                        stage: "account_status",
                        code: "account_unusable",
                        session: None,
                        detail: bounded(&format!("{label}: {}", reason.as_str())),
                    });
                }
                true
            }
            Err(e) => {
                self.unread.insert(label.to_owned());
                self.custodian_unavailable(&format!("{label}: {}", e.0));
                false
            }
        }
    }

    /// Refreshes the view of every label the kernel knows of and every one
    /// the custodian holds. Returns whether the custodian answered each
    /// time.
    pub(in crate::kernel) fn refresh_accounts(&mut self) -> bool {
        let (mut labels, mut all) = match self.custodian.labels() {
            Ok(l) => (l, true),
            Err(e) => {
                self.custodian_unavailable(&format!("the list of accounts: {}", e.0));
                (BTreeSet::new(), false)
            }
        };
        labels.extend(self.accounts.keys().cloned());
        labels.extend(self.unread.iter().cloned());
        for label in labels {
            all &= self.account_changed(&label);
        }
        all
    }

    fn custodian_unavailable(&mut self, detail: &str) {
        self.diagnose(Diagnostic {
            stage: "account_status",
            code: "custodian_unavailable",
            session: None,
            detail: bounded(detail),
        });
    }

    /// The kernel's view of the custodian, by label (section 4.3; the
    /// accounts read of section 3.12 is built from it). Never a secret.
    pub fn accounts(&self) -> &BTreeMap<String, Account> {
        &self.accounts
    }

    /// Rows S1 and S8, after `session.opening` is durable (revision 21,
    /// section 4.3, "The launch is the authority, not the view"): ask the
    /// custodian for one block for each profile the relay serves, make
    /// `relay.credential_issued` durable for each, and only then hand the
    /// blocks to the backend for the relay's enrolment frame.
    ///
    /// - An issue that fails, or a block that does not fit the launch, fails
    ///   the launch at row S3 with the stop cause `credential_unavailable`,
    ///   and nothing reaches the relay: the backend's `launch` is not
    ///   called.
    /// - If the record cannot be written the block is not passed, and the
    ///   kernel goes fail-stop (section 3.10) through the one write path.
    pub(in crate::kernel) fn launch(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(s) = self.current(session, instance) else {
            return Ok(());
        };
        let label = s.account.clone();
        let model = s.model.clone();
        let write_roots = s.write_roots.clone();
        let instructions = s.instructions;
        let manifest = self.cfg.manifests.get(&s.harness).cloned();
        let view_kind = self.accounts.get(&label).map(|a| a.kind.clone());
        // Section 4.7: the grant `session.opening` recorded, if the manifest
        // this launch runs under still names the profile.
        let network = s.network.clone().filter(|_| {
            manifest
                .as_ref()
                .is_some_and(|m| m.network().contains(&NetworkProfile::Github))
        });
        // One block for each profile the relay serves: the model account,
        // and the grant's tokens.
        let mut requests = vec![IssueRequest {
            label,
            profile: CredentialProfile::Model,
            session,
            instance,
            scope: None,
        }];
        if let Some(grant) = network {
            requests.push(IssueRequest {
                label: grant.label.clone(),
                profile: CredentialProfile::Github,
                session,
                instance,
                scope: Some(grant),
            });
        }
        let mut blocks = Vec::with_capacity(requests.len());
        for request in &requests {
            let issued = self.custodian.issue(request);
            let failure = issue_failure(&issued, request.profile, now).or_else(|| match &issued {
                // A model block must be of the kind step 7 accepted from
                // the view, and the session's model on the manifest's list
                // for that kind: the pairing step 7 would otherwise refuse.
                Ok(b)
                    if request.profile == CredentialProfile::Model
                        && (view_kind.as_deref() != Some(b.kind.as_str())
                            || !manifest
                                .as_ref()
                                .and_then(|m| m.accounts().get(&b.kind))
                                .is_some_and(|models| models.contains(&model))) =>
                {
                    Some(("block_mismatch", "kind or model not as admitted".to_owned()))
                }
                _ => None,
            });
            if let Some((code, detail)) = failure {
                self.diagnose(Diagnostic {
                    stage: "credential_issue",
                    code,
                    session: Some(session),
                    detail,
                });
                // Row S3: the launch fails; nothing reached the relay.
                return self.stop(session, StopCause::CredentialUnavailable, now);
            }
            if let Ok(b) = issued {
                blocks.push(b);
            }
        }
        let records = requests
            .iter()
            .zip(&blocks)
            .map(|(r, b)| Record::CredentialIssued {
                session,
                instance,
                label: r.label.clone(),
                credential_kind: b.kind.clone(),
                profile: b.profile,
                expiry: b.expiry,
                reenrolment: false,
                credential: b.credential,
            })
            .collect();
        // Durable before the block is passed: a failed write is fail-stop
        // (the one write path), and the blocks are dropped here unpassed.
        match self.commit(records, now) {
            Ok(_) => {
                self.backend.launch(
                    session,
                    instance,
                    params,
                    &blocks,
                    &write_roots,
                    instructions,
                );
                Ok(())
            }
            Err(Refusal::StorageFailed) => Err(Refusal::StorageFailed),
            // The launch's allowance pays for these records, so only a block
            // whose record is over its bound lands here: it is not passed,
            // and the launch fails as for an issue that failed.
            Err(other) => {
                self.diagnose(Diagnostic {
                    stage: "credential_issue",
                    code: "not_recorded",
                    session: Some(session),
                    detail: format!("{other:?}"),
                });
                self.stop(session, StopCause::CredentialUnavailable, now)
            }
        }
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
        self.clock(now)?;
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
            ContainOutcome::Rebooted => self.unavailable(
                session,
                UnavailableReason::NotQuiesced,
                "restart evidence outside recovery",
                now,
            ),
            ContainOutcome::Unavailable(why) => {
                self.unavailable(session, UnavailableReason::NotQuiesced, &why, now)
            }
            ContainOutcome::MembershipUnknown(why) => {
                self.unavailable(session, UnavailableReason::MembershipUnknown, &why, now)
            }
        }
    }

    /// Apply every deadline and expiry that is due by `now` (rule
    /// `CLOCK-first`). Every input applies this first; a driver also calls
    /// it on a timer.
    pub fn tick(&mut self, now: u64) -> Result<(), Refusal> {
        self.live()?;
        self.clock(now)
    }

    fn stop(&mut self, session: SessionId, cause: StopCause, now: u64) -> Result<(), Refusal> {
        self.stop_session(session, cause, Vec::new(), now)
    }

    fn unavailable(
        &mut self,
        session: SessionId,
        reason: UnavailableReason,
        why: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        // Section 3.12 (revision 20): the reason is from the closed list;
        // the backend's own text is a diagnostic, never recorded.
        self.diagnose(Diagnostic {
            stage: "containment",
            code: "unavailable",
            session: Some(session),
            detail: bounded(why),
        });
        // Row S6: the clean-up is not done and the reservation stays.
        let marker_dir = self
            .state
            .sessions
            .get(&session)
            .and_then(|s| s.launch.marker_dir.clone());
        self.commit(
            vec![Record::SessionUnavailable {
                session,
                reason,
                marker_dir,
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
        self.last_now = self.last_now.max(now);
        let step = Step {
            owner: self.cfg.owner.clone(),
            epoch: self.epoch,
            at: now,
            command: self.command_id.clone(),
            records,
        };
        match self.log.commit(&step, funding) {
            Ok(pos) => {
                self.state.apply_step(&self.cfg.reserve, pos, &step);
                self.observer.durable(pos, &step);
                self.forget_finished(&step);
                self.prune_launches();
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
            command: self.command_id.clone(),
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

/// Step R0 (revision 20), when the log cannot be trusted: write nothing,
/// not even an epoch. Run the start-up self-test, which needs no log; if it
/// passes, end the processes of every marker pair under the marker root, by
/// membership, and leave the markers. If it fails, end nothing: a membership
/// check that has not been shown to work is never used to kill.
fn untrusted_exit(backend: &mut dyn Backend) {
    if backend.self_test(&[]).passed {
        backend.kill_all();
    }
}

/// What [`grant_room`] leaves in `session.opening` for what each open
/// chooses freely, in bytes: its account's label, its overrides and its
/// write roots. None of them has a limit of its own, so an open that names
/// more than this may pass the record's bound, and is refused `invalid`.
pub const OPEN_CHOICES_ROOM: u64 = 512;

/// The largest encoded network grant, in bytes, that leaves room in
/// `session.opening` for the rest of an owner's open: the launch parameters
/// at their largest, the longest names the configuration has for a harness,
/// a model and as many `serves` entries as an open may have, and
/// [`OPEN_CHOICES_ROOM`]. `session.opening` stays a control record (section
/// 3.10).
fn grant_room(cfg: &Config, backend: &dyn Backend) -> u64 {
    fn longest<'a>(names: impl Iterator<Item = &'a String>) -> String {
        names.max_by_key(|n| n.len()).cloned().unwrap_or_default()
    }
    let manifests = || {
        cfg.manifests
            .iter()
            .filter(|(_, m)| m.network().contains(&NetworkProfile::Github))
    };
    let names: BTreeSet<&ProviderName> = cfg.services.keys().chain(&cfg.providers).collect();
    let mut serves: Vec<ServeEntry> = names
        .into_iter()
        .map(|name| ServeEntry {
            name: name.clone(),
            deliver: false,
            restart: false,
        })
        .collect();
    serves.sort_by_key(|e| std::cmp::Reverse(e.name.0.len()));
    serves.truncate(cfg.max_served_names);
    let launch = backend.largest_launch();
    let none = NetworkGrant {
        label: String::new(),
        app: AppId(0),
        installation: InstallationId(0),
        repositories: Vec::new(),
    };
    let without = none.encoded_len();
    let opening = Record::SessionOpening {
        session: SessionId(u64::MAX),
        instance: InstanceNo(1),
        backend: backend.kind().to_owned(),
        manifest: Digest::of(b""),
        launch_digest: launch.digest(),
        launch,
        instructions: Digest::of(b""),
        opener: Some(Opener::Owner),
        config: Some(Box::new(SessionConfig {
            harness: longest(manifests().map(|(harness, _)| harness)),
            account: String::new(),
            model: longest(manifests().flat_map(|(_, m)| m.accounts().values().flatten())),
            instructions: Digest::of(b""),
            mode: Mode::Agent,
            overrides: BTreeSet::new(),
            budget: u64::MAX,
            grant_expiry: Some(u64::MAX),
            write_roots: BTreeSet::new(),
        })),
        launched: None,
        serves,
        network: Some(Box::new(none)),
    };
    (cfg.reserve.record_bound + without)
        .saturating_sub(opening.encoded_len())
        .saturating_sub(OPEN_CHOICES_ROOM)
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

/// Why what the custodian answered for `profile` is not passed on, if it is
/// not: a diagnostic's code and detail. A launch and a renewal both read the
/// answer with it.
fn issue_failure(
    issued: &Result<CredentialBlock, IssueError>,
    profile: CredentialProfile,
    now: u64,
) -> Option<(&'static str, String)> {
    match issued {
        Err(IssueError::Refused(reason)) => {
            Some(("refused", format!("custodian refused: {reason:?}")))
        }
        Err(IssueError::Unavailable(why)) => Some(("unavailable", bounded(why))),
        // The custodian checks this itself; a block that does not fit is not
        // passed on, whoever is wrong.
        Ok(b) if b.profile != profile => {
            Some(("block_mismatch", "block for another profile".to_owned()))
        }
        // A GitHub block holds installation tokens, which always expire
        // (section 4.3).
        Ok(b)
            if profile == CredentialProfile::Github
                && (b.kind != GITHUB_APP_TOKEN || b.expiry.is_none()) =>
        {
            Some((
                "block_mismatch",
                "not an installation token with an expiry".to_owned(),
            ))
        }
        Ok(b) if b.expiry.is_some_and(|e| e <= now) => {
            Some(("block_expired", "issued an expired block".to_owned()))
        }
        Ok(_) => None,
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
