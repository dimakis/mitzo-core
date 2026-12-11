//! The kernel's state: a pure projection of the log.
//!
//! [`State::apply`] is the only code that changes state, and it reads nothing
//! but records. A row decides, writes its step, and then applies the step's
//! records; a restart replays the same records through the same function. So
//! recovery follows the valid records that survived and nothing else
//! (section 3.3).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ids::{
    CommandId, Epoch, InstanceNo, OwnerId, PolicyRevision, Position, SessionId, SessionRevision,
    ToolName,
};
use crate::record::{
    Digest, LaunchParams, Mode, Opener, Receipt, Record, Scope, Step, UnavailableReason,
};
use crate::reserve::{Ledger, ReserveConfig};

/// A session's state (section 3.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    /// An instance is being launched.
    Opening,
    /// The current instance is running and attached.
    Open,
    /// The gate is closed and containment is running.
    Stopping,
    /// No process is left. It can reopen or close.
    Quiesced,
    /// Containment could not show quiescence.
    Unavailable(UnavailableReason),
    /// Final, after quiesced.
    Closed,
    /// Final. Its processes may still be running.
    Abandoned,
}

impl SessionState {
    /// `closed` or `abandoned`.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Closed | Self::Abandoned)
    }
}

/// One session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Its ID.
    pub id: SessionId,
    /// Its state.
    pub state: SessionState,
    /// Section 2: moved by its state, its instance and its turns.
    pub revision: SessionRevision,
    /// Section 2: moved by mode, grant and override changes.
    pub policy: PolicyRevision,
    /// The mode in force.
    pub mode: Mode,
    /// The grant's named-tool overrides.
    pub overrides: BTreeSet<ToolName>,
    /// Whether the grant is revoked (by the owner or by its expiry).
    pub revoked: bool,
    /// The grant's own expiry.
    pub grant_expiry: Option<u64>,
    /// The session's request budget.
    pub budget: Option<u64>,
    /// The current instance.
    pub instance: InstanceNo,
    /// The current launch's parameters.
    pub launch: LaunchParams,
    /// Whether the current launch's clean-up is recorded.
    pub cleaned: bool,
    /// A close was requested and has not yet closed the session.
    pub close_requested: bool,
    /// A restart was requested and the session has not yet quiesced.
    pub restart_requested: bool,
    /// Containment retries so far (row S7; limited by section 3.8).
    pub retries: u64,
    /// When the current launch's `session.opening` was written (row S3's
    /// launch deadline runs from it).
    pub opening_at: u64,
    /// Who opened it.
    pub opener: Opener,
    /// The backend that runs it.
    pub backend: String,
    /// The launch manifest's digest.
    pub manifest: Digest,
    /// The session instructions' digest.
    pub instructions: Digest,
}

impl Session {
    fn set_state(&mut self, state: SessionState) {
        if self.state != state {
            self.state = state;
            self.revision.0 += 1;
        }
    }
}

/// The installation's state.
#[derive(Debug, Clone)]
pub struct State {
    /// The one owner.
    pub owner: OwnerId,
    /// The highest epoch in the log.
    pub max_epoch: Epoch,
    /// The self-test result, by the epoch that ran it.
    pub self_test: Option<(Epoch, bool)>,
    /// Every session.
    pub sessions: BTreeMap<SessionId, Session>,
    /// Section 3.6: admitted command IDs, never deleted.
    pub dedup: HashMap<(Scope, CommandId), (Digest, Receipt)>,
    /// The installation's daily cap (row B5).
    pub daily_cap: Option<u64>,
    /// The reserve's allowances.
    pub ledger: Ledger,
}

impl State {
    /// An empty installation.
    pub fn new(owner: OwnerId) -> Self {
        Self {
            owner,
            max_epoch: Epoch(0),
            self_test: None,
            sessions: BTreeMap::new(),
            dedup: HashMap::new(),
            daily_cap: None,
            ledger: Ledger::default(),
        }
    }

    /// Sessions that are neither closed nor abandoned.
    pub fn live_sessions(&self) -> u64 {
        self.sessions
            .values()
            .filter(|s| !s.state.is_final())
            .count() as u64
    }

    /// The next session ID.
    pub fn next_session(&self) -> SessionId {
        SessionId(self.sessions.keys().next_back().map_or(1, |s| s.0 + 1))
    }

