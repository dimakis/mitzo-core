//! Line decoding with errors that name the failing stage and keep the line.
//!
//! The line and JSON stages and the error type are shared with the other
//! harness codecs ([`mitzo_protocol_support`]); the envelope, a JSON object
//! with a string `type`, is this protocol's own.

use mitzo_protocol_support::{DecodeError, WireMessage, json_kind, parse_line};
use serde_json::Value;

use crate::input::InputMessage;
use crate::output::OutputMessage;

/// Parses one line to a JSON object with a string `type`.
fn envelope(line: &str) -> Result<(Value, String), DecodeError> {
    let v = parse_line(line)?;
    let ty = match &v {
        Value::Object(m) => match m.get("type") {
            Some(Value::String(t)) => t.clone(),
            Some(other) => {
                return Err(DecodeError::envelope(
                    format!("`type` must be a string, not {other}"),
                    line,
                ));
            }
            None => return Err(DecodeError::envelope("no `type` member", line)),
        },
        other => {
            return Err(DecodeError::envelope(
                format!("expected a JSON object, got {}", json_kind(other)),
                line,
            ));
        }
    };
    Ok((v, ty))
}

/// Decodes one line of Claude Code's standard output. A trailing `\n` or
/// `\r\n` is ignored.
///
/// `decode_output(line)?.to_value()` equals the line parsed as JSON: every
/// member survives, typed or in `extra`, and unknown messages are kept whole.
pub fn decode_output(line: &str) -> Result<OutputMessage, DecodeError> {
    let (v, ty) = envelope(line)?;
    OutputMessage::from_value(v).map_err(|e| DecodeError::body(ty, e, line))
}

/// Decodes one line of Claude Code's standard input, as a host wrote it.
pub fn decode_input(line: &str) -> Result<InputMessage, DecodeError> {
    let (v, ty) = envelope(line)?;
    InputMessage::from_value(v).map_err(|e| DecodeError::body(ty, e, line))
}

impl WireMessage for InputMessage {
    fn encode(&self) -> String {
        InputMessage::encode(self)
    }

    fn decode(line: &str) -> Result<Self, DecodeError> {
        decode_input(line)
    }
}

impl WireMessage for OutputMessage {
    fn encode(&self) -> String {
        OutputMessage::encode(self)
    }

    fn decode(line: &str) -> Result<Self, DecodeError> {
        decode_output(line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_protocol_support::DecodeStage;

    #[test]
    fn stages_are_named() {
        let stage = |l: &str| decode_output(l).unwrap_err().stage;
        assert_eq!(stage(""), DecodeStage::Line);
        assert_eq!(stage("  \r\n"), DecodeStage::Line);
        assert_eq!(stage("{"), DecodeStage::Json);
        assert_eq!(stage("[]"), DecodeStage::Envelope);
        assert_eq!(stage("{\"subtype\":\"init\"}"), DecodeStage::Envelope);
        assert_eq!(stage("{\"type\":7}"), DecodeStage::Envelope);
        assert_eq!(
            stage("{\"type\":\"result\"}"),
            DecodeStage::Body {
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

    #[test]
    fn a_typed_input_passes_the_line_check() {
        let line =
            r#"{"request":{"subtype":"interrupt"},"request_id":"r1","type":"control_request"}"#;
        let m = decode_input(line).unwrap();
        assert_eq!(m.checked_line().unwrap(), line);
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
