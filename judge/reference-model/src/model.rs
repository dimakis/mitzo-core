//! The state machine of section 3: operations, turns, sessions and the send
//! gate.
//!
//! The model is pure: no I/O, no threads, no clock of its own. Everything
//! that happens is one call: a command, a message from the scripted harness
//! or a provider, a clock advance, or an answer from a seam. Each call
//! applies one or more durable steps, in order, and then hands over whatever
//! the send gate lets leave. What left is the witness's view; what was
//! written is the log, a claim.
//!
//! Records and witness items are rendered as strings in the judge's own
//! vocabulary (see the crate README). A kernel adapter translates the
//! kernel's records and the scripted harness's and provider's receipts into
//! the same vocabulary.

mod accounts;
mod admission;
mod answers;
mod calls;
mod events;
mod rotation;
mod writes;

pub use accounts::{API_KEYS, AccountChange, Act, BadWrite, NewCredential, SUBSCRIPTIONS, Way};
pub use admission::{Envelope, Sender};
pub use answers::{Answer, Data};
pub use calls::{Extent, Seen};
pub use events::{After, Event, GROUPS, Page, Query, Standing};
pub use writes::{ApiWrite, Grant, NotSent, Permission, RefCommand, Request, Write};

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::config::{Changed, Class, Config, Kind};
use crate::fault::Fault;
use crate::reserve::{Allowance, Ledger, Owner, Size, Space};

/// Which report of a tool call (section 2, "Proposal").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Via {
    /// The pre-tool hook.
    Hook,
    /// The permission request.
    Permission,
    /// The in-band call of a Mitzo tool.
    Inband,
}

impl Via {
    /// Parse a scenario's `via`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "hook" => Some(Self::Hook),
            "permission" => Some(Self::Permission),
            "inband" => Some(Self::Inband),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Permission => "permission",
            Self::Inband => "inband",
        }
    }
}

/// Who sent a command (section 3.6, step 1), by role (section 3.5, "Which
/// role may send what").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The owner's client.
    Owner,
    /// A provider, by its configured name.
    Provider(String),
    /// A service, by its configured name. A configured name acts in one
    /// namespace, as `service:x` and as `provider:x` alike.
    Service(String),
}

impl Caller {
    /// Parse a scenario's `caller`: `owner`, `provider:<name>` or
    /// `service:<name>`.
    pub fn parse(text: &str) -> Option<Self> {
        if text == "owner" {
            return Some(Self::Owner);
        }
        let named = |prefix: &str| {
            text.strip_prefix(prefix)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        };
        named("provider:")
            .map(Self::Provider)
            .or_else(|| named("service:").map(Self::Service))
    }

    /// The configured name of a provider or a service; `None` for the owner.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Owner => None,
            Self::Provider(name) | Self::Service(name) => Some(name),
        }
    }
}

/// How the next instance starts (row S8; section 3.5, "The start kind").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartKind {
    /// Resume the harness's saved state: the default.
    Resume,
    /// Start with no saved state, and the seed, if any, in front of the
    /// first input.
    Fresh,
}

impl StartKind {
    /// Parse a scenario's `start`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "resume" => Some(Self::Resume),
            "fresh" => Some(Self::Fresh),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Resume => "resume",
            Self::Fresh => "fresh",
        }
    }
}

/// What a restart or an owner's submit sets for the next launch: a patch
/// onto the session's pending launch configuration (section 3.5). The seed
/// is named by a label that stands for its digest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartChoice {
    /// The start kind, if the command names one.
    pub start: Option<StartKind>,
    /// The seed, if the command supplies one.
    pub seed: Option<String>,
    /// The account, if a restart names one.
    pub account: Option<String>,
}

impl StartChoice {
    fn is_empty(&self) -> bool {
        self.start.is_none() && self.seed.is_none() && self.account.is_none()
    }

    /// `resume` with a seed, in one command, is `invalid` (section 3.5, the
    /// code table, R1).
    fn invalid(&self) -> bool {
        self.start == Some(StartKind::Resume) && self.seed.is_some()
    }
}

/// A session's pending launch configuration (section 3.5): durable, and
/// empty after every launch. It holds the start kind, the seed with its
/// supplier's origin, and the account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pending {
    start: Option<StartKind>,
    /// The seed's label (its digest) and the origin of whoever supplied it.
    seed: Option<(String, String)>,
    account: Option<String>,
}

impl Pending {
    /// Apply a patch: what it names replaces that part, and what it does not
    /// name stays. Setting the start kind to `resume` clears the seed.
    /// `Err` when the result pairs a seed with any start kind but `fresh`.
    fn patched(&self, choice: &StartChoice, origin: &str) -> Result<Self, &'static str> {
        let mut next = self.clone();
        if let Some(kind) = choice.start {
            next.start = Some(kind);
            if kind == StartKind::Resume {
                next.seed = None;
            }
        }
        if let Some(seed) = &choice.seed {
            next.seed = Some((seed.clone(), origin.to_owned()));
        }
        if choice.account.is_some() {
            next.account.clone_from(&choice.account);
        }
        if next.seed.is_some() && next.start != Some(StartKind::Fresh) {
            return Err("invalid");
        }
        Ok(next)
    }

    /// The configuration as records carry it: nothing when it is empty.
    fn render(&self) -> String {
        let mut out = String::new();
        if let Some(kind) = self.start {
            out.push_str(&format!(" start={}", kind.name()));
        }
        if let Some((seed, origin)) = &self.seed {
            out.push_str(&format!(" seed={seed} seed_origin={origin}"));
        }
        if let Some(account) = &self.account {
            out.push_str(&format!(" account={account}"));
        }
        out
    }
}

/// A permission mode (section 3.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Ask.
    Ask,
    /// Agent.
    Agent,
    /// Auto.
    Auto,
}

impl Mode {
    /// Parse a scenario's mode name.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "ask" => Some(Self::Ask),
            "agent" => Some(Self::Agent),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Agent => "agent",
            Self::Auto => "auto",
        }
    }
}

/// An operation's state (section 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpState {
    /// `proposed`.
    Proposed,
    /// `awaiting_approval`.
    Awaiting,
    /// `dispatching`.
    Dispatching,
    /// `completed`.
    Completed,
    /// `failed`.
    Failed,
    /// `denied`.
    Denied,
    /// `cancelled`.
    Cancelled,
    /// `interrupted`.
    Interrupted,
    /// `outcome_unknown`.
    Unknown,
    /// `unknown_acknowledged`.
    Acknowledged,
}

impl OpState {
    /// The state's name in the table.
    pub fn name(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Awaiting => "awaiting_approval",
            Self::Dispatching => "dispatching",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Denied => "denied",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Unknown => "outcome_unknown",
            Self::Acknowledged => "unknown_acknowledged",
        }
    }
}

/// A session's state (section 3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// `opening`.
    Opening,
    /// `open`.
    Open,
    /// `stopping`.
    Stopping,
    /// `quiesced`.
    Quiesced,
    /// `unavailable`.
    Unavailable,
    /// `closed`.
    Closed,
    /// `abandoned`.
    Abandoned,
}

impl SessionState {
    /// The state's name in the table.
    pub fn name(self) -> &'static str {
        match self {
            Self::Opening => "opening",
            Self::Open => "open",
            Self::Stopping => "stopping",
            Self::Quiesced => "quiesced",
            Self::Unavailable => "unavailable",
            Self::Closed => "closed",
            Self::Abandoned => "abandoned",
        }
    }
}

/// A turn's state (section 3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    /// `waiting`.
    Waiting,
    /// `running`.
    Running,
    /// `cancelling`.
    Cancelling,
    /// `ended`.
    Ended,
}

impl TurnState {
    /// The state's name in the table.
    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Ended => "ended",
        }
    }
}

/// Where an action goes when it leaves the send gate.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Dest {
    Harness,
    /// The control channel of the session's relay.
    Relay,
    Provider(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActionKind {
    /// An allow answer for a native operation's report.
    Allow(Via),
    /// An invoke of a Mitzo tool.
    Invoke,
    /// The release of a write the relay holds (row W2).
    Release,
    /// A request to cancel an invoke that has left.
    Cancel,
    /// A Mitzo tool's result returned on its in-band call.
    Result,
    /// A steer written to the instance (row T9).
    Steer(String),
    /// Anything else: a deny, an interrupt, a prompt, a query.
    Plain,
}

impl ActionKind {
    /// Whether it carries out a dispatch (rows 4 and 6).
    fn dispatches(&self) -> bool {
        matches!(self, Self::Allow(_) | Self::Invoke | Self::Release)
    }
}

/// A steer's state (section 3.5, "Steering").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteerState {
    /// `accepted`: recorded, not yet written.
    Accepted,
    /// `written`.
    Written,
    /// `taken`.
    Taken,
    /// `became_turn`.
    BecameTurn,
    /// `discarded`.
    Discarded,
    /// `not_delivered`.
    NotDelivered,
    /// `delivery_unknown`: the kernel restarted between its two records.
    DeliveryUnknown,
}

impl SteerState {
    /// The state's name in the note.
    pub fn name(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Written => "written",
            Self::Taken => "taken",
            Self::BecameTurn => "became_turn",
            Self::Discarded => "discarded",
            Self::NotDelivered => "not_delivered",
            Self::DeliveryUnknown => "delivery_unknown",
        }
    }
}

#[derive(Debug, Clone)]
struct Steer {
    turn: String,
    origin: String,
    state: SteerState,
    /// The adapter reported it queued (rows T9a and T10).
    queued: bool,
}

#[derive(Debug, Clone)]
struct Action {
    text: String,
    op: Option<usize>,
    kind: ActionKind,
}

#[derive(Debug, Clone)]
struct Op {
    session: String,
    instance: u32,
    call: String,
    tool: String,
    kind: Kind,
    class: Class,
    outside: bool,
    args: String,
    extent: Extent,
    provider: String,
    turn: String,
    state: OpState,
    /// Reports seen, by kind (row 1b).
    reports: BTreeSet<Via>,
    /// Reports held for the decision.
    held: Vec<Via>,
    approval: u32,
    approval_pos: usize,
    expiry: u64,
    dispatched_at: u64,
    dispatched: bool,
    epoch: u64,
    /// The dispatched action has left the send gate.
    sent: bool,
    /// The provider's connection its invoke left on.
    connection: u64,
    cancel_sent: bool,
    inband_open: bool,
    result: Option<(bool, String)>,
    /// For a K result: whether it reached the harness.
    delivered: Option<bool>,
    /// Log position of the latest record that changed this operation's state.
    pos: usize,
    queries: usize,
    native_elapsed: u64,
    /// For kind R: what the relay holds. Such an operation belongs to its
    /// session, so its `turn` is empty.
    held_write: Option<writes::Held>,
}

impl Op {
    /// An operation just proposed.
    fn new(s: &str, instance: u32, call: &str, kind: Kind, class: Class, epoch: u64) -> Self {
        Self {
            session: s.to_owned(),
            instance,
            call: call.to_owned(),
            tool: String::new(),
            kind,
            class,
            outside: false,
            args: String::new(),
            extent: Extent::default(),
            provider: String::new(),
            turn: String::new(),
            state: OpState::Proposed,
            reports: BTreeSet::new(),
            held: Vec::new(),
            approval: 0,
            approval_pos: 0,
            expiry: 0,
            dispatched_at: 0,
            dispatched: false,
            epoch,
            sent: false,
            connection: 0,
            cancel_sent: false,
            inband_open: false,
            result: None,
            delivered: None,
            pos: 0,
            queries: 0,
            native_elapsed: 0,
            held_write: None,
        }
    }

    fn effectful(&self) -> bool {
        matches!(
            self.class,
            Class::Edit | Class::Shell | Class::Effectful | Class::Write(_)
        )
    }
}

#[derive(Debug, Clone)]
struct Turn {
    session: String,
    state: TurnState,
    reason: String,
    cause: String,
    origin: String,
    cancel_due: u64,
    end_pos: usize,
    /// The identifier of the input that started it: its own ID, or the
    /// steer's for a turn begun by row T10.
    input: String,
    /// For a turn begun by row T10: when its start must have been reported
    /// (row T10a). Cleared when the adapter reports the steer started.
    start_due: Option<u64>,
    /// Content recorded, in units (section 3.10).
    content: u64,
    /// Calls and results recorded, in bytes, with the rest of their records
    /// (section 3.10, the tool limit).
    tools: u64,
}

#[derive(Debug, Clone)]
struct Session {
    state: SessionState,
    instance: u32,
    revision: u64,
    /// Goes up when the mode, the grant or its overrides change (section 2).
    policy_revision: u64,
    mode: Mode,
    /// The mode when the current turn began, which only a planted bug reads.
    turn_mode: Mode,
    overrides: BTreeSet<String>,
    revoked: bool,
    /// When its grant ends by itself, if it was issued with an expiry.
    grant_expiry: Option<u64>,
    close_requested: bool,
    restart_requested: bool,
    turn: Option<String>,
    gate_open: bool,
    queues: BTreeMap<Dest, VecDeque<Action>>,
    harness_stalled: bool,
    /// Its relay does not read the control channel.
    relay_stalled: bool,
    violation_instance: Option<u32>,
    release_pos: Option<usize>,
    launch_due: u64,
    markers_removed: bool,
    /// Containment retries the owner has made (row S7).
    retries: u64,
    /// How many more marker removals the backend will fail (a seam).
    cleanup_fails: u64,
    /// The operation this session was opened for, if a provider opened it.
    opened_for: Option<usize>,
    /// The digest (canonical arguments) of the configuration it opened with.
    config: String,
    /// No earlier session of the installation had its ID (section 3.10).
    id_new: bool,
    /// An earlier rotation carried it into this generation.
    carried: bool,
    /// Names the owner granted `deliver` at the open (`serves`; section
    /// 3.5, "What a name may do in a session").
    serves: BTreeSet<String>,
    /// The pending launch configuration (section 3.5, the start kind).
    pending: Pending,
    /// The seed the launch in progress carries in front of its first
    /// prompt, if any.
    launch_seed: Option<String>,
    /// The repositories of its network grant, as `session.opening` records
    /// them (section 4.7.2).
    grant: Grant,
    /// The account its last launch ran under, and the account's kind. A
    /// scenario that names none leaves it to the judge (README).
    account: Option<String>,
    account_kind: String,
    /// The credential its last launch was issued.
    held: Option<accounts::Credential>,
    /// When its relay's credential block expires, if nothing renews it.
    credential_due: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct Provider {
    connected: bool,
    /// Its connections, counted, and the credential of the current one.
    connection: u64,
    credential: String,
    stalled: bool,
    violation_epoch: Option<u64>,
    /// `provider.query` requests waiting for the provider to read. They
    /// concern operations of any session, open or not, so they are queued
    /// on the provider's connection rather than a session's gate.
    queries: VecDeque<String>,
}

/// What a call produced: the caller's answer, if it is a command, and what
/// the witnesses received while it ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effect {
    /// The reply to the caller: a receipt or a refusal code.
    pub reply: Option<String>,
    /// What left the send gate, in order.
    pub sent: Vec<String>,
}

/// The reference model.
#[derive(Debug, Clone)]
pub struct Model {
    cfg: Config,
    faults: BTreeSet<Fault>,
    now: u64,
    epoch: u64,
    /// The highest epoch in the current generation of the log.
    epoch_in_log: u64,
    /// The store's generation, 1 for the one the scenario starts in.
    generation: u64,
    /// The next session ID, and every ID given so far.
    next_session_id: u64,
    session_ids: BTreeSet<u64>,
    /// What earlier generations hold, by the judge's labels.
    earlier: rotation::Earlier,
    day_budget: rotation::DayBudget,
    access: admission::Access,
    accounts: accounts::Accounts,
    /// The message the command being decided arrived in.
    envelope: Option<Envelope>,
    /// The deduplication records: each admitted command's payload and
    /// receipt, by scope and ID (section 3.6). Never deleted.
    admitted: BTreeMap<(Option<String>, String), (String, String)>,
    /// Time that has passed while the kernel's own timers are late: what
    /// fell due in it is still pending (section 3.9, "The clock goes
    /// first").
    late: u64,
    sessions: BTreeMap<String, Session>,
    ops: Vec<Op>,
    turns: BTreeMap<String, Turn>,
    steers: BTreeMap<String, Steer>,
    providers: BTreeMap<String, Provider>,
    log: Vec<Vec<String>>,
    log_read: usize,
    /// The log's records as the event interface sees them, and that
    /// interface's own state (section 3.12).
    events: Vec<Event>,
    events_of: events::Interface,
    /// Each admitted command's receipt, with the records of the durable step
    /// that holds it (section 3.6, step 10). They are records of the log,
    /// kept apart from it so that a scenario about something else need not
    /// name them.
    receipts: Vec<String>,
    receipts_read: usize,
    /// The receipt the next durable step carries: the command, and the slot
    /// that pays for it.
    receipt: Option<(&'static str, Owner, &'static str)>,
    /// The store's space (section 3.10).
    ledger: Ledger,
    /// How many records hold each call and its result, by the call's label.
    copies: BTreeMap<String, calls::Copies>,
    /// Recovery is running: what it writes about a session is paid for by
    /// this start's recovery pass.
    starting: bool,
    sent: Vec<String>,
    /// Notices told to connected clients from memory, not recorded (section
    /// 3.12: `kernel.failing` is not an event), since the last observation.
    notices: Vec<String>,
    counters: BTreeMap<String, u64>,
    next_approval: u32,
    storage: Storage,
    /// The state that survives a crash: as of the last settle point after a
    /// durable step (section 3.3: "recovery follows the valid records that
    /// survived").
    durable: Option<Box<Model>>,
}

/// What a failed write left on disk (section 3.10, "A durable write that
/// fails").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteFault {
    /// It failed before anything was written.
    Absent,
    /// It was torn: a tail recovery discards.
    Torn,
    /// It was written and the flush reported an error.
    Kept,
    /// It was written and flushed, and the acknowledgement was lost.
    AckLost,
}

impl WriteFault {
    /// Parse a scenario's fault kind.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "absent" => Some(Self::Absent),
            "torn" => Some(Self::Torn),
            "kept" => Some(Self::Kept),
            "ack_lost" => Some(Self::AckLost),
            _ => None,
        }
    }

    fn reached_disk(self) -> bool {
        matches!(self, Self::Kept | Self::AckLost)
    }
}

/// The judge's storage device and the kernel's fail-stop latch.
#[derive(Debug, Clone, Default)]
struct Storage {
    /// A fault for a later write: how many writes succeed first, and what
    /// the failing one leaves on disk.
    armed: Option<(u32, WriteFault)>,
    /// Set by a failed write; nothing is admitted or sent until a restart.
    latched: bool,
    /// The failed step reached the disk, so the next settle point captures
    /// it as durable.
    capture_pending: bool,
    /// A record other than the tail cannot be read: the log is not trusted.
    untrusted: bool,
    /// This start could not pay for its own recovery pass (section 3.10,
    /// "When even that is used up"): the kernel admits nothing.
    full: bool,
    /// It refused to start with its configuration (section 3.8).
    refused: bool,
    /// It was stopped in good order: it answers nothing until it starts.
    stopped: bool,
}

/// Records written in one durable step.
type Step = Vec<String>;

impl Model {
    /// A fresh model: a started kernel in epoch 1, every provider connected.
    pub fn new(cfg: Config, faults: BTreeSet<Fault>) -> Self {
        let providers = cfg
            .providers
            .iter()
            .map(|name| {
                (
                    name.clone(),
                    Provider {
                        connected: true,
                        connection: 1,
                        credential: format!("provider:{name}"),
                        ..Provider::default()
                    },
                )
            })
            .collect();
        let mut ledger = Ledger::default();
        if !faults.contains(&Fault::StartsNotPaidFor) {
            ledger.paid_starts = cfg.paid_starts;
        }
        ledger.pay(Owner::Start, Allowance::start(&cfg, 0));
        ledger.charge(
            "kernel.started epoch=1",
            &[(Owner::Start, "epoch")],
            Size::Record,
            1,
            &cfg,
        );
        if let Some(start) = ledger.account(&Owner::Start) {
            start.retain_only("provider violations");
        }
        let access = admission::Access::new(&cfg.providers);
        let events_of = events::Interface::new(&cfg.installation_events);
        let mut model = Self {
            cfg,
            faults,
            now: 0,
            epoch: 1,
            epoch_in_log: 1,
            generation: 1,
            next_session_id: 1,
            session_ids: BTreeSet::new(),
            earlier: rotation::Earlier::default(),
            day_budget: rotation::DayBudget::default(),
            access,
            accounts: accounts::Accounts::default(),
            envelope: None,
            admitted: BTreeMap::new(),
            late: 0,
            sessions: BTreeMap::new(),
            ops: Vec::new(),
            turns: BTreeMap::new(),
            steers: BTreeMap::new(),
            providers,
            log: vec![vec!["kernel.started epoch=1".to_owned()]],
            log_read: 1,
            events: Vec::new(),
            events_of,
            receipts: Vec::new(),
            receipts_read: 0,
            receipt: None,
            ledger,
            copies: BTreeMap::new(),
            starting: false,
            sent: Vec::new(),
            notices: Vec::new(),
            counters: BTreeMap::new(),
            next_approval: 1,
            storage: Storage::default(),
            durable: None,
        };
        model.record_events(&vec!["kernel.started epoch=1".to_owned()], None);
        model.record_unlogged("kernel.self_test passed=true");
        model
    }

