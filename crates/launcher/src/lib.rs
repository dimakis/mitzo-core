//! # mitzo-launcher: the kernel's session launcher on macOS
//!
//! [`Launcher`] (macOS) is the kernel's [`Backend`](mitzo_kernel::ports::Backend)
//! port on [`mitzo_containment`]: every session's processes start through the
//! gated launch, under a version 1 profile whose only network rule is the
//! session's own relay on loopback, and a session is reported quiesced only
//! when containment showed it.
//!
//! | Kernel call | What the launcher does |
//! |---|---|
//! | `self_test` (step R1) | Rebinds the quarantined relay ports; runs the **real** containment self-test; only if it passes, runs containment's recovery over its launch journal (once) and admits the containment instance with its proof. A failed self-test is reported failed: nothing launches and nothing is ended by membership (R0). |
//! | `reserve` (rows S1, S8) | Reserves a relay port outside the quarantine (held listening, so nothing else can take it) and makes the session's directories. Refused unless admitted. |
//! | `launch` | On a worker thread: starts the session's relay on the reserved listener, its credential made by [`RelaySetup`] from the blocks the kernel issued for the launch, then the gated launch of the configured program. Reports [`Reporter::launched`] with the program's standard input and output, or [`Reporter::launch_failed`]. |
//! | `stop` (rows S3, S4, S7) | On a worker thread: stops the relay answering, holds its port bound and not listening, ends the session by containment, and reports [`Reporter::contained`]. Answers for every instance: one not running here (never launched, failed, an earlier end not quiesced, the owner's retry) is answered from containment's launch journal, and an unfinished one is ended again by membership. Never quiesced without a record or a clean scan. |
//! | `recover` (step R1) | Answers from containment's recovery report for that launch. |
//! | `cleanup` (row S5) | Removes the launch's markers. |
//! | `release` (row S5) | Releases the relay port. |
//! | `kill_all` (fail-stop) | Ends every running session by containment and shuts every relay, then waits, within bounds, for launches still starting and ends under way; reports nothing. |
//!
//! ## Reports never run on the caller's thread
//!
//! The kernel calls its backend synchronously on its own thread. A report
//! goes back into the kernel, so every [`Reporter`] call is made from a
//! worker thread the launcher owns, never from inside a [`Backend`] call:
//! a report made on the kernel's thread would wait for that thread.
//!
//! [`Backend`]: mitzo_kernel::ports::Backend
//!
//! ## Layout
//!
//! Under [`LauncherConfig::root`], which must be the kernel's alone and sit
//! outside every session root. A launcher holds an exclusive lock on
//! `launcher.lock` there for its life, taken before it opens the journal, so
//! two launchers never share a root:
//!
//! ```text
//! journal/launches.jsonl     containment's launch journal (protected)
//! markers/<launch>/          each launch's marker pair (protected)
//! logs/<launch>.stderr       the program's standard error, bounded
//! logs/relay-access.jsonl    every relay's access log
//! sessions/<session>/home    HOME, writable
//! sessions/<session>/work    the working directory, writable
//! sessions/<session>/tmp     TMPDIR, writable
//! ```
//!
//! A session keeps its directories across its launches; a launch is named
//! `s<session>-i<instance>`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::ports::{ContainOutcome, CredentialBlock};

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub use mac::Launcher;

/// The name of one launch, which containment and the relay know it by.
pub fn launch_name(session: SessionId, instance: InstanceNo) -> String {
    format!("s{}-i{}", session.0, instance.0)
}

/// The program each session runs, and what it may read and execute.
#[derive(Debug, Clone)]
pub struct Program {
    /// The program and its arguments; `argv[0]` is absolute. The launcher
    /// resolves it (symlinks included), because Seatbelt matches resolved
    /// paths.
    pub argv: Vec<String>,
    /// Extra environment. The launcher sets `HOME`, `TMPDIR`,
    /// `CLAUDE_CODE_TMPDIR`, the git system-config switches and the relay
    /// client variables (`ANTHROPIC_BASE_URL`, `ANTHROPIC_API_KEY`) itself;
    /// a program may not set them. `PATH` defaults to `/usr/bin:/bin`.
    pub env: Vec<(String, String)>,
    /// Directories the program may execute from besides `argv[0]`.
    pub exec_roots: Vec<PathBuf>,
    /// Extra read-only directories.
    pub read_roots: Vec<PathBuf>,
}

/// Environment variables the launcher sets; a [`Program`] may not.
pub const RESERVED_ENV: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "HOME",
    "TMPDIR",
    "CLAUDE_CODE_TMPDIR",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_ATTR_NOSYSTEM",
];

/// Makes the relay configuration for one launch: its credential, upstream,
/// model policy and budget. Given the launch's name (the relay's name), the
/// stand-in the session will present, and the credential blocks the
/// custodian issued for this launch (revision 21, section 4.3), each
/// already recorded as `relay.credential_issued`. The relay's credential is
/// made from those blocks, and their values go nowhere else.
pub type RelaySetup = Arc<
    dyn Fn(
            &str,
            mitzo_relay::StandIn,
            &[CredentialBlock],
        ) -> Result<mitzo_relay::RelayConfig, String>
        + Send
        + Sync,
