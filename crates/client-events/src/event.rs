//! The version 1 events: a closed list (section 3.12).
//!
//! Every durable record of section 3 is an event, and the kernel also carries
//! the harness's content in a display-only envelope. An event is `type` plus
//! `data`. The list of types is closed, and so is every list of reasons: a
//! client that receives a type or a reason outside these lists has received
//! a protocol violation from the kernel, and the judge checks that the kernel
//! never emits one.
//!
//! # Content
//!
//! Content is the model's output, tool results, tool arguments, and the text
//! of prompts, steers and seeds. It lives **only** in a `data.content`
//! member. Only the owner reads content (section 3.12): for any other reader
//! the `content` member is removed, and the `turn.content` events, which are
//! all content, are not delivered at all. Everything else in an event is
//! control information that a service may read for the sessions it serves.
//!
//! `turn.content` is the display-only envelope of section 3.7: its `kind` is
//! an open set. A client shows or ignores a kind it does not know; it is not
//! a violation.

use serde::{Deserialize, Serialize};

use crate::cursor::Position;
use crate::ids::{ApprovalId, Digest, Name, OperationId, Origin, Principal, SteerId, TurnId};

macro_rules! closed_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $var:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vm])* #[serde(rename = $s)] $var),+
        }

        impl $name {
            /// Every value, in schema order.
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            /// The value as it appears on the wire.
            pub const fn as_str(self) -> &'static str {
                match self { $($name::$var => $s),+ }
            }
        }
    };
}

closed_enum!(
    /// A session's permission mode (section 3.11).
    Mode {
        /// Anything with an effect asks the owner first.
        Ask = "ask",
        /// File edits inside the write roots are allowed; shell and effectful Mitzo tools ask.
        Agent = "agent",
        /// Everything allowed but tools marked "always asks".
        Auto = "auto",
    }
);

closed_enum!(
    /// How a new harness instance starts (row S8).
    StartKind {
        /// Resume the harness's saved state.
        Resume = "resume",
        /// Start with no saved state; the seed is the first input.
        Fresh = "fresh",
    }
);

closed_enum!(
    /// Why a session is stopping (`session.stopping {cause}`, rows S3, S4 and S7).
    StopCause {
        /// A launch step failed (row S3).
        LaunchFailed = "launch_failed",
        /// The launch deadline passed (row S3).
        LaunchDeadline = "launch_deadline",
        /// The owner closed the session.
        Close = "close",
        /// The owner restarted the instance.
        Restart = "restart",
        /// The grant was revoked.
        Revoked = "revoked",
        /// The grant reached its own expiry.
        GrantExpired = "grant_expired",
        /// A cancel was not answered within the cancel deadline (row T6).
        CancelDeadline = "cancel_deadline",
        /// A turn ended with a steer left over that row T10 did not make into a turn.
        SteerUnresolved = "steer_unresolved",
        /// The instance broke the protocol (rows 17, 20a, 26, 29 and T10a).
        ProtocolViolation = "protocol_violation",
        /// The instance exited or its channel closed (row 22 and row S4).
        HarnessLost = "harness_lost",
        /// The session's relay failed (row 30).
        RelayFailed = "relay_failed",
        /// The owner asked for containment to be retried (row S7).
        Retry = "retry",
        /// A cancel found a native operation in flight on a harness whose
        /// manifest declares `interrupt_stops_tools` off, so no interrupt
        /// was sent (rows T4 and S4, revision 20).
        InterruptCannotStop = "interrupt_cannot_stop",
    }
);

closed_enum!(
    /// Why a session is unavailable (`session.unavailable {reason}`, row S6 and step R1).
    UnavailableReason {
        /// Containment's scan did not show the session quiesced.
        NotQuiesced = "not_quiesced",
        /// Which processes belong to the session is not known.
        MembershipUnknown = "membership_unknown",
        /// The start-up self-test failed (step R1).
        SelfTest = "self_test",
        /// The session's relay from an earlier epoch could not be shown gone (step R1).
        Relay = "relay",
    }
);

closed_enum!(
    /// What ended a grant.
    RevokeCause {
        /// The owner revoked it.
        Owner = "owner",
        /// It reached its own expiry: a revocation made by the clock.
        Expiry = "expiry",
    }
);

closed_enum!(
    /// Why a turn is being cancelled (`turn.cancelling {cause}`, row T4).
    CancelCause {
        /// The owner cancelled the turn.
        Owner = "owner",
        /// The owner closed the session (row 25).
        Close = "close",
        /// The owner restarted the instance.
        Restart = "restart",
        /// A native tool passed its deadline (row 23).
        OpDeadline = "op_deadline",
        /// The turn reached its content limit (section 3.10).
        ContentLimit = "content_limit",
    }
);

