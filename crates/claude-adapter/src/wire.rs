//! The pipes: a writer thread for standard input and a reader thread for
//! standard output, each bounded.
//!
//! Claude Code 2.1.322 ends the process on any line of standard input that is
//! not JSON. So the only thing the writer accepts is a [`Line`], and a `Line`
//! can only be made from a typed [`InputMessage`]: it is serialised by the
//! codec, checked to hold no line break, and decoded back to the same message
//! before it can be written. No caller text reaches the pipe any other way.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::Duration;

use mitzo_claude_protocol::{InputMessage, OutputMessage, decode_input, decode_output};

use crate::events::Violation;

/// One line for Claude Code's standard input, without its newline: a single
/// JSON object that decodes back to the message it was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line(String);

impl Line {
    /// Encodes `msg`, refusing anything that would not be one valid line.
    pub fn encode(msg: &InputMessage) -> Result<Line, String> {
        let text = msg.encode();
        if text.contains(['\n', '\r']) {
            return Err("encoded message contains a line break".into());
        }
        match decode_input(&text) {
            Ok(back) if back == *msg => Ok(Line(text)),
            Ok(_) => Err("encoded message decodes to a different message".into()),
            Err(e) => Err(format!("encoded message does not decode: {e}")),
        }
    }

    /// The line's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a write did not succeed.
#[derive(Debug)]
pub(crate) enum WriteError {
    /// The write failed (for example the process closed its input).
    Failed(String),
    /// The write did not finish within the deadline. It may still finish.
    TimedOut,
    /// An earlier write that timed out is still in progress. Nothing was
    /// queued: this line will never be written.
    Busy,
}

struct WriteJob {
    line: Line,
    done: SyncSender<io::Result<()>>,
}

/// The writer thread. It owns standard input and closes it when the writer
/// is closed or dropped, after any write in progress.
#[derive(Debug)]
pub(crate) struct Writer {
    jobs: Option<SyncSender<WriteJob>>,
    /// Set from a job's hand-off until its write has finished, so a job is
    /// queued only to an idle thread.
    busy: Arc<AtomicBool>,
}

impl std::fmt::Debug for WriteJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteJob")
            .field("line", &self.line)
            .finish()
    }
}

impl Writer {
    pub(crate) fn spawn(mut stdin: Box<dyn Write + Send>) -> Writer {
        // One job at a time: a job is handed over only while `busy` is clear,
        // and the thread clears it before it reports the write's result.
        let (tx, rx) = sync_channel::<WriteJob>(1);
        let busy = Arc::new(AtomicBool::new(false));
        let idle = busy.clone();
        std::thread::spawn(move || {
            for job in rx {
                let r = stdin
                    .write_all(job.line.0.as_bytes())
                    .and_then(|()| stdin.write_all(b"\n"))
                    .and_then(|()| stdin.flush());
                idle.store(false, Ordering::SeqCst);
                // The caller may have stopped waiting; that is its timeout.
                let _ = job.done.send(r);
            }
            drop(stdin);
        });
        Writer {
            jobs: Some(tx),
            busy,
        }
    }

    /// Writes `line` and its newline, waiting at most `limit`.
    pub(crate) fn write(&self, line: Line, limit: Duration) -> Result<(), WriteError> {
        let Some(jobs) = &self.jobs else {
            return Err(WriteError::Failed("input is closed".into()));
        };
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(WriteError::Busy);
        }
        let (done, wait) = sync_channel(1);
        match jobs.try_send(WriteJob { line, done }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                // Not reachable while `busy` guards the hand-off; refuse
                // rather than queue.
                return Err(WriteError::Busy);
            }
            Err(TrySendError::Disconnected(_)) => {
                self.busy.store(false, Ordering::SeqCst);
                return Err(WriteError::Failed("the writer thread has ended".into()));
            }
        }
        match wait.recv_timeout(limit) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(WriteError::Failed(e.to_string())),
            Err(RecvTimeoutError::Timeout) => Err(WriteError::TimedOut),
            Err(RecvTimeoutError::Disconnected) => {
                Err(WriteError::Failed("the writer thread has ended".into()))
            }
        }
    }

    /// Closes standard input once any write in progress has finished.
    pub(crate) fn close(&mut self) {
        self.jobs = None;
    }
}

/// What the reader thread hands over.
#[derive(Debug)]
pub(crate) enum Inbound {
    Message(OutputMessage),
    Violation(Violation),
    /// End of file.
    Closed,
}

/// Starts the reader thread. It decodes each line of `stdout` and sends it
/// on a channel of `capacity` messages; when the channel is full it stops
/// reading, so Claude Code waits rather than the adapter buffering without
/// bound. A line longer than `max_line` is reported, and the rest of the
/// output is read and discarded so that the process is not left blocked.
pub(crate) fn spawn_reader(
    stdout: Box<dyn Read + Send>,
    max_line: usize,
    capacity: usize,
) -> Receiver<Inbound> {
    let (tx, rx) = sync_channel(capacity);
    std::thread::spawn(move || read_loop(BufReader::new(stdout), max_line, &tx));
    rx
}

enum LineRead {
    Line,
    Eof,
    TooLong,
}

fn read_loop(mut r: BufReader<Box<dyn Read + Send>>, max_line: usize, tx: &SyncSender<Inbound>) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let msg = match read_line(&mut r, &mut buf, max_line) {
            Ok(LineRead::Eof) => break,
            Ok(LineRead::TooLong) => {
                if tx
                    .send(Inbound::Violation(Violation::LineTooLong {
                        limit: max_line,
                    }))
                    .is_err()
                {
                    return;
                }
                // Discard the rest, so the process can finish writing.
                let _ = io::copy(&mut r, &mut io::sink());
                break;
            }
            Ok(LineRead::Line) => match std::str::from_utf8(&buf) {
                // Blank lines carry nothing; Claude Code does not write them.
                Ok(s) if s.trim().is_empty() => continue,
                Ok(s) => match decode_output(s) {
                    Ok(m) => Inbound::Message(m),
                    Err(e) => Inbound::Violation(Violation::Undecodable(e)),
                },
                Err(_) => Inbound::Violation(Violation::NotUtf8),
            },
            Err(e) => {
                let _ = tx.send(Inbound::Violation(Violation::ReadFailed(e.to_string())));
                break;
            }
        };
        if tx.send(msg).is_err() {
            // The adapter is gone.
            return;
        }
    }
    let _ = tx.send(Inbound::Closed);
}

/// Reads one line into `buf`, without its `\n`, keeping at most `max` bytes.
fn read_line(r: &mut impl BufRead, buf: &mut Vec<u8>, max: usize) -> io::Result<LineRead> {
    loop {
        let avail = match r.fill_buf() {
            Ok(a) => a,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if avail.is_empty() {
            // End of file; an unterminated last line still counts.
            return Ok(if buf.is_empty() {
                LineRead::Eof
            } else {
                LineRead::Line
            });
        }
        let (take, found) = match avail.iter().position(|&b| b == b'\n') {
            Some(i) => (i, true),
            None => (avail.len(), false),
        };
        if buf.len() + take > max {
            r.consume(take + usize::from(found));
            return Ok(LineRead::TooLong);
        }
        buf.extend_from_slice(&avail[..take]);
        r.consume(take + usize::from(found));
        if found {
            return Ok(LineRead::Line);
        }
    }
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
