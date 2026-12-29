//! One live harness instance, and the process behind it.
//!
//! [`Transport`], [`Process`] and [`Stopped`] are what the
//! [`crate::driver`] runs on. [`ProcessExit`] and [`Containment`] are the
//! Claude adapter's too (`mitzo-claude-adapter` re-exports them); its own
//! `Process` and `Stopped` add the session harness's report, which this
//! crate cannot name.

use std::io::{Read, Write};
use std::time::Duration;

use crate::wire::{Command, Event, InputId};

/// How the process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessExit {
    Code(i32),
    Signal(i32),
}

/// What ending the process showed about the processes it may have started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Containment {
    /// No process of the session is left.
    Quiesced,
    /// Quiescence was shown, but recording the end failed.
    QuiescedNotRecorded { error: String },
    /// Quiescence could not be shown: processes may still be running.
    Unavailable { reason: String },
    /// The process was not contained: only it was killed and reaped.
    NotContained,
}

/// What stopping an instance did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    /// Its exit, if collected. `None`: it could not be reaped in the bound.
    pub exit: Option<ProcessExit>,
    /// Whether it was still running when it was stopped. With an exit code,
    /// it ended by itself while it was being stopped.
    pub was_running: bool,
    pub containment: Containment,
}

/// The process behind an instance's pipes.
pub trait Process: std::fmt::Debug {
    fn pid(&self) -> Option<i32>;
    /// Its exit, waiting at most `limit`; `None` while it runs.
    fn exit(&mut self, limit: Duration) -> Option<ProcessExit>;
    /// End it, within bounds the implementation documents.
    fn stop(self: Box<Self>) -> Stopped;
}

/// The pipes and the process of one instance.
pub struct Transport {
    pub input: Box<dyn Write + Send>,
    pub output: Box<dyn Read + Send>,
    pub process: Box<dyn Process>,
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transport")
            .field("process", &self.process)
            .finish_non_exhaustive()
    }
}

/// Bounds on one instance. Every wait takes a limit and every buffer a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Longest line read from the harness, in bytes.
    pub max_line: usize,
    /// Events read but not yet taken, at most. The reader stops reading when
    /// the queue is full, so the harness waits rather than memory growing.
    pub max_queued_events: usize,
    /// Requests from the harness awaiting an answer, at most.
    pub max_pending: usize,
    /// How long one write may take before its delivery is uncertain.
    pub write_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_line: 8 << 20,
            max_queued_events: 1024,
            max_pending: 256,
            write_timeout: Duration::from_secs(10),
        }
    }
}

/// Why a command was not sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendError {
    /// The instance has not finished starting, or has not confirmed the
    /// turn this command is for. Nothing was written.
    NotReady,
    /// A turn is running; a prompt now would be a steer.
    TurnRunning,
    /// No turn is running; nothing to steer or interrupt.
    NoTurnRunning,
    /// No open gate report or in-band call has this ID, or it was answered.
    UnknownCall(String),
    /// The harness withdrew this gate report (by tool-call ID); an answer
    /// would be unexpected.
    Withdrawn(String),
    /// The harness cancelled this in-band call (by its in-band ID); a
    /// result would be unexpected.
    InBandCancelled(String),
    /// This harness has no such capability (for example steering).
    Unsupported(&'static str),
    /// The input cannot be written: no parts, or a part whose origin cannot
    /// be framed. Nothing was written.
    InvalidInput(String),
    /// The instance's input is closed, or it was stopped.
    Closed,
    /// The instance broke the protocol; nothing more is written.
    Violated(String),
    /// The write failed or did not finish in time: whether it reached the
    /// harness is unknown. The command counts as sent (kernel-v1 section 2).
    Uncertain(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for SendError {}

/// What an instance reported it loaded when it started (for Claude Code, its
/// `system/init` message). Evidence for the hostile-surroundings suite: a
/// harness that loads something its launch plan did not name has picked it
/// up from its surroundings. Names are the harness's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Announced {
    /// Tools offered to the model.
    pub tools: Vec<String>,
    /// Tool servers (MCP), with their status.
    pub servers: Vec<(String, String)>,
    /// Plugins, each as the harness described it (JSON text).
    pub plugins: Vec<String>,
    /// Slash commands, skills and agents the harness made available.
    pub commands: Vec<String>,
    /// The name of where the harness says its model credential came from
    /// (for example `ANTHROPIC_API_KEY`). Never a credential or any other
    /// value.
    pub credential_source: String,
    /// The permission mode the harness says it runs in, in its own words
    /// (for Claude Code, `default`). A name, like `credential_source`.
    pub permission_mode: String,
}

/// One live harness instance, as neutral commands and events.
pub trait HarnessAdapter: std::fmt::Debug {
    /// What the instance reported it loaded, once it has. `None` for a
    /// harness that reports nothing of the kind.
    ///
    /// - It is the harness's **most recent** announcement, replaced each
    ///   time the harness announces. Claude Code sends `system/init` at the
    ///   start of every turn, so the value can change between turns; a
    ///   check that nothing was ever loaded reads it after each turn.
    /// - It is **evidence only**. No kernel row reads it and no adapter
    ///   behaviour depends on it. A later conformance check (a tool, server
    ///   or plugin the manifest does not list) reads this same value; no
    ///   event carries the same data.
    /// - [`Announced::credential_source`] is a **name** (which variable or
    ///   store the harness says its key came from), never a value: an
    ///   adapter never puts the stand-in, or any value from the
    ///   environment, in it. Suite 6 checks that the stand-in appears
    ///   nowhere in the announcement.
    fn announced(&self) -> Option<Announced> {
        None
    }
    /// Write one command.
    fn send(&mut self, command: Command) -> Result<(), SendError>;
    /// Start a turn with an input the kernel has already rendered into
    /// frames (kernel-v1 section 2, "Turn ID": the kernel renders from its
    /// recorded identifier, so a replay writes the same bytes). Written as
    /// [`Command::Prompt`]'s frames are, and waits for the handshake as a
    /// prompt does. By default refused [`SendError::Unsupported`]: the
    /// kernel's driver needs it, so an adapter without it cannot run a
    /// session.
    fn prompt_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        let _ = (input, frames);
        Err(SendError::Unsupported("rendered input"))
    }
    /// Deliver an already rendered input into the turn running here,
    /// written as [`Command::Steer`]'s frames are. Refused
    /// [`SendError::NoTurnRunning`], with nothing written, when no turn is
    /// running (the kernel's steer names no turn: it steers the one
    /// running). A turn counts as running from its prompt: an adapter whose
    /// harness has not confirmed the turn yet waits, within a bound, and
    /// refuses [`SendError::NotReady`] if no confirmation comes. By default
    /// refused [`SendError::Unsupported`].
    fn steer_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        let _ = (input, frames);
        Err(SendError::Unsupported("rendered input"))
    }
    /// The next event, waiting at most `limit`.
    fn next_event(&mut self, limit: Duration) -> Option<Event>;
    /// Close the harness's input. Nothing more is written.
    fn close_input(&mut self);
    /// The process's ID, while it has one.
    fn pid(&self) -> Option<i32>;
    /// What a later instance needs to continue this one
    /// ([`crate::HarnessLauncher::resume_plan`]), once the harness has
    /// reported it.
    fn saved_state(&self) -> Option<crate::SavedState>;
    /// End the instance.
    fn stop(self: Box<Self>) -> Stopped;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_limits_are_bounded() {
        let l = Limits::default();
        assert!(l.max_line > 0 && l.max_queued_events > 0 && l.max_pending > 0);
        assert!(l.write_timeout > Duration::ZERO);
    }
}
