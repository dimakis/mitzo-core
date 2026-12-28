//! The pipes: a writer thread for the harness's standard input and a reader
//! thread for its standard output, each bounded, over any [`Codec`].
//!
//! A harness may end its process on a line of standard input it cannot parse
//! (Claude Code 2.1.322 does). So the only thing the writer accepts is a
//! [`Line`], and a `Line` can only be made from a typed outgoing message: it
//! is serialised by the codec, checked to hold no line break, and decoded
//! back to the same message before it can be written. No caller text reaches
//! the pipe any other way.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::Duration;

/// One harness's line format: what the host writes and what the harness
/// writes, one JSON value per line. Stateless; a codec is a name for a pair
/// of message types and their functions.
pub trait Codec: 'static {
    /// A message the host writes to the harness.
    type Outgoing: PartialEq;
    /// A message the harness writes to the host.
    type Incoming: Send + 'static;
    /// Why a line did not decode.
    type DecodeError: fmt::Display + Send + 'static;

    /// The message as one line of text, without its newline.
    fn encode(msg: &Self::Outgoing) -> String;
    /// A line the host wrote, read back: the check a [`Line`] makes before
    /// it can reach the pipe.
    fn decode_outgoing(line: &str) -> Result<Self::Outgoing, Self::DecodeError>;
    /// A line the harness wrote.
    fn decode_incoming(line: &str) -> Result<Self::Incoming, Self::DecodeError>;
}

/// One line for a harness's standard input, without its newline: a single
/// message that decodes back to the message it was made from.
pub struct Line<C: Codec> {
    text: String,
    codec: PhantomData<fn() -> C>,
}

impl<C: Codec> Line<C> {
    /// Encodes `msg`, refusing anything that would not be one valid line.
    pub fn encode(msg: &C::Outgoing) -> Result<Self, String> {
        let text = C::encode(msg);
        if text.contains(['\n', '\r']) {
            return Err("encoded message contains a line break".into());
        }
        match C::decode_outgoing(&text) {
            Ok(back) if back == *msg => Ok(Line {
                text,
                codec: PhantomData,
            }),
            Ok(_) => Err("encoded message decodes to a different message".into()),
            Err(e) => Err(format!("encoded message does not decode: {e}")),
        }
    }

    /// The line's text.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl<C: Codec> Clone for Line<C> {
    fn clone(&self) -> Self {
        Line {
            text: self.text.clone(),
            codec: PhantomData,
        }
    }
}

impl<C: Codec> PartialEq for Line<C> {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl<C: Codec> Eq for Line<C> {}

impl<C: Codec> fmt::Debug for Line<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Line").field(&self.text).finish()
    }
}

/// Something the driver cannot reconcile with the line protocol, whatever
/// the harness. Each [`super::Protocol`] records it as its own violation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Violation<E> {
    /// A line of standard output did not decode.
    Undecodable(E),
    /// A line of standard output was longer than the limit; it was
    /// discarded, and so is the rest of the output.
    LineTooLong { limit: usize },
    /// A line of standard output was not UTF-8.
    NotUtf8,
    /// Reading standard output failed.
    ReadFailed(String),
    /// A write to standard input did not finish within the write deadline;
    /// whether its bytes reached the process is unknown.
    WriteUncertain(String),
}

/// Why a write did not succeed.
#[derive(Debug)]
pub enum WriteError {
    /// The write failed (for example the process closed its input).
    Failed(String),
    /// The write did not finish within the deadline. It may still finish.
    TimedOut,
    /// An earlier write that timed out is still in progress. Nothing was
    /// queued: this line will never be written.
    Busy,
}

struct WriteJob {
    text: String,
    done: SyncSender<io::Result<()>>,
}

/// The writer thread. It owns standard input and closes it when the writer
/// is closed or dropped, after any write in progress.
#[derive(Debug)]
pub struct Writer {
    jobs: Option<SyncSender<WriteJob>>,
    /// Set from a job's hand-off until its write has finished, so a job is
    /// queued only to an idle thread.
    busy: Arc<AtomicBool>,
}

impl fmt::Debug for WriteJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteJob")
            .field("text", &self.text)
            .finish()
    }
}

impl Writer {
    /// Starts the writer thread on `stdin`.
    pub fn spawn(mut stdin: Box<dyn Write + Send>) -> Writer {
        // One job at a time: a job is handed over only while `busy` is clear,
        // and the thread clears it before it reports the write's result.
        let (tx, rx) = sync_channel::<WriteJob>(1);
        let busy = Arc::new(AtomicBool::new(false));
        let idle = busy.clone();
        std::thread::spawn(move || {
            for job in rx {
                let r = stdin
                    .write_all(job.text.as_bytes())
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
    pub fn write<C: Codec>(&self, line: Line<C>, limit: Duration) -> Result<(), WriteError> {
        let Some(jobs) = &self.jobs else {
            return Err(WriteError::Failed("input is closed".into()));
        };
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(WriteError::Busy);
        }
        let (done, wait) = sync_channel(1);
        match jobs.try_send(WriteJob {
            text: line.text,
            done,
        }) {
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
    pub fn close(&mut self) {
        self.jobs = None;
    }
}

/// What the reader thread hands over.
pub enum Inbound<C: Codec> {
    Message(C::Incoming),
    Violation(Violation<C::DecodeError>),
    /// End of file.
    Closed,
}

impl<C: Codec> fmt::Debug for Inbound<C>
where
    C::Incoming: fmt::Debug,
    C::DecodeError: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Inbound::Message(m) => f.debug_tuple("Message").field(m).finish(),
            Inbound::Violation(v) => f.debug_tuple("Violation").field(v).finish(),
            Inbound::Closed => f.write_str("Closed"),
        }
    }
}

/// Starts the reader thread. It decodes each line of `stdout` and sends it
/// on a channel of `capacity` messages; when the channel is full it stops
/// reading, so the harness waits rather than the host buffering without
/// bound. A line longer than `max_line` is reported, and the rest of the
/// output is read and discarded so that the process is not left blocked.
pub fn spawn_reader<C: Codec>(
    stdout: Box<dyn Read + Send>,
    max_line: usize,
    capacity: usize,
) -> Receiver<Inbound<C>> {
    let (tx, rx) = sync_channel(capacity);
    std::thread::spawn(move || read_loop::<C>(BufReader::new(stdout), max_line, &tx));
    rx
}

/// What [`read_line`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineRead {
    /// A whole line, or an unterminated last one.
    Line,
    /// End of file, with nothing read.
    Eof,
    /// The line was longer than the limit; it was consumed, not kept.
    TooLong,
}

fn read_loop<C: Codec>(
    mut r: BufReader<Box<dyn Read + Send>>,
    max_line: usize,
    tx: &SyncSender<Inbound<C>>,
) {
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
                // Blank lines carry nothing.
                Ok(s) if s.trim().is_empty() => continue,
                Ok(s) => match C::decode_incoming(s) {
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
            // The driver is gone.
            return;
        }
    }
    let _ = tx.send(Inbound::Closed);
}

/// Reads one line into `buf`, without its `\n`, keeping at most `max` bytes.
pub fn read_line(r: &mut impl BufRead, buf: &mut Vec<u8>, max: usize) -> io::Result<LineRead> {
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
