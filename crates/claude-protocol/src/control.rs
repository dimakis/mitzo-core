//! The control protocol: requests and responses that travel on the same
//! stream as the messages, in both directions.
//!
//! Either side may send a `control_request`; the other answers with exactly
//! one `control_response` carrying the same `request_id`, unless the requester
//! withdraws it with a `control_cancel_request`. Requests this crate types:
//!
//! | Subtype | Sent by | Success payload |
//! |---|---|---|
//! | `initialize` | host | [`InitializeResponse`] |
//! | `interrupt` | host | [`InterruptReceipt`] |
//! | `set_permission_mode` | host | [`SetPermissionModeAck`] |
//! | `can_use_tool` | Claude Code | [`PermissionResult`] |
//! | `hook_callback` | Claude Code | [`HookOutput`] |
//!
//! Every other subtype decodes as [`ControlRequestBody::Unknown`]. A response
//! does not say which request it answers except by `request_id`, so its
//! payload stays an object; [`ControlSuccess::payload`] reads it as one of the
//! payload types above once the caller has matched the id.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Extra, PermissionMode};
use mitzo_protocol_support::serde_via_value;
use mitzo_protocol_support::tagged::{from_fields, tag_of, to_tagged};

/// `{"type":"control_request"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlRequest {
    /// Chosen by the sender, unique among its requests in flight.
    pub request_id: String,
    /// What is asked.
    pub request: ControlRequestBody,
    /// Other envelope members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// The `request` of a [`ControlRequest`], tagged by `subtype`.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlRequestBody {
    /// Host to Claude Code: start the control session.
    Initialize(Initialize),
    /// Host to Claude Code: stop the turn under way.
    Interrupt(Interrupt),
    /// Host to Claude Code: change the permission mode.
    SetPermissionMode(SetPermissionMode),
    /// Claude Code to host: may this tool run with this input?
    CanUseTool(CanUseTool),
    /// Claude Code to host: run the host hook registered under this id
    /// (through `initialize`'s `hooks`).
    HookCallback(HookCallback),
    /// Any other subtype, or a body with no string `subtype`, kept whole.
    Unknown(Value),
}

/// `initialize`. All of its members are optional (hooks, SDK MCP servers,
/// agents, system prompt additions and more), so they stay in `extra`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Initialize {
    /// The request's members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `interrupt`. Its members are optional and mostly internal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Interrupt {
    /// The request's members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `set_permission_mode`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetPermissionMode {
    /// The mode to switch to.
    pub mode: PermissionMode,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `can_use_tool`: Claude Code asks the host whether a tool call may run.
/// The host answers with a [`PermissionResult`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanUseTool {
    /// The tool's name.
    pub tool_name: String,
    /// The tool's input.
    pub input: Map<String, Value>,
    /// The id of the `tool_use` block this call came from.
    pub tool_use_id: String,
    /// Permission rule updates the host could offer with an allow.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub permission_suggestions: Option<Vec<Value>>,
    /// The path that made the call need approval, when there is one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub blocked_path: Option<String>,
    /// Human-readable reason the call needs approval. Untrusted text that
    /// may carry ANSI escapes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub decision_reason: Option<String>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `hook_callback`: Claude Code runs a hook the host registered. The host
/// answers with a [`HookOutput`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HookCallback {
    /// The id the host chose when it registered the hook.
    pub callback_id: String,
    /// The hook event's input (for `PreToolUse`: `hook_event_name`,
    /// `tool_name`, `tool_input`, `tool_use_id`, session and paths).
    pub input: Value,
    /// The tool call the event concerns, for tool events.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub tool_use_id: Option<String>,
    /// Other members, such as `deadline_ms`.
    #[serde(flatten)]
    pub extra: Extra,
}

impl ControlRequestBody {
    const TAG: &'static str = "subtype";

    /// Decodes a request body: strictly for a known subtype, whole otherwise.
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        let Value::Object(map) = v else {
            return Err(serde::de::Error::custom(format!(
                "control request body must be an object, not {v}"
            )));
        };
        let tag = tag_of(&map, Self::TAG).map(str::to_owned);
        let tags = [Self::TAG];
        Ok(match tag.as_deref() {
            Some("initialize") => Self::Initialize(from_fields(map, &tags)?),
            Some("interrupt") => Self::Interrupt(from_fields(map, &tags)?),
            Some("set_permission_mode") => Self::SetPermissionMode(from_fields(map, &tags)?),
            Some("can_use_tool") => Self::CanUseTool(from_fields(map, &tags)?),
            Some("hook_callback") => Self::HookCallback(from_fields(map, &tags)?),
            _ => Self::Unknown(Value::Object(map)),
        })
    }

    /// Encodes the body.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Initialize(b) => to_tagged(&[(Self::TAG, "initialize")], b),
            Self::Interrupt(b) => to_tagged(&[(Self::TAG, "interrupt")], b),
            Self::SetPermissionMode(b) => to_tagged(&[(Self::TAG, "set_permission_mode")], b),
            Self::CanUseTool(b) => to_tagged(&[(Self::TAG, "can_use_tool")], b),
            Self::HookCallback(b) => to_tagged(&[(Self::TAG, "hook_callback")], b),
            Self::Unknown(v) => v.clone(),
        }
    }

    /// The body's subtype, if it has one.
    pub fn subtype(&self) -> Option<&str> {
        match self {
            Self::Initialize(_) => Some("initialize"),
            Self::Interrupt(_) => Some("interrupt"),
            Self::SetPermissionMode(_) => Some("set_permission_mode"),
            Self::CanUseTool(_) => Some("can_use_tool"),
            Self::HookCallback(_) => Some("hook_callback"),
            Self::Unknown(v) => v.get(Self::TAG).and_then(Value::as_str),
        }
    }
}