>;

/// How the launcher runs.
#[derive(Clone)]
pub struct LauncherConfig {
    /// The launcher's state directory (see the crate's layout). Created
    /// 0700 if missing.
    pub root: PathBuf,
    /// The trusted gate binary (`mitzo-containment-gate`), outside every
    /// session's write roots.
    pub gate: PathBuf,
    /// The kernel's own records (its journal directory, its socket), which
    /// every profile protects. The launcher adds its own journal and marker
    /// root. At least one is required.
    pub records: Vec<PathBuf>,
    /// What each session runs.
    pub program: Program,
    /// Each launch's relay.
    pub relay: RelaySetup,
    /// How long the gate may take to report ready, and to exec.
    pub ready_timeout: Duration,
    /// Bytes of each launch's standard error kept in its log.
    pub stderr_limit: u64,
    /// Bounds on ending a launch (stops, recovery, `kill_all`). The
    /// start-up self-test keeps containment's default bounds.
    pub end_policy: mitzo_containment::terminate::EndPolicy,
}

impl std::fmt::Debug for LauncherConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LauncherConfig")
            .field("root", &self.root)
            .field("gate", &self.gate)
            .field("records", &self.records)
            .field("program", &self.program)
            .field("ready_timeout", &self.ready_timeout)
            .field("stderr_limit", &self.stderr_limit)
            .finish_non_exhaustive()
    }
}

/// A launched program's standard input and output, handed to its harness
/// driver. The driver must keep reading `stdout`: a program blocked on a
/// full pipe never exits by itself.
#[derive(Debug)]
pub struct SessionIo {
    /// The program's standard input. Dropping it closes the program's input.
    pub stdin: std::io::PipeWriter,
    /// The program's standard output.
    pub stdout: std::io::PipeReader,
    /// The program's process ID (the gate exec'd into it).
    pub pid: i32,
}

/// A launcher diagnostic: stage, stable code and the launch it is about.
/// Never content and never a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The failing stage.
    pub stage: &'static str,
    /// A stable code.
    pub code: &'static str,
    /// The session, if the diagnostic is about one.
    pub session: Option<SessionId>,
    /// What went wrong.
    pub detail: String,
}

/// Where the launcher's reports go: into the kernel, and to the session's
/// harness driver. Every call is made from a launcher worker thread, never
/// from inside a kernel call to the backend.
pub trait Reporter: Send + Sync {
    /// The gated launch released the program: it runs, contained. The
    /// driver takes its standard input and output and performs the
    /// harness's handshake (row S2).
    fn launched(&self, session: SessionId, instance: InstanceNo, io: SessionIo);

    /// A launch step failed (row S3). Nothing of the program runs unless
    /// containment's clean-up could not show it; the later `stop` answers
    /// with that outcome.
    fn launch_failed(&self, session: SessionId, instance: InstanceNo, detail: String);

    /// Containment returned for a stopped launch (rows S5 and S6).
    fn contained(&self, session: SessionId, instance: InstanceNo, outcome: ContainOutcome);

    /// Something the operator should see. Unlike the other reports it may
    /// be called on any thread, the kernel's included, so it must never
    /// call into the kernel.
    fn diagnostic(&self, d: Diagnostic);
}

/// Why a launcher could not be made.
#[derive(Debug)]
pub enum ConfigError {
    /// The configuration is invalid.
    Invalid(String),
    /// A directory or file could not be made or read.
    Io(&'static str, std::io::Error),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "launcher configuration: {why}"),
            Self::Io(stage, e) => write!(f, "launcher {stage}: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Checks a program before any launch: an absolute `argv[0]` and no
/// reserved environment variable.
pub fn check_program(p: &Program) -> Result<(), ConfigError> {
    match p.argv.first() {
        Some(a) if std::path::Path::new(a).is_absolute() => {}
        _ => return Err(ConfigError::Invalid("argv[0] must be absolute".into())),
    }
    if let Some((k, _)) = p
        .env
        .iter()
        .find(|(k, _)| RESERVED_ENV.contains(&k.as_str()))
    {
        return Err(ConfigError::Invalid(format!("{k} is set by the launcher")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(argv0: &str, env: &[(&str, &str)]) -> Program {
        Program {
            argv: vec![argv0.into()],
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            exec_roots: Vec::new(),
            read_roots: Vec::new(),
        }
    }

    #[test]
    fn a_launch_is_named_by_session_and_instance() {
        assert_eq!(launch_name(SessionId(7), InstanceNo(2)), "s7-i2");
    }

    #[test]
    fn a_program_needs_an_absolute_path_and_no_reserved_variable() {
        assert!(check_program(&program("/bin/cat", &[("LANG", "C")])).is_ok());
        assert!(check_program(&program("cat", &[])).is_err());
        assert!(check_program(&program("/bin/cat", &[("HOME", "/tmp")])).is_err());
        assert!(
            check_program(&Program {
                argv: Vec::new(),
                ..program("/x", &[])
            })
            .is_err()
        );
    }
}
