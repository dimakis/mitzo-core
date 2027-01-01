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

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::cursor::Position;
use crate::ids::{
    ApprovalId, CredentialRef, Day, Digest, GitObject, Name, OperationId, Origin, Principal,
    SteerId, TurnId,
};

/// Decodes an optional member that, when present, is never `null`: the
/// schema gives each optional member a type that `null` is not. Used with
/// `#[serde(default)]`, so an absent member is `None`.
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// Why an event's data breaks a rule the schema states between its
/// members, or a bound its types do not carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidData {
    /// The event's type.
    pub event_type: &'static str,
    /// The rule it broke.
    pub rule: &'static str,
}

impl fmt::Display for InvalidData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.event_type, self.rule)
    }
}

impl std::error::Error for InvalidData {}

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
        /// A cancel found a native operation in flight on a harness whose
        /// manifest declares `interrupt_stops_tools` off (row T4).
        InterruptCannotStop = "interrupt_cannot_stop",
        /// The instance broke the protocol (rows 17, 20a, 26, 29 and T10a).
        ProtocolViolation = "protocol_violation",
        /// The instance exited or its channel closed (row 22 and row S4).
        HarnessLost = "harness_lost",
        /// The session's relay failed (row 30).
        RelayFailed = "relay_failed",
        /// The owner asked for containment to be retried (row S7).
        Retry = "retry",
        /// The custodian issued no credential for the launch: the account
        /// was removed or expired after the open's checks (row S3;
        /// revision 21, section 4.3). Nothing reached the relay.
        CredentialUnavailable = "credential_unavailable",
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
    /// Why an all-sessions grant ended (`service.grant_all_ended {cause}`,
    /// section 3.5, revision 21).
    GrantAllEndCause {
        /// It lapsed at its `expires_at`, including when found lapsed at
        /// recovery.
        Expired = "expired",
        /// The owner ended it with `service.revoke_all`.
        Revoked = "revoked",
        /// A new all-sessions grant for the same name replaced it, in one step.
        Replaced = "replaced",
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
        /// Revision 24: the turn's tool calls and their results passed the
        /// tool limit (section 3.10).
        ToolLimit = "tool_limit",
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
        /// R: a write to GitHub that the session's network relay holds
        /// (section 4.7.1).
        Relay = "relay",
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
    /// The class of a write to GitHub (section 4.7.2): an `op.proposed`'s
    /// `tool`, for a write.
    WriteClass {
        /// A push that creates or updates branches only.
        Push = "R-push",
        /// A push that deletes a branch.
        PushDelete = "R-push-delete",
        /// A push that creates, moves or deletes a tag.
        PushTag = "R-push-tag",
        /// Opening a pull request.
        PrOpen = "R-pr-open",
        /// A comment on, or an edit of, a pull request the agent opened.
        PrWrite = "R-pr-write",
        /// A review, never an approval, of a pull request the agent opened.
        PrReview = "R-pr-review",
        /// Either of the last two on a pull request someone else opened.
        PrOther = "R-pr-other",
    }
);

impl WriteClass {
    /// Whether it is a push, and not a write through the API.
    pub const fn is_push(self) -> bool {
        matches!(self, Self::Push | Self::PushDelete | Self::PushTag)
    }
}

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
        /// The session's GitHub credential had expired (R; section 4.7.3,
        /// check one).
        CredentialExpired = "credential_expired",
    }
);

closed_enum!(
    /// Why an operation was cancelled before dispatch (`op.cancelled
    /// {reason}` with `not_sent` false, row 10).
    CancelledReason {
        /// Its turn was cancelled.
        TurnCancelled = "turn_cancelled",
        /// Its turn ended.
        TurnEnded = "turn_ended",
        /// Its session stopped.
        SessionStopped = "session_stopped",
        /// The harness withdrew the request.
        Withdrawn = "withdrawn",
        /// The program that made the write went away (R, row W3).
        ClientGone = "client_gone",
        /// The session's mode or overrides changed (R, row W2b).
        AuthorityChanged = "authority_changed",
    }
);

closed_enum!(
    /// Why a dispatched action never left (`op.cancelled {cause}` with
    /// `not_sent` true): the send gate took it back (row 29), or the relay
    /// did not send the write (rows W2a and W4).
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
        /// The program that made the write went away (R).
        ClientGone = "client_gone",
        /// The held write is not the one that was approved (R; section
        /// 4.7.3, check two).
        BindingMismatch = "binding_mismatch",
        /// The relay holds no token for its repository (R).
        OutOfScope = "out_of_scope",
        /// The relay's token for its repository had expired (R).
        CredentialExpired = "credential_expired",
    }
);

closed_enum!(
    /// Why a written steer was discarded (`steer.discarded {cause}`; section
    /// 3.5, row T9b, step R5).
    DiscardCause {
        /// It was left over when its session stopped with `steer_unresolved` (row S4).
        LeftOver = "left_over",
        /// Its instance was ended for any other cause (row S4).
        Stopped = "stopped",
        /// The kernel restarted (step R5).
        KernelRestart = "kernel_restart",
        /// The harness refused it and will never run it (row T9b).
        Refused = "refused",
    }
);

