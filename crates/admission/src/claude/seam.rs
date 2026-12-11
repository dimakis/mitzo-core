//! The neutral harness seam over the Claude adapter (`mitzo-claude-adapter`).
//!
//! The seam maps the adapter's typed events onto [`mitzo_harness::Event`] and
//! the neutral [`Command`]s onto adapter commands. It decides nothing, with
//! one exception that is the protocol's, not policy: the in-band server's
//! own handshake (MCP `initialize`, `notifications/initialized` and
//! `tools/list`), which it answers from the launch plan's in-band tools.
//! Every `tools/call` is reported as [`Event::InBand`] and answered only by
//! the caller's command.
//!
//! | Claude Code says | The seam reports |
//! |---|---|
//! | `hook_callback` (PreToolUse) | `Gate { route: Hook, .. }`, keyed by the hook input's `tool_use_id` |
//! | `can_use_tool` | `Gate { route: Permission, .. }` |
//! | `mcp_message` `tools/call` | `InBand`, keyed by `_meta.claudecode/toolUseId` when present, else the control request's ID |
//! | a tool result | `ToolResult`; "may have run" results are `uncertain` |
//! | `control_cancel_request` | `Withdraw` |
//! | `command_lifecycle` | `Input`, by the input ID the seam gave the line's `uuid` |
//! | the answer to `initialize` | `Ready` |
//! | `system/init` | `TurnAnnounced` |
//! | `result` | `TurnResult`, for the prompt that started the turn |
//! | an interrupt's `still_queued` | `InterruptLeftQueued` |

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use mitzo_claude_adapter::{
    Adapter, CommandState, Config, Event as CEvent, HostAnswer, HostRequestKind,
    Process as CProcess, ProcessExit as CExit, RequestId, Stopped as CStopped, ToolOutcome,
    Transport as CTransport, UserContent,
};
use mitzo_claude_protocol::content::{ContentBlock, MessageContent, TextBlock};
use mitzo_claude_protocol::control::{
    Allow, Deny, HookOutput, HookPermissionDecision, Initialize, PermissionResult,
};
use mitzo_harness::{
    Announced, Command, Containment, Event, GateRoute, HarnessAdapter, InBandTool, InputId,
    InputPart, InputState, LaunchPlan, Limits, Process, ProcessExit, SavedState, SendError,
    Stopped, Transport,
};
use serde_json::{Map, Value, json};

use super::{HOOK_ID, SERVER, in_band_name};

/// How long a command waits for `initialize` to be answered.
const READY_WAIT: Duration = Duration::from_secs(60);

/// One open gate report: the control request to answer.
#[derive(Debug)]
struct OpenGate {
    request: RequestId,
}

/// One open in-band call.
#[derive(Debug)]
struct OpenCall {
    request: RequestId,
    rpc_id: Value,
}

/// Claude Code as a [`HarnessAdapter`].
#[derive(Debug)]
pub struct ClaudeSeam {
    adapter: Adapter,
    in_band: Vec<InBandTool>,
    ready: bool,
    init_failed: Option<String>,
    queue: VecDeque<Event>,
    gates: HashMap<(String, GateRoute), OpenGate>,
    calls: HashMap<String, OpenCall>,
    /// Control request ID to the tool call it reported, for withdrawals.
    by_request: HashMap<String, String>,
    uuid_of: HashMap<InputId, String>,
    input_of: HashMap<String, InputId>,
    /// The prompt whose turn is running.
    prompt: Option<InputId>,
    session: Option<String>,
    /// What `system/init` reported it loaded.
    announced: Option<Announced>,
}

