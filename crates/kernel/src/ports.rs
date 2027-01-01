//! The kernel's ports: the traits other components plug into.
//!
//! The kernel is a deterministic state machine. It never spawns, sleeps or
//! reads a clock: every input arrives as a method call that carries the time,
//! and every effect leaves through one of these traits after the step that
//! authorises it is durable.
//!
//! | Port | Who implements it | Rows |
//! |---|---|---|
//! | [`Backend`] | the macOS backend (containment and relay launch); [`fake`](crate::fake) in tests | S1 to S11, R1 |
//! | [`Custodian`] | the enrolment interface (section 4.3); [`fake`](crate::fake) in tests | S1, S3, S8; step 7's account checks |
//! | [`StepObserver`] | the event interface (section 3.12) | every durable step |
//! | [`Transport`] | the harness adapter and provider connections | the send gate (section 3.9) |
//!
//! Inputs from the harness adapter ([`HarnessEvent`]) and from providers
//! ([`ProviderMsg`]) are method calls on the kernel. The relay port follows
//! with the budget rows. The version 1 policy is not a port: it is the
//! kernel's own table ([`policy`](crate::policy), section 3.11).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::ids::{CredentialRef, InstanceNo, Position, ProviderName, SessionId, ToolName, TurnId};
use crate::network::{NetworkGrant, NetworkProfile};
use crate::op::{ApprovalId, OpId, QueryAnswer, ReportKind};
use crate::record::{Digest, LaunchParams, Step};

/// The start-up self-test's result (step R1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelfTestReport {
    /// Whether it passed. If not, no local session starts.
    pub passed: bool,
    /// Quarantined reservations that another program had taken, so they
    /// could not be bound again (section 3.5). Never allocated.
    pub unbound: Vec<String>,
}

/// What containment found (rows S5 and S6, step R1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainOutcome {
    /// A clean scan: no process of the launch is left.
    Quiesced,
    /// The backend's restart evidence shows a restart since the launch (row
    /// S10). Reserved: not to be used until the boot identity is checked.
    Rebooted,
    /// Containment ended what it found and could not show a clean scan
    /// (`session.unavailable {not_quiesced}`). The text is a diagnostic.
    Unavailable(String),
    /// Containment could not tell which processes are the session's
    /// (`session.unavailable {membership_unknown}`). The text is a
    /// diagnostic.
    MembershipUnknown(String),
}

/// A backend failure that refuses an admission, with the backend's reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

/// What runs and contains a session's processes (section 2, "Backend").
///
/// Calls are made only after the step that authorises them is durable,
/// except [`reserve`](Backend::reserve), which is a guard of rows S1 and S8
/// and is released if the step is not written.
pub trait Backend {
    /// The backend's name, recorded in `session.opening`.
    fn kind(&self) -> &str;

    /// Step R1: the start-up self-test. Also binds every quarantined
    /// reservation again, before any session opens.
    fn self_test(&mut self, quarantined: &[String]) -> SelfTestReport;

    /// Rows S1 and S8, guard: make the reservation (on macOS: bind a relay
    /// port outside the quarantine) and render the launch parameters.
    fn reserve(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        quarantined: &[String],
    ) -> Result<LaunchParams, BackendError>;

    /// The launch parameters [`reserve`](Self::reserve) renders for a new
    /// session, at their largest. Row 1 checks a call that opens a session
    /// against them (`LIM-call-size`, revision 24), so that the owner is
    /// never asked to approve a session that could not be opened. Reserves
    /// nothing.
    fn largest_launch(&self) -> LaunchParams;

    /// Give back a reservation whose step was not written.
    fn unreserve(&mut self, params: &LaunchParams);

