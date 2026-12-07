//! `mitzo-containment-gate`: the trusted gate of the gated launch.
//!
//! Started by the kernel with these descriptors:
//!
//! - fd 3: status pipe, written by the gate;
//! - fd 4: go pipe, read by the gate;
//! - fd 5 (`init` mode only): the session profile, read by the gate.
//!
//! Usage: `mitzo-containment-gate exec|init -- PROGRAM [ARGS...]`, `PROGRAM`
//! absolute. In `exec` mode the profile was already applied (by
//! `sandbox-exec`); in `init` mode the gate applies it itself.
//!
//! Sequence: apply the profile (`init`), mark fd 3 close-on-exec, write `R`,
//! wait for exactly `G` on fd 4, then exec the program. Any other input,
//! including end-of-file because the kernel died, makes the gate exit without
//! running anything. If the profile cannot be applied it writes `E` and a
//! message; if the exec fails it writes `X` and the errno.
//!
//! Unsafe code here is raw descriptor I/O and `execv` on argument strings
//! from the kernel; the gate runs before any untrusted code.
#![allow(unsafe_code)]

#[cfg(target_os = "macos")]
fn main() {
    use std::ffi::CString;
    use std::io::Read;
    use std::os::fd::FromRawFd;

    fn write_fd(fd: i32, b: &[u8]) -> bool {
        // SAFETY: b is readable for its length.
        unsafe { libc::write(fd, b.as_ptr().cast(), b.len()) == b.len() as isize }
    }
    fn exit(code: i32) -> ! {
        // SAFETY: plain process exit without running destructors.
        unsafe { libc::_exit(code) }
    }

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 || args[2] != "--" || !args[3].starts_with('/') {
        exit(64);
    }
    if args[1] == "init" {
        // SAFETY: fd 5 is the profile pipe the kernel passed; owned once here.
        let mut f = unsafe { std::fs::File::from_raw_fd(5) };
        let mut text = Vec::new();
        if f.read_to_end(&mut text).is_err() {
            exit(70);
        }
        drop(f);
        let Ok(text) = CString::new(text) else {
            exit(70)
        };
        if let Err(msg) = mitzo_containment::macos::apply_profile(&text) {
            let mut m = b"E".to_vec();
            m.extend_from_slice(msg.as_bytes());
            write_fd(3, &m);
            exit(71);
        }
    } else if args[1] != "exec" {
        exit(64);
    }
    // SAFETY: fd 3 is the status pipe.
    unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) };
    if !write_fd(3, b"R") {
        exit(72);
    }
    let mut b = [0u8; 1];
    // SAFETY: b is one writable byte; fd 4 is the go pipe.
    let n = unsafe { libc::read(4, b.as_mut_ptr().cast(), 1) };
    if n != 1 || b[0] != b'G' {
        exit(0);
    }
    // SAFETY: fd 4 is not used again.
    unsafe { libc::close(4) };
    let Some(argv) = args[3..]
        .iter()
        .map(|a| CString::new(a.as_str()).ok())
        .collect::<Option<Vec<_>>>()
    else {
        exit(64)
    };
    let mut ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // The Rust runtime ignores SIGPIPE, and an ignored signal survives exec.
    // SAFETY: restoring a default disposition.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    // SAFETY: ptrs is a NULL-terminated array of NUL-terminated strings.
    unsafe { libc::execv(ptrs[0], ptrs.as_ptr()) };
    let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    let mut m = b"X".to_vec();
    m.extend_from_slice(&e.to_ne_bytes());
    write_fd(3, &m);
    exit(127);
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("mitzo-containment-gate runs only on macOS");
    std::process::exit(2);
}
