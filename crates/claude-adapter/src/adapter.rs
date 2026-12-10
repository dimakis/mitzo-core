//! [`Adapter`]: the protocol state driven over real pipes.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use mitzo_claude_protocol::PermissionMode;
use mitzo_claude_protocol::control::{
    ControlRequestBody, HookOutput, Initialize, PermissionResult,
};
use serde_json::{Map, Value};

use crate::events::{Event, RequestId, TurnId, UserContent, Violation};
use crate::process::{Process, Stopped, Transport};
use crate::protocol::{Command, CommandError, Limits, Protocol, Status};
use crate::wire::{Inbound, Line, WriteError, Writer, spawn_reader};

/// Bounds for one adapter. Every wait and every buffer has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Longest line of standard output accepted, in bytes.
    pub max_line: usize,
    /// Decoded messages the reader may hold before it stops reading.
    pub queue: usize,
    /// How long one write to standard input may take.
    pub write_timeout: Duration,
    /// How often [`Adapter::next_event`] checks for the process's exit
    /// while it waits for output.
    pub exit_poll: Duration,
    /// Limits on the protocol state.
    pub limits: Limits,
}

impl Default for Config {
    /// 16 MiB lines, a 256-message queue, 5 s writes, a 20 ms exit poll.
    fn default() -> Self {
        Self {
            max_line: 16 << 20,
            queue: 256,
            write_timeout: Duration::from_secs(5),
            exit_poll: Duration::from_millis(20),
            limits: Limits::default(),
        }
    }
}

/// Drives one Claude Code process: writes the caller's commands, and turns
/// what the process writes into [`Event`]s.
///
/// The adapter reports facts and executes commands. It does not decide
/// whether a tool may run, when a turn should be interrupted, or what to do
/// with a process after an interrupt, an exit or a violation: the caller
/// decides, and tells it.
///
/// Events are produced only inside [`Adapter::next_event`], on the caller's
/// thread, so the state a command is checked against is exactly what the
/// caller has seen.
#[derive(Debug)]
pub struct Adapter {
    protocol: Protocol,
    writer: Writer,
    inbound: Receiver<Inbound>,
    process: Option<Box<dyn Process>>,
    events: VecDeque<Event>,
    config: Config,
}

impl Adapter {
    /// Starts reading and writing `transport`. Writes nothing yet: the
    /// caller sends [`Adapter::initialize`] first.
    pub fn new(transport: Transport, config: Config) -> Self {
        let Transport {
            stdin,
            stdout,
            process,
        } = transport;
        Self {
            protocol: Protocol::new(config.limits),
            writer: Writer::spawn(stdin),
            inbound: spawn_reader(stdout, config.max_line, config.queue),
            process: Some(process),
            events: VecDeque::new(),
            config,
        }
    }

    /// The current facts.
    pub fn status(&self) -> Status {
        self.protocol.status()
    }

    /// The process id, while the adapter supervises the process.
    pub fn pid(&self) -> Option<i32> {
        self.process.as_ref().and_then(|p| p.pid())
    }

    /// Checks, writes and records one command. Returns the turn a submit
    /// started or a steer went into.
    pub fn execute(&mut self, cmd: Command) -> Result<Option<TurnId>, CommandError> {
        let msg = self.protocol.prepare(&cmd)?;
        let line = Line::encode(&msg).map_err(CommandError::Unencodable)?;
        match self.writer.write(line, self.config.write_timeout) {
            Ok(()) => Ok(self.protocol.commit(cmd, &mut self.events)),
            Err(WriteError::Failed(e)) => {
                self.writer.close();
                self.protocol.input_closed();
                Err(CommandError::WriteFailed(e))
            }
            Err(WriteError::TimedOut) => {
                let detail = format!(
                    "a write did not finish within {:?}",
                    self.config.write_timeout
                );
                self.protocol
                    .violate(Violation::WriteUncertain(detail.clone()), &mut self.events);
                Err(CommandError::WriteUncertain(detail))
            }
        }
    }

    /// Sends `initialize` with `body` (hooks, for example) under `id`.
    pub fn initialize(&mut self, id: RequestId, body: Initialize) -> Result<(), CommandError> {
        self.execute(Command::Initialize { id, body }).map(drop)
    }

    /// Starts a turn with `content`. Only while no turn is running.
    pub fn submit(&mut self, content: UserContent) -> Result<TurnId, CommandError> {
        self.execute(Command::Submit(content))?
            .ok_or(CommandError::NoTurnRunning)
    }