closed_enum!(
    /// Why a turn ended (`turn.ended {reason}`, section 3.5).
    TurnEndReason {
        /// The instance reported a result that was not an error.
        Completed = "completed",
        /// The turn was cancelled.
        Cancelled = "cancelled",
        /// The instance reported an error result, or was lost or broke the protocol.
        Failed = "failed",
        /// The turn was cancelled at its content limit.
        Limit = "limit",
        /// The kernel restarted while the turn was open (step R5).
        KernelRestart = "kernel_restart",
    }
);

closed_enum!(
    /// The kind of operation (section 2).
    OpKind {
        /// K: a Mitzo tool, executed by a provider.
        Kernel = "kernel",
        /// N: a tool built into the harness; the kernel answers allow or deny.
        Native = "native",
    }
);

closed_enum!(
    /// A tool's effect class, from the launch manifest (section 2).
    EffectClass {
        /// Changes nothing.
        ReadOnly = "read_only",
        /// May change something. Shell is always effectful.
        Effectful = "effectful",
    }
);

closed_enum!(
    /// Why an operation was denied (section 3.1).
    DenyReason {
        /// Policy said deny (row 2).
        Policy = "policy",
        /// The owner rejected it (row 8).
        Approver = "approver",
        /// Its approval expired (row 9).
        Expired = "expired",
        /// Revalidation failed (rows 5 and 7).
        StaleAuthority = "stale_authority",
        /// Its provider was not connected (row 5).
        ProviderUnavailable = "provider_unavailable",
        /// The kernel restarted before it was decided (step R2).
        KernelRestart = "kernel_restart",
    }
);

closed_enum!(
    /// Why an operation was cancelled before it was decided or dispatched (row 10).
    CancelledReason {
        /// Its turn was cancelled.
        TurnCancelled = "turn_cancelled",
        /// Its turn ended.
        TurnEnded = "turn_ended",
        /// Its session stopped.
        SessionStopped = "session_stopped",
        /// The harness withdrew the request.
        Withdrawn = "withdrawn",
    }
);

closed_enum!(
    /// Why the send gate took back an operation's dispatched action before
    /// it left (row 29, `not_sent`).
    NotSentCause {
        /// Its turn was cancelled.
        TurnCancelled = "turn_cancelled",
        /// Its turn ended.
        TurnEnded = "turn_ended",
        /// The harness withdrew the request.
        Withdrawn = "withdrawn",
        /// The harness cancelled its in-band call (K).
        InBandCancelled = "in_band_cancelled",
        /// Its deadline passed while the invoke was still queued (K).
        Deadline = "deadline",
        /// Its provider's connection was lost while the invoke was still queued (K).
        ProviderDisconnected = "provider_disconnected",
        /// The send gate closed, whatever closed it.
        GateClosed = "gate_closed",
        /// Its sender reported a result for an action still queued.
        ResultBeforeSend = "result_before_send",
    }
);

closed_enum!(
    /// Why a written steer was discarded (section 3.5, row T9b, step R5).
    DiscardCause {
        /// Left over when its instance was ended for it (row S4, `steer_unresolved`).
        LeftOver = "left_over",
        /// Left over when its session stopped for another cause (row S4).
        Stopped = "stopped",
        /// The kernel restarted (step R5).
        KernelRestart = "kernel_restart",
        /// The harness refused it and will never run it (row T9b).
        Refused = "refused",
    }
);

closed_enum!(
    /// Why an operation's outcome is unknown (rows 13, 16a, 17, 22, 24, 26 and 30, steps R3 and R4).
    UnknownReason {
        /// The provider's deadline passed (row 13).
        Timeout = "timeout",
        /// The provider sent an unknown or invalid message (row 13).
        ProviderProtocol = "provider_protocol",
        /// The instance gave no result (rows 16a and 17).
        NoResult = "no_result",
        /// The instance exited or its channel closed (row 22).
        HarnessLost = "harness_lost",
        /// The grant was revoked while it ran (row 24).
        Revoked = "revoked",
        /// The instance broke the protocol (row 26).
        ProtocolViolation = "protocol_violation",
        /// The session stopped for another cause (row 30).
        SessionStopped = "session_stopped",
        /// The kernel restarted while it was dispatching (steps R3 and R4).
        KernelRestart = "kernel_restart",
    }
);

closed_enum!(
    /// Where an unknown outcome's effect may be.
    Locality {
        /// Inside the session: its processes have been ended.
        Local = "local",
        /// At a provider: it may still finish there.
        External = "external",
    }
);

closed_enum!(
    /// How a reconciled operation ended (row 18).
    Outcome {
        /// The provider reported success.
        Completed = "completed",
        /// The provider reported failure.
        Failed = "failed",
    }
);

closed_enum!(
    /// A provider's answer to `provider.query` (row 28).
    QueryAnswer {
        /// The provider has no record of it. Not proof that nothing happened.
        NotFound = "not_found",
        /// The provider says it is still running.
        StillRunning = "still_running",
    }
);

closed_enum!(
    /// The unit of a budget (section 4.3). Version 1 counts model requests.
    BudgetUnit {
        /// Model requests forwarded by the relay.
        Requests = "requests",
    }
);

