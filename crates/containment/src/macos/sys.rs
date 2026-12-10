//! macOS system interfaces used by containment, and [`MacHost`].
//!
//! Unsafe code is allowed in this module only: it is the FFI boundary to
//! `sandbox_check` (private), `proc_signal_with_audittoken`, `proc_pidinfo`,
//! `proc_listallpids`, `proc_pid_rusage`, `mach_absolute_time`,
//! `task_name_for_pid`/`task_info` and `waitpid`. Every call
//! passes buffers sized from the declared C layouts, and every result is checked.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString};
use std::io;
use std::time::Duration;

use libc::{c_char, c_int, c_void, pid_t};

use crate::host::{AuditToken, Host, HostError, Pid, ProcInfo, RunState, Signal, Verdict};
use crate::markers::MarkerPair;

/// `struct proc_uniqidentifierinfo` (XNU `sys/proc_info.h`).
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcUniqIdentifierInfo {
    p_uuid: [u8; 16],
    p_uniqueid: u64,
    p_puniqueid: u64,
    p_idversion: i32,
    p_orig_ppidversion: i32,
    p_reserve2: u64,
    p_reserve3: u64,
}

/// `struct proc_bsdinfowithuniqid`.
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcBsdInfoWithUniqId {
    pbsd: libc::proc_bsdinfo,
    p_uniqidentifier: ProcUniqIdentifierInfo,
}

/// `struct proc_bsdshortinfo` (XNU `sys/proc_info.h`; `MAXCOMLEN` is 16).
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcBsdShortInfo {
    pbsi_pid: u32,
    pbsi_ppid: u32,
    pbsi_pgid: u32,
    pbsi_status: u32,
    pbsi_comm: [c_char; 16],
    pbsi_flags: u32,
    pbsi_uid: u32,
    pbsi_gid: u32,
    pbsi_ruid: u32,
    pbsi_rgid: u32,
    pbsi_svuid: u32,
    pbsi_svgid: u32,
    pbsi_rfu: u32,
}

const PROC_PIDT_SHORTBSDINFO: c_int = 13;
const PROC_PIDUNIQIDENTIFIERINFO: c_int = 17;
const PROC_PIDT_BSDINFOWITHUNIQID: c_int = 18;
const SANDBOX_FILTER_PATH: c_int = 1;
const SANDBOX_CHECK_NO_REPORT: c_int = 0x4000_0000;
const TASK_AUDIT_TOKEN: c_int = 15;
const SSTOP: u32 = 4;
const SZOMB: u32 = 5;

unsafe extern "C" {
    fn sandbox_check(pid: pid_t, operation: *const c_char, filter_type: c_int, ...) -> c_int;
    fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(errorbuf: *mut c_char);
    fn proc_signal_with_audittoken(token: *const [u32; 8], sig: c_int) -> c_int;
    fn task_name_for_pid(target: u32, pid: c_int, name: *mut u32) -> c_int;
    fn task_info(task: u32, flavor: c_int, out: *mut c_int, count: *mut u32) -> c_int;
    fn mach_port_deallocate(task: u32, name: u32) -> c_int;
    fn mach_absolute_time() -> u64;
    static mach_task_self_: u32;
}

fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn clear_errno() {
    // SAFETY: __error returns the calling thread's errno location.
    unsafe { *libc::__error() = 0 };
}

/// Raw answer of `sandbox_check`: 0 allowed / not sandboxed, 1 denied /
/// sandboxed, otherwise an error with its errno.
fn sb_raw(pid: Pid, op: Option<&CStr>, path: Option<&CStr>) -> Result<c_int, i32> {
    clear_errno();
    // SAFETY: op and path are NUL-terminated and outlive the call; the variadic
    // argument is passed only with the path filter type that expects it.
    let r = unsafe {
        match (op, path) {
            (Some(op), Some(path)) => sandbox_check(
                pid,
                op.as_ptr(),
                SANDBOX_FILTER_PATH | SANDBOX_CHECK_NO_REPORT,
                path.as_ptr(),
            ),
            _ => sandbox_check(pid, std::ptr::null(), 0),
        }
    };
    if r == 0 || r == 1 {
        Ok(r)
    } else {
        Err(errno())
    }
}