    /// Rows S1 and S8, after `session.opening` is durable: start the relay
    /// and run the gated launch. A launch step that fails is answered
    /// through [`Kernel::launch_failed`](crate::Kernel::launch_failed) (row
    /// S3); the completed launch handshake arrives as
    /// [`HarnessEvent::Ready`] through
    /// [`Kernel::harness`](crate::Kernel::harness) (row S2).
    ///
    /// `credentials` (revision 21, section 4.3) are the blocks the custodian
    /// issued for this launch, one for each profile the relay serves, each
    /// already recorded durably as `relay.credential_issued`. The backend
    /// writes them, unchanged, to the relay's enrolment frame and writes
    /// the values nowhere else.
    ///
    /// `write_roots` are the session grant's write roots, resolved (section
    /// 4: "the session's executable, read and write roots (from the grant,
    /// resolved)"). The backend's containment lets the session write them,
    /// besides the session's own directories, and nothing else.
    ///
    /// `instructions` is the digest of the session's instructions, as its
    /// open gave it and `session.opening` records it (section 4.6). The
    /// kernel holds no text: the backend knows the texts it can deliver by
    /// their digests. Every launch of a session gets the same digest.
    fn launch(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
        credentials: &[CredentialBlock],
        write_roots: &BTreeSet<String>,
        instructions: Digest,
    );

    /// Section 4.7.4 (`RENEW`), after the block's `relay.credential_issued`
    /// is durable: hand a running launch's relay the block that replaces the
    /// one it holds for the block's profile. Requests that are being
    /// forwarded finish on the old one. Called only for a launch that was
    /// given a block for that profile, and never from a call a relay is
    /// waiting on. The kernel is busy until this returns, and a relay's next
    /// ask waits for it, so the backend must not wait for the relay here. It
    /// writes the value nowhere else.
    fn reenrol(&mut self, session: SessionId, instance: InstanceNo, block: &CredentialBlock);

    /// Rows S3, S4 and S7, after `session.stopping` is durable: stop the
    /// relay answering, then end the session by containment. The backend
    /// answers later through
    /// [`Kernel::containment_returned`](crate::Kernel::containment_returned).
    ///
    /// **It must answer for every instance it is asked to stop**, including
    /// one whose [`launch`](Backend::launch) was never called: row S3 with
    /// `credential_unavailable` (revision 21, section 4.3) stops an instance
    /// that was reserved and never launched. Containment that finds nothing
    /// of the launch answers [`ContainOutcome::Quiesced`]. The session stays
    /// `stopping`, and its reservation is held, until the answer arrives:
    /// the kernel releases the reservation only at row S5.
    fn stop(&mut self, session: SessionId, instance: InstanceNo);

    /// Step R1: end a launch recorded under an earlier epoch and report
    /// whether it is gone. Blocking: nothing is admitted until recovery is
    /// done.
    fn recover(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
    ) -> ContainOutcome;

    /// Row S5: the clean-up (on macOS: remove the markers).
    fn cleanup(&mut self, session: SessionId, instance: InstanceNo) -> Result<(), BackendError>;

    /// Row S5: release the reservation (on macOS: the relay's port).
    fn release(&mut self, params: &LaunchParams);

    /// Section 3.10, fail-stop point 4: end every session's processes by
    /// containment and shut every relay, writing nothing.
    fn kill_all(&mut self);
}

/// Told of every durable step, after its flush receipt, in log order.
///
/// The event interface implements this. It must not block and must not call
/// back into the kernel.
pub trait StepObserver {
    /// `step` is durable at `position`. The `index` of an event within it is
    /// its index in `step.records`.
    fn durable(&mut self, position: Position, step: &Step);

    /// Step R0: `step` was durable at `position` before this start, and the
    /// start has replayed it. Called for every replayed step, in log order,
    /// only once every one of them has passed the start's checks, and before
    /// the start writes its epoch. A start that finds the log untrusted
    /// delivers none. The default does nothing.
    fn replayed(&mut self, position: Position, step: &Step) {
        let _ = (position, step);
    }

    /// Section 3.10, fail-stop point 5: tell connected clients that every
    /// session is unavailable with reason `storage`, from memory.
    fn storage_failed(&mut self, sessions: &[SessionId]);
}

/// An observer that drops everything.
#[derive(Debug, Default)]
pub struct NullObserver;

impl StepObserver for NullObserver {
    fn durable(&mut self, _: Position, _: &Step) {}
    fn storage_failed(&mut self, _: &[SessionId]) {}
}

// ---- The send gate's destinations and actions (section 3.9) ---------------

