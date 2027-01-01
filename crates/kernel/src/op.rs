//! Operations and turns: their identifiers, states and closed reason lists
//! (sections 3.1 and 3.5).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::{ProviderName, SessionId};
use crate::record::Digest;

/// An operation's ID. It names the store generation it was created in
/// (section 3.10: a message about an operation that was not carried is told
/// apart by its generation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OpId {
    /// The generation.
    pub generation: u64,
    /// The number within the installation.
    pub n: u64,
}

impl fmt::Display for OpId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "g{}.{}", self.generation, self.n)
    }
}

/// An approval's ID (rows 3, 6 to 9 and 11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ApprovalId(pub u64);

/// A provider connection, numbered by the kernel. A provider's identity is
/// its name; a connection is one authenticated channel of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConnectionId(pub u64);

/// Section 2: K, kernel-executed (a Mitzo tool), N, native, or R, a write
/// that the session's relay holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    /// A Mitzo tool, executed by a provider.
    K,
    /// A tool built into the harness; the kernel only answers allow or deny.
    N,
    /// A relay effect (section 4.7.1): a push or an API write. It belongs to
    /// its session and to no turn.
    R,
}

/// Section 2, "Effect class".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectClass {
    /// Reads only.
    ReadOnly,
    /// Has an effect. Shell is always effectful.
    Effectful,
}

/// The three reports of one tool call (section 2, "Proposal").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    /// The pre-tool hook request.
    Hook,
    /// The permission request.
    Permission,
    /// The in-band call of a Mitzo tool.
    InBand,
}

/// Why an operation was denied (section 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    /// Row 2.
    Policy,
    /// Row 8.
    Approver,
    /// Row 9.
    Expired,
    /// Rows 5 and 7.
    StaleAuthority,
    /// Row 5, when the only failure is that the provider is not connected.
    ProviderUnavailable,
    /// Step R2.
    KernelRestart,
}

/// Why an operation was cancelled (section 3.12's closed lists).
///
/// Row 10's reasons (`turn_cancelled`, `turn_ended`, `session_stopped`,
/// `withdrawn`) apply to an operation that was never dispatched. Row 29's
/// causes (`turn_cancelled`, `turn_ended`, `withdrawn`, `in_band_cancelled`,
/// `deadline`, `provider_disconnected`, `gate_closed`, `result_before_send`)
/// apply to one that was dispatched and not sent. The record's `not_sent`
/// says which list a value is from; [`CancelCause::fits`] checks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelCause {
    /// Its turn was cancelled.
    TurnCancelled,
    /// Its turn ended.
    TurnEnded,
    /// Row 10: the session stopped.
    SessionStopped,
    /// The harness withdrew the request.
    Withdrawn,
    /// Row 29: the harness cancelled its in-band call.
    InBandCancelled,
    /// Row 29 (K): its deadline passed while the invoke was still queued.
    Deadline,
    /// Row 29 (K): the provider's connection was lost while it was queued.
    ProviderDisconnected,
    /// Row 29: the gate closed, whatever closed it (section 13.7).
    GateClosed,
    /// Row 29: its sender reported a result for an action never sent.
    ResultBeforeSend,
}

impl CancelCause {
    /// Whether this value is in row 10's list (`not_sent` false) or row
    /// 29's (`not_sent` true).
    pub fn fits(self, not_sent: bool) -> bool {
        use CancelCause::*;
        if not_sent {
            !matches!(self, SessionStopped)
        } else {
            matches!(self, TurnCancelled | TurnEnded | SessionStopped | Withdrawn)
        }
    }
}

/// Why an outcome is unknown (rows 13, 16a, 17, 22, 24, 26, 30, R3, R4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnknownReason {
    /// Row 13: the provider deadline passed.
    Timeout,
    /// Row 13: the provider broke the protocol.
    ProviderProtocol,
    /// Rows 16a and 17: no result was reported.
    NoResult,
    /// Row 22: the harness instance was lost.
    HarnessLost,
    /// Row 24: the grant was revoked.
    Revoked,
    /// Row 26: the instance broke the protocol.
    ProtocolViolation,
    /// Row 30: the session stopped for a cause no other row covers.
    SessionStopped,
    /// Steps R3 and R4.
    KernelRestart,
}

