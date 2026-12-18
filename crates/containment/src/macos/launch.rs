//! The gated launch: the only way a session's first process starts.
//!
//! See the crate documentation for the sequence, its durable records and the
//! outcome of a failure or crash at each boundary.
//!
//! Unsafe code is allowed in this module only for `posix_spawn`, pipes, `poll`,
//! `read` and `write` on descriptors this module owns.
#![allow(unsafe_code)]

use std::ffi::CString;
use std::fmt;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use libc::{c_char, c_int, c_void};

use super::selftest::SelfTestProof;
use super::sys::{MacHost, check_parts, cstrings, kill_own_child, wait_own_child};

/// How the gate exited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateExit {
    /// Exit code.
    Code(i32),
    /// Terminating signal.
    Signal(i32),
}

/// Reap the gate (the caller's own child) if it has exited, within 500 ms.
fn gate_exit(pid: Pid) -> Option<GateExit> {
    let st = wait_own_child(pid, Duration::from_millis(500))?;
    Some(if libc::WIFSIGNALED(st) {
        GateExit::Signal(libc::WTERMSIG(st))
    } else {
        GateExit::Code(libc::WEXITSTATUS(st))
    })
}
use crate::host::{Host, HostError, Pid, Verdict};
use crate::journal::{EndRecord, JournalError, JournalRecord, LaunchJournal, ProcessIdentity};
use crate::markers::{MarkerError, MarkerPair, MarkerStore};
use crate::ports::RelayPorts;
use crate::profile::{AgentProfile, ProfileError, SetidScanError};
use crate::session::SessionId;
use crate::terminate::{EndOutcome, EndPolicy, terminate};

/// How the session profile is applied to the gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyMode {
    /// `/usr/bin/sandbox-exec -p PROFILE gate …`: the profile is applied by the
    /// system tool before the gate starts, so the gate never runs unsandboxed.
    /// The profile text is visible in `sandbox-exec`'s arguments until it execs
    /// the gate.
    SandboxExec,
    /// The gate reads the profile from a pipe and applies it itself with
    /// `sandbox_init` before reporting ready. Keeps the profile out of argv.
    InGate,
}

/// The boundaries of the gated launch, in order. A failpoint fires *after* the
/// named step completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    /// Markers exist; no intent recorded.
    MarkersCreated,
    /// Intent is durable; nothing spawned.
    IntentRecorded,
    /// The gate was spawned; it has not reported ready.
    Spawned,
    /// The gate reported ready inside the profile.
    Ready,
    /// The gate was confirmed a member, by identity.
    Confirmed,
    /// Registration is durable; the gate is not released.
    Registered,
    /// The gate was released and the session's program started.
    Released,
}

/// How a session's standard descriptor is set up.
#[derive(Debug)]
pub enum StdioSpec {
    /// `/dev/null`.
    Null,
    /// The kernel's own descriptor.
    Inherit,
    /// A descriptor the caller owns (for example one end of a pipe).
    Fd(OwnedFd),
}

/// A request to start a session.
#[derive(Debug)]
pub struct LaunchRequest {
    /// Session.
    pub session: SessionId,
    /// The session's profile inputs. The launch adds the markers and the gate,
    /// the kernel's records and marker root to [`AgentProfile::protected`], and
    /// every setid executable under the exec roots to
    /// [`AgentProfile::setid_denied`]; the caller cannot skip either.
    pub profile: AgentProfile,
    /// The session's first program and its arguments; `argv[0]` is absolute.
    pub argv: Vec<String>,
    /// Its whole environment. `DYLD_*` variables are refused.
    pub env: Vec<(String, String)>,
    /// Working directory.
    pub cwd: Option<PathBuf>,
    /// Standard input, output and error.
    pub stdio: [StdioSpec; 3],
    /// How long the gate may take to report ready, and to exec.
    pub ready_timeout: Duration,
}

/// A running, registered session.
#[derive(Debug)]
pub struct Session {
    id: SessionId,
    pair: MarkerPair,
    root: ProcessIdentity,
}

impl Session {
    /// The session.
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Its marker pair.
    pub fn markers(&self) -> &MarkerPair {
        &self.pair
    }

    /// The registered root (the gate, which exec'd into the first program).
    pub fn root(&self) -> ProcessIdentity {
        self.root
    }
}