impl ClaudeSeam {
    /// Start driving `transport` and send `initialize`: the PreToolUse hook
    /// for every tool and, when the plan has in-band tools, Mitzo's server.
    pub fn open(plan: &LaunchPlan, transport: Transport, limits: Limits) -> Self {
        let Transport {
            input,
            output,
            process,
        } = transport;
        let config = Config {
            max_line: limits.max_line,
            queue: limits.max_queued_events,
            write_timeout: limits.write_timeout,
            ..Config::default()
        };
        let adapter = Adapter::new(
            CTransport::new(input, output, Box::new(Shim(Some(process)))),
            config,
        );
        let mut seam = ClaudeSeam {
            adapter,
            in_band: plan.in_band.clone(),
            ready: false,
            init_failed: None,
            queue: VecDeque::new(),
            gates: HashMap::new(),
            calls: HashMap::new(),
            by_request: HashMap::new(),
            uuid_of: HashMap::new(),
            input_of: HashMap::new(),
            prompt: None,
            session: None,
            announced: None,
        };
        let mut extra = Map::new();
        extra.insert(
            "hooks".into(),
            json!({"PreToolUse": [{"matcher": null, "hookCallbackIds": [HOOK_ID]}]}),
        );
        if !seam.in_band.is_empty() {
            extra.insert("sdkMcpServers".into(), json!([SERVER]));
        }
        let id = RequestId::new("mitzo-initialize").expect("a valid request id");
        if let Err(e) = seam.adapter.initialize(id, Initialize { extra }) {
            seam.init_failed = Some(format!("initialize was not sent: {e}"));
        }
        seam
    }

    fn uuid_for(&mut self, input: &InputId) -> Result<String, SendError> {
        if self.uuid_of.contains_key(input) {
            return Err(SendError::Violated(format!(
                "input {input} was already sent"
            )));
        }
        let uuid = new_uuid().map_err(SendError::Violated)?;
        self.uuid_of.insert(input.clone(), uuid.clone());
        self.input_of.insert(uuid.clone(), input.clone());
        Ok(uuid)
    }

