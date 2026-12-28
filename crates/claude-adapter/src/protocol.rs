//! The adapter's protocol state, without any I/O.
//!
//! [`Protocol`] turns the caller's [`Command`]s into the messages to write,
//! and the messages Claude Code writes into [`Event`]s. It keeps only what it
//! needs to report facts honestly: which requests are pending on each side,
//! which turn is running, and what happened to each tool call of that turn.
//! It decides nothing: whether a turn may start, or what an outcome means for
//! the session, is the caller's business.
//!
//! A command takes two steps. [`Protocol::prepare`] checks it against the
//! current state and returns the message, changing nothing. Once the message
//! is written, [`Protocol::commit`] records it. A command whose write failed
//! is not committed. [`crate::Adapter`] does both; tests and replays drive
//! this type directly.

use std::collections::{BTreeMap, VecDeque};

use mitzo_claude_protocol::content::{ContentBlock, MessageContent, ToolResultBlock};
use mitzo_claude_protocol::control::{
    ControlCancelRequest, ControlRequest, ControlRequestBody, ControlResponse, ControlResponseBody,
    HookOutput, HookPermissionDecision, HookSpecificOutput, Initialize, InitializeResponse,
    Interrupt, InterruptReceipt, KeepAlive, PermissionResult, SetPermissionMode,
    SetPermissionModeAck,
};
use mitzo_claude_protocol::input::UserInput;
use mitzo_claude_protocol::output::{ResultMessage, SystemMessage, UserBody, UserRole};
use mitzo_claude_protocol::{
    DecodeError, Extra, InputMessage, OutputMessage, PermissionMode, ResultSubtype,
};
use mitzo_harness::driver::{self, SendFault};
use serde_json::{Map, Value};

use crate::events::{
    Event, HostAnswer, HostRequestKind, OpenTool, RefusalRoute, RequestId, ToolOutcome, TurnId,
    TurnOrigin, TurnOutcome, UncertainCause, UserContent, Violation,
};
use crate::process::ProcessExit;
use crate::wire::ClaudeCodec;

/// The text Claude Code 2.1.322 puts in the result of a call that was
/// stopped while running.
const PARTIAL_MARKER: &str = "may have run in part or in full";

/// Bounds on what the protocol state holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Requests pending on each side, and Claude Code's answered request ids
    /// remembered to report a late withdrawal.
    pub max_pending: usize,
    /// Tool calls tracked in one turn.
    pub max_tools: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_pending: 256,
            max_tools: 4096,
        }
    }
}

/// What the caller asks the adapter to write.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Send `initialize`. Once, first.
    Initialize { id: RequestId, body: Initialize },
    /// Start a turn with a prompt. Only while no turn is running.
    Submit(UserContent),
    /// Deliver a message into the running turn.
    Steer(UserContent),
    /// Send any other control request (`interrupt`, `set_permission_mode`,
    /// or a subtype the codec does not type).
    Request {
        id: RequestId,
        body: ControlRequestBody,
    },
    /// Withdraw one of the caller's own requests.
    Withdraw { id: RequestId },
    /// Answer a `can_use_tool`.
    AnswerPermission {
        id: RequestId,
        result: PermissionResult,
    },
    /// Answer a `hook_callback`.
    AnswerHook { id: RequestId, output: HookOutput },
    /// Answer a request of another subtype: a payload, or an error message.
    AnswerOther {
        id: RequestId,
        result: Result<Option<Map<String, Value>>, String>,
    },
    /// Send a `keep_alive`.
    KeepAlive,
}

impl Command {
    /// An `interrupt` request.
    pub fn interrupt(id: RequestId) -> Self {
        Self::Request {
            id,
            body: ControlRequestBody::Interrupt(Interrupt::default()),
        }
    }

    /// A `set_permission_mode` request.
    pub fn set_permission_mode(id: RequestId, mode: PermissionMode) -> Self {
        Self::Request {
            id,
            body: ControlRequestBody::SetPermissionMode(SetPermissionMode {
                mode,
                extra: Extra::new(),
            }),
        }
    }
}

/// Why a command was not written.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandError {
    /// `initialize` has not succeeded yet.
    NotReady,
    /// `initialize` was already sent.
    AlreadyInitialized,
    /// A turn is running; a new prompt would be a steer.
    TurnRunning(TurnId),
    /// No turn is running; there is nothing to steer.
    NoTurnRunning,
    /// The caller already has a request in flight with this id.
    DuplicateRequestId(RequestId),
    /// No pending request has this id.
    UnknownRequest(RequestId),
    /// The caller already answered this request.
    AlreadyAnswered(RequestId),
    /// The request is of another kind than the answer.
    WrongKind {
        id: RequestId,
        expected: &'static str,
    },
    /// Claude Code withdrew this request; an answer would be unexpected.
    Withdrawn(RequestId),
    /// The request cannot be sent by the caller (for example `can_use_tool`,
    /// which only Claude Code sends, or `initialize` outside
    /// [`Command::Initialize`]).
    NotACallerRequest(String),
    /// More requests pending than the limit.
    TooManyPending { limit: usize },
    /// The process's input is closed.
    InputClosed,
    /// The process was stopped.
    Stopped,
    /// A protocol violation happened; nothing more is written.
    Violated(Violation),
    /// The message could not be made into a safe line. A bug: nothing was
    /// written.
    Unencodable(String),
    /// The write failed; the line may have been partly written.
    WriteFailed(String),
    /// The write did not finish within the deadline; whether it reached the
    /// process is unknown. This is also a [`Violation::WriteUncertain`].
    WriteUncertain(String),
    /// An earlier write that timed out is still in progress. This command
    /// was not written, and never will be.
    WriterBusy,
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for CommandError {}

