//! The stdio driver: one harness process over its pipes, for any harness
//! whose protocol is lines of typed messages.
//!
//! A harness adapter brings two things and the driver does the rest:
//!
//! - a [`Codec`]: the typed message the host writes, how it is encoded and
//!   decoded back, and how a line the harness writes is decoded;
//! - a [`Protocol`]: the harness's protocol state with no I/O. A command is
//!   checked ([`Protocol::prepare`]), written, then recorded
//!   ([`Protocol::commit`]); messages the harness writes become events
//!   ([`Protocol::on_output`]).
//!
//! The driver keeps these rules for every harness:
//!
//! - **Every wait has a limit and every buffer a size** ([`Config`]). The
//!   reader thread hands over at most [`Config::queue`] decoded messages and
//!   then stops reading, so the harness waits rather than memory growing. A
//!   write that does not finish within [`Config::write_timeout`] is a
//!   [`Violation::WriteUncertain`].
//! - **Only whole typed lines reach the pipe.** The writer accepts only a
//!   [`Line`], made from a typed message that decodes back to itself.
//! - **Events are produced only in [`Driver::next_event`]**, on the caller's
//!   thread, so the protocol state never runs ahead of what the caller has
//!   asked for.
//! - **The process is always ended.** A dropped driver stops its process
//!   through [`Supervised::stop`] (for a contained session, the containment
//!   end).
//!
//! What stays per harness: the codec, the protocol state, its events and
//! commands, and how a contained session is launched.

mod child;
mod wire;

use std::collections::VecDeque;
use std::fmt;
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::adapter::{Process, ProcessExit, Stopped, Transport};

pub use wire::{
    Codec, Inbound, Line, LineRead, Violation, WriteError, Writer, read_line, spawn_reader,
};

/// One harness's protocol state, with no I/O: what the driver needs from it.
///
/// The driver calls these methods and nothing else changes the state, so a
/// fixture replay that calls them directly sees what the driver would.
pub trait Protocol {
    /// The harness's line format.
    type Codec: Codec;
    /// What the caller asks the driver to write.
    type Command;
    /// One fact the driver reports.
    type Event;
    /// What a committed command returns to the caller (for Claude Code, the
    /// turn a prompt started).
    type Receipt;
    /// Why a command was not written: the protocol's own refusals, and the
    /// driver's ([`SendFault`]).
    type Error: From<SendFault>;

    /// Checks `cmd` against the current state and returns the message to
    /// write. Changes nothing.
    fn prepare(&self, cmd: &Self::Command)
    -> Result<<Self::Codec as Codec>::Outgoing, Self::Error>;
    /// Records `cmd`, whose message was written whole.
    fn commit(&mut self, cmd: Self::Command, events: &mut VecDeque<Self::Event>) -> Self::Receipt;
    /// Records one message the harness wrote.
    fn on_output(
        &mut self,
        msg: <Self::Codec as Codec>::Incoming,
        events: &mut VecDeque<Self::Event>,
    );
    /// Records a violation the driver met: a line that did not decode or was
    /// too long, a failed read, or a write whose delivery is uncertain.
    /// Nothing more should be written after one.
    fn on_violation(
        &mut self,
        violation: Violation<<Self::Codec as Codec>::DecodeError>,
        events: &mut VecDeque<Self::Event>,
    );
    /// Records that the harness's input is closed: by the caller, or because
    /// a write failed.
    fn input_closed(&mut self);
    /// Records that the harness's output reached end of file.
    fn output_closed(&mut self, events: &mut VecDeque<Self::Event>);
    /// Records the process's own exit.
    fn exited(&mut self, exit: ProcessExit, events: &mut VecDeque<Self::Event>);
    /// Records that the caller stopped the process, and its exit if one was
    /// collected.
    fn stopped(&mut self, exit: Option<ProcessExit>);
}

/// Why the driver did not write a command, whatever the harness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendFault {
    /// The message could not be made into a safe [`Line`]. A bug: nothing
    /// was written.
    Unencodable(String),
    /// The write failed; the line may have been partly written. The input
    /// is closed.
    WriteFailed(String),
    /// The write did not finish within the deadline; whether it reached the
    /// process is unknown. This is also a [`Violation::WriteUncertain`].
    WriteUncertain(String),
    /// An earlier write that timed out is still in progress. This command
    /// was not written, and never will be.
    WriterBusy,
}

