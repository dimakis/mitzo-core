//! What the process takes from whoever starts it: a short list of
//! environment variables, and its three standard streams.
//!
//! The configuration has no field for the owner's kernel credential or his
//! GitHub login, but a shell or a supervisor may hold either in its
//! environment (`GH_TOKEN`, for one) or in an open file, and a process
//! inherits both. A tool handler of a later slice, and anything it starts,
//! would then hold what this process exists to be without. So `serve` first
//! runs itself again, in place, with only the variables of [`ALLOWED`] and
//! with every other descriptor closed. The second run has the first one's
//! process ID, and nothing of its environment is left in memory.
//!
//! [`MARK`] tells the second run from the first. A process started with the
//! mark already set gets no second run, so one that also holds a variable
//! that is not allowed refuses to start.
//!
//! This guards against a mistake, not a hostile program (application spec,
//! section 3.4): the process runs as the owner's operating-system account,
//! and can still open a file or a keychain entry that account can open.

#![allow(unsafe_code)] // One `fcntl` for each inherited descriptor.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// The environment variables the process keeps. None of them holds a
/// credential.
pub const ALLOWED: &[&str] = &[
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LOGNAME",
    "PATH",
    "RUST_BACKTRACE",
    "TMPDIR",
    "TZ",
    "USER",
];

/// Set in the second run.
pub const MARK: &str = "MITZO_SERVICES_CLEAN_START";

fn is_one_of(name: &OsStr, names: &[&str]) -> bool {
    names.iter().any(|n| name == OsStr::new(n))
}

/// Returns in a process that holds only what [`ALLOWED`] names; in any other
/// it runs this program again, and returns only if that fails. Call it
/// before anything is opened or any thread is started.
pub fn enter() -> Result<(), String> {
    let (kept, dropped): (Vec<_>, Vec<_>) = std::env::vars_os()
        .filter(|(name, _)| name != OsStr::new(MARK))
        .partition(|(name, _)| is_one_of(name, ALLOWED));
    if std::env::var_os(MARK).is_some() {
        return refuse(&dropped);
    }
    close_on_exec().map_err(|e| format!("close the inherited descriptors: {e}"))?;
    let program = std::env::current_exe().map_err(|e| format!("find this program: {e}"))?;
    let failed = Command::new(program)
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(kept)
        .env(MARK, "1")
        .exec();
    Err(format!("start with a clean environment: {failed}"))
}

/// Refuses a marked process that holds anything else. Only the names are
/// shown.
fn refuse(dropped: &[(OsString, OsString)]) -> Result<(), String> {
    if dropped.is_empty() {
        return Ok(());
    }
    let names: Vec<_> = dropped.iter().map(|(n, _)| n.to_string_lossy()).collect();
    Err(format!(
        "refusing to start: {MARK} is set, and so are variables this process must not inherit: {}",
        names.join(", ")
    ))
}

/// Marks every descriptor but the standard streams to be closed when the
/// program runs again.
fn close_on_exec() -> io::Result<()> {
    let mut open: Vec<libc::c_int> = Vec::new();
    for entry in std::fs::read_dir("/dev/fd")? {
        let name = entry?.file_name();
        let fd: libc::c_int = name.to_str().and_then(|n| n.parse().ok()).ok_or_else(|| {
            let what = format!("/dev/fd holds {name:?}, which is no descriptor");
            io::Error::new(io::ErrorKind::InvalidData, what)
        })?;
        if fd > libc::STDERR_FILENO {
            open.push(fd);
        }
    }
    for fd in open {
        // SAFETY: `F_SETFD` takes no pointer and changes one flag of `fd`.
        // It closes nothing now, so no owner of `fd` in this process is
        // affected.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            let e = io::Error::last_os_error();
            // The listing's own descriptor is closed by now.
            if e.raw_os_error() != Some(libc::EBADF) {
                return Err(e);
            }
        }
    }
    Ok(())
}
