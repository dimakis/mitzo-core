//! The process behind the pipes, and how it is ended.
//!
//! The adapter supervises one process through [`Process`]: it polls for its
//! exit with a bound and ends it when told. Two implementations:
//!
//! - [`Transport::harness`]: the version 1 route. The process runs as a
//!   contained session ([`mitzo_session_harness::start_session`]) behind the
//!   relay, and ending it runs the containment end, which reports whether
//!   the session was shown quiescent.
//! - [`Transport::spawn`]: a plain child process, for tests with the fake
//!   CLI ([`mitzo_harness::Transport::spawn`]). Ending it kills and reaps the
//!   child only; nothing is shown about processes it started, and
//!   [`Containment::NotContained`] says so.
//!
//! [`ProcessExit`] and [`Containment`] are the seam's own
//! ([`mitzo_harness`]). [`Process`] and [`Stopped`] are this crate's, because
//! a stop here also carries the session harness's report, which the seam
//! cannot name.

use std::io::{Read, Write};
use std::process::Command;
use std::time::Duration;

use mitzo_harness::driver::Supervised;
use mitzo_session_harness::{
    End, Exit, HarnessError, LiveSession, SessionReport, SessionSpec, Started, start_session,
};

pub use mitzo_harness::{Containment, ProcessExit};

/// What [`crate::Adapter::stop`] did.
#[derive(Clone, Debug)]
pub struct Stopped {
    /// The process's exit status, if one was collected. `None` says only
    /// that none was, and why depends on the process:
    ///
    /// - A plain child ([`Containment::NotContained`]) could not be reaped
    ///   within the bound, so it may still be running.
    /// - A harness session's program was still running when ending began
    ///   ([`Stopped::was_running`]), and the harness ended it without
    ///   reporting a status. Whether anything of the session is left is
    ///   what [`Stopped::containment`] says: [`Containment::Quiesced`] means
    ///   nothing is.
    ///
    /// Read `None` together with `containment`, never alone as "may still
    /// be alive".
    pub exit: Option<ProcessExit>,
    /// Whether the process was still running when it was stopped. With an exit
    /// code, it ended by itself while it was being stopped, because its input
    /// closes first. So for a harness session this can be true although the
    /// exit in `report` is a code, not [`Exit::Running`].
    pub was_running: bool,
    pub containment: Containment,
    /// The session harness's full report, for a harness-run process.
    pub report: Option<Box<SessionReport>>,
}

impl From<mitzo_harness::Stopped> for Stopped {
    /// The seam's stop, with no session report.
    fn from(s: mitzo_harness::Stopped) -> Self {
        Stopped {
            exit: s.exit,
            was_running: s.was_running,
            containment: s.containment,
            report: None,
        }
    }
}

/// One process the adapter supervises.
pub trait Process: std::fmt::Debug {
    /// Its process id.
    fn pid(&self) -> Option<i32>;
    /// Its exit, waiting at most `limit`; `None` while it runs.
    fn exit(&mut self, limit: Duration) -> Option<ProcessExit>;
    /// Ends it, within bounds the implementation documents.
    fn stop(self: Box<Self>) -> Stopped;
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

/// The pipes and the process of one Claude Code run.
pub struct Transport {
    pub(crate) stdin: Box<dyn Write + Send>,
    pub(crate) stdout: Box<dyn Read + Send>,
    pub(crate) process: Box<dyn Process>,
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transport")
            .field("process", &self.process)
            .finish_non_exhaustive()
    }
}

/// What [`Transport::harness`] produced.
#[derive(Debug)]
pub enum HarnessStart {
    /// Claude Code is running in the session.
    Running(Transport),
    /// The gated launch failed; nothing runs. The report says why.
    LaunchFailed(Box<SessionReport>),
}

impl Transport {
    /// Any pipes and process, for callers with their own launch.
    pub fn new(
        stdin: Box<dyn Write + Send>,
        stdout: Box<dyn Read + Send>,
        process: Box<dyn Process>,
    ) -> Self {
        Self {
            stdin,
            stdout,
            process,
        }
    }

    /// The process id. Dropping the transport before it reaches an
    /// [`crate::Adapter`] ends the process.
    pub fn pid(&self) -> Option<i32> {
        self.process.pid()
    }

    /// Runs `spec` as an interactive contained session (see
    /// [`mitzo_session_harness::start_session`]). Needs macOS.
    pub fn harness(spec: SessionSpec) -> Result<HarnessStart, HarnessError> {
        Ok(match start_session(spec)? {
            Started::Running(live, pipes) => HarnessStart::Running(Transport {
                stdin: Box::new(pipes.stdin),
                stdout: Box::new(pipes.stdout),
                process: Box::new(HarnessProcess { live }),
            }),
            Started::LaunchFailed(report) => HarnessStart::LaunchFailed(report),
        })
    }

    /// Spawns `cmd` as a plain, uncontained child with piped standard input
    /// and output. Its standard error is left as `cmd` sets it. Ending it
    /// kills the child and reaps it, waiting at most five seconds.
    pub fn spawn(cmd: Command) -> std::io::Result<Self> {
        let mitzo_harness::Transport {
            input,
            output,
            process,
        } = mitzo_harness::Transport::spawn(cmd)?;
        Ok(Self {
            stdin: input,
            stdout: output,
            process: Box::new(Seam(process)),
        })
    }
}

/// A process of the seam's, as this crate's: its stop carries no report.
#[derive(Debug)]
struct Seam(Box<dyn mitzo_harness::Process>);

impl Process for Seam {
    fn pid(&self) -> Option<i32> {
        self.0.pid()
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        self.0.exit(limit)
    }

    fn stop(self: Box<Self>) -> Stopped {
        self.0.stop().into()
    }
}

/// A contained session from the harness.
#[derive(Debug)]
struct HarnessProcess {
    live: LiveSession,
}

fn exit_of(e: Exit) -> Option<ProcessExit> {
    match e {
        Exit::Code(c) => Some(ProcessExit::Code(c)),
        Exit::Signal(s) => Some(ProcessExit::Signal(s)),
        Exit::TimedOut | Exit::Running | Exit::NotStarted => None,
    }
}

impl Process for HarnessProcess {
    fn pid(&self) -> Option<i32> {
        Some(self.live.pid())
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        self.live.exit(limit).and_then(exit_of)
    }

    /// Runs the containment end, bounded by the spec's end policy.
    fn stop(self: Box<Self>) -> Stopped {
        let report = self.live.end();
        let containment = match &report.end {
            End::Quiesced { .. } => Containment::Quiesced,
            End::NotRecorded {
                quiesced: true,
                error,
            } => Containment::QuiescedNotRecorded {
                error: error.clone(),
            },
            End::NotRecorded {
                quiesced: false,
                error,
            } => Containment::Unavailable {
                reason: format!("termination not recorded and not quiesced: {error}"),
            },
            End::Unavailable { reason } => Containment::Unavailable {
                reason: reason.clone(),
            },
            End::LaunchFailed { error, .. } => Containment::Unavailable {
                reason: format!("launch failed: {error}"),
            },
        };
        Stopped {
            exit: exit_of(report.exit),
            was_running: report.exit == Exit::Running,
            containment,
            report: Some(Box::new(report)),
        }
    }
}
