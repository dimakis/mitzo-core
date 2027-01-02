//! The kernel's state: a pure projection of the log.
//!
//! [`State::apply_step`] is the only code that changes state, and it reads nothing
//! but records. A row decides, writes its step, and then applies the step's
//! records; a restart replays the same records through the same function. So
//! recovery follows the valid records that survived and nothing else
//! (section 3.3).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mitzo_relay_control::write::WriteClass;

use crate::ids::{
    CommandId, Epoch, InstanceNo, OwnerId, PolicyRevision, Position, ProviderName, SessionId,
    SessionRevision, ToolName, TurnId,
};
use crate::network::{NetworkGrant, RepositoryId};
use crate::op::{ApprovalId, OpId, OpKind, OpState, Origin, SteerState, TurnState};
use crate::record::{
    CallerId, Digest, LaunchParams, LaunchStart, Mode, Opener, PendingLaunch, PendingSeed, Receipt,
    Record, RefusalScope, Scope, Step, UnavailableReason, UpstreamReason,
};
use crate::reserve::{Ledger, ReserveConfig};
use crate::serve::Served;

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
    /// The grant's write roots (sections 3.11 and 4.6).
    pub write_roots: BTreeSet<String>,
    /// Section 5: the newest release of the recovery hold, as the position
    /// it covers up to. A release never covers less than an earlier one.
    pub released_up_to: Option<Position>,
    /// The session's request budget. Revision 20: always a number.
    pub budget: u64,
    /// Row B1 and step R1: the session's last written count.
    pub count_written: u64,
    /// The harness kind its open named (revision 20).
    pub harness: String,
    /// The account its newest instance runs under (revision 20).
    pub account: String,
    /// The model its open named (revision 20).
    pub model: String,
    /// Rule `START-kind`: the pending launch configuration, patched by
    /// commands and emptied by every `session.opening`.
    pub pending: PendingLaunch,
    /// Row S8: what the newest launch was given.
    pub launch_start: Option<LaunchStart>,
    /// Seed texts, by digest, as their `content.seed` records stored them.
    pub seeds: BTreeMap<Digest, String>,
    /// What each seed's `content.seed` record was charged (section 3.10),
    /// counted against the first turn's content limit.
    pub seed_charges: BTreeMap<Digest, u64>,
    /// Section 2, "Turn ID": every input identifier the session has
    /// recorded, so a draw is never used twice, across restarts.
    pub used_ids: BTreeSet<TurnId>,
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
    /// The turn that is running or cancelling, if any.
    pub turn: Option<TurnId>,
    /// Row 23: milliseconds during which an operation of the session was
    /// awaiting approval, before `pause_since`.
    pub pause_accum: u64,
    /// Row 23: since when an operation has been awaiting approval.
    pub pause_since: Option<u64>,
    /// Revision 21 (section 3.5, "The owner's grants"): the owner's recorded
    /// grants, by name, three-valued for each power. A name with no owner
    /// grant recorded is absent.
    pub served: BTreeMap<ProviderName, Served>,
    /// The network grant its first `session.opening` recorded (section 4.7):
    /// the same for every launch. None means no network.
    pub network: Option<NetworkGrant>,
    /// Section 4.7.4: when the GitHub credential of the current launch
    /// expires, as the kernel last issued it. None if the launch was given
    /// none.
    pub github_expiry: Option<u64>,
    /// How many times the current launch's GitHub tokens were renewed.
    pub reenrolments: u64,
}

impl Session {
    /// The write roots policy compares edits with (sections 3.11 and 4): the
    /// grant's, and the current launch's own working directory, which the
    /// session's sandbox lets it write in every mode. Nothing wider.
    pub fn write_roots_in_force(&self) -> BTreeSet<String> {
        let mut roots = self.write_roots.clone();
        if let Some(work) = self.launch.work_dir() {
            roots.insert(work.to_owned());
        }
        roots
    }

    /// Section 3.10: an abandoned session carried into a new generation.
    /// Only what the carried list holds is known; it is never opened again.
    fn carried(
        id: SessionId,
        instance: InstanceNo,
        launch: LaunchParams,
        revision: SessionRevision,
        policy: PolicyRevision,
    ) -> Self {
        Self {
            id,
            state: SessionState::Abandoned,
            revision,
            policy,
            mode: Mode::Ask,
            overrides: BTreeSet::new(),
            revoked: true,
            grant_expiry: None,
            write_roots: BTreeSet::new(),
            network: None,
            github_expiry: None,
            reenrolments: 0,
            released_up_to: None,
            budget: 0,
            count_written: 0,
            harness: String::new(),
            account: String::new(),
            model: String::new(),
            pending: PendingLaunch::default(),
            launch_start: None,
            seeds: BTreeMap::new(),
            seed_charges: BTreeMap::new(),
            used_ids: BTreeSet::new(),
            instance,
            launch,
            cleaned: false,
            close_requested: false,
            restart_requested: false,
            retries: 0,
            opening_at: 0,
            turn: None,
            pause_accum: 0,
            pause_since: None,
            opener: Opener::Owner,
            backend: String::new(),
            manifest: Digest([0; 32]),
            instructions: Digest([0; 32]),
            served: BTreeMap::new(),
        }
    }