closed_enum!(
    /// Why an operation's outcome is unknown (rows 13, 16a, 17, 22, 24, 26
    /// and 30, steps R3 and R4; rows W6 and W8).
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
        /// The relay had no answer to a write it may have sent (row W6).
        RelayNoAnswer = "relay_no_answer",
    }
);

closed_enum!(
    /// Where an unknown outcome's effect may be.
    Locality {
        /// Inside the session: its processes have been ended. A native tool.
        Local = "local",
        /// At a provider: it may still finish there. A Mitzo tool.
        External = "external",
        /// At GitHub: it may have reached it. A write.
        Remote = "remote",
    }
);

impl UnknownReason {
    /// Whether this reason can go with `locality`: `external` (a Mitzo
    /// tool) takes `timeout`, `provider_protocol` or `kernel_restart`;
    /// `remote` (a write) takes `relay_no_answer`, `session_stopped` or
    /// `kernel_restart`; `local` (a native tool) takes the others,
    /// `session_stopped` or `kernel_restart`.
    pub const fn fits(self, locality: Locality) -> bool {
        match self {
            UnknownReason::KernelRestart => true,
            UnknownReason::SessionStopped => !matches!(locality, Locality::External),
            UnknownReason::Timeout | UnknownReason::ProviderProtocol => {
                matches!(locality, Locality::External)
            }
            UnknownReason::RelayNoAnswer => matches!(locality, Locality::Remote),
            UnknownReason::NoResult
            | UnknownReason::HarnessLost
            | UnknownReason::Revoked
            | UnknownReason::ProtocolViolation => matches!(locality, Locality::Local),
        }
    }
}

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
    /// Why the upstream refused the model credential (row B3).
    UpstreamRefusal {
        /// The upstream answered that the credential is not valid.
        CredentialRefused = "credential_refused",
        /// The credential is valid and not allowed this.
        PermissionRefused = "permission_refused",
        /// The relay's own expiry check; nothing was sent.
        CredentialExpired = "credential_expired",
        /// The account's usage limit was reached. The only reason that
        /// carries `resets_at`.
        LimitReached = "limit_reached",
    }
);

closed_enum!(
    /// The relay profile a credential was issued for
    /// (`relay.credential_issued {profile}`, section 4.3, revision 21).
    CredentialProfile {
        /// A model account's credential.
        Model = "model",
        /// A GitHub App installation token, for the session's network work
        /// (section 4.7).
        Github = "github",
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub instructions_digest: Option<Digest>,
    /// The mode in force.
    pub mode: Mode,
    /// The grant's named-tool overrides (section 3.11).
    pub overrides: Vec<String>,
    /// Who opened the session. The same on every instance.
    pub opened_by: Principal,
    /// The approved operation this session was opened for (section 3.5).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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

/// `session.served` (section 3.5, revision 21): the owner's
/// `session.serve` set both of a name's per-session grants, as given, or
/// the owner's `serves` on `session.open` gave them (one for each name,
/// after the opening's step's other events).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionServed {
    /// The configured service or provider name.
    pub name: Name,
    /// Whether the name may deliver (submit and steer) here.
    pub deliver: bool,
    /// Whether the name may restart this session.
    pub restart: bool,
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub from_steer: Option<SteerId>,
    /// The digest of its input.
    pub input_digest: Digest,
    /// The input's text. Content.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub content: Option<SteerContent>,
}

/// A steer's text. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteerContent {
    /// The text.
    pub text: String,
}

/// `steer.discarded`: a written steer was discarded (section 3.5, row T9b,
/// step R5).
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

/// `turn.content`: the harness's content, in a display-only envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnContent {
    /// The turn it belongs to.
    pub turn: TurnId,
    /// What it is. An open set.
    pub kind: ContentKind,
    /// The operation it is about, for a tool call or a tool result.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub op: Option<OperationId>,
    /// The content as the harness reported it.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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

/// `op.proposed` (rows 1 and W1).
///
/// A tool call ([`OpKind::Kernel`], [`OpKind::Native`]) has a `turn` and a
/// `tool_call_id`. A write ([`OpKind::Relay`]) has a `binding_digest`, and its
/// content has what it does. [`Event::check`] holds the two apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpProposed {
    /// The operation.
    pub op: OperationId,
    /// Its turn. For a write, the turn that was running, if one was, as
    /// information only: a write belongs to its session and outlives it.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub turn: Option<TurnId>,
    /// The harness instance that proposed it. For a write, the one whose
    /// relay holds it.
    pub instance: u32,
    /// The harness's tool-call ID (the proposal key, with session and
    /// instance). A write has none.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tool_call_id: Option<String>,
    /// The tool's name. For a write, its [`WriteClass`].
    pub tool: String,
    /// Mitzo tool, native tool or write.
    pub kind: OpKind,
    /// Its effect class.
    pub class: EffectClass,
    /// The policy revision it was recorded under.
    pub policy_revision: u64,
    /// The digest of the canonical arguments.
    pub arguments_digest: Digest,
    /// A write only: the digest of its wire binding, which an approval binds
    /// and the release repeats (section 4.7.3).
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub binding_digest: Option<Digest>,
    /// The canonical arguments. Content.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub content: Option<ArgumentsContent>,
}