const FILE_READ_DATA: &CStr = c"file-read-data";

/// The three raw answers behind a membership verdict: sandboxed, allow marker,
/// deny marker. A member answers `(1, 0, 1)`. For diagnostics.
pub fn check_parts(pid: Pid, markers: &MarkerPair) -> [Result<c_int, i32>; 3] {
    [
        sb_raw(pid, None, None),
        sb_raw(pid, Some(FILE_READ_DATA), Some(markers.allow_c())),
        sb_raw(pid, Some(FILE_READ_DATA), Some(markers.deny_c())),
    ]
}

/// True when the calling process runs inside a sandbox. The kernel must not:
/// a sandboxed process cannot apply a profile to another.
pub fn self_is_sandboxed() -> Result<bool, i32> {
    // SAFETY: getpid has no preconditions.
    let me = unsafe { libc::getpid() };
    sb_raw(me, None, None).map(|r| r == 1)
}

/// Apply an SBPL profile to the calling process (`sandbox_init`, flags 0).
/// Used by the gate; irreversible.
pub fn apply_profile(text: &CStr) -> Result<(), String> {
    let mut err: *mut c_char = std::ptr::null_mut();
    // SAFETY: text is NUL-terminated; err receives a library-owned string that
    // is freed below.
    let r = unsafe { sandbox_init(text.as_ptr(), 0, &mut err) };
    if r == 0 {
        return Ok(());
    }
    let msg = if err.is_null() {
        format!("sandbox_init returned {r}")
    } else {
        // SAFETY: err is a NUL-terminated string from sandbox_init.
        let m = unsafe { CStr::from_ptr(err) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: err came from sandbox_init and is freed once.
        unsafe { sandbox_free_error(err) };
        m
    };
    Err(msg)
}

/// One `proc_pidinfo` query of a plain C structure `T`; `arg` 1 also finds
/// zombies for the flavours that support it.
fn pidinfo<T: Copy>(pid: Pid, flavor: c_int, arg: u64) -> Result<T, HostError> {
    // SAFETY: every T used here is a plain C struct, for which zeroed is a
    // valid bit pattern.
    let mut b: T = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<T>() as c_int;
    clear_errno();
    // SAFETY: b is a writable buffer of `size` bytes.
    let r = unsafe { libc::proc_pidinfo(pid, flavor, arg, &mut b as *mut T as *mut c_void, size) };
    if r > 0 && r != size {
        // A short structure: a layout mismatch, not a missing process.
        return Err(HostError::Failed(-1));
    }
    if r != size {
        return Err(match errno() {
            libc::ESRCH => HostError::Gone,
            libc::EPERM | libc::EACCES => HostError::Denied(errno()),
            e => HostError::Failed(e),
        });
    }
    Ok(b)
}

/// `pidinfo` for a live process, then (when it is gone) for a zombie: a zombie
/// answers only to the zombie lookup, and without it would look vanished,
/// keeping every scan unclean for as long as its parent lives.
fn pidinfo_or_zombie<T: Copy>(pid: Pid, flavor: c_int) -> Result<T, HostError> {
    match pidinfo(pid, flavor, 0) {
        Err(HostError::Gone) => pidinfo(pid, flavor, 1),
        other => other,
    }
}

/// When `pid`'s process started, in `mach_absolute_time` units
/// (`proc_pid_rusage`, `ri_proc_start_abstime`).
fn start_abstime(pid: Pid) -> Result<u64, HostError> {
    // SAFETY: zeroed is a valid bit pattern for this plain C struct.
    let mut ri: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
    clear_errno();
    // SAFETY: ri is a writable rusage_info_v0, the layout RUSAGE_INFO_V0 fills.
    let r = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V0,
            &mut ri as *mut libc::rusage_info_v0 as *mut libc::rusage_info_t,
        )
    };
    if r != 0 {
        // Not `Denied`: that means "another user" to the census, and this is
        // a process `info` could inspect. Any failure leaves it unsettled.
        return Err(match errno() {
            libc::ESRCH => HostError::Gone,
            e => HostError::Failed(e),
        });
    }
    Ok(ri.ri_proc_start_abstime)
}