/// Why a launch failed.
#[derive(Debug)]
pub enum LaunchFailure {
    /// The request is malformed.
    Request(&'static str),
    /// Markers could not be created.
    Markers(MarkerError),
    /// The setid scan of the exec roots failed, or a named executable is setid.
    Setid(SetidScanError),
    /// The profile could not be rendered.
    Profile(ProfileError),
    /// The profile could not be rendered, and removing the markers created for
    /// it also failed. Nothing was recorded or spawned; recovery removes the
    /// markers as an orphan.
    ProfileMarkersKept(ProfileError, MarkerError),
    /// A journal write failed at this boundary's step.
    Journal(Boundary, JournalError),
    /// `posix_spawn` failed with this error.
    Spawn(i32),
    /// The gate could not apply the profile; the text is its diagnostic.
    ProfileRejected(String),
    /// The gate exited before reporting ready (for example `sandbox-exec`
    /// refusing the profile), with how it exited if that was observed. The gate's
    /// own codes: 64 bad arguments, 70 profile unreadable, 71 profile rejected,
    /// 72 status pipe unwritable.
    GateExited(Option<GateExit>),
    /// The gate did not report ready in time.
    ReadyTimeout,
    /// The gate's membership check did not say member. Raw check answers are
    /// given as (sandboxed, allow marker, deny marker); a member gives (1, 0, 1).
    NotMember(Verdict, [Result<c_int, i32>; 3]),
    /// The gate could not be identified (identity changed, or inaccessible).
    Identity(HostError),
    /// The gate's parent is not this process.
    NotOurChild(Pid),
    /// Releasing the gate failed with this error.
    Release(i32),
    /// The program could not be executed; the value is the exec errno.
    Exec(i32),
    /// The exec result did not arrive in time.
    ExecUnconfirmed,
    /// Reading the gate's status pipe failed with this error.
    StatusPipe(i32),
    /// This containment instance was not admitted: no passed self-test was
    /// presented, or its lock was not taken ([`Containment::admit`]). Nothing
    /// was created or spawned.
    NotAdmitted,
    /// The profile's relay port is quarantined: a process of a launch not
    /// shown finished may still dial it ([`Containment::ports`]). Nothing was
    /// created or spawned.
    PortQuarantined(u16),
}

/// Why [`Containment::admit`] refused.
#[derive(Debug)]
pub enum AdmitError {
    /// The proof is for another gate executable.
    GateMismatch {
        /// The gate the self-test ran.
        tested: PathBuf,
        /// This instance's gate.
        ours: PathBuf,
    },
    /// The proof is for the other way of applying the profile.
    ModeMismatch {
        /// The mode the self-test ran.
        tested: ApplyMode,
        /// This instance's mode.
        ours: ApplyMode,
    },
    /// Another containment instance (in this or another process) holds the
    /// lock on this marker root.
    LockHeld(PathBuf),
    /// The marker root could not be opened or locked.
    Lock(PathBuf, std::io::Error),
}

impl fmt::Display for AdmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GateMismatch { tested, ours } => write!(
                f,
                "the self-test ran gate {}, this instance uses {}",
                tested.display(),
                ours.display()
            ),
            Self::ModeMismatch { tested, ours } => {
                write!(
                    f,
                    "the self-test ran {tested:?}, this instance uses {ours:?}"
                )
            }
            Self::LockHeld(p) => write!(f, "another instance holds the lock on {}", p.display()),
            Self::Lock(p, e) => write!(f, "locking {}: {e}", p.display()),
        }
    }
}

impl std::error::Error for AdmitError {}

/// What admission holds for the instance's life: the exclusive lock on the
/// marker root, which guards launches (see [`Containment::admit`] for what it
/// does not cover). Released when the instance is dropped.
#[derive(Debug)]
struct Admission {
    _lock: std::fs::File,
}

impl fmt::Display for LaunchFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// What cleanup after a failed launch achieved.
#[derive(Debug)]
pub struct Cleanup {
    /// Termination outcome for whatever the attempt had started.
    pub outcome: EndOutcome,
    /// Failure recording the outcome or removing the markers, if any (the
    /// session then stays unresolved for recovery).
    pub record_error: Option<String>,
}

/// A failed launch. No untrusted code ran unless `stage` is
/// [`Boundary::Registered`] or later and the failure is [`LaunchFailure::Journal`]
/// after release; `cleanup` says whether the attempt was shown to leave nothing.
#[derive(Debug)]
pub struct LaunchError {
    /// Last boundary completed before the failure, if any.
    pub stage: Option<Boundary>,
    /// What failed.
    pub failure: LaunchFailure,
    /// Termination and recording of the attempt, when markers existed.
    pub cleanup: Option<Box<Cleanup>>,
}

impl fmt::Display for LaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "launch failed after {:?}: {}", self.stage, self.failure)?;
        if let Some(c) = &self.cleanup {
            write!(f, "; cleanup quiesced={}", c.outcome.is_quiesced())?;
        }
        Ok(())
    }
}

impl std::error::Error for LaunchError {}

/// Failure recording a session's end.
#[derive(Debug)]
pub struct EndError {
    /// The termination outcome, which was not (fully) recorded.
    pub outcome: Box<EndOutcome>,
    /// The journal or marker failure.
    pub error: String,
}

/// Hook called after each boundary (tests use it to simulate a kernel crash).
pub type Failpoint = Box<dyn Fn(Boundary) + Send + Sync>;

/// Gated launch and termination for one kernel.
pub struct Containment<J: LaunchJournal> {
    host: MacHost,
    journal: J,
    markers: MarkerStore,
    gate: PathBuf,
    records: Vec<PathBuf>,
    mode: ApplyMode,
    policy: EndPolicy,
    failpoint: Option<Failpoint>,
    admission: Option<Admission>,
    ports: RelayPorts,
}