impl OpProposed {
    /// The first rule between its members that it breaks, if any.
    fn broken(&self) -> Option<&'static str> {
        let write = self.content.as_ref().map(|c| c.write.as_ref());
        if self.kind != OpKind::Relay {
            return if self.turn.is_none() || self.tool_call_id.is_none() {
                Some("a tool call has turn and tool_call_id")
            } else if self.binding_digest.is_some() || matches!(write, Some(Some(_))) {
                Some("binding_digest and content.write only with kind relay")
            } else {
                None
            };
        }
        let Some(class) = WriteClass::ALL
            .iter()
            .find(|c| c.as_str() == self.tool.as_str())
        else {
            return Some("a write's tool is its class");
        };
        if self.class != EffectClass::Effectful {
            return Some("a write is effectful");
        }
        if self.tool_call_id.is_some() || self.binding_digest.is_none() {
            return Some("a write has binding_digest and no tool_call_id");
        }
        match write {
            None => None,
            Some(None) => Some("a write's content has write"),
            Some(Some(w)) => w.broken(class.is_push()),
        }
    }
}

/// An operation's canonical arguments. Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgumentsContent {
    /// The arguments. For a write, the text it carries, whole: its `title`
    /// and its `body`, each null if it has none.
    pub arguments: serde_json::Value,
    /// A write only: what it does.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub write: Option<WriteContent>,
}

/// What a write does, as the relay read it and as an approval binds it
/// (section 4.7.3). Content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteContent {
    /// The one repository it reaches.
    pub repository: WriteRepository,
    /// The size of the request as it will be sent: for a push, about its
    /// pack's.
    pub body_bytes: u64,
    /// What it asks GitHub to do.
    pub request: WriteRequest,
}

impl WriteContent {
    fn broken(&self, push: bool) -> Option<&'static str> {
        let named = !self.repository.owner.is_empty() && !self.repository.name.is_empty();
        if !named {
            return Some("a write's repository has an owner and a name");
        }
        match &self.request {
            WriteRequest::Push(p) if push => {
                (p.commands.is_empty() || !p.commands.iter().all(PushCommand::is_whole)).then_some(
                    "a push has commands, each on a branch or a tag with an old object, a new \
                     one or both",
                )
            }
            WriteRequest::Api(a) if !push => (a.operation.is_empty()
                || a.targets
                    .iter()
                    .any(|t| t.kind.is_empty() || t.author.as_deref() == Some("")))
            .then_some("an API write's operation, kinds and authors are not empty"),
            _ => Some("a write's request fits its class"),
        }
    }
}

/// The repository a write reaches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteRepository {
    /// GitHub's number for it, which decides which repository it is.
    pub id: u64,
    /// Its owner's name, in the session's grant.
    pub owner: String,
    /// Its name, in the session's grant.
    pub name: String,
}

/// What a write asks GitHub to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum WriteRequest {
    /// A push.
    Push(PushRequest),
    /// A write through the API.
    Api(ApiRequest),
}

/// A push: all of its commands, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushRequest {
    /// Its commands.
    pub commands: Vec<PushCommand>,
}

/// One command of a push. It creates its ref with no `old`, deletes it with
/// no `new`, and otherwise updates it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushCommand {
    /// The branch's or tag's full name.
    #[serde(rename = "ref")]
    pub name: String,
    /// The object it named.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub old: Option<GitObject>,
    /// The object it is to name.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub new: Option<GitObject>,
}

impl PushCommand {
    fn is_whole(&self) -> bool {
        let named = ["refs/heads/", "refs/tags/"]
            .iter()
            .any(|p| self.name.strip_prefix(p).is_some_and(|n| !n.is_empty()));
        named && (self.old.is_some() || self.new.is_some())
    }
}

/// A write through the API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiRequest {
    /// The operation's name (section 4.7.2). An open set.
    pub operation: String,
    /// What it acts on, each in the write's repository. Empty when it acts on
    /// nothing that is there yet.
    pub targets: Vec<WriteTarget>,
}

/// One thing an API write acts on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteTarget {
    /// What it is, such as `pull_request`. An open set.
    pub kind: String,
    /// Its number in the repository.
    pub number: u64,
    /// The GitHub login of whoever opened it, if the relay said.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub author: Option<String>,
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

/// Who an operation was dispatched to (rows 4 and W2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum DispatchTarget {
    /// A Mitzo tool, to this provider.
    Provider(Name),
    /// A native tool, allowed to this harness instance.
    Instance(u32),
    /// A write, released to the relay of this launch: its instance number.
    Relay(u32),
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub approval: Option<ApprovalId>,
    /// When the kernel stops waiting for a Mitzo tool's or a write's answer,
    /// in milliseconds since the Unix epoch. A write always has one.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub content: Option<ResultContent>,
}

/// `op.failed` (rows 12 and 15).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpFailed {
    /// The operation.
    pub op: OperationId,
    /// It was never applied: on the provider's durable no-apply record (row
    /// 12), or for a write on the evidence `W5-not-applied` lists.
    pub not_applied: bool,
    /// What is known about the result.
    pub result: ResultMeta,
    /// The result. Content.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub rule: Option<String>,
}