/// The caller's request still waiting for its answer.
#[derive(Clone, Debug)]
struct HostPending {
    kind: HostRequestKind,
    withdrawn: bool,
}

/// What one of Claude Code's requests is about.
#[derive(Clone, Debug)]
enum ClaudeKind {
    Permission { tool_use_id: String },
    Hook { tool_use_id: Option<String> },
    Other,
}

/// What the caller decided about one tool call's permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Permission {
    NotAsked,
    Asked,
    Allowed,
    Denied,
    Withdrawn,
}

#[derive(Clone, Debug)]
struct Tool {
    name: String,
    permission: Permission,
    hook_denied: bool,
}

#[derive(Clone, Debug)]
struct Turn {
    id: TurnId,
    /// The caller interrupted this turn.
    interrupted: bool,
    /// The `error` of an assistant message in this turn (a failed model
    /// request).
    model_error: Option<String>,
    /// Tool calls without a result, by `tool_use_id`, in order of arrival.
    open: Vec<String>,
}

/// The protocol state of one Claude Code process.
#[derive(Debug)]
pub struct Protocol {
    limits: Limits,
    init: Option<RequestId>,
    ready: bool,
    next_turn: u64,
    turn: Option<Turn>,
    /// Tool calls seen and not yet resolved, with the caller's decisions.
    tools: BTreeMap<String, Tool>,
    host: BTreeMap<RequestId, HostPending>,
    /// Host requests in the order sent, to evict the oldest withdrawn one.
    host_order: VecDeque<RequestId>,
    claude: BTreeMap<RequestId, ClaudeKind>,
    /// Claude Code's requests the caller answered, most recent last.
    answered: VecDeque<RequestId>,
    /// Claude Code's requests it withdrew before an answer, most recent last.
    withdrawn: VecDeque<RequestId>,
    violation: Option<Violation>,
    input_closed: bool,
    output_closed: bool,
    exit: Option<ProcessExit>,
    stopped: bool,
}

/// A snapshot of the protocol state.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// `initialize` succeeded.
    pub ready: bool,
    /// The running turn.
    pub turn: Option<TurnId>,
    /// Claude Code's requests waiting for the caller's answer.
    pub awaiting_caller: Vec<RequestId>,
    /// The caller's requests waiting for Claude Code's answer.
    pub awaiting_claude: Vec<RequestId>,
    /// The first protocol violation, if any.
    pub violation: Option<Violation>,
    pub input_closed: bool,
    pub output_closed: bool,
    /// The process's exit, once known.
    pub exit: Option<ProcessExit>,
    pub stopped: bool,
}

/// Where the process is, from the facts in a [`Status`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lifecycle {
    /// Started; `initialize` has not succeeded.
    Starting,
    /// Ready for a turn.
    Ready,
    /// A turn is running.
    TurnRunning(TurnId),
    /// A protocol violation happened. The process may still be running.
    Violated,
    /// The process exited by itself.
    Exited(ProcessExit),
    /// The caller stopped the process.
    Stopped,
}

impl Status {
    /// The lifecycle these facts amount to. Later stages win: a stopped
    /// process is `Stopped` whatever else is true.
    pub fn lifecycle(&self) -> Lifecycle {
        if self.stopped {
            Lifecycle::Stopped
        } else if let Some(x) = self.exit {
            Lifecycle::Exited(x)
        } else if self.violation.is_some() {
            Lifecycle::Violated
        } else if let Some(t) = self.turn {
            Lifecycle::TurnRunning(t)
        } else if self.ready {
            Lifecycle::Ready
        } else {
            Lifecycle::Starting
        }
    }
}