/// The process behind the pipes, as the driver supervises it: polled for its
/// exit with a bound, and ended when told.
///
/// Implemented for the seam's [`Process`]; an adapter whose stop reports
/// more (the session harness's report, say) implements it for its own.
pub trait Supervised {
    /// What ending the process reports.
    type Stopped;
    /// Its process id.
    fn pid(&self) -> Option<i32>;
    /// Its exit, waiting at most `limit`; `None` while it runs.
    fn exit(&mut self, limit: Duration) -> Option<ProcessExit>;
    /// Ends it, within bounds the implementation documents.
    fn stop(self) -> Self::Stopped;
    /// The exit a stop collected, if any.
    fn stopped_exit(stopped: &Self::Stopped) -> Option<ProcessExit>;
    /// Records that the process was running when the driver was told to stop
    /// it. The driver closes the input before [`Supervised::stop`], and a
    /// process that ends there can be gone by the time that looks.
    fn mark_was_running(stopped: &mut Self::Stopped);
}

impl Supervised for Box<dyn Process> {
    type Stopped = Stopped;

    fn pid(&self) -> Option<i32> {
        (**self).pid()
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        (**self).exit(limit)
    }

    fn stop(self) -> Stopped {
        <dyn Process>::stop(self)
    }

    fn stopped_exit(stopped: &Stopped) -> Option<ProcessExit> {
        stopped.exit
    }

    fn mark_was_running(stopped: &mut Stopped) {
        stopped.was_running = true;
    }
}

/// Bounds for one driver. Every wait and every buffer has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Longest line of standard output accepted, in bytes.
    pub max_line: usize,
    /// Decoded messages the reader may hold before it stops reading.
    pub queue: usize,
    /// How long one write to standard input may take.
    pub write_timeout: Duration,
    /// How often [`Driver::next_event`] checks for the process's exit while
    /// it waits for output.
    pub exit_poll: Duration,
    /// How long a noticed exit waits for standard output to reach end of
    /// file before it is reported anyway.
    pub exit_grace: Duration,
}

impl Default for Config {
    /// 16 MiB lines, a 256-message queue, 5 s writes, a 20 ms exit poll and
    /// a 2 s exit grace.
    fn default() -> Self {
        Self {
            max_line: 16 << 20,
            queue: 256,
            write_timeout: Duration::from_secs(5),
            exit_poll: Duration::from_millis(20),
            exit_grace: Duration::from_secs(2),
        }
    }
}

/// Drives one harness process: writes the caller's commands, and turns what
/// the process writes into the protocol's events.
///
/// The driver reports facts and executes commands; it decides nothing.
/// Output is read into events only inside [`Driver::next_event`]. One output
/// message can make several events, and the protocol state reflects them all
/// as soon as the first is returned; [`Driver::pending_events`] says how
/// many are left.
pub struct Driver<P: Protocol, S: Supervised> {
    protocol: P,
    writer: Writer,
    inbound: Receiver<Inbound<P::Codec>>,
    process: Option<S>,
    events: VecDeque<P::Event>,
    /// An exit noticed but not yet reported, and when it was noticed.
    exit_seen: Option<(ProcessExit, Instant)>,
    /// Standard output reached end of file (and the protocol was told).
    output_closed: bool,
    /// The process's exit was reported, or it was stopped: nothing more is
    /// polled.
    gone: bool,
    config: Config,
}

impl<P: Protocol + fmt::Debug, S: Supervised + fmt::Debug> fmt::Debug for Driver<P, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driver")
            .field("protocol", &self.protocol)
            .field("writer", &self.writer)
            .field("process", &self.process)
            .field("pending_events", &self.events.len())
            .field("exit_seen", &self.exit_seen)
            .field("output_closed", &self.output_closed)
            .field("gone", &self.gone)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<P: Protocol> Driver<P, Box<dyn Process>> {
    /// Starts reading and writing the seam's `transport`.
    pub fn open(protocol: P, transport: Transport, config: Config) -> Self {
        let Transport {
            input,
            output,
            process,
        } = transport;
        Self::new(protocol, input, output, process, config)
    }
}

impl<P: Protocol, S: Supervised> Driver<P, S> {
    /// Starts reading `output` and writing `input`, supervising `process`.
    /// Writes nothing yet.
    pub fn new(
        protocol: P,
        input: Box<dyn Write + Send>,
        output: Box<dyn Read + Send>,
        process: S,
        config: Config,
    ) -> Self {
        Self {
            protocol,
            writer: Writer::spawn(input),
            inbound: spawn_reader::<P::Codec>(output, config.max_line, config.queue),
            process: Some(process),
            events: VecDeque::new(),
            exit_seen: None,
            output_closed: false,
            gone: false,
            config,
        }
    }

    /// The protocol state.
    pub fn protocol(&self) -> &P {
        &self.protocol
    }

