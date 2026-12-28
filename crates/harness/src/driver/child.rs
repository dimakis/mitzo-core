//! A plain, uncontained child process behind a [`Transport`], for tests
//! with a scripted stand-in for a harness.
//!
//! Ending it kills and reaps the child only; nothing is shown about
//! processes it started, and [`Containment::NotContained`] says so. The
//! version 1 route, a contained session with its containment end, is
//! launched by the session harness, which depends on this crate; each
//! adapter wraps it.

use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::adapter::{Containment, Process, ProcessExit, Stopped, Transport};

impl ProcessExit {
    /// The exit an operating-system status shows: its code, or the signal
    /// that ended it. `None` for a status that shows neither.
    pub fn from_status(s: ExitStatus) -> Option<Self> {
        s.code()
            .map(ProcessExit::Code)
            .or_else(|| s.signal().map(ProcessExit::Signal))
    }
}

impl Transport {
    /// Spawns `cmd` as a plain, uncontained child with piped standard input
    /// and output. Its standard error is left as `cmd` sets it. Dropping the
    /// transport, or the driver it is given to, ends the child.
    pub fn spawn(mut cmd: Command) -> std::io::Result<Self> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("the child has no piped stdio"));
        };
        Ok(Self {
            input: Box::new(stdin),
            output: Box::new(stdout),
            process: Box::new(ChildProcess {
                child,
                exit: None,
                reap_limit: Duration::from_secs(5),
            }),
        })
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
        }
    }
}

impl Drop for ChildProcess {
    /// A child dropped unstopped (in a [`Transport`] never given to a
    /// driver, say) is killed, so nothing outlives supervision. After
    /// `stop` it has exited, and this does nothing.
    fn drop(&mut self) {
        if self.exit.is_none() {
            self.kill_and_reap();
        }
    }
}