    /// Delivers `content` into the running turn. Claude Code decides when the
    /// model sees it; if the turn ends first, Claude Code may start another
    /// turn with it, which is reported as an unrequested turn.
    pub fn steer(&mut self, content: UserContent) -> Result<TurnId, CommandError> {
        self.execute(Command::Steer(content))?
            .ok_or(CommandError::NoTurnRunning)
    }

    /// Asks Claude Code to stop the running turn. The turn ends with its own
    /// `result`; the process stays up.
    pub fn interrupt(&mut self, id: RequestId) -> Result<(), CommandError> {
        self.execute(Command::interrupt(id)).map(drop)
    }

    /// Asks Claude Code to change its permission mode.
    pub fn set_permission_mode(
        &mut self,
        id: RequestId,
        mode: PermissionMode,
    ) -> Result<(), CommandError> {
        self.execute(Command::set_permission_mode(id, mode))
            .map(drop)
    }

    /// Sends another control request.
    pub fn request(&mut self, id: RequestId, body: ControlRequestBody) -> Result<(), CommandError> {
        self.execute(Command::Request { id, body }).map(drop)
    }

    /// Withdraws one of the caller's requests. Claude Code may still answer
    /// it, and act on it.
    pub fn withdraw(&mut self, id: RequestId) -> Result<(), CommandError> {
        self.execute(Command::Withdraw { id }).map(drop)
    }

    /// Answers a [`Event::PermissionRequested`] with the caller's decision.
    pub fn answer_permission(
        &mut self,
        id: RequestId,
        result: PermissionResult,
    ) -> Result<(), CommandError> {
        self.execute(Command::AnswerPermission { id, result })
            .map(drop)
    }

    /// Answers a [`Event::HookRequested`] with the caller's decision.
    pub fn answer_hook(&mut self, id: RequestId, output: HookOutput) -> Result<(), CommandError> {
        self.execute(Command::AnswerHook { id, output }).map(drop)
    }

    /// Answers an [`Event::OtherRequest`].
    pub fn answer_other(
        &mut self,
        id: RequestId,
        result: Result<Option<Map<String, Value>>, String>,
    ) -> Result<(), CommandError> {
        self.execute(Command::AnswerOther { id, result }).map(drop)
    }

    /// Closes the process's standard input. Claude Code 2.1.322 then exits
    /// once its turn is done: with 1 when the last turn ended in an error,
    /// otherwise 0.
    pub fn close_input(&mut self) {
        self.writer.close();
        self.protocol.input_closed();
    }

    /// The next event, waiting at most `limit`. `None` when nothing arrived
    /// in time, or when the output is closed and the process is gone, so
    /// nothing more can arrive (see [`Status`]).
    pub fn next_event(&mut self, limit: Duration) -> Option<Event> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(e) = self.events.pop_front() {
                return Some(e);
            }
            let status = self.protocol.status();
            let gone = status.stopped || status.exit.is_some();
            if !gone
                && let Some(p) = &mut self.process
                && let Some(x) = p.exit(Duration::ZERO)
            {
                self.protocol.exited(x, &mut self.events);
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !status.output_closed {
                let slice = if gone {
                    remaining
                } else {
                    remaining.min(self.config.exit_poll)
                };
                match self.inbound.recv_timeout(slice) {
                    Ok(Inbound::Message(m)) => self.protocol.on_output(m, &mut self.events),
                    Ok(Inbound::Violation(v)) => self.protocol.violate(v, &mut self.events),
                    Ok(Inbound::Closed) | Err(RecvTimeoutError::Disconnected) => {
                        self.protocol.output_closed(&mut self.events);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            } else if gone {
                return None;
            } else if let Some(p) = &mut self.process
                && let Some(x) = p.exit(remaining.min(self.config.exit_poll))
            {
                self.protocol.exited(x, &mut self.events);
            }
            if self.events.is_empty() && Instant::now() >= deadline {
                return None;
            }
        }
    }

    /// Ends the process: closes its input, then ends it through its
    /// [`Process`] (the containment end for a harness session). Bounded by
    /// that process's own bounds. Events already read stay available from
    /// [`Adapter::next_event`]. `None` if it was already stopped.
    pub fn stop(&mut self) -> Option<Stopped> {
        let process = self.process.take()?;
        self.writer.close();
        let stopped = process.stop();
        self.protocol.stopped(stopped.exit);
        Some(stopped)
    }
}

impl Drop for Adapter {
    /// A dropped adapter still ends its process, so nothing outlives it
    /// unsupervised.
    fn drop(&mut self) {
        self.stop();
    }
}