impl<J: LaunchJournal + fmt::Debug> fmt::Debug for Containment<J> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Containment")
            .field("journal", &self.journal)
            .field("markers", &self.markers)
            .field("gate", &self.gate)
            .field("records", &self.records)
            .field("mode", &self.mode)
            .field("policy", &self.policy)
            .field("failpoint", &self.failpoint.is_some())
            .field("admitted", &self.admission.is_some())
            .finish()
    }
}

struct Pipe {
    r: OwnedFd,
    w: OwnedFd,
}

fn pipe() -> Result<Pipe, i32> {
    let mut fds = [0 as c_int; 2];
    // SAFETY: fds has room for two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
    }
    for fd in fds {
        // SAFETY: fd is a descriptor just returned by pipe.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // Writes to a pipe whose reader died fail with EPIPE instead of a signal.
    // SAFETY: fds[1] is a valid descriptor.
    unsafe { libc::fcntl(fds[1], F_SETNOSIGPIPE, 1) };
    // SAFETY: each descriptor is owned exactly once from here on.
    Ok(unsafe {
        Pipe {
            r: OwnedFd::from_raw_fd(fds[0]),
            w: OwnedFd::from_raw_fd(fds[1]),
        }
    })
}

enum ReadResult {
    Byte(u8, Vec<u8>),
    Eof,
    Timeout,
    Error(i32),
}

/// Wait up to `timeout` for data, then read what is there.
fn read_with_timeout(fd: RawFd, timeout: Duration) -> ReadResult {
    let mut p = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = c_int::try_from(timeout.as_millis()).unwrap_or(c_int::MAX);
    loop {
        // SAFETY: p is a single valid pollfd.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r == 0 {
            return ReadResult::Timeout;
        }
        if r < 0 {
            let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if e == libc::EINTR {
                continue;
            }
            return ReadResult::Error(e);
        }
        break;
    }
    let mut buf = [0u8; 512];
    // SAFETY: buf is writable for its length.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
    match n {
        0 => ReadResult::Eof,
        n if n < 0 => {
            ReadResult::Error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
        }
        n => ReadResult::Byte(buf[0], buf[1..n as usize].to_vec()),
    }
}