closed_enum!(
    /// Why the kernel told a relay not to forward a request (row B2).
    BudgetRefusal {
        /// The session's budget is spent.
        SessionBudget = "session_budget",
        /// The installation's daily cap is reached.
        DailyCap = "daily_cap",
        /// The session's send gate is closed.
        GateClosed = "gate_closed",
        /// A count record could not be paid for.
        Capacity = "capacity",
    }
);

closed_enum!(
    /// Why the model credential could not be used (row B3).
    UpstreamRefusal {
        /// The upstream did not accept the credential.
        CredentialRefused = "credential_refused",
        /// The credential is valid but not allowed this request.
        PermissionRefused = "permission_refused",
        /// The credential has expired, upstream or by its own expiry.
        CredentialExpired = "credential_expired",
        /// The account's usage limit is reached.
        LimitReached = "limit_reached",
    }
);

/// The kind of a `turn.content` event. An open set: the display-only
/// envelope of section 3.7. Known kinds are listed in [`ContentKind::KNOWN`];
/// any other kind is kept as it came.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ContentKind {
    /// The model's text.
    Assistant,
    /// A tool call as the model made it.
    ToolUse,
    /// A tool's result as the harness showed it.
    ToolResult,
    /// The tokens and context the harness reports.
    Usage,
    /// The harness compacted its context.
    Compaction,
    /// A kind this version does not name.
    Other(String),
}

impl ContentKind {
    /// The kinds this version names.
    pub const KNOWN: &'static [&'static str] = &[
        "assistant",
        "tool_use",
        "tool_result",
        "usage",
        "compaction",
    ];
}

impl From<String> for ContentKind {
    fn from(s: String) -> Self {
        match s.as_str() {
            "assistant" => ContentKind::Assistant,
            "tool_use" => ContentKind::ToolUse,
            "tool_result" => ContentKind::ToolResult,
            "usage" => ContentKind::Usage,
            "compaction" => ContentKind::Compaction,
            _ => ContentKind::Other(s),
        }
    }
}

impl From<ContentKind> for String {
    fn from(k: ContentKind) -> String {
        match k {
            ContentKind::Assistant => "assistant".to_owned(),
            ContentKind::ToolUse => "tool_use".to_owned(),
            ContentKind::ToolResult => "tool_result".to_owned(),
            ContentKind::Usage => "usage".to_owned(),
            ContentKind::Compaction => "compaction".to_owned(),
            ContentKind::Other(s) => s,
        }
    }
}

closed_enum!(
    /// The group an event belongs to, as in section 3.12's table. A read or
    /// a subscription can be limited to some groups.
    Group {
        /// A session's lifecycle and configuration.
        Session = "session",
        /// A turn and its steers.
        Turn = "turn",
        /// An operation (a tool call).
        Operation = "operation",
        /// The model budget (rows B1 to B5).
        Budget = "budget",
        /// The recovery hold (section 5).
        Recovery = "recovery",
        /// The harness's content, display-only. Owner only.
        Content = "content",
        /// The installation as a whole.
        Installation = "installation",
    }
);

/// Whether an event is about one session or about the installation. A
/// session-scoped event always names its session; an installation event
/// never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// About one session.
    Session,
    /// About the installation.
    Installation,
}

/// Lets an event's data drop its content for a reader who may not read it.
pub trait HasContent {
    /// Removes the content, if this data carries any.
    fn strip_content(&mut self) {}
    /// Whether this data carries content now.
    fn has_content(&self) -> bool {
        false
    }
}

macro_rules! with_content {
    ($($t:ty),+) => {
        $(impl HasContent for $t {
            fn strip_content(&mut self) {
                self.content = None;
            }
            fn has_content(&self) -> bool {
                self.content.is_some()
            }
        })+
    };
}

macro_rules! without_content {
    ($($t:ty),+) => { $(impl HasContent for $t {})+ };
}

// ----- Data shared by several events -----

/// Data with no members.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

/// A steer and the turn it was written to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerRef {
    /// The steer.
    pub steer: SteerId,
    /// The turn it named.
    pub turn: TurnId,
}

/// One operation, named.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpRef {
    /// The operation.
    pub op: OperationId,
}

/// What is known about a recorded result without reading it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultMeta {
    /// The digest of the full result.
    pub digest: Digest,
    /// The full result's length in bytes.
    pub length: u64,
    /// Whether the stored result was cut to the result bound (section 3.10).
    pub truncated: bool,
}

/// A result, as stored. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultContent {
    /// The result, cut to the result bound if `truncated`.
    pub result: serde_json::Value,
}

/// The text of a turn's input. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputContent {
    /// The prompt.
    pub prompt: String,
    /// A `fresh` start's seed, delivered in front of the prompt as one input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
}

// ----- Session -----