    /// Reservations no launch may be given (section 3.5): every launch not
    /// recorded quiesced, and every abandoned session's.
    pub fn quarantined(&self) -> Vec<String> {
        self.sessions
            .values()
            .filter(|s| match s.state {
                SessionState::Quiesced | SessionState::Closed => false,
                SessionState::Abandoned => !s.cleaned,
                _ => true,
            })
            .filter_map(|s| s.launch.reservation.clone())
            .collect()
    }

    /// Apply a durable step.
    pub fn apply_step(&mut self, cfg: &ReserveConfig, position: Position, step: &Step) {
        for r in &step.records {
            self.apply(cfg, position, step.epoch, step.at, r);
        }
    }

    /// Apply one record.
    fn apply(
        &mut self,
        cfg: &ReserveConfig,
        _position: Position,
        epoch: Epoch,
        at: u64,
        record: &Record,
    ) {
        let instance = record
            .session()
            .and_then(|s| self.sessions.get(&s))
            .map(|s| s.instance);
        use Record::*;
        match record {
            KernelStarted { epoch } => {
                self.max_epoch = self.max_epoch.max(*epoch);
            }
            SelfTest { passed, .. } => {
                self.self_test = Some((epoch, *passed));
            }
            CommandAdmitted {
                scope,
                digest,
                receipt,
                ..
            } => {
                self.dedup.insert(
                    (*scope, receipt.command.clone()),
                    (*digest, receipt.clone()),
                );
            }
            SessionOpening {
                session,
                instance,
                backend,
                manifest,
                launch,
                instructions,
                opener,
                config,
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    // Row S8: a new instance of an existing session.
                    s.instance = *instance;
                    s.opening_at = at;
                    s.launch = launch.clone();
                    s.cleaned = false;
                    s.restart_requested = false;
                    s.backend = backend.clone();
                    s.manifest = *manifest;
                    s.instructions = *instructions;
                    // Quiesced to opening: one revision for the state and
                    // the instance together.
                    s.set_state(SessionState::Opening);
                } else if let Some(cfg) = config {
                    // Row S1.
                    self.sessions.insert(
                        *session,
                        Session {
                            id: *session,
                            state: SessionState::Opening,
                            revision: SessionRevision(1),
                            policy: PolicyRevision(1),
                            mode: cfg.mode,
                            overrides: cfg.overrides.clone(),
                            revoked: false,
                            grant_expiry: cfg.grant_expiry,
                            budget: cfg.budget,
                            instance: *instance,
                            launch: launch.clone(),
                            cleaned: false,
                            close_requested: false,
                            restart_requested: false,
                            retries: 0,
                            opening_at: at,
                            opener: opener.clone().unwrap_or(Opener::Owner),
                            backend: backend.clone(),
                            manifest: *manifest,
                            instructions: *instructions,
                        },
                    );
                }
            }
            SessionOpen { session, .. } => self.set(*session, SessionState::Open),
            SessionStopping { session, cause } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    if *cause == crate::record::StopCause::Retry {
                        s.retries += 1;
                    }
                    s.set_state(SessionState::Stopping);
                }
            }
            SessionQuiesced { session, .. } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.restart_requested = false;
                    s.set_state(SessionState::Quiesced);
                }
            }
            SessionUnavailable { session, reason } => {
                self.set(*session, SessionState::Unavailable(reason.clone()))
            }
            SessionCleanup { session, instance } => {
                if let Some(s) = self.sessions.get_mut(session)
                    && s.instance == *instance
                {
                    s.cleaned = true;
                }
            }
            SessionClosed { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.close_requested = false;
                    s.set_state(SessionState::Closed);
                }
            }
            SessionAbandoned { session } => self.set(*session, SessionState::Abandoned),
            CloseRequested { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.close_requested = true;
                }
            }
            RestartRequested { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.restart_requested = true;
                }
            }
            ModeChanged {
                session,
                mode,
                policy,
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.mode = *mode;
                    s.policy = *policy;
                }
            }
            OverridesChanged {
                session,
                tools,
                policy,
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.overrides = tools.clone();
                    s.policy = *policy;
                }
            }
            GrantRevoked {
                session, policy, ..
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.revoked = true;
                    s.policy = *policy;
                }
            }
            BudgetCap { value, .. } => self.daily_cap = *value,
            BudgetSession { session, value, .. } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.budget = *value;
                }
            }
        }
        // The instance before this record: a launch's own records name theirs.
        self.ledger.account(cfg, record, instance);
    }

    fn set(&mut self, session: SessionId, state: SessionState) {
        if let Some(s) = self.sessions.get_mut(&session) {
            s.set_state(state);
        }
    }
}