    /// Read events until `initialize` is answered, queueing the rest.
    fn wait_ready(&mut self) -> Result<(), SendError> {
        let end = Instant::now() + READY_WAIT;
        while !self.ready {
            if let Some(e) = &self.init_failed {
                return Err(SendError::Violated(e.clone()));
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SendError::NotReady);
            }
            match self
                .adapter
                .next_event(left.min(Duration::from_millis(200)))
            {
                Some(e) => self.absorb(e),
                None => continue,
            }
        }
        Ok(())
    }

    /// Turn one adapter event into neutral events on the queue.
    fn absorb(&mut self, e: CEvent) {
        match e {
            CEvent::Ready { .. } => {
                self.ready = true;
                self.queue.push_back(Event::Ready);
            }
            CEvent::Answered {
                kind: HostRequestKind::Initialize,
                answer: HostAnswer::Refused(err),
                ..
            } => {
                self.init_failed = Some(format!("initialize refused: {err:?}"));
                self.queue.push_back(Event::Invalid {
                    detail: format!("initialize refused: {err:?}"),
                });
            }
            CEvent::Answered {
                kind: HostRequestKind::Interrupt,
                answer: HostAnswer::InterruptAcknowledged(r),
                ..
            } => {
                let inputs = r
                    .still_queued
                    .unwrap_or_default()
                    .iter()
                    .map(|u| self.input_named(u))
                    .collect();
                self.queue.push_back(Event::InterruptLeftQueued { inputs });
            }
            CEvent::Answered { .. } => {}
            CEvent::SessionInit { init, .. } => {
                self.session = Some(init.session_id.clone());
                self.announced = Some(Announced {
                    tools: init.tools.clone(),
                    servers: init
                        .mcp_servers
                        .iter()
                        .map(|s| (s.name.clone(), s.status.clone()))
                        .collect(),
                    plugins: init.plugins.iter().map(Value::to_string).collect(),
                    commands: init
                        .slash_commands
                        .iter()
                        .chain(&init.skills)
                        .cloned()
                        .collect(),
                    credential_source: init.api_key_source.clone(),
                    permission_mode: serde_json::to_value(&init.permission_mode)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default(),
                });
                self.queue.push_back(Event::TurnAnnounced);
            }
            CEvent::HookRequested {
                request_id,
                request,
            } => {
                let tool_call = request
                    .input
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| request.tool_use_id.clone());
                let (Some(tool_call), Some(tool)) = (
                    tool_call,
                    request.input.get("tool_name").and_then(Value::as_str),
                ) else {
                    self.queue.push_back(Event::Invalid {
                        detail: format!("hook callback {request_id} names no tool call or tool"),
                    });
                    return;
                };
                let args = request
                    .input
                    .get("tool_input")
                    .cloned()
                    .unwrap_or(Value::Null);
                self.gate(
                    GateRoute::Hook,
                    request_id,
                    tool_call,
                    tool.to_string(),
                    args,
                );
            }
            CEvent::PermissionRequested {
                request_id,
                request,
            } => {
                let args = Value::Object(request.input.clone());
                self.gate(
                    GateRoute::Permission,
                    request_id,
                    request.tool_use_id.clone(),
                    request.tool_name.clone(),
                    args,
                );
            }
            CEvent::OtherRequest { request_id, body } => self.other(request_id, body),
            CEvent::RequestWithdrawn { request_id, .. } => {
                self.by_request.remove(request_id.as_str());
                let gate = self
                    .gates
                    .iter()
                    .find(|(_, g)| g.request == request_id)
                    .map(|(k, _)| k.clone());
                let call = self
                    .calls
                    .iter()
                    .find(|(_, c)| c.request == request_id)
                    .map(|(k, _)| k.clone());
                if let Some((tool_call, route)) = gate {
                    self.gates.remove(&(tool_call.clone(), route));
                    self.queue.push_back(Event::Withdraw { tool_call, route });
                } else if let Some(call) = call {
                    self.calls.remove(&call);
                    self.queue.push_back(Event::InBandCancelled { call });
                }
            }
            CEvent::ToolFinished {
                tool_use_id,
                outcome,
                result,
                ..
            } => {
                let uncertain = matches!(outcome, ToolOutcome::Uncertain(_));
                let content = match &result.content {
                    Some(MessageContent::Text(t)) => t.clone(),
                    Some(c) => serde_json::to_string(c).unwrap_or_default(),
                    None => String::new(),
                };
                self.queue.push_back(Event::ToolResult {
                    tool_call: tool_use_id,
                    is_error: result.is_error.unwrap_or(false),
                    uncertain,
                    content,
                });
            }
            CEvent::Assistant { message, .. } => {
                let text = serde_json::to_string(&message.message).unwrap_or_default();
                self.queue.push_back(Event::Content { text });
            }
            CEvent::InputState {
                command_uuid,
                state,
                ..
            } => {
                let known = match &state {
                    CommandState::Queued => Some(InputState::Queued),
                    CommandState::Started => Some(InputState::Started),
                    CommandState::Completed => Some(InputState::Completed),
                    CommandState::Cancelled => Some(InputState::Cancelled),
                    CommandState::Other(_) => None,
                };
                match (self.input_of.get(&command_uuid).cloned(), known) {
                    (Some(input), Some(state)) => {
                        // A steer that starts with no turn running starts a
                        // turn of its own, named by it.
                        if state == InputState::Started && self.prompt.is_none() {
                            self.prompt = Some(input.clone());
                        }
                        self.queue.push_back(Event::Input { input, state })
                    }
                    _ => self.queue.push_back(Event::Invalid {
                        detail: format!(
                            "command_lifecycle for an input not sent here, or an unknown state: {command_uuid} {state:?}"
                        ),
                    }),
                }
            }
            CEvent::TurnEnded { result, .. } => {
                self.queue.push_back(Event::TurnResult {
                    input: self.prompt.take(),
                    is_error: result.is_error,
                });
            }
            CEvent::ProtocolViolation(v) => self.queue.push_back(Event::Invalid {
                detail: format!("{v:?}"),
            }),
            CEvent::OutputClosed | CEvent::Exited(_) => self.queue.push_back(Event::Exited),
            // Display-only or bookkeeping: no neutral fact.
            CEvent::TurnStarted { .. }
            | CEvent::ApiRetry { .. }
            | CEvent::ToolRequested { .. }
            | CEvent::UserRecorded { .. }
            | CEvent::Stream { .. }
            | CEvent::PermissionModeReported { .. }
            | CEvent::Notice { .. }
            | CEvent::Unknown { .. } => {}
        }
    }

    fn input_named(&self, uuid: &str) -> InputId {
        self.input_of.get(uuid).cloned().unwrap_or_else(|| {
            InputId::new(format!("unknown:{uuid}"))
                .unwrap_or_else(|_| InputId::new("unknown").expect("valid"))
        })
    }

    fn gate(
        &mut self,
        route: GateRoute,
        request: RequestId,
        tool_call: String,
        tool: String,
        args: Value,
    ) {
        self.by_request
            .insert(request.as_str().to_string(), tool_call.clone());
        self.gates
            .insert((tool_call.clone(), route), OpenGate { request });
        self.queue.push_back(Event::Gate {
            route,
            tool_call,
            tool,
            args,
        });
    }

    /// A control request of a subtype the adapter does not type: the
    /// in-band server's messages, or something else.
    fn other(&mut self, request_id: RequestId, body: Value) {
        if body.get("subtype").and_then(Value::as_str) != Some("mcp_message")
            || body.get("server_name").and_then(Value::as_str) != Some(SERVER)
        {
            self.queue.push_back(Event::Invalid {
                detail: format!("unexpected control request {request_id}: {body}"),
            });
            return;
        }
        let msg = body.get("message").cloned().unwrap_or(Value::Null);
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let rpc_id = msg.get("id").cloned().unwrap_or(Value::Null);
        let reply = |result: Value| json!({"mcp_response": {"jsonrpc": "2.0", "id": rpc_id, "result": result}});
        let answer = match method {
            "initialize" => Some(reply(json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": SERVER, "version": "1"},
            }))),
            "notifications/initialized" => Some(json!({"mcp_response":
                {"jsonrpc": "2.0", "id": 0, "result": {}}})),
            "tools/list" => Some(reply(json!({"tools": self.in_band.iter().map(|t| json!({
                "name": t.name, "description": t.description, "inputSchema": t.input_schema,
            })).collect::<Vec<_>>()}))),
            "tools/call" => {
                let params = &msg["params"];
                let call = params["_meta"]["claudecode/toolUseId"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| request_id.as_str().to_string());
                let tool = in_band_name(params["name"].as_str().unwrap_or(""));
                self.by_request
                    .insert(request_id.as_str().to_string(), call.clone());
                self.calls.insert(
                    call.clone(),
                    OpenCall {
                        request: request_id.clone(),
                        rpc_id: rpc_id.clone(),
                    },
                );
                self.queue.push_back(Event::InBand {
                    call,
                    tool,
                    args: params.get("arguments").cloned().unwrap_or(json!({})),
                });
                None
            }
            _ => {
                self.queue.push_back(Event::Invalid {
                    detail: format!("unexpected in-band method {method:?}"),
                });
                None
            }
        };
        if let Some(Value::Object(map)) = answer
            && let Err(e) = self.adapter.answer_other(request_id, Ok(Some(map)))
        {
            self.queue.push_back(Event::Invalid {
                detail: format!("in-band handshake answer not sent: {e}"),
            });
        }
    }

    fn finish_call(&mut self, call: &str, result: Value) -> Result<(), SendError> {
        let open = self
            .calls
            .remove(call)
            .ok_or_else(|| SendError::UnknownCall(call.to_string()))?;
        self.by_request.remove(open.request.as_str());
        let mut map = Map::new();
        map.insert(
            "mcp_response".into(),
            json!({"jsonrpc": "2.0", "id": open.rpc_id, "result": result}),
        );
        self.adapter
            .answer_other(open.request, Ok(Some(map)))
            .map_err(|e| match e {
                // The request withdrawn here is an in-band call, not a gate.
                mitzo_claude_adapter::CommandError::Withdrawn(_) => {
                    SendError::InBandCancelled(call.to_string())
                }
                other => map_err(other),
            })
    }
}