/// `session.opening` (rows S1 and S8).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionOpening {
    /// The harness instance being launched, from 1.
    pub instance: u32,
    /// The backend that runs and contains it.
    pub backend: String,
    /// The launch manifest's digest.
    pub manifest_digest: Digest,
    /// The digest of the rendered launch parameters (on macOS, the profile).
    pub launch_digest: Digest,
    /// The session instructions' digest, if there are any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_digest: Option<Digest>,
    /// The mode in force.
    pub mode: Mode,
    /// The grant's named-tool overrides (section 3.11).
    pub overrides: Vec<String>,
    /// Who opened the session. The same on every instance.
    pub opened_by: Principal,
    /// The approved operation this session was opened for (section 3.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_for: Option<OperationId>,
    /// How the instance starts.
    pub start_kind: StartKind,
}

/// `session.open` (row S2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionOpen {
    /// The instance now current.
    pub instance: u32,
}

/// `session.stopping` (rows S3, S4 and S7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionStopping {
    /// Why.
    pub cause: StopCause,
}

/// `session.quiesced` (rows S5 and S10, step R1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionQuiesced {
    /// Recorded from the machine having rebooted (row S10), not from a scan.
    pub reboot: bool,
}

/// `session.unavailable` (row S6, step R1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionUnavailable {
    /// Why.
    pub reason: UnavailableReason,
    /// The marker directory, which the owner needs to retry or abandon
    /// (row S6). It is state, not content: a service that serves the
    /// session reads it too.
    pub marker_dir: String,
}

/// `session.abandoned` (row S11). Its processes may still be running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAbandoned {
    /// The marker directory, which the owner may still need after a reboot
    /// (step R1). It is state, not content: a service that serves the
    /// session reads it too.
    pub marker_dir: String,
}

/// `session.restart_requested`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRestartRequested {
    /// How the next instance starts.
    pub start_kind: StartKind,
}

/// `session.mode_changed` (section 3.9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionModeChanged {
    /// The new mode.
    pub mode: Mode,
    /// The new policy revision.
    pub policy_revision: u64,
}

/// `session.overrides_changed` (section 3.11).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionOverridesChanged {
    /// The named Mitzo tools now allowed in every mode.
    pub tools: Vec<String>,
    /// The new policy revision.
    pub policy_revision: u64,
}

/// `grant.revoked`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantRevoked {
    /// The owner, or the grant's own expiry.
    pub cause: RevokeCause,
}

// ----- Turn -----

/// `turn.waiting` (row T1 on a quiesced session).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnWaiting {
    /// The turn.
    pub turn: TurnId,
    /// Where its input came from.
    pub origin: Origin,
    /// The digest of its input.
    pub input_digest: Digest,
    /// The input's text. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<InputContent>,
}

/// `turn.started` (rows T1, S2 and T10).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnStarted {
    /// The turn.
    pub turn: TurnId,
    /// Where its input came from.
    pub origin: Origin,
    /// The steer it began as (row T10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_steer: Option<SteerId>,
    /// The digest of its input.
    pub input_digest: Digest,
    /// The input's text. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<InputContent>,
}

/// `turn.cancelling` (row T4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnCancelling {
    /// The turn.
    pub turn: TurnId,
    /// Why.
    pub cause: CancelCause,
    /// The cancel deadline, in milliseconds since the Unix epoch.
    pub deadline: u64,
}

/// `turn.ended`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnEnded {
    /// The turn.
    pub turn: TurnId,
    /// Why.
    pub reason: TurnEndReason,
}

/// `turn.steer`: a steer was accepted (row T9).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnSteer {
    /// The steer.
    pub steer: SteerId,
    /// The turn it names.
    pub turn: TurnId,
    /// Where it came from.
    pub origin: Origin,
    /// The digest of its text.
    pub content_digest: Digest,
    /// Its text. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<SteerContent>,
}

/// A steer's text. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerContent {
    /// The text.
    pub text: String,
}

/// `steer.became_turn` (row T10).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerBecameTurn {
    /// The steer.
    pub steer: SteerId,
    /// The turn it was written to, which ended.
    pub turn: TurnId,
    /// The turn it became.
    pub new_turn: TurnId,
}

/// `steer.discarded`: a written steer that will never run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerDiscarded {
    /// The steer.
    pub steer: SteerId,
    /// The turn it was written to.
    pub turn: TurnId,
    /// Why.
    pub cause: DiscardCause,
}

/// `turn.content`: the harness's content, in a display-only envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnContent {
    /// The turn it belongs to.
    pub turn: TurnId,
    /// What it is. An open set.
    pub kind: ContentKind,
    /// The operation it is about, for a tool call or a tool result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<OperationId>,
    /// The content as the harness reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<DisplayContent>,
}

/// The body of a `turn.content` event. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayContent {
    /// The body. Its shape depends on the kind and the harness version.
    pub body: serde_json::Value,
}

// ----- Operation -----