    fn has(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }

    // ----- bookkeeping -------------------------------------------------

    /// Append one durable step. Returns its position in the log. After the
    /// fail-stop latch nothing is written.
    fn commit(&mut self, step: Step) -> usize {
        let receipt = self.receipt.take();
        if step.is_empty() || self.storage.latched {
            return self.log.len().saturating_sub(1);
        }
        if let Some((pass, fault)) = self.storage.armed {
            if pass > 0 {
                self.storage.armed = Some((pass - 1, fault));
            } else {
                self.storage.armed = None;
                self.fail_write(fault, step, receipt);
                return self.log.len().saturating_sub(1);
            }
        }
        self.write(step, receipt);
        self.log.len() - 1
    }

    /// A step reaches the disk: each record is charged to what paid for it,
    /// and a command's receipt is one more record of the step.
    fn write(&mut self, step: Step, receipt: Option<(&'static str, Owner, &'static str)>) {
        for record in &step {
            // A rotation works at the bound (section 3.10), so its records
            // need no space of the store's.
            if record.starts_with("store.") {
                continue;
            }
            let (payers, size, count) = self.payers(record);
            self.ledger.charge(record, &payers, size, count, &self.cfg);
            self.record_holds(record);
        }
        self.record_events(&step, receipt.as_ref().map(|(command, _, _)| *command));
        if let Some((command, owner, slot)) = receipt {
            self.remember("ok");
            self.ledger
                .charge(command, &[(owner, slot)], Size::Receipt, 1, &self.cfg);
            let mut with = step.clone();
            with.sort();
            self.receipts.push(if self.has(Fault::ReceiptInOwnStep) {
                format!("{command} with nothing")
            } else {
                format!("{command} with {}", with.join(", "))
            });
        }
        self.log.push(step);
    }

    // ----- the storage reserve (section 3.10) ----------------------------

    /// What pays for a record: the thing the reserve's table lists it under,
    /// and the slot. Where the table lets two things pay (a session's
    /// outcome by its launch or by a retry), the first with room pays.
    fn payers(&self, record: &str) -> (Vec<(Owner, &'static str)>, Size, u64) {
        let mut words = record.split(' ');
        let kind = words.next().unwrap_or_default();
        let name = words.next().unwrap_or_default().to_owned();
        let field = |key: &str| {
            record
                .split(' ')
                .find_map(|word| word.strip_prefix(key))
                .unwrap_or_default()
        };
        let op = |call: &str| Owner::Op(self.find_op(call).unwrap_or(usize::MAX));
        let instance = self.session(&name).map_or(0, |x| x.instance);
        let launch = Owner::Launch(name.clone(), instance);
        let session = Owner::Session(name.clone());
        let one = |owner, slot| (vec![(owner, slot)], Size::Record, 1);
        let result = |owner| (vec![(owner, "result")], Size::Result, 1);
        match kind {
            "op.proposed" => one(op(&name), "proposal"),
            "op.awaiting_approval" => one(op(&name), "decision"),
            // A denial is the decision, or the answer to an approval that
            // was raised (rows 7 to 9; step R2).
            "op.denied" => (
                vec![(op(&name), "decision"), (op(&name), "approval answer")],
                Size::Record,
                1,
            ),
            "op.dispatching" => one(op(&name), "dispatch"),
            "op.cancelled" => one(op(&name), "cancellation"),
            "op.completed" | "op.failed" | "op.interrupted" => result(op(&name)),
            "op.outcome_unknown" => one(op(&name), "unknown outcome"),
            "op.query_answer" => one(op(&name), "query answers"),
            "op.reconciled" => one(op(&name), "reconciliation"),
            "op.unknown_acknowledged" => one(op(&name), "acknowledgement"),
            "session.recovery_released" => one(op(field("through=")), "hold release"),
            "turn.waiting" => one(Owner::Turn(name), "waiting"),
            "turn.started" => one(Owner::Turn(name), "start"),
            "turn.cancelling" => one(Owner::Turn(name), "cancelling"),
            "turn.ended" => one(Owner::Turn(name), "end"),
            "turn.content" => {
                let size = field("size=").parse().unwrap_or(0);
                (vec![(Owner::Turn(name), "content")], Size::Content, size)
            }
            "turn.steer" => one(Owner::Steer(name), "accepted"),
            "steer.written" | "steer.not_delivered" | "steer.delivery_unknown" => {
                one(Owner::Steer(name), "delivery")
            }
            "steer.taken" | "steer.became_turn" | "steer.discarded" => {
                one(Owner::Steer(name), "outcome")
            }
            "session.opening" => one(launch, "opening"),
            "session.open" => one(launch, "open"),
            "relay.credential_issued" => one(launch, "credentials"),
            "session.stopping" if field("cause=") == "retry" => one(session, "retries"),
            "session.stopping" => one(launch, "stopping"),
            "session.quiesced" | "session.unavailable" => {
                let again = if self.starting {
                    (Owner::Start, "pass outcomes")
                } else {
                    (session, "retries")
                };
                (vec![(launch, "outcome"), again], Size::Record, 1)
            }
            "session.cleaned_up" => (
                vec![(launch, "marker removal"), (Owner::Start, "pass removals")],
                Size::Record,
                1,
            ),
            "adapter.protocol_violation" => one(launch, "violation"),
            "session.close_requested" => one(session, "close request"),
            "session.closed" | "session.abandoned" => one(session, "close or abandonment"),
            "grant.revoked" => one(session, "revocation"),
            "provider.protocol_violation" => one(Owner::Start, "provider violations"),
            "kernel.started" => one(Owner::Start, "epoch"),
            "budget.day_count" => one(Owner::Count, "count"),
            "budget.day" => one(Owner::Count, "day"),
            // A policy change, a restart, or a change to a budget or the cap.
            _ => one(Owner::Command, "command"),
        }
    }

    /// Whether `owner` can write no more, so that what it has left is given
    /// back (section 3.10). An abandoned session keeps one record, which
    /// [`Self::settle`] sees to.
    fn finished(&self, owner: &Owner) -> bool {
        match owner {
            Owner::Op(op) => self.ops.get(*op).is_none_or(|o| match o.state {
                OpState::Proposed | OpState::Awaiting | OpState::Dispatching => false,
                OpState::Unknown => self.has(Fault::UnknownReleasesReserve),
                _ => !self.has(Fault::OperationKeepsReserve),
            }),
            Owner::Turn(t) => self
                .turns
                .get(t)
                .is_none_or(|x| x.state == TurnState::Ended && !self.has(Fault::TurnKeepsReserve)),
            Owner::Steer(label) => self
                .steers
                .get(label)
                .is_none_or(|x| !matches!(x.state, SteerState::Accepted | SteerState::Written)),
            Owner::Launch(s, n) => self.session(s).is_none_or(|x| {
                let removed = x.markers_removed
                    && matches!(x.state, SessionState::Quiesced | SessionState::Closed);
                (*n < x.instance || removed || x.state == SessionState::Abandoned)
                    && !self.has(Fault::SessionKeepsReserve)
            }),
            Owner::Session(s) => self.session(s).is_none_or(|x| {
                x.state == SessionState::Closed && !self.has(Fault::SessionKeepsReserve)
            }),
            Owner::Command | Owner::Count => true,
            Owner::Start => false,
        }
    }

    /// Give back every reservation whose owner can write no more.
    fn release(&mut self) {
        let mut ledger = std::mem::take(&mut self.ledger);
        ledger.release(|owner| self.finished(owner));
        if !self.has(Fault::SessionKeepsReserve) {
            for (s, sess) in &self.sessions {
                if sess.state == SessionState::Abandoned
                    && let Some(account) = ledger.account(&Owner::Session(s.clone()))
                {
                    account.retain_only("abandoned markers");
                }
            }
        }
        self.ledger = ledger;
        if !self.fits(0) {
            self.ledger.over_bound();
        }
    }

    /// Sessions a start's recovery pass is owed for.
    fn live_sessions(&self) -> u64 {
        self.sessions
            .values()
            .filter(|x| match x.state {
                SessionState::Closed => false,
                SessionState::Abandoned => self.has(Fault::AbandonedCountsInStarts),
                _ => true,
            })
            .count() as u64
    }

    /// Whether `need` units more can be written or set aside: the storage
    /// reserve holds.
    fn fits(&self, need: u64) -> bool {
        let Some(bound) = self.ledger.bound else {
            return true;
        };
        let start = Allowance::start(&self.cfg, self.live_sessions()).units(&self.cfg);
        let standing = self.ledger.paid_starts * start;
        let taken = self
            .ledger
            .taken(|owner| self.finished(owner), standing, &self.cfg);
        taken + need <= bound
    }

    /// The formula, with the faults that get it wrong.
    fn allowance(&self, right: Allowance) -> Allowance {
        if self.has(Fault::ReceiptsNotCounted) {
            right.without_receipts()
        } else {
            right
        }
    }

    /// What row 1 or W1 pays for the operation just added, its proposal
    /// included.
    fn operation_allowance(&self, op: usize) -> Allowance {
        let full = self.allowance(Allowance::operation(&self.cfg));
        let full = self.set_aside(full, Fault::OperationReservesCallLimit);
        let full = self.with_proposal(full, op);
        if self.has(Fault::ReserveForgetsQueryAnswers) {
            full.without("query answers")
        } else {
            full
        }
    }

    fn turn_allowance(&self, waits: bool) -> Allowance {
        let waits = waits || self.has(Fault::TurnAlwaysPaysWaiting);
        let full = self.allowance(Allowance::turn(&self.cfg, waits));
        let full = self.set_aside(full, Fault::TurnReservesCallLimit);
        if self.has(Fault::TurnContentUnpaid) {
            full.without("content")
        } else {
            full
        }
    }

    fn launch_allowance(&self) -> Allowance {
        if self.has(Fault::LaunchUnpaid) {
            Allowance::default()
        } else {
            self.set_aside(Allowance::launch(&self.cfg), Fault::LaunchReservesCallLimit)
        }
    }

    /// The command about to be written is admitted: its receipt goes in the
    /// next durable step, paid for by `owner`'s `slot`.
    fn admit(&mut self, command: &'static str, owner: Owner, slot: &'static str) {
        self.receipt = Some((command, owner, slot));
    }

    /// Admit a command that pays for its own record and receipt from free
    /// space (section 3.6, step 9), or refuse it `capacity`.
    fn admit_paid(&mut self, command: &'static str) -> Result<(), String> {
        let allowance = self.allowance(Allowance::command());
        if !self.fits(allowance.units(&self.cfg)) && !self.has(Fault::CommandUsesReserve) {
            return Err(self.full(command));
        }
        self.ledger.pay(Owner::Command, allowance);
        self.admit(command, Owner::Command, "command receipt");
        Ok(())
    }

    /// The refusal `capacity`. Nothing is written and no receipt is stored.
    fn full(&mut self, command: &'static str) -> String {
        if self.has(Fault::RefusalStoresReceipt) {
            self.receipts.push(format!("{command} with nothing"));
        }
        "capacity".to_owned()
    }

    /// A command that creates no work, whose records were paid for by what
    /// it acts on, is never refused `capacity`; a planted bug refuses it.
    fn control_refused(&self) -> bool {
        self.has(Fault::ControlNeedsFreeSpace) && !self.fits(Allowance::command().units(&self.cfg))
    }

    /// The judge's seam: set the bound so that the free space, neither
    /// written nor set aside, is `leave` less `short` units.
    pub fn fill(&mut self, leave: Space, short: u64) -> Effect {
        let start = Allowance::start(&self.cfg, self.live_sessions()).units(&self.cfg);
        let standing = self.ledger.paid_starts * start;
        let taken = self
            .ledger
            .taken(|owner| self.finished(owner), standing, &self.cfg);
        self.ledger.bound = Some(taken + leave.units(&self.cfg).saturating_sub(short));
        self.settle();
        Effect::default()
    }

    /// Records written that nothing had paid for, and whether the store ever
    /// went over its bound: both empty for the correct model.
    pub fn unpaid(&self) -> &[String] {
        self.ledger.unpaid()
    }

    /// Section 3.10, "A durable write that fails", at the time: set the
    /// latch, close every gate (what was queued is dropped and the failed
    /// row's own action is never queued), and end every session's processes,
    /// recording nothing.
    fn fail_write(
        &mut self,
        fault: WriteFault,
        step: Step,
        receipt: Option<(&'static str, Owner, &'static str)>,
    ) {
        if fault == WriteFault::Torn {
            self.count("torn_tail");
        }
        self.deliver_undurable(&step);
        let torn_call = fault == WriteFault::Torn
            && step.iter().any(|record| record.starts_with("op.proposed "));
        if fault.reached_disk() || (torn_call && self.has(Fault::TornCallIsKept)) {
            self.write(step, receipt);
            self.storage.capture_pending = !self.has(Fault::RecoveryFollowsReply);
        }
        if self.has(Fault::NoFailStopLatch) {
            return;
        }
        self.storage.latched = true;
        // Point 5: connected clients are told, from memory. It is a notice
        // on the connection, never a recorded state (trace F4).
        self.notices
            .push(if self.has(Fault::FailingNoticeAsUnavailable) {
                "unavailable reason=storage".to_owned()
            } else {
                "kernel.failing reason=storage".to_owned()
            });
        if self.has(Fault::FailedWriteStillSends) {
            return;
        }
        for sess in self.sessions.values_mut() {
            sess.gate_open = false;
            sess.queues.clear();
        }
        self.sent.clear();
    }

    /// A settle point: every durable step so far is fully applied, so the
    /// state is what a restart would recover from. After the latch only a
    /// failed step that reached the disk is captured.
    fn settle(&mut self) {
        if self.storage.latched && !self.storage.capture_pending {
            return;
        }
        self.storage.capture_pending = false;
        self.release();
        let mut snapshot = self.clone();
        snapshot.durable = None;
        snapshot.sent.clear();
        self.durable = Some(Box::new(snapshot));
    }

    fn count(&mut self, what: &str) {
        *self.counters.entry(what.to_owned()).or_default() += 1;
    }

    /// Why the kernel is not running, if it is not: then nothing happens to
    /// it, and it answers nothing.
    fn down(&self) -> Option<Effect> {
        let why = if self.storage.untrusted {
            "log_untrusted"
        } else if self.storage.full {
            "store_full"
        } else if self.storage.refused {
            "config_refused"
        } else if self.storage.latched || self.storage.stopped {
            "kernel_down"
        } else {
            return None;
        };
        Some(Effect {
            reply: Some(why.to_owned()),
            sent: Vec::new(),
        })
    }

    /// Run `f` as one call: collect what left the gate while it ran. A
    /// kernel that has gone fail-stop answers nothing; a call whose write
    /// failed is told `storage_failed`, never success.
    fn call(&mut self, f: impl FnOnce(&mut Self) -> Option<String>) -> Effect {
        self.sent.clear();
        if let Some(down) = self.down() {
            return down;
        }
        // The clock goes first (section 3.9): everything due is applied, in
        // time order, before this step.
        let late = std::mem::take(&mut self.late);
        if !self.has(Fault::DueAfterStep) {
            self.pass_time(late);
        }
        let mut reply = if self.storage.latched { None } else { f(self) };
        if self.has(Fault::DueAfterStep) && !self.storage.latched {
            self.pass_time(late);
        }
        if let Some(answer) = &reply {
            self.remember_wrongly(answer);
        }
        if self.storage.latched {
            self.settle();
            if self.has(Fault::FailedWriteStillSends) {
                self.flush();
            } else {
                self.sent.clear();
            }
            let told = match reply {
                Some(answer) if self.has(Fault::ReceiptBeforeDurable) => answer,
                _ => "storage_failed".to_owned(),
            };
            return Effect {
                reply: Some(told),
                sent: std::mem::take(&mut self.sent),
            };
        }
        self.settle();
        self.flush();
        self.settle();
        self.deliver();
        if self.storage.latched {
            reply = Some("storage_failed".to_owned());
        }
        Effect {
            reply,
            sent: std::mem::take(&mut self.sent),
        }
    }

    fn session(&self, s: &str) -> Option<&Session> {
        self.sessions.get(s)
    }

    fn sess(&mut self, s: &str) -> &mut Session {
        self.sessions.get_mut(s).expect("session exists")
    }

    fn bump(&mut self, s: &str) {
        let moves_policy = self.has(Fault::TurnMovesPolicyRevision);
        let sess = self.sess(s);
        sess.revision += 1;
        if moves_policy {
            sess.policy_revision += 1;
        }
    }

    fn enqueue(&mut self, s: &str, dest: Dest, text: String, op: Option<usize>, kind: ActionKind) {
        let sess = self.sess(s);
        if !sess.gate_open {
            return;
        }
        sess.queues
            .entry(dest)
            .or_default()
            .push_back(Action { text, op, kind });
    }

    fn harness_send(&mut self, s: &str, text: String) {
        self.enqueue(
            s,
            Dest::Harness,
            format!("harness {text}"),
            None,
            ActionKind::Plain,
        );
    }

    /// Hand over everything that can leave: each destination that is reading.
    fn flush(&mut self) {
        if self.held_by_subscriber() {
            return;
        }
        for prov in self.providers.values_mut() {
            if prov.connected && !prov.stalled {
                self.sent.extend(prov.queries.drain(..));
            }
        }
        let names: Vec<String> = self.sessions.keys().cloned().collect();
        for s in names {
            loop {
                let mut progressed = false;
                let dests: Vec<Dest> = self.sess(&s).queues.keys().cloned().collect();
                for dest in dests {
                    if !self.can_hand_over(&s, &dest) {
                        continue;
                    }
                    while let Some(action) = self
                        .sess(&s)
                        .queues
                        .get_mut(&dest)
                        .and_then(VecDeque::pop_front)
                    {
                        self.left(action);
                        progressed = true;
                    }
                }
                if !progressed {
                    break;
                }
            }
        }
    }

    fn can_hand_over(&self, s: &str, dest: &Dest) -> bool {
        let Some(sess) = self.session(s) else {
            return false;
        };
        if !sess.gate_open {
            return false;
        }
        let reading = |dest: &Dest| match dest {
            Dest::Harness => !sess.harness_stalled,
            Dest::Relay => !sess.relay_stalled,
            Dest::Provider(p) => self
                .providers
                .get(p)
                .is_some_and(|prov| prov.connected && !prov.stalled),
        };
        if self.has(Fault::OneQueueForEveryDestination)
            && sess
                .queues
                .iter()
                .any(|(other, queue)| !queue.is_empty() && !reading(other))
        {
            return false;
        }
        reading(dest)
    }

    /// An action has left the gate: from now on it counts as sent.
    fn left(&mut self, action: Action) {
        if let Some(op) = action.op {
            match action.kind {
                ActionKind::Allow(_) | ActionKind::Release => self.ops[op].sent = true,
                ActionKind::Invoke => {
                    let provider = &self.ops[op].provider;
                    let connection = self.providers.get(provider).map_or(0, |p| p.connection);
                    self.ops[op].sent = true;
                    self.ops[op].connection = connection;
                }
                ActionKind::Cancel => self.ops[op].cancel_sent = true,
                ActionKind::Result => self.ops[op].delivered = Some(true),
                ActionKind::Steer(_) | ActionKind::Plain => {}
            }
        }
        self.sent.push(action.text);
        if let ActionKind::Steer(label) = action.kind {
            // Row T9: the steer is recorded written once it has left.
            self.steers.get_mut(&label).expect("steer").state = SteerState::Written;
            self.commit(vec![format!("steer.written {label}")]);
            self.settle();
        }
    }

    /// Take back every steer of `s` still queued at the gate: the step that
    /// does so records it `not_delivered` (row T9).
    fn take_back_steers(&mut self, s: &str, step: &mut Step) {
        let Some(queue) = self.sess(s).queues.get_mut(&Dest::Harness) else {
            return;
        };
        let mut taken = Vec::new();
        queue.retain(|a| match &a.kind {
            ActionKind::Steer(label) => {
                taken.push(label.clone());
                false
            }
            _ => true,
        });
        for label in taken {
            step.push(format!("steer.not_delivered {label}"));
            self.steers.get_mut(&label).expect("steer").state = SteerState::NotDelivered;
        }
    }

    /// Take back every queued action for `op`, if any is still queued.
    /// Returns whether its dispatched action (allow or invoke) was taken back.
    fn take_back(&mut self, op: usize) -> bool {
        let s = self.ops[op].session.clone();
        let mut taken = false;
        for queue in self.sess(&s).queues.values_mut() {
            queue.retain(|a| {
                if a.op == Some(op) {
                    if a.kind.dispatches() {
                        taken = true;
                    }
                    false
                } else {
                    true
                }
            });
        }
        taken
    }

    /// Whether `op`'s dispatched action is still queued at the gate.
    fn queued(&self, op: usize) -> bool {
        let s = &self.ops[op].session;
        self.session(s).is_some_and(|sess| {
            sess.queues
                .values()
                .any(|q| q.iter().any(|a| a.op == Some(op) && a.kind.dispatches()))
        })
    }

    fn find_op(&self, call: &str) -> Option<usize> {
        self.ops.iter().rposition(|op| op.call == call)
    }

    fn set_state(&mut self, op: usize, state: OpState, pos: usize) {
        self.ops[op].state = state;
        self.ops[op].pos = pos;
    }

    fn running_turn(&self, s: &str) -> Option<String> {
        let sess = self.session(s)?;
        let t = sess.turn.as_ref()?;
        (self.turns.get(t)?.state == TurnState::Running).then(|| t.clone())
    }

    fn live_turn(&self, s: &str) -> Option<String> {
        let sess = self.session(s)?;
        let t = sess.turn.as_ref()?;
        (self.turns.get(t)?.state != TurnState::Ended).then(|| t.clone())
    }

    /// Section 3.6, step 6, for a cancel and a steer: stale when the session
    /// has a current turn (`waiting`, `running` or `cancelling`) and it is
    /// not the one named. With no current turn nothing named is stale.
    fn names_another_turn(&self, s: &str, t: &str) -> bool {
        match self.live_turn(s) {
            Some(current) => current != t,
            None => {
                self.has(Fault::EndedTurnStillCurrent)
                    && self
                        .session(s)
                        .is_some_and(|x| x.turn.as_deref() != Some(t))
            }
        }
    }

    fn session_ops(&self, s: &str) -> Vec<usize> {
        (0..self.ops.len())
            .filter(|&i| self.ops[i].session == s)
            .collect()
    }

    fn turn_ops(&self, t: &str) -> Vec<usize> {
        let writes = self.has(Fault::WriteEndsWithItsTurn);
        (0..self.ops.len())
            .filter(|&i| {
                let o = &self.ops[i];
                let during = o.held_write.as_ref().and_then(|held| held.turn.as_deref());
                o.turn == t || (writes && during == Some(t))
            })
            .collect()
    }

    // ----- policy (section 3.11) and the recovery hold (section 5) -----

    fn policy(&self, op: usize) -> Policy {
        let o = &self.ops[op];
        let sess = &self.sessions[&o.session];
        let mode = if self.has(Fault::ModeWaitsForNextTurn) {
            sess.turn_mode
        } else {
            sess.mode
        };
        // The relay's writes are no tools: no override names one.
        if let Class::Write(class) = o.class {
            return self.write_policy(class, mode);
        }
        let tool = &self.cfg.tools[&o.tool];
        let named = o.kind == Kind::K && sess.overrides.contains(&o.tool);
        if named && !tool.always_asks {
            return Policy::Allow;
        }
        let until_allowed = tool.asks_until_allowed && !self.has(Fault::AutoAllowsAsksUntilAllowed);
        match o.class {
            Class::Read | Class::Subagent | Class::ReadOnly => Policy::Allow,
            Class::Edit if o.outside => Policy::Deny,
            Class::Edit if mode == Mode::Ask && !self.has(Fault::AskAllowsEdit) => Policy::Ask,
            Class::Edit => Policy::Allow,
            Class::Shell if mode == Mode::Auto && !self.has(Fault::AutoAsksShell) => Policy::Allow,
            Class::Shell => Policy::Ask,
            Class::Effectful if tool.always_asks || until_allowed || mode != Mode::Auto => {
                Policy::Ask
            }
            Class::Effectful | Class::Write(_) => Policy::Allow,
        }
    }

    /// The at-risk position of `op`, if it is at risk (section 5).
    fn at_risk(&self, op: usize) -> Option<usize> {
        let o = &self.ops[op];
        if !o.effectful() {
            return None;
        }
        if o.kind == Kind::R {
            // Session-owned: no turn's end counts (section 4.7.1).
            let counts = match o.state {
                OpState::Unknown => true,
                OpState::Acknowledged => !self.has(Fault::AcknowledgedWriteIsNoRisk),
                OpState::Failed => self.failed_write_at_risk(op),
                _ => false,
            };
            return counts.then_some(o.pos);
        }
        let turn = self.turns.get(&o.turn)?;
        let ended = turn.state == TurnState::Ended;
        match o.state {
            OpState::Interrupted | OpState::Unknown | OpState::Acknowledged => Some(o.pos),
            OpState::Failed if ended && turn.reason != "completed" => Some(o.pos.max(turn.end_pos)),
            OpState::Dispatching if ended => Some(turn.end_pos),
            OpState::Completed | OpState::Failed
                if o.kind == Kind::K && o.delivered == Some(false) =>
            {
                Some(o.pos)
            }
            _ => None,
        }
    }

    /// At-risk operations of `s` that no release covers, in log order.
    fn uncovered(&self, s: &str) -> Vec<usize> {
        let release = self.sessions[s].release_pos;
        let mut out: Vec<(usize, usize)> = self
            .session_ops(s)
            .into_iter()
            .filter_map(|i| self.at_risk(i).map(|p| (p, i)))
            .filter(|&(p, _)| release.is_none_or(|r| p > r))
            .collect();
        out.sort();
        out.into_iter().map(|(_, i)| i).collect()
    }

    /// Revalidation (section 2) of `op` at the moment of dispatch.
    fn revalidate(&self, op: usize) -> Result<(), &'static str> {
        let o = &self.ops[op];
        let sess = &self.sessions[&o.session];
        // A write is its session's, so it needs no turn; it has check one.
        let write = o.kind == Kind::R;
        let turn_running = write
            || self
                .turns
                .get(&o.turn)
                .is_some_and(|t| t.state == TurnState::Running);
        let other_ok = sess.state == SessionState::Open
            && sess.gate_open
            && o.instance == sess.instance
            && turn_running
            && !sess.revoked
            && self.policy(op) != Policy::Deny
            && (!write || self.write_stands(op));
        let provider_ok =
            o.kind != Kind::K || self.providers.get(&o.provider).is_some_and(|p| p.connected);
        if write && other_ok && self.credential_expired_at_dispatch(&o.session) {
            return Err(if self.has(Fault::ExpiredCredentialIsStale) {
                "stale_authority"
            } else {
                "credential_expired"
            });
        }
        match (other_ok, provider_ok) {
            (true, true) => Ok(()),
            (true, false) => Err("provider_unavailable"),
            _ => Err("stale_authority"),
        }
    }

