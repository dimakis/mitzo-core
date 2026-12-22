//! Claude Code's lines: the bounded reader and writer of
//! [`mitzo_harness::driver`], over the Claude codec.
//!
//! Claude Code 2.1.322 ends the process on any line of standard input that is
//! not JSON. So the only thing the writer accepts is a [`Line`], and a `Line`
//! can only be made from a typed [`InputMessage`]: it is serialised by the
//! codec, checked to hold no line break, and decoded back to the same message
//! before it can be written. No caller text reaches the pipe any other way.

use mitzo_claude_protocol::{
    DecodeError, InputMessage, OutputMessage, decode_input, decode_output,
};
use mitzo_harness::driver::{self, Codec};

/// Claude Code's stream-json lines, for [`mitzo_harness::driver`]: the host
/// writes [`InputMessage`]s and Claude Code writes [`OutputMessage`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClaudeCodec;

impl Codec for ClaudeCodec {
    type Outgoing = InputMessage;
    type Incoming = OutputMessage;
    type DecodeError = DecodeError;

    fn encode(msg: &InputMessage) -> String {
        msg.encode()
    }

    fn decode_outgoing(line: &str) -> Result<InputMessage, DecodeError> {
        decode_input(line)
    }

    fn decode_incoming(line: &str) -> Result<OutputMessage, DecodeError> {
        decode_output(line)
    }
}

/// One line for Claude Code's standard input, without its newline: a single
/// JSON object that decodes back to the message it was made from.
pub type Line = driver::Line<ClaudeCodec>;

// The names the unit tests below were written against, from when the reader
// and writer lived here. They now live in the driver; the tests still check
// them over the Claude codec.
#[cfg(test)]
use mitzo_harness::driver::{LineRead, Violation, WriteError, Writer, read_line};
#[cfg(test)]
use std::io::{self, BufReader, Read};
#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
type Inbound = driver::Inbound<ClaudeCodec>;

#[cfg(test)]
fn spawn_reader(
    stdout: Box<dyn Read + Send>,
    max_line: usize,
    capacity: usize,
) -> std::sync::mpsc::Receiver<Inbound> {
    driver::spawn_reader::<ClaudeCodec>(stdout, max_line, capacity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_claude_protocol::content::MessageContent;
    use mitzo_claude_protocol::input::UserInput;
    use serde_json::{Map, Value, json};

    #[test]
    fn lines_never_carry_a_line_break() {
        for text in ["a\nb", "c\r\nd", "\u{2028}", "end\n", "\0"] {
            let line = Line::encode(&InputMessage::user_text(text)).unwrap();
            assert!(!line.as_str().contains(['\n', '\r']), "{line:?}");
            assert_eq!(
                decode_input(line.as_str()).unwrap(),
                InputMessage::user_text(text)
            );
        }
    }

    #[test]
    fn arbitrary_members_still_make_one_object_per_line() {
        let mut extra = Map::new();
        extra.insert("weird\nkey".into(), json!({"x": [1.5e300, "\r", null]}));
        let mut u = UserInput::new(MessageContent::Text("hi".into()));
        u.extra = extra;
        let line = Line::encode(&InputMessage::User(u)).unwrap();
        assert!(!line.as_str().contains('\n'));
        assert!(
            serde_json::from_str::<Value>(line.as_str())
                .unwrap()
                .is_object()
        );
    }

    fn lines(input: &[u8], max: usize) -> Vec<Result<String, &'static str>> {
        let mut r = io::Cursor::new(input.to_vec());
        let mut out = vec![];
        let mut buf = vec![];
        loop {
            buf.clear();
            match read_line(&mut r, &mut buf, max).unwrap() {
                LineRead::Eof => return out,
                LineRead::Line => out.push(Ok(String::from_utf8(buf.clone()).unwrap())),
                LineRead::TooLong => out.push(Err("too long")),
            }
        }
    }

    #[test]
    fn reading_is_bounded() {
        assert_eq!(
            lines(b"ab\ncd\nlast", 4),
            vec![Ok("ab".into()), Ok("cd".into()), Ok("last".into())]
        );
        assert_eq!(
            lines(b"abcdef\nok\n", 4),
            vec![Err("too long"), Ok("ok".into())]
        );
        assert_eq!(lines(b"abcd\n", 4), vec![Ok("abcd".into())]);
    }

    #[test]
    fn the_reader_reports_violations_and_end_of_file() {
        let out = b"{\"type\":\"keep_alive\"}\n\nnot json\n{\"type\":\"keep_alive\"}\n";
        let rx = spawn_reader(Box::new(io::Cursor::new(out.to_vec())), 1024, 4);
        let got: Vec<Inbound> = rx.iter().collect();
        assert!(matches!(
            got[0],
            Inbound::Message(OutputMessage::KeepAlive(_))
        ));
        assert!(matches!(
            got[1],
            Inbound::Violation(Violation::Undecodable(_))
        ));
        assert!(matches!(
            got[2],
            Inbound::Message(OutputMessage::KeepAlive(_))
        ));
        assert!(matches!(got[3], Inbound::Closed));
        assert_eq!(got.len(), 4);
    }

    #[test]
    fn an_overlong_line_drains_the_rest() {
        let mut out = vec![b'x'; 100];
        out.extend_from_slice(b"\n{\"type\":\"keep_alive\"}\n");
        let rx = spawn_reader(Box::new(io::Cursor::new(out)), 10, 4);
        let got: Vec<Inbound> = rx.iter().collect();
        assert!(matches!(
            got[0],
            Inbound::Violation(Violation::LineTooLong { limit: 10 })
        ));
        assert!(matches!(got[1], Inbound::Closed));
        assert_eq!(got.len(), 2);
    }

    #[test]
    fn the_writer_writes_lines_and_closes() {
        let (r, w) = io::pipe().unwrap();
        let mut writer = Writer::spawn(Box::new(w));
        let line = Line::encode(&InputMessage::user_text("hi")).unwrap();
        writer.write(line.clone(), Duration::from_secs(5)).unwrap();
        writer.close();
        let mut got = String::new();
        BufReader::new(r).read_to_string(&mut got).unwrap();
        assert_eq!(got, format!("{}\n", line.as_str()));
    }

    #[test]
    fn a_blocked_write_times_out() {
        // Nobody reads the pipe, so a large write blocks.
        let (_r, w) = io::pipe().unwrap();
        let writer = Writer::spawn(Box::new(w));
        let big = Line::encode(&InputMessage::user_text("x".repeat(1 << 20))).unwrap();
        assert!(matches!(
            writer.write(big, Duration::from_millis(200)),
            Err(WriteError::TimedOut)
        ));
        // The writer is still busy, so the next write is refused at once and
        // never queued.
        let small = Line::encode(&InputMessage::user_text("y")).unwrap();
        let t = std::time::Instant::now();
        assert!(matches!(
            writer.write(small, Duration::from_secs(5)),
            Err(WriteError::Busy)
        ));
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn back_to_back_writes_are_never_refused_as_busy() {
        let (r, w) = io::pipe().unwrap();
        let mut writer = Writer::spawn(Box::new(w));
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            BufReader::new(r).read_to_string(&mut s).map(|_| s)
        });
        for i in 0..500 {
            let line = Line::encode(&InputMessage::user_text(format!("{i}"))).unwrap();
            writer.write(line, Duration::from_secs(5)).unwrap();
        }
        writer.close();
        assert_eq!(reader.join().unwrap().unwrap().lines().count(), 500);
    }
}
