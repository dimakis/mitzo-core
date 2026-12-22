//! What the adapter reports: typed facts about one Claude Code process.
//!
//! Every event says what happened on the wire or to the process, keyed by the
//! protocol's own identifiers (`tool_use_id`, control `request_id`) and by the
//! adapter's turn numbers. None of them is a decision: the caller maps them
//! onto its own states.

use mitzo_claude_protocol::content::{MessageContent, ToolResultBlock};
use mitzo_claude_protocol::control::{
    CanUseTool, ControlError, ControlSuccess, HookCallback, InitializeResponse, InterruptReceipt,
    SetPermissionModeAck,
};
use mitzo_claude_protocol::output::{
    ApiRetry, AssistantMessage, CompactBoundary, ResultMessage, StreamEvent, SystemInit,
    UserMessage,
};
use mitzo_claude_protocol::{CommandState, DecodeError, PermissionMode};
use serde_json::{Map, Value};

use crate::process::ProcessExit;

/// The adapter's number for a turn of this process, from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TurnId(pub u64);

/// A control request id, either side's. The caller chooses the ids of its own
/// requests; Claude Code chooses the ids of its requests. Every `RequestId`
/// is 1 to 200 printable ASCII bytes, whichever side chose it: an id from
/// Claude Code that is not is a [`Violation::MalformedRequestId`], and never
/// becomes a `RequestId`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(String);

impl RequestId {
    /// A request id. It must be non-empty, at most 200 bytes, and printable
    /// ASCII, so that it is safe to log and to key records on. The error
    /// does not repeat the refused id, which may be long or unprintable.
    pub fn new(id: impl Into<String>) -> Result<Self, String> {
        let id = id.into();
        if id.is_empty() || id.len() > 200 || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!(
                "a request id must be 1 to 200 printable ASCII characters; this one is {} bytes",
                id.len()
            ));
        }
        Ok(Self(id))
    }

    /// The id as sent on the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a turn began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnOrigin {
    /// The caller submitted it.
    Submitted,
    /// Claude Code started it with no submit: its first message arrived while
    /// no turn was running (for example a steer that stayed queued past the
    /// end of its turn, or a background task finishing).
    Unrequested,
}

/// The kinds of request the caller sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostRequestKind {
    /// `initialize`.
    Initialize,
    /// `interrupt`.
    Interrupt,
    /// `set_permission_mode`.
    SetPermissionMode,
    /// Any other subtype the caller sent.
    Other,
}

/// Claude Code's answer to one of the caller's requests.
#[derive(Clone, Debug, PartialEq)]
pub enum HostAnswer {
    /// `initialize` succeeded. The process is ready for turns.
    Initialized(Box<InitializeResponse>),
    /// `interrupt` was acknowledged. That does not mean the turn has ended:
    /// the turn's own `result` says so, and can arrive after this.
    InterruptAcknowledged(InterruptReceipt),
    /// `set_permission_mode` succeeded.
    PermissionModeSet(SetPermissionModeAck),
    /// Any other request succeeded.
    Succeeded(ControlSuccess),
    /// The request was refused or failed.
    Refused(ControlError),
}

/// What became of a tool call, as far as the wire shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolOutcome {
    /// The tool's result is not an error.
    Succeeded,
    /// The result is an error, and nothing on the wire says the call was
    /// refused or interrupted. Claude Code refusing a call by its own rules
    /// (a permission mode, say) also looks like this; the turn's
    /// `permission_denials` lists those.
    Failed,
    /// The caller answered this call's permission or hook request with a
    /// deny, and the result is an error.
    RefusedByCaller(RefusalRoute),
    /// The call's permission request was withdrawn before the caller
    /// answered, so it was never permitted. Claude Code reports it as a user
    /// rejection.
    WithdrawnBeforeAnswer,
    /// The call may have run in part or in full. Claude Code ended it with an
    /// error after an interrupt, or said so in the result.
    Uncertain(UncertainCause),
}

/// Which of the caller's answers refused a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalRoute {
    /// A `can_use_tool` deny.
    Permission,
    /// A `hook_callback` deny.
    Hook,
}