serde_via_value!(ControlRequestBody);

impl ControlRequest {
    /// A request with no other envelope members.
    pub fn new(request_id: impl Into<String>, request: ControlRequestBody) -> Self {
        Self {
            request_id: request_id.into(),
            request,
            extra: Extra::new(),
        }
    }
}

/// `{"type":"control_response"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlResponse {
    /// The answer.
    pub response: ControlResponseBody,
    /// Other envelope members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// The `response` of a [`ControlResponse`]: `success` or `error`, a closed
/// set. Any other subtype is a decoding error.
#[derive(Clone, Debug, PartialEq)]
pub enum ControlResponseBody {
    /// The request was handled.
    Success(ControlSuccess),
    /// The request failed or was refused.
    Error(ControlError),
}

/// A `success` answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlSuccess {
    /// The id of the request this answers.
    pub request_id: String,
    /// The payload, shaped by the answered request's subtype; absent for
    /// requests that are only acknowledged.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub response: Option<Map<String, Value>>,
    /// Other members, such as `pending_permission_requests` on an
    /// `initialize` answer.
    #[serde(flatten)]
    pub extra: Extra,
}

/// An `error` answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlError {
    /// The id of the request this answers.
    pub request_id: String,
    /// Human-readable description of the failure.
    pub error: String,
    /// Other members, such as `error_code`.
    #[serde(flatten)]
    pub extra: Extra,
}

impl ControlResponseBody {
    const TAG: &'static str = "subtype";

    /// Decodes a response body. Only `success` and `error` are accepted.
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        let Value::Object(map) = v else {
            return Err(serde::de::Error::custom(format!(
                "control response body must be an object, not {v}"
            )));
        };
        let tags = [Self::TAG];
        match tag_of(&map, Self::TAG) {
            Some("success") => Ok(Self::Success(from_fields(map, &tags)?)),
            Some("error") => Ok(Self::Error(from_fields(map, &tags)?)),
            other => Err(serde::de::Error::custom(format!(
                "control response subtype must be \"success\" or \"error\", not {other:?}"
            ))),
        }
    }

    /// Encodes the body.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Success(b) => to_tagged(&[(Self::TAG, "success")], b),
            Self::Error(b) => to_tagged(&[(Self::TAG, "error")], b),
        }
    }

    /// The id of the request this answers.
    pub fn request_id(&self) -> &str {
        match self {
            Self::Success(b) => &b.request_id,
            Self::Error(b) => &b.request_id,
        }
    }
}

serde_via_value!(ControlResponseBody);

impl ControlResponse {
    /// A success answer carrying `payload`.
    pub fn success(request_id: impl Into<String>, payload: Option<Map<String, Value>>) -> Self {
        Self {
            response: ControlResponseBody::Success(ControlSuccess {
                request_id: request_id.into(),
                response: payload,
                extra: Extra::new(),
            }),
            extra: Extra::new(),
        }
    }

    /// An error answer.
    pub fn error(request_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            response: ControlResponseBody::Error(ControlError {
                request_id: request_id.into(),
                error: error.into(),
                extra: Extra::new(),
            }),
            extra: Extra::new(),
        }
    }

    /// The answer to a `can_use_tool` request.
    pub fn permission(request_id: impl Into<String>, result: &PermissionResult) -> Self {
        let Value::Object(payload) = result.to_value() else {
            unreachable!("a permission result always encodes as an object")
        };
        Self::success(request_id, Some(payload))
    }

    /// The answer to a `hook_callback` request.
    pub fn hook(request_id: impl Into<String>, output: &HookOutput) -> Self {
        let Ok(Value::Object(payload)) = serde_json::to_value(output) else {
            unreachable!("a hook output always encodes as an object")
        };
        Self::success(request_id, Some(payload))
    }
}