/// A destination of a session's send gate. Each has its own queue.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dest {
    /// The session's current harness instance.
    Harness,
    /// One provider, by its configured name.
    Provider(ProviderName),
}

/// Why the kernel answered deny (row 1a's reasons, and the rows' own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyCode {
    /// Row 1a.
    NoRunningTurn,
    /// Row 1a.
    StaleInstance,
    /// Row 1a.
    UnknownTool,
    /// Row 1a (revision 24, `LIM-call-size`): the call is too large to
    /// record. The model is told both sizes, so that it can split the work.
    TooLarge {
        /// What was too large.
        what: Oversize,
        /// Its size, in bytes.
        size: u64,
        /// The most it may be, in bytes.
        limit: u64,
    },
    /// Row 1a.
    Limit,
    /// Row 1a.
    Capacity,
    /// Row 2.
    Policy,
    /// Row 8.
    Approver,
    /// Row 9.
    Expired,
    /// Rows 5 and 7.
    StaleAuthority,
    /// Row 5.
    ProviderUnavailable,
    /// Rows 10 and 29: the reason to run it is gone.
    Cancelled,
    /// Row 1b: a second report of a kind already seen, or a report for an
    /// operation that is finished.
    Repeat,
}

/// What was too large in a call denied `too_large`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Oversize {
    /// The canonical operation, the tool's name and its arguments: over the
    /// call limit.
    Call,
    /// The rest of the call's record, for example its tool-call ID: over a
    /// control record's bound.
    Record,
    /// For a tool that opens a session, the `session.opening` its arguments
    /// would make: over a control record's bound.
    Opening,
}

/// An action for the harness instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessAction {
    /// Answer a hook or permission request (N), or a hook or permission
    /// request for a Mitzo tool, which is answered allow with no operation.
    Answer {
        /// The tool-call ID.
        tool_call: String,
        /// Which report it answers.
        report: ReportKind,
        /// Allow or deny.
        allow: bool,
        /// Why, for a deny.
        reason: Option<DenyCode>,
    },
    /// Row 12: a Mitzo tool's result, bounded, returned on its in-band call.
    InBandResult {
        /// The in-band call.
        call: String,
        /// Whether the tool succeeded.
        ok: bool,
        /// The content, cut to the result bound.
        content: String,
        /// Whether it was cut.
        truncated: bool,
    },
    /// Row 13: the outcome is unknown; the harness must not retry.
    InBandUnknown {
        /// The in-band call.
        call: String,
    },
    /// Rows 2 to 10 and 29 for a Mitzo tool: it was not run.
    InBandNotRun {
        /// The in-band call.
        call: String,
        /// Why.
        reason: DenyCode,
    },
    /// Rows T1 and S2: a turn's input, carrying the kernel's identifier: one
    /// frame for each part (a seed, then the prompt), rendered by
    /// `mitzo_harness::frame::render` under the input's identifier.
    Prompt {
        /// The input's identifier: the turn.
        input: TurnId,
        /// The rendered frames, written as one input with nothing between.
        frames: Vec<String>,
    },
    /// Row T9: a steer, written into the running turn, framed the same way.
    Steer {
        /// The steer's identifier.
        steer: TurnId,
        /// The rendered frame.
        frames: Vec<String>,
    },
    /// Row T4: interrupt the turn.
    Interrupt {
        /// The turn.
        turn: TurnId,
    },
}

/// An action for a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderAction {
    /// Row 4: run the tool. The operation ID is the provider's idempotency
    /// key; the session ID is set by the kernel, never taken from the call.
    Invoke {
        /// The operation.
        op: OpId,
        /// The calling session.
        session: SessionId,
        /// The tool.
        tool: ToolName,
        /// The canonical arguments.
        args: serde_json::Value,
        /// The deadline.
        deadline: u64,
    },
    /// Row 14: stop it, best effort. Starts no effect.
    Cancel {
        /// The operation.
        op: OpId,
    },
    /// Rows 18 and 28: what became of it?
    Query {
        /// The operation.
        op: OpId,
    },
}

