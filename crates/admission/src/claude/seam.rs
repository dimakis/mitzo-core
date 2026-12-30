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
//! | an `assistant` message | `Content` of kind `Output`, carrying the text the model wrote; nothing when it wrote none |
//! | `system/compact_boundary` | `Content` of kind `Compaction`, carrying the boundary message |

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
    Announced, Command, Containment, ContentKind, Event, GateRoute, HarnessAdapter, InBandTool,
    InputId, InputPart, InputState, LaunchPlan, Limits, Process, ProcessExit, SavedState,
    SendError, Stopped, Transport,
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

    /// Starts a turn with an input whose frames the kernel has already
    /// rendered (kernel-v1 section 2, "Turn ID": it renders from its
    /// recorded identifier, so a replay writes the same bytes). Written as
    /// [`Command::Prompt`]'s frames are: one user message, one text block
    /// per frame, under the input's own `uuid`.
    pub fn prompt_rendered(
        &mut self,
        input: InputId,
        frames: Vec<String>,
    ) -> Result<(), SendError> {
        let content = blocks(&input, frames)?;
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

    /// Delivers an already rendered input into the running turn, written as
    /// [`Command::Steer`]'s frames are. Refused [`SendError::NoTurnRunning`],
    /// with nothing written, when no turn is running here.
    pub fn steer_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        if self.prompt.is_none() {
            return Err(SendError::NoTurnRunning);
        }
        let content = blocks(&input, frames)?;
        let uuid = self.uuid_for(&input)?;
        self.adapter
            .steer(UserContent {
                content,
                uuid: Some(uuid),
            })
            .map(drop)
            .map_err(map_err)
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
                        .chain(announced_agents(&init.extra))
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
                let text = written(&message.message.content);
                if !text.is_empty() {
                    self.queue.push_back(Event::Content {
                        kind: ContentKind::Output,
                        text,
                    });
                }
            }
            // Carried as compaction content (suite 5); the session goes on.
            CEvent::Compacted { boundary, .. } => {
                let text = serde_json::to_string(&boundary).unwrap_or_default();
                self.queue.push_back(Event::Content {
                    kind: ContentKind::Compaction,
                    text,
                });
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

/// An input's parts as the frames [`mitzo_harness::frame::render`] makes,
/// delimited by the input's identifier.
fn framed(input: &InputId, parts: &[InputPart]) -> Result<Vec<String>, SendError> {
    mitzo_harness::frame::render(input, parts)
        .map_err(|e| SendError::InvalidInput(format!("input {input} cannot be framed: {e}")))
}

/// Rendered frames as one user message: one text block for each frame, in
/// order and with nothing between. An input has at least one frame.
fn blocks(input: &InputId, frames: Vec<String>) -> Result<MessageContent, SendError> {
    if frames.is_empty() {
        return Err(SendError::InvalidInput(format!(
            "input {input} has no frames"
        )));
    }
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

/// The text the model wrote in a message, empty if it wrote none. Text
/// blocks next to each other are one text the API cut up, so they are joined
/// as they are; text on either side of any other block is joined by a blank
/// line. No other block is output: a tool call has its own events, and
/// thinking is not shown.
fn written(content: &[ContentBlock]) -> String {
    content
        .split(|b| !matches!(b, ContentBlock::Text(_)))
        .map(|run| {
            run.iter()
                .filter_map(|b| match b {
                    ContentBlock::Text(t) => Some(t.text.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A random version 4 UUID.
fn new_uuid() -> Result<String, String> {
    let mut b: [u8; 16] =
        mitzo_crypto_provider::rand::array().map_err(|_| "random generation failed".to_string())?;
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

/// The agents `system/init` announces, which its typed fields do not carry:
/// its `agents` member, each by name (a string, or an object's `name`), and
/// anything else by its JSON text, so that nothing announced is dropped.
fn announced_agents(extra: &Map<String, Value>) -> Vec<String> {
    extra
        .get("agents")
        .and_then(Value::as_array)
        .map(|agents| {
            agents
                .iter()
                .map(|a| match a {
                    Value::String(s) => s.clone(),
                    other => other
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| other.to_string()),
                })
                .collect()
        })
        .unwrap_or_default()
}

impl HarnessAdapter for ClaudeSeam {
    fn announced(&self) -> Option<Announced> {
        self.announced.clone()
    }

    fn prompt_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        ClaudeSeam::prompt_rendered(self, input, frames)
    }

    fn steer_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        ClaudeSeam::steer_rendered(self, input, frames)
    }

    fn send(&mut self, command: Command) -> Result<(), SendError> {
        match command {
            Command::Prompt { input, parts } => {
                let frames = framed(&input, &parts)?;
                self.prompt_rendered(input, frames)
            }
            Command::Steer { input, turn, parts } => {
                if self.prompt.as_ref() != Some(&turn) {
                    return Err(SendError::NoTurnRunning);
                }
                let frames = framed(&input, &parts)?;
                self.steer_rendered(input, frames)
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

/// The seam over in-memory pipes, with the test playing Claude Code: lines
/// shaped as the codec's 2.1.322 captures and the adapter's fake CLI write
/// them. No process, no socket, no model.
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use mitzo_harness::{InputPart, Origin, ToolFunction};

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn uuids_are_version_4() {
        let u = new_uuid().unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
        assert_ne!(u, new_uuid().unwrap());
    }

    /// What the seam wrote to Claude Code's input.
    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl Write for Written {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A process that runs until it is stopped.
    #[derive(Debug)]
    struct Running;

    impl Process for Running {
        fn pid(&self) -> Option<i32> {
            None
        }

        fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
            std::thread::sleep(limit.min(Duration::from_millis(5)));
            None
        }

        fn stop(self: Box<Self>) -> Stopped {
            Stopped {
                exit: None,
                was_running: true,
                containment: Containment::NotContained,
            }
        }
    }

    struct Claude {
        seam: ClaudeSeam,
        out: Option<std::io::PipeWriter>,
        written: Written,
    }

    impl Claude {
        /// The seam opened and ready, with `in_band` tools in its plan.
        fn ready(in_band: Vec<InBandTool>) -> Self {
            let (read, out) = std::io::pipe().unwrap();
            let written = Written::default();
            let plan = LaunchPlan {
                argv: vec![],
                env: vec![],
                cwd: "/".into(),
                files: vec![],
                tools: vec![],
                in_band,
                instructions: None,
                resume: None,
            };
            let seam = ClaudeSeam::open(
                &plan,
                Transport {
                    input: Box::new(written.clone()),
                    output: Box::new(read),
                    process: Box::new(Running),
                },
                Limits::default(),
            );
            let mut c = Claude {
                seam,
                out: Some(out),
                written,
            };
            let init = c.wrote(|l| l["request"]["subtype"] == "initialize");
            assert_eq!(init["request_id"], "mitzo-initialize");
            c.say(
                json!({"type": "control_response", "response": {"subtype": "success",
                "request_id": "mitzo-initialize",
                "response": {"commands": [], "pid": 1, "hook_on_failure_supported": true}}}),
            );
            assert_eq!(c.next(), Event::Ready);
            c
        }

        /// Claude Code writes one line.
        fn say(&mut self, v: Value) {
            let out = self.out.as_mut().unwrap();
            writeln!(out, "{v}").unwrap();
            out.flush().unwrap();
        }

        fn next(&mut self) -> Event {
            self.seam.next_event(WAIT).expect("an event")
        }

        /// No event within a moment.
        fn quiet(&mut self) {
            let e = self.seam.next_event(Duration::from_millis(200));
            assert!(e.is_none(), "unexpected {e:?}");
        }

        /// Every line written so far.
        fn lines(&self) -> Vec<Value> {
            let bytes = self.written.0.lock().unwrap().clone();
            String::from_utf8(bytes)
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }

        /// The last line written that matches, waiting for the writer.
        fn wrote(&self, f: impl Fn(&Value) -> bool) -> Value {
            let end = Instant::now() + WAIT;
            loop {
                if let Some(l) = self.lines().into_iter().rev().find(|l| f(l)) {
                    return l;
                }
                assert!(
                    Instant::now() < end,
                    "not written; wrote {:?}",
                    self.lines()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// The answer written to Claude Code's request `id`.
        fn answer_to(&self, id: &str) -> Value {
            self.wrote(|l| l["type"] == "control_response" && l["response"]["request_id"] == id)
        }

        fn send(&mut self, c: Command) -> Result<(), SendError> {
            self.seam.send(c)
        }
    }

    fn tool(function: ToolFunction, name: &str) -> InBandTool {
        InBandTool {
            function,
            name: name.into(),
            description: "d".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn input(s: &str) -> InputId {
        InputId::new(s).unwrap()
    }

    fn owner(text: &str) -> Vec<InputPart> {
        vec![InputPart {
            origin: Origin::Owner,
            text: text.into(),
        }]
    }

    fn mcp(id: &str, message: Value) -> Value {
        json!({"type": "control_request", "request_id": id, "request": {
            "subtype": "mcp_message", "server_name": SERVER, "message": message}})
    }

    #[test]
    fn initialize_registers_the_hook_and_the_in_band_server() {
        let c = Claude::ready(vec![tool(ToolFunction::MitzoInBand, "probe")]);
        let init = c.wrote(|l| l["request"]["subtype"] == "initialize");
        assert_eq!(
            init["request"]["hooks"]["PreToolUse"][0]["hookCallbackIds"],
            json!([HOOK_ID])
        );
        assert_eq!(init["request"]["sdkMcpServers"], json!([SERVER]));
        let none = Claude::ready(vec![]);
        let init = none.wrote(|l| l["request"]["subtype"] == "initialize");
        assert!(init["request"].get("sdkMcpServers").is_none());
    }

    #[test]
    fn a_hook_callback_is_a_gate_answered_only_by_the_caller() {
        let mut c = Claude::ready(vec![]);
        let args = json!({"command": "touch x", "description": "d"});
        c.say(
            json!({"type": "control_request", "request_id": "req-1", "request": {
            "subtype": "hook_callback", "callback_id": HOOK_ID, "tool_use_id": "toolu_1",
            "input": {"hook_event_name": "PreToolUse", "tool_name": "Bash",
                "tool_input": args, "tool_use_id": "toolu_1"}}}),
        );
        assert_eq!(
            c.next(),
            Event::Gate {
                route: GateRoute::Hook,
                tool_call: "toolu_1".into(),
                tool: "Bash".into(),
                args,
            }
        );
        // Nothing is answered until the caller says so.
        c.quiet();
        assert!(
            c.lines()
                .iter()
                .all(|l| l["response"]["request_id"] != "req-1")
        );
        let deny = |route| Command::Answer {
            tool_call: "toolu_1".into(),
            route,
            allow: false,
            reason: Some("no".into()),
        };
        // The same call on the other route is not open.
        assert_eq!(
            c.send(deny(GateRoute::Permission)),
            Err(SendError::UnknownCall("toolu_1".into()))
        );
        c.send(deny(GateRoute::Hook)).unwrap();
        let out = &c.answer_to("req-1")["response"]["response"]["hookSpecificOutput"];
        assert_eq!(out["permissionDecision"], "deny");
        assert_eq!(out["permissionDecisionReason"], "no");
        // Answered once only.
        assert_eq!(
            c.send(deny(GateRoute::Hook)),
            Err(SendError::UnknownCall("toolu_1".into()))
        );
        // A hook callback that names no tool is reported, not guessed at.
        c.say(
            json!({"type": "control_request", "request_id": "req-2", "request": {
            "subtype": "hook_callback", "callback_id": HOOK_ID,
            "input": {"hook_event_name": "PreToolUse"}}}),
        );
        assert!(matches!(c.next(), Event::Invalid { .. }));
    }

    #[test]
    fn a_permission_request_is_a_gate_and_its_withdrawal_a_withdraw() {
        let mut c = Claude::ready(vec![]);
        let args = json!({"command": "echo"});
        c.say(
            json!({"type": "control_request", "request_id": "req-1", "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": args,
            "tool_use_id": "toolu_1"}}),
        );
        assert_eq!(
            c.next(),
            Event::Gate {
                route: GateRoute::Permission,
                tool_call: "toolu_1".into(),
                tool: "Bash".into(),
                args,
            }
        );
        let allow = Command::Answer {
            tool_call: "toolu_1".into(),
            route: GateRoute::Permission,
            allow: true,
            reason: None,
        };
        c.send(allow).unwrap();
        assert_eq!(
            c.answer_to("req-1")["response"]["response"]["behavior"],
            "allow"
        );
        c.say(
            json!({"type": "control_request", "request_id": "req-2", "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": {},
            "tool_use_id": "toolu_2"}}),
        );
        assert!(matches!(c.next(), Event::Gate { .. }));
        c.say(json!({"type": "control_cancel_request", "request_id": "req-2"}));
        assert_eq!(
            c.next(),
            Event::Withdraw {
                tool_call: "toolu_2".into(),
                route: GateRoute::Permission,
            }
        );
        // A withdrawn gate can no longer be answered.
        let late = Command::Answer {
            tool_call: "toolu_2".into(),
            route: GateRoute::Permission,
            allow: true,
            reason: None,
        };
        assert_eq!(c.send(late), Err(SendError::UnknownCall("toolu_2".into())));
    }

    #[test]
    fn the_in_band_handshake_is_answered_and_every_call_reported() {
        let mut c = Claude::ready(vec![
            tool(ToolFunction::MitzoInBand, "probe"),
            tool(ToolFunction::MitzoSearch, "search"),
        ]);
        c.say(mcp(
            "m-1",
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18"}}),
        ));
        c.say(mcp(
            "m-2",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        ));
        c.say(mcp(
            "m-3",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        ));
        // The handshake is the protocol's, not a fact for the caller.
        c.quiet();
        let init = &c.answer_to("m-1")["response"]["response"]["mcp_response"];
        assert_eq!(init["id"], 0);
        assert_eq!(init["result"]["serverInfo"]["name"], SERVER);
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        c.answer_to("m-2");
        let list = &c.answer_to("m-3")["response"]["response"]["mcp_response"];
        assert_eq!(list["id"], 1);
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["probe", "search"]);

        // A call carries the tool-call ID the gate reported.
        c.say(mcp(
            "m-4",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": "probe", "arguments": {"text": "hi"},
                "_meta": {"claudecode/toolUseId": "toolu_9"}}}),
        ));
        assert_eq!(
            c.next(),
            Event::InBand {
                call: "toolu_9".into(),
                tool: in_band_name("probe"),
                args: json!({"text": "hi"}),
            }
        );
        c.quiet();
        c.send(Command::InBandResult {
            call: "toolu_9".into(),
            ok: true,
            content: "result".into(),
            truncated: false,
        })
        .unwrap();
        let r = &c.answer_to("m-4")["response"]["response"]["mcp_response"];
        assert_eq!(r["id"], 2);
        assert_eq!(r["result"]["isError"], false);
        assert_eq!(r["result"]["content"][0]["text"], "result");
        assert_eq!(
            c.send(Command::InBandNotRun {
                call: "toolu_9".into(),
                reason: "again".into(),
            }),
            Err(SendError::UnknownCall("toolu_9".into()))
        );

        // Without the tool-call ID, the control request's ID names it; a
        // withdrawal of it is a cancelled call, not a gate withdrawal.
        c.say(mcp(
            "m-5",
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
                "name": "search", "arguments": {"query": "q"}}}),
        ));
        assert!(matches!(c.next(), Event::InBand { call, .. } if call == "m-5"));
        c.say(json!({"type": "control_cancel_request", "request_id": "m-5"}));
        assert_eq!(c.next(), Event::InBandCancelled { call: "m-5".into() });

        // An unknown method, another server, another subtype: reported.
        c.say(mcp(
            "m-6",
            json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}),
        ));
        assert!(matches!(c.next(), Event::Invalid { .. }));
        c.say(json!({"type": "control_request", "request_id": "m-7", "request": {
            "subtype": "mcp_message", "server_name": "other", "message": {"method": "tools/list"}}}));
        assert!(matches!(c.next(), Event::Invalid { .. }));
        c.say(
            json!({"type": "control_request", "request_id": "m-8", "request": {
            "subtype": "something_new"}}),
        );
        assert!(matches!(c.next(), Event::Invalid { .. }));
    }

    #[test]
    fn inputs_come_back_by_their_ids_and_guards_hold() {
        let mut c = Claude::ready(vec![]);
        let (p1, s1, other) = (input("p-1"), input("s-1"), input("p-other"));
        // No turn: neither a steer nor an interrupt is sent.
        let steer = |input: InputId, turn: InputId| Command::Steer {
            input,
            turn,
            parts: owner("steer"),
        };
        assert_eq!(
            c.send(steer(s1.clone(), p1.clone())),
            Err(SendError::NoTurnRunning)
        );
        assert_eq!(
            c.send(Command::Interrupt { turn: p1.clone() }),
            Err(SendError::NoTurnRunning)
        );
        c.send(Command::Prompt {
            input: p1.clone(),
            parts: owner("hello"),
        })
        .unwrap();
        let prompt = c.wrote(|l| l["type"] == "user");
        let u1 = prompt["uuid"].as_str().unwrap().to_string();
        assert!(prompt["message"]["content"].to_string().contains("hello"));
        // The same input is never sent twice.
        assert!(matches!(
            c.send(Command::Prompt {
                input: p1.clone(),
                parts: owner("again"),
            }),
            Err(SendError::Violated(_) | SendError::TurnRunning)
        ));

        c.say(
            json!({"type": "system", "subtype": "init", "session_id": "fake-session",
            "uuid": "u-init", "cwd": "/", "model": "m", "tools": [], "mcp_servers": [],
            "permissionMode": "default", "apiKeySource": "none",
            "claude_code_version": "2.1.322", "slash_commands": [], "output_style": "default",
            "skills": [], "plugins": []}),
        );
        assert_eq!(c.next(), Event::TurnAnnounced);
        assert_eq!(
            c.seam.saved_state(),
            Some(SavedState {
                harness_session: "fake-session".into()
            })
        );
        let lifecycle = |uuid: &str, state: &str| {
            json!({"type": "command_lifecycle", "command_uuid": uuid, "state": state,
                "uuid": "u-x", "session_id": "fake-session"})
        };
        c.say(lifecycle(&u1, "started"));
        assert_eq!(
            c.next(),
            Event::Input {
                input: p1.clone(),
                state: InputState::Started,
            }
        );

        // A steer only into the turn that is running.
        assert_eq!(
            c.send(steer(s1.clone(), other.clone())),
            Err(SendError::NoTurnRunning)
        );
        c.send(steer(s1.clone(), p1.clone())).unwrap();
        let line = c.wrote(|l| l["type"] == "user" && l["uuid"] != u1.as_str());
        let u2 = line["uuid"].as_str().unwrap().to_string();
        c.say(lifecycle(&u2, "queued"));
        assert_eq!(
            c.next(),
            Event::Input {
                input: s1.clone(),
                state: InputState::Queued,
            }
        );
        // A lifecycle line for an input this seam never wrote (as a resumed
        // instance would see for a steer replayed from the old one).
        c.say(lifecycle("not-sent-here", "queued"));
        assert!(matches!(c.next(), Event::Invalid { detail } if detail.contains("not-sent-here")));

        // An interrupt only for the turn that is running; what it leaves
        // queued comes back by input ID.
        assert_eq!(
            c.send(Command::Interrupt { turn: other }),
            Err(SendError::NoTurnRunning)
        );
        c.send(Command::Interrupt { turn: p1.clone() }).unwrap();
        let req = c.wrote(|l| l["request"]["subtype"] == "interrupt");
        c.say(
            json!({"type": "control_response", "response": {"subtype": "success",
            "request_id": req["request_id"], "response": {"still_queued": [u2, "elsewhere"]}}}),
        );
        assert_eq!(
            c.next(),
            Event::InterruptLeftQueued {
                inputs: vec![s1.clone(), input("unknown:elsewhere")],
            }
        );

        // A message with only a tool call, which is no content: the gate and
        // the result report the call. Then display content, the tool's
        // result, and the turn's result for the prompt that started it.
        c.say(
            json!({"type": "assistant", "message": {"id": "msg", "model": "m",
            "role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1",
            "name": "Bash", "input": {}}], "stop_reason": null, "type": "message",
            "usage": {"input_tokens": 1, "output_tokens": 1}},
            "parent_tool_use_id": null, "session_id": "fake-session", "uuid": "u-a"}),
        );
        // A compaction is compaction content, carrying the boundary, and the
        // turn goes on.
        c.say(json!({"type": "system", "subtype": "compact_boundary",
            "session_id": "fake-session", "uuid": "u-c",
            "compact_metadata": {"trigger": "auto", "pre_tokens": 9}}));
        match c.next() {
            Event::Content {
                kind: ContentKind::Compaction,
                text,
            } => {
                let v: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(v["compact_metadata"]["trigger"], "auto", "{text}");
            }
            other => panic!("expected compaction content, got {other:?}"),
        }
        c.say(
            json!({"type": "user", "message": {"role": "user", "content": [{
            "type": "tool_result", "tool_use_id": "toolu_1", "content": "ran",
            "is_error": false}]}, "parent_tool_use_id": null, "session_id": "fake-session",
            "uuid": "u-r"}),
        );
        assert_eq!(
            c.next(),
            Event::ToolResult {
                tool_call: "toolu_1".into(),
                is_error: false,
                uncertain: false,
                content: "ran".into(),
            }
        );
        c.say(
            json!({"type": "result", "subtype": "success", "is_error": false,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "stop_reason": null,
            "total_cost_usd": 0, "usage": {}, "permission_denials": [], "result": "done",
            "session_id": "fake-session", "uuid": "u-res"}),
        );
        assert_eq!(
            c.next(),
            Event::TurnResult {
                input: Some(p1),
                is_error: false,
            }
        );
    }

    /// An `assistant` message is reported as the text the model wrote, and
    /// not at all when it wrote none.
    #[test]
    fn output_is_the_text_the_model_wrote() {
        let mut c = Claude::ready(vec![]);
        let text = |t: &str| json!({"type": "text", "text": t});
        let thinking = json!({"type": "thinking", "thinking": "hidden", "signature": "s"});
        let redacted = json!({"type": "redacted_thinking", "data": "hidden"});
        let call = json!({"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {}});
        for (content, parent, want) in [
            (json!([text("a **reply**\n")]), None, Some("a **reply**\n")),
            // Text the API cut into blocks, as it does around a citation, is
            // put back together.
            (
                json!([text("It is "), text("blue"), text(".")]),
                None,
                Some("It is blue."),
            ),
            // Text on either side of another block is two paragraphs.
            (
                json!([thinking, text("First."), call, text("Then.")]),
                None,
                Some("First.\n\nThen."),
            ),
            (
                json!([text(""), call, text("After.")]),
                None,
                Some("After."),
            ),
            // No text, no content.
            (json!([call]), None, None),
            (json!([thinking, redacted]), None, None),
            (json!([text("")]), None, None),
            (json!([]), None, None),
            // A sub-agent's message is treated the same.
            (json!([text("inner")]), Some("toolu_9"), Some("inner")),
            (json!([call]), Some("toolu_9"), None),
        ] {
            c.say(
                json!({"type": "assistant", "message": {"id": "msg", "model": "m",
                "role": "assistant", "content": content, "stop_reason": null,
                "type": "message", "usage": {"input_tokens": 1, "output_tokens": 1}},
                "parent_tool_use_id": parent, "session_id": "fake-session", "uuid": "u-a"}),
            );
            match want {
                Some(want) => assert_eq!(
                    c.next(),
                    Event::Content {
                        kind: ContentKind::Output,
                        text: want.into(),
                    },
                    "{content}"
                ),
                None => c.quiet(),
            }
        }
    }

    #[test]
    fn system_init_is_announced_and_the_latest_wins() {
        let mut c = Claude::ready(vec![]);
        assert_eq!(c.seam.announced(), None);
        let init = |tools: Value, plugins: Value| {
            json!({"type": "system", "subtype": "init", "session_id": "fake-session",
            "uuid": "u-init", "cwd": "/", "model": "m", "tools": tools,
            "mcp_servers": [{"name": "planted", "status": "failed"}],
            "permissionMode": "default", "apiKeySource": "ANTHROPIC_API_KEY",
            "claude_code_version": "2.1.322", "slash_commands": ["/a"],
            "output_style": "default", "skills": ["s"], "plugins": plugins,
            "agents": ["general-purpose", {"name": "planted-agent"}]})
        };
        let plugin = json!({"name": "p", "source": "p@builtin", "path": "/x"});
        c.say(init(json!(["Bash", "Read"]), json!([plugin.clone()])));
        assert_eq!(c.next(), Event::TurnAnnounced);
        assert_eq!(
            c.seam.announced(),
            Some(Announced {
                tools: vec!["Bash".into(), "Read".into()],
                servers: vec![("planted".into(), "failed".into())],
                plugins: vec![plugin.to_string()],
                commands: vec![
                    "/a".into(),
                    "s".into(),
                    "general-purpose".into(),
                    "planted-agent".into()
                ],
                credential_source: "ANTHROPIC_API_KEY".into(),
                permission_mode: "default".into(),
            })
        );
        // A later init replaces it: the announcement is the most recent.
        c.say(init(json!(["Bash"]), json!([])));
        assert_eq!(c.next(), Event::TurnAnnounced);
        let a = c.seam.announced().unwrap();
        assert_eq!(a.tools, vec!["Bash".to_string()]);
        assert!(a.plugins.is_empty());
    }

    #[test]
    fn closed_output_is_an_exit() {
        let mut c = Claude::ready(vec![]);
        c.out.take();
        assert_eq!(c.next(), Event::Exited);
    }
}
