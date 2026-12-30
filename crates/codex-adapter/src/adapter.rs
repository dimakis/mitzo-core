//! [`CodexAdapter`]: the protocol state driven over real pipes by the shared
//! stdio driver ([`mitzo_harness::driver::Driver`]), and the seam's
//! [`HarnessAdapter`] over it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use mitzo_harness::driver::{self, Driver};
use mitzo_harness::{
    Command, Containment, Event, HarnessAdapter, InputId, LaunchPlan, Limits, Process, SavedState,
    SendError, Stopped, Transport,
};

use crate::protocol::{
    CodexCommand, CodexProtocol, Fact, Handshake, Phase, Rendered, Status, Step,
};

/// How long [`HarnessAdapter::send`] waits for the handshake before a prompt.
const READY_WAIT: Duration = Duration::from_secs(60);
/// The default of [`Config::turn_start_wait`].
const TURN_START_WAIT: Duration = Duration::from_secs(10);

/// Bounds for one adapter. Every wait and every buffer has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// Longest line of standard output accepted, in bytes.
    pub max_line: usize,
    /// Decoded messages the reader may hold before it stops reading.
    pub queue: usize,
    /// How long one write to standard input may take.
    pub write_timeout: Duration,
    /// How often [`CodexAdapter::next_event`] checks for the process's exit
    /// while it waits for output.
    pub exit_poll: Duration,
    /// How long a noticed exit waits for standard output to reach end of
    /// file before it is reported anyway.
    pub exit_grace: Duration,
    /// Server requests (approvals and tool calls) open at once, at most.
    /// More is a violation.
    pub max_open: usize,
    /// How long a steer or an interrupt waits for Codex to answer the
    /// `turn/start` before it. Until then the turn has no Codex ID to name.
    pub turn_start_wait: Duration,
}

impl Default for Config {
    /// The driver's defaults, 256 open server requests, and 10 seconds for
    /// the answer to a `turn/start`.
    fn default() -> Self {
        let d = driver::Config::default();
        Config {
            max_line: d.max_line,
            queue: d.queue,
            write_timeout: d.write_timeout,
            exit_poll: d.exit_poll,
            exit_grace: d.exit_grace,
            max_open: 256,
            turn_start_wait: TURN_START_WAIT,
        }
    }
}

impl Config {
    /// The seam's bounds, with the driver's polls.
    pub fn from_limits(limits: Limits) -> Self {
        Config {
            max_line: limits.max_line,
            queue: limits.max_queued_events,
            write_timeout: limits.write_timeout,
            max_open: limits.max_pending,
            ..Config::default()
        }
    }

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

/// Drives one `codex app-server` process: completes the launch handshake,
/// writes the kernel's commands, and turns what Codex writes into the seam's
/// neutral [`Event`]s.
///
/// It reports facts and decides nothing. Output is read into events only
/// inside [`CodexAdapter::next_event`], on the caller's thread. The writes
/// that are the adapter's own (the handshake, typed refusals, the decline of
/// a repeated approval) are made there too, as soon as the protocol state
/// asks for them, before the next event is returned.
#[derive(Debug)]
pub struct CodexAdapter {
    driver: Driver<CodexProtocol, Box<dyn Process>>,
    /// Events read while waiting inside a write, or made here.
    queue: VecDeque<Event>,
    turn_start_wait: Duration,
}

impl CodexAdapter {
    /// Starts reading and writing `transport` and writes `initialize`. The
    /// rest of the handshake is written as Codex answers, inside
    /// [`CodexAdapter::next_event`]; [`Event::Ready`] says it is complete.
    pub fn new(handshake: Handshake, transport: Transport, config: Config) -> Self {
        let protocol = CodexProtocol::new(handshake, config.max_open);
        let mut adapter = CodexAdapter {
            driver: Driver::open(protocol, transport, config.driver()),
            queue: VecDeque::new(),
            turn_start_wait: config.turn_start_wait,
        };
        adapter.write_step(Step::Initialize);
        adapter
    }

    /// [`CodexAdapter::new`] for a launch plan ([`Handshake::from_plan`]):
    /// its in-band tools become dynamic tools, its instructions the
    /// developer instructions, and its saved thread (a resume plan) is
    /// resumed.
    pub fn open(plan: &LaunchPlan, transport: Transport, limits: Limits) -> Self {
        Self::new(
            Handshake::from_plan(plan),
            transport,
            Config::from_limits(limits),
        )
    }

    /// The current facts.
    pub fn status(&self) -> Status {
        self.driver.protocol().status()
    }

    /// The process id, while the adapter supervises the process.
    pub fn pid(&self) -> Option<i32> {
        self.driver.pid()
    }

    /// What a later instance needs to resume this one.
    pub fn saved_state(&self) -> Option<SavedState> {
        self.driver.protocol().saved_state()
    }

    /// Checks, writes and records one of the kernel's commands. Refused
    /// [`SendError::NotReady`] until the handshake is complete.
    pub fn execute(&mut self, cmd: Command) -> Result<(), SendError> {
        self.driver
            .execute(CodexCommand::Kernel(cmd))
            .map_err(SendError::from)
    }