/// An action leaving a send gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outbound {
    /// To the harness instance.
    Harness(HarnessAction),
    /// To a provider.
    Provider(ProviderAction),
}

/// Whether a transport took an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// Taken: from now on the action counts as sent, even if only part of it
    /// is written (section 2).
    Sent,
    /// The destination cannot take it now; it stays queued.
    Full,
}

/// Carries actions out of the kernel. Never blocks: an action that cannot be
/// taken at once is answered [`Delivery::Full`], and the kernel tries again
/// when told [`Kernel::transport_ready`](crate::Kernel::transport_ready).
pub trait Transport {
    /// Try to hand `action` to `dest` for `session`. For a provider, the
    /// transport uses that provider's current connection.
    fn try_send(&mut self, session: SessionId, dest: &Dest, action: &Outbound) -> Delivery;

    /// Row 13 and section 3.7: drop a provider connection.
    fn drop_connection(&mut self, provider: &ProviderName, connection: crate::op::ConnectionId);
}

// ---- Inputs ---------------------------------------------------------------

/// What the harness adapter reports, as adapter events (section 2,
/// "Harness"). The adapter maps the harness's own messages onto these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessEvent {
    /// Row S2 (revision 20): the adapter's whole launch handshake is
    /// complete: what the harness needs before it can take a prompt.
    Ready,
    /// Row S2 (revision 20): a handshake step failed or was refused. It is
    /// a failed launch step (row S3).
    HandshakeFailed {
        /// What failed, bounded by the kernel.
        detail: String,
    },
    /// A pre-tool hook request.
    Hook {
        /// The tool-call ID.
        tool_call: String,
        /// The tool.
        tool: ToolName,
        /// Its arguments.
        args: serde_json::Value,
    },
    /// A permission request.
    Permission {
        /// The tool-call ID.
        tool_call: String,
        /// The tool.
        tool: ToolName,
        /// Its arguments.
        args: serde_json::Value,
    },
    /// An in-band call of a Mitzo tool (section 4.2).
    InBand {
        /// The tool-call ID, or the in-band request's own ID (section 2).
        call: String,
        /// The tool.
        tool: ToolName,
        /// Its arguments.
        args: serde_json::Value,
    },
    /// A native tool's result.
    ToolResult {
        /// The tool-call ID.
        tool_call: String,
        /// Its error flag.
        is_error: bool,
        /// Its content.
        content: String,
    },
    /// The harness withdrew a request, or cancelled its in-band call.
    Withdraw {
        /// The tool-call ID or in-band call.
        tool_call: String,
    },
    /// What became of an input, by the kernel's identifier (section 3.5,
    /// the adapter-event table).
    InputQueued {
        /// The input.
        input: TurnId,
    },
    /// An input started.
    InputStarted {
        /// The input.
        input: TurnId,
    },
    /// An input completed.
    InputCompleted {
        /// The input.
        input: TurnId,
    },
    /// An input was cancelled.
    InputCancelled {
        /// The input.
        input: TurnId,
    },
    /// The harness refused an input and will never run it (row T9b).
    InputRefused {
        /// The input.
        input: TurnId,
    },
    /// A turn was announced (row T10a checks it against the input that
    /// started last).
    TurnAnnounced,
    /// An interrupt left these inputs queued.
    StillQueued {
        /// The inputs.
        inputs: Vec<TurnId>,
    },
    /// Display-only content of the running turn that is not an operation:
    /// the model's output, and usage and compaction reports (section 3.12,
    /// `turn.content`), each counted against the turn's content limit
    /// (section 3.10). Tool calls and tool results are counted from their
    /// operation records.
    Content {
        /// Which kind of content.
        kind: crate::record::ContentKind,
        /// The text.
        text: String,
    },
    /// A turn's result, naming the input its turn belongs to.
    TurnResult {
        /// The input (the turn's ID).
        input: TurnId,
        /// Its error flag (never its subtype; section 3.5).
        is_error: bool,
    },
    /// The instance exited, or its channel closed or failed.
    Exited,
    /// A message the adapter could not read, or one outside the protocol
    /// (section 3.7). Never display-only content: that is dropped earlier.
    Invalid {
        /// What it was, bounded by the kernel.
        detail: String,
    },
}