    /// Row 23: the time the native deadline's clock has been paused, up to
    /// `now`.
    pub fn paused(&self, now: u64) -> u64 {
        self.pause_accum + self.pause_since.map_or(0, |s| now.saturating_sub(s))
    }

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
    /// Keyed by the caller as well: one caller's IDs never collide with
    /// another's.
    pub dedup: HashMap<(CallerId, Scope, CommandId), (Digest, Receipt)>,
    /// The installation's daily cap (row B5).
    pub daily_cap: Option<u64>,
    /// Row B4: the accounting day, in days since 1970-01-01; none until the
    /// first request is answered yes.
    pub day: Option<i64>,
    /// Row B1 and step R1: the day's last written count.
    pub day_written: u64,
    /// Section 3.10: the lowest session ID a rotation's carried records
    /// say is unused.
    pub session_floor: u64,
    /// Revision 21 (section 3.5): revision 20's configured session list has
    /// been converted (`serve.list_converted`).
    pub serve_list_converted: bool,
    /// This generation began with a rotation (`store.rotated`).
    pub rotated: bool,
    /// Rows B2 and B3: the refusals recorded, by session, scope and reason.
    pub refusals: BTreeSet<(SessionId, RefusalScope, RefusalKind)>,
    /// The reserve's allowances.
    pub ledger: Ledger,
    /// Every operation.
    pub ops: BTreeMap<OpId, Operation>,
    /// Every turn.
    pub turns: BTreeMap<TurnId, Turn>,
    /// Every steer.
    pub steers: BTreeMap<TurnId, Steer>,
    /// Proposal keys (section 2): session, harness instance and tool-call ID.
    pub proposals: HashMap<(SessionId, InstanceNo, String), OpId>,
    /// The keys of kind R (section 4.7.1): session, relay launch and the
    /// relay's request ID. Apart from `proposals`, so that no tool-call ID
    /// can be taken for a request's.
    pub writes: HashMap<(SessionId, InstanceNo, u64), OpId>,
    /// The next operation number.
    pub next_op: u64,
    /// The next approval number.
    pub next_approval: u64,
    /// Harness instances whose violation is recorded (section 3.7).
    pub instance_violations: BTreeSet<(SessionId, InstanceNo)>,
    /// Providers whose violation is recorded, by epoch (section 3.7).
    pub provider_violations: BTreeSet<(ProviderName, Epoch)>,
    /// Revision 21 (section 3.5): the live all-sessions grants, at most one
    /// for each name.
    pub grant_all: BTreeMap<ProviderName, crate::serve::GrantAll>,
    /// Section 3.5, rule 3: the session each operation opened, with the
    /// digest of its configuration and the first open's receipt, which a
    /// repeat of that open is answered with.
    pub children: BTreeMap<OpId, Child>,
    /// The position of the newest step applied: the cursor a current-state
    /// read is as of (section 3.12, revision 21).
    pub head: Option<Position>,
    /// Row 23: how many of each session's operations are awaiting approval.
    /// A session with none has no entry. Kept by [`State::apply`], because a
    /// replay that counted them in `ops` for every record would take time
    /// with the square of the log.
    awaiting: BTreeMap<SessionId, usize>,
}

/// A session opened for an operation (section 3.5, rule 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    /// The session it opened.
    pub session: SessionId,
    /// The digest of its configuration.
    pub config: Digest,
    /// The first open's receipt.
    pub receipt: Receipt,
}

/// Rows B2 and B3: what a refusal record was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RefusalKind {
    /// `budget.refused`, by its reason's code.
    Budget(BudgetReason),
    /// `relay.upstream_refused`.
    Upstream(UpstreamReason),
}

/// Row B2's reasons, ordered so they can key a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BudgetReason {
    /// `session_budget`.
    SessionBudget,
    /// `daily_cap`.
    DailyCap,
    /// `gate_closed`.
    GateClosed,
    /// `capacity`.
    Capacity,
}

impl From<mitzo_relay_control::NoReason> for BudgetReason {
    fn from(r: mitzo_relay_control::NoReason) -> Self {
        use mitzo_relay_control::NoReason as N;
        match r {
            N::SessionBudget => Self::SessionBudget,
            N::DailyCap => Self::DailyCap,
            N::GateClosed => Self::GateClosed,
            N::Capacity => Self::Capacity,
        }
    }
}

/// One operation (section 3.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    /// Its ID.
    pub id: OpId,
    /// Its session.
    pub session: SessionId,
    /// The instance that proposed it.
    pub instance: InstanceNo,
    /// The turn it belongs to. None for R, which belongs to its session:
    /// whatever acts on a turn's operations then cannot reach a write. The
    /// turn that was running is in [`HeldWrite::turn`].
    pub turn: Option<TurnId>,
    /// K, N or R.
    pub kind: OpKind,
    /// The tool. R: its class.
    pub tool: ToolName,
    /// The tool-call ID.
    pub tool_call: String,
    /// The canonical arguments, until it is finished; null after that.
    pub args: serde_json::Value,
    /// The canonical operation's digest.
    pub digest: Digest,
    /// The policy revision of its decision.
    pub policy: PolicyRevision,
    /// Its state.
    pub state: OpState,
    /// Its approval and expiry, while one is open or was given.
    pub approval: Option<(ApprovalId, u64)>,
    /// K: the provider it was dispatched to.
    pub provider: Option<ProviderName>,
    /// K: the provider deadline.
    pub deadline: Option<u64>,
    /// When it was dispatched.
    pub dispatched_at: Option<u64>,
    /// The session's paused time when it was dispatched (row 23).
    pub paused_at_dispatch: u64,
    /// The digest of its recorded result (row 20).
    pub result: Option<Digest>,
    /// Query answers recorded (row 28).
    pub queries: u64,
    /// Section 5: the position of the newest record that changed its state
    /// (a query answer does not). Its at-risk position is read from this
    /// and from its turn's end.
    pub changed_at: Position,
    /// Row 12: its result was returned on the open in-band call.
    pub returned: bool,
    /// Row 18: its result was a late reconciliation, never returned.
    pub reconciled: bool,
    /// Rows 12 and 18: its recorded failure says `not_applied`, on the
    /// provider's durable no-apply record. Section 5 (revision 21, R24):
    /// such an operation is never at risk. Rebuilt from the log like the
    /// rest of its state.
    pub not_applied: bool,
    /// Row 6: it was dispatched on the owner's approval.
    pub approved: bool,
    /// Rows 3 and 3a: the position its approval was raised at.
    pub approval_at: Option<Position>,
    /// Row 3a: the at-risk operations its approval showed.
    pub shown: Vec<OpId>,
    /// Row 3a: how many more were uncovered than shown.
    pub more: u64,
    /// Section 5: effectful for the hold, by the manifest at its proposal;
    /// none for a proposal recorded before this was recorded.
    pub held: Option<bool>,
    /// R: the write the relay holds.
    pub write: Option<HeldWrite>,
}