fn write_all(fd: RawFd, mut data: &[u8]) -> Result<(), i32> {
    while !data.is_empty() {
        // SAFETY: data is readable for its length.
        let n = unsafe { libc::write(fd, data.as_ptr() as *const c_void, data.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if e == libc::EINTR {
                continue;
            }
            return Err(e);
        }
        data = &data[n as usize..];
    }
    Ok(())
}

/// `F_SETNOSIGPIPE` from `<sys/fcntl.h>`.
const F_SETNOSIGPIPE: c_int = 73;
const SPAWN_SETPGROUP: libc::c_short = 0x0002;
const SPAWN_SETSIGDEF: libc::c_short = 0x0004;
const SPAWN_SETSIGMASK: libc::c_short = 0x0008;
const SPAWN_CLOEXEC_DEFAULT: libc::c_short = 0x4000;

unsafe extern "C" {
    fn posix_spawn_file_actions_addinherit_np(
        fa: *mut libc::posix_spawn_file_actions_t,
        fd: c_int,
    ) -> c_int;
    fn posix_spawn_file_actions_addchdir_np(
        fa: *mut libc::posix_spawn_file_actions_t,
        path: *const c_char,
    ) -> c_int;
}

struct Spawned {
    pid: Pid,
    status_r: OwnedFd,
    go_w: OwnedFd,
}

/// Spawn the gate with fd 3 = status (gate writes), fd 4 = go (gate reads) and,
/// in [`ApplyMode::InGate`], fd 5 = profile (gate reads). Every other descriptor
/// is closed in the child.
fn spawn_gate(
    argv: &[CString],
    env: &[CString],
    cwd: Option<&CString>,
    stdio: &[StdioSpec; 3],
    profile_fd: Option<&OwnedFd>,
) -> Result<Spawned, i32> {
    let status = pipe()?;
    let go = pipe()?;
    let null = c"/dev/null";
    // File actions run in order, so a source descriptor numbered 0 to 5 could be
    // overwritten by an earlier dup2 before it is copied. Copy every source above
    // that range first; the copies close when this function returns.
    let lift = |fd: RawFd| -> Result<OwnedFd, i32> {
        // SAFETY: fd is a valid descriptor owned by the caller.
        let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 10) };
        if n < 0 {
            return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
        }
        // SAFETY: n is a new descriptor owned only here.
        Ok(unsafe { OwnedFd::from_raw_fd(n) })
    };
    let mut lifted_stdio: Vec<Option<OwnedFd>> = Vec::with_capacity(3);
    for s in stdio {
        lifted_stdio.push(match s {
            StdioSpec::Fd(fd) => Some(lift(fd.as_raw_fd())?),
            _ => None,
        });
    }
    let status_src = lift(status.w.as_raw_fd())?;
    let go_src = lift(go.r.as_raw_fd())?;
    let profile_src = match profile_fd {
        Some(p) => Some(lift(p.as_raw_fd())?),
        None => None,
    };
    // SAFETY: the attribute and file-action objects are initialised before use
    // and destroyed on every path; all pointers passed outlive posix_spawn.
    unsafe {
        let mut fa: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
        let mut at: libc::posix_spawnattr_t = std::ptr::null_mut();
        libc::posix_spawn_file_actions_init(&mut fa);
        libc::posix_spawnattr_init(&mut at);
        let mut rc = 0;
        for (i, s) in stdio.iter().enumerate() {
            let target = i as c_int;
            rc |= match (s, &lifted_stdio[i]) {
                (StdioSpec::Null, _) => libc::posix_spawn_file_actions_addopen(
                    &mut fa,
                    target,
                    null.as_ptr(),
                    libc::O_RDWR,
                    0,
                ),
                (StdioSpec::Inherit, _) => posix_spawn_file_actions_addinherit_np(&mut fa, target),
                (StdioSpec::Fd(_), Some(src)) => {
                    libc::posix_spawn_file_actions_adddup2(&mut fa, src.as_raw_fd(), target)
                }
                (StdioSpec::Fd(_), None) => libc::EINVAL,
            };
        }
        rc |= libc::posix_spawn_file_actions_adddup2(&mut fa, status_src.as_raw_fd(), 3);
        rc |= libc::posix_spawn_file_actions_adddup2(&mut fa, go_src.as_raw_fd(), 4);
        if let Some(p) = &profile_src {
            rc |= libc::posix_spawn_file_actions_adddup2(&mut fa, p.as_raw_fd(), 5);
        }
        if let Some(c) = cwd {
            rc |= posix_spawn_file_actions_addchdir_np(&mut fa, c.as_ptr());
        }
        let mut all: libc::sigset_t = std::mem::zeroed();
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::sigemptyset(&mut none);
        rc |= libc::posix_spawnattr_setsigdefault(&mut at, &all);
        rc |= libc::posix_spawnattr_setsigmask(&mut at, &none);
        rc |= libc::posix_spawnattr_setpgroup(&mut at, 0);
        rc |= libc::posix_spawnattr_setflags(
            &mut at,
            SPAWN_CLOEXEC_DEFAULT | SPAWN_SETSIGDEF | SPAWN_SETSIGMASK | SPAWN_SETPGROUP,
        );
        let mut ap: Vec<*mut c_char> = argv.iter().map(|a| a.as_ptr() as *mut c_char).collect();
        ap.push(std::ptr::null_mut());
        let mut ep: Vec<*mut c_char> = env.iter().map(|a| a.as_ptr() as *mut c_char).collect();
        ep.push(std::ptr::null_mut());
        let mut pid: Pid = 0;
        if rc == 0 {
            rc = libc::posix_spawn(
                &mut pid,
                argv[0].as_ptr(),
                &fa,
                &at,
                ap.as_ptr(),
                ep.as_ptr(),
            );
        } else {
            rc = libc::EINVAL;
        }
        libc::posix_spawn_file_actions_destroy(&mut fa);
        libc::posix_spawnattr_destroy(&mut at);
        if rc != 0 {
            return Err(rc);
        }
        drop(status.w);
        drop(go.r);
        Ok(Spawned {
            pid,
            status_r: status.r,
            go_w: go.w,
        })
    }
}

/// Complete a session's profile inputs with what the launch never leaves to the
/// caller: every setid executable under the exec roots is denied (the scan
/// always runs), and the kernel's `records` and `marker_root` are protected.
/// Refuses an empty `records`: the kernel always has records to keep from a
/// session.
fn complete_profile(
    mut profile: AgentProfile,
    records: &[PathBuf],
    marker_root: &Path,
) -> Result<AgentProfile, LaunchFailure> {
    if records.is_empty() {
        return Err(LaunchFailure::Request(
            "no kernel records to protect from the session",
        ));
    }
    profile
        .deny_setid_executables()
        .map_err(LaunchFailure::Setid)?;
    for p in records.iter().map(PathBuf::as_path).chain([marker_root]) {
        if !profile.protected.iter().any(|q| q == p) {
            profile.protected.push(p.to_path_buf());
        }
    }
    Ok(profile)
}

impl<J: LaunchJournal> Containment<J> {
    /// A containment instance. `gate` is the canonical path of the
    /// `mitzo-containment-gate` executable. `records` are the canonical paths of
    /// the kernel's records (its journal among them): every launch protects
    /// them and the marker root, whatever the request's profile says, and a
    /// launch is refused while `records` is empty.
    ///
    /// The instance launches nothing until it is admitted
    /// ([`admit`](Self::admit)) with the proof of a passed self-test.
    pub fn new(
        journal: J,
        markers: MarkerStore,
        gate: PathBuf,
        records: Vec<PathBuf>,
        mode: ApplyMode,
        policy: EndPolicy,
    ) -> Self {
        Self {
            host: MacHost::new(),
            journal,
            markers,
            gate,
            records,
            mode,
            policy,
            failpoint: None,
            admission: None,
            ports: RelayPorts::new(),
        }
    }