/// What a provider sends, on an authenticated connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderMsg {
    /// A new connection, authenticated as the provider's name.
    Connected,
    /// The connection was lost. Alone, not a trigger for sent invokes.
    Lost,
    /// Rows 12 and 18: a result.
    Result {
        /// The operation.
        op: OpId,
        /// Whether the tool succeeded.
        ok: bool,
        /// The content.
        content: String,
        /// Rows 12 and 18 (revision 20): a failure for an operation the
        /// provider never applied, which it may say only on the strength of
        /// a durable no-apply record. With a success it makes the message
        /// invalid, as [`ProviderMsg::Invalid`] for this operation.
        not_applied: bool,
    },
    /// Row 28: an answer to a query.
    QueryAnswer {
        /// The operation.
        op: OpId,
        /// The answer.
        answer: QueryAnswer,
    },
    /// Section 3.7: a message outside the protocol.
    Invalid {
        /// The operation it was for, if it can be tied to one.
        op: Option<OpId>,
        /// What it was.
        detail: String,
    },
}

/// The owner's answer to an approval (rows 6 to 8 and 11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalAnswer {
    /// The approval it answers.
    pub approval: ApprovalId,
    /// Approve or reject.
    pub approve: bool,
}

// ---- Manifests, accounts and the random source (revision 20) --------------

/// What a launch manifest declares its harness can do (section 4.6). Every
/// capability is off unless an admission has shown it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Row T4: the harness's interrupt stops a tool that is already
    /// running. Off for every harness until an admission shows otherwise.
    pub interrupt_stops_tools: bool,
    /// Rows T9 to T10a: steering.
    pub steering: bool,
    /// Rule `START-kind`: a resume may follow an account change.
    pub resume_across_accounts: bool,
}

/// An admitted launch manifest, selected by the harness kind an open names
/// (section 4.6). Its digest covers everything the kernel reads of it, the
/// tool table included (section 3.11: "one versioned table, part of the
/// launch manifest and covered by its digest"), so it is computed, never
/// supplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    digest: crate::record::Digest,
    body: ManifestBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ManifestBody {
    document: crate::record::Digest,
    accounts: std::collections::BTreeMap<String, BTreeSet<String>>,
    capabilities: Capabilities,
    tools: crate::policy::ToolTable,
    approval_hold_ms: u64,
    prototype: bool,
    /// Left out when empty, so that a manifest with no network keeps the
    /// digest it was admitted under.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    network: BTreeSet<NetworkProfile>,
}

impl Manifest {
    /// A manifest. `document` is the digest of the rest of the manifest
    /// (harness, profile template, roots), which the kernel records and does
    /// not read; `accounts` lists, for each account kind it allows, the
    /// models it allows; `tools` is its tool table; `approval_hold_ms` is
    /// the hold its admission showed to work (suite 4), which caps the
    /// approval expiry of its sessions (sections 3.8 and 4.6). It is not
    /// marked a prototype: see [`prototype`](Self::prototype). It names no
    /// network profile: see [`with_network`](Self::with_network).
    pub fn new(
        document: crate::record::Digest,
        accounts: std::collections::BTreeMap<String, BTreeSet<String>>,
        capabilities: Capabilities,
        tools: crate::policy::ToolTable,
        approval_hold_ms: u64,
    ) -> Self {
        Self::sealed(ManifestBody {
            document,
            accounts,
            capabilities,
            tools,
            approval_hold_ms,
            prototype: false,
            network: BTreeSet::new(),
        })
    }

    /// The same manifest marked a prototype (section 4.6, decision D3): one
    /// that may carry the owner's own sessions before the release gate, and
    /// to which no release is ever tied. The mark is covered by the digest,
    /// so a prototype and the same manifest unmarked never share one.
    #[must_use]
    pub fn prototype(self) -> Self {
        Self::sealed(ManifestBody {
            prototype: true,
            ..self.body
        })
    }

