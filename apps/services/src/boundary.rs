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
//! that is not allowed, or any other descriptor, refuses to start. The one
//! exception is the variable that macOS itself adds to a process
//! ([`set_by_macos`]).
//!
//! This guards against a mistake, not a hostile program (application spec,
//! section 3.4): the process runs as the owner's operating-system account,
//! and can still open a file or a keychain entry that account can open.

#![allow(unsafe_code)] // `fcntl` on each inherited descriptor.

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

/// The variable that macOS's CoreFoundation, which this program is linked with,
/// sets in every process it is loaded into that lacks it, before `main`.
const TEXT_ENCODING: &str = "__CF_USER_TEXT_ENCODING";

/// Whether `value` is what macOS gives [`TEXT_ENCODING`]: the user's ID, a text
/// encoding and a region, such as `0x1F5:0x0:0x6C`.
fn is_text_encoding(value: &OsStr) -> bool {
    let is_number = |part: &str| {
        part.strip_prefix("0x").is_some_and(|digits| {
            (1..=8).contains(&digits.len())
                && digits
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
        })
    };
    value
        .to_str()
        .is_some_and(|value| value.split(':').count() == 3 && value.split(':').all(is_number))
}

/// Whether macOS set this variable, and not whoever started the process. On
/// any other system nothing does.
fn set_by_macos(name: &OsStr, value: &OsStr) -> bool {
    cfg!(target_os = "macos") && name == OsStr::new(TEXT_ENCODING) && is_text_encoding(value)
}

fn is_one_of(name: &OsStr, names: &[&str]) -> bool {
    names.iter().any(|n| name == OsStr::new(n))
}

/// Returns in a process that holds only what [`ALLOWED`] names; in any other
/// it runs this program again, and returns only if that fails. Call it
/// before anything is opened or any thread is started.
pub fn enter() -> Result<(), String> {
    let (kept, mut dropped): (Vec<_>, Vec<_>) = std::env::vars_os()
        .filter(|(name, _)| name != OsStr::new(MARK))
        .partition(|(name, _)| is_one_of(name, ALLOWED));
    let inherited = inherited().map_err(|e| format!("list the inherited descriptors: {e}"))?;
    if std::env::var_os(MARK).is_some() {
        dropped.retain(|(name, value)| !set_by_macos(name, value));
        return refuse(&dropped, &inherited);
    }
    close_on_exec(&inherited).map_err(|e| format!("close the inherited descriptors: {e}"))?;
    let program = std::env::current_exe().map_err(|e| format!("find this program: {e}"))?;
    let failed = Command::new(program)
        .args(std::env::args_os().skip(1))
        .env_clear()
        .envs(kept)
        .env(MARK, "1")
        .exec();
    Err(format!("start with a clean environment: {failed}"))
}

/// Refuses a marked process that holds anything else: a variable that is not
/// allowed, or a descriptor besides the standard streams. Only the names and
/// numbers are shown.
fn refuse(dropped: &[(OsString, OsString)], inherited: &[libc::c_int]) -> Result<(), String> {
    let mut held = Vec::new();
    if !dropped.is_empty() {
        let names: Vec<_> = dropped.iter().map(|(n, _)| n.to_string_lossy()).collect();
        held.push(format!("variables {}", names.join(", ")));
    }
    if !inherited.is_empty() {
        let numbers: Vec<_> = inherited.iter().map(ToString::to_string).collect();
        held.push(format!("descriptors {}", numbers.join(", ")));
    }
    if held.is_empty() {
        return Ok(());
    }
    Err(format!(
        "refusing to start: {MARK} is set, but this process holds what it must not inherit: {}",
        held.join("; ")
    ))
}

/// Every open descriptor but the standard streams.
fn inherited() -> io::Result<Vec<libc::c_int>> {
    let mut listed: Vec<libc::c_int> = Vec::new();
    for entry in std::fs::read_dir("/dev/fd")? {
        let name = entry?.file_name();
        let fd: libc::c_int = name.to_str().and_then(|n| n.parse().ok()).ok_or_else(|| {
            let what = format!("/dev/fd holds {name:?}, which is no descriptor");
            io::Error::new(io::ErrorKind::InvalidData, what)
        })?;
        if fd > libc::STDERR_FILENO {
            listed.push(fd);
        }
    }
    let mut open = Vec::new();
    for fd in listed {
        // SAFETY: `F_GETFD` takes no pointer and changes nothing.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1 {
            open.push(fd);
            continue;
        }
        let e = io::Error::last_os_error();
        // The listing's own descriptor is closed by now.
        if e.raw_os_error() != Some(libc::EBADF) {
            return Err(e);
        }
    }
    Ok(open)
}

/// Marks `open` to be closed when the program runs again.
fn close_on_exec(open: &[libc::c_int]) -> io::Result<()> {
    for fd in open {
        // SAFETY: `F_SETFD` takes no pointer and changes one flag of `fd`.
        // It closes nothing now, so no owner of `fd` in this process is
        // affected.
        if unsafe { libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checked on every system, also where the variable is never accepted.
    #[test]
    fn a_text_encoding_is_three_hexadecimal_numbers_and_nothing_else() {
        for value in ["0x1F5:0x0:0x6C", "0x0:0x0:0x0", "0xFFFFFFFE:0x8000100:0x2"] {
            assert!(is_text_encoding(OsStr::new(value)), "{value:?}");
        }
        for value in [
            "",
            "sentinel-owner-credential",
            "0x1F5:0x0:sentinel-owner-credential",
            "0x1F5",
            "0x1F5:0x0",
            "0x1F5:0x0:0x6C:0x0",
            "0x1F5:0x0:",
            "0x1F5:0x0:0x",
            "0x1F5:0x0:0x6G",
            "0x1F5:0x0:0x6c",
            "0x1F5:0x0:0x123456789",
            "0x1F5:0x0:6C",
            "0x1F5:0x0:0x+6",
            "0x1F5:0x0:0x6C ",
            " 0x1F5:0x0:0x6C",
            "0x1F5:0x0:0x6C\n",
        ] {
            assert!(!is_text_encoding(OsStr::new(value)), "{value:?}");
        }
    }

    #[test]
    fn only_that_variable_is_accepted_and_only_on_macos() {
        let accepted = |name: &str, value: &str| set_by_macos(OsStr::new(name), OsStr::new(value));
        let good = "0x1F5:0x0:0x6C";
        assert_eq!(accepted(TEXT_ENCODING, good), cfg!(target_os = "macos"));
        assert!(!accepted(TEXT_ENCODING, "sentinel-owner-credential"));
        for name in ["GH_TOKEN", "__CF_USER_TEXT_ENCODING_", "__CF_OTHER"] {
            assert!(!accepted(name, good), "{name}");
        }
    }
}