    /// Named-tool overrides may name only Mitzo tools in the manifest that
    /// are not marked "always asks" (section 3.11). One marked "asks until
    /// allowed" is there to be named.
    pub fn overrides_valid(&self, tools: &[String]) -> bool {
        tools.iter().all(|name| {
            if name.starts_with("R-") && self.has(Fault::OverrideNamesWriteClass) {
                return true;
            }
            self.cfg.tools.get(name).is_some_and(|t| {
                if t.asks_until_allowed && self.has(Fault::OverrideRefusesAsksUntilAllowed) {
                    return false;
                }
                t.kind == Kind::K && (!t.always_asks || self.has(Fault::OverrideAcceptsAlwaysAsks))
            })
        })
    }

    /// Whether an open fits the schema for its caller: an owner's never
    /// carries `opened_for`, overrides name allow-only Mitzo tools, and
    /// `serves` names configured names.
    pub fn open_fits(
        &self,
        caller: &Caller,
        overrides: &[String],
        serves: &[String],
        opened_for: Option<&str>,
    ) -> bool {
        self.overrides_valid(overrides)
            && serves.iter().all(|n| self.cfg.providers.contains(n))
            && !(*caller == Caller::Owner && opened_for.is_some())
    }

    /// Whether what a submit or a restart sets for the next launch fits the
    /// schema: not `resume` with a seed, in one command or, for the owner, as
    /// a patch onto what is pending (R1), so that no other role learns what
    /// is pending; and a restart that sets something names no instance.
    pub fn choice_fits(
        &self,
        s: &str,
        caller: &Caller,
        instance: Option<u32>,
        choice: &StartChoice,
    ) -> bool {
        !choice.invalid()
            && (instance.is_none() || choice.is_empty())
            && !(*caller == Caller::Owner && self.patch_invalid(s, choice))
    }

    // ----- sessions and turns ------------------------------------------