    /// The same manifest naming these network profiles (sections 4.6 and
    /// 4.7), covered by the digest. Only a session of a manifest that names
    /// one is given a network grant, and only its launches are issued the
    /// profile's credential.
    #[must_use]
    pub fn with_network(self, profiles: BTreeSet<NetworkProfile>) -> Self {
        Self::sealed(ManifestBody {
            network: profiles,
            ..self.body
        })
    }

    fn sealed(body: ManifestBody) -> Self {
        let bytes =
            serde_json::to_vec(&body).unwrap_or_else(|e| unreachable!("a manifest encodes: {e}"));
        Self {
            digest: crate::record::Digest::of(&bytes),
            body,
        }
    }

    /// Its digest, recorded in `session.opening`.
    pub fn digest(&self) -> crate::record::Digest {
        self.digest
    }

    /// For each account kind it allows, the models it allows.
    pub fn accounts(&self) -> &std::collections::BTreeMap<String, BTreeSet<String>> {
        &self.body.accounts
    }

    /// What its harness can do.
    pub fn capabilities(&self) -> Capabilities {
        self.body.capabilities
    }

    /// Its tool table (sections 3.11 and 4.6). A tool it does not name is
    /// refused (row 1a, `unknown_tool`).
    pub fn tools(&self) -> &crate::policy::ToolTable {
        &self.body.tools
    }

    /// The hold its admission showed to work, in milliseconds: the longest
    /// approval expiry its sessions may have (sections 3.8 and 4.6).
    pub fn approval_hold_ms(&self) -> u64 {
        self.body.approval_hold_ms
    }

    /// Whether it is marked a prototype (section 4.6, decision D3).
    pub fn is_prototype(&self) -> bool {
        self.body.prototype
    }

    /// The network profiles it names. None means no network.
    pub fn network(&self) -> &BTreeSet<NetworkProfile> {
        &self.body.network
    }
}

/// An enrolled credential's state, as the custodian reports it (section
/// 4.3, `account.status`; section 3.12's closed list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    /// Enrolled and usable.
    Usable,
    /// Enrolled, and its expiry has passed.
    Expired,
    /// Enrolled, and its upstream refused it.
    Refused,
    /// No credential is enrolled under the label.
    NotEnrolled,
    /// There is a file under the label and it cannot be used (revision 27,
    /// `ENROL-unreadable`). Nothing starts on it. Shown as `unreadable` or
    /// `unknown`, by the reason.
    Unusable(FileReason),
}

/// Why an account's file cannot be used (revision 27, section 4.3, rule
/// `ENROL-unreadable`): the first that fits, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileReason {
    /// The system did not let the custodian read it. A custodian answers
    /// this with a [`StatusError`]; only the accounts read has it as a state.
    ReadFailed,
    /// Other users of the Mac may read or change it.
    Exposed,
    /// It is whole, and has something this version does not know: a newer
    /// one saved it.
    Newer,
    /// What is there is not an account.
    Damaged,
}

impl FileReason {
    /// Whether the account is `unreadable`, and so can be removed from a
    /// device. If not it is `unknown`: its key may be good.
    pub fn is_unreadable(self) -> bool {
        matches!(self, Self::Exposed | Self::Damaged)
    }

    /// Its name on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadFailed => "read_failed",
            Self::Exposed => "exposed",
            Self::Newer => "newer",
            Self::Damaged => "damaged",
        }
    }
}

/// One label's entry in the kernel's view of the custodian (section 4.3,
/// `account.status {label}`): never the secret. The open's account checks
/// (step 7) read this view; the launch's
/// [`issue`](Custodian::issue) is the authority (R6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Its kind (for example `anthropic-api`). Empty when not enrolled, and
    /// when its file cannot be used and does not give a kind the custodian
    /// knows.
    pub kind: String,
    /// Its state.
    pub state: AccountState,
    /// When it expires, in the kernel's milliseconds, if it does.
    pub expiry: Option<u64>,
    /// The models the custodian says it allows. Informational: shown by the
    /// accounts read (section 3.12). Step 7 checks the model against the
    /// manifest's list for the account's kind, as section 3.5 names it.
    pub models: BTreeSet<String>,
    /// When and by which way it was added (revision 24, `ENROL-key`). None
    /// for one enrolled before that was kept.
    pub added: Option<Added>,
    /// Which credential it holds (revision 26, `ENROL-change`).
    pub credential: CredentialRef,
}