impl ControlSuccess {
    /// Reads the payload as `T`. An absent payload reads as `{}`.
    pub fn payload<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_value(Value::Object(self.response.clone().unwrap_or_default()))
    }
}

/// `{"type":"control_cancel_request"}`: the sender no longer needs the answer
/// to one of its own requests. There is no reply to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlCancelRequest {
    /// The id of the request being withdrawn.
    pub request_id: String,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `{"type":"keep_alive"}`: a heartbeat either side may send; receivers
/// ignore it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeepAlive {
    /// Other members (for example `startup_mark`).
    #[serde(flatten)]
    pub extra: Extra,
}

/// The host's answer to `can_use_tool`, tagged by `behavior`: `allow` or
/// `deny`, a closed set.
#[derive(Clone, Debug, PartialEq)]
pub enum PermissionResult {
    /// Run the tool.
    Allow(Allow),
    /// Do not run the tool.
    Deny(Deny),
}

/// `{"behavior":"allow"}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Allow {
    /// Replaces the tool's input when present.
    #[serde(
        rename = "updatedInput",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub updated_input: Option<Map<String, Value>>,
    /// Permission rule updates to apply with the call.
    #[serde(
        rename = "updatedPermissions",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub updated_permissions: Option<Vec<Value>>,
    /// Other members, such as `toolUseID` and `decisionClassification`.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `{"behavior":"deny"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deny {
    /// Why, shown to the model as the tool's error.
    pub message: String,
    /// True to also stop the turn.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub interrupt: Option<bool>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

impl PermissionResult {
    const TAG: &'static str = "behavior";

    /// Decodes a permission answer. Only `allow` and `deny` are accepted.
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        let Value::Object(map) = v else {
            return Err(serde::de::Error::custom(format!(
                "permission result must be an object, not {v}"
            )));
        };
        let tags = [Self::TAG];
        match tag_of(&map, Self::TAG) {
            Some("allow") => Ok(Self::Allow(from_fields(map, &tags)?)),
            Some("deny") => Ok(Self::Deny(from_fields(map, &tags)?)),
            other => Err(serde::de::Error::custom(format!(
                "permission behavior must be \"allow\" or \"deny\", not {other:?}"
            ))),
        }
    }

    /// Encodes the answer.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Allow(b) => to_tagged(&[(Self::TAG, "allow")], b),
            Self::Deny(b) => to_tagged(&[(Self::TAG, "deny")], b),
        }
    }
}

serde_via_value!(PermissionResult);

/// Success payload of `hook_callback`: the hook's output.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HookOutput {
    /// Output specific to the hook event.
    #[serde(
        rename = "hookSpecificOutput",
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub hook_specific_output: Option<HookSpecificOutput>,
    /// Other members (`continue`, `decision`, `reason`, `systemMessage`, ...).
    #[serde(flatten)]
    pub extra: Extra,
}

/// `hookSpecificOutput`, tagged by `hookEventName`. Events other than
/// `PreToolUse` are kept whole.
#[derive(Clone, Debug, PartialEq)]
pub enum HookSpecificOutput {
    /// `PreToolUse`: the hook's decision on a tool call.
    PreToolUse(PreToolUseOutput),
    /// Any other event, kept whole.
    Unknown(Value),
}

/// A `PreToolUse` hook's decision.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreToolUseOutput {
    /// Allow, deny, ask the person, or defer.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub permission_decision: Option<HookPermissionDecision>,
    /// Why; for a deny, shown to the model.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub permission_decision_reason: Option<String>,
    /// Replaces the tool's input when present.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub updated_input: Option<Map<String, Value>>,
    /// Other members, such as `additionalContext`.
    #[serde(flatten)]
    pub extra: Extra,
}

/// `permissionDecision`: a closed set in 2.1.322.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HookPermissionDecision {
    /// Run the tool without asking.
    Allow,
    /// Do not run the tool.
    Deny,
    /// Ask the person (through `can_use_tool` when the host handles prompts).
    Ask,
    /// Leave the decision to the next check.
    Defer,
}

impl HookSpecificOutput {
    const TAG: &'static str = "hookEventName";

    /// Decodes the output: strictly for `PreToolUse`, whole otherwise.
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        let Value::Object(map) = v else {
            return Ok(Self::Unknown(v));
        };
        if tag_of(&map, Self::TAG) == Some("PreToolUse") {
            return Ok(Self::PreToolUse(from_fields(map, &[Self::TAG])?));
        }
        Ok(Self::Unknown(Value::Object(map)))
    }

    /// Encodes the output.
    pub fn to_value(&self) -> Value {
        match self {
            Self::PreToolUse(o) => to_tagged(&[(Self::TAG, "PreToolUse")], o),
            Self::Unknown(v) => v.clone(),
        }
    }
}

serde_via_value!(HookSpecificOutput);

