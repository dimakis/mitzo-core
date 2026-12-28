//! Messages Claude Code writes on standard output.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::content::{ContentBlock, MessageContent};
use crate::control::{ControlCancelRequest, ControlRequest, ControlResponse, KeepAlive};
use crate::{CommandState, Extra, PermissionMode, ResultSubtype};
use mitzo_protocol_support::serde_via_value;
use mitzo_protocol_support::tagged::{from_fields, tag_of, to_tagged};

/// One line of Claude Code's standard output, tagged by `type`.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputMessage {
    /// `system`: session metadata and notices, tagged by `subtype`.
    System(SystemMessage),
    /// `assistant`: one model response, or part of one.
    Assistant(AssistantMessage),
    /// `user`: tool results and other user-role turns Claude Code records.
    User(UserMessage),
    /// `result`: the end of a turn.
    Result(ResultMessage),
    /// `stream_event`: a raw Messages API stream event, with
    /// `--include-partial-messages`.
    StreamEvent(StreamEvent),
    /// `control_request`: Claude Code asks the host something.
    ControlRequest(ControlRequest),
    /// `control_response`: Claude Code answers a host request.
    ControlResponse(ControlResponse),
    /// `control_cancel_request`: Claude Code withdraws one of its requests.
    ControlCancelRequest(ControlCancelRequest),
    /// `keep_alive`.
    KeepAlive(KeepAlive),
    /// `command_lifecycle`: what has become of an input the host wrote with
    /// a `uuid`.
    CommandLifecycle(CommandLifecycle),
    /// Any other `type`, kept whole.
    Unknown(Map<String, Value>),
}

/// A `system` message, tagged by `subtype`.
#[derive(Clone, Debug, PartialEq)]
pub enum SystemMessage {
    /// `init`: sent at the start of every turn.
    Init(Box<SystemInit>),
    /// `api_retry`: a model request failed and will be retried.
    ApiRetry(ApiRetry),
    /// `compact_boundary`: Claude Code compacted the conversation's context.
    CompactBoundary(CompactBoundary),
    /// Any other subtype (status, notifications, task progress, hooks, and
    /// subtypes added later), kept whole including `type` and `subtype`.
    Unknown(Map<String, Value>),
}

/// `system/init`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SystemInit {
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// The working directory.
    pub cwd: String,
    /// The main model.
    pub model: String,
    /// The tools offered to the model.
    pub tools: Vec<String>,
    /// MCP servers and their connection status.
    pub mcp_servers: Vec<McpServerStatus>,
    /// The permission mode in effect.
    #[serde(rename = "permissionMode")]
    pub permission_mode: PermissionMode,
    /// Where the API key came from (`none`, `ANTHROPIC_API_KEY`, ...).
    #[serde(rename = "apiKeySource")]
    pub api_key_source: String,
    /// The Claude Code version.
    pub claude_code_version: String,
    /// Slash commands available in the session.
    pub slash_commands: Vec<String>,
    /// The output style.
    pub output_style: String,
    /// Skills available in the session.
    pub skills: Vec<String>,
    /// Plugins loaded in the session.
    pub plugins: Vec<Value>,
    /// Protocol capabilities, for feature detection. An open set.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub capabilities: Option<Vec<String>>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// One entry of `system/init`'s `mcp_servers`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpServerStatus {
    /// The server's name.
    pub name: String,
    /// Its connection status (an open set: `connected`, `failed`, ...).
    pub status: String,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `system/api_retry`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApiRetry {
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// Other members (attempt, delay, error).
    #[serde(flatten)]
    pub extra: Extra,
}

/// `system/compact_boundary`: Claude Code replaced the conversation so far
/// with a summary, on `/compact` or automatically near the context limit.
///
/// The shape is the Agent SDK's `SDKCompactBoundaryMessage`. 2.1.322 sent
/// it under a stub model once its window was configured (MVP 1 line 2.4;
/// admission check `5.compaction` drives it), with more members in
/// `compact_metadata`, but no codec fixture records it yet. So beyond the
/// ids every member may be absent or null, and anything else is kept in
/// `extra`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompactBoundary {
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// What triggered the compaction, and how large the context was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_metadata: Option<CompactMetadata>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `compact_boundary`'s `compact_metadata`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompactMetadata {
    /// `manual` (`/compact`) or `auto`. An open set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    /// The context's size in tokens before the compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_tokens: Option<u64>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `assistant`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessage {
    /// The model's message.
    pub message: AssistantBody,
    /// The `tool_use` id of the subagent call this belongs to; null for the
    /// main conversation.
    #[serde(deserialize_with = "mitzo_protocol_support::tagged::nullable")]
    pub parent_tool_use_id: Option<String>,
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// Set when Claude Code reports a failed model request as this message
    /// (`authentication_failed`, `invalid_request`, ...). An open set.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub error: Option<String>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// The Messages API message inside an [`AssistantMessage`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssistantBody {
    /// The API's message id.
    pub id: String,
    /// The model that answered.
    pub model: String,
    /// Always `assistant`.
    pub role: AssistantRole,
    /// The content blocks.
    pub content: Vec<ContentBlock>,
    /// Why generation stopped; null while a response is still streaming.
    #[serde(deserialize_with = "mitzo_protocol_support::tagged::nullable")]
    pub stop_reason: Option<String>,
    /// Other members (`type`, `usage`, `stop_sequence`, ...).
    #[serde(flatten)]
    pub extra: Extra,
}