/// When a credential was added, or put in place of an earlier one, and by
/// which way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Added {
    /// In milliseconds since the Unix epoch.
    pub at: u64,
    /// The way.
    pub by: AddedBy,
}

/// The way a credential was added. It never says which device: every device
/// reaches the kernel over the gateway's one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddedBy {
    /// The owner's command at the Mac.
    Mac,
    /// `account.add_key` or `account.replace_key`, over the owner's client
    /// connection.
    Client,
}

impl Account {
    /// A usable account of `kind` that never expires and lists no models.
    pub fn usable(kind: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            state: AccountState::Usable,
            expiry: None,
            models: BTreeSet::new(),
            added: None,
            credential: CredentialRef::None,
        }
    }

    /// The answer for a label with nothing enrolled.
    pub fn not_enrolled() -> Self {
        Self {
            kind: String::new(),
            state: AccountState::NotEnrolled,
            expiry: None,
            models: BTreeSet::new(),
            added: None,
            credential: CredentialRef::None,
        }
    }

    /// The answer for a file that cannot be used: its kind, if that can be
    /// read, and nothing else of what is in it.
    pub fn unusable(reason: FileReason, kind: Option<&str>) -> Self {
        Self {
            kind: kind.unwrap_or_default().to_owned(),
            state: AccountState::Unusable(reason),
            ..Self::not_enrolled()
        }
    }

    /// Whether a session may be opened on it, as far as its state says: there
    /// is an account, and its file can be used.
    pub fn is_held(&self) -> bool {
        !matches!(
            self.state,
            AccountState::NotEnrolled | AccountState::Unusable(_)
        )
    }

    /// Whether its credential has expired at `now`: reported expired, or
    /// its expiry has passed.
    pub fn expired_at(&self, now: u64) -> bool {
        self.state == AccountState::Expired || self.expiry.is_some_and(|e| e <= now)
    }
}

/// A profile a relay serves, each taking at most one block of the
/// enrolment frame (section 4.3, "The enrolment frame, second version").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialProfile {
    /// The model account the session runs under.
    Model,
    /// The session's GitHub App installation token (section 4.7). Asked for
    /// only for a session with a network grant, under a manifest that names
    /// [`NetworkProfile::Github`].
    Github,
}

/// Section 4.3, `credential.issue {label, profile, session, launch, scope}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueRequest {
    /// The enrolled credential, by its label: the session's account, or the
    /// grant's App.
    pub label: String,
    /// The profile the block is for.
    pub profile: CredentialProfile,
    /// The session.
    pub session: SessionId,
    /// The launch.
    pub instance: InstanceNo,
    /// None for a model profile; for `github-app-token`, the session's
    /// grant, whose repositories and permissions the tokens are limited to.
    pub scope: Option<NetworkGrant>,
}

/// The secret a block carries. It has no `Debug`, `Display` or `Serialize`
/// that shows it: the kernel passes it to the backend and writes it nowhere
/// (section 4.3).
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wrap a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value, for the backend to write to the relay's pipe.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// One block of the enrolment frame, as the custodian issued it: the kind,
/// the expiry, declared metadata and the value (section 4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialBlock {
    /// The profile it is for.
    pub profile: CredentialProfile,
    /// The credential's kind.
    pub kind: String,
    /// When it expires, in the kernel's milliseconds, if it does.
    pub expiry: Option<u64>,
    /// Declared metadata.
    pub metadata: std::collections::BTreeMap<String, String>,
    /// Which credential it is (revision 26): for the kernel's record, and
    /// never for the relay.
    pub credential: CredentialRef,
    /// The value.
    pub value: Secret,
}

/// Why the custodian issued nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueError {
    /// It refused, with a reason from row B3's list.
    Refused(crate::record::UpstreamReason),
    /// It could not be asked, or did not answer. The text is a diagnostic.
    Unavailable(String),
}

