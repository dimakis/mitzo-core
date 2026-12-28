//! [`Adapter`]: the protocol state driven over real pipes, by the shared
//! stdio driver ([`mitzo_harness::driver::Driver`]).

use std::time::Duration;

use mitzo_claude_protocol::PermissionMode;
use mitzo_claude_protocol::control::{
    ControlRequestBody, HookOutput, Initialize, PermissionResult,
};
use mitzo_harness::driver::{self, Driver};
use serde_json::{Map, Value};

use crate::events::{Event, RequestId, TurnId, UserContent};
use crate::process::{Process, Stopped, Transport};
use crate::protocol::{Command, CommandError, Limits, Protocol, Status};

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
    /// How long a noticed exit waits for standard output to reach end of
    /// file before it is reported anyway.
    pub exit_grace: Duration,
    /// Limits on the protocol state.
    pub limits: Limits,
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
            limits: Limits::default(),
        }
    }
}

impl Config {
    /// The driver's part of these bounds.
    fn driver(&self) -> driver::Config {
        driver::Config {
            max_line: self.max_line,
            queue: self.queue,
            write_timeout: self.write_timeout,
            exit_poll: self.exit_poll,
            exit_grace: self.exit_grace,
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
/// Output is read into events only inside [`Adapter::next_event`], on the
/// caller's thread, so the state never runs ahead of what the caller has
/// asked for. One output message can make several events, though (a tool
/// call's `Assistant` and `ToolRequested`, say), and the state reflects them
/// all as soon as the first is returned. A command is checked against that
/// state. To act on exactly what has been seen, drain the rest first:
/// [`Adapter::pending_events`] says how many there are.
#[derive(Debug)]
pub struct Adapter {
    driver: Driver<Protocol, Box<dyn Process>>,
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
            driver: Driver::new(
                Protocol::new(config.limits),
                stdin,
                stdout,
                process,
                config.driver(),
            ),
        }
    }

    /// The current facts.
    pub fn status(&self) -> Status {
        self.driver.protocol().status()
    }

    /// The process id, while the adapter supervises the process.
    pub fn pid(&self) -> Option<i32> {
        self.driver.pid()
    }

    /// Checks, writes and records one command. Returns the turn a submit
    /// started or a steer went into.
    ///
    /// A write that fails closes the input ([`CommandError::WriteFailed`]);
    /// one that does not finish within [`Config::write_timeout`] is also a
    /// [`crate::Violation::WriteUncertain`], which freezes commands.
    pub fn execute(&mut self, cmd: Command) -> Result<Option<TurnId>, CommandError> {
        self.driver.execute(cmd)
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
        self.driver.close_input();
    }

    /// The next event, waiting at most `limit`. `None` when nothing arrived
    /// in time, or when the output is closed and the process is gone, so
    /// nothing more can arrive (see [`Status`]).
    ///
    /// An exit is reported after the output written before it: the adapter
    /// holds an exit it has noticed until standard output reaches end of
    /// file, or for at most [`Config::exit_grace`] if something else (a
    /// process the program started) keeps the output open.
    pub fn next_event(&mut self, limit: Duration) -> Option<Event> {
        self.driver.next_event(limit)
    }

    /// Events already produced and not yet returned by
    /// [`Adapter::next_event`]. The protocol state reflects them.
    pub fn pending_events(&self) -> usize {
        self.driver.pending_events()
    }

    /// Ends the process: closes its input, then ends it through its
    /// [`Process`] (the containment end for a harness session). Bounded by
    /// that process's own bounds. Events already read stay available from
    /// [`Adapter::next_event`]. `None` if it was already stopped.
    ///
    /// A dropped adapter still ends its process, so nothing outlives it
    /// unsupervised.
    pub fn stop(&mut self) -> Option<Stopped> {
        self.driver.stop()
    }
}