fn run_state(status: u32) -> RunState {
    match status {
        SSTOP => RunState::Stopped,
        SZOMB => RunState::Zombie,
        _ => RunState::Running,
    }
}

/// Exit status of the caller's own child `pid`, waiting up to `limit`.
/// `None` if it has not exited (or is not the caller's child).
pub fn wait_own_child(pid: Pid, limit: Duration) -> Option<c_int> {
    let start = std::time::Instant::now();
    loop {
        let mut st: c_int = 0;
        // SAFETY: st is writable.
        let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
        if r == pid {
            return Some(st);
        }
        if r < 0 || start.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The macOS [`Host`].
#[derive(Clone, Copy, Debug, Default)]
pub struct MacHost;

impl MacHost {
    /// The macOS host.
    pub fn new() -> Self {
        Self
    }
}

impl Host for MacHost {
    fn self_pid(&self) -> Pid {
        // SAFETY: no preconditions.
        unsafe { libc::getpid() }
    }

    fn self_uid(&self) -> u32 {
        // SAFETY: no preconditions.
        unsafe { libc::geteuid() }
    }

    fn list_pids(&self) -> Result<Vec<Pid>, HostError> {
        for _ in 0..4 {
            // SAFETY: a null buffer asks for the current count.
            let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
            if n <= 0 {
                return Err(HostError::Failed(errno()));
            }
            let cap = n as usize + 512;
            let mut buf = vec![0 as pid_t; cap];
            let bytes = (cap * std::mem::size_of::<pid_t>()) as c_int;
            // SAFETY: buf holds `cap` pids and its size in bytes is passed.
            let got = unsafe { libc::proc_listallpids(buf.as_mut_ptr() as *mut c_void, bytes) };
            if got < 0 {
                return Err(HostError::Failed(errno()));
            }
            let got = got as usize;
            // A full buffer may be truncated: retry with the new count.
            if got < cap {
                buf.truncate(got);
                return Ok(buf);
            }
        }
        Err(HostError::Failed(libc::ENOMEM))
    }

    fn info(&self, pid: Pid) -> Result<ProcInfo, HostError> {
        let b: ProcBsdInfoWithUniqId = pidinfo_or_zombie(pid, PROC_PIDT_BSDINFOWITHUNIQID)?;
        let state = run_state(b.pbsd.pbi_status);
        // The start time on the monotonic clock, not `pbi_start` (wall clock,
        // which can be stepped backward). Read after the unique ID: a census
        // that compares unique IDs around its check knows a start time read
        // here belongs to the instance it checked.
        let started = match start_abstime(pid) {
            Ok(t) => Some(t),
            // A zombie may no longer report usage; it cannot act anyway.
            Err(_) if state == RunState::Zombie => None,
            Err(e) => return Err(e),
        };
        Ok(ProcInfo {
            pid,
            ppid: b.pbsd.pbi_ppid as Pid,
            uniqueid: b.p_uniqidentifier.p_uniqueid,
            state,
            uids: [b.pbsd.pbi_uid, b.pbsd.pbi_ruid, b.pbsd.pbi_svuid],
            started,
        })
    }

    fn foreign_info(&self, pid: Pid) -> Result<ProcInfo, HostError> {
        // XNU lets any user make these two queries (no same-user check). The
        // unique ID is read first: see `Host::foreign_info`.
        let u: ProcUniqIdentifierInfo = pidinfo_or_zombie(pid, PROC_PIDUNIQIDENTIFIERINFO)?;
        let s: ProcBsdShortInfo = pidinfo_or_zombie(pid, PROC_PIDT_SHORTBSDINFO)?;
        Ok(ProcInfo {
            pid,
            ppid: s.pbsi_ppid as Pid,
            uniqueid: u.p_uniqueid,
            state: run_state(s.pbsi_status),
            uids: [s.pbsi_uid, s.pbsi_ruid, s.pbsi_svuid],
            started: None,
        })
    }

    fn clock(&self) -> u64 {
        // The clock `ri_proc_start_abstime` is read on. It only moves forward:
        // a wall-clock step cannot make a process look newer than it is.
        // SAFETY: no preconditions.
        unsafe { mach_absolute_time() }
    }

    fn classify(&self, pid: Pid, markers: &MarkerPair) -> Verdict {
        match sb_raw(pid, None, None) {
            Ok(0) => return Verdict::NotMember,
            Ok(_) => {}
            Err(e) => return Verdict::Unknown(e),
        }
        match sb_raw(pid, Some(FILE_READ_DATA), Some(markers.allow_c())) {
            Ok(0) => {}
            Ok(_) => return Verdict::NotMember,
            Err(e) => return Verdict::Unknown(e),
        }
        match sb_raw(pid, Some(FILE_READ_DATA), Some(markers.deny_c())) {
            Ok(1) => Verdict::Member,
            Ok(_) => Verdict::NotMember,
            Err(e) => Verdict::Unknown(e),
        }
    }

    fn token(&self, pid: Pid) -> Result<AuditToken, HostError> {
        let mut name: u32 = 0;
        // SAFETY: mach_task_self_ is the caller's task port; name receives a send
        // right that is deallocated below.
        let kr = unsafe { task_name_for_pid(mach_task_self_, pid, &mut name) };
        if kr != 0 {
            return Err(match self.info(pid) {
                Err(HostError::Gone) => HostError::Gone,
                Ok(i) if i.state == RunState::Zombie => HostError::Gone,
                _ => HostError::Denied(kr),
            });
        }
        let mut t = [0u32; 8];
        let mut count: u32 = 8;
        // SAFETY: t holds 8 natural words, the TASK_AUDIT_TOKEN count.
        let kr = unsafe {
            task_info(
                name,
                TASK_AUDIT_TOKEN,
                t.as_mut_ptr() as *mut c_int,
                &mut count,
            )
        };
        // SAFETY: name is a right obtained above.
        unsafe { mach_port_deallocate(mach_task_self_, name) };
        if kr != 0 {
            return Err(HostError::Failed(kr));
        }
        Ok(AuditToken(t))
    }

    fn signal(&self, token: &AuditToken, sig: Signal) -> Result<(), HostError> {
        let s = match sig {
            Signal::Stop => libc::SIGSTOP,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: token points at 8 words.
        let r = unsafe { proc_signal_with_audittoken(&token.0, s) };
        match r {
            0 => Ok(()),
            libc::ESRCH => Err(HostError::Gone),
            libc::EPERM => Err(HostError::Denied(r)),
            e => Err(HostError::Failed(e)),
        }
    }

    fn reap_child(&self, pid: Pid) -> bool {
        let mut st: c_int = 0;
        // SAFETY: st is writable.
        let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
        r == pid || (r < 0 && errno() == libc::ECHILD)
    }

    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// `kill(pid, SIGKILL)` for the caller's own unreaped child (its PID cannot be
/// reused until reaped). Used only to stop a gate that never reported ready.
pub fn kill_own_child(pid: Pid) {
    // SAFETY: plain syscall.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

/// Convert strings to C strings; `None` when one contains NUL.
pub fn cstrings<I: IntoIterator<Item = S>, S: AsRef<str>>(v: I) -> Option<Vec<CString>> {
    v.into_iter()
        .map(|s| CString::new(s.as_ref()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_times_and_the_clock_share_one_monotonic_clock() {
        let h = MacHost::new();
        // This process started before now.
        let me = h.info(h.self_pid()).unwrap();
        let before_child = h.clock();
        assert!(me.started.unwrap() <= before_child);
        // A process created after a clock reading reports a later start: the
        // census's reused-PID rule.
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let info = h.info(child.id() as Pid);
        child.kill().ok();
        child.wait().ok();
        let started = info.unwrap().started.unwrap();
        assert!(started > before_child, "{started} <= {before_child}");
        assert!(started <= h.clock());
    }
}