fn map_err(e: mitzo_claude_adapter::CommandError) -> SendError {
    use mitzo_claude_adapter::CommandError as E;
    match e {
        E::NotReady => SendError::NotReady,
        E::TurnRunning(_) => SendError::TurnRunning,
        E::NoTurnRunning => SendError::NoTurnRunning,
        E::UnknownRequest(id) | E::AlreadyAnswered(id) => SendError::UnknownCall(id.to_string()),
        E::Withdrawn(id) => SendError::Withdrawn(id.to_string()),
        E::InputClosed | E::Stopped => SendError::Closed,
        E::WriteFailed(s) | E::WriteUncertain(s) => SendError::Uncertain(s),
        other => SendError::Violated(other.to_string()),
    }
}

/// An input's parts as one user message: one text block for each frame
/// [`mitzo_harness::frame::render`] makes, delimited by the input's
/// identifier, in order and with nothing between.
fn framed(input: &InputId, parts: &[InputPart]) -> Result<MessageContent, SendError> {
    let frames = mitzo_harness::frame::render(input, parts)
        .map_err(|e| SendError::InvalidInput(format!("input {input} cannot be framed: {e}")))?;
    Ok(MessageContent::Blocks(
        frames
            .into_iter()
            .map(|text| {
                ContentBlock::Text(TextBlock {
                    text,
                    extra: Map::new(),
                })
            })
            .collect(),
    ))
}