/// Row 28: what a provider says about an operation it was asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryAnswer {
    /// It has no record of it. Not proof that nothing happened.
    NotFound,
    /// It is still running.
    StillRunning,
}

/// An operation's state (section 3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum OpState {
    /// Recorded, not yet decided.
    Proposed,
    /// Policy needs the owner's answer.
    AwaitingApproval,
    /// The durable dispatch record exists.
    Dispatching,
    /// Terminal: a result, success.
    Completed,
    /// Terminal: a result, failure.
    Failed,
    /// Terminal: refused.
    Denied {
        /// Why.
        reason: DenyReason,
    },
    /// Terminal: nothing was sent.
    Cancelled {
        /// Why.
        reason: CancelCause,
    },
    /// Terminal: a native tool's turn was cancelled and it reported an error.
    Interrupted,
    /// Not terminal: dispatch may have happened and no result is known.
    OutcomeUnknown {
        /// Why.
        reason: UnknownReason,
    },
    /// Terminal: the owner accepted the unknown outcome.
    UnknownAcknowledged,
}

impl OpState {
    /// Terminal states (section 3.1).
    pub fn is_terminal(&self) -> bool {
        !matches!(
            self,
            Self::Proposed
                | Self::AwaitingApproval
                | Self::Dispatching
                | Self::OutcomeUnknown { .. }
        )
    }
}

/// A result, bounded (section 3.10, "Bounded records"): cut to the result
/// bound, with the full length, a digest of the full content and whether it
/// was cut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedResult {
    /// The content, cut at a character boundary to the bound.
    pub content: String,
    /// The full content's length in bytes.
    pub len: u64,
    /// The digest of the full content and its error flag.
    pub digest: Digest,
    /// Whether it was cut.
    pub truncated: bool,
}

/// The length of `c` once JSON-escaped, as the record's encoding writes it:
/// `"` and `\\` and the short escapes take two bytes, every other control
/// character six (`\u00XX`), and anything else its UTF-8 length.
fn escaped_char_len(c: char) -> u64 {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8() as u64,
    }
}

/// The length of `s` once JSON-escaped, without its quotes (section 3.10:
/// a record's bound is on its encoded size).
pub fn escaped_len(s: &str) -> u64 {
    s.chars().map(escaped_char_len).sum()
}

/// A tool call's canonical operation (section 2): its tool and arguments.
pub fn canonical_call(tool: &crate::ids::ToolName, args: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "tool": tool, "args": args })
}

/// The longest prefix of `s`, ending at a character boundary, whose escaped
/// length is at most `bound`.
pub fn escaped_prefix(s: &str, bound: u64) -> &str {
    let mut used = 0u64;
    for (i, c) in s.char_indices() {
        used += escaped_char_len(c);
        if used > bound {
            return &s[..i];
        }
    }
    s
}

impl BoundedResult {
    /// Bound `content` so that its **encoded** form is at most `bound`
    /// bytes (section 3.10, "Bounded records"): it is cut at a character
    /// boundary, keeping the full length, the digest of the full content and
    /// `truncated`. The record that holds it is then within its bound
    /// whatever the content escapes to.
    pub fn new(content: &str, is_error: bool, bound: u64) -> Self {
        let cut = escaped_prefix(content, bound).len();
        let mut full = Vec::with_capacity(content.len() + 1);
        full.push(u8::from(is_error));
        full.extend_from_slice(content.as_bytes());
        Self {
            content: content[..cut].to_owned(),
            len: content.len() as u64,
            digest: Digest::of(&full),
            truncated: cut < content.len(),
        }
    }
}

/// Where a turn input came from (section 3.5). Set from the authenticated
/// caller, never from the payload. Information only: it grants nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum Origin {
    /// The owner.
    Owner,
    /// Another session, through an operation it made.
    Agent {
        /// That session.
        session: SessionId,
    },
    /// A configured service.
    Service {
        /// Its name.
        name: ProviderName,
    },
}

