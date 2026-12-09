//! Line decoding with errors that name the failing stage and keep the line.

use serde_json::Value;

use crate::input::InputMessage;
use crate::output::OutputMessage;

/// Where decoding a line failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeStage {
    /// The line is empty or only whitespace.
    Empty,
    /// The line is not valid JSON.
    Json,
    /// The JSON is not an object with a string `type`.
    Envelope,
    /// A message of a known `type` does not have that type's shape.
    Shape {
        /// The message's `type`.
        message_type: String,
    },
}

/// A line that could not be decoded. The line is kept, so a caller can
/// record exactly what arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    /// Where decoding failed.
    pub stage: DecodeStage,
    /// What was wrong.
    pub detail: String,
    /// The line as given, without its line terminator.
    pub line: String,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.stage {
            DecodeStage::Empty => write!(f, "empty line"),
            DecodeStage::Json => write!(f, "invalid JSON: {}", self.detail),
            DecodeStage::Envelope => write!(f, "not a protocol message: {}", self.detail),
            DecodeStage::Shape { message_type } => {
                write!(f, "malformed `{message_type}` message: {}", self.detail)
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// Parses one line to a JSON object with a string `type`.
fn envelope(line: &str) -> Result<(Value, String), DecodeError> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    let err = |stage, detail: String| DecodeError {
        stage,
        detail,
        line: line.to_string(),
    };
    if line.trim().is_empty() {
        return Err(err(DecodeStage::Empty, String::new()));
    }
    let v: Value = serde_json::from_str(line).map_err(|e| err(DecodeStage::Json, e.to_string()))?;
    let ty = match &v {
        Value::Object(m) => match m.get("type") {
            Some(Value::String(t)) => t.clone(),
            Some(other) => {
                return Err(err(
                    DecodeStage::Envelope,
                    format!("`type` must be a string, not {other}"),
                ));
            }
            None => return Err(err(DecodeStage::Envelope, "no `type` member".into())),
        },
        other => {
            return Err(err(
                DecodeStage::Envelope,
                format!("expected a JSON object, got {}", kind(other)),
            ));
        }
    };
    Ok((v, ty))
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn shape(line: &str, ty: String, e: serde_json::Error) -> DecodeError {
    let line = line.strip_suffix('\n').unwrap_or(line);
    DecodeError {
        stage: DecodeStage::Shape { message_type: ty },
        detail: e.to_string(),
        line: line.strip_suffix('\r').unwrap_or(line).to_string(),
    }
}

/// Decodes one line of Claude Code's standard output. A trailing `\n` or
/// `\r\n` is ignored.
///
/// `decode_output(line)?.to_value()` equals the line parsed as JSON: every
/// member survives, typed or in `extra`, and unknown messages are kept whole.
pub fn decode_output(line: &str) -> Result<OutputMessage, DecodeError> {
    let (v, ty) = envelope(line)?;
    OutputMessage::from_value(v).map_err(|e| shape(line, ty, e))
}

/// Decodes one line of Claude Code's standard input, as a host wrote it.
pub fn decode_input(line: &str) -> Result<InputMessage, DecodeError> {
    let (v, ty) = envelope(line)?;
    InputMessage::from_value(v).map_err(|e| shape(line, ty, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_are_named() {
        let stage = |l: &str| decode_output(l).unwrap_err().stage;
        assert_eq!(stage(""), DecodeStage::Empty);
        assert_eq!(stage("  \r\n"), DecodeStage::Empty);
        assert_eq!(stage("{"), DecodeStage::Json);
        assert_eq!(stage("[]"), DecodeStage::Envelope);
        assert_eq!(stage("{\"subtype\":\"init\"}"), DecodeStage::Envelope);
        assert_eq!(stage("{\"type\":7}"), DecodeStage::Envelope);
        assert_eq!(
            stage("{\"type\":\"result\"}"),
            DecodeStage::Shape {
                message_type: "result".into()
            }
        );
    }

    #[test]
    fn the_line_is_kept_without_its_terminator() {
        let e = decode_input("{\"type\":\"user\"}\r\n").unwrap_err();
        assert_eq!(e.line, "{\"type\":\"user\"}");
        assert!(e.to_string().contains("malformed `user` message"), "{e}");
    }

    /// Claude Code writes keep_alive only while a long control request runs,
    /// or with a startup mark for the Agent SDK's prewarm; the fixtures have
    /// none, so its documented shapes are checked here.
    #[test]
    fn output_keep_alive_decodes_with_and_without_members() {
        for line in [
            r#"{"type":"keep_alive"}"#,
            r#"{"type":"keep_alive","startup_mark":"cli_entry"}"#,
        ] {
            let m = decode_output(line).unwrap();
            assert!(matches!(m, OutputMessage::KeepAlive(_)), "{line}");
            assert_eq!(m.to_value(), serde_json::from_str::<Value>(line).unwrap());
        }
    }

    #[test]
    fn unknown_types_are_kept_whole() {
        let line = r#"{"type":"from_the_future","z":1,"a":[true,null]}"#;
        let v: Value = serde_json::from_str(line).unwrap();
        let m = decode_output(line).unwrap();
        assert_eq!(m.message_type(), "from_the_future");
        assert_eq!(m.to_value(), v);
        let m = decode_input(line).unwrap();
        assert_eq!(m.to_value(), v);
    }
}
