//! Codex's lines, for the shared stdio driver.
//!
//! Codex 0.171.0 ignores a line on its input that is not JSON and carries on
//! (`malformed_input` fixture), where Claude Code exits. Either way only a
//! [`Line`] reaches the pipe: a typed [`ClientMessage`] that the codec
//! serialised, that holds no line break, and that decodes back to the same
//! message. A line Codex writes that does not decode is a violation, reported
//! by the driver ([`mitzo_harness::driver::Violation::Undecodable`]).

use mitzo_codex_protocol::{
    ClientMessage, DecodeError, ServerMessage, decode_client, decode_server,
};
use mitzo_harness::driver::{self, Codec};

/// Codex's app-server lines: the host writes [`ClientMessage`]s and Codex
/// writes [`ServerMessage`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexCodec;

impl Codec for CodexCodec {
    type Outgoing = ClientMessage;
    type Incoming = ServerMessage;
    type DecodeError = DecodeError;

    fn encode(msg: &ClientMessage) -> String {
        msg.encode()
    }

    fn decode_outgoing(line: &str) -> Result<ClientMessage, DecodeError> {
        decode_client(line)
    }

    fn decode_incoming(line: &str) -> Result<ServerMessage, DecodeError> {
        decode_server(line)
    }
}

/// One line for Codex's standard input, without its newline.
pub type Line = driver::Line<CodexCodec>;

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_codex_protocol::client::{ClientRequest, TurnStartParams};
    use mitzo_codex_protocol::thread::UserInput;
    use mitzo_codex_protocol::{ErrorResponse, Request, RequestId};

    #[test]
    fn a_typed_message_becomes_one_line() {
        for text in ["a\nb", "c\r\nd", "\u{2028}", "end\n"] {
            let m: ClientMessage = Request::new(
                3,
                ClientRequest::TurnStart(TurnStartParams::new("t", vec![UserInput::text(text)])),
            )
            .into();
            let line = Line::encode(&m).unwrap();
            assert!(!line.as_str().contains(['\n', '\r']), "{line:?}");
            assert_eq!(decode_client(line.as_str()).unwrap(), m);
        }
    }

    #[test]
    fn a_refusal_is_a_line() {
        let m: ClientMessage = ErrorResponse::refuse(RequestId::Integer(0), "no").into();
        assert_eq!(
            Line::encode(&m).unwrap().as_str(),
            r#"{"error":{"code":-32000,"message":"no"},"id":0}"#
        );
    }

    #[test]
    fn a_line_from_codex_that_is_not_json_does_not_decode() {
        assert!(CodexCodec::decode_incoming("this is not json").is_err());
        assert!(CodexCodec::decode_incoming(r#"{"id":1}"#).is_err());
        assert!(CodexCodec::decode_incoming(r#"{"id":1,"result":{}}"#).is_ok());
    }
}