/// The `role` of an [`AssistantBody`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssistantRole {
    /// `assistant`.
    Assistant,
}

/// `user` on standard output: a turn Claude Code recorded with the user role,
/// usually tool results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    /// The message.
    pub message: UserBody,
    /// The `tool_use` id of the subagent call this belongs to; null for the
    /// main conversation.
    #[serde(deserialize_with = "mitzo_protocol_support::tagged::nullable")]
    pub parent_tool_use_id: Option<String>,
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// Other members, such as `tool_use_result` and `timestamp`.
    #[serde(flatten)]
    pub extra: Extra,
}

/// The Messages API message inside a `user` message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserBody {
    /// Always `user`.
    pub role: UserRole,
    /// The content.
    pub content: MessageContent,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// The `role` of a [`UserBody`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    /// `user`.
    User,
}

/// `result`: the end of a turn. Exactly one per turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResultMessage {
    /// How the turn ended.
    pub subtype: ResultSubtype,
    /// True when the turn ended in an error.
    pub is_error: bool,
    /// Wall time of the turn, in milliseconds.
    pub duration_ms: u64,
    /// Time spent in model requests, in milliseconds.
    pub duration_api_ms: u64,
    /// Model round trips in the turn.
    pub num_turns: u64,
    /// The final text: the answer, or the error text when `is_error` is set.
    /// Present on `success` only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub result: Option<String>,
    /// Error descriptions. Present on the `error_*` subtypes only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub errors: Option<Vec<String>>,
    /// The last model response's stop reason, or null.
    #[serde(deserialize_with = "mitzo_protocol_support::tagged::nullable")]
    pub stop_reason: Option<String>,
    /// Estimated cost so far, in US dollars. Not a billing statement. Kept as
    /// a JSON number so that an integer `0` stays an integer when encoded.
    pub total_cost_usd: serde_json::Number,
    /// Token usage of the turn.
    pub usage: Map<String, Value>,
    /// Tool calls the permission check refused during the turn.
    pub permission_denials: Vec<PermissionDenial>,
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// Other members (`modelUsage`, `terminal_reason`, timing, ...).
    #[serde(flatten)]
    pub extra: Extra,
}

/// One entry of a result's `permission_denials`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionDenial {
    /// The tool's name.
    pub tool_name: String,
    /// The refused call's `tool_use` id.
    pub tool_use_id: String,
    /// The refused call's input.
    pub tool_input: Value,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `command_lifecycle`: Claude Code's report on an input the host wrote