/// `op.proposed` (row 1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpProposed {
    /// The operation.
    pub op: OperationId,
    /// Its turn.
    pub turn: TurnId,
    /// The harness instance that proposed it.
    pub instance: u32,
    /// The harness's tool-call ID (the proposal key, with session and instance).
    pub tool_call_id: String,
    /// The tool's name.
    pub tool: String,
    /// Mitzo tool or native tool.
    pub kind: OpKind,
    /// Its effect class.
    pub class: EffectClass,
    /// The policy revision it was recorded under.
    pub policy_revision: u64,
    /// The digest of the canonical arguments.
    pub arguments_digest: Digest,
    /// The canonical arguments. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ArgumentsContent>,
}

/// A tool call's canonical arguments. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgumentsContent {
    /// The arguments.
    pub arguments: serde_json::Value,
}

/// `op.awaiting_approval` (rows 3 and 3a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpAwaitingApproval {
    /// The operation.
    pub op: OperationId,
    /// The approval an answer must name.
    pub approval: ApprovalId,
    /// When it expires, in milliseconds since the Unix epoch.
    pub expires_at: u64,
    /// The at-risk operations it shows (row 3a, section 5). Empty if none.
    pub shown: Vec<OperationId>,
}

/// Who an operation was dispatched to (row 4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum DispatchTarget {
    /// A Mitzo tool, to this provider.
    Provider(Name),
    /// A native tool, allowed to this harness instance.
    Instance(u32),
}

/// `op.dispatching` (rows 4 and 6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpDispatching {
    /// The operation.
    pub op: OperationId,
    /// The policy revision it was decided under.
    pub policy_revision: u64,
    /// Who was told.
    pub target: DispatchTarget,
    /// The approval that allowed it, if it was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalId>,
    /// A Mitzo tool's deadline, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<u64>,
}

/// `op.completed` (rows 12 and 15).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpResult {
    /// The operation.
    pub op: OperationId,
    /// What is known about the result.
    pub result: ResultMeta,
    /// The result. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ResultContent>,
}

/// `op.failed` (rows 12 and 15).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpFailed {
    /// The operation.
    pub op: OperationId,
    /// The provider never applied the operation, on a durable no-apply
    /// record (row 12).
    pub not_applied: bool,
    /// What is known about the result.
    pub result: ResultMeta,
    /// The result. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ResultContent>,
}

/// `op.denied`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpDenied {
    /// The operation.
    pub op: OperationId,
    /// Why.
    pub reason: DenyReason,
    /// The policy rule, for a policy deny (row 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

/// `op.cancelled` (rows 10 and 29).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpCancelled {
    /// The operation.
    pub op: OperationId,
    /// Its dispatch was recorded and the send gate took the action back (row 29).
    pub not_sent: bool,
    /// Why, when it was cancelled before dispatch (row 10). Present exactly
    /// when `not_sent` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<CancelledReason>,
    /// Why, when the gate took it back (row 29). Present exactly when
    /// `not_sent` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<NotSentCause>,
}

/// `op.outcome_unknown`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpOutcomeUnknown {
    /// The operation.
    pub op: OperationId,
    /// Why.
    pub reason: UnknownReason,
    /// Where its effect may be.
    pub locality: Locality,
}

/// `op.reconciled` (row 18).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpReconciled {
    /// The operation.
    pub op: OperationId,
    /// How it ended.
    pub outcome: Outcome,
    /// The result arrived after its deadline.
    pub late: bool,
    /// The provider says it never applied the operation, on a durable
    /// no-apply record (row 18). Only with `failed`.
    pub not_applied: bool,
    /// What is known about the result.
    pub result: ResultMeta,
    /// The result. Content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<ResultContent>,
}

/// `op.query_answer` (row 28).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpQueryAnswer {
    /// The operation.
    pub op: OperationId,
    /// The provider's answer.
    pub answer: QueryAnswer,
}

// ----- Budget -----

/// `budget.count` (row B1): the session's and the day's counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetCount {
    /// The accounting day, `YYYY-MM-DD`.
    pub day: String,
    /// The unit.
    pub unit: BudgetUnit,
    /// The session's count.
    pub session_count: u64,
    /// The day's count for the installation.
    pub day_count: u64,
}

/// `budget.refused` (row B2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetRefused {
    /// Why.
    pub reason: BudgetRefusal,
}

/// `relay.upstream_refused` (row B3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayUpstreamRefused {
    /// Why.
    pub reason: UpstreamRefusal,
    /// When the usage limit resets, in milliseconds since the Unix epoch.
    /// Only with `limit_reached`, and only when the provider gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

/// `budget.day` (row B4): a new accounting day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetDay {
    /// The new day, `YYYY-MM-DD`.
    pub day: String,
    /// The day before's last count.
    pub previous_count: u64,
}

/// `budget.cap` (row B5): the daily cap was set, changed or removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetCap {
    /// The cap; absent when removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<u64>,
    /// The unit.
    pub unit: BudgetUnit,
}

/// `budget.session` (row B5): a session's budget changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetSession {
    /// The budget.
    pub value: u64,
    /// The unit.
    pub unit: BudgetUnit,
}

// ----- Recovery -----

