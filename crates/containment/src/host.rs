//! The operating-system interface the containment algorithm needs.
//!
//! [`Host`] is implemented for macOS by `MacHost` (in the `macos` module), and by
//! a simulated process table in the unit tests, which is how the termination
//! algorithm is tested against process churn, PID reuse and failures on any
//! platform.

use std::time::Duration;

use crate::markers::MarkerPair;

/// A process ID.
pub type Pid = i32;

/// A macOS audit token. It names one process instance: PID plus PID version,
/// so a signal sent through it cannot reach a later process that reused the PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AuditToken(pub [u32; 8]);

impl AuditToken {
    /// The PID the token names.
    pub fn pid(&self) -> Pid {
        self.0[5] as Pid
    }

    /// The PID version the token names.
    pub fn pidversion(&self) -> u32 {
        self.0[7]
    }
}

/// Scheduling state of a process, as far as containment cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    /// Runnable, running, sleeping or being created: it may act.
    Running,
    /// Stopped by a signal: it cannot run until continued.
    Stopped,
    /// Exited and not yet reaped: it cannot act.
    Zombie,
}

/// Identity and state of one process instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcInfo {
    /// Process ID.
    pub pid: Pid,
    /// Parent process ID.
    pub ppid: Pid,
    /// Kernel-unique ID: never reused while the system runs.
    pub uniqueid: u64,
    /// Scheduling state.
    pub state: RunState,
    /// Effective, real and saved user IDs.
    pub uids: [u32; 3],
    /// When the process was created, on the monotonic clock of [`Host::clock`],
    /// when the query that read it reports one. Monotonic, so a wall-clock
    /// step cannot make an old process look new (or a new one old).
    pub started: Option<u64>,
}

/// Why a host operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostError {
    /// The process no longer exists.
    Gone,
    /// The operation was refused for this process; the value is an OS error code.
    Denied(i32),
    /// Any other failure; the value is an OS or Mach error code.
    Failed(i32),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Gone => write!(f, "process gone"),
            Self::Denied(e) => write!(f, "denied (error {e})"),
            Self::Failed(e) => write!(f, "failed (error {e})"),
        }
    }
}

impl std::error::Error for HostError {}

/// The membership check's answer for one PID, before identity is confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Sandboxed, allow marker readable, deny marker not.
    Member,
    /// Not sandboxed, or the pair answered any other way.
    NotMember,
    /// The check failed; the value is the OS error code.
    Unknown(i32),
}

/// Signals the algorithm sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// `SIGSTOP`: freeze, so the process cannot create more processes.
    Stop,
    /// `SIGKILL`.
    Kill,
}

/// What containment needs from the operating system.
pub trait Host {
    /// PID of the calling (kernel) process. It is never a member.
    fn self_pid(&self) -> Pid;
    /// Effective UID of the calling process.
    fn self_uid(&self) -> u32;
    /// Every PID in the system, as one snapshot. An error, or a result that may
    /// be truncated, is a failed enumeration.
    fn list_pids(&self) -> Result<Vec<Pid>, HostError>;
    /// Identity and state of the process now holding `pid`. Zombies are reported
    /// with [`RunState::Zombie`], not as gone. Refused ([`HostError::Denied`])
    /// for a process the kernel may not inspect, normally another effective
    /// user's.
    fn info(&self, pid: Pid) -> Result<ProcInfo, HostError>;
    /// Identity, state and user IDs of the process now holding `pid`, from the
    /// queries any user may make. For a process [`Host::info`] refuses. The
    /// kernel-unique ID is read first, so a caller that brackets a check with
    /// two calls and compares their IDs knows the user IDs of the first call
    /// belong to the instance that was checked. `started` may be `None`.
    fn foreign_info(&self, pid: Pid) -> Result<ProcInfo, HostError>;
    /// Now, on the monotonic clock [`ProcInfo::started`] is read on (on macOS
    /// `mach_absolute_time` units).
    fn clock(&self) -> u64;
    /// The membership check for whatever process holds `pid` at the moment of the
    /// call. The caller must bracket it with [`Host::info`] to know which instance
    /// answered: on macOS a PID with no process answers like a non-member.
    fn classify(&self, pid: Pid, markers: &MarkerPair) -> Verdict;
    /// Audit token of the process now holding `pid`.
    fn token(&self, pid: Pid) -> Result<AuditToken, HostError>;
    /// Signal exactly the instance named by `token`.
    fn signal(&self, token: &AuditToken, sig: Signal) -> Result<(), HostError>;
    /// Reap `pid` if it is an exited child of the caller. Returns true when it was
    /// reaped or is not (or no longer) the caller's child.
    fn reap_child(&self, pid: Pid) -> bool;
    /// Pause between rounds.
    fn pause(&self, d: Duration);
}