impl Default for Protocol {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Protocol {
    /// A fresh process's state.
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            init: None,
            ready: false,
            next_turn: 1,
            turn: None,
            tools: BTreeMap::new(),
            host: BTreeMap::new(),
            host_order: VecDeque::new(),
            claude: BTreeMap::new(),
            answered: VecDeque::new(),
            withdrawn: VecDeque::new(),
            violation: None,
            input_closed: false,
            output_closed: false,
            exit: None,
            stopped: false,
        }
    }

    /// The current facts.
    pub fn status(&self) -> Status {
        Status {
            ready: self.ready,
            turn: self.turn.as_ref().map(|t| t.id),
            awaiting_caller: self.claude.keys().cloned().collect(),
            awaiting_claude: self
                .host
                .iter()
                .filter(|(_, p)| !p.withdrawn)
                .map(|(id, _)| id.clone())
                .collect(),
            violation: self.violation.clone(),
            input_closed: self.input_closed,
            output_closed: self.output_closed,
            exit: self.exit,
            stopped: self.stopped,
        }
    }

    // ------------------------------------------------------------ commands

    /// Checks `cmd` against the current state and returns the message to
    /// write. Changes nothing.
    pub fn prepare(&self, cmd: &Command) -> Result<InputMessage, CommandError> {
        if self.stopped {
            return Err(CommandError::Stopped);
        }
        if let Some(v) = &self.violation {
            return Err(CommandError::Violated(v.clone()));
        }
        if self.input_closed {
            return Err(CommandError::InputClosed);
        }
        match cmd {
            Command::Initialize { id, body } => {
                if self.init.is_some() {
                    return Err(CommandError::AlreadyInitialized);
                }
                self.check_new_host_id(id)?;
                Ok(InputMessage::control(
                    id.as_str(),
                    ControlRequestBody::Initialize(body.clone()),
                ))
            }
            Command::Submit(c) => {
                if !self.ready {
                    return Err(CommandError::NotReady);
                }
                if let Some(t) = &self.turn {
                    return Err(CommandError::TurnRunning(t.id));
                }
                Ok(user_message(c))
            }
            Command::Steer(c) => {
                if self.turn.is_none() {
                    return Err(CommandError::NoTurnRunning);
                }
                Ok(user_message(c))
            }
            Command::Request { id, body } => {
                if !self.ready {
                    return Err(CommandError::NotReady);
                }
                host_kind(body)?;
                self.check_new_host_id(id)?;
                Ok(InputMessage::control(id.as_str(), body.clone()))
            }
            Command::Withdraw { id } => match self.host.get(id) {
                Some(p) if !p.withdrawn => {
                    Ok(InputMessage::ControlCancelRequest(ControlCancelRequest {
                        request_id: id.as_str().to_string(),
                        extra: Extra::new(),
                    }))
                }
                Some(_) => Err(CommandError::Withdrawn(id.clone())),
                None => Err(CommandError::UnknownRequest(id.clone())),
            },
            Command::AnswerPermission { id, result } => {
                self.check_answer(id, "can_use_tool", |k| {
                    matches!(k, ClaudeKind::Permission { .. })
                })?;
                Ok(InputMessage::ControlResponse(ControlResponse::permission(
                    id.as_str(),
                    result,
                )))
            }
            Command::AnswerHook { id, output } => {
                self.check_answer(id, "hook_callback", |k| {
                    matches!(k, ClaudeKind::Hook { .. })
                })?;
                Ok(InputMessage::ControlResponse(ControlResponse::hook(
                    id.as_str(),
                    output,
                )))
            }
            Command::AnswerOther { id, result } => {
                self.check_answer(id, "another subtype", |k| matches!(k, ClaudeKind::Other))?;
                Ok(InputMessage::ControlResponse(match result {
                    Ok(payload) => ControlResponse::success(id.as_str(), payload.clone()),
                    Err(e) => ControlResponse::error(id.as_str(), e.clone()),
                }))
            }
            Command::KeepAlive => Ok(InputMessage::KeepAlive(KeepAlive::default())),
        }
    }

    fn check_new_host_id(&self, id: &RequestId) -> Result<(), CommandError> {
        if self.host.contains_key(id) {
            return Err(CommandError::DuplicateRequestId(id.clone()));
        }
        let live = self.host.values().filter(|p| !p.withdrawn).count();
        if live >= self.limits.max_pending {
            return Err(CommandError::TooManyPending {
                limit: self.limits.max_pending,
            });
        }
        Ok(())
    }

    fn check_answer(
        &self,
        id: &RequestId,
        expected: &'static str,
        is: impl Fn(&ClaudeKind) -> bool,
    ) -> Result<(), CommandError> {
        match self.claude.get(id) {
            Some(k) if is(k) => Ok(()),
            Some(_) => Err(CommandError::WrongKind {
                id: id.clone(),
                expected,
            }),
            None if self.answered.contains(id) => Err(CommandError::AlreadyAnswered(id.clone())),
            None if self.withdrawn.contains(id) => Err(CommandError::Withdrawn(id.clone())),
            None => Err(CommandError::UnknownRequest(id.clone())),
        }
    }

    /// Records a command whose message was written. Call only after
    /// [`Protocol::prepare`] accepted it and the write succeeded. Returns the
    /// turn a submit started, or the turn a steer went into.
    pub fn commit(&mut self, cmd: Command, events: &mut VecDeque<Event>) -> Option<TurnId> {
        match cmd {
            Command::Initialize { id, .. } => {
                self.init = Some(id.clone());
                self.add_host(id, HostRequestKind::Initialize);
                None
            }
            Command::Submit(_) => Some(self.start_turn(TurnOrigin::Submitted, events)),
            Command::Steer(_) => self.turn.as_ref().map(|t| t.id),
            Command::Request { id, body } => {
                // prepare() accepted it, so the kind is known.
                let kind = host_kind(&body).unwrap_or(HostRequestKind::Other);
                if kind == HostRequestKind::Interrupt
                    && let Some(t) = &mut self.turn
                {
                    t.interrupted = true;
                }
                self.add_host(id, kind);
                None
            }
            Command::Withdraw { id } => {
                if let Some(p) = self.host.get_mut(&id) {
                    p.withdrawn = true;
                }
                None
            }
            Command::AnswerPermission { id, result } => {
                if let Some(ClaudeKind::Permission { tool_use_id }) = self.answer(&id)
                    && let Some(t) = self.tools.get_mut(&tool_use_id)
                {
                    t.permission = match result {
                        PermissionResult::Allow(_) => Permission::Allowed,
                        PermissionResult::Deny(_) => Permission::Denied,
                    };
                }
                None
            }
            Command::AnswerHook { id, output } => {
                if let Some(ClaudeKind::Hook {
                    tool_use_id: Some(tool_use_id),
                }) = self.answer(&id)
                    && hook_denies(&output)
                    && let Some(t) = self.tools.get_mut(&tool_use_id)
                {
                    t.hook_denied = true;
                }
                None
            }
            Command::AnswerOther { id, .. } => {
                self.answer(&id);
                None
            }
            Command::KeepAlive => None,
        }
    }

    fn add_host(&mut self, id: RequestId, kind: HostRequestKind) {
        // Withdrawn requests may never be answered; keep at most the limit of
        // them, dropping the oldest.
        let withdrawn = self.host.values().filter(|p| p.withdrawn).count();
        if withdrawn >= self.limits.max_pending
            && let Some(pos) = self
                .host_order
                .iter()
                .position(|i| self.host.get(i).is_some_and(|p| p.withdrawn))
            && let Some(old) = self.host_order.remove(pos)
        {
            self.host.remove(&old);
        }
        self.host_order.push_back(id.clone());
        self.host.insert(
            id,
            HostPending {
                kind,
                withdrawn: false,
            },
        );
    }

    fn answer(&mut self, id: &RequestId) -> Option<ClaudeKind> {
        let kind = self.claude.remove(id)?;
        remember(&mut self.answered, id.clone(), self.limits.max_pending);
        Some(kind)
    }

    fn start_turn(&mut self, origin: TurnOrigin, events: &mut VecDeque<Event>) -> TurnId {
        let id = TurnId(self.next_turn);
        self.next_turn += 1;
        self.turn = Some(Turn {
            id,
            interrupted: false,
            model_error: None,
            open: Vec::new(),
        });
        events.push_back(Event::TurnStarted { turn: id, origin });
        id
    }

    /// The running turn, starting an unrequested one if none is running.
    fn current_turn(&mut self, events: &mut VecDeque<Event>) -> TurnId {
        match &self.turn {
            Some(t) => t.id,
            None => self.start_turn(TurnOrigin::Unrequested, events),
        }
    }

    // ------------------------------------------------------------- facts

    /// Records a protocol violation. The first one is kept; each is reported.
    pub fn violate(&mut self, v: Violation, events: &mut VecDeque<Event>) {
        if self.violation.is_none() {
            self.violation = Some(v.clone());
        }
        events.push_back(Event::ProtocolViolation(v));
    }

    /// A `request_id` from Claude Code as a [`RequestId`]. None, with a
    /// violation recorded, if it breaks the id rules.
    fn wire_id(
        &mut self,
        id: String,
        message: &'static str,
        events: &mut VecDeque<Event>,
    ) -> Option<RequestId> {
        match RequestId::new(id) {
            Ok(id) => Some(id),
            Err(detail) => {
                self.violate(Violation::MalformedRequestId { message, detail }, events);
                None
            }
        }
    }

    /// Records that the caller closed the process's input.
    pub fn input_closed(&mut self) {
        self.input_closed = true;
    }

    /// Records that standard output reached end of file.
    pub fn output_closed(&mut self, events: &mut VecDeque<Event>) {
        if !self.output_closed {
            self.output_closed = true;
            events.push_back(Event::OutputClosed);
        }
    }

    /// Records the process's own exit.
    pub fn exited(&mut self, exit: ProcessExit, events: &mut VecDeque<Event>) {
        if self.exit.is_none() && !self.stopped {
            self.exit = Some(exit);
            events.push_back(Event::Exited(exit));
        }
    }

    /// Records that the caller stopped the process.
    pub fn stopped(&mut self, exit: Option<ProcessExit>) {
        self.stopped = true;
        self.input_closed = true;
        if self.exit.is_none() {
            self.exit = exit;
        }
    }

    /// Records one message from Claude Code's standard output.
    pub fn on_output(&mut self, msg: OutputMessage, events: &mut VecDeque<Event>) {
        match msg {
            OutputMessage::System(SystemMessage::Init(init)) => {
                let turn = self.current_turn(events);
                events.push_back(Event::SessionInit { turn, init });
            }
            OutputMessage::System(SystemMessage::ApiRetry(retry)) => {
                let turn = self.current_turn(events);
                events.push_back(Event::ApiRetry { turn, retry });
            }
            OutputMessage::System(SystemMessage::CompactBoundary(boundary)) => {
                events.push_back(Event::Compacted {
                    turn: self.turn.as_ref().map(|t| t.id),
                    boundary: Box::new(boundary),
                });
            }
            OutputMessage::System(SystemMessage::Unknown(map)) => {
                let mode = match (map.get("subtype"), map.get("permissionMode")) {
                    (Some(Value::String(s)), Some(Value::String(m))) if s == "status" => {
                        Some(PermissionMode::from(m.as_str()))
                    }
                    _ => None,
                };
                match mode {
                    Some(mode) => events.push_back(Event::PermissionModeReported { mode }),
                    None => events.push_back(Event::Notice {
                        turn: self.turn.as_ref().map(|t| t.id),
                        message: map,
                    }),
                }
            }
            OutputMessage::Assistant(a) => {
                let turn = self.current_turn(events);
                if let (Some(err), Some(t)) = (&a.error, &mut self.turn) {
                    t.model_error = Some(err.clone());
                }
                let calls: Vec<_> = a
                    .message
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolUse(u) => Some(u.clone()),
                        _ => None,
                    })
                    .collect();
                let parent = a.parent_tool_use_id.clone();
                events.push_back(Event::Assistant {
                    turn,
                    message: Box::new(a),
                });
                for u in calls {
                    if self.tools.contains_key(&u.id) {
                        continue;
                    }
                    if !self.track_tool(&u.id, &u.name, events) {
                        return;
                    }
                    events.push_back(Event::ToolRequested {
                        turn,
                        tool_use_id: u.id,
                        name: u.name,
                        input: u.input,
                        parent_tool_use_id: parent.clone(),
                    });
                }
            }
            OutputMessage::User(u) => {
                let turn = self.current_turn(events);
                let results: Vec<ToolResultBlock> = u
                    .message
                    .content
                    .blocks()
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult(r) => Some(r.clone()),
                        _ => None,
                    })
                    .collect();
                events.push_back(Event::UserRecorded {
                    turn,
                    message: Box::new(u),
                });
                for r in results {
                    let outcome = self.resolve_tool(&r);
                    events.push_back(Event::ToolFinished {
                        turn,
                        tool_use_id: r.tool_use_id.clone(),
                        outcome,
                        result: Box::new(r),
                    });
                }
            }
            OutputMessage::Result(r) => {
                let turn = self.current_turn(events);
                self.end_turn(turn, Box::new(r), events);
            }
            OutputMessage::StreamEvent(e) => {
                let turn = self.current_turn(events);
                events.push_back(Event::Stream {
                    turn: Some(turn),
                    event: Box::new(e),
                });
            }
            OutputMessage::ControlRequest(r) => self.on_claude_request(r, events),
            OutputMessage::ControlResponse(r) => self.on_answer(r, events),
            OutputMessage::ControlCancelRequest(c) => {
                let Some(id) = self.wire_id(c.request_id, "control_cancel_request", events) else {
                    return;
                };
                let (answered, known) = match self.claude.remove(&id) {
                    Some(kind) => {
                        if let ClaudeKind::Permission { tool_use_id } = kind
                            && let Some(t) = self.tools.get_mut(&tool_use_id)
                            && t.permission == Permission::Asked
                        {
                            t.permission = Permission::Withdrawn;
                        }
                        remember(&mut self.withdrawn, id.clone(), self.limits.max_pending);
                        (false, true)
                    }
                    None if self.answered.contains(&id) => (true, true),
                    None => (false, false),
                };
                events.push_back(Event::RequestWithdrawn {
                    request_id: id,
                    answered,
                    known,
                });
            }
            OutputMessage::KeepAlive(_) => {}
            // Never starts a turn: a steer's `started` can arrive between
            // turns, before the turn Claude Code runs for it.
            OutputMessage::CommandLifecycle(c) => events.push_back(Event::InputState {
                turn: self.turn.as_ref().map(|t| t.id),
                command_uuid: c.command_uuid,
                state: c.state,
            }),
            OutputMessage::Unknown(map) => events.push_back(Event::Unknown {
                turn: self.turn.as_ref().map(|t| t.id),
                message: map,
            }),
        }
    }

    /// Starts tracking a tool call. False, with a violation recorded, past
    /// the limit.
    fn track_tool(&mut self, id: &str, name: &str, events: &mut VecDeque<Event>) -> bool {
        if self.tools.contains_key(id) {
            return true;
        }
        if self.tools.len() >= self.limits.max_tools {
            self.violate(
                Violation::TooMany {
                    what: "tool calls",
                    limit: self.limits.max_tools,
                },
                events,
            );
            return false;
        }
        self.tools.insert(
            id.to_string(),
            Tool {
                name: name.to_string(),
                permission: Permission::NotAsked,
                hook_denied: false,
            },
        );
        if let Some(t) = &mut self.turn {
            t.open.push(id.to_string());
        }
        true
    }

    fn resolve_tool(&mut self, r: &ToolResultBlock) -> ToolOutcome {
        let tool = self.tools.remove(&r.tool_use_id);
        if let Some(t) = &mut self.turn {
            t.open.retain(|i| *i != r.tool_use_id);
        }
        if r.is_error != Some(true) {
            return ToolOutcome::Succeeded;
        }
        if r.content.as_ref().is_some_and(says_partial) {
            return ToolOutcome::Uncertain(UncertainCause::ResultSaysPartial);
        }
        let interrupted = self.turn.as_ref().is_some_and(|t| t.interrupted);
        match tool {
            Some(t) if t.permission == Permission::Denied => {
                ToolOutcome::RefusedByCaller(RefusalRoute::Permission)
            }
            Some(t) if t.hook_denied => ToolOutcome::RefusedByCaller(RefusalRoute::Hook),
            Some(t) if t.permission == Permission::Withdrawn => ToolOutcome::WithdrawnBeforeAnswer,
            _ if interrupted => ToolOutcome::Uncertain(UncertainCause::Interrupted),
            _ => ToolOutcome::Failed,
        }
    }

    fn end_turn(&mut self, turn: TurnId, r: Box<ResultMessage>, events: &mut VecDeque<Event>) {
        let t = self.turn.take();
        let (interrupted, model_error, open) = match t {
            Some(t) => (t.interrupted, t.model_error, t.open),
            None => (false, None, Vec::new()),
        };
        let open_tools = open
            .into_iter()
            .map(|id| {
                let name = self.tools.remove(&id).map(|t| t.name).unwrap_or_default();
                OpenTool {
                    tool_use_id: id,
                    name,
                }
            })
            .collect();
        let outcome = turn_outcome(&r, interrupted, model_error);
        events.push_back(Event::TurnEnded {
            turn,
            outcome,
            open_tools,
            result: r,
        });
    }

    fn on_claude_request(&mut self, r: ControlRequest, events: &mut VecDeque<Event>) {
        let Some(id) = self.wire_id(r.request_id, "control_request", events) else {
            return;
        };
        if self.claude.contains_key(&id) {
            self.violate(Violation::DuplicateRequest { request_id: id }, events);
            return;
        }
        if self.claude.len() >= self.limits.max_pending {
            self.violate(
                Violation::TooMany {
                    what: "requests from Claude Code",
                    limit: self.limits.max_pending,
                },
                events,
            );
            return;
        }
        match r.request {
            ControlRequestBody::CanUseTool(c) => {
                if !self.track_tool(&c.tool_use_id, &c.tool_name, events) {
                    return;
                }
                if let Some(t) = self.tools.get_mut(&c.tool_use_id) {
                    t.permission = Permission::Asked;
                }
                self.claude.insert(
                    id.clone(),
                    ClaudeKind::Permission {
                        tool_use_id: c.tool_use_id.clone(),
                    },
                );
                events.push_back(Event::PermissionRequested {
                    request_id: id,
                    request: Box::new(c),
                });
            }
            ControlRequestBody::HookCallback(h) => {
                self.claude.insert(
                    id.clone(),
                    ClaudeKind::Hook {
                        tool_use_id: h.tool_use_id.clone(),
                    },
                );
                events.push_back(Event::HookRequested {
                    request_id: id,
                    request: Box::new(h),
                });
            }
            other => {
                self.claude.insert(id.clone(), ClaudeKind::Other);
                events.push_back(Event::OtherRequest {
                    request_id: id,
                    body: other.to_value(),
                });
            }
        }
    }

    fn on_answer(&mut self, r: ControlResponse, events: &mut VecDeque<Event>) {
        let Some(id) = self.wire_id(
            r.response.request_id().to_string(),
            "control_response",
            events,
        ) else {
            return;
        };
        let Some(pending) = self.host.remove(&id) else {
            self.violate(Violation::UnmatchedResponse { request_id: id }, events);
            return;
        };
        self.host_order.retain(|i| *i != id);
        let ok = match r.response {
            ControlResponseBody::Error(e) => {
                events.push_back(Event::Answered {
                    request_id: id,
                    kind: pending.kind,
                    answer: HostAnswer::Refused(e),
                    withdrawn: pending.withdrawn,
                });
                return;
            }
            ControlResponseBody::Success(ok) => ok,
        };
        let answer = match pending.kind {
            HostRequestKind::Initialize => match ok.payload::<InitializeResponse>() {
                Ok(info) => {
                    self.ready = true;
                    events.push_back(Event::Ready {
                        request_id: id,
                        info: Box::new(info),
                    });
                    return;
                }
                Err(e) => Err(e),
            },
            HostRequestKind::Interrupt => ok
                .payload::<InterruptReceipt>()
                .map(HostAnswer::InterruptAcknowledged),
            HostRequestKind::SetPermissionMode => ok
                .payload::<SetPermissionModeAck>()
                .map(HostAnswer::PermissionModeSet),
            HostRequestKind::Other => Ok(HostAnswer::Succeeded(ok)),
        };
        match answer {
            Ok(answer) => events.push_back(Event::Answered {
                request_id: id,
                kind: pending.kind,
                answer,
                withdrawn: pending.withdrawn,
            }),
            Err(e) => self.violate(
                Violation::MalformedAnswer {
                    request_id: id,
                    detail: e.to_string(),
                },
                events,
            ),
        }
    }
}

