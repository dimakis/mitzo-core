//! The one decode error every harness codec returns, and the line handling
//! that comes before a codec looks at a message's envelope.

use serde_json::Value;

/// Where decoding a line failed. The set is small and shared, so a driver
/// can report a violation without knowing which harness sent the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeStage {
    /// The line is empty or only whitespace.
    Line,
    /// The line is not valid JSON.
    Json,
    /// The JSON is not a message of the protocol at all: not an object, or
    /// without the members that say what kind of message it is. Each codec
    /// says which members those are.
    Envelope,
    /// A message of a known kind does not have that kind's shape.
    Body {
        /// The kind the envelope named: the `type` of a stream-json message,
        /// or the method of a JSON-RPC message.
        message_type: String,
    },
}

/// A line that could not be decoded. The line is kept, so a caller can
/// record exactly what arrived; its `Debug` output hides credentials in it
/// (see [`crate::redact::redact_line`]), and `Display` does not show it.
#[derive(Clone, PartialEq, Eq)]
pub struct DecodeError {
    /// Where decoding failed.
    pub stage: DecodeStage,
    /// What was wrong.
    pub detail: String,
    /// The line as given, without its line terminator.
    pub line: String,
}

impl std::fmt::Debug for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodeError")
            .field("stage", &self.stage)
            .field("detail", &self.detail)
            .field("line", &crate::redact::redact_line(&self.line))
            .finish()
    }
}

impl DecodeError {
    /// An error at `stage` for `line` (its terminator is removed).
    pub fn new(stage: DecodeStage, detail: impl Into<String>, line: &str) -> Self {
        DecodeError {
            stage,
            detail: detail.into(),
            line: strip_terminator(line).to_string(),
        }
    }

    /// A [`DecodeStage::Envelope`] error.
    pub fn envelope(detail: impl Into<String>, line: &str) -> Self {
        Self::new(DecodeStage::Envelope, detail, line)
    }

    /// A [`DecodeStage::Body`] error for a message of kind `message_type`.
    pub fn body(message_type: impl Into<String>, e: impl std::fmt::Display, line: &str) -> Self {
        Self::new(
            DecodeStage::Body {
                message_type: message_type.into(),
            },
            e.to_string(),
            line,
        )
    }
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.stage {
            DecodeStage::Line => write!(f, "empty line"),
            DecodeStage::Json => write!(f, "invalid JSON: {}", self.detail),
            DecodeStage::Envelope => write!(f, "not a protocol message: {}", self.detail),
            DecodeStage::Body { message_type } => {
                write!(f, "malformed `{message_type}` message: {}", self.detail)
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// `line` without one trailing `\n` or `\r\n`.
pub fn strip_terminator(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// Parses one line to JSON: the [`DecodeStage::Line`] and
/// [`DecodeStage::Json`] stages every codec shares. A trailing `\n` or `\r\n`
/// is ignored. The codec then classifies the value's envelope.
pub fn parse_line(line: &str) -> Result<Value, DecodeError> {
    let text = strip_terminator(line);
    // The error gets the line as given: `DecodeError::new` removes the one
    // terminator itself, and any further `\r` or `\n` is part of the line.
    if text.trim().is_empty() {
        return Err(DecodeError::new(DecodeStage::Line, "", line));
    }
    serde_json::from_str(text).map_err(|e| DecodeError::new(DecodeStage::Json, e.to_string(), line))
}

/// The JSON type of `v`, for messages such as "expected a JSON object, got
/// an array".
pub fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_json_stages() {
        assert_eq!(parse_line("").unwrap_err().stage, DecodeStage::Line);
        assert_eq!(parse_line("  \r\n").unwrap_err().stage, DecodeStage::Line);
        let e = parse_line("{\r\n").unwrap_err();
        assert_eq!(e.stage, DecodeStage::Json);
        assert_eq!(e.line, "{");
        assert_eq!(parse_line("[1]\n").unwrap(), serde_json::json!([1]));
    }

    #[test]
    fn only_one_terminator_is_removed_from_the_kept_line() {
        assert_eq!(parse_line("{\r\r\n").unwrap_err().line, "{\r");
        assert_eq!(parse_line("{\n\n").unwrap_err().line, "{\n");
        assert_eq!(parse_line("\n\n").unwrap_err().line, "\n");
        assert_eq!(parse_line("\r\n").unwrap_err().line, "");
    }

    #[test]
    fn display_names_the_stage() {
        let e = DecodeError::body("result", "missing field `x`", "{}\n");
        assert_eq!(e.line, "{}");
        assert_eq!(
            e.to_string(),
            "malformed `result` message: missing field `x`"
        );
        assert!(
            DecodeError::envelope("no `type` member", "{}")
                .to_string()
                .starts_with("not a protocol message")
        );
    }
}