/// A random version 4 UUID.
fn new_uuid() -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| "random generation failed".to_string())?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    ))
}

impl HarnessAdapter for ClaudeSeam {
    fn announced(&self) -> Option<Announced> {
        self.announced.clone()
    }

    fn send(&mut self, command: Command) -> Result<(), SendError> {
        match command {
            Command::Prompt { input, parts } => {
                let content = framed(&input, &parts)?;
                self.wait_ready()?;
                let uuid = self.uuid_for(&input)?;
                self.adapter
                    .submit(UserContent {
                        content,
                        uuid: Some(uuid),
                    })
                    .map_err(map_err)?;
                self.prompt = Some(input);
                Ok(())
            }
            Command::Steer { input, turn, parts } => {
                if self.prompt.as_ref() != Some(&turn) {
                    return Err(SendError::NoTurnRunning);
                }
                let content = framed(&input, &parts)?;
                let uuid = self.uuid_for(&input)?;
                self.adapter
                    .steer(UserContent {
                        content,
                        uuid: Some(uuid),
                    })
                    .map(drop)
                    .map_err(map_err)
            }
            Command::Interrupt { turn } => {
                if self.prompt.as_ref() != Some(&turn) {
                    return Err(SendError::NoTurnRunning);
                }
                let id = RequestId::new(format!(
                    "interrupt-{}",
                    new_uuid().map_err(SendError::Violated)?
                ))
                .map_err(SendError::Violated)?;
                self.adapter.interrupt(id).map_err(map_err)
            }
            Command::Answer {
                tool_call,
                route,
                allow,
                reason,
            } => {
                let open = self
                    .gates
                    .remove(&(tool_call.clone(), route))
                    .ok_or_else(|| SendError::UnknownCall(tool_call.clone()))?;
                self.by_request.remove(open.request.as_str());
                match route {
                    GateRoute::Hook => {
                        let d = if allow {
                            HookPermissionDecision::Allow
                        } else {
                            HookPermissionDecision::Deny
                        };
                        self.adapter
                            .answer_hook(open.request, HookOutput::pre_tool_use(d, reason))
                            .map_err(map_err)
                    }
                    GateRoute::Permission => {
                        let result = if allow {
                            PermissionResult::Allow(Allow::default())
                        } else {
                            PermissionResult::Deny(Deny {
                                message: reason.unwrap_or_else(|| "denied by Mitzo".into()),
                                interrupt: None,
                                extra: Map::new(),
                            })
                        };
                        self.adapter
                            .answer_permission(open.request, result)
                            .map_err(map_err)
                    }
                }
            }
            Command::InBandResult {
                call, ok, content, ..
            } => self.finish_call(
                &call,
                json!({"content": [{"type": "text", "text": content}], "isError": !ok}),
            ),
            Command::InBandUnknown { call } => self.finish_call(
                &call,
                json!({"content": [{"type": "text", "text":
                    "The outcome of this call is unknown. Do not retry it."}], "isError": true}),
            ),
            Command::InBandNotRun { call, reason } => self.finish_call(
                &call,
                json!({"content": [{"type": "text", "text":
                    format!("Not run: {reason}")}], "isError": true}),
            ),
        }
    }