/// The Claude protocol state as the shared stdio driver drives it. Each
/// method is the inherent one of the same name; a driver's violation is
/// recorded as this crate's [`Violation`].
impl driver::Protocol for Protocol {
    type Codec = ClaudeCodec;
    type Command = Command;
    type Event = Event;
    type Receipt = Option<TurnId>;
    type Error = CommandError;

    fn prepare(&self, cmd: &Command) -> Result<InputMessage, CommandError> {
        Protocol::prepare(self, cmd)
    }

    fn commit(&mut self, cmd: Command, events: &mut VecDeque<Event>) -> Option<TurnId> {
        Protocol::commit(self, cmd, events)
    }

    fn on_output(&mut self, msg: OutputMessage, events: &mut VecDeque<Event>) {
        Protocol::on_output(self, msg, events);
    }

    fn on_violation(
        &mut self,
        violation: driver::Violation<DecodeError>,
        events: &mut VecDeque<Event>,
    ) {
        self.violate(violation.into(), events);
    }

    fn input_closed(&mut self) {
        Protocol::input_closed(self);
    }

    fn output_closed(&mut self, events: &mut VecDeque<Event>) {
        Protocol::output_closed(self, events);
    }

    fn exited(&mut self, exit: ProcessExit, events: &mut VecDeque<Event>) {
        Protocol::exited(self, exit, events);
    }