impl HookOutput {
    /// A `PreToolUse` decision with nothing else.
    pub fn pre_tool_use(decision: HookPermissionDecision, reason: Option<String>) -> Self {
        Self {
            hook_specific_output: Some(HookSpecificOutput::PreToolUse(PreToolUseOutput {
                permission_decision: Some(decision),
                permission_decision_reason: reason,
                ..PreToolUseOutput::default()
            })),
            extra: Extra::new(),
        }
    }
}

/// Success payload of `initialize`. Most members describe the session's
/// commands, agents, models and account, and stay in `extra`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InitializeResponse {
    /// The session's slash commands.
    pub commands: Vec<Value>,
    /// The id of the Claude Code process.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub pid: Option<u32>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// Success payload of `interrupt`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InterruptReceipt {
    /// Uuids of queued user messages that survive the interrupt. Absent from
    /// CLIs that predate the `interrupt_receipt_v1` capability.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub still_queued: Option<Vec<String>>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// Success payload of `set_permission_mode`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SetPermissionModeAck {
    /// The mode now in effect.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub mode: Option<PermissionMode>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_request_subtypes_are_kept_whole() {
        let v =
            json!({"subtype": "mcp_message", "server_name": "s", "message": {"jsonrpc": "2.0"}});
        let b = ControlRequestBody::from_value(v.clone()).unwrap();
        assert!(matches!(b, ControlRequestBody::Unknown(_)));
        assert_eq!(b.subtype(), Some("mcp_message"));
        assert_eq!(b.to_value(), v);
    }

    #[test]
    fn response_subtypes_are_a_closed_set() {
        let e = ControlResponseBody::from_value(json!({"subtype": "maybe", "request_id": "r"}))
            .unwrap_err();
        assert!(e.to_string().contains("\"maybe\""), "{e}");
        assert!(
            ControlResponseBody::from_value(json!({"subtype": "error", "request_id": "r"}))
                .is_err()
        );
    }

    #[test]
    fn permission_answers_round_trip() {
        for v in [
            json!({"behavior": "allow", "updatedInput": {"command": "ls"}}),
            json!({"behavior": "allow"}),
            json!({"behavior": "deny", "message": "no", "interrupt": true}),
            json!({"behavior": "deny", "message": "no", "toolUseID": "t"}),
        ] {
            assert_eq!(
                PermissionResult::from_value(v.clone()).unwrap().to_value(),
                v
            );
        }
        assert!(PermissionResult::from_value(json!({"behavior": "ask"})).is_err());
        assert!(PermissionResult::from_value(json!({"behavior": "deny"})).is_err());
    }

    #[test]
    fn a_permission_answer_is_a_success_response() {
        let r = ControlResponse::permission(
            "req-1",
            &PermissionResult::Deny(Deny {
                message: "not now".into(),
                interrupt: None,
                extra: Extra::new(),
            }),
        );
        assert_eq!(
            serde_json::to_value(&r).unwrap(),
            json!({"response": {"subtype": "success", "request_id": "req-1",
                "response": {"behavior": "deny", "message": "not now"}}})
        );
    }

    #[test]
    fn hook_outputs_round_trip_and_decisions_are_closed() {
        let r = ControlResponse::hook(
            "h",
            &HookOutput::pre_tool_use(HookPermissionDecision::Deny, Some("no".into())),
        );
        let ControlResponseBody::Success(s) = &r.response else {
            panic!()
        };
        assert_eq!(
            Value::Object(s.response.clone().unwrap()),
            json!({"hookSpecificOutput": {"hookEventName": "PreToolUse",
                "permissionDecision": "deny", "permissionDecisionReason": "no"}})
        );
        let out: HookOutput = s.payload().unwrap();
        assert_eq!(
            serde_json::to_value(&out).unwrap()["hookSpecificOutput"]["permissionDecision"],
            "deny"
        );
        let other = json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "x": 1}, "continue": true});
        let out: HookOutput = serde_json::from_value(other.clone()).unwrap();
        assert_eq!(serde_json::to_value(&out).unwrap(), other);
        let bad = json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "maybe"}});
        assert!(serde_json::from_value::<HookOutput>(bad).is_err());
    }

    #[test]
    fn payloads_read_as_their_types() {
        let ControlResponseBody::Success(s) = ControlResponseBody::from_value(
            json!({"subtype": "success", "request_id": "r", "response": {"mode": "plan"}}),
        )
        .unwrap() else {
            panic!()
        };
        let ack: SetPermissionModeAck = s.payload().unwrap();
        assert_eq!(ack.mode, Some(PermissionMode::Plan));
        let ControlResponseBody::Success(s) =
            ControlResponseBody::from_value(json!({"subtype": "success", "request_id": "r"}))
                .unwrap()
        else {
            panic!()
        };
        let receipt: InterruptReceipt = s.payload().unwrap();
        assert_eq!(receipt.still_queued, None);
    }
}