/// `session.recovery_released` (section 5): written with a dispatch, it
/// covers every at-risk operation up to a position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRecoveryReleased {
    /// The operation whose approved dispatch wrote the release.
    pub op: OperationId,
    /// The position the approval was raised at.
    pub up_to: Position,
}

// ----- Installation -----

/// `kernel.started` (step R0).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelStarted {
    /// The new epoch.
    pub epoch: u64,
}

/// `kernel.self_test` (step R1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelSelfTest {
    /// Whether it passed. Nothing starts until it does.
    pub passed: bool,
    /// What failed, one line each.
    pub failures: Vec<String>,
    /// Quarantined relay ports that could not be bound again (section 3.5).
    pub unbound_ports: Vec<u16>,
}

/// `storage.threshold`: the store reached a threshold (section 3.10).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageThreshold {
    /// The threshold, in percent of the bound.
    pub percent: u8,
}

/// `store.rotated`: a new log generation (section 3.10).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreRotated {
    /// The new generation.
    pub generation: u64,
    /// The digest of the old generation's last record.
    pub previous_digest: Digest,
}

/// `adapter.protocol_violation`: a harness instance broke the protocol.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterProtocolViolation {
    /// The instance.
    pub instance: u32,
}

/// `provider.protocol_violation`: a provider broke the protocol (section 3.7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderProtocolViolation {
    /// The provider.
    pub provider: Name,
}

with_content!(
    TurnWaiting,
    TurnStarted,
    TurnSteer,
    TurnContent,
    OpProposed,
    OpResult,
    OpFailed,
    OpReconciled
);
without_content!(
    Empty,
    SteerRef,
    OpRef,
    SessionOpening,
    SessionOpen,
    SessionStopping,
    SessionQuiesced,
    SessionUnavailable,
    SessionAbandoned,
    SessionRestartRequested,
    SessionModeChanged,
    SessionOverridesChanged,
    GrantRevoked,
    TurnCancelling,
    TurnEnded,
    SteerBecameTurn,
    SteerDiscarded,
    OpAwaitingApproval,
    OpDispatching,
    OpDenied,
    OpCancelled,
    OpOutcomeUnknown,
    OpQueryAnswer,
    BudgetCount,
    BudgetRefused,
    RelayUpstreamRefused,
    BudgetDay,
    BudgetCap,
    BudgetSession,
    SessionRecoveryReleased,
    KernelStarted,
    KernelSelfTest,
    StorageThreshold,
    StoreRotated,
    AdapterProtocolViolation,
    ProviderProtocolViolation
);