    fn stopped(&mut self, exit: Option<ProcessExit>) {
        Protocol::stopped(self, exit);
    }
}

impl From<SendFault> for CommandError {
    fn from(f: SendFault) -> Self {
        match f {
            SendFault::Unencodable(e) => CommandError::Unencodable(e),
            SendFault::WriteFailed(e) => CommandError::WriteFailed(e),
            SendFault::WriteUncertain(e) => CommandError::WriteUncertain(e),
            SendFault::WriterBusy => CommandError::WriterBusy,
        }
    }
}

/// The kind of a request the caller may send, or why it may not.
fn host_kind(body: &ControlRequestBody) -> Result<HostRequestKind, CommandError> {
    match body {
        ControlRequestBody::Interrupt(_) => Ok(HostRequestKind::Interrupt),
        ControlRequestBody::SetPermissionMode(_) => Ok(HostRequestKind::SetPermissionMode),
        ControlRequestBody::Unknown(_) => Ok(HostRequestKind::Other),
        ControlRequestBody::Initialize(_) => Err(CommandError::NotACallerRequest(
            "initialize is sent with Command::Initialize".into(),
        )),
        other => Err(CommandError::NotACallerRequest(format!(
            "{} is sent only by Claude Code",
            other.subtype().unwrap_or("?")
        ))),
    }
}