/// What the kernel keeps of a write beside what every operation has (section
/// 4.7.1). The wire binding itself stays in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldWrite {
    /// Its class.
    pub class: WriteClass,
    /// The relay's ID for the request.
    pub request: u64,
    /// The target repository.
    pub repository: RepositoryId,
    /// The held body's length in bytes.
    pub body_len: u64,
    /// The digest of the wire binding, which its release names.
    pub binding: Digest,
    /// When it was proposed (the count of writes in an hour).
    pub proposed_at: u64,
    /// The turn that was running: information only.
    pub turn: Option<TurnId>,
}

impl Operation {
    /// The bytes the relay holds for it. A body is kept until its write has
    /// ended, or its outcome is unknown.
    pub fn held_bytes(&self) -> u64 {
        match (&self.write, self.state) {
            (Some(w), OpState::Proposed | OpState::AwaitingApproval | OpState::Dispatching) => {
                w.body_len
            }
            _ => 0,
        }
    }
}

/// One turn (section 3.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// Its ID.
    pub id: TurnId,
    /// Its session.
    pub session: SessionId,
    /// Its state.
    pub state: TurnState,
    /// Where its input came from.
    pub origin: Origin,
    /// Row T10: it began as the steer of the same ID.
    pub from_steer: bool,
    /// Section 3.12: its input's digest, as recorded.
    pub digest: Digest,
    /// When it started running (row T10a's steer deadline runs from it).
    pub started_at: u64,
    /// Its prompt, as recorded (rendered from the record, never redrawn).
    pub prompt: Option<String>,
    /// Row S8: the seed delivered in front of its prompt, with its supplier.
    pub seed: Option<PendingSeed>,
    /// Content counted against its content limit, as charged (section
    /// 3.10): its input, its seed, steers into it and what its harness
    /// streams.
    pub content: u64,
    /// Its tool calls and results, as charged, counted against its tool
    /// limit (section 3.10, revision 24).
    pub tool_content: u64,
    /// Section 5: the position of its end, once it ended.
    pub ended_at: Option<Position>,
}