    /// The bounds it was started with.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The process id, while the driver supervises the process.
    pub fn pid(&self) -> Option<i32> {
        self.process.as_ref().and_then(|p| p.pid())
    }

    /// Checks, writes and records one command.
    pub fn execute(&mut self, cmd: P::Command) -> Result<P::Receipt, P::Error> {
        let msg = self.protocol.prepare(&cmd)?;
        let line = Line::<P::Codec>::encode(&msg).map_err(SendFault::Unencodable)?;
        match self.writer.write(line, self.config.write_timeout) {
            Ok(()) => Ok(self.protocol.commit(cmd, &mut self.events)),
            Err(WriteError::Failed(e)) => {
                self.writer.close();
                self.protocol.input_closed();
                Err(SendFault::WriteFailed(e).into())
            }
            Err(WriteError::TimedOut) => {
                let detail = format!(
                    "a write did not finish within {:?}",
                    self.config.write_timeout
                );
                self.protocol
                    .on_violation(Violation::WriteUncertain(detail.clone()), &mut self.events);
                Err(SendFault::WriteUncertain(detail).into())
            }
            // Only after a timed-out write, which the protocol has recorded.
            Err(WriteError::Busy) => Err(SendFault::WriterBusy.into()),
        }
    }

    /// Closes the process's standard input.
    pub fn close_input(&mut self) {
        self.writer.close();
        self.protocol.input_closed();
    }

    /// The next event, waiting at most `limit`. `None` when nothing arrived
    /// in time, or when the output is closed and the process is gone, so
    /// nothing more can arrive.
    ///
    /// An exit is reported after the output written before it: the driver
    /// holds an exit it has noticed until standard output reaches end of
    /// file, or for at most [`Config::exit_grace`] if something else (a
    /// process the program started) keeps the output open.
    pub fn next_event(&mut self, limit: Duration) -> Option<P::Event> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(e) = self.events.pop_front() {
                return Some(e);
            }
            let gone = self.gone;
            if !gone
                && self.exit_seen.is_none()
                && let Some(p) = &mut self.process
                && let Some(x) = p.exit(Duration::ZERO)
            {
                self.exit_seen = Some((x, Instant::now()));
            }
            if let Some((x, at)) = self.exit_seen
                && (self.output_closed || at.elapsed() >= self.config.exit_grace)
            {
                self.exit_seen = None;
                self.gone = true;
                self.protocol.exited(x, &mut self.events);
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !self.output_closed {
                let slice = if gone {
                    remaining
                } else {
                    remaining.min(self.config.exit_poll)
                };
                match self.inbound.recv_timeout(slice) {
                    Ok(Inbound::Message(m)) => self.protocol.on_output(m, &mut self.events),
                    Ok(Inbound::Violation(v)) => self.protocol.on_violation(v, &mut self.events),
                    Ok(Inbound::Closed) | Err(RecvTimeoutError::Disconnected) => {
                        self.output_closed = true;
                        self.protocol.output_closed(&mut self.events);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            } else if gone {
                return None;
            } else if self.exit_seen.is_none()
                && let Some(p) = &mut self.process
                && let Some(x) = p.exit(remaining.min(self.config.exit_poll))
            {
                // The output is closed, so the next pass reports it.
                self.exit_seen = Some((x, Instant::now()));
                continue;
            }
            if self.events.is_empty() && Instant::now() >= deadline {
                return None;
            }
        }
    }

    /// Events already produced and not yet returned by
    /// [`Driver::next_event`]. The protocol state reflects them.
    pub fn pending_events(&self) -> usize {
        self.events.len()
    }

    /// Ends the process: closes its input, then ends it through
    /// [`Supervised::stop`]. Bounded by that process's own bounds. Events
    /// already read stay available from [`Driver::next_event`]. `None` if
    /// it was already stopped.
    pub fn stop(&mut self) -> Option<S::Stopped> {
        let mut process = self.process.take()?;
        // Looked at before the input closes: the process may end on that.
        // The stop carries the exit; a held one is not reported again.
        let was_running = self.exit_seen.take().is_none() && process.exit(Duration::ZERO).is_none();
        self.writer.close();
        let mut stopped = process.stop();
        if was_running {
            S::mark_was_running(&mut stopped);
        }
        self.gone = true;
        self.protocol.stopped(S::stopped_exit(&stopped));
        Some(stopped)
    }
}

impl<P: Protocol, S: Supervised> Drop for Driver<P, S> {
    /// A dropped driver still ends its process, so nothing outlives it
    /// unsupervised.
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests;
