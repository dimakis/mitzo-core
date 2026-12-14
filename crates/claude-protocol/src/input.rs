//! Messages a host writes to Claude Code's standard input.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::Extra;
use crate::content::MessageContent;
use crate::control::{
    ControlCancelRequest, ControlRequest, ControlRequestBody, ControlResponse, KeepAlive,
};
use crate::output::{UserBody, UserRole};
use mitzo_protocol_support::serde_via_value;
use mitzo_protocol_support::tagged::{from_fields, tag_of, to_tagged};

/// One line of Claude Code's standard input, tagged by `type`.
#[derive(Clone, Debug, PartialEq)]
pub enum InputMessage {
    /// `user`: a prompt.
    User(UserInput),
    /// `control_request`: the host asks Claude Code something.
    ControlRequest(ControlRequest),
    /// `control_response`: the host answers a Claude Code request.
    ControlResponse(ControlResponse),
    /// `control_cancel_request`: the host withdraws one of its requests.
    ControlCancelRequest(ControlCancelRequest),
    /// `keep_alive`.
    KeepAlive(KeepAlive),
    /// Any other `type` (for example `update_environment_variables`), kept
    /// whole.
    Unknown(Map<String, Value>),
}

/// `user` on standard input: a prompt from the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserInput {
    /// The message.
    pub message: UserBody,
    /// Null for the main conversation.
    #[serde(deserialize_with = "mitzo_protocol_support::tagged::nullable")]
    pub parent_tool_use_id: Option<String>,
    /// The session's id; Claude Code fills in its own when this is empty.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub session_id: Option<String>,
    /// The host's id for this message, echoed on the turn's result as
    /// `user_message_uuid`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub uuid: Option<String>,
    /// Other members (`priority`, `origin`, ...).
    #[serde(flatten)]
    pub extra: Extra,
}

impl UserInput {
    /// A prompt with the given content for the main conversation.
    pub fn new(content: MessageContent) -> Self {
        Self {
            message: UserBody {
                role: UserRole::User,
                content,
                extra: Extra::new(),
            },
            parent_tool_use_id: None,
            session_id: None,
            uuid: None,
            extra: Extra::new(),
        }
    }
}

impl InputMessage {
    /// Decodes an input message from a JSON value. A known `type` is decoded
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
            "user" => Self::User(from_fields(map, &tags)?),
            "control_request" => Self::ControlRequest(from_fields(map, &tags)?),
            "control_response" => Self::ControlResponse(from_fields(map, &tags)?),
            "control_cancel_request" => Self::ControlCancelRequest(from_fields(map, &tags)?),
            "keep_alive" => Self::KeepAlive(from_fields(map, &tags)?),
            _ => Self::Unknown(map),
        })
    }

    /// Encodes the message as a JSON value.
    pub fn to_value(&self) -> Value {
        match self {
            Self::User(m) => to_tagged(&[("type", "user")], m),
            Self::ControlRequest(m) => to_tagged(&[("type", "control_request")], m),
            Self::ControlResponse(m) => to_tagged(&[("type", "control_response")], m),
            Self::ControlCancelRequest(m) => to_tagged(&[("type", "control_cancel_request")], m),
            Self::KeepAlive(m) => to_tagged(&[("type", "keep_alive")], m),
            Self::Unknown(m) => Value::Object(m.clone()),
        }
    }

    /// Encodes the message as one line of JSON, without the newline.
    pub fn encode(&self) -> String {
        self.to_value().to_string()
    }

    /// A text prompt for the main conversation.
    pub fn user_text(text: impl Into<String>) -> Self {
        Self::User(UserInput::new(MessageContent::Text(text.into())))
    }

    /// A control request.
    pub fn control(request_id: impl Into<String>, body: ControlRequestBody) -> Self {
        Self::ControlRequest(ControlRequest::new(request_id, body))
    }
}

serde_via_value!(InputMessage);