/// The custodian could not be asked for an account's status, or the system
/// did not let it read the account's file (`read_failed`). The text is a
/// diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusError(pub String);

/// Whatever holds the owner's enrolled credentials outside every session
/// (section 4.3, "The custodian" and "The enrolment interface"): on macOS
/// the Keychain, read by the kernel or by a signed helper, over a local
/// channel only the owner's operating-system account can open. In version 1
/// the only host that asks it is the kernel.
pub trait Custodian {
    /// Every enrolled label. The accounts read asks for them first (revision
    /// 24), so it shows an account that nothing else has told the kernel of.
    fn labels(&mut self) -> Result<BTreeSet<String>, StatusError>;

    /// `account.status {label}`: the label's kind, state, expiry and allowed
    /// models, never the secret. A label with nothing enrolled is answered
    /// [`Account::not_enrolled`], and one whose file it has read and cannot
    /// use [`Account::unusable`]. A custodian that cannot be asked, or cannot
    /// read the file just now, answers an error, which the kernel reports and
    /// never mistakes for "not enrolled".
    fn status(&mut self, label: &str) -> Result<Account, StatusError>;

    /// `credential.issue`: one block of the enrolment frame. The custodian
    /// checks, itself, that the label is enrolled, unexpired and of a kind
    /// the profile accepts.
    fn issue(&mut self, request: &IssueRequest) -> Result<CredentialBlock, IssueError>;
}

/// Why a random source gave nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RandomUnavailable;

/// Section 2, "Turn ID": the source of an input's identifier. Production
/// reads the operating system's random source; tests inject one.
pub trait RandomSource {
    /// 128 random bits, as the 16 bytes the frame's identifier is written
    /// from (`mitzo_harness::frame`).
    fn draw(&mut self) -> Result<[u8; 16], RandomUnavailable>;
}

/// The operating system's random source.
#[derive(Debug)]
pub struct OsRandom(());

impl Default for OsRandom {
    fn default() -> Self {
        Self::new()
    }
}

impl OsRandom {
    /// A source.
    pub fn new() -> Self {
        Self(())
    }
}

impl RandomSource for OsRandom {
    fn draw(&mut self) -> Result<[u8; 16], RandomUnavailable> {
        mitzo_crypto_provider::rand::array().map_err(|_| RandomUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_never_shows_its_value_when_formatted() {
        let block = CredentialBlock {
            profile: CredentialProfile::Model,
            kind: "anthropic-api".into(),
            expiry: None,
            metadata: Default::default(),
            credential: CredentialRef::None,
            value: Secret::new("not-to-be-shown"),
        };
        let shown = format!("{block:?} {block:#?}");
        assert!(!shown.contains("not-to-be-shown"), "{shown}");
        assert!(shown.contains("<redacted>"));
    }

    /// An installation's digest must not move because the kernel learnt of
    /// networks: a manifest that names none encodes as it always did.
    #[test]
    fn only_a_named_network_profile_changes_a_manifests_digest() {
        let document = crate::record::Digest::of(b"document");
        let m = Manifest::new(
            document,
            Default::default(),
            Capabilities::default(),
            Default::default(),
            1,
        );
        let before = serde_json::json!(document);
        let encoded = format!(
            r#"{{"document":{before},"accounts":{{}},"capabilities":{{"interrupt_stops_tools":false,"steering":false,"resume_across_accounts":false}},"tools":{{}},"approval_hold_ms":1,"prototype":false}}"#
        );
        assert_eq!(m.digest(), crate::record::Digest::of(encoded.as_bytes()));
        assert!(m.network().is_empty());
        let named = m.clone().with_network([NetworkProfile::Github].into());
        assert_ne!(named.digest(), m.digest());
        assert_eq!(named.with_network(BTreeSet::new()), m);
    }

    #[test]
    fn an_account_is_expired_by_its_state_or_by_its_expiry() {
        let mut a = Account::usable("k");
        assert!(!a.expired_at(5));
        a.expiry = Some(5);
        assert!(a.expired_at(5));
        assert!(!a.expired_at(4));
        a.expiry = None;
        a.state = AccountState::Expired;
        assert!(a.expired_at(0));
    }
}