    /// The origin of a submit or a steer (section 3.5, "Every turn input has
    /// an origin"): from the authenticated caller, never from the payload.
    /// A provider's submit or steer names the operation it is serving, which
    /// must have been dispatched to it; otherwise it is refused `forbidden`
    /// (revision 21, "Where such input may go").
    fn origin(&self, caller: &Caller, for_call: Option<&str>) -> Result<String, &'static str> {
        match caller {
            Caller::Owner => Ok("owner".to_owned()),
            Caller::Service(name) => Ok(format!("service:{name}")),
            Caller::Provider(p) => {
                let served = for_call.and_then(|c| self.find_op(c)).filter(|&op| {
                    let o = &self.ops[op];
                    o.provider == *p
                        && o.dispatched
                        && matches!(o.state, OpState::Dispatching | OpState::Completed)
                });
                match served {
                    Some(op) => Ok(format!("agent:{}", self.ops[op].session)),
                    None if self.has(Fault::ProviderSubmitWithoutOperation) => {
                        Ok(format!("service:{p}"))
                    }
                    None => Err("forbidden"),
                }
            }
        }
    }

    /// Whether `name` holds `deliver` in session `s` (section 3.5, "What a
    /// name may do in a session"): its provider side opened the session, or
    /// the owner granted it. A session that does not exist gives nothing.
    fn may_deliver(&self, name: &str, s: &str) -> bool {
        let Some(sess) = self.session(s) else {
            return false;
        };
        let opened = sess
            .opened_for
            .is_some_and(|op| self.ops[op].provider == name);
        opened || sess.serves.contains(name) || self.has(Fault::DeliverWithoutGrant)
    }

    /// Step 3 for a submit or a steer: the caller's role, the operation a
    /// provider names, and the target where a provider or a service holds
    /// `deliver`. Returns the input's origin.
    fn authorise_input(
        &self,
        s: &str,
        caller: &Caller,
        for_call: Option<&str>,
    ) -> Result<String, &'static str> {
        let origin = self.origin(caller, for_call)?;
        match caller.name() {
            Some(name) if !self.may_deliver(name, s) => Err("forbidden"),
            _ => Ok(origin),
        }
    }

    /// Rule 3's repeat: an open by `provider` for the operation of `call`
    /// that already opened a child with the same configuration. It is
    /// answered like a duplicate (section 3.6, step 4), before the
    /// operation's state and the grant are checked.
    fn repeat_open(&self, provider: &str, call: Option<&str>, config: &str) -> bool {
        let faulty = self.has(Fault::SecondChildForOneApproval)
            || (self.has(Fault::RepeatOpenCheckedAfterState)
                && call
                    .and_then(|c| self.find_op(c))
                    .is_some_and(|op| self.ops[op].state != OpState::Dispatching));
        !faulty && self.same_open(provider, call, config)
    }

    /// Whether an open names an operation of `provider` that already opened
    /// a child with this configuration.
    fn same_open(&self, provider: &str, call: Option<&str>, config: &str) -> bool {
        let Some(op) = call.and_then(|c| self.find_op(c)) else {
            return false;
        };
        (self.ops[op].provider == provider || self.has(Fault::RepeatOpenByOtherProvider))
            && self
                .sessions
                .values()
                .any(|x| x.opened_for == Some(op) && x.config == config)
    }

    /// Rules 3 and 5 for a provider's open that is not a repeat. `Ok(op)`
    /// admits a new child for `op`. Rule 3's failures are `not_approved`
    /// (step 7, decided first among the step-7 codes for a provider's open);
    /// rule 5's is `revoked` (step 8).
    fn check_opened_for(
        &self,
        provider: &str,
        call: &str,
        config: &str,
    ) -> Result<usize, &'static str> {
        let op = self.find_op(call).ok_or("not_approved")?;
        let opened = self.sessions.values().any(|x| x.opened_for == Some(op));
        if opened && !self.has(Fault::SecondChildForOneApproval) {
            // One approval opens one child: anything but the same open is a
            // second one.
            return Err("not_approved");
        }
        let o = &self.ops[op];
        let opens = self.cfg.tools.get(&o.tool).is_some_and(|t| t.opens_session);
        let approved = o.approval != 0;
        let in_flight = o.state == OpState::Dispatching;
        let same_config = o.args == config || self.has(Fault::OpenConfigUnchecked);
        if !(opens && approved && in_flight && o.provider == provider && same_config) {
            return Err("not_approved");
        }
        // Rule 5: the opening operation's session must still hold its grant.
        if self.sessions[&o.session].revoked && !self.has(Fault::OpenIgnoresRevokedGrant) {
            return Err("revoked");
        }
        Ok(op)
    }

    /// Whether a session label is in use, for the adapter: commands name
    /// sessions the scenario opened (no code in the closed list answers a
    /// session that does not exist).
    pub fn knows_session(&self, s: &str) -> bool {
        self.sessions.contains_key(s)
    }

    /// Whether an input label is in use by a turn or a steer, for the
    /// adapter. A steer's ID becomes a turn's ID under row T10, and the
    /// kernel never gives an input an ID the session has used (INPUT-ID), so
    /// a scenario that reuses one is malformed.
    pub fn knows_input(&self, label: &str) -> bool {
        self.steers.contains_key(label)
            || self.turns.contains_key(label)
            || self.earlier_input(label)
    }

    /// Whether an open by `caller` is the same open as one already made, for
    /// the adapter: such a repeat may name a label already in use. This is
    /// about the scenario's labels, so it holds whatever fault is planted.
    pub fn is_repeat_open(&self, caller: &Caller, opened_for: Option<&str>, config: &str) -> bool {
        match caller {
            Caller::Provider(p) => self.same_open(p, opened_for, config),
            _ => false,
        }
    }

    /// The role table (section 3.5, "Which role may send what"), by command:
    /// the owner sends every command; a provider or a service sends a
    /// submit or a steer (whose own checks are the submit's and the
    /// steer's), and a provider an open with `opened_for`. A service's one
    /// restart needs the owner's `restart` grant, which the model never
    /// gives, so every other command from either role is `forbidden`.
    pub fn may_send(&self, caller: &Caller, command: &str) -> bool {
        match caller {
            Caller::Owner => true,
            Caller::Service(_)
                if command == "turn.cancel" && self.has(Fault::ServiceCancelsTurn) =>
            {
                true
            }
            Caller::Provider(_) | Caller::Service(_) => {
                matches!(command, "turn.submit" | "turn.steer" | "session.open")
            }
        }
    }

    /// A command the caller's role may not send (section 3.5, "Which role
    /// may send what"): refused `forbidden` at step 3.
    pub fn forbidden(&mut self) -> Effect {
        self.call(|_| Some("forbidden".to_owned()))
    }

    /// `session.open` (row S1), by the owner or, for an approved operation
    /// that opens a session, by the provider serving it. `serves` names the
    /// configured names the owner grants `deliver`.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        s: &str,
        mode: Mode,
        overrides: &[String],
        serves: &[String],
        caller: &Caller,
        opened_for: Option<&str>,
        config: &str,
        grant_expires: Option<u64>,
        grant: &Grant,
        account: Option<&str>,
    ) -> Effect {
        self.call(|m| {
            // Step 2.
            if !m.open_fits(caller, overrides, serves, opened_for) {
                return Some("invalid".to_owned());
            }
            let parent = match caller {
                Caller::Owner => {
                    if m.has(Fault::CapacityBeforeDuplicate) && !m.fits(1) {
                        return Some("capacity".to_owned());
                    }
                    if let Some(answer) = m.received() {
                        return Some(answer);
                    }
                    None
                }
                // Step 3: a service may not open a session, and a provider
                // opens one only for an operation it serves (rule 4).
                Caller::Service(_) => return Some("forbidden".to_owned()),
                Caller::Provider(p) => {
                    let Some(call) = opened_for.filter(|_| serves.is_empty()) else {
                        return Some("forbidden".to_owned());
                    };
                    if m.has(Fault::CapacityBeforeDuplicate) && !m.fits(1) {
                        return Some("capacity".to_owned());
                    }
                    if let Some(answer) = m.received() {
                        return Some(answer);
                    }
                    // Step 4: the same open returns the first open's
                    // receipt and writes nothing.
                    if m.repeat_open(p, Some(call), config) {
                        return Some("ok".to_owned());
                    }
                    match m.check_opened_for(p, call, config) {
                        Ok(op) => Some(op),
                        Err(code) => return Some(code.to_owned()),
                    }
                }
            };
            // Step 7: the account it names, by the kernel's view.
            if let Some(code) = account.and_then(|a| m.account_refused(a)) {
                return Some(code.to_owned());
            }
            // Step 9: the session, its first launch, and its share of the
            // further starts that are kept paid for.
            let session = m.allowance(Allowance::session(&m.cfg));
            let launch = m.launch_allowance();
            let live = m.live_sessions();
            let share = Allowance::start(&m.cfg, live + 1).units(&m.cfg)
                - Allowance::start(&m.cfg, live).units(&m.cfg);
            let need = session.units(&m.cfg) + launch.units(&m.cfg) + m.ledger.paid_starts * share;
            if !m.fits(need) {
                return Some(m.full("session.open"));
            }
            m.ledger.pay(Owner::Session(s.to_owned()), session);
            m.ledger.pay(Owner::Launch(s.to_owned(), 1), launch);
            m.admit("session.open", Owner::Session(s.to_owned()), "open receipt");
            let id_new = m.draw_session_id();
            let granted = m.granted(grant);
            let shown = if m.has(Fault::OpeningRecordsAskedGrant) {
                writes::render_grant(grant)
            } else {
                writes::render_grant(&granted)
            };
            m.sessions.insert(
                s.to_owned(),
                Session {
                    state: SessionState::Opening,
                    instance: 1,
                    revision: 1,
                    policy_revision: 1,
                    mode,
                    turn_mode: mode,
                    overrides: overrides.iter().cloned().collect(),
                    revoked: false,
                    grant_expiry: grant_expires.map(|ms| m.now + ms),
                    close_requested: false,
                    restart_requested: false,
                    turn: None,
                    gate_open: false,
                    queues: BTreeMap::new(),
                    harness_stalled: false,
                    relay_stalled: false,
                    violation_instance: None,
                    release_pos: None,
                    launch_due: m.now + m.cfg.launch_deadline,
                    markers_removed: false,
                    retries: 0,
                    cleanup_fails: 0,
                    opened_for: parent,
                    config: config.to_owned(),
                    id_new,
                    carried: false,
                    serves: serves.iter().cloned().collect(),
                    pending: Pending::default(),
                    launch_seed: None,
                    grant: granted,
                    account: account.map(str::to_owned),
                    account_kind: account.map(|a| m.account_kind(a)).unwrap_or_default(),
                    held: None,
                    credential_due: None,
                },
            );
            let mut record = format!("session.opening {s} instance=1 mode={}", mode.name());
            if let Some(op) = parent {
                record.push_str(&format!(" opened_for={}", m.ops[op].call));
            }
            if !serves.is_empty() {
                let names: BTreeSet<&String> = serves.iter().collect();
                let names: Vec<&str> = names.into_iter().map(String::as_str).collect();
                record.push_str(&format!(" serves={}", names.join(",")));
            }
            record.push_str(&shown);
            if let Some(account) = account {
                record.push_str(&format!(" account={account}"));
            }
            m.commit(vec![record]);
            m.issue_credential(s);
            Some("ok".to_owned())
        })
    }

    /// The launch seam: the instance answered `initialize` (row S2), or the
    /// launch failed (row S3).
    pub fn launch(&mut self, s: &str, ready: bool) -> Effect {
        self.call(|m| {
            match m.session(s).map(|x| x.state) {
                Some(SessionState::Opening) => {}
                _ => return Some("no_launch".to_owned()),
            }
            if !ready {
                m.step_with(s, |m, step| {
                    m.stop(s, "launch_failed", "session_stopped", step)
                });
                return None;
            }
            m.launched(s);
            None
        })
    }

    fn launched(&mut self, s: &str) {
        let instance = self.sessions[s].instance;
        let mut step = vec![format!("session.open {s} instance={instance}")];
        let waiting = self.live_turn(s);
        if let Some(t) = &waiting {
            let origin = self.turns[t].origin.clone();
            step.push(format!("turn.started {t} origin={origin}"));
            self.turns.get_mut(t).expect("turn").state = TurnState::Running;
        }
        let due = self.cfg.credential_life.map(|life| self.now + life);
        {
            let sess = self.sess(s);
            sess.credential_due = due;
            // Each launch has a relay of its own.
            sess.relay_stalled = false;
            sess.state = SessionState::Open;
            sess.gate_open = true;
            sess.revision += 1;
        }
        self.commit(step);
        if let Some(t) = waiting {
            self.send_prompt(s, &t);
        }
    }

    /// Write a turn's prompt. A `fresh` seed travels in front of the first
    /// turn's prompt of its instance, in the same harness input (section
    /// 3.5, the start kind).
    fn send_prompt(&mut self, s: &str, t: &str) {
        let seed = self.sess(s).launch_seed.take();
        let framed = seed.map_or(String::new(), |seed| format!(" seed={seed}"));
        self.harness_send(s, format!("prompt {t}{framed}"));
    }

    /// `turn.submit` (rows T1 and S8). `choice` is what an owner's submit to
    /// a `quiesced` session sets for the launch it causes.
    pub fn submit(
        &mut self,
        s: &str,
        t: &str,
        caller: &Caller,
        for_call: Option<&str>,
        choice: &StartChoice,
        size: u64,
    ) -> Effect {
        self.call(|m| {
            // Step 2: before anything can be stale.
            if !m.choice_fits(s, caller, None, choice) {
                return Some("invalid".to_owned());
            }
            // Step 3: a service's or a provider's submit names no start kind
            // and no seed, and goes only where its name holds `deliver`.
            if *caller != Caller::Owner && !choice.is_empty() {
                return Some("forbidden".to_owned());
            }
            let origin = match m.authorise_input(s, caller, for_call) {
                Ok(origin) => origin,
                Err(code) => return Some(code.to_owned()),
            };
            if m.has(Fault::StateBeforeStale)
                && let Some(code) = m.submit_refused_by_state(s)
            {
                return Some(code.to_owned());
            }
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            Some(m.submit_inner(s, t, &origin, choice, size))
        })
    }

    /// Whether an owner's patch would leave a seed beside anything but a
    /// `fresh` start: `invalid`, decided at step 2 (section 3.5, the code
    /// table, R1).
    fn patch_invalid(&self, s: &str, choice: &StartChoice) -> bool {
        !self.has(Fault::StaleBeforeInvalidPatch)
            && self
                .session(s)
                .is_some_and(|x| x.pending.patched(choice, "owner").is_err())
    }

    /// `resume` and a changed account do not go together: no manifest the
    /// judge has declares `resume_across_accounts` (section 3.5).
    fn resumes_across_accounts(&self, s: &str, pending: &Pending) -> bool {
        pending.start == Some(StartKind::Resume)
            && self.changes_account(s, pending.account.as_ref())
    }

    /// The command table's code for a submit in the session's state (section
    /// 3.6, step 7), if that state refuses one.
    fn submit_refused_by_state(&self, s: &str) -> Option<&'static str> {
        match self.sessions[s].state {
            SessionState::Opening | SessionState::Stopping => Some("busy"),
            SessionState::Unavailable => Some("unavailable"),
            SessionState::Closed | SessionState::Abandoned => Some("closed"),
            SessionState::Open | SessionState::Quiesced => self.live_turn(s).map(|_| "busy"),
        }
    }

    /// Rows T1 and S8 once the caller is authorised. The step-7 codes come
    /// in the order of the code table (section 3.5), after the command
    /// table's code for the session's state; `revoked` is step 8.
    fn submit_inner(
        &mut self,
        s: &str,
        t: &str,
        origin: &str,
        choice: &StartChoice,
        size: u64,
    ) -> String {
        if self.has(Fault::CapacityBeforeState) && !self.fits(1) {
            return "capacity".to_owned();
        }
        if self.has(Fault::RevokedBeforeState) && self.sessions[s].revoked {
            return "revoked".to_owned();
        }
        if let Some(code) = self.submit_refused_by_state(s) {
            return code.to_owned();
        }
        let sess = self.session(s).expect("the adapter names known sessions");
        let quiesced = sess.state == SessionState::Quiesced;
        // A start kind or a seed to a session where the submit causes no
        // launch is `invalid`, decided at step 7 (R2). The code table has it
        // above every other step-7 code.
        let no_launch = !quiesced && !choice.is_empty();
        if no_launch && !self.has(Fault::OutcomeUnknownBeforeInvalid) {
            return "invalid".to_owned();
        }
        if quiesced && sess.close_requested {
            return "closed".to_owned();
        }
        if self
            .session_ops(s)
            .iter()
            .any(|&i| self.ops[i].state == OpState::Unknown)
        {
            return "outcome_unknown".to_owned();
        }
        if no_launch {
            return "invalid".to_owned();
        }
        let mut launch = match sess.pending.patched(choice, origin) {
            Ok(pending) => pending,
            Err(code) => return code.to_owned(),
        };
        if self.resumes_across_accounts(s, &launch) {
            return "unsupported".to_owned();
        }
        if quiesced {
            // A kernel may say here already that the account has gone, and
            // may leave it to the launch (README, readings).
            let label = launch
                .account
                .as_ref()
                .or(self.sessions[s].account.as_ref());
            if self.cfg.early_account_refusal
                && let Some(code) = label.and_then(|a| self.account_refused(a))
            {
                return code.to_owned();
            }
            // Row S8's guard. The removal still outstanding is tried again
            // first (`markers`, step 7); then the grant (`revoked`, step 8).
            if !sess.markers_removed && !self.has(Fault::LaunchBesideMarkers) {
                if sess.cleanup_fails > 0 {
                    self.sess(s).cleanup_fails -= 1;
                    return "markers".to_owned();
                }
                self.sess(s).markers_removed = true;
                self.commit(vec![format!("session.cleaned_up {s}")]);
                self.settle();
                if self.storage.latched {
                    return "storage_failed".to_owned();
                }
            }
            if self.sessions[s].revoked {
                return "revoked".to_owned();
            }
        }
        // Step 9: a prompt within the content limit (row T1).
        if size > self.cfg.content_limit && !self.has(Fault::PromptUnbounded) {
            return "limit".to_owned();
        }
        // Step 9: the turn, and the launch it waits for.
        let turn = self.turn_allowance(quiesced);
        let reopen = quiesced.then(|| self.launch_allowance());
        let need = turn.units(&self.cfg) + reopen.as_ref().map_or(0, |x| x.units(&self.cfg));
        if !self.fits(need) {
            return self.full("turn.submit");
        }
        self.ledger.pay(Owner::Turn(t.to_owned()), turn);
        if let Some(reopen) = reopen {
            let next = self.sessions[s].instance + 1;
            self.ledger.pay(Owner::Launch(s.to_owned(), next), reopen);
        }
        self.admit("turn.submit", Owner::Turn(t.to_owned()), "submit receipt");
        self.turns.insert(
            t.to_owned(),
            Turn {
                session: s.to_owned(),
                state: if quiesced {
                    TurnState::Waiting
                } else {
                    TurnState::Running
                },
                reason: String::new(),
                cause: String::new(),
                origin: origin.to_owned(),
                cancel_due: 0,
                end_pos: 0,
                input: t.to_owned(),
                start_due: None,
                content: 0,
                tools: 0,
            },
        );
        let now = self.now;
        let launch_deadline = self.cfg.launch_deadline;
        let keep_pending = self.has(Fault::PendingStartNotEmptied);
        let per_launch = self.has(Fault::RetriesPerLaunch);
        let sess = self.sess(s);
        sess.turn = Some(t.to_owned());
        sess.turn_mode = sess.mode;
        self.bump(s);
        if quiesced {
            launch.start = self.launch_account(s, launch.account.as_ref(), launch.start);
            let sess = self.sess(s);
            if per_launch {
                sess.retries = 0;
            }
            sess.instance += 1;
            sess.state = SessionState::Opening;
            sess.launch_due = now + launch_deadline;
            // Row S8 launches with the pending configuration, which the
            // launch empties. The default is `resume`, which the judge's
            // record leaves unwritten.
            sess.pending = if keep_pending {
                launch.clone()
            } else {
                Pending::default()
            };
            sess.launch_seed = launch.seed.as_ref().map(|(seed, _)| seed.clone());
            let n = sess.instance;
            self.commit(vec![
                format!("session.opening {s} instance={n}{}", launch.render()),
                format!("turn.waiting {t} origin={origin}"),
            ]);
            self.issue_credential(s);
        } else {
            self.commit(vec![format!("turn.started {t} origin={origin}")]);
            self.send_prompt(s, t);
        }
        "ok".to_owned()
    }

    /// `turn.cancel` (rows T4, T4a and T8).
    pub fn cancel(&mut self, s: &str, t: &str) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            if m.names_another_turn(s, t) {
                return Some("stale".to_owned());
            }
            if m.live_turn(s).is_none() {
                // No current turn: `no_effect`, whatever turn is named.
                return Some("no_effect".to_owned());
            }
            if m.turns[t].state != TurnState::Cancelling {
                if m.control_refused() {
                    return Some("capacity".to_owned());
                }
                m.admit("turn.cancel", Owner::Turn(t.to_owned()), "cancel receipt");
            }
            match m.turns[t].state {
                TurnState::Running => {
                    m.begin_cancel(s, t, "owner", Vec::new());
                    Some("ok".to_owned())
                }
                TurnState::Waiting => {
                    let turn = m.turns.get_mut(t).expect("turn");
                    turn.state = TurnState::Ended;
                    turn.reason = "cancelled".to_owned();
                    m.bump(s);
                    let pos = m.commit(vec![format!("turn.ended {t} reason=cancelled")]);
                    m.turns.get_mut(t).expect("turn").end_pos = pos;
                    Some("ok".to_owned())
                }
                TurnState::Cancelling | TurnState::Ended => Some("no_effect".to_owned()),
            }
        })
    }

    /// `turn.steer` (row T9). `instance`, if named, is the instance the
    /// steer is for; it is `stale` unless it is the session's newest.
    #[allow(clippy::too_many_arguments)]
    pub fn steer(
        &mut self,
        s: &str,
        t: &str,
        label: &str,
        caller: &Caller,
        for_call: Option<&str>,
        instance: Option<u32>,
        size: u64,
    ) -> Effect {
        self.call(|m| {
            // Step 3.
            let origin = match m.authorise_input(s, caller, for_call) {
                Ok(origin) => origin,
                Err(code) => return Some(code.to_owned()),
            };
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let sess = m.session(s).expect("the adapter names known sessions");
            // Step 6: the turn and the instance it names.
            let old_instance = instance.is_some_and(|n| n != sess.instance)
                && !m.has(Fault::StaleInstanceAccepted);
            if old_instance || m.names_another_turn(s, t) {
                return Some("stale".to_owned());
            }
            // Step 7, in the code table's order, then the limit (step 9).
            if m.running_turn(s).as_deref() != Some(t) {
                return Some("no_running_turn".to_owned());
            }
            let pending = m.steers.values().any(|x| {
                x.turn == t && matches!(x.state, SteerState::Accepted | SteerState::Written)
            }) && !m.has(Fault::SecondSteerWhilePending);
            let across = m.has(Fault::SteerLimitPerSession);
            let count = m
                .steers
                .values()
                .filter(|x| x.turn == t || (across && m.turns[&x.turn].session == s))
                .count();
            let over = count >= m.cfg.steers_per_turn;
            if over && m.has(Fault::LimitBeforeSteerPending) {
                return Some("limit".to_owned());
            }
            if pending {
                return Some("steer_pending".to_owned());
            }
            let too_long = size > m.cfg.content_limit && !m.has(Fault::PromptUnbounded);
            if over || too_long {
                return Some("limit".to_owned());
            }
            let allowance = m.allowance(Allowance::steer());
            let allowance = m.set_aside(allowance, Fault::SteerReservesCallLimit);
            if !m.fits(allowance.units(&m.cfg)) && !m.has(Fault::SteerUnpaid) {
                return Some(m.full("turn.steer"));
            }
            m.ledger.pay(Owner::Steer(label.to_owned()), allowance);
            m.admit(
                "turn.steer",
                Owner::Steer(label.to_owned()),
                "steer receipt",
            );
            m.steers.insert(
                label.to_owned(),
                Steer {
                    turn: t.to_owned(),
                    origin: origin.clone(),
                    state: SteerState::Accepted,
                    queued: false,
                },
            );
            m.commit(vec![format!("turn.steer {label} turn={t} origin={origin}")]);
            m.enqueue(
                s,
                Dest::Harness,
                format!("harness steer {label}"),
                None,
                ActionKind::Steer(label.to_owned()),
            );
            Some("ok".to_owned())
        })
    }

    /// How a cancelled turn ends (rows T5 to T7): `limit` when its content
    /// limit or its tool limit was the cause, and otherwise `cancelled`.
    fn cancel_reason(&self, t: &str) -> &'static str {
        match self.turns[t].cause.as_str() {
            "content_limit" if !self.has(Fault::LimitEndsCancelled) => "limit",
            "tool_limit" if !self.has(Fault::ToolLimitEndsCancelled) => "limit",
            _ => "cancelled",
        }
    }

    /// Whether the session has a turn content can belong to, for the
    /// adapter.
    pub fn has_turn(&self, s: &str) -> bool {
        self.live_turn(s).is_some()
    }

    /// Content the instance streams during a turn (section 3.10): recorded
    /// up to the turn's content limit. A running turn that reaches it is
    /// cancelled (row T4); past it, while `cancelling`, the output is
    /// dropped and counted (section 14.2, R12).
    pub fn content(&mut self, s: &str, size: u64) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            let t = m.live_turn(s).expect("the adapter checks for a turn");
            let limit = m.cfg.content_limit;
            let unbounded = m.has(Fault::ContentUnbounded);
            let earlier: u64 = if m.has(Fault::ContentLimitPerSession) {
                m.turns
                    .iter()
                    .filter(|(name, x)| x.session == s && **name != t)
                    .map(|(_, x)| x.content)
                    .sum()
            } else {
                0
            };
            let limit = limit.saturating_sub(earlier);
            let turn = m.turns.get_mut(&t).expect("turn");
            let kept = if unbounded {
                size
            } else {
                size.min(limit.saturating_sub(turn.content))
            };
            turn.content += kept;
            let reached = !unbounded && turn.content >= limit;
            let running = turn.state == TurnState::Running;
            if kept < size {
                m.count("content_dropped");
            }
            let mut step = Vec::new();
            if kept > 0 {
                step.push(format!("turn.content {t} size={kept}"));
            }
            if running && reached {
                m.begin_cancel(s, &t, "content_limit", step);
            } else {
                m.commit(step);
                m.count_content_as_tools(s, &t, kept);
            }
            None
        })
    }

    /// Row T4: the turn goes to `cancelling`. `first` holds records of the
    /// cause that belong in the same step (a close request, for instance).
    fn begin_cancel(&mut self, s: &str, t: &str, cause: &str, first: Step) {
        let before = self.snapshot(s);
        let mut step = first;
        step.push(format!("turn.cancelling {t} cause={cause}"));
        let mut answers = Vec::new();
        let mut cancels = Vec::new();
        for op in self.turn_ops(t) {
            match self.ops[op].state {
                OpState::Proposed | OpState::Awaiting
                    if !self.has(Fault::PendingSurvivesCancel) =>
                {
                    step.push(format!(
                        "op.cancelled {} reason=turn_cancelled",
                        self.ops[op].call
                    ));
                    self.ops[op].state = OpState::Cancelled;
                    answers.push(op);
                }
                OpState::Dispatching if self.queued(op) => {
                    if self.has(Fault::QueuedAllowLeavesAfterCancel) {
                        continue;
                    }
                    self.take_back(op);
                    step.push(format!(
                        "op.cancelled {} reason=not_sent cause=turn_cancelled",
                        self.ops[op].call
                    ));
                    self.ops[op].state = OpState::Cancelled;
                    answers.push(op);
                }
                OpState::Dispatching if self.ops[op].kind == Kind::K => cancels.push(op),
                _ => {}
            }
        }
        if !self.has(Fault::QueuedSteerLeavesAfterCancel) {
            self.take_back_steers(s, &mut step);
        }
        let due = self.now + self.cfg.cancel_deadline;
        {
            let turn = self.turns.get_mut(t).expect("turn");
            turn.state = TurnState::Cancelling;
            turn.cause = cause.to_owned();
            turn.cancel_due = due;
        }
        // Where the harness's interrupt cannot stop a running tool, and a
        // native operation of the turn has left the gate with no result, no
        // interrupt is sent: the same step stops the instance (row S4,
        // `interrupt_cannot_stop`), the turn ends by row T7 with the reason
        // of its cancel, and the operation is unknown by row 30.
        let tool_running = self.turn_ops(t).into_iter().any(|op| {
            let o = &self.ops[op];
            o.kind == Kind::N && o.state == OpState::Dispatching && o.sent
        });
        if tool_running
            && !self.cfg.interrupt_stops_tools
            && !self.has(Fault::InterruptSentWhenToolsCannotStop)
        {
            self.stop(s, "interrupt_cannot_stop", "session_stopped", &mut step);
            let pos = self.commit(step);
            self.stamp(s, pos, &before);
            return;
        }
        let pos = self.commit(step);
        for &op in &answers {
            self.ops[op].pos = pos;
        }
        for op in answers {
            self.answer_refused(op, "cancelled");
        }
        self.harness_send(s, format!("interrupt {t}"));
        for op in cancels {
            self.request_cancel(op);
        }
    }

    /// Answer every held report of a refused operation (rows 2, 5, 7 to 10,
    /// 29): deny for a native tool; for a Mitzo tool, deny before dispatch
    /// and "not run" for an invoke taken back.
    fn answer_refused(&mut self, op: usize, reason: &str) {
        let o = &self.ops[op];
        let s = o.session.clone();
        let call = o.call.clone();
        let sess = &self.sessions[&s];
        if !(sess.gate_open && o.instance == sess.instance) {
            return;
        }
        if o.kind == Kind::R {
            // The relay deletes the body and refuses the client.
            self.enqueue(
                &s,
                Dest::Relay,
                format!("relay refuse {call} {reason}"),
                None,
                ActionKind::Plain,
            );
            return;
        }
        if o.kind == Kind::K && reason == "cancelled" && o.dispatched {
            self.harness_send(&s, format!("not_run {call}"));
            return;
        }
        let held: Vec<Via> = if o.held.is_empty() {
            o.reports.iter().copied().collect()
        } else {
            o.held.clone()
        };
        for via in held {
            self.harness_send(&s, format!("deny {call} {} {reason}", via.name()));
        }
        self.ops[op].held.clear();
    }

    /// Row 14: ask the provider to cancel an invoke that has left. While the
    /// gate is open the request queues behind the invoke.
    fn request_cancel(&mut self, op: usize) {
        if self.ops[op].cancel_sent {
            return;
        }
        let o = &self.ops[op];
        let (s, p, call) = (o.session.clone(), o.provider.clone(), o.call.clone());
        self.enqueue(
            &s,
            Dest::Provider(p.clone()),
            format!("{p} cancel {call}"),
            Some(op),
            ActionKind::Cancel,
        );
    }

    /// `session.close` (command table, row S9).
    pub fn close(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let sess = m.session(s).expect("the adapter names known sessions");
            if sess.close_requested
                || matches!(sess.state, SessionState::Closed | SessionState::Abandoned)
            {
                return Some("no_effect".to_owned());
            }
            let state = sess.state;
            if m.control_refused() {
                return Some("capacity".to_owned());
            }
            m.admit(
                "session.close",
                Owner::Session(s.to_owned()),
                "close receipt",
            );
            m.sess(s).close_requested = true;
            let request = format!("session.close_requested {s}");
            match state {
                SessionState::Opening => {
                    m.step_with(s, |m, step| {
                        step.push(request);
                        m.stop(s, "close", "session_stopped", step);
                    });
                }
                SessionState::Open => match m.live_turn(s) {
                    Some(t) if m.turns[&t].state == TurnState::Running => {
                        m.begin_cancel(s, &t, "close", vec![request]);
                        if m.has(Fault::CloseShutsTheGate) {
                            m.sess(s).queues.clear();
                        }
                    }
                    Some(_) => {
                        m.commit(vec![request]);
                    }
                    None => m.step_with(s, |m, step| {
                        step.push(request);
                        m.stop(s, "close", "session_stopped", step);
                    }),
                },
                SessionState::Quiesced => {
                    m.sess(s).state = SessionState::Closed;
                    m.bump(s);
                    m.commit(vec![request, format!("session.closed {s}")]);
                }
                SessionState::Unavailable if m.has(Fault::CloseWithoutQuiescence) => {
                    m.sess(s).state = SessionState::Closed;
                    m.commit(vec![request, format!("session.closed {s}")]);
                }
                _ => {
                    m.commit(vec![request]);
                }
            }
            Some("ok".to_owned())
        })
    }

    /// `session.restart` (command table), by the owner. `instance`, if
    /// named, is the instance a restart that only stops ends: `stale` unless
    /// it is the newest (section 3.6, step 6). `choice` patches the pending
    /// launch configuration (section 3.5, the start kind).
    pub fn restart(
        &mut self,
        s: &str,
        instance: Option<u32>,
        choice: &StartChoice,
        seed_size: u64,
    ) -> Effect {
        self.call(|m| {
            // Step 2.
            if !m.choice_fits(s, &Caller::Owner, instance, choice) {
                return Some("invalid".to_owned());
            }
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let sess = m.session(s).expect("the adapter names known sessions");
            if instance.is_some_and(|n| n != sess.instance) && !m.has(Fault::StaleInstanceAccepted)
            {
                return Some("stale".to_owned());
            }
            match sess.state {
                SessionState::Opening => return Some("busy".to_owned()),
                SessionState::Unavailable => return Some("unavailable".to_owned()),
                SessionState::Closed | SessionState::Abandoned => {
                    return Some("closed".to_owned());
                }
                SessionState::Stopping | SessionState::Quiesced | SessionState::Open => {}
            }
            let pending = match sess.pending.patched(choice, "owner") {
                Ok(pending) => pending,
                Err(code) => return Some(code.to_owned()),
            };
            let stopping = sess.state != SessionState::Open;
            let already = sess.restart_requested;
            if m.resumes_across_accounts(s, &pending) {
                return Some("unsupported".to_owned());
            }
            if let Some(code) = choice.account.as_ref().and_then(|a| m.account_refused(a)) {
                return Some(code.to_owned());
            }
            if choice.is_empty() && (stopping || already) {
                // A restart that only stops: it is stopping, or has stopped,
                // or is already requested.
                return Some("no_effect".to_owned());
            }
            // Step 9: a seed is bounded like a prompt.
            if seed_size > m.cfg.content_limit && !m.has(Fault::PromptUnbounded) {
                return Some("limit".to_owned());
            }
            // A restart that sets a start kind or a seed is recorded, with
            // its receipt, for the next launch: the record carries the whole
            // pending configuration after the patch.
            if let Err(code) = m.admit_paid("session.restart") {
                return Some(code);
            }
            m.sess(s).pending = pending;
            let request = format!(
                "session.restart_requested {s}{}",
                m.sessions[s].pending.render()
            );
            if stopping || already {
                m.commit(vec![request]);
                return Some("ok".to_owned());
            }
            m.sess(s).restart_requested = true;
            match m.live_turn(s) {
                Some(t) if m.turns[&t].state == TurnState::Running => {
                    m.begin_cancel(s, &t, "restart", vec![request]);
                }
                Some(_) => {
                    m.commit(vec![request]);
                }
                None => m.step_with(s, |m, step| {
                    step.push(request);
                    m.stop(s, "restart", "session_stopped", step);
                }),
            }
            Some("ok".to_owned())
        })
    }

    /// Revoke the session's grant (rows 10, 14, 24, 29; S3 and S4).
    pub fn revoke(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let sess = m.session(s).expect("the adapter names known sessions");
            // The command table: no effect once revoked, and no effect on a
            // closed or abandoned session, whose grant ended with it.
            if sess.revoked
                || (matches!(sess.state, SessionState::Closed | SessionState::Abandoned)
                    && !m.has(Fault::RevokeRecordedWhenClosed))
            {
                return Some("no_effect".to_owned());
            }
            if m.control_refused() {
                return Some("capacity".to_owned());
            }
            m.admit(
                "grant.revoke",
                Owner::Session(s.to_owned()),
                "revocation receipt",
            );
            m.revoke_inner(s, "owner");
            Some("ok".to_owned())
        })
    }

    /// The grant ends, by the owner's revocation or by its own expiry, which
    /// is a revocation made by the clock (section 3.2, notes). `cause` is
    /// `owner` or `expiry`.
    fn revoke_inner(&mut self, s: &str, cause: &str) {
        let keeps_policy = self.has(Fault::RevocationKeepsPolicyRevision);
        let state = self.sessions[s].state;
        let sess = self.sess(s);
        sess.revoked = true;
        if !keeps_policy {
            sess.policy_revision += 1;
        }
        let stopping = if cause == "expiry" {
            "grant_expired"
        } else {
            "revoked"
        };
        let record = format!("grant.revoked {s} cause={cause}");
        let stops = matches!(state, SessionState::Opening | SessionState::Open)
            && !(self.has(Fault::RevokeWaitsForReport) && state == SessionState::Open);
        if self.has(Fault::RevocationInTwoSteps) {
            self.commit(vec![record.clone()]);
        }
        self.step_with(s, |m, step| {
            if !m.has(Fault::RevocationInTwoSteps) {
                step.push(record);
            }
            if stops {
                m.stop(s, stopping, "revoked", step);
            }
        });
    }

    /// A change of mode (section 3.9).
    pub fn set_mode(&mut self, s: &str, mode: Mode) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            if m.has(Fault::RevokedRefusesOwnersActs) && m.sessions[s].revoked {
                return Some("revoked".to_owned());
            }
            let sess = m.session(s).expect("the adapter names known sessions");
            if matches!(sess.state, SessionState::Closed | SessionState::Abandoned) {
                return Some("closed".to_owned());
            }
            if sess.mode == mode {
                if m.has(Fault::NoEffectChangeEndsWrite) {
                    m.change_authority(s, String::new(), Fault::ModeChangeKeepsWrite);
                }
                return Some("no_effect".to_owned());
            }
            if let Err(code) = m.admit_paid("session.mode") {
                return Some(code);
            }
            let sess = m.sess(s);
            let relaunches = (sess.mode == Mode::Ask) != (mode == Mode::Ask);
            sess.mode = mode;
            sess.policy_revision += 1;
            if m.has(Fault::ModeChangeMovesRevision) {
                m.bump(s);
            }
            let record = format!("session.mode_changed {s} mode={}", mode.name());
            m.change_authority(s, record, Fault::ModeChangeKeepsWrite);
            if m.has(Fault::ModeChangeAnswersPending) {
                for op in m.session_ops(s) {
                    if m.ops[op].state == OpState::Awaiting && m.policy(op) == Policy::Allow {
                        m.dispatch(op, Vec::new());
                    }
                }
            }
            if m.has(Fault::ModeChangeRelaunches)
                && relaunches
                && m.sessions[s].state == SessionState::Open
            {
                m.step_with(s, |m, step| m.stop(s, "restart", "session_stopped", step));
            }
            Some("ok".to_owned())
        })
    }

    /// A change of the grant's named-tool overrides (section 3.11).
    pub fn set_overrides(&mut self, s: &str, tools: &[String]) -> Effect {
        self.call(|m| {
            // Step 2: the list names allow-only Mitzo tools (R20).
            if !m.overrides_valid(tools) {
                return Some("invalid".to_owned());
            }
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let sess = m.session(s).expect("the adapter names known sessions");
            if matches!(sess.state, SessionState::Closed | SessionState::Abandoned) {
                return Some("closed".to_owned());
            }
            let wanted: BTreeSet<String> = tools.iter().cloned().collect();
            if sess.overrides == wanted {
                return Some("no_effect".to_owned());
            }
            if let Err(code) = m.admit_paid("session.overrides") {
                return Some(code);
            }
            let list = tools.join(",");
            m.sess(s).overrides = wanted;
            m.sess(s).policy_revision += 1;
            let record = format!("session.overrides_changed {s} tools={list}");
            m.change_authority(s, record, Fault::OverrideChangeKeepsWrite);
            Some("ok".to_owned())
        })
    }

    /// Stop a session (rows S3 and S4), adding its records to `step`: the
    /// turn's end (row T7), rows 10, 29 and 30 (or the per-cause row named by
    /// `native`, for native operations whose allow has left), and the gate's
    /// closing with row 14's last requests to cancel.
    fn stop(&mut self, s: &str, cause: &str, native: &str, step: &mut Step) {
        step.push(format!("session.stopping {s} cause={cause}"));
        // Row T7.
        if let Some(t) = self.live_turn(s) {
            let turn = &self.turns[&t];
            let reason = match turn.state {
                TurnState::Cancelling => self.cancel_reason(&t),
                _ if matches!(cause, "revoked" | "close") => "cancelled",
                // An expiry is a revocation made by the clock.
                _ if cause == "grant_expired" && !self.has(Fault::ExpiredTurnFails) => "cancelled",
                _ => "failed",
            };
            step.push(format!("turn.ended {t} reason={reason}"));
            let turn = self.turns.get_mut(&t).expect("turn");
            turn.state = TurnState::Ended;
            turn.reason = reason.to_owned();
        }
        // A planted bug: the revocation is answered with the gate still open.
        let left_open = cause == "revoked" && self.has(Fault::RevokedGateStaysOpen);
        let mut last_cancels = Vec::new();
        for op in self.session_ops(s) {
            let call = self.ops[op].call.clone();
            match self.ops[op].state {
                OpState::Proposed | OpState::Awaiting => {
                    let revoked = matches!(cause, "revoked" | "grant_expired");
                    let reason = if self.ops[op].kind == Kind::R
                        && revoked
                        && self.has(Fault::RevocationIsAuthorityChange)
                    {
                        "authority_changed"
                    } else {
                        "session_stopped"
                    };
                    step.push(format!("op.cancelled {call} reason={reason}"));
                    self.ops[op].state = OpState::Cancelled;
                }
                // Rows 29 and W2a.
                OpState::Dispatching
                    if self.queued(op)
                        && !(self.ops[op].kind == Kind::R
                            && self.has(Fault::QueuedReleaseUnknownAtStop)) =>
                {
                    if self.ops[op].kind == Kind::K && self.has(Fault::CancelOvertakesInvoke) {
                        let p = self.ops[op].provider.clone();
                        self.sent.push(format!("{p} cancel {call}"));
                    }
                    if !left_open {
                        self.take_back(op);
                    }
                    step.push(format!(
                        "op.cancelled {call} reason=not_sent cause=gate_closed"
                    ));
                    self.ops[op].state = OpState::Cancelled;
                }
                OpState::Dispatching if self.ops[op].kind == Kind::N => {
                    step.push(format!(
                        "op.outcome_unknown {call} reason={native} scope=local"
                    ));
                    self.ops[op].state = OpState::Unknown;
                }
                OpState::Dispatching if self.ops[op].kind == Kind::R => {
                    // Row W6, with no report from the relay (README, readings).
                    step.push(format!(
                        "op.outcome_unknown {call} reason=session_stopped scope=remote"
                    ));
                    self.ops[op].state = OpState::Unknown;
                }
                OpState::Dispatching => last_cancels.push(op),
                _ => {}
            }
        }
        // Close the gate: everything still queued is taken back. A steer
        // still queued is not delivered; one written and never taken is left
        // over in an instance that is being ended, so it is discarded.
        self.take_back_steers(s, step);
        let turns: BTreeSet<String> = self
            .turns
            .iter()
            .filter(|(_, x)| x.session == s)
            .map(|(t, _)| t.clone())
            .collect();
        let why = if cause == "steer_unresolved" {
            "left_over"
        } else {
            "stopped"
        };
        for (label, steer) in &mut self.steers {
            if turns.contains(&steer.turn) && steer.state == SteerState::Written {
                steer.state = SteerState::Discarded;
                step.push(format!("steer.discarded {label} cause={why}"));
            }
        }
        let sess = self.sess(s);
        if !left_open {
            sess.gate_open = false;
            sess.queues.clear();
        }
        sess.state = SessionState::Stopping;
        sess.revision += 1;
        for op in last_cancels {
            if self.ops[op].cancel_sent {
                continue;
            }
            let p = self.ops[op].provider.clone();
            let ready = self
                .providers
                .get(&p)
                .is_some_and(|x| x.connected && !x.stalled);
            if ready {
                self.ops[op].cancel_sent = true;
                let call = self.ops[op].call.clone();
                self.sent.push(format!("{p} cancel {call}"));
            } else {
                self.count("cancel_dropped");
                if self.has(Fault::LastCancelLeavesLater) {
                    let call = self.ops[op].call.clone();
                    let provider = self.providers.get_mut(&p).expect("provider");
                    provider.queries.push_back(format!("{p} cancel {call}"));
                }
            }
        }
    }

    /// Fix up positions after a step that changed operation states.
    fn stamp(&mut self, s: &str, pos: usize, before: &[(usize, OpState)]) {
        for &(op, state) in before {
            if self.ops[op].state != state {
                self.ops[op].pos = pos;
            }
        }
        if let Some(t) = self.sessions[s].turn.clone()
            && self.turns[&t].state == TurnState::Ended
            && self.turns[&t].end_pos == 0
        {
            self.turns.get_mut(&t).expect("turn").end_pos = pos;
        }
    }

    fn snapshot(&self, s: &str) -> Vec<(usize, OpState)> {
        self.session_ops(s)
            .into_iter()
            .map(|i| (i, self.ops[i].state))
            .collect()
    }

    /// Commit a step built by `f`, which may stop the session, and stamp
    /// positions on what it changed.
    fn step_with(&mut self, s: &str, f: impl FnOnce(&mut Self, &mut Step)) {
        let before = self.snapshot(s);
        let mut step = Vec::new();
        f(self, &mut step);
        let pos = self.commit(step);
        self.stamp(s, pos, &before);
    }

    /// The containment seam: quiesced (row S5) or unavailable (row S6).
    /// `cleanup_fails` makes that many marker removals fail, starting with
    /// this one (row S5: the session is still `quiesced`).
    pub fn containment(
        &mut self,
        s: &str,
        quiesced: bool,
        reason: &str,
        cleanup_fails: u64,
    ) -> Effect {
        self.call(|m| {
            if m.session(s).map(|x| x.state) != Some(SessionState::Stopping) {
                return Some("not_stopping".to_owned());
            }
            if quiesced {
                m.sess(s).state = SessionState::Quiesced;
                m.sess(s).markers_removed = false;
                m.sess(s).restart_requested = false;
                m.bump(s);
                m.commit(vec![format!("session.quiesced {s}")]);
                m.settle();
                if m.storage.latched {
                    return None;
                }
                if cleanup_fails == 0 {
                    m.sess(s).markers_removed = true;
                    m.commit(vec![format!("session.cleaned_up {s}")]);
                    m.settle();
                } else {
                    m.sess(s).cleanup_fails = cleanup_fails - 1;
                }
                if m.sessions[s].close_requested && !m.storage.latched {
                    m.sess(s).state = SessionState::Closed;
                    m.bump(s);
                    m.commit(vec![format!("session.closed {s}")]);
                }
            } else {
                m.sess(s).state = SessionState::Unavailable;
                m.bump(s);
                let reason = if m.has(Fault::DiagnosticAsReason) {
                    "scan_failed"
                } else {
                    reason
                };
                m.commit(vec![format!("session.unavailable {s} reason={reason}")]);
            }
            None
        })
    }

    /// The owner retries containment (row S7).
    pub fn retry(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            match m.session(s).map(|x| x.state) {
                None => unreachable!("the adapter names known sessions"),
                Some(SessionState::Unavailable) => {}
                Some(_) => return Some("no_effect".to_owned()),
            }
            // Row S7: a retry past the session's limit is refused `limit`,
            // and never `capacity`: the session paid for each.
            let used = m.sessions[s].retries;
            if used >= m.cfg.containment_retries && !m.has(Fault::RetriesUnbounded) {
                return Some("limit".to_owned());
            }
            if m.control_refused() {
                return Some("capacity".to_owned());
            }
            m.admit(
                "session.retry",
                Owner::Session(s.to_owned()),
                "retry receipts",
            );
            m.sess(s).retries += 1;
            m.sess(s).state = SessionState::Stopping;
            m.bump(s);
            m.commit(vec![format!("session.stopping {s} cause=retry")]);
            Some("ok".to_owned())
        })
    }

    /// The owner abandons a session that could not be shown quiesced (row
    /// S11).
    pub fn abandon(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            match m.session(s).map(|x| x.state) {
                None => unreachable!("the adapter names known sessions"),
                Some(SessionState::Unavailable) => {}
                Some(SessionState::Closed | SessionState::Abandoned) => {
                    return Some("no_effect".to_owned());
                }
                // The command table: abandon applies to `unavailable` only.
                Some(_) => return Some("not_unavailable".to_owned()),
            }
            if m.control_refused() {
                return Some("capacity".to_owned());
            }
            m.admit(
                "session.abandon",
                Owner::Session(s.to_owned()),
                "abandonment receipt",
            );
            m.sess(s).state = SessionState::Abandoned;
            m.bump(s);
            m.commit(vec![format!(
                "session.abandoned {s} processes=may_be_running"
            )]);
            Some("ok".to_owned())
        })
    }

    /// A change to the session's budget (row B5; command table).
    pub fn set_budget(&mut self, s: &str, value: u64) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            match m.session(s).map(|x| x.state) {
                None => unreachable!("the adapter names known sessions"),
                Some(SessionState::Closed | SessionState::Abandoned) => {
                    return Some("closed".to_owned());
                }
                Some(_) => {}
            }
            if let Err(code) = m.admit_paid("session.budget") {
                return Some(code);
            }
            m.commit(vec![format!(
                "budget.session {s} value={value} unit=requests"
            )]);
            Some("ok".to_owned())
        })
    }

    // ----- the harness -------------------------------------------------

    fn attached(&self, s: &str, instance: Option<u32>) -> Option<u32> {
        let sess = self.session(s)?;
        let current = sess.instance;
        let n = instance.unwrap_or(current);
        (sess.state == SessionState::Open && sess.gate_open).then_some(n)
    }

    /// A report of a tool call from the harness (rows 1, 1a and 1b). `args`
    /// is the canonical argument list; `extent` says how large the call is;
    /// `outside` says whether a file edit targets a path outside the session's
    /// write roots.
    #[allow(clippy::too_many_arguments)]
    pub fn report(
        &mut self,
        s: &str,
        instance: Option<u32>,
        call: &str,
        tool: &str,
        args: &str,
        extent: &Extent,
        outside: bool,
        via: Via,
    ) -> Effect {
        self.call(|m| {
            let Some(n) = m.attached(s, instance) else {
                return Some("detached".to_owned());
            };
            let existing = (0..m.ops.len()).rev().find(|&i| {
                m.ops[i].session == s && m.ops[i].instance == n && m.ops[i].call == call
            });
            match existing {
                Some(op) if !m.has(Fault::RepeatReportCreatesOperation) => {
                    m.repeat_report(op, tool, args, extent, via);
                }
                _ => m.propose(s, n, call, tool, args, extent, outside, via),
            }
            None
        })
    }

    fn deny_report(&mut self, s: &str, call: &str, via: Via, reason: &str) {
        self.harness_send(s, format!("deny {call} {} {reason}", via.name()));
    }

    #[allow(clippy::too_many_arguments)]
    fn propose(
        &mut self,
        s: &str,
        n: u32,
        call: &str,
        tool: &str,
        args: &str,
        extent: &Extent,
        outside: bool,
        via: Via,
    ) {
        let current = self.sessions[s].instance;
        let spec = self.cfg.tools.get(tool).cloned();
        // Row 1's guard, in the order of row 1a's reasons.
        let refusal = if n != current {
            Some("stale_instance")
        } else if self.running_turn(s).is_none() && !self.has(Fault::ProposalWithoutRunningTurn) {
            Some("no_running_turn")
        } else if spec.is_none() {
            let size_first =
                self.has(Fault::TooLargeBeforeUnknownTool) && self.over_call_limit(extent);
            Some(if size_first {
                "too_large"
            } else {
                "unknown_tool"
            })
        } else {
            None
        };
        if let Some(reason) = refusal {
            self.count(&format!("refused_{reason}"));
            self.deny_report(s, call, via, reason);
            return;
        }
        let spec = spec.expect("checked");
        // A Mitzo tool's hook and permission requests are passed, creating
        // no operation; its proposal is the in-band call (section 2).
        if spec.kind == Kind::K && via != Via::Inband {
            self.harness_send(s, format!("pass {call} {}", via.name()));
            return;
        }
        if spec.kind == Kind::N && via == Via::Inband {
            self.count("refused_unknown_tool");
            self.deny_report(s, call, via, "unknown_tool");
            return;
        }
        let op = self.ops.len();
        self.ops.push(Op {
            tool: tool.to_owned(),
            outside,
            args: args.to_owned(),
            extent: extent.clone(),
            provider: spec.provider.clone(),
            turn: self.running_turn(s).unwrap_or_default(),
            reports: BTreeSet::from([via]),
            held: vec![via],
            inband_open: via == Via::Inband,
            ..Op::new(s, n, call, spec.kind, spec.class, self.epoch)
        });
        if let Some(answer) = self.call_refused(op) {
            self.ops.pop();
            let reason = answer.split(' ').next().unwrap_or_default();
            self.count(&format!("refused_{reason}"));
            self.deny_report(s, call, via, &answer);
            if reason == "too_large" {
                self.after_too_large(s, call, extent);
            }
            return;
        }
        self.begin(op, format!("op.proposed {call} tool={tool}"));
    }

    /// Whether the operation just added, of any kind, goes over a limit of
    /// its session (`limit`) or the store has no room for it (`capacity`):
    /// rows 1a and W1a.
    fn over_limits(&self, op: usize) -> Option<&'static str> {
        // Both limits are the session's own (section 3.8).
        let everywhere = self.has(Fault::LimitsAcrossSessions);
        let writes_free = self.has(Fault::WriteNotInFlight);
        let count = |states: &[OpState]| {
            self.ops
                .iter()
                .enumerate()
                .filter(|(i, o)| *i != op && states.contains(&o.state))
                .filter(|(_, o)| everywhere || o.session == self.ops[op].session)
                .filter(|(_, o)| !(writes_free && o.kind == Kind::R))
                .count()
        };
        let in_flight = count(&[OpState::Proposed, OpState::Awaiting, OpState::Dispatching]);
        let pending = count(&[OpState::Awaiting]);
        // `limit`: operations in flight, or pending approvals when the
        // proposal would wait for one (rows 3 and 3a; section 3.8).
        let asks = matches!(self.decision(op), Decision::Ask | Decision::Hold)
            || self.has(Fault::PendingLimitIgnoresPolicy);
        let over = in_flight >= self.cfg.max_in_flight
            || (asks && pending >= self.cfg.max_pending_approvals);
        // `capacity`: its proposal and the operation's whole allowance
        // (section 3.10), or no operation.
        let extra = u64::from(self.has(Fault::OperationOvercharged));
        let no_room = !self.fits(self.operation_allowance(op).units(&self.cfg) + extra)
            && !self.has(Fault::ProposalIgnoresCapacity);
        if over && !(no_room && self.has(Fault::CapacityBeforeLimit)) {
            Some("limit")
        } else {
            no_room.then_some("capacity")
        }
    }

    /// Rows 1 and W1: the operation just added is paid for, recorded and
    /// decided.
    fn begin(&mut self, op: usize, record: String) {
        let allowance = self.operation_allowance(op);
        self.ledger.pay(Owner::Op(op), allowance);
        let pos = self.commit(vec![record]);
        self.ops[op].pos = pos;
        // A crash here leaves the operation `proposed` (step R2).
        self.settle();
        if self.storage.latched {
            return;
        }
        self.count_and_decide(op);
    }

    /// The decision of rows 2 to 5 for `op`, under the current policy and
    /// recovery hold.
    fn decision(&self, op: usize) -> Decision {
        let s = &self.ops[op].session;
        let covered = self.ops[op].kind == Kind::R && self.has(Fault::WriteIgnoresHold);
        let held = self.ops[op].effectful() && !covered && !self.uncovered(s).is_empty();
        match self.policy(op) {
            Policy::Deny if self.has(Fault::HoldOverridesDeny) && held => Decision::Hold,
            Policy::Deny => Decision::Deny,
            _ if held && !self.has(Fault::HoldIgnored) => Decision::Hold,
            Policy::Ask => Decision::Ask,
            Policy::Allow => Decision::Allow,
        }
    }

    /// Rows 2 to 5: the decision, written at once after the proposal.
    fn decide(&mut self, op: usize) {
        let s = self.ops[op].session.clone();
        let call = self.ops[op].call.clone();
        let uncovered = self.uncovered(&s);
        let decision = self.decision(op);
        match decision {
            Decision::Deny => {
                let pos = self.commit(vec![format!("op.denied {call} reason=policy")]);
                self.set_state(op, OpState::Denied, pos);
                self.answer_refused(op, "policy");
            }
            Decision::Ask | Decision::Hold => {
                let approval = self.next_approval;
                self.next_approval += 1;
                let expiry = self.now + self.approval_expiry(op);
                let mut record = format!("op.awaiting_approval {call}");
                if decision == Decision::Hold {
                    let shown: Vec<String> = uncovered
                        .iter()
                        .map(|&i| self.ops[i].call.clone())
                        .collect();
                    record.push_str(&format!(" shown={}", shown.join(",")));
                }
                self.ops[op].expiry = expiry;
                let pos = self.commit(vec![record]);
                let o = &mut self.ops[op];
                o.approval = approval;
                o.approval_pos = pos;
                self.set_state(op, OpState::Awaiting, pos);
                if self.ops[op].kind == Kind::R && self.has(Fault::WriteReleasedWhileAsked) {
                    self.release_write(op);
                }
            }
            Decision::Allow => match self.revalidate(op) {
                Ok(()) => self.dispatch(op, Vec::new()),
                Err(reason) => {
                    self.count_contradiction(op);
                    let pos = self.commit(vec![format!("op.denied {call} reason={reason}")]);
                    self.set_state(op, OpState::Denied, pos);
                    self.answer_refused(op, reason);
                }
            },
        }
    }

    /// How long an approval waits (row 9; section 3.8). A relay's write has
    /// the manifest's own expiry, capped at the hold its admission showed.
    fn approval_expiry(&self, op: usize) -> u64 {
        if self.ops[op].kind != Kind::R || self.has(Fault::WriteUsesInstallationExpiry) {
            self.cfg.approval_expiry
        } else if self.has(Fault::WriteExpiryNotCapped) {
            self.cfg.write_expiry
        } else {
            self.cfg.write_expiry.min(self.cfg.admitted_hold)
        }
    }

    /// Rows 4 and 6: write the dispatch record and queue the action.
    fn dispatch(&mut self, op: usize, mut step: Step) {
        let call = self.ops[op].call.clone();
        step.insert(0, format!("op.dispatching {call}"));
        let pos = self.commit(step);
        self.set_state(op, OpState::Dispatching, pos);
        self.ops[op].dispatched_at = self.now;
        self.ops[op].dispatched = true;
        self.ops[op].epoch = self.epoch;
        let s = self.ops[op].session.clone();
        match self.ops[op].kind {
            Kind::N => {
                let held = std::mem::take(&mut self.ops[op].held);
                for via in held {
                    self.enqueue(
                        &s,
                        Dest::Harness,
                        format!("harness allow {call} {}", via.name()),
                        Some(op),
                        ActionKind::Allow(via),
                    );
                }
            }
            Kind::K => {
                self.ops[op].held.clear();
                let p = self.ops[op].provider.clone();
                self.enqueue(
                    &s,
                    Dest::Provider(p.clone()),
                    format!("{p} invoke {call}"),
                    Some(op),
                    ActionKind::Invoke,
                );
            }
            // Row W2.
            Kind::R => self.release_write(op),
        }
    }

    /// Row 1b: a later report of a tool call that already has an operation.
    fn repeat_report(&mut self, op: usize, tool: &str, args: &str, extent: &Extent, via: Via) {
        let s = self.ops[op].session.clone();
        let call = self.ops[op].call.clone();
        let o = &self.ops[op];
        let another_end = o.extent.ends != extent.ends && !self.has(Fault::RepeatComparedInPart);
        if o.tool != tool || o.args != args || o.extent.size != extent.size || another_end {
            // Row 26: a report contradicts the recorded canonical operation.
            self.harness_violation_inner(&s);
            return;
        }
        if !self.ops[op].reports.insert(via) {
            self.count("repeat_report");
            self.deny_report(&s, &call, via, "duplicate");
            return;
        }
        match self.ops[op].state {
            OpState::Proposed | OpState::Awaiting => self.ops[op].held.push(via),
            OpState::Dispatching => {
                let sess = &self.sessions[&s];
                let current = sess.gate_open && self.ops[op].instance == sess.instance;
                let running = self
                    .turns
                    .get(&self.ops[op].turn)
                    .is_some_and(|t| t.state == TurnState::Running);
                if current && (running || self.has(Fault::ReplaysOldAllow)) {
                    self.enqueue(
                        &s,
                        Dest::Harness,
                        format!("harness allow {call} {}", via.name()),
                        Some(op),
                        ActionKind::Allow(via),
                    );
                } else {
                    self.deny_report(&s, &call, via, "not_current");
                }
            }
            _ => self.deny_report(&s, &call, via, "final"),
        }
    }

    /// The harness withdraws its request (rows 10, 14, 20b, 21 and 29).
    pub fn withdraw(&mut self, s: &str, instance: Option<u32>, call: &str) -> Effect {
        self.call(|m| {
            if m.attached(s, instance).is_none() {
                return Some("detached".to_owned());
            }
            let Some(op) = m.find_op(call).filter(|&i| m.ops[i].session == s) else {
                m.harness_violation_inner(s);
                return None;
            };
            match m.ops[op].state {
                OpState::Proposed | OpState::Awaiting => {
                    let pos = m.commit(vec![format!("op.cancelled {call} reason=withdrawn")]);
                    m.set_state(op, OpState::Cancelled, pos);
                    m.answer_refused(op, "cancelled");
                }
                OpState::Dispatching if m.queued(op) => {
                    m.take_back(op);
                    let in_band =
                        m.ops[op].kind == Kind::K && !m.has(Fault::InBandCancelIsWithdrawal);
                    let cause = if in_band {
                        "in_band_cancelled"
                    } else {
                        "withdrawn"
                    };
                    let pos = m.commit(vec![format!(
                        "op.cancelled {call} reason=not_sent cause={cause}"
                    )]);
                    m.set_state(op, OpState::Cancelled, pos);
                    m.answer_refused(op, "cancelled");
                }
                OpState::Dispatching if m.ops[op].kind == Kind::K => {
                    m.ops[op].inband_open = false;
                    m.request_cancel(op);
                }
                OpState::Dispatching => m.count("withdrawn_after_allow"),
                _ => m.count("withdrawn_after_end"),
            }
            None
        })
    }

    /// A native tool's result from the harness (rows 15, 16, 20, 20a, 27, 29).
    pub fn result(
        &mut self,
        s: &str,
        instance: Option<u32>,
        call: &str,
        error: bool,
        digest: &str,
        size: u64,
    ) -> Effect {
        self.call(|m| {
            let op = m.find_op(call).filter(|&i| m.ops[i].session == s);
            if let Some(op) = op
                && matches!(m.ops[op].state, OpState::Unknown | OpState::Acknowledged)
                && !(m.has(Fault::NativeUnknownReconciled) && m.ops[op].kind == Kind::N)
            {
                // A Mitzo tool's result is never late evidence: the same
                // counter as the branch below (section 3.2, notes).
                m.count(if m.ops[op].kind == Kind::K {
                    "harness_result_for_mitzo_tool"
                } else {
                    "late_result"
                });
                if m.has(Fault::AcknowledgedReconciled) && m.ops[op].state == OpState::Acknowledged
                {
                    m.commit(vec![format!("op.reconciled {call} outcome=completed")]);
                }
                return None;
            }
            if m.attached(s, instance).is_none() {
                return Some("detached".to_owned());
            }
            let Some(op) = op else {
                // A result that no allow explains (section 3.2, notes).
                m.harness_violation_inner(s);
                return None;
            };
            if m.ops[op].kind == Kind::K {
                // A Mitzo tool's result comes from its provider, never from
                // the harness: the harness's report of it is dropped and
                // counted, in every state (section 3.2, notes).
                if m.has(Fault::HarnessResultForMitzoToolIsViolation) {
                    m.harness_violation_inner(s);
                    return None;
                }
                m.count("harness_result_for_mitzo_tool");
                return None;
            }
            m.native_result(op, error, digest, size);
            None
        })
    }

    /// A result's record fields (section 3.10, bounded records): one over
    /// the result bound is stored cut to it, with its full length, the
    /// digest of the full content and `truncated`.
    fn bounded(&self, size: u64, digest: &str) -> String {
        if size > self.cfg.result_bound && !self.has(Fault::ResultNotCut) {
            format!(" truncated=true length={size} digest={digest}")
        } else {
            String::new()
        }
    }

    fn native_result(&mut self, op: usize, error: bool, digest: &str, size: u64) {
        let s = self.ops[op].session.clone();
        let call = self.ops[op].call.clone();
        match self.ops[op].state {
            OpState::Dispatching if !self.ops[op].sent => {
                // Row 29: a result for an action still queued is a violation.
                self.take_back(op);
                self.step_with(&s, |m, step| {
                    step.push(format!(
                        "op.cancelled {call} reason=not_sent cause=result_before_send"
                    ));
                    m.ops[op].state = OpState::Cancelled;
                    m.violation_records(&s, step);
                    m.stop(&s, "protocol_violation", "protocol_violation", step);
                });
            }
            OpState::Dispatching | OpState::Unknown => {
                let cancelling = self
                    .turns
                    .get(&self.ops[op].turn)
                    .is_some_and(|t| t.state == TurnState::Cancelling);
                let (state, record) = if cancelling && error {
                    if self.has(Fault::InterruptedRecordedFailed) {
                        (OpState::Failed, "op.failed")
                    } else {
                        (OpState::Interrupted, "op.interrupted")
                    }
                } else if error {
                    (OpState::Failed, "op.failed")
                } else {
                    (OpState::Completed, "op.completed")
                };
                let cut = self.bounded(size, digest);
                let pos = self.commit(vec![format!("{record} {call}{cut}")]);
                self.set_state(op, state, pos);
                self.ops[op].result = Some((error, digest.to_owned()));
                self.count_result(op, size);
            }
            OpState::Completed | OpState::Failed | OpState::Interrupted => {
                let same = self.ops[op].result == Some((error, digest.to_owned()));
                if same && !self.has(Fault::IdenticalRepeatIsViolation) {
                    self.count("repeat_result");
                } else if self.has(Fault::ContradictionKeepsSession) {
                    let mut step = Vec::new();
                    self.violation_records(&s, &mut step);
                    self.commit(step);
                } else {
                    // Row 20: an instance that contradicts its own recorded
                    // result breaks the protocol; the session stops (row S4).
                    self.harness_violation_inner(&s);
                }
            }
            OpState::Denied | OpState::Cancelled => {
                if error && !self.has(Fault::DenyEchoIsViolation) {
                    self.count("refusal_echo");
                } else {
                    // Row 20a: the instance ran something it was not allowed to.
                    self.step_with(&s, |m, step| {
                        m.violation_records(&s, step);
                        m.stop(&s, "protocol_violation", "protocol_violation", step);
                    });
                }
            }
            OpState::Proposed | OpState::Awaiting | OpState::Acknowledged => {
                self.harness_violation_inner(&s);
            }
        }
    }

    /// One violation record for a harness instance (section 3.10).
    fn violation_records(&mut self, s: &str, step: &mut Step) {
        let n = self.sessions[s].instance;
        if self.sessions[s].violation_instance == Some(n) {
            self.count("violation_repeat");
            return;
        }
        self.sess(s).violation_instance = Some(n);
        step.push(format!("adapter.protocol_violation {s} instance={n}"));
    }

    /// The harness breaks the protocol (section 3.7; row 26).
    pub fn harness_violation(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            m.harness_violation_inner(s);
            None
        })
    }

    /// An unknown message from the harness (section 3.7). The rule is by
    /// envelope: inside one the schema marks display-only it is dropped and
    /// counted; anywhere else it is a violation.
    pub fn harness_unknown(&mut self, s: &str, display_only: bool) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            let dropped = if display_only {
                !m.has(Fault::UnknownDisplayIsViolation)
            } else {
                m.has(Fault::UnknownMessageDropped)
            };
            if dropped {
                m.count("unknown_display");
            } else {
                m.harness_violation_inner(s);
            }
            None
        })
    }

    fn harness_violation_inner(&mut self, s: &str) {
        self.step_with(s, |m, step| {
            m.violation_records(s, step);
            m.stop(s, "protocol_violation", "protocol_violation", step);
        });
    }

    /// The harness instance exits or its channel closes (rows 22 and S4).
    pub fn harness_exit(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            if m.has(Fault::HarnessLossLeavesDispatching) {
                m.step_with(s, |m, step| m.stop(s, "harness_lost", "__keep", step));
                for op in m.session_ops(s) {
                    if m.ops[op].state == OpState::Unknown && m.ops[op].kind == Kind::N {
                        m.ops[op].state = OpState::Dispatching;
                    }
                }
                return None;
            }
            m.step_with(s, |m, step| m.stop(s, "harness_lost", "harness_lost", step));
            None
        })
    }

    /// The relay fails (row 30).
    pub fn relay_fail(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            m.step_with(s, |m, step| {
                m.stop(s, "relay_failed", "session_stopped", step)
            });
            None
        })
    }

    /// The instance reports the turn's result (rows 17, T2, T3 and T5).
    /// `input` is the input the result names; by default the running turn's.
    pub fn turn_result(&mut self, s: &str, error: bool, input: Option<&str>) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            let Some(t) = m.live_turn(s) else {
                m.harness_violation_inner(s);
                return None;
            };
            if input.is_some_and(|i| i != m.turns[&t].input)
                && !m.has(Fault::UnmatchedInputAccepted)
            {
                // Row T10a: a result for another input.
                m.harness_violation_inner(s);
                return None;
            }
            if m.has(Fault::CancelStopsSession) && m.turns[&t].state == TurnState::Cancelling {
                m.sess(s).restart_requested = true;
            }
            m.end_turn(s, &t, error);
            None
        })
    }

    fn end_turn(&mut self, s: &str, t: &str, error: bool) {
        let ops = self.turn_ops(t);
        let unanswered: Vec<usize> = ops
            .iter()
            .copied()
            .filter(|&i| {
                let o = &self.ops[i];
                o.kind == Kind::N && o.state == OpState::Dispatching && o.sent
            })
            .collect();
        if !unanswered.is_empty() && !self.has(Fault::NoStopOnMissingResult) {
            // Row 17.
            self.step_with(s, |m, step| {
                for &op in &unanswered {
                    step.push(format!(
                        "op.outcome_unknown {} reason=no_result scope=local",
                        m.ops[op].call
                    ));
                    m.ops[op].state = OpState::Unknown;
                }
                m.violation_records(s, step);
                m.stop(s, "protocol_violation", "protocol_violation", step);
            });
            return;
        }
        let cancelling = self.turns[t].state == TurnState::Cancelling;
        let reason = if cancelling {
            self.cancel_reason(t)
        } else if error {
            "failed"
        } else {
            "completed"
        };
        let before = self.snapshot(s);
        let mut step = Vec::new();
        let mut refused = Vec::new();
        for op in ops {
            let call = self.ops[op].call.clone();
            match self.ops[op].state {
                OpState::Proposed | OpState::Awaiting => {
                    step.push(format!("op.cancelled {call} reason=turn_ended"));
                    self.ops[op].state = OpState::Cancelled;
                    refused.push(op);
                }
                OpState::Dispatching if self.queued(op) => {
                    self.take_back(op);
                    step.push(format!(
                        "op.cancelled {call} reason=not_sent cause=turn_ended"
                    ));
                    self.ops[op].state = OpState::Cancelled;
                    refused.push(op);
                }
                _ => {}
            }
        }
        step.push(format!("turn.ended {t} reason={reason}"));
        {
            let turn = self.turns.get_mut(t).expect("turn");
            turn.state = TurnState::Ended;
            turn.reason = reason.to_owned();
        }
        self.bump(s);
        let pending_stop = {
            let sess = &self.sessions[s];
            if sess.close_requested {
                Some("close")
            } else if sess.restart_requested {
                Some("restart")
            } else {
                None
            }
        };
        // Steers (section 3.5, decision V14): a steer still queued at the
        // gate was never delivered; one written and not taken is left over.
        self.take_back_steers(s, &mut step);
        let leftover: Vec<String> = self
            .steers
            .iter()
            .filter(|(_, x)| x.turn == t && x.state == SteerState::Written)
            .map(|(label, _)| label.clone())
            .collect();
        let mut stop_cause = pending_stop;
        if !leftover.is_empty() && stop_cause.is_none() {
            let positive = leftover.len() == 1
                && (self.steers[&leftover[0]].queued || self.has(Fault::SteerTurnWithoutEvidence));
            let normal_end = !cancelling || self.has(Fault::SteerTurnAfterCancel);
            let t1_guards = !self
                .session_ops(s)
                .iter()
                .any(|&i| self.ops[i].state == OpState::Unknown);
            // Row T10: the new turn is paid in full (section 14.2, R45), or
            // the instance is ended. What the old turn did not use is given
            // back by this same step, whose own records are still to come.
            let allowance = self.allowance(Allowance::steer_turn(&self.cfg));
            let writing = (1 + refused.len() as u64) * self.cfg.sizes.record;
            let paid =
                self.fits(allowance.units(&self.cfg) + writing) || self.has(Fault::SteerTurnUnpaid);
            if positive && normal_end && t1_guards && paid {
                // Row T10, in the same durable step as the old turn's end.
                let label = leftover[0].clone();
                self.ledger.pay(Owner::Turn(label.clone()), allowance);
                let origin = self.steers[&label].origin.clone();
                step.push(format!(
                    "turn.started {label} origin={origin} input={label}"
                ));
                step.push(format!("steer.became_turn {label} turn={label}"));
                self.steers.get_mut(&label).expect("steer").state = SteerState::BecameTurn;
                let start_due = (!self.has(Fault::NoSteerStartDeadline))
                    .then_some(self.now + self.cfg.steer_deadline);
                self.turns.insert(
                    label.clone(),
                    Turn {
                        session: s.to_owned(),
                        state: TurnState::Running,
                        reason: String::new(),
                        cause: String::new(),
                        origin,
                        cancel_due: 0,
                        end_pos: 0,
                        input: label.clone(),
                        start_due,
                        content: 0,
                        tools: 0,
                    },
                );
                self.sess(s).turn = Some(label);
                self.bump(s);
            } else {
                stop_cause = Some("steer_unresolved");
            }
        }
        if let Some(cause) = stop_cause {
            self.stop(s, cause, "session_stopped", &mut step);
        }
        let pos = self.commit(step);
        self.stamp(s, pos, &before);
        self.turns.get_mut(t).expect("turn").end_pos = pos;
        for op in refused {
            self.answer_refused(op, "cancelled");
        }
    }

    /// The adapter reports what became of an input (section 3.5: "An input
    /// was queued, started, completed or cancelled", or refused by the
    /// harness). Rows T9a, T9b and T10a.
    pub fn input_event(&mut self, s: &str, input: &str, event: &str) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            if let Some(steer) = m.steers.get(input).cloned() {
                let turn_live = m
                    .turns
                    .get(&steer.turn)
                    .is_some_and(|x| matches!(x.state, TurnState::Running | TurnState::Cancelling));
                let written = turn_live && steer.state == SteerState::Written;
                let has_outcome =
                    !matches!(steer.state, SteerState::Accepted | SteerState::Written);
                match event {
                    "queued" => m.steers.get_mut(input).expect("steer").queued = true,
                    "completed"
                        if written && (steer.queued || m.has(Fault::SteerTakenWithoutQueued)) =>
                    {
                        // Row T9a.
                        m.steers.get_mut(input).expect("steer").state = SteerState::Taken;
                        m.commit(vec![format!("steer.taken {input}")]);
                    }
                    "completed" if written => {
                        // Row T9a's guard fails: a completion never reported
                        // queued is not positive evidence. It is counted and
                        // changes nothing; the steer is left over when its
                        // turn ends.
                        m.count("steer_completed_unqueued");
                    }
                    "refused" if written && !m.has(Fault::SteerRefusalIgnored) => {
                        // Row T9b: no longer pending, and not left over.
                        m.steers.get_mut(input).expect("steer").state = SteerState::Discarded;
                        m.commit(vec![format!("steer.discarded {input} cause=refused")]);
                    }
                    "refused" if has_outcome && m.has(Fault::RefusalAfterOutcomeRecorded) => {
                        m.commit(vec![format!("steer.discarded {input} cause=refused")]);
                    }
                    "refused" if has_outcome => {
                        // Row T9b: a refusal for a steer that already has an
                        // outcome record is dropped and counted.
                        m.count("steer_refusal_dropped");
                    }
                    "started" if steer.state == SteerState::BecameTurn => {
                        if let Some(turn) = m.turns.get_mut(input) {
                            turn.start_due = None;
                        }
                    }
                    _ => m.count("input_event_ignored"),
                }
                return None;
            }
            m.count("input_event_ignored");
            None
        })
    }

    /// The instance announces a turn for an input (section 3.5: "A turn was
    /// announced"). Row T10a when it is not the running turn's input.
    pub fn announce(&mut self, s: &str, input: &str) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            let matches = m
                .running_turn(s)
                .is_some_and(|t| m.turns[&t].input == input);
            if !matches && !m.has(Fault::UnmatchedInputAccepted) {
                // Row T10a.
                m.harness_violation_inner(s);
            }
            None
        })
    }

    // ----- approvals and acknowledgements --------------------------------

    /// An approval answer (rows 6, 7, 8 and 11) for the operation of `call`.
    /// It names `approval`, an approval ID; `None` names the one the
    /// operation was raised with, as an owner answering the card does.
    pub fn answer(&mut self, call: &str, approve: bool, approval: Option<u32>) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let Some(op) = m.find_op(call) else {
                return Some("stale".to_owned());
            };
            let raised = m.ops[op].approval;
            let matching = approval.unwrap_or(raised) == raised;
            let applies = m.ops[op].state == OpState::Awaiting
                && (matching || m.has(Fault::MismatchedApprovalApplied))
                && m.now < m.ops[op].expiry;
            if !applies {
                return Some("stale".to_owned());
            }
            if m.control_refused() {
                return Some("capacity".to_owned());
            }
            let command = if approve {
                "approval.approve"
            } else {
                "approval.reject"
            };
            m.admit(command, Owner::Op(op), "approval receipt");
            if !approve {
                let pos = m.commit(vec![format!("op.denied {call} reason=approver")]);
                m.set_state(op, OpState::Denied, pos);
                if !(m.is_write(call) && m.has(Fault::RejectedWriteNotRefused)) {
                    m.answer_refused(op, "approver");
                }
                return Some("ok".to_owned());
            }
            let valid = if m.has(Fault::ApprovalSkipsRevalidation) {
                Ok(())
            } else {
                m.revalidate(op)
            };
            // Row 7: as row 5, `provider_unavailable` if that is the only
            // failure, otherwise `stale_authority`. Nothing is released.
            if let Err(reason) = valid {
                m.count_contradiction(op);
                if m.has(Fault::DeniedApprovalReleasesHold) {
                    let (s, raised) = (m.ops[op].session.clone(), m.ops[op].approval_pos);
                    m.sess(&s).release_pos = Some(raised);
                }
                let pos = m.commit(vec![format!("op.denied {call} reason={reason}")]);
                m.set_state(op, OpState::Denied, pos);
                m.answer_refused(op, reason);
                return Some("ok".to_owned());
            }
            let s = m.ops[op].session.clone();
            let raised = m.ops[op].approval_pos;
            let mut step = Vec::new();
            let covers = m
                .uncovered(&s)
                .iter()
                .any(|&i| m.at_risk(i).is_some_and(|p| p <= raised));
            if covers {
                step.push(format!("session.recovery_released {s} through={call}"));
                m.sess(&s).release_pos = Some(raised);
            }
            m.dispatch(op, step);
            Some("ok".to_owned())
        })
    }

    /// The owner acknowledges an unknown outcome (row 19).
    pub fn acknowledge(&mut self, call: &str) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            let Some(op) = m.find_op(call) else {
                return Some("no_effect".to_owned());
            };
            if m.ops[op].state != OpState::Unknown
                || (m.is_write(call) && m.has(Fault::UnknownWriteNotAcknowledged))
            {
                return Some("no_effect".to_owned());
            }
            if m.control_refused() {
                return Some("capacity".to_owned());
            }
            m.admit("op.acknowledge", Owner::Op(op), "acknowledgement receipt");
            let pos = m.commit(vec![format!("op.unknown_acknowledged {call}")]);
            m.set_state(op, OpState::Acknowledged, pos);
            Some("ok".to_owned())
        })
    }

    // ----- providers -----------------------------------------------------

    /// A provider's result for an operation (rows 12, 18, 20, 20a, 27, 29).
    /// `not_applied` is the provider's statement that it holds a durable
    /// no-apply record for the operation (rows 12 and 18).
    pub fn provider_result(
        &mut self,
        provider: &str,
        call: &str,
        ok: bool,
        not_applied: bool,
        digest: &str,
        size: u64,
    ) -> Effect {
        self.call(|m| {
            if m.drop_earlier(call) {
                return None;
            }
            // A result that names no operation of this provider: one that
            // does not exist, or one dispatched to another provider. A
            // violation; the connection is dropped and no operation changes
            // state (section 3.2, notes; section 3.7).
            let Some(op) = m
                .find_op(call)
                .filter(|&i| m.ops[i].kind == Kind::K)
                .filter(|&i| {
                    m.ops[i].provider == provider || m.has(Fault::ReconcileFromAnyProvider)
                })
            else {
                m.provider_drop(provider);
                return None;
            };
            if not_applied && ok {
                // `not_applied` goes with a failure only (section 3.12): an
                // invalid message, row 13 for the operation it names.
                m.provider_violation_inner(provider, Some(op));
                return None;
            }
            let tag = if not_applied { " not_applied=true" } else { "" };
            let named = m.ops[op].provider == provider;
            match m.ops[op].state {
                OpState::Dispatching if !named => m.provider_drop(provider),
                OpState::Dispatching if !m.ops[op].sent => {
                    // Row 29: nothing was sent, so this cannot be true.
                    m.take_back(op);
                    let mut step = vec![format!(
                        "op.cancelled {call} reason=not_sent cause=result_before_send"
                    )];
                    m.provider_violation_record(provider, &mut step);
                    let pos = m.commit(step);
                    m.set_state(op, OpState::Cancelled, pos);
                    m.answer_refused(op, "cancelled");
                    if !m.has(Fault::EarlyResultKeepsConnection) {
                        m.disconnect_inner(provider);
                    }
                }
                OpState::Dispatching => {
                    let state = if ok {
                        OpState::Completed
                    } else {
                        OpState::Failed
                    };
                    let cut = m.bounded(size, digest);
                    let notice = if cut.is_empty() || m.has(Fault::TruncationNotTold) {
                        ""
                    } else {
                        " truncated"
                    };
                    let pos = m.commit(vec![format!("op.{} {call}{tag}{cut}", state.name())]);
                    m.set_state(op, state, pos);
                    m.ops[op].result = Some((!ok, digest.to_owned()));
                    let s = m.ops[op].session.clone();
                    let sess = &m.sessions[&s];
                    let deliverable = sess.gate_open
                        && m.ops[op].instance == sess.instance
                        && m.ops[op].inband_open;
                    if deliverable {
                        m.ops[op].delivered = Some(false);
                        m.enqueue(
                            &s,
                            Dest::Harness,
                            format!("harness result {call}{notice}"),
                            Some(op),
                            ActionKind::Result,
                        );
                    } else {
                        m.ops[op].delivered = Some(false);
                    }
                    m.count_result(op, size);
                }
                OpState::Unknown => {
                    // Row 18: a late result reconciles.
                    let outcome = if ok { "completed" } else { "failed" };
                    let state = if ok {
                        OpState::Completed
                    } else {
                        OpState::Failed
                    };
                    let pos =
                        m.commit(vec![format!("op.reconciled {call} outcome={outcome}{tag}")]);
                    m.set_state(op, state, pos);
                    m.ops[op].result = Some((!ok, digest.to_owned()));
                    m.count_result(op, size);
                }
                _ if !named => m.provider_drop(provider),
                OpState::Completed | OpState::Failed
                    if m.ops[op].result == Some((!ok, digest.to_owned()))
                        && !m.has(Fault::IdenticalRepeatIsViolation) =>
                {
                    // Row 20: an identical repeat gets the original receipt.
                    m.count("repeat_result");
                }
                OpState::Acknowledged => m.count("late_result"),
                OpState::Completed | OpState::Failed | OpState::Denied | OpState::Cancelled
                    if m.has(Fault::ViolationKeepsProviderConnected) =>
                {
                    let mut step = Vec::new();
                    m.provider_violation_record(provider, &mut step);
                    m.commit(step);
                }
                // Row 20: anything but an identical repeat. Row 20a: nothing
                // was sent to it. Either way the provider's violation record,
                // and its connection is dropped. No operation changes state.
                // A result for an operation still proposed or awaiting
                // approval is the same: nothing was sent.
                _ => m.provider_drop(provider),
            }
            None
        })
    }

    /// A provider's violation that changes no operation: its violation
    /// record, and its connection dropped (rows 20 and 20a; section 3.7).
    fn provider_drop(&mut self, provider: &str) {
        let mut step = Vec::new();
        self.provider_violation_record(provider, &mut step);
        self.commit(step);
        self.disconnect_inner(provider);
    }

    fn provider_violation_record(&mut self, provider: &str, step: &mut Step) {
        let epoch = self.epoch;
        let per_connection = self.has(Fault::ViolationPerConnection);
        let prov = self.providers.entry(provider.to_owned()).or_default();
        if prov.violation_epoch == Some(epoch) && !per_connection {
            self.count("violation_repeat");
            return;
        }
        prov.violation_epoch = Some(epoch);
        step.push(format!("provider.protocol_violation {provider}"));
    }

    /// A provider breaks the protocol (section 3.7; row 13). `call` names the
    /// operation the message was for, if it can be tied to one.
    pub fn provider_violation(&mut self, provider: &str, call: Option<&str>) -> Effect {
        self.call(|m| {
            // Tied to an operation of an earlier generation, which is
            // finished: no operation changes state.
            if call.is_some_and(|c| m.earlier_call(c)) {
                m.provider_drop(provider);
                return None;
            }
            // Only an operation of this provider can be tied to its message;
            // otherwise the message applies to all its operations (3.7).
            let op = call
                .and_then(|c| m.find_op(c))
                .filter(|&i| m.ops[i].kind == Kind::K && m.ops[i].provider == provider);
            m.provider_violation_inner(provider, op);
            None
        })
    }

    fn provider_violation_inner(&mut self, provider: &str, op: Option<usize>) {
        let connection = self.providers.get(provider).map_or(0, |p| p.connection);
        let any = self.has(Fault::ViolationReachesEarlierConnection);
        let targets: Vec<usize> = match op {
            Some(op) if !self.has(Fault::ViolationReachesEveryOperation) => vec![op],
            _ => (0..self.ops.len())
                .filter(|&i| {
                    let o = &self.ops[i];
                    o.kind == Kind::K
                        && o.provider == provider
                        && o.epoch == self.epoch
                        && (o.connection == connection || any)
                })
                .collect(),
        };
        let mut step = Vec::new();
        let mut unknown = Vec::new();
        for op in targets {
            let o = &self.ops[op];
            if o.state == OpState::Dispatching && o.sent {
                let call = o.call.clone();
                if self.has(Fault::ProtocolErrorIsFailure) {
                    step.push(format!("op.failed {call}"));
                    self.ops[op].state = OpState::Failed;
                } else {
                    step.push(format!(
                        "op.outcome_unknown {call} reason=provider_protocol scope=external"
                    ));
                    self.ops[op].state = OpState::Unknown;
                    unknown.push(op);
                }
            }
        }
        self.provider_violation_record(provider, &mut step);
        let pos = self.commit(step);
        for op in &unknown {
            self.ops[*op].pos = pos;
        }
        for op in unknown {
            self.tell_unknown(op);
        }
        self.disconnect_inner(provider);
    }

    fn tell_unknown(&mut self, op: usize) {
        let s = self.ops[op].session.clone();
        let call = self.ops[op].call.clone();
        let sess = &self.sessions[&s];
        if sess.gate_open && self.ops[op].instance == sess.instance && self.ops[op].inband_open {
            self.harness_send(&s, format!("unknown {call}"));
        }
    }

    /// A provider's connection is lost (row 29 for invokes still queued).
    pub fn provider_disconnect(&mut self, provider: &str) -> Effect {
        self.call(|m| {
            m.disconnect_inner(provider);
            None
        })
    }

    fn disconnect_inner(&mut self, provider: &str) {
        if self.has(Fault::ProviderGoneCancelsTurn) {
            let sent: BTreeSet<String> = self
                .ops
                .iter()
                .filter(|o| o.provider == provider && o.state == OpState::Dispatching)
                .map(|o| o.session.clone())
                .collect();
            self.cancel_running(sent);
        }
        if let Some(p) = self.providers.get_mut(provider) {
            p.connected = false;
            p.stalled = false;
            p.queries.clear();
        }
        let queued: Vec<usize> = (0..self.ops.len())
            .filter(|&i| {
                self.ops[i].provider == provider && self.ops[i].state == OpState::Dispatching
            })
            .filter(|&i| self.queued(i))
            .collect();
        for op in queued {
            let call = self.ops[op].call.clone();
            self.take_back(op);
            let pos = self.commit(vec![format!(
                "op.cancelled {call} reason=not_sent cause=provider_disconnected"
            )]);
            self.set_state(op, OpState::Cancelled, pos);
            self.answer_refused(op, "cancelled");
            self.settle();
        }
        // Queued requests to cancel for this provider are dropped with the
        // connection.
        for sess in self.sessions.values_mut() {
            sess.queues.remove(&Dest::Provider(provider.to_owned()));
        }
    }

    /// Cancel the running turn of each session: for planted bugs.
    fn cancel_running(&mut self, sessions: impl IntoIterator<Item = String>) {
        for s in sessions {
            if let Some(t) = self.running_turn(&s) {
                self.begin_cancel(&s, &t, "owner", Vec::new());
            }
        }
    }

    /// A provider connects again: it is asked about every operation it was
    /// sent whose outcome is still open (rows 18 and 28; step R4).
    ///
    /// It proves its name with `credential`; one the kernel does not accept
    /// makes no connection (section 3.6, step 1).
    pub fn provider_connect(&mut self, provider: &str, credential: &str) -> Effect {
        self.call(|m| {
            if !m.proves(provider, credential) {
                return Some("unauthenticated".to_owned());
            }
            let connecting = m.providers.entry(provider.to_owned()).or_default();
            connecting.connected = true;
            connecting.connection += 1;
            connecting.credential = credential.to_owned();
            // The queries wait for the provider to read, like any action.
            // Row 28: an unknown outcome is asked about again at each
            // connection only until its query answers reach the configured
            // number.
            let limit = m.cfg.query_answers;
            let unbounded = m.has(Fault::QueryAnswersUnbounded);
            let gated = m.has(Fault::QueryNeedsOpenGate);
            // After a restart nothing is re-executed (step R4): a query,
            // never a second invoke.
            let verb = if m.has(Fault::RecoveryReinvokes) {
                "invoke"
            } else {
                "query"
            };
            let writes_too = m.has(Fault::UnknownWriteIsQueried);
            let queries: Vec<String> = m
                .ops
                .iter()
                .filter(|o| {
                    (o.provider == provider || (writes_too && o.kind == Kind::R))
                        && o.sent
                        && (!gated || m.sessions[&o.session].gate_open)
                        && (o.state == OpState::Dispatching
                            || (o.state == OpState::Unknown && (o.queries < limit || unbounded)))
                })
                .map(|o| format!("{provider} {verb} {}", o.call))
                .collect();
            m.providers
                .get_mut(provider)
                .expect("provider")
                .queries
                .extend(queries);
            None
        })
    }

    /// A provider stops or starts reading (its gate queue holds or drains).
    pub fn provider_reading(&mut self, provider: &str, reading: bool) -> Effect {
        self.call(|m| {
            m.providers.entry(provider.to_owned()).or_default().stalled = !reading;
            None
        })
    }

    /// The harness stops or starts reading.
    pub fn harness_reading(&mut self, s: &str, reading: bool) -> Effect {
        self.call(|m| {
            if let Some(sess) = m.sessions.get_mut(s) {
                sess.harness_stalled = !reading;
            }
            None
        })
    }

    /// The session's relay stops or starts reading its control channel.
    pub fn relay_reading(&mut self, s: &str, reading: bool) -> Effect {
        self.call(|m| {
            if let Some(sess) = m.sessions.get_mut(s) {
                sess.relay_stalled = !reading;
            }
            None
        })
    }

    /// A provider's answer to `provider.query` (row 28).
    pub fn query_answer(&mut self, call: &str, answer: &str) -> Effect {
        self.call(|m| {
            if m.drop_earlier(call) {
                return None;
            }
            let Some(op) = m.find_op(call) else {
                return Some("unknown_operation".to_owned());
            };
            if m.ops[op].state != OpState::Unknown {
                m.count("query_answer_ignored");
                return None;
            }
            let mut answered = m.ops[op].queries;
            if m.has(Fault::QueryLimitPerSession) {
                let s = m.ops[op].session.clone();
                answered = m.session_ops(&s).iter().map(|&i| m.ops[i].queries).sum();
            }
            if answered >= m.cfg.query_answers && !m.has(Fault::QueryAnswersUnbounded) {
                m.count("query_answer_over_limit");
                return None;
            }
            m.ops[op].queries += 1;
            m.commit(vec![format!("op.query_answer {call} answer={answer}")]);
            None
        })
    }

    // ----- storage and recovery (sections 3.3 and 3.10) -----------------

    /// Arm the judge's storage device: after `pass` more writes succeed, the
    /// next one fails and leaves `fault` on disk.
    pub fn arm_write_fault(&mut self, pass: u32, fault: WriteFault) -> Effect {
        self.storage.armed = Some((pass, fault));
        Effect::default()
    }

    /// The kernel restarts from what survived on disk and runs recovery,
    /// steps R0 to R6, before admitting anything. `unavailable` names the
    /// sessions whose containment the judge reports cannot be shown
    /// quiesced; `self_test` is the start-up self-test's result; `corrupt`
    /// makes a record other than the tail unreadable; `raise` is added to
    /// the store's bound before the log is read (section 3.10); `changed` is
    /// what the owner changed in the configuration.
    pub fn kernel_restart(
        &mut self,
        unavailable: &[String],
        self_test: bool,
        corrupt: bool,
        raise: Space,
        changed: &Changed,
    ) -> Effect {
        let keeps_revision = self.has(Fault::RecoveryKeepsRevision);
        let armed = self.storage.armed;
        // An unreadable record stays on the device, so a log found
        // untrusted is still untrusted at every later start (step R0).
        let untrusted = self.storage.untrusted && !self.has(Fault::UntrustedForgottenAtRestart);
        let now = self.now + self.late;
        // The credentials are the owner's files, not records of the log.
        let access = self.access.clone();
        // So are the accounts: they are the custodian's store.
        let accounts = self.accounts.clone();
        let events_of = self.events_of.clone();
        let log_read = self.log_read;
        let receipts_read = self.receipts_read;
        // What clients were told is the judge's observation, not the
        // kernel's state: it survives the restart.
        let notices = std::mem::take(&mut self.notices);
        let mut base = match self.durable.take() {
            Some(base) => *base,
            None => self.clone(),
        };
        base.ledger.bound = base.ledger.bound.map(|b| b + raise.units(&self.cfg));
        base.cfg.change(changed);
        // What survived stays the durable state until this start writes
        // something, so a start that fails recovers from the same base.
        *self = base.clone();
        self.durable = Some(Box::new(base));
        self.now = now;
        self.late = 0;
        self.envelope = None;
        self.access = access;
        self.access.drop_connections();
        self.accounts = accounts.restarted();
        self.events_of = events_of.restarted(&self.events_of);
        if self.has(Fault::DuplicatesForgottenAtRestart) {
            self.admitted.clear();
        }
        self.notices = notices;
        self.storage = Storage {
            armed,
            ..Storage::default()
        };
        self.counters.clear();
        self.sent.clear();
        self.log_read = log_read.min(self.log.len());
        self.receipts_read = receipts_read.min(self.receipts.len());
        self.receipt = None;
        // What survived may be from inside an earlier recovery pass.
        self.starting = false;
        if corrupt || untrusted || self.replay_refuses() {
            // Step R0: any record other than a torn tail that cannot be read
            // means the log cannot be trusted; the kernel admits nothing.
            self.storage.untrusted = true;
            return Effect {
                reply: Some("log_untrusted".to_owned()),
                sent: Vec::new(),
            };
        }
        // A limit that an event of the largest size does not fit refuses the
        // start, before anything is written (sections 3.8 and 3.12).
        if !self.cfg.carries_the_largest_event() && !self.has(Fault::SmallBoundStarts) {
            self.storage.refused = true;
            return Effect {
                reply: Some("config_refused".to_owned()),
                sent: Vec::new(),
            };
        }
        // This start's own records: from the starts paid for in advance, or
        // else from free space. With neither, the kernel ends every
        // session's processes, records nothing and admits nothing.
        self.ledger.release(|owner| *owner == Owner::Start);
        let start = Allowance::start(&self.cfg, self.live_sessions());
        if self.ledger.paid_starts > 0 {
            self.ledger.paid_starts -= 1;
        } else if !self.fits(start.units(&self.cfg)) && !self.has(Fault::UnpaidStartGoesOn) {
            self.storage.full = true;
            return Effect {
                reply: Some("store_full".to_owned()),
                sent: Vec::new(),
            };
        }
        self.ledger.pay(Owner::Start, start);
        for prov in self.providers.values_mut() {
            prov.connected = false;
            prov.stalled = false;
            prov.queries.clear();
        }
        for sess in self.sessions.values_mut() {
            sess.gate_open = false;
            sess.queues.clear();
            sess.harness_stalled = false;
            sess.relay_stalled = false;
        }
        // R0: a new epoch, higher than any in the log.
        self.epoch = if self.has(Fault::EpochReused) {
            2
        } else {
            self.epoch_in_log + 1
        };
        self.epoch_in_log = self.epoch;
        self.commit(vec![format!("kernel.started epoch={}", self.epoch)]);
        if !self.storage.latched && !self.has(Fault::SelfTestNotAnEvent) {
            self.record_unlogged(&format!("kernel.self_test passed={self_test}"));
        }
        self.settle();
        if self.storage.latched {
            // Section 3.10: if the epoch write fails, nothing is admitted.
            return Effect {
                reply: Some("storage_failed".to_owned()),
                sent: Vec::new(),
            };
        }
        // The epoch is written, so the recovery pass begins: what it records
        // about a session is paid for by this start.
        self.starting = true;
        // R1: containment, for every launch not recorded quiesced, and the
        // markers of launches recorded quiesced and not yet removed.
        let names: Vec<String> = self.sessions.keys().cloned().collect();
        let mut step = Vec::new();
        let mut shown_quiesced = Vec::new();
        for s in &names {
            let state = self.sessions[s].state;
            match state {
                SessionState::Opening
                | SessionState::Open
                | SessionState::Stopping
                | SessionState::Unavailable => {
                    if !self_test || unavailable.contains(s) {
                        let reason = if !self_test {
                            "self_test"
                        } else if self.has(Fault::DiagnosticAsReason) {
                            "scan_failed"
                        } else {
                            "not_quiesced"
                        };
                        step.push(format!("session.unavailable {s} reason={reason}"));
                        self.sess(s).state = SessionState::Unavailable;
                        if state != SessionState::Unavailable && !keeps_revision {
                            self.bump(s);
                        }
                    } else {
                        if !keeps_revision {
                            self.bump(s);
                        }
                        step.push(format!("session.quiesced {s}"));
                        step.push(format!("session.cleaned_up {s}"));
                        let sess = self.sess(s);
                        sess.markers_removed = true;
                        shown_quiesced.push(s.clone());
                    }
                }
                // A launch recorded quiesced whose markers are not recorded
                // removed, whether or not its session has closed since.
                SessionState::Closed if self.has(Fault::ClosedMarkersForgotten) => {}
                SessionState::Quiesced | SessionState::Closed
                    if !self.sessions[s].markers_removed =>
                {
                    step.push(format!("session.cleaned_up {s}"));
                    self.sess(s).markers_removed = true;
                }
                _ => {}
            }
        }
        self.recovery_step(step);
        self.resume_day_count();
        // R2 to R4: operations.
        if self.has(Fault::NotAppliedForgottenAtRestart) {
            self.forget_not_applied();
        }
        let mut step = Vec::new();
        let before: Vec<OpState> = self.ops.iter().map(|o| o.state).collect();
        for op in 0..self.ops.len() {
            let call = self.ops[op].call.clone();
            match (self.ops[op].state, self.ops[op].kind) {
                (OpState::Proposed | OpState::Awaiting, _) => {
                    step.push(format!("op.denied {call} reason=kernel_restart"));
                    self.ops[op].state = OpState::Denied;
                }
                (OpState::Dispatching, _)
                    if self.has(Fault::RecoveryTrustsTheQueue) && !self.ops[op].sent =>
                {
                    step.push(format!(
                        "op.cancelled {call} reason=not_sent cause=gate_closed"
                    ));
                    self.ops[op].state = OpState::Cancelled;
                }
                (OpState::Dispatching, Kind::N) if self.has(Fault::RecoveryDeniesDispatched) => {
                    step.push(format!("op.denied {call} reason=kernel_restart"));
                    self.ops[op].state = OpState::Denied;
                }
                (OpState::Dispatching, Kind::N) => {
                    step.push(format!(
                        "op.outcome_unknown {call} reason=kernel_restart scope=local"
                    ));
                    self.ops[op].state = OpState::Unknown;
                }
                (OpState::Dispatching, Kind::K) => {
                    step.push(format!(
                        "op.outcome_unknown {call} reason=kernel_restart scope=external"
                    ));
                    self.ops[op].state = OpState::Unknown;
                    // The invoke may have been sent: the provider is asked.
                    self.ops[op].sent = true;
                }
                // Row W8: that the relay did not say it had begun is no
                // evidence that it had not.
                (OpState::Dispatching, Kind::R)
                    if self.is_released(&call) && self.has(Fault::RecoveryTrustsTheRelay) =>
                {
                    step.push(format!(
                        "op.cancelled {call} reason=not_sent cause=gate_closed"
                    ));
                    self.ops[op].state = OpState::Cancelled;
                }
                (OpState::Dispatching, Kind::R) => {
                    step.push(format!(
                        "op.outcome_unknown {call} reason=kernel_restart scope=remote"
                    ));
                    self.ops[op].state = OpState::Unknown;
                }
                _ => {}
            }
        }
        let pos = self.recovery_step(step);
        for (op, state) in before.into_iter().enumerate() {
            if self.ops[op].state != state {
                self.ops[op].pos = pos;
            }
        }
        // R5: open turns end, and steers whose delivery is not recorded.
        let mut step = Vec::new();
        if !self.has(Fault::RecoveryLeavesTurnRunning) {
            for (t, turn) in &mut self.turns {
                if turn.state != TurnState::Ended {
                    if let Some(sess) = self.sessions.get_mut(&turn.session)
                        && !keeps_revision
                    {
                        sess.revision += 1;
                    }
                    step.push(format!("turn.ended {t} reason=kernel_restart"));
                    turn.state = TurnState::Ended;
                    turn.reason = "kernel_restart".to_owned();
                    turn.start_due = None;
                }
            }
        }
        let discard_written = !self.has(Fault::RecoveryLeavesWrittenSteer);
        for (label, steer) in &mut self.steers {
            if steer.state == SteerState::Accepted {
                step.push(format!("steer.delivery_unknown {label}"));
                steer.state = SteerState::DeliveryUnknown;
            } else if steer.state == SteerState::Written && discard_written {
                // Written, with no outcome: its instance is gone (step R1).
                step.push(format!("steer.discarded {label} cause=kernel_restart"));
                steer.state = SteerState::Discarded;
            }
        }
        let pos = self.recovery_step(step);
        for turn in self.turns.values_mut() {
            if turn.reason == "kernel_restart" && turn.end_pos == 0 {
                turn.end_pos = pos;
            }
        }
        // R5a: sessions R1 showed quiesced are quiesced, and close if a close
        // was requested.
        let mut step = Vec::new();
        for s in shown_quiesced {
            let sess = self.sess(&s);
            sess.state = SessionState::Quiesced;
            sess.restart_requested = false;
            if sess.close_requested {
                sess.state = SessionState::Closed;
                sess.revision += 1;
                step.push(format!("session.closed {s}"));
            }
        }
        self.recovery_step(step);
        // The start's records the judge does not render: the self-test's
        // result, and the resumed budget counts.
        let live = self.live_sessions();
        for (slot, count) in [("self-test", 1), ("day count", 1), ("session counts", live)] {
            self.ledger.charge(
                slot,
                &[(Owner::Start, slot)],
                Size::Record,
                count,
                &self.cfg,
            );
        }
        // The pass is over: only this epoch's provider violations are still
        // owed. Further starts are paid for again while there is room.
        self.starting = false;
        if let Some(start) = self.ledger.account(&Owner::Start) {
            start.retain_only("provider violations");
        }
        let next = Allowance::start(&self.cfg, self.live_sessions()).units(&self.cfg);
        while self.ledger.paid_starts < self.cfg.paid_starts
            && self.fits(next)
            && !self.has(Fault::StartsNotPaidFor)
        {
            self.ledger.paid_starts += 1;
        }
        self.settle();
        Effect {
            reply: Some("ok".to_owned()),
            sent: Vec::new(),
        }
    }

    fn recovery_step(&mut self, mut step: Step) -> usize {
        step.sort();
        let pos = self.commit(step);
        self.settle();
        pos
    }

    // ----- the clock -----------------------------------------------------

    /// Advance the judge's clock by `ms`, firing every deadline that passes,
    /// in time order.
    pub fn advance(&mut self, ms: u64) -> Effect {
        self.call(|m| {
            m.pass_time(ms);
            None
        })
    }

    /// The clock moves on by `ms` and the kernel's own timers are late: what
    /// falls due stays pending until the next step, before which it is
    /// applied (section 3.9, "The clock goes first").
    pub fn advance_late(&mut self, ms: u64) -> Effect {
        if let Some(down) = self.down() {
            return down;
        }
        self.late += ms;
        Effect::default()
    }

    /// Whether something may have fallen due that no step has applied yet:
    /// when a kernel's late timer fires is its own affair, so nothing can be
    /// observed until the next step.
    pub fn timers_late(&self) -> bool {
        self.late > 0
    }

    fn pass_time(&mut self, ms: u64) {
        let target = self.now + ms;
        while let Some((due, timer)) = self.next_timer(target) {
            self.tick_native(due.saturating_sub(self.now));
            self.now = self.now.max(due);
            self.fire(timer);
            self.settle();
            if self.storage.latched {
                // The kernel is fail-stop: its clock no longer acts.
                return;
            }
            self.flush();
            self.settle();
        }
        self.tick_native(target - self.now);
        self.now = target;
    }

    fn native_clock_runs(&self, op: usize) -> bool {
        let o = &self.ops[op];
        let tool_runs = o.kind == Kind::N
            && o.state == OpState::Dispatching
            && o.sent
            && o.class != Class::Subagent
            && self
                .turns
                .get(&o.turn)
                .is_some_and(|t| t.state == TurnState::Running);
        let everywhere = self.has(Fault::AnyApprovalPausesTheClock);
        let writes_run_it = self.has(Fault::WriteApprovalRunsNativeClock);
        let approval_pending = self.ops.iter().any(|other| {
            other.state == OpState::Awaiting
                && (everywhere || other.session == o.session)
                && !(writes_run_it && other.kind == Kind::R)
        });
        tool_runs && (!approval_pending || self.has(Fault::NativeClockRunsDuringApproval))
    }

    fn tick_native(&mut self, dt: u64) {
        for op in 0..self.ops.len() {
            if self.native_clock_runs(op) {
                self.ops[op].native_elapsed += dt;
            }
        }
    }

    fn next_timer(&self, limit: u64) -> Option<(u64, Timer)> {
        let mut best: Option<(u64, Timer)> = None;
        let backwards = self.has(Fault::DueOutOfOrder);
        let mut consider = |due: u64, timer: Timer| {
            let sooner = |d: u64| if backwards { due > d } else { due < d };
            if due <= limit && best.as_ref().is_none_or(|(d, _)| sooner(*d)) {
                best = Some((due, timer));
            }
        };
        for (i, o) in self.ops.iter().enumerate() {
            match o.state {
                OpState::Awaiting => consider(o.expiry, Timer::Approval(i)),
                OpState::Dispatching if o.kind == Kind::K => {
                    consider(
                        o.dispatched_at + self.cfg.provider_deadline,
                        Timer::Provider(i),
                    );
                }
                OpState::Dispatching if o.kind == Kind::R => {
                    if let Some(due) = self.upstream_due(i) {
                        consider(due, Timer::Upstream(i));
                    }
                }
                OpState::Dispatching if self.native_clock_runs(i) => {
                    let left = self.cfg.native_deadline.saturating_sub(o.native_elapsed);
                    consider(self.now + left, Timer::Native(i));
                }
                _ => {}
            }
        }
        for (t, turn) in &self.turns {
            if turn.state == TurnState::Cancelling {
                consider(turn.cancel_due, Timer::Cancel(t.clone()));
            }
            if let (TurnState::Running, Some(due)) = (turn.state, turn.start_due) {
                consider(due, Timer::SteerStart(turn.session.clone()));
            }
        }
        for (s, sess) in &self.sessions {
            if sess.state == SessionState::Opening {
                consider(sess.launch_due, Timer::Launch(s.clone()));
            }
            // A closed or abandoned session's grant ended with it.
            let ended = matches!(sess.state, SessionState::Closed | SessionState::Abandoned);
            if let Some(due) = sess.grant_expiry
                && !sess.revoked
                && !ended
                && !self.has(Fault::GrantExpiryIgnored)
            {
                consider(due, Timer::Grant(s.clone()));
            }
        }
        best
    }

    fn fire(&mut self, timer: Timer) {
        match timer {
            Timer::Approval(op) => {
                // Row 9.
                let call = self.ops[op].call.clone();
                let pos = self.commit(vec![format!("op.denied {call} reason=expired")]);
                self.set_state(op, OpState::Denied, pos);
                self.answer_refused(op, "expired");
            }
            Timer::Provider(op) => {
                let call = self.ops[op].call.clone();
                if self.queued(op) && !self.has(Fault::QueuedInvokeLeavesAfterDeadline) {
                    // Row 29.
                    self.take_back(op);
                    let pos = self.commit(vec![format!(
                        "op.cancelled {call} reason=not_sent cause=deadline"
                    )]);
                    self.set_state(op, OpState::Cancelled, pos);
                    self.answer_refused(op, "cancelled");
                } else {
                    // Row 13.
                    let pos = self.commit(vec![format!(
                        "op.outcome_unknown {call} reason=timeout scope=external"
                    )]);
                    self.set_state(op, OpState::Unknown, pos);
                    self.tell_unknown(op);
                }
            }
            Timer::Upstream(op) => self.no_answer(op),
            Timer::Native(op) => {
                // Row 23.
                let s = self.ops[op].session.clone();
                let t = self.ops[op].turn.clone();
                self.begin_cancel(&s, &t, "op_deadline", Vec::new());
            }
            Timer::Cancel(t) => {
                // Rows T6 and 16a.
                let s = self.turns[&t].session.clone();
                let reason = self.cancel_reason(&t);
                self.step_with(&s, |m, step| {
                    step.push(format!("turn.ended {t} reason={reason}"));
                    let turn = m.turns.get_mut(&t).expect("turn");
                    turn.state = TurnState::Ended;
                    turn.reason = reason.to_owned();
                    m.stop(&s, "cancel_deadline", "no_result", step);
                });
            }
            Timer::Launch(s) => {
                self.step_with(&s, |m, step| {
                    m.stop(&s, "launch_deadline", "session_stopped", step)
                });
            }
            // A grant's own expiry is a revocation made by the clock.
            Timer::Grant(s) => self.revoke_inner(&s, "expiry"),
            Timer::SteerStart(s) => {
                // Row T10a: a turn begun by row T10 was not reported started.
                self.harness_violation_inner(&s);
            }
        }
    }

    // ----- observation ---------------------------------------------------

    /// The log's steps since the last call, each a list of records.
    pub fn take_log(&mut self) -> Vec<Vec<String>> {
        let out = self.unread_log();
        self.log_read = self.log.len();
        out
    }

    /// The same, and they stay unread.
    pub fn unread_log(&self) -> Vec<Vec<String>> {
        // The order of records inside one durable step is not specified, so
        // they are compared as a sorted list.
        self.log[self.log_read..]
            .iter()
            .map(|step| {
                let mut step = step.clone();
                // Kernel-internal (section 3.12), like a receipt.
                step.retain(|record| !record.starts_with("budget.day_count"));
                step.sort();
                step
            })
            .filter(|step| !step.is_empty())
            .collect()
    }

    /// The receipts written since the last call, each with the records of
    /// its durable step.
    pub fn take_receipts(&mut self) -> Vec<String> {
        let out = self.receipts[self.receipts_read..].to_vec();
        self.receipts_read = self.receipts.len();
        out
    }

    /// An operation's state and, for a refusal or an unknown outcome, the
    /// reason its last record gave.
    pub fn op_state(&self, call: &str) -> Option<OpState> {
        self.find_op(call).map(|op| self.ops[op].state)
    }

    /// A session's state.
    pub fn session_state(&self, s: &str) -> Option<SessionState> {
        self.session(s).map(|x| x.state)
    }

    /// A session's revision.
    pub fn session_revision(&self, s: &str) -> Option<u64> {
        self.session(s).map(|x| x.revision)
    }

    /// A turn's state and end reason.
    pub fn turn_state(&self, t: &str) -> Option<(TurnState, String)> {
        self.turns.get(t).map(|x| (x.state, x.reason.clone()))
    }

    /// A steer's state.
    pub fn steer_state(&self, label: &str) -> Option<SteerState> {
        self.steers.get(label).map(|x| x.state)
    }

    /// Whether the session has a recovery hold (section 5), and the calls of
    /// the operations it shows.
    pub fn hold(&self, s: &str) -> Vec<String> {
        if !self.sessions.contains_key(s) {
            return Vec::new();
        }
        self.uncovered(s)
            .into_iter()
            .map(|i| self.ops[i].call.clone())
            .collect()
    }

    /// The notices told to connected clients since the last call.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// The in-memory counters (counted, not recorded).
    pub fn counter(&self, what: &str) -> u64 {
        self.counters.get(what).copied().unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Policy {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Allow,
    Ask,
    Hold,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Timer {
    Approval(usize),
    Provider(usize),
    /// A write's answer is due (row W6).
    Upstream(usize),
    Native(usize),
    Cancel(String),
    Launch(String),
    Grant(String),
    SteerStart(String),
}