/// `op.cancelled` (rows 10 and 29).
///
/// On the wire: `{op, not_sent: false, reason}` (row 10) or `{op, not_sent:
/// true, cause}` (row 29), never both and never neither.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "OpCancelledWire", into = "OpCancelledWire")]
pub struct OpCancelled {
    /// The operation.
    pub op: OperationId,
    /// Before dispatch, or taken back by the send gate.
    pub cancellation: Cancellation,
}

/// How an operation was cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancellation {
    /// Before dispatch (row 10). On the wire: `not_sent` false, with `reason`.
    BeforeDispatch(CancelledReason),
    /// Its dispatch was recorded and the send gate took the action back
    /// before it left (row 29). On the wire: `not_sent` true, with `cause`.
    NotSent(NotSentCause),
}

/// `op.cancelled`'s data as it is on the wire.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpCancelledWire {
    op: OperationId,
    not_sent: bool,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    reason: Option<CancelledReason>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    cause: Option<NotSentCause>,
}

impl TryFrom<OpCancelledWire> for OpCancelled {
    type Error = InvalidData;
    fn try_from(w: OpCancelledWire) -> Result<Self, InvalidData> {
        let cancellation = match (w.not_sent, w.reason, w.cause) {
            (false, Some(r), None) => Cancellation::BeforeDispatch(r),
            (true, None, Some(c)) => Cancellation::NotSent(c),
            _ => {
                return Err(InvalidData {
                    event_type: "op.cancelled",
                    rule: "reason exactly when not_sent is false, cause exactly when it is true",
                });
            }
        };
        Ok(OpCancelled {
            op: w.op,
            cancellation,
        })
    }
}

impl From<OpCancelled> for OpCancelledWire {
    fn from(c: OpCancelled) -> Self {
        let (not_sent, reason, cause) = match c.cancellation {
            Cancellation::BeforeDispatch(r) => (false, Some(r), None),
            Cancellation::NotSent(c) => (true, None, Some(c)),
        };
        OpCancelledWire {
            op: c.op,
            not_sent,
            reason,
            cause,
        }
    }
}

/// `op.outcome_unknown`. Its reason must fit its locality
/// ([`UnknownReason::fits`]); decoding and [`Event::check`] refuse one that
/// does not.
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

/// `op.reconciled` (row 18). `not_applied` is true only with outcome
/// `failed`; decoding and [`Event::check`] refuse it otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpReconciled {
    /// The operation.
    pub op: OperationId,
    /// How it ended.
    pub outcome: Outcome,
    /// The result arrived after its deadline.
    pub late: bool,
    /// A failure the provider never applied (row 18).
    pub not_applied: bool,
    /// What is known about the result.
    pub result: ResultMeta,
    /// The result. Content.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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
    /// The accounting day.
    pub day: Day,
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

/// `relay.upstream_refused` (row B3). `resets_at` is present only with
/// `limit_reached`; decoding and [`Event::check`] refuse it otherwise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayUpstreamRefused {
    /// Why.
    pub reason: UpstreamRefusal,
    /// When the limit resets, in milliseconds since the Unix epoch, if the
    /// provider said.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub resets_at: Option<u64>,
}

/// `budget.day` (row B4): a new accounting day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetDay {
    /// The new day.
    pub day: Day,
    /// The day before's last count.
    pub previous_count: u64,
}

/// `budget.cap` (row B5): the daily cap was set, changed or removed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetCap {
    /// The cap; absent when removed.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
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

/// The longest `label` and `kind` of `relay.credential_issued`, in
/// characters: the command schema's label bound.
pub const LABEL_MAX: usize = 256;

/// Whether `s` is 1 to [`LABEL_MAX`] characters.
fn is_label(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= LABEL_MAX
}

/// `relay.credential_issued` (section 4.3, revision 21): the custodian
/// issued a credential for one profile of the session's relay. It never
/// carries the value or a digest of it, and it is not content. `label` and
/// `kind` are 1 to [`LABEL_MAX`] characters; decoding and [`Event::check`]
/// refuse others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayCredentialIssued {
    /// The enrolled account, by its label.
    pub label: String,
    /// The credential's kind, such as `anthropic-api-key` or
    /// `github-app-token`.
    pub kind: String,
    /// The relay profile it was issued for.
    pub profile: CredentialProfile,
    /// When it expires, in milliseconds since the Unix epoch; absent when
    /// it does not expire.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expiry: Option<u64>,
    /// A re-enrolment: a second issue for the same launch, sent on the
    /// re-enrolment frame.
    pub reenrolment: bool,
    /// Which credential it was (revision 26, section 4.3, `ENROL-in-use`).
    /// Absent from a kernel before that revision, and read as `none`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential: Option<CredentialRef>,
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
    /// The threshold, in percent of the bound: at most 100. Decoding and
    /// [`Event::check`] refuse more.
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

/// `service.grant_all_started` (section 3.5, revision 21): the owner's
/// `service.grant_all` gave a name a power in every session that is not
/// `closed` or `abandoned`, until `expires_at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceGrantAllStarted {
    /// The configured service name.
    pub name: Name,
    /// Whether it gives deliver.
    pub deliver: bool,
    /// Whether it gives restart.
    pub restart: bool,
    /// When it lapses, in milliseconds since the Unix epoch.
    pub expires_at: u64,
}