fn user_message(c: &UserContent) -> InputMessage {
    InputMessage::User(UserInput {
        message: UserBody {
            role: UserRole::User,
            content: c.content.clone(),
            extra: Extra::new(),
        },
        parent_tool_use_id: None,
        session_id: None,
        uuid: c.uuid.clone(),
        extra: Extra::new(),
    })
}

/// Appends `id`, keeping at most `limit` ids.
fn remember(ids: &mut VecDeque<RequestId>, id: RequestId, limit: usize) {
    if ids.len() >= limit {
        ids.pop_front();
    }
    ids.push_back(id);
}

/// Whether a hook answer denies its tool call.
fn hook_denies(o: &HookOutput) -> bool {
    matches!(
        &o.hook_specific_output,
        Some(HookSpecificOutput::PreToolUse(p))
            if p.permission_decision == Some(HookPermissionDecision::Deny)
    )
}

/// Whether a tool result's text says the call may have run in part or in full.
fn says_partial(c: &MessageContent) -> bool {
    match c {
        MessageContent::Text(s) => s.contains(PARTIAL_MARKER),
        MessageContent::Blocks(bs) => bs.iter().any(|b| match b {
            ContentBlock::Text(t) => t.text.contains(PARTIAL_MARKER),
            _ => false,
        }),
    }
}

