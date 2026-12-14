//! Message content: the Messages API's content blocks as Claude Code relays
//! them inside `assistant` and `user` messages.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Extra;
use mitzo_protocol_support::serde_via_value;
use mitzo_protocol_support::tagged::{from_fields, tag_of, to_tagged};

/// A message's `content`: a plain string or a list of blocks.
#[derive(Clone, Debug, PartialEq)]
pub enum MessageContent {
    /// A bare string, as a host usually sends a prompt.
    Text(String),
    /// A list of content blocks.
    Blocks(Vec<ContentBlock>),
}

impl MessageContent {
    /// Decodes content. Anything but a string or an array is an error, and
    /// so is a known block with the wrong shape (with that block's error,
    /// which an untagged enum would hide).
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        match v {
            Value::String(s) => Ok(Self::Text(s)),
            Value::Array(items) => items
                .into_iter()
                .map(ContentBlock::from_value)
                .collect::<Result<_, _>>()
                .map(Self::Blocks),
            other => Err(serde::de::Error::custom(format!(
                "content must be a string or an array of blocks, not {other}"
            ))),
        }
    }

    /// Encodes the content.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Text(s) => Value::String(s.clone()),
            Self::Blocks(b) => Value::Array(b.iter().map(ContentBlock::to_value).collect()),
        }
    }

    /// The blocks, or an empty slice for string content.
    pub fn blocks(&self) -> &[ContentBlock] {
        match self {
            Self::Text(_) => &[],
            Self::Blocks(b) => b,
        }
    }
}

serde_via_value!(MessageContent);

/// One content block. Block types this crate does not type are kept whole in
/// [`ContentBlock::Unknown`].
#[derive(Clone, Debug, PartialEq)]
pub enum ContentBlock {
    /// `{"type":"text"}`.
    Text(TextBlock),
    /// `{"type":"tool_use"}`: the model asks to run a tool.
    ToolUse(ToolUseBlock),
    /// `{"type":"tool_result"}`: a tool's answer, in a `user` message.
    ToolResult(ToolResultBlock),
    /// `{"type":"thinking"}`.
    Thinking(ThinkingBlock),
    /// Any other block type (image, document, redacted thinking, server
    /// tools, and types added later), or a block with no string `type`.
    Unknown(Value),
}

/// A text block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextBlock {
    /// The text.
    pub text: String,
    /// Other members, such as `citations`.
    #[serde(flatten)]
    pub extra: Extra,
}

/// A tool call requested by the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolUseBlock {
    /// The call's id, which its `tool_result` echoes.
    pub id: String,
    /// The tool's name.
    pub name: String,
    /// The tool's input, as the model wrote it.
    pub input: Value,
    /// Other members, such as `caller`.
    #[serde(flatten)]
    pub extra: Extra,
}

/// A tool's answer to a [`ToolUseBlock`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolResultBlock {
    /// The id of the `tool_use` this answers.
    pub tool_use_id: String,
    /// The answer: a string or a list of blocks. The Messages API allows it
    /// to be absent.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub content: Option<MessageContent>,
    /// True when the tool failed or the call was refused.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "mitzo_protocol_support::tagged::present"
    )]
    pub is_error: Option<bool>,
    /// Other members.
    #[serde(flatten)]
    pub extra: Extra,
}

/// A thinking block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThinkingBlock {
    /// The thinking text (may be empty when the API omits it).
    pub thinking: String,
    /// Other members, such as `signature`.
    #[serde(flatten)]
    pub extra: Extra,
}

impl ContentBlock {
    const TAG: &'static str = "type";

    /// Decodes a block: strictly for a known type, whole for any other.
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        let Value::Object(map) = v else {
            return Ok(Self::Unknown(v));
        };
        let tag = tag_of(&map, Self::TAG).map(str::to_owned);
        let tags = [Self::TAG];
        Ok(match tag.as_deref() {
            Some("text") => Self::Text(from_fields(map, &tags)?),
            Some("tool_use") => Self::ToolUse(from_fields(map, &tags)?),
            Some("tool_result") => Self::ToolResult(from_fields(map, &tags)?),
            Some("thinking") => Self::Thinking(from_fields(map, &tags)?),
            _ => Self::Unknown(Value::Object(map)),
        })
    }

    /// Encodes the block.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Text(b) => to_tagged(&[(Self::TAG, "text")], b),
            Self::ToolUse(b) => to_tagged(&[(Self::TAG, "tool_use")], b),
            Self::ToolResult(b) => to_tagged(&[(Self::TAG, "tool_result")], b),
            Self::Thinking(b) => to_tagged(&[(Self::TAG, "thinking")], b),
            Self::Unknown(v) => v.clone(),
        }
    }

    /// A text block with no other members.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(TextBlock {
            text: text.into(),
            extra: Extra::new(),
        })
    }
}

serde_via_value!(ContentBlock);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_blocks_are_typed_and_keep_extra_members() {
        let v = json!({"type": "text", "text": "hi", "citations": null});
        let b = ContentBlock::from_value(v.clone()).unwrap();
        let ContentBlock::Text(t) = &b else {
            panic!("{b:?}")
        };
        assert_eq!(t.text, "hi");
        assert_eq!(t.extra.get("citations"), Some(&Value::Null));
        assert_eq!(b.to_value(), v);
    }

    #[test]
    fn unknown_blocks_are_kept_whole() {
        let v = json!({"type": "image", "source": {"type": "base64", "data": "AA=="}});
        let b = ContentBlock::from_value(v.clone()).unwrap();
        assert_eq!(b, ContentBlock::Unknown(v.clone()));
        assert_eq!(b.to_value(), v);
    }

    #[test]
    fn a_known_block_with_the_wrong_shape_is_an_error() {
        assert!(ContentBlock::from_value(json!({"type": "tool_use", "name": "Bash"})).is_err());
        assert!(ContentBlock::from_value(json!({"type": "text", "text": 1})).is_err());
    }

    #[test]
    fn tool_result_content_may_be_a_string_or_blocks() {
        for v in [
            json!({"type": "tool_result", "tool_use_id": "t", "content": "ok"}),
            json!({"type": "tool_result", "tool_use_id": "t", "content": [{"type": "text", "text": "ok"}], "is_error": false}),
            json!({"type": "tool_result", "tool_use_id": "t"}),
        ] {
            assert_eq!(ContentBlock::from_value(v.clone()).unwrap().to_value(), v);
        }
    }
}