/// One steer (section 3.5, "Steering").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steer {
    /// Its ID, which is also its input's identifier.
    pub id: TurnId,
    /// Its session.
    pub session: SessionId,
    /// The turn it was written for.
    pub turn: TurnId,
    /// Where it came from.
    pub origin: Origin,
    /// Its text.
    pub text: String,
    /// Its content, as charged (sections 3.10 and 3.12), counted against
    /// the turn it becomes (row T10).
    pub content: u64,
    /// Its state.
    pub state: SteerState,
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
            day: None,
            day_written: 0,
            refusals: BTreeSet::new(),
            session_floor: 1,
            serve_list_converted: false,
            rotated: false,
            ledger: Ledger::default(),
            ops: BTreeMap::new(),
            turns: BTreeMap::new(),
            steers: BTreeMap::new(),
            proposals: HashMap::new(),
            writes: HashMap::new(),
            next_op: 1,
            next_approval: 1,
            instance_violations: BTreeSet::new(),
            provider_violations: BTreeSet::new(),
            grant_all: BTreeMap::new(),
            children: BTreeMap::new(),
            head: None,
            awaiting: BTreeMap::new(),
        }
    }

    /// The operations of a session, in order.
    pub fn session_ops(&self, session: SessionId) -> impl Iterator<Item = &Operation> {
        self.ops.values().filter(move |o| {
            #[cfg(test)]
            tests::VISITED.with(|n| n.set(n.get() + 1));
            o.session == session
        })
    }

    /// Whether any operation of the session is `outcome_unknown` (rows T1
    /// and S8; section 5).
    pub fn has_unknown(&self, session: SessionId) -> bool {
        self.session_ops(session)
            .any(|o| matches!(o.state, OpState::OutcomeUnknown { .. }))
    }

    fn awaiting(&self, session: SessionId) -> usize {
        self.awaiting.get(&session).copied().unwrap_or(0)
    }

    /// The session of `op`, if it is awaiting approval.
    fn awaits_in(&self, op: OpId) -> Option<SessionId> {
        self.ops
            .get(&op)
            .filter(|o| o.state == OpState::AwaitingApproval)
            .map(|o| o.session)
    }

    /// Keep `awaiting` after a record of an operation, the only one the
    /// record can have changed: where it awaited approval before the record,
    /// and where it does now.
    fn count_awaiting(&mut self, before: Option<SessionId>, now: Option<SessionId>) {
        if before == now {
            return;
        }
        if let Some(s) = before
            && let Some(n) = self.awaiting.get_mut(&s)
        {
            *n -= 1;
            if *n == 0 {
                self.awaiting.remove(&s);
            }
        }
        if let Some(s) = now {
            *self.awaiting.entry(s).or_default() += 1;
        }
    }

    /// Sessions that are neither closed nor abandoned.
    pub fn live_sessions(&self) -> u64 {
        self.sessions
            .values()
            .filter(|s| !s.state.is_final())
            .count() as u64
    }

    /// Revision 21 (section 3.5, "What a name may do in a session"): where
    /// `name`'s `power` in `session` comes from, or none. A session that does
    /// not exist gives nothing, so an answer built on this does not tell
    /// whether it exists.
    pub fn power(
        &self,
        session: SessionId,
        name: &ProviderName,
        power: crate::serve::Power,
    ) -> Option<crate::serve::Source> {
        let s = self.sessions.get(&session)?;
        crate::serve::source(
            &s.opener,
            s.served.get(name),
            self.grant_all.get(name),
            !s.state.is_final(),
            name,
            power,
        )
    }

    /// The next session ID.
    pub fn next_session(&self) -> SessionId {
        let after = self.sessions.keys().next_back().map_or(1, |s| s.0 + 1);
        SessionId(after.max(self.session_floor))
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
        self.head = self.head.max(Some(position));
        for r in &step.records {
            self.apply(cfg, position, step.epoch, step.at, r);
        }
        // Section 3.5, rule 3: `session.opening` records the child against
        // the operation it was opened for; the step's receipt is what a
        // repeat of that open is answered with.
        for r in &step.records {
            if let Record::SessionOpening {
                session,
                opener: Some(Opener::Provider { operation, .. }),
                config: Some(config),
                ..
            } = r
                && let Some(receipt) = step.records.iter().find_map(|r| match r {
                    Record::CommandAdmitted { receipt, .. } => Some(receipt.clone()),
                    _ => None,
                })
            {
                self.children.insert(
                    *operation,
                    Child {
                        session: *session,
                        config: config.digest(),
                        receipt,
                    },
                );
            }
        }
    }

    /// Apply one record.
    fn apply(
        &mut self,
        cfg: &ReserveConfig,
        position: Position,
        epoch: Epoch,
        at: u64,
        record: &Record,
    ) {
        let instance = record
            .session()
            .and_then(|s| self.sessions.get(&s))
            .map(|s| s.instance);
        let op = record.op();
        let awaited_in = op.and_then(|op| self.awaits_in(op));
        let paused_before = op.and(record.session()).map(|s| self.awaiting(s));
        // Sections 3.10 and 3.12: content is counted against its turn's
        // content limit at the size the reserve charges for the record that
        // carries it, so the limit bounds each record's overhead too.
        let charge = if record.carries_content() {
            cfg.charge(record)
        } else {
            0
        };
        self.apply_inner(position, epoch, at, record, charge);
        if let Some(op) = op {
            self.count_awaiting(awaited_in, self.awaits_in(op));
        }
        // Row 23: the native deadline's clock stops while any operation of
        // the session awaits approval.
        if let (Some(before), Some(sid)) = (paused_before, record.session()) {
            let after = self.awaiting(sid);
            if let Some(s) = self.sessions.get_mut(&sid) {
                if before == 0 && after > 0 {
                    s.pause_since = Some(at);
                } else if before > 0
                    && after == 0
                    && let Some(since) = s.pause_since.take()
                {
                    s.pause_accum += at.saturating_sub(since);
                }
            }
        }
        // The instance before this record: a launch's own records name theirs.
        self.ledger.account(cfg, record, instance);
    }

    fn apply_inner(
        &mut self,
        position: Position,
        epoch: Epoch,
        at: u64,
        record: &Record,
        charge: u64,
    ) {
        use Record::*;
        match record {
            KernelStarted { epoch } => {
                self.max_epoch = self.max_epoch.max(*epoch);
            }
            SelfTest { passed, .. } => {
                self.self_test = Some((epoch, *passed));
            }
            CommandAdmitted {
                caller,
                scope,
                digest,
                receipt,
                ..
            } => {
                self.dedup.insert(
                    (caller.clone(), *scope, receipt.command.clone()),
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
                launched,
                serves,
                network,
                ..
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    // Row S8: a new instance of an existing session.
                    s.instance = *instance;
                    s.opening_at = at;
                    s.launch = launch.clone();
                    s.cleaned = false;
                    s.github_expiry = None;
                    s.reenrolments = 0;
                    s.restart_requested = false;
                    // Rule `START-kind`: every launch empties the pending
                    // launch configuration, and records what it was given.
                    s.pending = PendingLaunch::default();
                    if let Some(l) = launched {
                        s.account = l.account.clone();
                    }
                    s.launch_start = launched.clone();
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
                            write_roots: cfg.write_roots.clone(),
                            released_up_to: None,
                            budget: cfg.budget,
                            count_written: 0,
                            harness: cfg.harness.clone(),
                            account: cfg.account.clone(),
                            model: cfg.model.clone(),
                            pending: PendingLaunch::default(),
                            launch_start: None,
                            seeds: BTreeMap::new(),
                            seed_charges: BTreeMap::new(),
                            used_ids: BTreeSet::new(),
                            instance: *instance,
                            launch: launch.clone(),
                            cleaned: false,
                            close_requested: false,
                            restart_requested: false,
                            retries: 0,
                            opening_at: at,
                            turn: None,
                            pause_accum: 0,
                            pause_since: None,
                            opener: opener.clone().unwrap_or(Opener::Owner),
                            backend: backend.clone(),
                            manifest: *manifest,
                            instructions: *instructions,
                            // Revision 21: `serves` on the owner's open.
                            served: serves
                                .iter()
                                .map(|e| {
                                    (
                                        e.name.clone(),
                                        Served {
                                            deliver: Some(e.deliver),
                                            restart: Some(e.restart),
                                        },
                                    )
                                })
                                .collect(),
                            network: network.as_deref().cloned(),
                            github_expiry: None,
                            reenrolments: 0,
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
            SessionUnavailable {
                session, reason, ..
            } => self.set(*session, SessionState::Unavailable(reason.clone())),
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
            SessionAbandoned { session, .. } => self.set(*session, SessionState::Abandoned),
            CloseRequested { session } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.close_requested = true;
                }
            }
            ContentSeed {
                session,
                digest,
                text,
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.seeds.insert(*digest, text.clone());
                    s.seed_charges.insert(*digest, charge);
                }
            }
            RestartRequested { session, pending } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.pending = pending.clone();
                    // A stop is owed only for an open session; a restart
                    // recorded while stopping or quiesced only patches the
                    // next launch (the command table, revision 20).
                    if s.state == SessionState::Open {
                        s.restart_requested = true;
                    }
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
            // Revision 21 (section 3.5): the all-sessions grant. A start
            // replaces any live one for the name (its end is in the same
            // step, first).
            GrantAllStarted {
                name,
                deliver,
                restart,
                expires_at,
            } => {
                self.grant_all.insert(
                    name.clone(),
                    crate::serve::GrantAll {
                        deliver: *deliver,
                        restart: *restart,
                        expires_at: *expires_at,
                    },
                );
            }
            GrantAllEnded { name, .. } => {
                self.grant_all.remove(name);
            }
            // Revision 21 (section 3.5): `session.serve` sets both of the
            // name's grants as given. It moves neither the session revision
            // nor the policy revision.
            SessionServed {
                session,
                name,
                deliver,
                restart,
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.served.insert(
                        name.clone(),
                        Served {
                            deliver: Some(*deliver),
                            restart: Some(*restart),
                        },
                    );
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
            OpProposed {
                op,
                session,
                instance,
                turn,
                op_kind,
                tool,
                tool_call,
                args,
                digest,
                policy,
                held,
                write,
                ..
            } => {
                self.next_op = self.next_op.max(op.n + 1);
                // Section 4.7.1: a write belongs to its session, so it
                // charges no turn.
                let turn_of = turn.filter(|_| *op_kind != OpKind::R);
                match write {
                    Some(w) => {
                        self.writes.insert((*session, *instance, w.request), *op);
                    }
                    None => {
                        self.proposals
                            .insert((*session, *instance, tool_call.clone()), *op);
                    }
                }
                // Section 3.10 (revision 24): a tool call counts against its
                // turn's tool limit.
                if let Some(turn) = turn_of {
                    self.count_tool(turn, charge);
                }
                self.ops.insert(
                    *op,
                    Operation {
                        id: *op,
                        session: *session,
                        instance: *instance,
                        turn: turn_of,
                        kind: *op_kind,
                        tool: tool.clone(),
                        tool_call: tool_call.clone(),
                        args: args.clone(),
                        digest: *digest,
                        policy: *policy,
                        state: OpState::Proposed,
                        approval: None,
                        provider: None,
                        deadline: None,
                        dispatched_at: None,
                        paused_at_dispatch: 0,
                        result: None,
                        queries: 0,
                        changed_at: position,
                        returned: false,
                        reconciled: false,
                        not_applied: false,
                        approved: false,
                        approval_at: None,
                        shown: Vec::new(),
                        more: 0,
                        held: *held,
                        write: write.as_ref().map(|w| HeldWrite {
                            class: w.class,
                            request: w.request,
                            repository: w.repository,
                            body_len: w.body_len,
                            binding: w.binding_digest,
                            proposed_at: at,
                            turn: *turn,
                        }),
                    },
                );
            }
            OpAwaitingApproval {
                op,
                approval,
                expiry,
                shown,
                more,
                ..
            } => {
                self.next_approval = self.next_approval.max(approval.0 + 1);
                if let Some(o) = self.ops.get_mut(op) {
                    o.state = OpState::AwaitingApproval;
                    o.approval = Some((*approval, *expiry));
                    o.approval_at = Some(position);
                    o.shown = shown.clone();
                    o.more = *more;
                    o.changed_at = position;
                }
            }
            OpDispatching {
                op,
                session,
                policy,
                provider,
                deadline,
                approval,
                ..
            } => {
                let paused = self.sessions.get(session).map_or(0, |s| s.paused(at));
                if let Some(o) = self.ops.get_mut(op) {
                    o.state = OpState::Dispatching;
                    o.policy = *policy;
                    o.provider = provider.clone();
                    o.deadline = *deadline;
                    o.dispatched_at = Some(at);
                    o.paused_at_dispatch = paused;
                    o.approved = approval.is_some();
                    o.changed_at = position;
                }
            }
            OpDenied { op, reason, .. } => {
                self.set_op(op, OpState::Denied { reason: *reason }, position)
            }
            OpCancelled { op, reason, .. } => {
                self.set_op(op, OpState::Cancelled { reason: *reason }, position)
            }
            OpCompleted {
                op,
                result,
                returned,
                ..
            }
            | OpFailed {
                op,
                result,
                returned,
                ..
            } => {
                let ok = matches!(record, OpCompleted { .. });
                let not_applied = matches!(
                    record,
                    OpFailed {
                        not_applied: true,
                        ..
                    }
                );
                self.count_result(op, charge);
                if let Some(o) = self.ops.get_mut(op) {
                    o.not_applied = not_applied;
                    o.returned = *returned;
                    o.changed_at = position;
                    o.state = if ok {
                        OpState::Completed
                    } else {
                        OpState::Failed
                    };
                    o.result = Some(result.digest);
                }
                self.release_args(op);
            }
            OpInterrupted { op, result, .. } => {
                self.count_result(op, charge);
                if let Some(o) = self.ops.get_mut(op) {
                    o.changed_at = position;
                    o.state = OpState::Interrupted;
                    o.result = Some(result.digest);
                }
                self.release_args(op);
            }
            OpOutcomeUnknown { op, reason, .. } => {
                self.set_op(op, OpState::OutcomeUnknown { reason: *reason }, position)
            }
            OpReconciled {
                op,
                ok,
                result,
                not_applied,
                ..
            } => {
                self.count_result(op, charge);
                if let Some(o) = self.ops.get_mut(op) {
                    o.reconciled = true;
                    o.not_applied = *not_applied && !*ok;
                    o.changed_at = position;
                    o.state = if *ok {
                        OpState::Completed
                    } else {
                        OpState::Failed
                    };
                    o.result = Some(result.digest);
                }
                self.release_args(op);
            }
            OpAcknowledged { op, .. } => self.set_op(op, OpState::UnknownAcknowledged, position),
            OpQueryAnswer { op, .. } => {
                if let Some(o) = self.ops.get_mut(op) {
                    o.queries += 1;
                }
            }
            // Section 5: a release never covers less than an earlier one.
            RecoveryReleased { session, up_to, .. } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.released_up_to = s.released_up_to.max(Some(*up_to));
                }
            }
            AdapterViolation {
                session, instance, ..
            } => {
                self.instance_violations.insert((*session, *instance));
            }
            ProviderViolation { provider, .. } => {
                self.provider_violations.insert((provider.clone(), epoch));
            }
            TurnStarted {
                session,
                turn,
                origin,
                digest,
                from_steer,
            } => {
                if let Some(t) = self.turns.get_mut(turn) {
                    // Row S2: a waiting turn starts.
                    t.state = TurnState::Running;
                    t.started_at = at;
                } else {
                    // Row T10: a turn begun by a steer starts with the steer's
                    // content counted, once (CEN-8D5E8EB26285).
                    let content = if *from_steer {
                        self.steers.get(turn).map_or(0, |st| st.content)
                    } else {
                        0
                    };
                    self.turns.insert(
                        *turn,
                        Turn {
                            id: *turn,
                            session: *session,
                            state: TurnState::Running,
                            origin: origin.clone(),
                            from_steer: *from_steer,
                            digest: *digest,
                            started_at: at,
                            prompt: None,
                            seed: None,
                            content,
                            tool_content: 0,
                            ended_at: None,
                        },
                    );
                }
                if let Some(s) = self.sessions.get_mut(session) {
                    s.used_ids.insert(*turn);
                    if s.turn != Some(*turn) {
                        s.turn = Some(*turn);
                        s.revision.0 += 1;
                    }
                }
            }
            TurnWaiting {
                session,
                turn,
                origin,
                digest,
            } => {
                let seed = self.sessions.get(session).and_then(|s| {
                    let l = s.launch_start.as_ref()?;
                    let seed = l.seed.clone()?;
                    let charge = s.seed_charges.get(&seed.digest).copied()?;
                    Some((seed, charge))
                });
                self.turns.insert(
                    *turn,
                    Turn {
                        id: *turn,
                        session: *session,
                        state: TurnState::Waiting,
                        origin: origin.clone(),
                        from_steer: false,
                        digest: *digest,
                        started_at: at,
                        prompt: None,
                        // Rule `START-kind`: the seed counts against the
                        // first turn's content limit.
                        content: seed.as_ref().map_or(0, |(_, n)| *n),
                        tool_content: 0,
                        seed: seed.map(|(s, _)| s),
                        ended_at: None,
                    },
                );
                if let Some(s) = self.sessions.get_mut(session) {
                    s.used_ids.insert(*turn);
                    s.turn = Some(*turn);
                    s.revision.0 += 1;
                }
            }
            TurnSteer {
                session,
                turn,
                steer,
                origin,
                ..
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.used_ids.insert(*steer);
                }
                self.steers.insert(
                    *steer,
                    Steer {
                        id: *steer,
                        session: *session,
                        turn: *turn,
                        origin: origin.clone(),
                        text: String::new(),
                        content: 0,
                        state: SteerState::Accepted,
                    },
                );
            }
            // A steer's content counts once, against the turn whose input it
            // becomes: the turn it steered when it is taken (row T9a), or the
            // turn it becomes (row T10); against none if it is discarded,
            // not delivered or its delivery is unknown. It is paid for from
            // free space when admitted, so it draws on no turn's allowance.
            ContentSteer { steer, text, .. } => {
                if let Some(st) = self.steers.get_mut(steer) {
                    st.text = text.clone();
                    st.content = charge;
                }
            }
            SteerWritten { steer, .. } => self.set_steer(steer, SteerState::Written),
            // Row T9a: a taken steer's content becomes part of the turn it
            // steered, and counts against that turn's content limit.
            SteerTaken { steer, .. } => {
                self.set_steer(steer, SteerState::Taken);
                if let Some((turn, content)) =
                    self.steers.get(steer).map(|st| (st.turn, st.content))
                {
                    self.count_content(turn, content);
                }
            }
            SteerBecameTurn { steer, .. } => self.set_steer(steer, SteerState::BecameTurn),
            SteerDiscarded { steer, cause, .. } => {
                self.set_steer(steer, SteerState::Discarded { cause: *cause })
            }
            SteerNotDelivered { steer, .. } => self.set_steer(steer, SteerState::NotDelivered),
            SteerDeliveryUnknown { steer, .. } => {
                self.set_steer(steer, SteerState::DeliveryUnknown)
            }
            ContentOutput { turn, .. } => {
                if let Some(t) = self.turns.get_mut(turn) {
                    t.content += charge;
                }
            }
            TurnCancelling {
                turn,
                cause,
                deadline,
                ..
            } => {
                if let Some(t) = self.turns.get_mut(turn) {
                    t.state = TurnState::Cancelling {
                        cause: *cause,
                        deadline: *deadline,
                    };
                }
            }
            TurnEnded {
                session,
                turn,
                reason,
            } => {
                if let Some(t) = self.turns.get_mut(turn) {
                    t.state = TurnState::Ended { reason: *reason };
                    t.ended_at = Some(position);
                }
                if let Some(s) = self.sessions.get_mut(session)
                    && s.turn == Some(*turn)
                {
                    s.turn = None;
                    s.revision.0 += 1;
                }
            }
            ContentInput { turn, text, .. } => {
                if let Some(t) = self.turns.get_mut(turn) {
                    t.content += charge;
                    t.prompt = Some(text.clone());
                }
            }
            BudgetCap { value, .. } => self.daily_cap = *value,
            // Section 3.10: the new generation starts from its carried list.
            StoreRotated { .. } => self.rotated = true,
            ServeListConverted {} => self.serve_list_converted = true,
            // Section 4.3: a record of what was handed to a launch's relay.
            // Row W1a and check one read when the GitHub one expires, and
            // rule `RENEW` that and how often it was renewed. The reserve's
            // ledger charges it above.
            CredentialIssued {
                session,
                instance,
                profile,
                expiry,
                reenrolment,
                ..
            } => {
                if let Some(s) = self.sessions.get_mut(session)
                    && s.instance == *instance
                    && *profile == crate::ports::CredentialProfile::Github
                {
                    s.github_expiry = *expiry;
                    s.reenrolments += u64::from(*reenrolment);
                }
            }
            CarriedEpoch {
                epoch,
                next_session,
            } => {
                self.max_epoch = self.max_epoch.max(*epoch);
                self.session_floor = self.session_floor.max(next_session.0);
            }
            CarriedAbandoned {
                session,
                instance,
                launch,
                revision,
                policy,
            } => {
                self.sessions.insert(
                    *session,
                    Session::carried(*session, *instance, launch.clone(), *revision, *policy),
                );
            }
            CarriedBudget {
                cap,
                day,
                day_count,
                ..
            } => {
                self.daily_cap = *cap;
                self.day = day.as_deref().and_then(crate::budget::parse_day);
                self.day_written = *day_count;
            }
            BudgetCount {
                session,
                day,
                session_count,
                day_count,
                ..
            } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.count_written = *session_count;
                }
                if let Some(d) = crate::budget::parse_day(day) {
                    self.day = self.day.max(Some(d));
                }
                self.day_written = *day_count;
            }
            BudgetDayCount { day, day_count, .. } => {
                if let Some(d) = crate::budget::parse_day(day) {
                    self.day = self.day.max(Some(d));
                }
                self.day_written = *day_count;
            }
            BudgetDay { day, .. } => {
                if let Some(d) = crate::budget::parse_day(day) {
                    self.day = self.day.max(Some(d));
                    self.day_written = 0;
                }
            }
            BudgetRefused {
                session,
                instance,
                turn,
                reason,
                ..
            } => {
                let scope = turn.map_or(RefusalScope::Launch(*instance), RefusalScope::Turn);
                self.refusals
                    .insert((*session, scope, RefusalKind::Budget((*reason).into())));
            }
            UpstreamRefused {
                session,
                instance,
                turn,
                reason,
                ..
            } => {
                let scope = turn.map_or(RefusalScope::Launch(*instance), RefusalScope::Turn);
                self.refusals
                    .insert((*session, scope, RefusalKind::Upstream(*reason)));
            }
            BudgetSession { session, value, .. } => {
                if let Some(s) = self.sessions.get_mut(session) {
                    s.budget = *value;
                }
            }
        }
    }

    fn set_steer(&mut self, steer: &TurnId, state: SteerState) {
        if let Some(st) = self.steers.get_mut(steer) {
            st.state = state;
        }
    }

    /// Sections 3.10 and 3.12: add content to a turn that has not ended.
    fn count_content(&mut self, turn: TurnId, size: u64) {
        if let Some(t) = self.turns.get_mut(&turn)
            && !matches!(t.state, TurnState::Ended { .. })
        {
            t.content += size;
        }
    }

    /// Section 3.10 (revision 24): add a tool call or a tool result to a
    /// turn that has not ended.
    fn count_tool(&mut self, turn: TurnId, size: u64) {
        if let Some(t) = self.turns.get_mut(&turn)
            && !matches!(t.state, TurnState::Ended { .. })
        {
            t.tool_content += size;
        }
    }

    /// Section 3.10 (revision 24): a tool result counts against its turn's
    /// tool limit, at the bounded size the kernel records, while the turn
    /// has not ended. A result reconciled after its turn ended counts
    /// against no turn.
    fn count_result(&mut self, op: &OpId, charge: u64) {
        if let Some(turn) = self.ops.get(op).and_then(|o| o.turn) {
            self.count_tool(turn, charge);
        }
    }

    /// A finished operation keeps its digest and not its arguments: nothing
    /// asks for them again, the log has them, and one call may be as large
    /// as the call limit (revision 24).
    fn release_args(&mut self, op: &OpId) {
        if let Some(o) = self.ops.get_mut(op)
            && o.state.is_terminal()
        {
            o.args = serde_json::Value::Null;
        }
    }

    fn set_op(&mut self, op: &OpId, state: OpState, position: Position) {
        if let Some(o) = self.ops.get_mut(op) {
            o.state = state;
            o.changed_at = position;
        }
        self.release_args(op);
    }

    fn set(&mut self, session: SessionId, state: SessionState) {
        if let Some(s) = self.sessions.get_mut(&session) {
            s.set_state(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::op::{
        BoundedResult, CancelCause, DenyReason, EffectClass, QueryAnswer, UnknownReason,
    };
    use crate::record::SessionConfig;

    thread_local! {
        /// Operations [`State::session_ops`] has looked at on this thread.
        pub(super) static VISITED: Cell<u64> = const { Cell::new(0) };
    }

    fn opening(session: SessionId) -> Record {
        let launch = LaunchParams::default();
        Record::SessionOpening {
            session,
            instance: InstanceNo(1),
            backend: "fake".into(),
            manifest: Digest::of(b"m"),
            launch_digest: launch.digest(),
            launch,
            instructions: Digest::of(b"i"),
            opener: Some(Opener::Owner),
            config: Some(Box::new(SessionConfig {
                harness: "h".into(),
                account: "a".into(),
                model: "m".into(),
                instructions: Digest::of(b"i"),
                mode: Mode::Ask,
                overrides: BTreeSet::new(),
                budget: 1,
                grant_expiry: None,
                write_roots: BTreeSet::new(),
            })),
            launched: None,
            serves: Vec::new(),
            network: None,
        }
    }

    /// How many kinds of record [`op_record`] makes: every one that names an
    /// operation.
    const KINDS: u64 = 12;

    fn op_record(kind: u64, op: OpId, session: SessionId) -> Record {
        let result = BoundedResult {
            content: String::new(),
            len: 0,
            digest: Digest::of(b"r"),
            truncated: false,
        };
        match kind {
            0 => Record::OpProposed {
                op,
                session,
                instance: InstanceNo(1),
                turn: None,
                op_kind: OpKind::N,
                tool: ToolName::new("Bash"),
                tool_call: op.to_string(),
                args: serde_json::Value::Null,
                digest: Digest::of(b"o"),
                args_digest: Digest::of(b"a"),
                class: EffectClass::Effectful,
                policy: PolicyRevision(1),
                held: None,
                write: None,
            },
            1 => Record::OpAwaitingApproval {
                op,
                session,
                approval: ApprovalId(op.n),
                expiry: u64::MAX,
                shown: Vec::new(),
                more: 0,
            },
            2 => Record::OpDispatching {
                op,
                session,
                epoch: Epoch(1),
                policy: PolicyRevision(1),
                provider: None,
                instance: InstanceNo(1),
                deadline: None,
                approval: None,
            },
            3 => Record::OpDenied {
                op,
                session,
                reason: DenyReason::Approver,
                rule: None,
            },
            4 => Record::OpCancelled {
                op,
                session,
                reason: CancelCause::TurnEnded,
                not_sent: false,
            },
            5 => Record::OpCompleted {
                op,
                session,
                result,
                returned: false,
            },
            6 => Record::OpFailed {
                op,
                session,
                result,
                returned: false,
                not_applied: false,
            },
            7 => Record::OpInterrupted {
                op,
                session,
                result,
            },
            8 => Record::OpOutcomeUnknown {
                op,
                session,
                reason: UnknownReason::NoResult,
                local: true,
            },
            9 => Record::OpReconciled {
                op,
                session,
                ok: true,
                result,
                not_applied: false,
            },
            10 => Record::OpAcknowledged { op, session },
            11 => Record::OpQueryAnswer {
                op,
                session,
                answer: QueryAnswer::StillRunning,
            },
            _ => unreachable!("KINDS"),
        }
    }

    fn apply(state: &mut State, at: u64, record: Record) {
        let step = Step {
            owner: OwnerId::new("owner"),
            epoch: Epoch(1),
            at,
            command: None,
            records: vec![record],
        };
        state.apply_step(&ReserveConfig::default(), Position(at), &step);
    }

    fn op(n: u64) -> OpId {
        OpId { generation: 1, n }
    }

    /// The operations awaiting approval, counted from all of them.
    fn full_count(state: &State) -> BTreeMap<SessionId, usize> {
        let mut n = BTreeMap::new();
        for o in state.ops.values() {
            if o.state == OpState::AwaitingApproval {
                *n.entry(o.session).or_default() += 1;
            }
        }
        n
    }

    /// Random histories of every record that names an operation, legal or
    /// not: out of order, repeated, for an operation nobody proposed, for a
    /// session nobody opened, and naming another session than the
    /// operation's. After each record the kept count is the full count, and
    /// row 23's pause is what the full counts before and after it give.
    #[test]
    fn the_kept_count_of_waiting_approvals_is_the_full_count() {
        let (mut began, mut ended, mut elsewhere) = (0, 0, 0);
        for seed in 1..=100u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut draw = |below: u64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x % below
            };
            let mut state = State::new(OwnerId::new("owner"));
            for s in 1..=3 {
                apply(&mut state, s, opening(SessionId(s)));
            }
            for at in 10..310 {
                let op = op(1 + draw(8));
                // Mostly its own session; session 4 is never opened.
                let session = match state.ops.get(&op) {
                    Some(o) if draw(4) > 0 => o.session,
                    _ => SessionId(1 + draw(4)),
                };
                // Half of them propose or raise an approval.
                let kind = if draw(2) == 0 { draw(2) } else { draw(KINDS) };
                let record = op_record(kind, op, session);
                let waited_in = state.awaits_in(op);
                let count = |state: &State| full_count(state).get(&session).copied().unwrap_or(0);
                let pause = |state: &State| {
                    let s = state.sessions.get(&session)?;
                    Some((s.pause_accum, s.pause_since))
                };
                let before = count(&state);
                let mut expected = pause(&state);

                apply(&mut state, at, record.clone());

                assert_eq!(
                    state.awaiting,
                    full_count(&state),
                    "seed {seed}, {record:?}"
                );
                if let Some((accum, since)) = &mut expected {
                    match (before, count(&state)) {
                        (0, 1..) => {
                            *since = Some(at);
                            began += 1;
                        }
                        (1.., 0) => {
                            *accum += since.take().map_or(0, |s| at - s);
                            ended += 1;
                        }
                        _ => {}
                    }
                }
                assert_eq!(pause(&state), expected, "seed {seed}, {record:?}");
                if waited_in.is_some_and(|s| s != session) && state.awaits_in(op) != waited_in {
                    elsewhere += 1;
                }
            }
        }
        // The histories reach what they are for.
        assert!(
            began > 100 && ended > 100 && elsewhere > 100,
            "{began} pauses began, {ended} ended, {elsewhere} approvals left another session"
        );
    }

    /// Applying a record looks at none of the log's other operations, so a
    /// replay takes time in line with the log and not with its square. It
    /// counts what [`State::session_ops`] visits, the one walk over the
    /// operations in this file, and not time.
    #[test]
    fn applying_a_record_walks_no_operations() {
        let mut state = State::new(OwnerId::new("owner"));
        apply(&mut state, 1, opening(SessionId(1)));
        VISITED.with(|n| n.set(0));
        let mut at = 1;
        for n in 1..=200 {
            for kind in [0, 1, 2, 5] {
                at += 1;
                apply(&mut state, at, op_record(kind, op(n), SessionId(1)));
            }
        }
        assert_eq!(VISITED.with(Cell::get), 0);
        // The counter does count.
        assert!(!state.has_unknown(SessionId(1)));
        assert_eq!(VISITED.with(Cell::get), 200);
    }
}