/// `service.grant_all_ended` (section 3.5, revision 21): a name's
/// all-sessions grant ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceGrantAllEnded {
    /// The configured service name.
    pub name: Name,
    /// Why.
    pub cause: GrantAllEndCause,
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
    SteerDiscarded,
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
    SessionServed,
    TurnCancelling,
    TurnEnded,
    SteerBecameTurn,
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
    RelayCredentialIssued,
    SessionRecoveryReleased,
    KernelStarted,
    KernelSelfTest,
    StorageThreshold,
    StoreRotated,
    AdapterProtocolViolation,
    ProviderProtocolViolation,
    ServiceGrantAllStarted,
    ServiceGrantAllEnded
);

macro_rules! events {
    ($($(#[$vm:meta])* $var:ident($data:ty) = $s:literal, $group:ident, $scope:ident;)+) => {
        /// One event of the closed list. On the wire: `{"type": ..., "data": {...}}`.
        ///
        /// Decoding refuses an unknown type or member, and data that breaks
        /// a rule [`Event::check`] states.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "type", content = "data", try_from = "RawEvent")]
        pub enum Event {
            $($(#[$vm])* #[serde(rename = $s)] $var($data),)+
        }

        /// The event as decoded, before [`Event::check`].
        #[derive(Deserialize)]
        #[serde(tag = "type", content = "data", deny_unknown_fields)]
        enum RawEvent {
            $(#[serde(rename = $s)] $var($data),)+
        }

        impl TryFrom<RawEvent> for Event {
            type Error = InvalidData;
            fn try_from(raw: RawEvent) -> Result<Self, InvalidData> {
                let e = match raw { $(RawEvent::$var(d) => Event::$var(d)),+ };
                e.check()?;
                Ok(e)
            }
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
    /// Checks the rules the schema states between an event's data members,
    /// and the bounds its Rust types do not carry. Decoding runs it;
    /// [`LoggedEvent::check`](crate::LoggedEvent::check) runs it on what
    /// the kernel emits.
    ///
    /// - `op.proposed`: a tool call and a write each have their own members,
    ///   and a write's fit its class;
    /// - `op.outcome_unknown`: the reason fits the locality ([`UnknownReason::fits`]);
    /// - `op.reconciled`: `not_applied` only with outcome `failed`;
    /// - `relay.upstream_refused`: `resets_at` only with `limit_reached`;
    /// - `relay.credential_issued`: `label` and `kind` are 1 to
    ///   [`LABEL_MAX`] characters;
    /// - `storage.threshold`: `percent` at most 100;
    /// - `turn.content`: `kind` is not empty.
    ///
    /// `op.cancelled`'s rule (`reason` or `cause`, by `not_sent`) is in its
    /// type, [`Cancellation`].
    pub fn check(&self) -> Result<(), InvalidData> {
        let broken = match self {
            Event::OpOutcomeUnknown(d) => (!d.reason.fits(d.locality)).then_some(
                "reason fits locality: external takes timeout, provider_protocol or \
                 kernel_restart; remote takes relay_no_answer, session_stopped or \
                 kernel_restart; local takes the others, session_stopped or kernel_restart",
            ),
            Event::OpProposed(d) => d.broken(),
            Event::OpDispatching(d) => (matches!(d.target, DispatchTarget::Relay(_))
                && d.deadline.is_none())
            .then_some("a write's dispatch has a deadline"),
            Event::OpReconciled(d) => (d.not_applied && d.outcome != Outcome::Failed)
                .then_some("not_applied is true only with outcome failed"),
            Event::RelayUpstreamRefused(d) => (d.resets_at.is_some()
                && d.reason != UpstreamRefusal::LimitReached)
                .then_some("resets_at only with reason limit_reached"),
            Event::RelayCredentialIssued(d) => (!is_label(&d.label))
                .then_some("label is 1 to 256 characters")
                .or_else(|| (!is_label(&d.kind)).then_some("kind is 1 to 256 characters")),
            Event::StorageThreshold(d) => (d.percent > 100).then_some("percent is at most 100"),
            Event::TurnContent(d) => matches!(&d.kind, ContentKind::Other(k) if k.is_empty())
                .then_some("kind is not empty"),
            _ => None,
        };
        match broken {
            Some(rule) => Err(InvalidData {
                event_type: self.type_name(),
                rule,
            }),
            None => Ok(()),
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
    /// The owner set a name's deliver and restart grants in the session.
    SessionServed(SessionServed) = "session.served", Session, Session;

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
    /// A written steer was discarded.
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
    /// A credential was issued for one profile of the session's relay.
    RelayCredentialIssued(RelayCredentialIssued) = "relay.credential_issued", Budget, Session;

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
    /// A name was granted a power in every session, for a stated time.
    ServiceGrantAllStarted(ServiceGrantAllStarted) = "service.grant_all_started", Installation, Installation;
    /// A name's all-sessions grant ended.
    ServiceGrantAllEnded(ServiceGrantAllEnded) = "service.grant_all_ended", Installation, Installation;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn digest() -> Digest {
        Digest::new(format!("sha256:{}", "ab".repeat(32))).unwrap()
    }

    fn turn() -> TurnId {
        TurnId::from_bits(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef)
    }

    fn op() -> OperationId {
        OperationId::from_parts(1, 42)
    }

    fn result() -> ResultMeta {
        ResultMeta {
            digest: digest(),
            length: 3,
            truncated: false,
        }
    }

    #[test]
    fn event_wire_form_is_type_and_data() {
        let e = Event::TurnEnded(TurnEnded {
            turn: turn(),
            reason: TurnEndReason::Completed,
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            json!({"type": "turn.ended", "data": {"turn": turn().as_str(), "reason": "completed"}})
        );
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), e);
    }

    #[test]
    fn identifiers_in_data_have_their_own_forms() {
        let ok =
            json!({"type": "turn.ended", "data": {"turn": turn().as_str(), "reason": "completed"}});
        assert!(serde_json::from_value::<Event>(ok).is_ok());
        let bad = json!({"type": "turn.ended", "data": {"turn": "t-1", "reason": "completed"}});
        assert!(serde_json::from_value::<Event>(bad).is_err());
        let bad = json!({"type": "op.interrupted", "data": {"op": "op-1"}});
        assert!(serde_json::from_value::<Event>(bad).is_err());
        let ok = json!({"type": "op.interrupted", "data": {"op": "g1.2"}});
        assert!(serde_json::from_value::<Event>(ok).is_ok());
    }

    #[test]
    fn an_optional_member_is_never_null() {
        let v = json!({"type": "op.denied", "data": {"op": "g1.2", "reason": "policy"}});
        assert!(serde_json::from_value::<Event>(v).is_ok());
        let v =
            json!({"type": "op.denied", "data": {"op": "g1.2", "reason": "policy", "rule": null}});
        assert!(serde_json::from_value::<Event>(v).is_err());
    }

    #[test]
    fn op_cancelled_carries_reason_or_cause_by_not_sent() {
        let before = Event::OpCancelled(OpCancelled {
            op: op(),
            cancellation: Cancellation::BeforeDispatch(CancelledReason::SessionStopped),
        });
        let v = serde_json::to_value(&before).unwrap();
        assert_eq!(
            v["data"],
            json!({"op": "g1.42", "not_sent": false, "reason": "session_stopped"})
        );
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), before);
        let not_sent = Event::OpCancelled(OpCancelled {
            op: op(),
            cancellation: Cancellation::NotSent(NotSentCause::GateClosed),
        });
        let v = serde_json::to_value(&not_sent).unwrap();
        assert_eq!(
            v["data"],
            json!({"op": "g1.42", "not_sent": true, "cause": "gate_closed"})
        );
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), not_sent);
        for bad in [
            json!({"op": "g1.42", "not_sent": true, "reason": "withdrawn"}),
            json!({"op": "g1.42", "not_sent": false, "cause": "withdrawn"}),
            json!({"op": "g1.42", "not_sent": false}),
            json!({"op": "g1.42", "not_sent": true}),
            json!({"op": "g1.42", "not_sent": true, "reason": "withdrawn", "cause": "withdrawn"}),
            json!({"op": "g1.42", "reason": "withdrawn"}),
            // A row 29 cause is not a row 10 reason, and the reverse.
            json!({"op": "g1.42", "not_sent": false, "reason": "gate_closed"}),
            json!({"op": "g1.42", "not_sent": true, "cause": "session_stopped"}),
            json!({"op": "g1.42", "not_sent": false, "reason": "withdrawn", "x": 1}),
        ] {
            let v = json!({"type": "op.cancelled", "data": bad});
            assert!(serde_json::from_value::<Event>(v).is_err(), "{bad}");
        }
    }

    #[test]
    fn outcome_unknown_reason_fits_locality() {
        for &reason in UnknownReason::ALL {
            for &locality in Locality::ALL {
                use UnknownReason as R;
                let fits = match locality {
                    Locality::External => {
                        matches!(reason, R::Timeout | R::ProviderProtocol | R::KernelRestart)
                    }
                    Locality::Remote => {
                        matches!(
                            reason,
                            R::RelayNoAnswer | R::SessionStopped | R::KernelRestart
                        )
                    }
                    Locality::Local => {
                        !matches!(reason, R::Timeout | R::ProviderProtocol | R::RelayNoAnswer)
                    }
                };
                assert_eq!(reason.fits(locality), fits, "{reason:?} {locality:?}");
                let e = Event::OpOutcomeUnknown(OpOutcomeUnknown {
                    op: op(),
                    reason,
                    locality,
                });
                assert_eq!(e.check().is_ok(), fits);
                let v = serde_json::to_value(&e).unwrap();
                assert_eq!(serde_json::from_value::<Event>(v).is_ok(), fits);
            }
        }
    }

    #[test]
    fn reconciled_not_applied_only_with_failed() {
        for (outcome, not_applied, ok) in [
            (Outcome::Completed, false, true),
            (Outcome::Failed, false, true),
            (Outcome::Failed, true, true),
            (Outcome::Completed, true, false),
        ] {
            let e = Event::OpReconciled(OpReconciled {
                op: op(),
                outcome,
                late: true,
                not_applied,
                result: result(),
                content: None,
            });
            assert_eq!(e.check().is_ok(), ok);
            let v = serde_json::to_value(&e).unwrap();
            assert_eq!(v["data"]["not_applied"], json!(not_applied));
            assert_eq!(serde_json::from_value::<Event>(v).is_ok(), ok);
        }
        let missing = json!({"type": "op.reconciled", "data": {"op": "g1.2",
            "outcome": "failed", "late": false, "result": {"digest": digest(), "length": 1, "truncated": false}}});
        assert!(serde_json::from_value::<Event>(missing).is_err());
    }

    #[test]
    fn op_failed_says_whether_it_was_applied() {
        let e = Event::OpFailed(OpFailed {
            op: op(),
            not_applied: true,
            result: result(),
            content: None,
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["data"]["not_applied"], json!(true));
        assert_eq!(serde_json::from_value::<Event>(v.clone()).unwrap(), e);
        let mut missing = v;
        missing["data"]
            .as_object_mut()
            .unwrap()
            .remove("not_applied");
        assert!(serde_json::from_value::<Event>(missing).is_err());
    }

    #[test]
    fn resets_at_only_with_limit_reached() {
        for &reason in UpstreamRefusal::ALL {
            for resets_at in [None, Some(1_796_950_000_000)] {
                let ok = resets_at.is_none() || reason == UpstreamRefusal::LimitReached;
                let e = Event::RelayUpstreamRefused(RelayUpstreamRefused { reason, resets_at });
                assert_eq!(e.check().is_ok(), ok, "{reason:?}");
                let v = serde_json::to_value(&e).unwrap();
                assert_eq!(serde_json::from_value::<Event>(v).is_ok(), ok);
            }
        }
        let old =
            json!({"type": "relay.upstream_refused", "data": {"reason": "credential_rejected"}});
        assert!(serde_json::from_value::<Event>(old).is_err());
    }

    #[test]
    fn credential_issued_carries_no_secret_and_bounds_its_labels() {
        let e = Event::RelayCredentialIssued(RelayCredentialIssued {
            label: "work".into(),
            kind: "github-app-token".into(),
            profile: CredentialProfile::Github,
            expiry: Some(1_796_950_000_000),
            reenrolment: true,
            credential: Some(CredentialRef::None),
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            json!({"type": "relay.credential_issued", "data": {"label": "work",
                "kind": "github-app-token", "profile": "github",
                "expiry": 1_796_950_000_000_u64, "reenrolment": true,
                "credential": "none"}})
        );
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), e);
        assert_eq!(e.group(), Group::Budget);
        assert_eq!(e.scope(), Scope::Session);
        assert!(!e.has_content());

        // No expiry: a credential that does not expire.
        let v = json!({"type": "relay.credential_issued", "data": {"label": "personal",
            "kind": "anthropic-api-key", "profile": "model", "reenrolment": false}});
        // Nor a credential: a kernel before revision 26.
        match serde_json::from_value::<Event>(v.clone()).unwrap() {
            Event::RelayCredentialIssued(d) => assert_eq!(d.credential, None),
            other => panic!("{other:?}"),
        }
        let id = CredentialRef::Id(crate::CredentialId::from_bits(0xab));
        for (credential, want) in [
            (json!("none"), Some(CredentialRef::None)),
            (json!(format!("{:032x}", 0xab)), Some(id)),
            (json!(format!("{:032X}", 0xab)), None),
            (json!("ab"), None),
            (json!(""), None),
            (json!(null), None),
        ] {
            let mut v = v.clone();
            v["data"]["credential"] = credential.clone();
            let got = serde_json::from_value::<Event>(v.clone()).ok();
            if let Some(e) = &got {
                assert_eq!(serde_json::to_value(e).unwrap(), v);
            }
            let got = got.map(|e| match e {
                Event::RelayCredentialIssued(d) => d.credential,
                other => panic!("{other:?}"),
            });
            assert_eq!(got, want.map(Some), "{credential}");
        }

        let at_max = "a".repeat(LABEL_MAX);
        let over = "a".repeat(LABEL_MAX + 1);
        for (label, kind, ok) in [
            (at_max.as_str(), at_max.as_str(), true),
            ("", "anthropic-api-key", false),
            ("work", "", false),
            (over.as_str(), "anthropic-api-key", false),
            ("work", over.as_str(), false),
        ] {
            let e = Event::RelayCredentialIssued(RelayCredentialIssued {
                label: label.into(),
                kind: kind.into(),
                profile: CredentialProfile::Model,
                expiry: None,
                reenrolment: false,
                credential: None,
            });
            assert_eq!(e.check().is_ok(), ok, "{label:?} {kind:?}");
            let v = serde_json::to_value(&e).unwrap();
            assert_eq!(serde_json::from_value::<Event>(v).is_ok(), ok);
        }
        let v = json!({"type": "relay.credential_issued", "data": {"label": "work",
            "kind": "npm-token", "profile": "npm", "reenrolment": false}});
        assert!(
            serde_json::from_value::<Event>(v).is_err(),
            "npm is not a version 1 profile"
        );
        let v = json!({"type": "relay.credential_issued", "data": {"label": "work",
            "kind": "anthropic-api-key", "profile": "model", "reenrolment": false,
            "value": "x"}});
        assert!(
            serde_json::from_value::<Event>(v).is_err(),
            "never the value"
        );
    }

    #[test]
    fn service_grants_wire_form() {
        let served = Event::SessionServed(SessionServed {
            name: Name::new("pipeline").unwrap(),
            deliver: true,
            restart: false,
        });
        let v = serde_json::to_value(&served).unwrap();
        assert_eq!(
            v,
            json!({"type": "session.served", "data": {"name": "pipeline", "deliver": true, "restart": false}})
        );
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), served);
        assert_eq!(
            (served.group(), served.scope()),
            (Group::Session, Scope::Session)
        );

        let started = Event::ServiceGrantAllStarted(ServiceGrantAllStarted {
            name: Name::new("pipeline").unwrap(),
            deliver: true,
            restart: true,
            expires_at: 1_796_950_000_000,
        });
        let v = serde_json::to_value(&started).unwrap();
        assert_eq!(
            v["data"],
            json!({"name": "pipeline", "deliver": true, "restart": true, "expires_at": 1_796_950_000_000_u64})
        );
        assert_eq!(serde_json::from_value::<Event>(v.clone()).unwrap(), started);
        assert_eq!(
            (started.group(), started.scope()),
            (Group::Installation, Scope::Installation)
        );
        let mut no_expiry = v;
        no_expiry["data"]
            .as_object_mut()
            .unwrap()
            .remove("expires_at");
        assert!(serde_json::from_value::<Event>(no_expiry).is_err());

        for &cause in GrantAllEndCause::ALL {
            let ended = Event::ServiceGrantAllEnded(ServiceGrantAllEnded {
                name: Name::new("pipeline").unwrap(),
                cause,
            });
            let v = serde_json::to_value(&ended).unwrap();
            assert_eq!(v["data"]["cause"], json!(cause.as_str()));
            assert_eq!(serde_json::from_value::<Event>(v).unwrap(), ended);
            assert_eq!(ended.scope(), Scope::Installation);
        }
        let v = json!({"type": "service.grant_all_ended", "data": {"name": "pipeline", "cause": "owner"}});
        assert!(serde_json::from_value::<Event>(v).is_err());
        let v = json!({"type": "session.served", "data": {"name": "Pipeline", "deliver": true, "restart": true}});
        assert!(
            serde_json::from_value::<Event>(v).is_err(),
            "a name's own form"
        );
    }

    #[test]
    fn steer_discarded_has_a_cause() {
        let e = Event::SteerDiscarded(SteerDiscarded {
            steer: SteerId::from_bits(1),
            turn: turn(),
            cause: DiscardCause::Refused,
        });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["data"]["cause"], json!("refused"));
        assert_eq!(serde_json::from_value::<Event>(v.clone()).unwrap(), e);
        let mut missing = v;
        missing["data"].as_object_mut().unwrap().remove("cause");
        assert!(serde_json::from_value::<Event>(missing).is_err());
    }

    #[test]
    fn bounds_the_types_do_not_carry_are_checked() {
        let v = json!({"type": "storage.threshold", "data": {"percent": 100}});
        assert!(serde_json::from_value::<Event>(v).is_ok());
        let v = json!({"type": "storage.threshold", "data": {"percent": 101}});
        assert!(serde_json::from_value::<Event>(v).is_err());
        let v = json!({"type": "turn.content", "data": {"turn": turn().as_str(), "kind": ""}});
        assert!(serde_json::from_value::<Event>(v).is_err());
        let v = json!({"type": "budget.day", "data": {"day": "yesterday", "previous_count": 1}});
        assert!(serde_json::from_value::<Event>(v).is_err());
        let v = json!({"type": "budget.day", "data": {"day": "2026-12-14", "previous_count": 1}});
        assert!(serde_json::from_value::<Event>(v).is_ok());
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
        let t = turn();
        assert!(
            serde_json::from_value::<Event>(
                json!({"type": "turn.ended", "data": {"turn": t.as_str(), "reason": "refused"}})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<Event>(
                json!({"type": "turn.ended", "data": {"turn": t.as_str(), "reason": "completed", "extra": 1}})
            )
            .is_err()
        );
    }

    #[test]
    fn content_kind_is_open() {
        let v = json!({"type": "turn.content", "data": {"turn": turn().as_str(), "kind": "hologram", "content": {"body": 1}}});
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
            op: op(),
            turn: Some(turn()),
            instance: 1,
            tool_call_id: Some("toolu_1".into()),
            tool: "Bash".into(),
            kind: OpKind::Native,
            class: EffectClass::Effectful,
            policy_revision: 3,
            arguments_digest: digest(),
            binding_digest: None,
            content: Some(ArgumentsContent {
                arguments: json!({"command": "ls"}),
                write: None,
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
        assert_eq!(
            serde_json::to_value(DispatchTarget::Relay(2)).unwrap(),
            json!({"relay": 2})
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
            turn: turn(),
            kind: ContentKind::Usage,
            op: None,
            content: None,
        });
        assert_eq!(e.group(), Group::Content);
        assert_eq!(e.scope(), Scope::Session);
    }
}