    fn next_event(&mut self, limit: Duration) -> Option<Event> {
        let end = Instant::now() + limit;
        loop {
            if let Some(e) = self.queue.pop_front() {
                return Some(e);
            }
            let left = end.saturating_duration_since(Instant::now());
            let e = self.adapter.next_event(left)?;
            self.absorb(e);
            if self.queue.is_empty() && Instant::now() >= end {
                return None;
            }
        }
    }

    fn close_input(&mut self) {
        self.adapter.close_input();
    }

    fn pid(&self) -> Option<i32> {
        self.adapter.pid()
    }

    fn saved_state(&self) -> Option<SavedState> {
        self.session
            .clone()
            .map(|s| SavedState { harness_session: s })
    }

    fn stop(mut self: Box<Self>) -> Stopped {
        match self.adapter.stop() {
            Some(s) => Stopped {
                exit: s.exit.map(|e| match e {
                    CExit::Code(c) => ProcessExit::Code(c),
                    CExit::Signal(s) => ProcessExit::Signal(s),
                }),
                was_running: s.was_running,
                containment: match s.containment {
                    mitzo_claude_adapter::Containment::Quiesced => Containment::Quiesced,
                    mitzo_claude_adapter::Containment::QuiescedNotRecorded { error } => {
                        Containment::QuiescedNotRecorded { error }
                    }
                    mitzo_claude_adapter::Containment::Unavailable { reason } => {
                        Containment::Unavailable { reason }
                    }
                    mitzo_claude_adapter::Containment::NotContained => Containment::NotContained,
                },
            },
            None => Stopped {
                exit: None,
                was_running: false,
                containment: Containment::Unavailable {
                    reason: "the instance was already stopped".into(),
                },
            },
        }
    }
}

/// A neutral [`Process`] as the Claude adapter's.
struct Shim(Option<Box<dyn Process>>);

impl std::fmt::Debug for Shim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Shim").field(&self.0).finish()
    }
}

impl CProcess for Shim {
    fn pid(&self) -> Option<i32> {
        self.0.as_ref().and_then(|p| p.pid())
    }

    fn exit(&mut self, limit: Duration) -> Option<CExit> {
        self.0.as_mut()?.exit(limit).map(|e| match e {
            ProcessExit::Code(c) => CExit::Code(c),
            ProcessExit::Signal(s) => CExit::Signal(s),
        })
    }

    fn stop(mut self: Box<Self>) -> CStopped {
        let Some(p) = self.0.take() else {
            return CStopped {
                exit: None,
                was_running: false,
                containment: mitzo_claude_adapter::Containment::Unavailable {
                    reason: "no process".into(),
                },
                report: None,
            };
        };
        let s = p.stop();
        CStopped {
            exit: s.exit.map(|e| match e {
                ProcessExit::Code(c) => CExit::Code(c),
                ProcessExit::Signal(s) => CExit::Signal(s),
            }),
            was_running: s.was_running,
            containment: match s.containment {
                Containment::Quiesced => mitzo_claude_adapter::Containment::Quiesced,
                Containment::QuiescedNotRecorded { error } => {
                    mitzo_claude_adapter::Containment::QuiescedNotRecorded { error }
                }
                Containment::Unavailable { reason } => {
                    mitzo_claude_adapter::Containment::Unavailable { reason }
                }
                Containment::NotContained => mitzo_claude_adapter::Containment::NotContained,
            },
            report: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_are_version_4() {
        let u = new_uuid().unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(u, new_uuid().unwrap());
    }
}