macro_rules! events {
    ($($(#[$vm:meta])* $var:ident($data:ty) = $s:literal, $group:ident, $scope:ident;)+) => {
        /// One event of the closed list. On the wire: `{"type": ..., "data": {...}}`.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "type", content = "data", deny_unknown_fields)]
        pub enum Event {
            $($(#[$vm])* #[serde(rename = $s)] $var($data),)+
        }

        impl Event {
            /// Every event type, in schema order.
            pub const TYPES: &'static [&'static str] = &[$($s),+];

            /// The event's type as it appears on the wire.
            pub const fn type_name(&self) -> &'static str {
                match self { $(Event::$var(_) => $s),+ }
            }

            /// The group it belongs to (section 3.12).
            pub const fn group(&self) -> Group {
                match self { $(Event::$var(_) => Group::$group),+ }
            }

            /// Whether it is about a session or the installation.
            pub const fn scope(&self) -> Scope {
                match self { $(Event::$var(_) => Scope::$scope),+ }
            }

            /// Removes any content it carries.
            pub fn strip_content(&mut self) {
                match self { $(Event::$var(d) => d.strip_content()),+ }
            }

            /// Whether it carries content now.
            pub fn has_content(&self) -> bool {
                match self { $(Event::$var(d) => d.has_content()),+ }
            }
        }
    };
}

impl Event {
    /// Checks the rules that tie one field of an event to another, which
    /// decoding alone does not enforce. `Err` names the rule broken.
    pub fn check_data(&self) -> Result<(), &'static str> {
        match self {
            Event::OpCancelled(c) => match (c.not_sent, c.reason.is_some(), c.cause.is_some()) {
                (false, true, false) | (true, false, true) => Ok(()),
                (false, ..) => Err("op.cancelled without not_sent carries a reason and no cause"),
                (true, ..) => Err("op.cancelled with not_sent carries a cause and no reason"),
            },
            Event::OpOutcomeUnknown(u) => {
                use UnknownReason::*;
                let ok = match u.locality {
                    Locality::External => {
                        matches!(u.reason, Timeout | ProviderProtocol | KernelRestart)
                    }
                    Locality::Local => matches!(
                        u.reason,
                        NoResult
                            | HarnessLost
                            | Revoked
                            | ProtocolViolation
                            | SessionStopped
                            | KernelRestart
                    ),
                };
                if ok {
                    Ok(())
                } else {
                    Err("op.outcome_unknown reason does not match its locality")
                }
            }
            Event::OpReconciled(r) if r.not_applied && r.outcome != Outcome::Failed => {
                Err("op.reconciled not_applied only with failed")
            }
            Event::RelayUpstreamRefused(r)
                if r.resets_at.is_some() && r.reason != UpstreamRefusal::LimitReached =>
            {
                Err("relay.upstream_refused resets_at only with limit_reached")
            }
            _ => Ok(()),
        }
    }
}

events! {
    /// A harness instance is being launched.
    SessionOpening(SessionOpening) = "session.opening", Session, Session;
    /// The instance answered and the send gate opened.
    SessionOpen(SessionOpen) = "session.open", Session, Session;
    /// The send gate closed and the session's processes are being ended.
    SessionStopping(SessionStopping) = "session.stopping", Session, Session;
    /// Containment showed no process of the session is left.
    SessionQuiesced(SessionQuiesced) = "session.quiesced", Session, Session;
    /// Containment could not show that. The owner must retry or abandon.
    SessionUnavailable(SessionUnavailable) = "session.unavailable", Session, Session;
    /// Final, after quiesced.
    SessionClosed(Empty) = "session.closed", Session, Session;
    /// Final. Its processes may still be running.
    SessionAbandoned(SessionAbandoned) = "session.abandoned", Session, Session;
    /// The owner asked for a close; it waits for the session to quiesce.
    SessionCloseRequested(Empty) = "session.close_requested", Session, Session;
    /// The owner asked for a restart of the instance.
    SessionRestartRequested(SessionRestartRequested) = "session.restart_requested", Session, Session;
    /// The mode changed.
    SessionModeChanged(SessionModeChanged) = "session.mode_changed", Session, Session;
    /// The grant's named-tool overrides changed.
    SessionOverridesChanged(SessionOverridesChanged) = "session.overrides_changed", Session, Session;
    /// The session's grant ended.
    GrantRevoked(GrantRevoked) = "grant.revoked", Session, Session;
    /// The backend's clean-up was done (on macOS, the markers were removed).
    SessionCleanedUp(Empty) = "session.cleaned_up", Session, Session;

    /// A turn waits for its session to open.
    TurnWaiting(TurnWaiting) = "turn.waiting", Turn, Session;
    /// A turn started.
    TurnStarted(TurnStarted) = "turn.started", Turn, Session;
    /// A turn is being cancelled.
    TurnCancelling(TurnCancelling) = "turn.cancelling", Turn, Session;
    /// A turn ended.
    TurnEnded(TurnEnded) = "turn.ended", Turn, Session;
    /// A steer was accepted.
    TurnSteer(TurnSteer) = "turn.steer", Turn, Session;
    /// A steer was written to the instance.
    SteerWritten(SteerRef) = "steer.written", Turn, Session;
    /// A steer was taken into its turn.
    SteerTaken(SteerRef) = "steer.taken", Turn, Session;
    /// A steer became the next turn.
    SteerBecameTurn(SteerBecameTurn) = "steer.became_turn", Turn, Session;
    /// A left-over steer was discarded with its instance.
    SteerDiscarded(SteerDiscarded) = "steer.discarded", Turn, Session;
    /// A steer was not written, for certain.
    SteerNotDelivered(SteerRef) = "steer.not_delivered", Turn, Session;
    /// The kernel restarted between a steer's records; it is never sent again.
    SteerDeliveryUnknown(SteerRef) = "steer.delivery_unknown", Turn, Session;

    /// A tool call was recorded.
    OpProposed(OpProposed) = "op.proposed", Operation, Session;
    /// It waits for the owner's answer.
    OpAwaitingApproval(OpAwaitingApproval) = "op.awaiting_approval", Operation, Session;
    /// It was allowed and dispatched.
    OpDispatching(OpDispatching) = "op.dispatching", Operation, Session;
    /// It succeeded.
    OpCompleted(OpResult) = "op.completed", Operation, Session;
    /// It failed, on an authenticated report.
    OpFailed(OpFailed) = "op.failed", Operation, Session;
    /// It was refused.
    OpDenied(OpDenied) = "op.denied", Operation, Session;
    /// Nothing was sent.
    OpCancelled(OpCancelled) = "op.cancelled", Operation, Session;
    /// A native tool was interrupted by a cancel; it may have run in part.
    OpInterrupted(OpRef) = "op.interrupted", Operation, Session;
    /// It may have happened and no result is known.
    OpOutcomeUnknown(OpOutcomeUnknown) = "op.outcome_unknown", Operation, Session;
    /// The owner accepted the unknown outcome.
    OpUnknownAcknowledged(OpRef) = "op.unknown_acknowledged", Operation, Session;
    /// A late result settled an unknown outcome.
    OpReconciled(OpReconciled) = "op.reconciled", Operation, Session;
    /// A provider answered a query about it.
    OpQueryAnswer(OpQueryAnswer) = "op.query_answer", Operation, Session;

    /// A budget count was written.
    BudgetCount(BudgetCount) = "budget.count", Budget, Session;
    /// A relay request was refused.
    BudgetRefused(BudgetRefused) = "budget.refused", Budget, Session;
    /// The upstream refused the model credential.
    RelayUpstreamRefused(RelayUpstreamRefused) = "relay.upstream_refused", Budget, Session;
    /// A new accounting day began.
    BudgetDay(BudgetDay) = "budget.day", Budget, Installation;
    /// The daily cap was set, changed or removed.
    BudgetCap(BudgetCap) = "budget.cap", Budget, Installation;
    /// A session's budget changed.
    BudgetSession(BudgetSession) = "budget.session", Budget, Session;

    /// A recovery hold was released up to a position.
    SessionRecoveryReleased(SessionRecoveryReleased) = "session.recovery_released", Recovery, Session;

    /// The harness's content, display-only.
    TurnContent(TurnContent) = "turn.content", Content, Session;

    /// The kernel started, with its epoch.
    KernelStarted(KernelStarted) = "kernel.started", Installation, Installation;
    /// The start-up self-test's result.
    KernelSelfTest(KernelSelfTest) = "kernel.self_test", Installation, Installation;
    /// The store reached a threshold.
    StorageThreshold(StorageThreshold) = "storage.threshold", Installation, Installation;
    /// The log rotated to a new generation.
    StoreRotated(StoreRotated) = "store.rotated", Installation, Installation;
    /// A harness instance broke the protocol.
    AdapterProtocolViolation(AdapterProtocolViolation) = "adapter.protocol_violation", Installation, Session;
    /// A provider broke the protocol.
    ProviderProtocolViolation(ProviderProtocolViolation) = "provider.protocol_violation", Installation, Installation;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn digest() -> Digest {
        Digest::new(format!("sha256:{}", "ab".repeat(32))).unwrap()
    }

    #[test]
    fn event_wire_form_is_type_and_data() {
        let e = Event::TurnEnded(TurnEnded {
            turn: TurnId::new("t-1").unwrap(),
            reason: TurnEndReason::Completed,
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            json!({"type": "turn.ended", "data": {"turn": "t-1", "reason": "completed"}})
        );
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), e);
    }

    #[test]
    fn empty_data_is_an_object() {
        let v = serde_json::to_value(Event::SessionClosed(Empty {})).unwrap();
        assert_eq!(v, json!({"type": "session.closed", "data": {}}));
    }

    #[test]
    fn unknown_type_reason_or_field_is_refused() {
        assert!(
            serde_json::from_value::<Event>(json!({"type": "turn.paused", "data": {}})).is_err()
        );
        assert!(
            serde_json::from_value::<Event>(
                json!({"type": "turn.ended", "data": {"turn": "t", "reason": "refused"}})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<Event>(
                json!({"type": "turn.ended", "data": {"turn": "t", "reason": "completed", "extra": 1}})
            )
            .is_err()
        );
    }

    #[test]
    fn content_kind_is_open() {
        let v = json!({"type": "turn.content", "data": {"turn": "t", "kind": "hologram", "content": {"body": 1}}});
        let e: Event = serde_json::from_value(v.clone()).unwrap();
        match &e {
            Event::TurnContent(c) => assert_eq!(c.kind, ContentKind::Other("hologram".into())),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(serde_json::to_value(&e).unwrap(), v);
    }

    #[test]
    fn strip_content_removes_only_content() {
        let mut e = Event::OpProposed(OpProposed {
            op: OperationId::new("op-1").unwrap(),
            turn: TurnId::new("t-1").unwrap(),
            instance: 1,
            tool_call_id: "toolu_1".into(),
            tool: "Bash".into(),
            kind: OpKind::Native,
            class: EffectClass::Effectful,
            policy_revision: 3,
            arguments_digest: digest(),
            content: Some(ArgumentsContent {
                arguments: json!({"command": "ls"}),
            }),
        });
        assert!(e.has_content());
        e.strip_content();
        assert!(!e.has_content());
        let v = serde_json::to_value(&e).unwrap();
        assert!(v["data"].get("content").is_none());
        assert_eq!(v["data"]["tool"], "Bash");
    }

    #[test]
    fn dispatch_target_wire_form() {
        let p = DispatchTarget::Provider(Name::new("mitzo").unwrap());
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({"provider": "mitzo"})
        );
        assert_eq!(
            serde_json::to_value(DispatchTarget::Instance(2)).unwrap(),
            json!({"instance": 2})
        );
    }

    #[test]
    fn types_are_unique_and_namespaced() {
        let mut seen = std::collections::HashSet::new();
        for t in Event::TYPES {
            assert!(seen.insert(*t), "duplicate {t}");
            assert!(t.contains('.'), "{t}");
        }
    }

    #[test]
    fn content_group_is_session_scoped() {
        let e = Event::TurnContent(TurnContent {
            turn: TurnId::new("t").unwrap(),
            kind: ContentKind::Usage,
            op: None,
            content: None,
        });
        assert_eq!(e.group(), Group::Content);
        assert_eq!(e.scope(), Scope::Session);
    }
}