fn turn_outcome(r: &ResultMessage, interrupted: bool, model_error: Option<String>) -> TurnOutcome {
    let subtype = r.subtype.as_str().to_string();
    match (&r.subtype, r.is_error) {
        (ResultSubtype::Success, false) => TurnOutcome::Completed,
        (ResultSubtype::Success, true) => TurnOutcome::ModelRequestFailed { error: model_error },
        (ResultSubtype::ErrorDuringExecution, _) if interrupted => TurnOutcome::Interrupted,
        (
            ResultSubtype::ErrorMaxTurns
            | ResultSubtype::ErrorMaxBudgetUsd
            | ResultSubtype::ErrorMaxStructuredOutputRetries,
            _,
        ) => TurnOutcome::LimitReached { subtype },
        (_, true) => TurnOutcome::Failed { subtype },
        (_, false) => TurnOutcome::Other { subtype },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_claude_protocol::decode_output;

    fn id(s: &str) -> RequestId {
        RequestId::new(s).unwrap()
    }

    fn feed(p: &mut Protocol, line: &str) -> Vec<Event> {
        let mut q = VecDeque::new();
        p.on_output(decode_output(line).unwrap(), &mut q);
        q.into()
    }

    fn run(p: &mut Protocol, cmd: Command) -> Vec<Event> {
        p.prepare(&cmd).unwrap();
        let mut q = VecDeque::new();
        p.commit(cmd, &mut q);
        q.into()
    }

    fn ready(limits: Limits) -> Protocol {
        let mut p = Protocol::new(limits);
        run(
            &mut p,
            Command::Initialize {
                id: id("init"),
                body: Initialize::default(),
            },
        );
        let ev = feed(
            &mut p,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{"commands":[]}}}"#,
        );
        assert!(matches!(ev[..], [Event::Ready { .. }]));
        p
    }

    fn violations(ev: &[Event]) -> Vec<&Violation> {
        ev.iter()
            .filter_map(|e| match e {
                Event::ProtocolViolation(v) => Some(v),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn request_ids_are_checked() {
        assert!(RequestId::new("").is_err());
        assert!(RequestId::new("has space").is_err());
        assert!(RequestId::new("x".repeat(201)).is_err());
        assert!(RequestId::new("ok-1").is_ok());
    }

    #[test]
    fn request_ids_from_claude_code_are_checked_like_the_callers() {
        let long = "x".repeat(201);
        for (line, message) in [
            (
                r#"{"type":"control_request","request_id":"has space","request":{"subtype":"mcp_message","server_name":"s","message":{}}}"#.to_string(),
                "control_request",
            ),
            (
                r#"{"type":"control_request","request_id":"bell\u0007","request":{"subtype":"mcp_message","server_name":"s","message":{}}}"#.to_string(),
                "control_request",
            ),
            (
                format!(r#"{{"type":"control_cancel_request","request_id":"{long}"}}"#),
                "control_cancel_request",
            ),
            (
                r#"{"type":"control_response","response":{"subtype":"success","request_id":""}}"#
                    .to_string(),
                "control_response",
            ),
        ] {
            let mut p = ready(Limits::default());
            let ev = feed(&mut p, &line);
            // Only the violation: no request, withdrawal or answer carries
            // the unchecked id, and the id is not echoed.
            assert_eq!(ev.len(), 1, "{line}: {ev:?}");
            let [Violation::MalformedRequestId { message: m, detail }] = violations(&ev)[..] else {
                panic!("{line}: {ev:?}")
            };
            assert_eq!(*m, message);
            assert!(!detail.contains("has space") && !detail.contains("xxx"));
            assert_eq!(p.status().lifecycle(), Lifecycle::Violated);
        }
    }

    #[test]
    fn an_unmatched_answer_is_a_violation_and_stops_commands() {
        let mut p = ready(Limits::default());
        let ev = feed(
            &mut p,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"nobody"}}"#,
        );
        assert!(matches!(
            violations(&ev)[..],
            [Violation::UnmatchedResponse { .. }]
        ));
        assert!(matches!(
            p.prepare(&Command::KeepAlive),
            Err(CommandError::Violated(_))
        ));
        assert_eq!(p.status().lifecycle(), Lifecycle::Violated);
    }

    #[test]
    fn a_malformed_answer_is_a_violation() {
        let mut p = ready(Limits::default());
        run(&mut p, Command::interrupt(id("i")));
        let ev = feed(
            &mut p,
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"i","response":{"still_queued":7}}}"#,
        );
        assert!(matches!(
            violations(&ev)[..],
            [Violation::MalformedAnswer { .. }]
        ));
    }

    #[test]
    fn a_duplicate_request_from_claude_is_a_violation() {
        let mut p = ready(Limits::default());
        let req = r#"{"type":"control_request","request_id":"r","request":{"subtype":"mcp_message","server_name":"s","message":{}}}"#;
        assert!(matches!(
            feed(&mut p, req)[..],
            [Event::OtherRequest { .. }]
        ));
        assert!(matches!(
            violations(&feed(&mut p, req))[..],
            [Violation::DuplicateRequest { .. }]
        ));
    }

    #[test]
    fn caller_request_ids_and_kinds_are_checked() {
        let mut p = ready(Limits::default());
        run(&mut p, Command::interrupt(id("a")));
        assert_eq!(
            p.prepare(&Command::interrupt(id("a"))),
            Err(CommandError::DuplicateRequestId(id("a")))
        );
        let refused = p.prepare(&Command::Request {
            id: id("b"),
            body: ControlRequestBody::Initialize(Initialize::default()),
        });
        assert!(matches!(refused, Err(CommandError::NotACallerRequest(_))));
        assert_eq!(
            p.prepare(&Command::Withdraw { id: id("zz") }),
            Err(CommandError::UnknownRequest(id("zz")))
        );
    }

    #[test]
    fn pending_requests_are_bounded() {
        let mut p = ready(Limits {
            max_pending: 2,
            max_tools: 8,
        });
        run(&mut p, Command::interrupt(id("a")));
        run(&mut p, Command::interrupt(id("b")));
        assert_eq!(
            p.prepare(&Command::interrupt(id("c"))),
            Err(CommandError::TooManyPending { limit: 2 })
        );
        // Withdrawn requests do not count against the limit, and the oldest
        // withdrawn one is forgotten once too many are kept.
        run(&mut p, Command::Withdraw { id: id("a") });
        run(&mut p, Command::Withdraw { id: id("b") });
        run(&mut p, Command::interrupt(id("c")));
        run(&mut p, Command::Withdraw { id: id("c") });
        run(&mut p, Command::interrupt(id("d")));
        assert!(p.host.len() <= 3, "{:?}", p.host.keys());
        assert!(!p.host.contains_key(&id("a")));
    }

    #[test]
    fn tool_calls_are_bounded() {
        let mut p = ready(Limits {
            max_pending: 8,
            max_tools: 1,
        });
        let msg = |tid: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"id":"m","model":"x","role":"assistant","stop_reason":null,"content":[{{"type":"tool_use","id":"{tid}","name":"Bash","input":{{}}}}]}},"parent_tool_use_id":null,"session_id":"s","uuid":"u"}}"#
            )
        };
        let ev = feed(&mut p, &msg("t1"));
        assert!(ev.iter().any(|e| matches!(e, Event::ToolRequested { .. })));
        let ev = feed(&mut p, &msg("t2"));
        assert!(matches!(
            violations(&ev)[..],
            [Violation::TooMany { limit: 1, .. }]
        ));
    }

    #[test]
    fn a_compaction_is_reported_in_its_turn_and_never_starts_one() {
        let boundary = r#"{"type":"system","subtype":"compact_boundary","session_id":"s","uuid":"c","compact_metadata":{"trigger":"auto","pre_tokens":9}}"#;
        let mut p = ready(Limits::default());
        // Between turns: reported with no turn, and no turn starts.
        let ev = feed(&mut p, boundary);
        let [
            Event::Compacted {
                turn: None,
                boundary: b,
            },
        ] = &ev[..]
        else {
            panic!("{ev:?}")
        };
        assert_eq!(
            b.compact_metadata
                .as_ref()
                .and_then(|m| m.trigger.as_deref()),
            Some("auto")
        );
        // Inside a turn: reported in it, and the session goes on.
        let ev = feed(
            &mut p,
            r#"{"type":"assistant","message":{"id":"m","model":"x","role":"assistant","stop_reason":null,"content":[{"type":"text","text":"hi"}]},"parent_tool_use_id":null,"session_id":"s","uuid":"u"}"#,
        );
        let Some(Event::TurnStarted { turn, .. }) = ev.first() else {
            panic!("{ev:?}")
        };
        let turn = *turn;
        let ev = feed(&mut p, boundary);
        assert!(
            matches!(ev[..], [Event::Compacted { turn: Some(t), .. }] if t == turn),
            "{ev:?}"
        );
        assert_eq!(p.status().lifecycle(), Lifecycle::TurnRunning(turn));
    }

    #[test]
    fn output_with_no_turn_starts_an_unrequested_turn() {
        let mut p = ready(Limits::default());
        let ev = feed(
            &mut p,
            r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":1,"duration_api_ms":1,"num_turns":1,"result":"x","stop_reason":null,"total_cost_usd":0,"usage":{},"permission_denials":[],"session_id":"s","uuid":"u"}"#,
        );
        assert!(matches!(
            ev[..],
            [
                Event::TurnStarted {
                    origin: TurnOrigin::Unrequested,
                    ..
                },
                Event::TurnEnded {
                    outcome: TurnOutcome::Completed,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn error_during_execution_without_an_interrupt_is_a_failure() {
        let r: ResultMessage = serde_json::from_value(serde_json::json!({
            "subtype": "error_during_execution", "is_error": true, "duration_ms": 1,
            "duration_api_ms": 1, "num_turns": 1, "errors": [], "stop_reason": null,
            "total_cost_usd": 0, "usage": {}, "permission_denials": [],
            "session_id": "s", "uuid": "u"}))
        .unwrap();
        assert_eq!(
            turn_outcome(&r, false, None),
            TurnOutcome::Failed {
                subtype: "error_during_execution".into()
            }
        );
        assert_eq!(turn_outcome(&r, true, None), TurnOutcome::Interrupted);
    }
}