/// with a `uuid`. An input with no `uuid` is not reported. On 2.1.322 an
/// input is reported `queued`, then `started`, then `completed` or
/// `cancelled`; a message written while a turn is running is `started`
/// either inside that turn or, after that turn's result, as a turn of its
/// own (see the fixtures' README).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandLifecycle {
    /// The `uuid` the host gave the input.
    pub command_uuid: String,
    /// What has become of it.
    pub state: CommandState,
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `stream_event`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamEvent {
    /// The Messages API stream event, as received.
    pub event: Value,
    /// The `tool_use` id of the subagent call this belongs to, or null.
    #[serde(deserialize_with = "mitzo_protocol_support::tagged::nullable")]
    pub parent_tool_use_id: Option<String>,
    /// The session's id.
    pub session_id: String,
    /// This message's id.
    pub uuid: String,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

impl ResultMessage {
    /// The subtype's own required members: `result` on `success`, `errors`
    /// on the known `error_*` subtypes. Unknown subtypes are not checked.
    fn check(&self) -> Result<(), String> {
        match &self.subtype {
            ResultSubtype::Success if self.result.is_none() => {
                Err("a success result must carry `result`".into())
            }
            ResultSubtype::ErrorDuringExecution
            | ResultSubtype::ErrorMaxTurns
            | ResultSubtype::ErrorMaxBudgetUsd
            | ResultSubtype::ErrorMaxStructuredOutputRetries
                if self.errors.is_none() =>
            {
                Err(format!("a {} result must carry `errors`", self.subtype))
            }
            _ => Ok(()),
        }
    }
}

impl SystemMessage {
    fn from_map(map: Map<String, Value>) -> Result<Self, serde_json::Error> {
        let tags = ["type", "subtype"];
        match tag_of(&map, "subtype") {
            Some("init") => Ok(Self::Init(Box::new(from_fields(map, &tags)?))),
            Some("api_retry") => Ok(Self::ApiRetry(from_fields(map, &tags)?)),
            Some("compact_boundary") => Ok(Self::CompactBoundary(from_fields(map, &tags)?)),
            _ => Ok(Self::Unknown(map)),
        }
    }

    fn to_value(&self) -> Value {
        match self {
            Self::Init(m) => to_tagged(&[("type", "system"), ("subtype", "init")], m),
            Self::ApiRetry(m) => to_tagged(&[("type", "system"), ("subtype", "api_retry")], m),
            Self::CompactBoundary(m) => {
                to_tagged(&[("type", "system"), ("subtype", "compact_boundary")], m)
            }
            Self::Unknown(m) => Value::Object(m.clone()),
        }
    }
}

impl OutputMessage {
    /// Decodes an output message from a JSON value. A known `type` is decoded
    /// strictly; any other object is kept whole.
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        let Value::Object(map) = v else {
            return Err(serde::de::Error::custom(format!(
                "a message must be a JSON object, not {v}"
            )));
        };
        let Some(ty) = tag_of(&map, "type").map(str::to_owned) else {
            return Err(serde::de::Error::custom(
                "a message must have a string `type`",
            ));
        };
        let tags = ["type"];
        Ok(match ty.as_str() {
            "system" => Self::System(SystemMessage::from_map(map)?),
            "assistant" => Self::Assistant(from_fields(map, &tags)?),
            "user" => Self::User(from_fields(map, &tags)?),
            "result" => {
                let r: ResultMessage = from_fields(map, &tags)?;
                r.check().map_err(serde::de::Error::custom)?;
                Self::Result(r)
            }
            "stream_event" => Self::StreamEvent(from_fields(map, &tags)?),
            "control_request" => Self::ControlRequest(from_fields(map, &tags)?),
            "control_response" => Self::ControlResponse(from_fields(map, &tags)?),
            "control_cancel_request" => Self::ControlCancelRequest(from_fields(map, &tags)?),
            "keep_alive" => Self::KeepAlive(from_fields(map, &tags)?),
            "command_lifecycle" => Self::CommandLifecycle(from_fields(map, &tags)?),
            _ => Self::Unknown(map),
        })
    }

    /// Encodes the message as a JSON value.
    pub fn to_value(&self) -> Value {
        match self {
            Self::System(m) => m.to_value(),
            Self::Assistant(m) => to_tagged(&[("type", "assistant")], m),
            Self::User(m) => to_tagged(&[("type", "user")], m),
            Self::Result(m) => to_tagged(&[("type", "result")], m),
            Self::StreamEvent(m) => to_tagged(&[("type", "stream_event")], m),
            Self::ControlRequest(m) => to_tagged(&[("type", "control_request")], m),
            Self::ControlResponse(m) => to_tagged(&[("type", "control_response")], m),
            Self::ControlCancelRequest(m) => to_tagged(&[("type", "control_cancel_request")], m),
            Self::KeepAlive(m) => to_tagged(&[("type", "keep_alive")], m),
            Self::CommandLifecycle(m) => to_tagged(&[("type", "command_lifecycle")], m),
            Self::Unknown(m) => Value::Object(m.clone()),
        }
    }

    /// Encodes the message as one line of JSON, without the newline.
    pub fn encode(&self) -> String {
        self.to_value().to_string()
    }

    /// The message's `type`.
    pub fn message_type(&self) -> &str {
        match self {
            Self::System(_) => "system",
            Self::Assistant(_) => "assistant",
            Self::User(_) => "user",
            Self::Result(_) => "result",
            Self::StreamEvent(_) => "stream_event",
            Self::ControlRequest(_) => "control_request",
            Self::ControlResponse(_) => "control_response",
            Self::ControlCancelRequest(_) => "control_cancel_request",
            Self::KeepAlive(_) => "keep_alive",
            Self::CommandLifecycle(_) => "command_lifecycle",
            Self::Unknown(m) => tag_of(m, "type").unwrap_or_default(),
        }
    }
}

serde_via_value!(OutputMessage);
