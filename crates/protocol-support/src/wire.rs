//! A message a host writes to a harness, and the check every line passes
//! before it may be written.

use crate::decode::DecodeError;

/// A message type a codec can write as one line and read back.
///
/// A harness driver writes only lines made by [`WireMessage::checked_line`],
/// so no caller text reaches the harness's input any other way.
pub trait WireMessage: Sized + PartialEq {
    /// The message as one line of JSON, without a line terminator.
    fn encode(&self) -> String;

    /// Reads one line written in this direction.
    fn decode(line: &str) -> Result<Self, DecodeError>;

    /// [`encode`](Self::encode), refusing anything that would not be one
    /// valid line: the text holds no line break and decodes back to the same
    /// message.
    fn checked_line(&self) -> Result<String, LineError> {
        let text = self.encode();
        if text.contains(['\n', '\r']) {
            return Err(LineError::LineBreak);
        }
        match Self::decode(&text) {
            Ok(back) if back == *self => Ok(text),
            Ok(_) => Err(LineError::Differs),
            Err(e) => Err(LineError::Undecodable(e)),
        }
    }
}

/// Why a message cannot be written as a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineError {
    /// The encoding contains a line break.
    LineBreak,
    /// The encoding does not decode.
    Undecodable(DecodeError),
    /// The encoding decodes to a different message.
    Differs,
}

impl std::fmt::Display for LineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LineError::LineBreak => write!(f, "encoded message contains a line break"),
            LineError::Undecodable(e) => write!(f, "encoded message does not decode: {e}"),
            LineError::Differs => write!(f, "encoded message decodes to a different message"),
        }
    }
}

impl std::error::Error for LineError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::parse_line;

    #[derive(Debug, PartialEq)]
    struct Text(String);

    impl WireMessage for Text {
        fn encode(&self) -> String {
            self.0.clone()
        }
        fn decode(line: &str) -> Result<Self, DecodeError> {
            parse_line(line)?;
            Ok(Text(line.trim().to_string()))
        }
    }

    #[test]
    fn only_one_line_that_reads_back_passes() {
        assert_eq!(Text("{}".into()).checked_line(), Ok("{}".into()));
        assert_eq!(
            Text("{}\n{}".into()).checked_line(),
            Err(LineError::LineBreak)
        );
        assert!(matches!(
            Text("{".into()).checked_line(),
            Err(LineError::Undecodable(_))
        ));
        assert_eq!(Text(" {}".into()).checked_line(), Err(LineError::Differs));
    }
}