    /// Checks, writes and records an input the kernel already rendered.
    /// Refused [`SendError::NotReady`] until the handshake is complete.
    pub fn execute_rendered(&mut self, input: Rendered) -> Result<(), SendError> {
        self.driver
            .execute(CodexCommand::Rendered(input))
            .map_err(SendError::from)
    }

    /// Closes Codex's standard input. Codex 0.171.0 then exits.
    pub fn close_input(&mut self) {
        self.driver.close_input();
    }

    /// The next event, waiting at most `limit`. `None` when nothing arrived
    /// in time, or when nothing more can arrive.
    pub fn next_event(&mut self, limit: Duration) -> Option<Event> {
        let end = Instant::now() + limit;
        loop {
            if let Some(e) = self.queue.pop_front() {
                return Some(e);
            }
            let left = end.saturating_duration_since(Instant::now());
            match self.driver.next_event(left)? {
                Fact::Event(e) => return Some(e),
                Fact::Write(step) => self.write_step(step),
            }
        }
    }

    /// Events already produced and not yet returned.
    pub fn pending_events(&self) -> usize {
        self.queue.len() + self.driver.pending_events()
    }

    /// Ends the process: closes its input, then ends it through its
    /// [`Process`]. `None` if it was already stopped. A dropped adapter
    /// still ends its process.
    pub fn stop(&mut self) -> Option<Stopped> {
        self.driver.stop()
    }

    /// Writes one of the adapter's own steps. A failure the protocol has not
    /// already reported as a violation is reported here.
    fn write_step(&mut self, step: Step) {
        let what = format!("{step:?}");
        if let Err(e) = self.driver.execute(CodexCommand::Step(step)) {
            let st = self.driver.protocol().status();
            if st.violated.is_none() && !st.exited {
                self.queue.push_back(Event::Invalid {
                    detail: format!("a write the protocol requires ({what}) failed: {e}"),
                });
            }
        }
    }

    /// Reads until the handshake completes or fails, keeping the events.
    fn wait_ready(&mut self) -> Result<(), SendError> {
        self.wait_until(READY_WAIT, |st| st.phase == Phase::Ready)
    }

    /// Reads until no `turn/start` is unanswered, keeping the events. In
    /// between, the turn is starting but has no Codex ID, so a steer or an
    /// interrupt cannot be written yet; refusing it as "no turn running"
    /// would drop an input the kernel sent into a running turn. Afterwards
    /// the turn runs, or Codex refused or already ended it, and the
    /// protocol's own check decides.
    fn wait_turn_started(&mut self) -> Result<(), SendError> {
        self.wait_until(self.turn_start_wait, |st| !st.turn_starting)
    }

    /// Reads until `done`, for at most `limit`, keeping the events for
    /// [`CodexAdapter::next_event`].
    fn wait_until(&mut self, limit: Duration, done: fn(&Status) -> bool) -> Result<(), SendError> {
        let end = Instant::now() + limit;
        loop {
            let st = self.driver.protocol().status();
            if done(&st) {
                return Ok(());
            }
            if let Some(v) = st.violated {
                return Err(SendError::Violated(v));
            }
            if st.exited || st.input_closed {
                return Err(SendError::Closed);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SendError::NotReady);
            }
            match self.driver.next_event(left.min(Duration::from_millis(100))) {
                Some(Fact::Event(e)) => self.queue.push_back(e),
                Some(Fact::Write(step)) => self.write_step(step),
                None => {}
            }
        }
    }
}

impl HarnessAdapter for CodexAdapter {
    // TODO(harness design section 3.3, `announced`): Codex sends nothing
    // like Claude Code's init message; the thread reply's `instructionSources`
    // and the hooks it lists could feed it once suite 6 reads them.

    /// A prompt waits for the handshake, as the Claude seam's does. A steer
    /// and an interrupt wait for Codex's answer to an unanswered
    /// `turn/start`. Every other command is checked against the state as it
    /// is.
    fn send(&mut self, command: Command) -> Result<(), SendError> {
        match command {
            Command::Prompt { .. } => self.wait_ready()?,
            Command::Steer { .. } | Command::Interrupt { .. } => self.wait_turn_started()?,
            _ => {}
        }
        self.execute(command)
    }

    fn prompt_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        self.wait_ready()?;
        self.execute_rendered(Rendered::Prompt { input, frames })
    }

    fn steer_rendered(&mut self, input: InputId, frames: Vec<String>) -> Result<(), SendError> {
        self.wait_turn_started()?;
        self.execute_rendered(Rendered::Steer { input, frames })
    }

    fn next_event(&mut self, limit: Duration) -> Option<Event> {
        CodexAdapter::next_event(self, limit)
    }

    fn close_input(&mut self) {
        CodexAdapter::close_input(self);
    }

    fn pid(&self) -> Option<i32> {
        CodexAdapter::pid(self)
    }

    fn saved_state(&self) -> Option<SavedState> {
        CodexAdapter::saved_state(self)
    }

    fn stop(mut self: Box<Self>) -> Stopped {
        CodexAdapter::stop(&mut self).unwrap_or(Stopped {
            exit: None,
            was_running: false,
            containment: Containment::Unavailable {
                reason: "the instance was already stopped".into(),
            },
        })
    }
}
