//! macOS system interfaces used by containment, and [`MacHost`].
//!
//! Unsafe code is allowed in this module only: it is the FFI boundary to
//! `sandbox_check` (private), `proc_signal_with_audittoken`, `proc_pidinfo`,
//! `proc_listallpids`, `task_name_for_pid`/`task_info` and `waitpid`. Every call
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

/// `proc_pidinfo(PROC_PIDT_BSDINFOWITHUNIQID)`; `arg` 1 also finds zombies.
fn bsdinfo_with_uniqid(pid: Pid, arg: u64) -> Result<ProcBsdInfoWithUniqId, HostError> {
    // SAFETY: zeroed is a valid bit pattern for these plain C structs.
    let mut b: ProcBsdInfoWithUniqId = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<ProcBsdInfoWithUniqId>() as c_int;
    clear_errno();
    // SAFETY: b is a writable buffer of `size` bytes.
    let r = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDT_BSDINFOWITHUNIQID,
            arg,
            &mut b as *mut _ as *mut c_void,
            size,
        )
    };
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
        // A live process answers with arg 0. A zombie answers only to the zombie
        // lookup (arg 1); without it a zombie looks like a vanished process,
        // which would keep every scan unclean for as long as its parent lives.
        let b = match bsdinfo_with_uniqid(pid, 0) {
            Err(HostError::Gone) => bsdinfo_with_uniqid(pid, 1)?,
            other => other?,
        };
        let st = b.pbsd.pbi_status;
        let state = match st {
            SSTOP => RunState::Stopped,
            SZOMB => RunState::Zombie,
            _ => RunState::Running,
        };
        Ok(ProcInfo {
            pid,
            ppid: b.pbsd.pbi_ppid as Pid,
            uniqueid: b.p_uniqidentifier.p_uniqueid,
            state,
            uids: [b.pbsd.pbi_uid, b.pbsd.pbi_ruid, b.pbsd.pbi_svuid],
        })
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