/// Why a tool outcome is uncertain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UncertainCause {
    /// The caller interrupted the turn while the call had no result, and the
    /// result is an error.
    Interrupted,
    /// The result's text says the call may have run in part or in full.
    ResultSaysPartial,
}

/// How a turn ended, from its `result` and what the adapter saw during it.
/// Never read from the `subtype` alone: a failed model request ends with
/// subtype `success` and `is_error` true.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    /// `success` and not `is_error`.
    Completed,
    /// `success` with `is_error`: the model request failed. `error` is the
    /// `error` of the synthetic assistant message that came before, if any.
    ModelRequestFailed { error: Option<String> },
    /// `error_during_execution` after the caller interrupted this turn.
    Interrupted,
    /// A limit ended the turn: `error_max_turns`, `error_max_budget_usd` or
    /// `error_max_structured_output_retries`.
    LimitReached { subtype: String },
    /// Any other result with `is_error` (including `error_during_execution`
    /// with no interrupt from the caller).
    Failed { subtype: String },
    /// A subtype this version does not know, without `is_error`.
    Other { subtype: String },
}

/// A tool call still without a result when its turn ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTool {
    pub tool_use_id: String,
    pub name: String,
}

/// Something the adapter cannot reconcile with the protocol. After one, the
/// adapter writes nothing more to the process except closing its input; the
/// caller decides what to do with the process.
#[derive(Clone, Debug, PartialEq)]
pub enum Violation {
    /// A line of standard output did not decode.
    Undecodable(DecodeError),
    /// A line of standard output was longer than the adapter's limit; it was
    /// discarded, and so is the rest of the output.
    LineTooLong { limit: usize },
    /// A line of standard output was not UTF-8.
    NotUtf8,
    /// A control response for no request the caller has in flight.
    UnmatchedResponse { request_id: RequestId },
    /// A control request reusing the id of one still pending.
    DuplicateRequest { request_id: RequestId },
    /// A `request_id` from Claude Code that is not a valid [`RequestId`],
    /// on a message of type `message`. The id itself is not kept.
    MalformedRequestId {
        message: &'static str,
        detail: String,
    },
    /// A success answer whose payload is not that request's shape.
    MalformedAnswer {
        request_id: RequestId,
        detail: String,
    },
    /// More pending requests or open tool calls than the adapter's limits.
    TooMany { what: &'static str, limit: usize },
    /// Reading standard output failed.
    ReadFailed(String),
    /// A write to standard input did not finish within the write deadline,
    /// or failed; whether its bytes reached the process is unknown.
    WriteUncertain(String),
}

impl From<mitzo_harness::driver::Violation<DecodeError>> for Violation {
    /// A violation the stdio driver met, as this adapter reports it.
    fn from(v: mitzo_harness::driver::Violation<DecodeError>) -> Self {
        use mitzo_harness::driver::Violation as V;
        match v {
            V::Undecodable(e) => Violation::Undecodable(e),
            V::LineTooLong { limit } => Violation::LineTooLong { limit },
            V::NotUtf8 => Violation::NotUtf8,
            V::ReadFailed(e) => Violation::ReadFailed(e),
            V::WriteUncertain(e) => Violation::WriteUncertain(e),
        }
    }
}

/// One fact about the process, in the order the adapter saw it.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `initialize` succeeded: the process is ready for turns.
    Ready {
        request_id: RequestId,
        info: Box<InitializeResponse>,
    },
    /// A turn began.
    TurnStarted { turn: TurnId, origin: TurnOrigin },
    /// `system/init`, which Claude Code sends at the start of every turn.
    SessionInit { turn: TurnId, init: Box<SystemInit> },
    /// `system/api_retry`: a model request failed and will be retried.
    ApiRetry { turn: TurnId, retry: ApiRetry },
    /// `system/compact_boundary`: Claude Code compacted the conversation's
    /// context. `turn` is the running turn, if any; a compaction never
    /// starts a turn. Display-only: the session goes on.
    Compacted {
        turn: Option<TurnId>,
        boundary: Box<CompactBoundary>,
    },
    /// An `assistant` message. `error` is set on a failed model request.
    Assistant {
        turn: TurnId,
        message: Box<AssistantMessage>,
    },
    /// The model asked for a tool call (a `tool_use` block).
    ToolRequested {
        turn: TurnId,
        tool_use_id: String,
        name: String,
        input: Value,
        parent_tool_use_id: Option<String>,
    },
    /// A tool call's result arrived.
    ToolFinished {
        turn: TurnId,
        tool_use_id: String,
        outcome: ToolOutcome,
        result: Box<ToolResultBlock>,
    },
    /// A `user` message Claude Code recorded (tool results, interruption
    /// notes). Tool results in it are also reported as [`Event::ToolFinished`].
    UserRecorded {
        turn: TurnId,
        message: Box<UserMessage>,
    },
    /// `stream_event`, with `--include-partial-messages`.
    Stream {
        turn: Option<TurnId>,
        event: Box<StreamEvent>,
    },
    /// Claude Code asks whether a tool call may run. Answer with
    /// [`crate::Adapter::answer_permission`].
    PermissionRequested {
        request_id: RequestId,
        request: Box<CanUseTool>,
    },
    /// Claude Code runs a hook the caller registered. Answer with
    /// [`crate::Adapter::answer_hook`].
    HookRequested {
        request_id: RequestId,
        request: Box<HookCallback>,
    },
    /// Claude Code sent a control request of a subtype the adapter does not
    /// type. Answer with [`crate::Adapter::answer_other`].
    OtherRequest { request_id: RequestId, body: Value },
    /// Claude Code withdrew one of its requests. `answered` is whether the
    /// caller's answer had already been written.
    RequestWithdrawn {
        request_id: RequestId,
        answered: bool,
        known: bool,
    },
    /// Claude Code answered one of the caller's requests. `withdrawn` is true
    /// when the caller had withdrawn it: Claude Code 2.1.322 still applies a
    /// withdrawn `set_permission_mode`.
    Answered {
        request_id: RequestId,
        kind: HostRequestKind,
        answer: HostAnswer,
        withdrawn: bool,
    },
    /// `command_lifecycle`: what has become of an input the caller wrote
    /// with a `uuid` ([`UserContent::uuid`]). An input with no `uuid` is not
    /// reported. `command_uuid` is that `uuid`. `turn` is the turn running
    /// when Claude Code reported it, if any: a steer that stayed queued past
    /// the end of its turn is reported `started` with no turn running, and
    /// the turn Claude Code then runs for it is [`TurnOrigin::Unrequested`]
    /// (its result names the steer as `user_message_uuid`). Reported in
    /// stream order with the turn's other events.
    InputState {
        turn: Option<TurnId>,
        command_uuid: String,
        state: CommandState,
    },
    /// Claude Code reported its permission mode (`system/status`).
    PermissionModeReported { mode: PermissionMode },
    /// Any other `system` message.
    Notice {
        turn: Option<TurnId>,
        message: Map<String, Value>,
    },
    /// A message of a `type` the codec does not know, kept whole.
    Unknown {
        turn: Option<TurnId>,
        message: Map<String, Value>,
    },
    /// A turn ended with its `result`. The process stays up: Claude Code
    /// 2.1.322 takes the next prompt even after an interrupt.
    TurnEnded {
        turn: TurnId,
        outcome: TurnOutcome,
        /// Tool calls with no result, whose effect is unknown.
        open_tools: Vec<OpenTool>,
        result: Box<ResultMessage>,
    },
    /// The adapter met a protocol violation (see [`Violation`]).
    ProtocolViolation(Violation),
    /// Standard output reached end of file.
    OutputClosed,
    /// The process exited by itself (before any [`crate::Adapter::stop`]).
    Exited(ProcessExit),
}

/// Message content for a prompt or a steer.
#[derive(Clone, Debug, PartialEq)]
pub struct UserContent {
    /// The content.
    pub content: MessageContent,
    /// An id for the message, echoed by Claude Code (on the result as
    /// `user_message_uuid`, and in an interrupt's `still_queued`). Optional.
    pub uuid: Option<String>,
}

impl UserContent {
    /// Plain text with no id.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: MessageContent::Text(text.into()),
            uuid: None,
        }
    }
}
