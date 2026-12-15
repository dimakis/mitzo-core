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
//!   CLI. Ending it kills and reaps the child only; nothing is shown about
//!   processes it started, and [`Containment::NotContained`] says so.

use std::io::{Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use mitzo_session_harness::{
    End, Exit, HarnessError, LiveSession, SessionReport, SessionSpec, Started, start_session,
};

/// How the process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessExit {
    /// It exited with this code.
    Code(i32),
    /// A signal ended it.
    Signal(i32),
}

impl ProcessExit {
    fn from_status(s: ExitStatus) -> Option<Self> {
        s.code()
            .map(ProcessExit::Code)
            .or_else(|| s.signal().map(ProcessExit::Signal))
    }
}

/// What ending the process showed about the processes it may have started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Containment {
    /// Containment showed that no process of the session is left.
    Quiesced,
    /// Containment showed quiescence, but recording the end failed.
    QuiescedNotRecorded { error: String },
    /// Containment could not show quiescence: processes of the session may
    /// still be running.
    Unavailable { reason: String },
    /// The process was not contained: only it was killed and reaped.
    NotContained,
}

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
    /// Whether the process was still running when it was stopped.
    pub was_running: bool,
    pub containment: Containment,
    /// The session harness's full report, for a harness-run process.
    pub report: Option<Box<SessionReport>>,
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
    /// and output. Its standard error is left as `cmd` sets it.
    pub fn spawn(mut cmd: Command) -> std::io::Result<Self> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("the child has no piped stdio"));
        };
        Ok(Self {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            process: Box::new(ChildProcess {
                child,
                exit: None,
                reap_limit: Duration::from_secs(5),
            }),
        })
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

/// A plain child process.
#[derive(Debug)]
struct ChildProcess {
    child: Child,
    exit: Option<ProcessExit>,
    /// How long [`Process::stop`] waits to reap the killed child.
    reap_limit: Duration,
}

impl ChildProcess {
    fn poll(&mut self, limit: Duration) -> Option<ProcessExit> {
        let start = Instant::now();
        while self.exit.is_none() {
            match self.child.try_wait() {
                Ok(Some(s)) => self.exit = ProcessExit::from_status(s),
                Ok(None) if start.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                // Not exited within the limit, or not waitable.
                _ => break,
            }
        }
        self.exit
    }
}

impl Process for ChildProcess {
    fn pid(&self) -> Option<i32> {
        i32::try_from(self.child.id()).ok()
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        self.poll(limit)
    }

    /// Kills the child if it is running and reaps it, waiting at most five
    /// seconds.
    fn stop(mut self: Box<Self>) -> Stopped {
        let (was_running, exit) = self.kill_and_reap();
        Stopped {
            exit,
            was_running,
            containment: Containment::NotContained,
            report: None,
        }
    }
}

impl ChildProcess {
    /// Kills the child if it is running, then reaps it within the bound:
    /// (whether it was running, its exit if reaped).
    fn kill_and_reap(&mut self) -> (bool, Option<ProcessExit>) {
        let was_running = self.poll(Duration::ZERO).is_none();
        if was_running {
            // An error here means it already exited; reaping says which.
            let _ = self.child.kill();
        }
        let limit = self.reap_limit;
        (was_running, self.poll(limit))
    }
}

impl Drop for ChildProcess {
    /// A child dropped unstopped (in a [`Transport`] never given to an
    /// adapter, say) is killed, so nothing outlives supervision. After
    /// `stop` it has exited, and this does nothing.
    fn drop(&mut self) {
        if self.exit.is_none() {
            self.kill_and_reap();
        }
    }
}