    /// The relay ports held for the quarantine. The kernel rebinds its
    /// quarantined ports here at start, before the self-test and admission
    /// (step R1), reserves each relay's port here (rows S1 and S8), and
    /// releases one when its launch is recorded quiesced (row S5).
    pub fn ports(&self) -> &RelayPorts {
        &self.ports
    }

    /// See [`ports`](Self::ports).
    pub fn ports_mut(&mut self) -> &mut RelayPorts {
        &mut self.ports
    }

    /// Admit this instance: from now on it may launch sessions. Needs the
    /// proof of a self-test that passed on this machine with this instance's
    /// gate and apply mode ([`SelfTestReport::proof`](super::SelfTestReport::proof)),
    /// and takes an exclusive lock on the marker root, held until the
    /// instance is dropped. The admission of a second instance over the same
    /// marker root, in this process or another, is refused, so it can launch
    /// nothing.
    ///
    /// **What the lock does not cover.** It is taken at admission and guards
    /// launches only. It does not cover what a caller does before admitting:
    /// opening the journal (`FileJournal::open` truncates a trailing partial
    /// record, which could be another kernel's write in progress) or running
    /// [`recover`](crate::recovery::recover) on the journal and markers. It
    /// does not exclude two instances that share a journal but not a marker
    /// root. Those are excluded by the kernel's lock on its data directory,
    /// which holds the journal and the marker root and is taken (step R0)
    /// before the kernel opens anything; a caller of this crate that is not
    /// the kernel must hold an equivalent lock before opening the journal.
    /// This lock is the second, local guarantee that no instance launches
    /// without a proof and that two admitted instances never launch over one
    /// marker root.
    pub fn admit(&mut self, proof: &SelfTestProof) -> Result<(), AdmitError> {
        if proof.gate() != self.gate {
            return Err(AdmitError::GateMismatch {
                tested: proof.gate().to_path_buf(),
                ours: self.gate.clone(),
            });
        }
        if proof.mode() != self.mode {
            return Err(AdmitError::ModeMismatch {
                tested: proof.mode(),
                ours: self.mode,
            });
        }
        if self.admission.is_some() {
            return Ok(());
        }
        let root = self.markers.root().to_path_buf();
        // The lock is on the marker root directory itself, not on a file in
        // it: recovery removes every stray file it finds there.
        let dir = std::fs::File::open(&root).map_err(|e| AdmitError::Lock(root.clone(), e))?;
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let e = std::io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
                AdmitError::LockHeld(root)
            } else {
                AdmitError::Lock(root, e)
            });
        }
        self.admission = Some(Admission { _lock: dir });
        Ok(())
    }

    /// Whether [`admit`](Self::admit) succeeded.
    pub fn is_admitted(&self) -> bool {
        self.admission.is_some()
    }

    /// Install a hook called after each boundary.
    pub fn set_failpoint(&mut self, f: Failpoint) {
        self.failpoint = Some(f);
    }

    /// The journal.
    pub fn journal(&self) -> &J {
        &self.journal
    }

    /// The marker store.
    pub fn markers(&self) -> &MarkerStore {
        &self.markers
    }

    /// The termination policy.
    pub fn policy(&self) -> &EndPolicy {
        &self.policy
    }

    /// The host.
    pub fn host(&self) -> &MacHost {
        &self.host
    }

    /// The gate executable.
    pub fn gate(&self) -> &Path {
        &self.gate
    }

    fn at(&self, b: Boundary) {
        if let Some(f) = &self.failpoint {
            f(b);
        }
    }

    /// Start a session through the gate. On success the session's program is
    /// running and the session is registered; on any failure, everything the
    /// attempt started has been ended (see [`LaunchError::cleanup`]). Refused,
    /// with nothing created, unless the instance was admitted.
    pub fn launch(&self, req: LaunchRequest) -> Result<Session, LaunchError> {
        let refuse = |failure| {
            Err(LaunchError {
                stage: None,
                failure,
                cleanup: None,
            })
        };
        if self.admission.is_none() {
            return refuse(LaunchFailure::NotAdmitted);
        }
        if let Some(p) = req.profile.relay_port
            && self.ports.is_quarantined(p)
        {
            return refuse(LaunchFailure::PortQuarantined(p));
        }
        self.launch_unadmitted(req)
    }

    /// The launch, without the admission check. Only the self-test, which is
    /// what produces the proof, launches through this.
    pub(crate) fn launch_unadmitted(&self, req: LaunchRequest) -> Result<Session, LaunchError> {
        let LaunchRequest {
            session,
            profile,
            argv,
            env,
            cwd,
            stdio,
            ready_timeout,
        } = req;
        let fail = |stage, failure| LaunchError {
            stage,
            failure,
            cleanup: None,
        };
        if argv.is_empty() || !argv[0].starts_with('/') {
            return Err(fail(
                None,
                LaunchFailure::Request("argv[0] must be an absolute path"),
            ));
        }
        if env.iter().any(|(k, _)| k.starts_with("DYLD_")) {
            return Err(fail(
                None,
                LaunchFailure::Request("DYLD_ variables are refused"),
            ));
        }
        let env_c = cstrings(env.iter().map(|(k, v)| format!("{k}={v}")));
        let argv_c = cstrings(&argv);
        let cwd_c = cwd
            .as_ref()
            .map(|c| CString::new(c.as_os_str().as_encoded_bytes()).ok());
        let (Some(env_c), Some(argv_c)) = (env_c, argv_c) else {
            return Err(fail(
                None,
                LaunchFailure::Request("argv or env contains NUL"),
            ));
        };
        let cwd_c = match cwd_c {
            Some(None) => return Err(fail(None, LaunchFailure::Request("cwd contains NUL"))),
            Some(Some(c)) => Some(c),
            None => None,
        };

        let profile = complete_profile(profile, &self.records, self.markers.root())
            .map_err(|f| fail(None, f))?;

        let pair = self
            .markers
            .create(&session)
            .map_err(|e| fail(None, LaunchFailure::Markers(e)))?;
        self.at(Boundary::MarkersCreated);
        let rendered = match profile.render(pair.allow(), pair.deny(), &self.gate) {
            Ok(r) => r,
            Err(e) => {
                // Nothing recorded or spawned: the markers are just removed.
                let failure = match self.markers.remove(&session) {
                    Ok(()) => LaunchFailure::Profile(e),
                    Err(m) => LaunchFailure::ProfileMarkersKept(e, m),
                };
                return Err(fail(Some(Boundary::MarkersCreated), failure));
            }
        };
        self.launch_text(
            session,
            pair,
            rendered.text,
            argv_c,
            env_c,
            cwd_c,
            stdio,
            ready_timeout,
        )
    }

    /// The launch sequence after the profile is rendered. Separate so the
    /// self-test can present a profile the sandbox must reject.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn launch_text(
        &self,
        session: SessionId,
        pair: MarkerPair,
        text: String,
        argv_c: Vec<CString>,
        env_c: Vec<CString>,
        cwd_c: Option<CString>,
        stdio: [StdioSpec; 3],
        ready_timeout: Duration,
    ) -> Result<Session, LaunchError> {
        let no_cleanup = |stage, failure| LaunchError {
            stage,
            failure,
            cleanup: None,
        };
        if let Err(e) = self.journal.record(&JournalRecord::intent(&session, &pair)) {
            // Not confirmed durable, so nothing may be spawned. The markers are
            // kept: if the record is absent, recovery removes them as an
            // orphan; if a write whose rollback failed left it present,
            // recovery needs them to show the session empty.
            return Err(no_cleanup(
                Some(Boundary::MarkersCreated),
                LaunchFailure::Journal(Boundary::IntentRecorded, e),
            ));
        }
        self.at(Boundary::IntentRecorded);

        let Some(text_c) = CString::new(text).ok() else {
            return Err(self.abort(
                &session,
                &pair,
                None,
                Boundary::IntentRecorded,
                LaunchFailure::Request("profile contains NUL"),
            ));
        };
        let gate_c = match CString::new(self.gate.as_os_str().as_encoded_bytes()) {
            Ok(g) => g,
            Err(_) => {
                return Err(self.abort(
                    &session,
                    &pair,
                    None,
                    Boundary::IntentRecorded,
                    LaunchFailure::Request("gate path contains NUL"),
                ));
            }
        };
        let mut spawn_argv: Vec<CString> = match self.mode {
            ApplyMode::SandboxExec => vec![
                c"/usr/bin/sandbox-exec".into(),
                c"-p".into(),
                text_c.clone(),
                gate_c,
                c"exec".into(),
            ],
            ApplyMode::InGate => vec![gate_c, c"init".into()],
        };
        spawn_argv.push(c"--".into());
        spawn_argv.extend(argv_c);
        let profile_pipe = match self.mode {
            ApplyMode::InGate => match pipe() {
                Ok(p) => Some(p),
                Err(e) => {
                    return Err(self.abort(
                        &session,
                        &pair,
                        None,
                        Boundary::IntentRecorded,
                        LaunchFailure::Spawn(e),
                    ));
                }
            },
            ApplyMode::SandboxExec => None,
        };
        let spawned = match spawn_gate(
            &spawn_argv,
            &env_c,
            cwd_c.as_ref(),
            &stdio,
            profile_pipe.as_ref().map(|p| &p.r),
        ) {
            Ok(s) => s,
            Err(e) => {
                return Err(self.abort(
                    &session,
                    &pair,
                    None,
                    Boundary::IntentRecorded,
                    LaunchFailure::Spawn(e),
                ));
            }
        };
        drop(stdio);
        let pid = spawned.pid;
        self.at(Boundary::Spawned);
        if let Some(p) = profile_pipe {
            drop(p.r);
            let r = write_all(p.w.as_raw_fd(), text_c.as_bytes());
            drop(p.w);
            if r.is_err() {
                // The gate died before reading its profile; it ran nothing.
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Spawned,
                    LaunchFailure::GateExited(gate_exit(pid)),
                ));
            }
        }

        match read_with_timeout(spawned.status_r.as_raw_fd(), ready_timeout) {
            ReadResult::Byte(b'R', _) => {}
            ReadResult::Byte(b'E', msg) => {
                let m = String::from_utf8_lossy(&msg).into_owned();
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Spawned,
                    LaunchFailure::ProfileRejected(m),
                ));
            }
            ReadResult::Byte(..) | ReadResult::Eof => {
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Spawned,
                    LaunchFailure::GateExited(gate_exit(pid)),
                ));
            }
            ReadResult::Error(e) => {
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Spawned,
                    LaunchFailure::StatusPipe(e),
                ));
            }
            ReadResult::Timeout => {
                kill_own_child(pid);
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Spawned,
                    LaunchFailure::ReadyTimeout,
                ));
            }
        }
        self.at(Boundary::Ready);

        let root = match self.confirm(pid, &pair) {
            Ok(r) => r,
            Err(f) => return Err(self.abort(&session, &pair, Some(pid), Boundary::Ready, f)),
        };
        self.at(Boundary::Confirmed);

        if let Err(e) = self.journal.record(&JournalRecord::Registered {
            session: session.clone(),
            root,
        }) {
            return Err(self.abort(
                &session,
                &pair,
                Some(pid),
                Boundary::Confirmed,
                LaunchFailure::Journal(Boundary::Registered, e),
            ));
        }
        self.at(Boundary::Registered);

        let released = write_all(spawned.go_w.as_raw_fd(), b"G");
        drop(spawned.go_w);
        if let Err(e) = released {
            return Err(self.abort(
                &session,
                &pair,
                Some(pid),
                Boundary::Registered,
                LaunchFailure::Release(e),
            ));
        }
        // The gate set close-on-exec on the status pipe after reporting ready:
        // end-of-file means the exec succeeded; 'X' and an errno means it failed.
        match read_with_timeout(spawned.status_r.as_raw_fd(), ready_timeout) {
            ReadResult::Eof => {}
            ReadResult::Byte(b'X', rest) if rest.len() >= 4 => {
                let e = i32::from_ne_bytes([rest[0], rest[1], rest[2], rest[3]]);
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Registered,
                    LaunchFailure::Exec(e),
                ));
            }
            _ => {
                return Err(self.abort(
                    &session,
                    &pair,
                    Some(pid),
                    Boundary::Registered,
                    LaunchFailure::ExecUnconfirmed,
                ));
            }
        }
        if let Err(e) = self.journal.record(&JournalRecord::Released {
            session: session.clone(),
        }) {
            return Err(self.abort(
                &session,
                &pair,
                Some(pid),
                Boundary::Registered,
                LaunchFailure::Journal(Boundary::Released, e),
            ));
        }
        self.at(Boundary::Released);
        Ok(Session {
            id: session,
            pair,
            root,
        })
    }

    /// Identity-safe membership confirmation of the gate.
    fn confirm(&self, pid: Pid, pair: &MarkerPair) -> Result<ProcessIdentity, LaunchFailure> {
        let h = &self.host;
        let before = h.info(pid).map_err(LaunchFailure::Identity)?;
        if before.ppid != h.self_pid() {
            return Err(LaunchFailure::NotOurChild(before.ppid));
        }
        let t1 = h.token(pid).map_err(LaunchFailure::Identity)?;
        let v = h.classify(pid, pair);
        if v != Verdict::Member {
            return Err(LaunchFailure::NotMember(v, check_parts(pid, pair)));
        }
        let t2 = h.token(pid).map_err(LaunchFailure::Identity)?;
        let after = h.info(pid).map_err(LaunchFailure::Identity)?;
        if t1 != t2 || after.uniqueid != before.uniqueid || t1.pid() != pid {
            return Err(LaunchFailure::Identity(HostError::Gone));
        }
        Ok(ProcessIdentity {
            pid,
            pidversion: t1.pidversion(),
            uniqueid: before.uniqueid,
        })
    }

    /// Fail closed: the gate (if any) is not released, so it exits on its own;
    /// end the session regardless, then record the outcome.
    fn abort(
        &self,
        session: &SessionId,
        pair: &MarkerPair,
        child: Option<Pid>,
        stage: Boundary,
        failure: LaunchFailure,
    ) -> LaunchError {
        let (outcome, record_error) = self.finish(session, pair, child);
        LaunchError {
            stage: Some(stage),
            failure,
            cleanup: Some(Box::new(Cleanup {
                outcome,
                record_error,
            })),
        }
    }

    fn finish(
        &self,
        session: &SessionId,
        pair: &MarkerPair,
        child: Option<Pid>,
    ) -> (EndOutcome, Option<String>) {
        let outcome = terminate(&self.host, pair, child, &self.policy);
        if let Some(c) = child {
            // The root is our child: make sure it is reaped.
            for _ in 0..200 {
                if self.host.reap_child(c) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let record = match &outcome {
            EndOutcome::Quiesced(_) => EndRecord::Quiesced,
            EndOutcome::Unavailable(u) => EndRecord::Unavailable(format!("{:?}", u.reason)),
        };
        if let Err(e) = self.journal.record(&JournalRecord::Ended {
            session: session.clone(),
            outcome: record,
        }) {
            return (outcome, Some(format!("recording end: {e}")));
        }
        if outcome.is_quiesced() {
            if let Err(e) = self.markers.remove(session) {
                return (outcome, Some(format!("removing markers: {e}")));
            }
            if let Err(e) = self.journal.record(&JournalRecord::MarkersRemoved {
                session: session.clone(),
            }) {
                return (outcome, Some(format!("recording marker removal: {e}")));
            }
        }
        (outcome, None)
    }

    /// End a session: stop every member, kill them, and confirm with clean
    /// scans; record the outcome; remove the markers only after a recorded
    /// quiescence. An unavailable outcome leaves the markers in place for
    /// recovery to retry.
    pub fn end(&self, session: Session) -> Result<EndOutcome, EndError> {
        let (outcome, err) = self.finish(&session.id, &session.pair, Some(session.root.pid));
        match err {
            None => Ok(outcome),
            Some(error) => Err(EndError {
                outcome: Box::new(outcome),
                error,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::profile::Role;

    const RECORDS: &str = "/kernel/records";
    const MARKERS: &str = "/kernel/markers";

    fn profile(exec_root: &Path) -> AgentProfile {
        AgentProfile {
            tag: "s1".into(),
            exec_roots: vec![exec_root.to_path_buf()],
            read_roots: vec!["/work/s1".into()],
            write_roots: vec!["/work/s1/repo".into()],
            session_tmp: "/work/tmp-s1".into(),
            ..AgentProfile::default()
        }
    }

    fn complete(p: AgentProfile) -> Result<AgentProfile, LaunchFailure> {
        complete_profile(p, &[RECORDS.into()], Path::new(MARKERS))
    }

    fn render(p: &AgentProfile) -> Result<String, ProfileError> {
        p.render(
            Path::new("/kernel/markers/s1/ma"),
            Path::new("/kernel/markers/s1/mb"),
            Path::new("/kernel/bin/gate"),
        )
        .map(|r| r.text)
    }

    #[test]
    fn launch_denies_setid_executables_without_the_caller_asking() {
        let t = crate::testutil::TempDir::new("launch-setid");
        let bin = t.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let su = bin.join("su");
        fs::write(&su, b"").unwrap();
        fs::set_permissions(&su, fs::Permissions::from_mode(0o4755)).unwrap();
        if fs::metadata(&su).unwrap().permissions().mode() & 0o4000 == 0 {
            // Some sandboxes (an agent's own) silently strip setid bits.
            eprintln!("setid bits cannot be set here; skipping");
            return;
        }
        // The caller never called `deny_setid_executables`.
        let p = profile(&bin);
        assert!(p.setid_denied.is_empty());
        let done = complete(p).unwrap();
        assert_eq!(done.setid_denied, vec![su.clone()]);
        let deny = format!("(deny process-exec* (literal \"{}\"))", su.display());
        assert!(render(&done).unwrap().contains(&deny));
        // A named executable that is setid refuses the launch.
        let mut p = profile(&bin);
        p.executables = vec![su];
        assert!(matches!(
            complete(p),
            Err(LaunchFailure::Setid(SetidScanError::Profile(
                ProfileError::SetidExecutable(_)
            )))
        ));
    }

    #[test]
    fn launch_protects_kernel_records_and_the_marker_root() {
        let t = crate::testutil::TempDir::new("launch-protected");
        // The caller listed nothing as protected.
        let done = complete(profile(t.path())).unwrap();
        assert_eq!(
            done.protected,
            vec![PathBuf::from(RECORDS), PathBuf::from(MARKERS)]
        );
        // So a read root reaching the records, or another session's markers,
        // is refused at rendering.
        for reach in [RECORDS, "/kernel/markers/s2"] {
            let mut p = done.clone();
            p.read_roots.push(reach.into());
            assert!(
                matches!(
                    render(&p),
                    Err(ProfileError::Exposed {
                        role: Role::Protected,
                        ..
                    })
                ),
                "{reach}"
            );
        }
        // Entries the caller named are kept, without duplicates.
        let mut p = profile(t.path());
        p.protected = vec![RECORDS.into(), "/other".into()];
        assert_eq!(
            complete(p).unwrap().protected,
            vec![
                PathBuf::from(RECORDS),
                PathBuf::from("/other"),
                PathBuf::from(MARKERS)
            ]
        );
    }

    #[test]
    fn launch_without_kernel_records_is_refused() {
        let t = crate::testutil::TempDir::new("launch-norecords");
        assert!(matches!(
            complete_profile(profile(t.path()), &[], Path::new(MARKERS)),
            Err(LaunchFailure::Request(_))
        ));
    }
}