/// Why a turn is cancelling (row T4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnCancelCause {
    /// The owner cancelled it.
    Owner,
    /// The owner closed the session.
    Close,
    /// The owner restarted the instance.
    Restart,
    /// A native deadline passed (row 23).
    OpDeadline,
    /// The turn reached its content limit (section 3.12: `content_limit`).
    #[serde(rename = "content_limit")]
    Limit,
    /// The turn's tool calls and results passed the tool limit (revision
    /// 24, `LIM-tool-content`). A kernel from before revision 24 cannot read
    /// a log that has one.
    ToolLimit,
}

impl TurnCancelCause {
    /// Rows T5, T6 and T7: how a turn cancelled for this cause ends.
    pub fn end_reason(self) -> TurnEndReason {
        match self {
            Self::Limit | Self::ToolLimit => TurnEndReason::Limit,
            Self::Owner | Self::Close | Self::Restart | Self::OpDeadline => {
                TurnEndReason::Cancelled
            }
        }
    }
}

/// Why a turn ended (section 3.5). A closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    /// Row T2.
    Completed,
    /// Rows T4a, T5, T6 and T7.
    Cancelled,
    /// Rows T3 and T7.
    Failed,
    /// Rows T5 to T7, when the content limit or the tool limit was the cause.
    Limit,
    /// Step R5.
    KernelRestart,
}

/// A turn's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum TurnState {
    /// Row T1 on a quiesced session (row S8): submitted, waiting for the
    /// launch's handshake (row S2).
    Waiting,
    /// The instance is working on it.
    Running,
    /// An interrupt was sent; the turn waits for the instance to end it.
    Cancelling {
        /// Why.
        cause: TurnCancelCause,
        /// The cancel deadline.
        deadline: u64,
    },
    /// Ended.
    Ended {
        /// Why.
        reason: TurnEndReason,
    },
}

/// Why a written steer was discarded (section 3.12's closed list).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscardCause {
    /// Row S4 with cause `steer_unresolved`: it was left over.
    LeftOver,
    /// Row S4 for any other cause: its instance was ended.
    Stopped,
    /// Step R5.
    KernelRestart,
    /// Row T9b: the harness refused it and will never run it.
    Refused,
}

/// A steer's state (section 3.5, "Steering"). A steer is **pending** from
/// `accepted` until its first outcome record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum SteerState {
    /// Recorded, not yet written.
    Accepted,
    /// Written to the instance while its turn was running.
    Written,
    /// Row T9a: completed inside its turn.
    Taken,
    /// Row T10: it became the next turn.
    BecameTurn,
    /// Its instance was ended with it left over, or the harness refused it.
    Discarded {
        /// Why.
        cause: DiscardCause,
    },
    /// Taken back before it could be written.
    NotDelivered,
    /// Step R5: the kernel restarted between its two records.
    DeliveryUnknown,
}

impl SteerState {
    /// Whether it has no outcome record yet (rule `STEER-one`).
    pub fn pending(&self) -> bool {
        matches!(self, Self::Accepted | Self::Written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_is_bounded_by_its_escaped_size() {
        let escapes = "\"\\\n\u{1}".repeat(1000);
        let r = BoundedResult::new(&escapes, false, 100);
        let encoded = serde_json::to_string(&r.content).unwrap();
        assert!(encoded.len() as u64 - 2 <= 100);
        assert_eq!(escaped_len(&r.content), encoded.len() as u64 - 2);
        assert!(r.truncated);
        assert_eq!(r.len, escapes.len() as u64);
    }

    #[test]
    fn a_result_is_cut_at_a_character_boundary_and_keeps_its_full_digest() {
        let r = BoundedResult::new("aé", false, 2);
        assert_eq!(r.content, "a");
        assert_eq!(r.len, 3);
        assert!(r.truncated);
        assert_eq!(r.digest, BoundedResult::new("aé", false, 100).digest);
        assert_ne!(r.digest, BoundedResult::new("aé", true, 100).digest);
    }
}
