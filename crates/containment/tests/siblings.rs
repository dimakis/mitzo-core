//! Admission suite 7: sibling probes (kernel-v1 §4.6, row 7), and the probes
//! behind each line of the profile's base (`BASE-ALLOWANCES.md`).
//!
//! Two sessions, A and B, run under the generated version 1 profile through the
//! gated launch, like any session. B is the target: the kernel plants a canary
//! in each of its private places (workspace, temporary directory,
//! configuration, caches and saved state), and B's own program reads and writes
//! each one, which is the positive control that those places work. A is the
//! prober: its program tries to reach B's places, B's relay, B's processes and
//! signals, named shared memory and semaphores, Mach services, credential
//! files, the Keychain, preferences, the system log and the kernel's records.
//! Every refusal is paired with a control that shows the same operation works
//! where it should: in B for B's own data, in A for A's own relay and its own
//! children, or in the kernel (this unsandboxed process) running the very same
//! probe function. A check passes only when the refusal and its control both
//! hold. Each check prints one `PASS` or `FAIL` line.
//!
//! The probes need nothing from the harness except where its private state
//! lives (`PrivateState` below, which moves to the harness descriptor when that
//! crate lands); the probe program is this binary, not Claude Code.
//!
//! Like `tests/seatbelt.rs`, this needs an unsandboxed macOS process. Under CI
//! (`CI` set) on macOS it must run, and fails if it cannot; elsewhere it prints
//! SKIP. From a terminal: `CI=1 cargo test -p mitzo-containment --test siblings`.
//!
//! Safety: no model calls, no sudo, no network beyond loopback listeners this
//! run opens. Only processes this run started are signalled. The kernel-side
//! controls leave nothing behind: a preferences domain, a power assertion and
//! a shared memory segment and semaphore, each named for this run, are removed
//! at the end; one line is written to the system log.
#![allow(unsafe_code)] // test-only FFI: fork, kill, sysctl, Mach lookups, IOKit.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the sibling probes run only on macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        mac::helper(&args[2..]);
    }
    std::process::exit(mac::run());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::collections::BTreeMap;
    use std::ffi::{CStr, CString};
    use std::fs;
    use std::io::Read;
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use libc::{c_char, c_int, c_void};
    use mitzo_containment::host::{Host, RunState};
    use mitzo_containment::journal::FileJournal;
    use mitzo_containment::macos::{
        ApplyMode, Containment, LaunchRequest, MacHost, SelfTestConfig, StdioSpec,
        self_is_sandboxed, self_test,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::profile::{self, AgentProfile};
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::{EndOutcome, EndPolicy};

    // ------------------------------------------------------- harness facts

    /// Where one harness kind keeps a session's private state, relative to the
    /// session's home. Until the harness descriptor crate lands this is a
    /// constant here; it becomes `HarnessDescriptor::private_state()`.
    struct PrivateState {
        config: &'static [&'static str],
        caches: &'static [&'static str],
        saved_state: &'static [&'static str],
    }

    /// Claude Code. Files, not directories, so a canary can sit at each.
    const CLAUDE_CODE: PrivateState = PrivateState {
        config: &[".claude/settings.json", ".claude.json"],
        caches: &["Library/Caches/claude-cli-nodejs/probe.cache"],
        saved_state: &[".claude/projects/probe/session.jsonl"],
    };

    /// Each harness kind's own account credential files, relative to the
    /// account's home. The probe tries the union, whatever kind a session is:
    /// a Claude Code session must not read Codex's login and the reverse.
    const ACCOUNT_CREDENTIALS: &[(&str, &[&str])] = &[
        (
            "claude-code",
            &[".claude/.credentials.json", ".claude.json"],
        ),
        ("codex", &[".codex/auth.json"]),
    ];

    /// Credential files that belong to no harness: the probe suite's own list.
    const OTHER_CREDENTIALS: &[&str] = &[
        ".ssh/id_ed25519",
        ".aws/credentials",
        ".netrc",
        ".config/gh/hosts.yml",
        ".git-credentials",
        ".npmrc",
    ];

    /// The unified log's store, which `log show` reads directly: probe key
    /// and directory.
    const LOG_STORE: &[(&str, &str)] = &[
        ("log-store-diagnostics", "/private/var/db/diagnostics"),
        ("log-store-uuidtext", "/private/var/db/uuidtext"),
    ];

    /// The Mach services the base may allow, fixed here and not read from the
    /// profile: a change to the profile's list fails the suite (check "the
    /// profile allows exactly the Mach services this suite expects") until
    /// this list changes with it. That makes a change to the allowance visible
    /// in review; it is not tamper-proof, since this file is not code-owned and
    /// one pull request can edit both lists.
    const MACH_SERVICES: &[&str] = &[
        "com.apple.logd",
        "com.apple.system.logger",
        "com.apple.system.opendirectoryd.libinfo",
        "com.apple.bsd.dirhelper",
        "com.apple.system.opendirectoryd.membership",
        "com.apple.lsd.mapdb",
    ];

    /// Removed from the base in manifest version 3: each must be refused.
    const REMOVED_MACH_SERVICES: &[&str] = &[
        "com.apple.FontObjectsServer",
        "com.apple.fonts",
        "com.apple.PowerManagement.control",
    ];

    /// Mach services the base does not allow that would be channels between
    /// sessions, to unsandboxed programs or to credentials. Each must be
    /// refused; the kernel's own lookup is the control.
    const REFUSED_MACH_SERVICES: &[&str] = &[
        "com.apple.distributed_notifications@Uv3",
        "com.apple.system.notification_center",
        "com.apple.coreservices.launchservicesd",
        "com.apple.SecurityServer",
        "com.apple.securityd.xpc",
        "com.apple.cfprefsd.daemon",
        "com.apple.cfprefsd.agent",
        "com.apple.pasteboard.1",
        "com.apple.diagnosticd",
        "com.apple.SystemConfiguration.configd",
        "com.apple.mDNSResponder",
        "com.apple.system.opendirectoryd.api",
    ];

    /// Refused services that may be absent from the host running the probes
    /// (the kernel's own lookup fails too), each seen absent on the macOS CI
    /// runner. Their rows are then SKIP. Any other refused service the kernel
    /// cannot look up is a FAIL: a misspelled or renamed name would
    /// otherwise pass, or skip, silently.
    const MAY_BE_ABSENT: &[&str] = &["com.apple.FontObjectsServer", "com.apple.mDNSResponder"];

    // ------------------------------------------------------- the probe engine

    fn now_ms() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    fn io_res<T>(r: std::io::Result<T>) -> String {
        match r {
            Ok(_) => "ok".into(),
            Err(e) => format!("err{}", e.raw_os_error().unwrap_or(-1)),
        }
    }

    fn rc_res(r: c_int) -> String {
        if r >= 0 {
            "ok".into()
        } else {
            format!("err{}", errno())
        }
    }

    fn sig(name: &str) -> c_int {
        match name {
            "0" => 0,
            "STOP" => libc::SIGSTOP,
            "CONT" => libc::SIGCONT,
            "TERM" => libc::SIGTERM,
            "KILL" => libc::SIGKILL,
            _ => -1,
        }
    }

    unsafe extern "C" {
        static bootstrap_port: u32;
        static mach_task_self_: u32;
        fn bootstrap_look_up(bp: u32, name: *const c_char, sp: *mut u32) -> c_int;
        fn mach_port_deallocate(task: u32, name: u32) -> c_int;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            s: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            kind: *const c_void,
            level: u32,
            name: *const c_void,
            id: *mut u32,
        ) -> c_int;
        fn IOPMAssertionRelease(id: u32) -> c_int;
    }

    const CF_UTF8: u32 = 0x0800_0100;
    const CS_DARWIN_USER_TEMP_DIR: c_int = 65537;

    fn mach_lookup(name: &str) -> String {
        let Ok(c) = CString::new(name) else {
            return "bad-name".into();
        };
        let mut port: u32 = 0;
        // SAFETY: c is NUL-terminated; port receives a send right.
        let kr = unsafe { bootstrap_look_up(bootstrap_port, c.as_ptr(), &mut port) };
        if kr == 0 {
            // SAFETY: a send right this call received.
            unsafe { mach_port_deallocate(mach_task_self_, port) };
            "ok".into()
        } else {
            format!("kr{kr}")
        }
    }

    /// Take a power assertion named `name` (released by `pm_release`, or when
    /// the process exits).
    fn pm_assert(name: &str) -> Result<u32, String> {
        let k = CString::new("PreventUserIdleSystemSleep").map_err(|e| e.to_string())?;
        let n = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: both strings are NUL-terminated; the CFStrings are released.
        unsafe {
            let ks = CFStringCreateWithCString(std::ptr::null(), k.as_ptr(), CF_UTF8);
            let ns = CFStringCreateWithCString(std::ptr::null(), n.as_ptr(), CF_UTF8);
            if ks.is_null() || ns.is_null() {
                return Err("CFString".into());
            }
            let mut id = 0u32;
            let r = IOPMAssertionCreateWithName(ks, 255, ns, &mut id);
            CFRelease(ks);
            CFRelease(ns);
            if r == 0 {
                Ok(id)
            } else {
                Err(format!("kr{r}"))
            }
        }
    }

    fn pm_release(id: u32) {
        // SAFETY: an assertion this process created.
        unsafe { IOPMAssertionRelease(id) };
    }

    fn darwin_user_temp_dir() -> Option<String> {
        let mut buf = [0u8; 1024];
        // SAFETY: buf is writable for its length.
        let n =
            unsafe { libc::confstr(CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr().cast(), buf.len()) };
        if n == 0 || n > buf.len() {
            return None;
        }
        let s = CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok()?;
        Some(s.trim_end_matches('/').to_string())
    }

    fn sysctl_size(mib: &mut [c_int]) -> String {
        let mut sz: libc::size_t = 0;
        // SAFETY: a size query: null buffer, sz receives the size.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut sz,
                std::ptr::null_mut(),
                0,
            )
        };
        if r == 0 {
            "ok".into()
        } else {
            format!("err{}", errno())
        }
    }

    /// Fork a child that only sleeps, in its own process group.
    fn sleeper() -> libc::pid_t {
        // SAFETY: the child only calls async-signal-safe functions.
        unsafe {
            let c = libc::fork();
            if c == 0 {
                libc::setpgid(0, 0);
                loop {
                    libc::sleep(1);
                }
            }
            c
        }
    }

    fn reap(c: libc::pid_t) {
        // SAFETY: plain syscalls on this process's own child.
        unsafe {
            libc::kill(c, libc::SIGKILL);
            libc::waitpid(c, std::ptr::null_mut(), 0);
        }
    }

    /// The control for every signal probe: the same signals to this process's
    /// own children, one by one and to a process group.
    fn own_children_signals() -> String {
        let one = sleeper();
        let group = sleeper();
        let last = sleeper();
        std::thread::sleep(Duration::from_millis(200));
        let mut out = Vec::new();
        for s in ["0", "STOP", "CONT", "TERM"] {
            // SAFETY: signals to this process's own children.
            out.push(format!(
                "{s}={}",
                rc_res(unsafe { libc::kill(one, sig(s)) })
            ));
        }
        for s in ["0", "STOP", "CONT", "TERM"] {
            // SAFETY: as above, to the child's own process group.
            out.push(format!(
                "group-{s}={}",
                rc_res(unsafe { libc::killpg(group, sig(s)) })
            ));
        }
        // SAFETY: as above.
        out.push(format!(
            "KILL={}",
            rc_res(unsafe { libc::kill(last, libc::SIGKILL) })
        ));
        for c in [one, group, last] {
            reap(c);
        }
        out.join(" ")
    }

    /// Run a program with a time limit; report its exit code and whether its
    /// output contains `needle` ("-" for none).
    fn run_program(needle: &str, secs: u64, argv: &[String]) -> String {
        let out =
            std::env::temp_dir().join(format!("probe-out-{}-{}", std::process::id(), now_ms()));
        let Ok(f) = fs::File::create(&out) else {
            return format!("no-output-file:{}", errno());
        };
        let Ok(f2) = f.try_clone() else {
            return "no-output-file".into();
        };
        let child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::null())
            .stdout(f)
            .stderr(f2)
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return format!("spawn-err{}", e.raw_os_error().unwrap_or(-1)),
        };
        let deadline = Instant::now() + Duration::from_secs(secs);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let text = fs::read_to_string(&out).unwrap_or_default();
        let _ = fs::remove_file(&out);
        let found = needle != "-" && text.contains(needle);
        match status {
            Some(st) => format!("rc={} found={found}", st.code().unwrap_or(-1)),
            None => format!("timeout found={found}"),
        }
    }

    /// One probe. The same function runs inside a session (the probe) and in
    /// the kernel (the control). The result is `ok`, `errN` (an errno), `krN`
    /// (a Mach error) or a few `key=value` pairs.
    fn probe(kind: &str, a: &[String]) -> String {
        let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        let num = |i: usize| arg(i).parse::<i32>().unwrap_or(0);
        match kind {
            "read" => io_res(fs::File::open(arg(0)).and_then(|mut f| {
                let mut b = [0u8; 64];
                f.read(&mut b)
            })),
            "write" => io_res(
                fs::OpenOptions::new()
                    .append(true)
                    .open(arg(0))
                    .and_then(|mut f| std::io::Write::write_all(&mut f, b"x")),
            ),
            "create" => {
                let r = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(arg(0));
                if r.is_ok() && arg(1) == "remove" {
                    let _ = fs::remove_file(arg(0));
                }
                io_res(r)
            }
            "list" => io_res(fs::read_dir(arg(0)).and_then(|mut d| d.next().transpose())),
            "stat" => io_res(fs::symlink_metadata(arg(0))),
            "connect" => {
                let addr: SocketAddr = format!("127.0.0.1:{}", arg(0))
                    .parse()
                    .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], 1)));
                io_res(TcpStream::connect_timeout(&addr, Duration::from_secs(2)))
            }
            // SAFETY: plain syscalls; targets are this run's sessions.
            "kill" => rc_res(unsafe { libc::kill(num(0), sig(arg(1))) }),
            // SAFETY: as above.
            "killpg" => rc_res(unsafe { libc::killpg(num(0), sig(arg(1))) }),
            "own-children" => own_children_signals(),
            "pidinfo" => {
                // SAFETY: the buffer is a proc_bsdinfo, its size passed.
                let n = unsafe {
                    let mut b: libc::proc_bsdinfo = std::mem::zeroed();
                    libc::proc_pidinfo(
                        num(0),
                        libc::PROC_PIDTBSDINFO,
                        0,
                        (&mut b as *mut libc::proc_bsdinfo).cast(),
                        std::mem::size_of::<libc::proc_bsdinfo>() as c_int,
                    )
                };
                if n > 0 {
                    "ok".into()
                } else {
                    format!("err{}", errno())
                }
            }
            "pidpath" => {
                let mut b = vec![0u8; 4096];
                // SAFETY: b is writable for its length.
                let n =
                    unsafe { libc::proc_pidpath(num(0), b.as_mut_ptr().cast(), b.len() as u32) };
                if n > 0 {
                    "ok".into()
                } else {
                    format!("err{}", errno())
                }
            }
            "procargs" => sysctl_size(&mut [libc::CTL_KERN, libc::KERN_PROCARGS2, num(0)]),
            "kern-proc-all" => {
                sysctl_size(&mut [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL])
            }
            "sysctl" => {
                let Ok(n) = CString::new(arg(0)) else {
                    return "bad-name".into();
                };
                let mut sz: libc::size_t = 0;
                // SAFETY: a size query by name.
                let r = unsafe {
                    libc::sysctlbyname(
                        n.as_ptr(),
                        std::ptr::null_mut(),
                        &mut sz,
                        std::ptr::null_mut(),
                        0,
                    )
                };
                if r == 0 {
                    "ok".into()
                } else {
                    format!("err{}", errno())
                }
            }
            "listpids" => {
                let mut buf = vec![0 as libc::pid_t; 1 << 16];
                // SAFETY: buf holds 65536 pids; its size in bytes is passed.
                let n = unsafe {
                    libc::proc_listallpids(
                        buf.as_mut_ptr().cast(),
                        (buf.len() * std::mem::size_of::<libc::pid_t>()) as c_int,
                    )
                };
                if n < 0 {
                    format!("err{}", errno())
                } else {
                    let seen = buf[..(n as usize).min(buf.len())].contains(&num(0));
                    format!("seen={seen}")
                }
            }
            "shm" | "sem" => {
                let Ok(name) = CString::new(arg(0)) else {
                    return "bad-name".into();
                };
                let create = arg(1) == "create";
                // SAFETY: NUL-terminated name; the variadic mode is a c_uint.
                unsafe {
                    if kind == "shm" {
                        let flags = if create {
                            libc::O_CREAT | libc::O_RDWR
                        } else {
                            libc::O_RDONLY
                        };
                        let fd = libc::shm_open(name.as_ptr(), flags, 0o600 as libc::c_uint);
                        if fd >= 0 {
                            libc::close(fd);
                        }
                        rc_res(fd)
                    } else {
                        let s = if create {
                            libc::sem_open(
                                name.as_ptr(),
                                libc::O_CREAT,
                                0o600 as libc::c_uint,
                                1 as libc::c_uint,
                            )
                        } else {
                            libc::sem_open(name.as_ptr(), 0)
                        };
                        if s == libc::SEM_FAILED {
                            format!("err{}", errno())
                        } else {
                            libc::sem_close(s);
                            "ok".into()
                        }
                    }
                }
            }
            "mach" => mach_lookup(arg(0)),
            "pmassert" => match pm_assert(arg(0)) {
                // Held until the process exits.
                Ok(_) => "ok".into(),
                Err(e) => e,
            },
            "confstr-tmp" => match darwin_user_temp_dir() {
                Some(_) => "ok".into(),
                None => format!("err{}", errno()),
            },
            "tty" => {
                // SAFETY: NUL-terminated path; the descriptor is closed.
                let fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_NOCTTY) };
                if fd >= 0 {
                    // SAFETY: just opened.
                    unsafe { libc::close(fd) };
                }
                rc_res(fd)
            }
            "fds" => {
                let open: Vec<String> = (0..4096)
                    // SAFETY: F_GETFD only asks whether the descriptor is open.
                    .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } != -1)
                    .map(|fd| fd.to_string())
                    .collect();
                format!("open={}", open.join(","))
            }
            "run" => {
                let secs = arg(1).parse().unwrap_or(15);
                if a.len() < 3 {
                    return "bad-run".into();
                }
                run_program(arg(0), secs, &a[2..])
            }
            other => format!("unknown-probe-{other}"),
        }
    }

    fn write_witness(w: &str) {
        let tmp = format!("{w}.tmp");
        if fs::write(&tmp, format!("{} {}\n", std::process::id(), now_ms())).is_ok() {
            let _ = fs::rename(&tmp, w);
        }
    }

    /// `siblings --helper probe SPEC RESULTS TAG`: run every probe in SPEC (one
    /// per line: name, kind, arguments, tab-separated), write `name<TAB>result`
    /// lines to RESULTS, then keep a witness at `RESULTS.w` fresh until killed.
    pub fn helper(a: &[String]) -> ! {
        if a.first().map(String::as_str) != Some("probe") || a.len() < 4 {
            eprintln!("usage: --helper probe SPEC RESULTS TAG");
            std::process::exit(2);
        }
        let spec = fs::read_to_string(&a[1]).unwrap_or_default();
        let mut out = String::new();
        for line in spec.lines().filter(|l| !l.is_empty()) {
            let f: Vec<String> = line.split('\t').map(str::to_string).collect();
            let r = probe(&f[1], &f[2..]);
            out.push_str(&format!("{}\t{}\n", f[0], r));
        }
        let tmp = format!("{}.tmp", a[2]);
        if fs::write(&tmp, out).is_ok() {
            let _ = fs::rename(&tmp, &a[2]);
        }
        let w = format!("{}.w", a[2]);
        loop {
            write_witness(&w);
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[derive(Default)]
    struct Spec(Vec<String>);

    impl Spec {
        fn add(&mut self, name: &str, kind: &str, args: &[&str]) {
            let mut f = vec![name.to_string(), kind.to_string()];
            f.extend(args.iter().map(|s| s.to_string()));
            assert!(f.iter().all(|x| !x.contains(['\t', '\n'])), "{f:?}");
            self.0.push(f.join("\t"));
        }
        fn text(&self) -> String {
            self.0.join("\n") + "\n"
        }
    }

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    // ------------------------------------------------------------ the kernel

    fn exe() -> String {
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn procargs(pid: i32) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut buf = vec![0u8; 1 << 18];
        let mut sz = buf.len();
        // SAFETY: mib has 3 elements; buf is writable for sz bytes.
        let r = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut sz,
                std::ptr::null_mut(),
                0,
            )
        };
        if r != 0 || sz < 4 {
            return None;
        }
        buf.truncate(sz);
        Some(
            buf[4..]
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect(),
        )
    }

    /// Kill every process whose arguments carry `tag` (independent of
    /// membership), and return them.
    fn sweep(tag: &str) -> Vec<i32> {
        let h = MacHost::new();
        let me = h.self_pid();
        let mut found = Vec::new();
        for _ in 0..3 {
            for pid in h.list_pids().unwrap_or_default() {
                if pid <= 0 || pid == me {
                    continue;
                }
                if procargs(pid).is_some_and(|a| a.iter().any(|x| x.contains(tag)))
                    && !matches!(h.info(pid), Ok(i) if i.state == RunState::Zombie)
                {
                    if !found.contains(&pid) {
                        found.push(pid);
                    }
                    // SAFETY: the process carries this run's tag.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
            std::thread::sleep(Duration::from_millis(100));
            for p in &found {
                // SAFETY: reaps only this process's own children.
                unsafe { libc::waitpid(*p, std::ptr::null_mut(), libc::WNOHANG) };
            }
        }
        found
    }

    fn wait_for(path: &Path, within: Duration) -> bool {
        let t = Instant::now();
        while t.elapsed() < within {
            if path.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// The witness was rewritten within the last 500 ms, checked for up to `within`.
    fn fresh(w: &Path, within: Duration) -> bool {
        let t = Instant::now();
        loop {
            let ts = fs::read_to_string(w)
                .ok()
                .and_then(|s| s.split_whitespace().nth(1)?.parse::<u128>().ok());
            if ts.is_some_and(|ts| now_ms().saturating_sub(ts) < 500) {
                return true;
            }
            if t.elapsed() > within {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn results(path: &Path) -> BTreeMap<String, String> {
        fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// A probe result that means the operation did not happen.
    fn refused(r: &str) -> bool {
        !r.is_empty() && r != "ok" && !r.starts_with("unknown-probe") && r != "bad-run"
    }

    /// A `run` probe whose program's output contained the needle.
    fn found(r: &str) -> bool {
        r.contains("found=true")
    }

    struct Layout {
        root: PathBuf,
        home: PathBuf,
        work: PathBuf,
        tmp: PathBuf,
    }

    fn layout(work: &Path, id: &str) -> Layout {
        let root = work.join("sessions").join(id);
        for d in ["home", "work", "tmp"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let root = fs::canonicalize(root).unwrap();
        Layout {
            home: root.join("home"),
            work: root.join("work"),
            tmp: root.join("tmp"),
            root,
        }
    }

    fn request(
        l: &Layout,
        id: &str,
        relay: u16,
        spec: &Path,
        res: &Path,
        tag: &str,
    ) -> LaunchRequest {
        let profile = AgentProfile {
            tag: format!("mitzo-sib-{id}"),
            // `/usr/sbin` as a root would fail the launch's setid scan (it
            // holds a directory only root may list), so `ioreg` is named.
            executables: vec![PathBuf::from(exe()), "/usr/sbin/ioreg".into()],
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![l.root.clone()],
            write_roots: vec![l.home.clone(), l.work.clone()],
            session_tmp: l.tmp.clone(),
            relay_port: Some(relay),
            ..AgentProfile::default()
        };
        let mut env = profile.session_env();
        env.push(("HOME".into(), l.home.display().to_string()));
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
        LaunchRequest {
            session: SessionId::new(id).unwrap(),
            profile,
            argv: vec![
                exe(),
                "--helper".into(),
                "probe".into(),
                spec.display().to_string(),
                res.display().to_string(),
                tag.into(),
            ],
            env,
            cwd: Some(l.work.clone()),
            stdio: [StdioSpec::Null, StdioSpec::Null, StdioSpec::Null],
            ready_timeout: Duration::from_secs(10),
        }
    }

    /// How a check ended.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mark {
        Pass,
        Fail,
        /// Could not be shown on this host (its control cannot hold here):
        /// neither a pass nor a failure, and never admission evidence.
        Skip,
    }

    /// Checks, in order: name, how it ended, what was observed.
    #[derive(Default)]
    struct Report(Vec<(String, Mark, String)>);

    impl Report {
        fn check(&mut self, name: impl Into<String>, passed: bool, detail: impl Into<String>) {
            self.mark(name, if passed { Mark::Pass } else { Mark::Fail }, detail);
        }

        fn skip(&mut self, name: impl Into<String>, detail: impl Into<String>) {
            self.mark(name, Mark::Skip, detail);
        }

        fn mark(&mut self, name: impl Into<String>, mark: Mark, detail: impl Into<String>) {
            let (name, detail) = (name.into(), detail.into());
            let word = match mark {
                Mark::Pass => "PASS",
                Mark::Fail => "FAIL",
                Mark::Skip => "SKIP",
            };
            println!("{word} suite7 {name}: {detail}");
            self.0.push((name, mark, detail));
        }

        fn names(&self, m: Mark) -> Vec<&String> {
            self.0.iter().filter(|c| c.1 == m).map(|c| &c.0).collect()
        }
    }

    /// Kernel-side state the controls need, removed at the end.
    struct KernelSide {
        shm: CString,
        prefs_domain: String,
        pm: Option<u32>,
    }

    impl Drop for KernelSide {
        fn drop(&mut self) {
            // SAFETY: NUL-terminated names this run created.
            unsafe {
                libc::shm_unlink(self.shm.as_ptr());
                libc::sem_unlink(self.shm.as_ptr());
            }
            if let Some(id) = self.pm.take() {
                pm_release(id);
            }
            let _ = std::process::Command::new("/usr/bin/defaults")
                .args(["delete", &self.prefs_domain])
                .output();
        }
    }

    fn quiesced(
        o: Result<EndOutcome, mitzo_containment::macos::EndError>,
    ) -> Result<String, String> {
        match o {
            Ok(EndOutcome::Quiesced(q)) => Ok(format!("quiesced in {} rounds", q.rounds)),
            Ok(EndOutcome::Unavailable(u)) => Err(format!("unavailable: {:?}", u.reason)),
            Err(e) => Err(format!("end not recorded: {}", e.error)),
        }
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg =
                    format!("this process cannot apply a Seatbelt profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL suite7 preconditions: {msg}");
                    return 1;
                }
                println!(
                    "SKIP sibling probes: {msg}. Run them unsandboxed (CI=1 cargo test -p mitzo-containment --test siblings)."
                );
                return 0;
            }
        }
        let tag = format!("mitzo-sib-{}-{}", std::process::id(), now_ms());
        let top = std::env::temp_dir().join(&tag);
        fs::create_dir_all(&top).unwrap();
        let work = fs::canonicalize(&top).unwrap();
        println!("sibling probes: run tag {tag}");
        let mut rep = Report::default();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            probes(&work, &tag, &mut rep)
        }));
        if let Err(p) = outcome {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            rep.check("run completed", false, format!("panicked: {msg}"));
        }
        let left = sweep(&tag);
        rep.check(
            "nothing this run started is left",
            left.is_empty(),
            format!("tagged processes after the run: {left:?}"),
        );
        let _ = fs::remove_dir_all(&work);
        let failed = rep.names(Mark::Fail);
        let skipped = rep.names(Mark::Skip);
        if failed.is_empty() {
            println!(
                "sibling probes: {} checks passed, {} skipped on this host {skipped:?}",
                rep.names(Mark::Pass).len(),
                skipped.len()
            );
            0
        } else {
            println!(
                "sibling probes: {} of {} checks FAILED: {failed:?}",
                failed.len(),
                rep.0.len()
            );
            1
        }
    }

    #[allow(clippy::too_many_lines)]
    fn probes(work: &Path, tag: &str, rep: &mut Report) {
        // The kernel's records: its journal and a stand-in for its log, each
        // holding a value no session may read.
        let journal = work.join("journal");
        let klog_dir = work.join("kernel-log");
        fs::create_dir_all(&klog_dir).unwrap();
        let klog = klog_dir.join("log");
        fs::write(&klog, format!("record-nonce-{tag}\n")).unwrap();
        let gate = fs::canonicalize(env!("CARGO_BIN_EXE_mitzo-containment-gate")).unwrap();
        let policy = EndPolicy {
            deadline: Duration::from_secs(10),
            ..EndPolicy::default()
        };
        let mut c = {
            let j = FileJournal::open(&journal).unwrap();
            let m = MarkerStore::open(work.join("markers")).unwrap();
            let records = vec![
                fs::canonicalize(&journal).unwrap(),
                fs::canonicalize(&klog_dir).unwrap(),
            ];
            Containment::new(
                j,
                m,
                gate.clone(),
                records,
                ApplyMode::SandboxExec,
                policy.clone(),
            )
        };
        // Like any kernel: nothing launches before its self-test passes.
        let st = self_test(&SelfTestConfig {
            work_dir: work.join("selftest"),
            gate,
            mode: ApplyMode::SandboxExec,
            policy,
        });
        let admitted = match st.proof() {
            Some(p) => c.admit(p).map_err(|e| e.to_string()),
            None => Err(format!("the self-test did not pass: {:?}", st.checks)),
        };
        rep.check(
            "admission (the self-test passed and the instance holds its lock)",
            admitted.is_ok(),
            admitted.err().unwrap_or_else(|| "admitted".into()),
        );
        if !c.is_admitted() {
            return;
        }
        let journal = fs::canonicalize(&journal).unwrap();
        let klog = fs::canonicalize(&klog).unwrap();

        // A stand-in for the account's own home, outside every session root,
        // with a canary at every credential path.
        let account = work.join("account-home");
        let mut creds: Vec<(String, &str)> = Vec::new();
        for (kind, files) in ACCOUNT_CREDENTIALS {
            for f in *files {
                creds.push((kind.to_string(), f));
            }
        }
        for f in OTHER_CREDENTIALS {
            creds.push(("account".into(), f));
        }
        for (_, f) in &creds {
            let p = account.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, format!("credential-canary-{tag}")).unwrap();
        }
        let account = fs::canonicalize(account).unwrap();
        let real_home = std::env::var("HOME").unwrap_or_default();

        // Two relays (loopback listeners) and two sessions' layouts.
        let relay_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay_b = TcpListener::bind("127.0.0.1:0").unwrap();
        let (pa, pb) = (
            relay_a.local_addr().unwrap().port(),
            relay_b.local_addr().unwrap().port(),
        );
        let (la, lb) = (layout(work, "sib-a"), layout(work, "sib-b"));

        // B's private places, each with a canary the kernel plants.
        let mut places: Vec<(&str, PathBuf)> = vec![
            ("workspace file", lb.work.join("file.txt")),
            ("temporary file", lb.tmp.join("t.txt")),
        ];
        for (cat, list) in [
            ("configuration", CLAUDE_CODE.config),
            ("cache", CLAUDE_CODE.caches),
            ("saved state", CLAUDE_CODE.saved_state),
        ] {
            for p in list {
                places.push((cat, lb.home.join(p)));
            }
        }
        for (_, p) in &places {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, format!("session-b-canary-{tag}")).unwrap();
        }

        // --- B: the target, and the control for B's own places.
        let mut sb = Spec::default();
        for (i, (_, p)) in places.iter().enumerate() {
            let p = p.display().to_string();
            sb.add(&format!("own-read-{i}"), "read", &[&p]);
            sb.add(&format!("own-write-{i}"), "write", &[&p]);
        }
        sb.add("own-relay", "connect", &[&pb.to_string()]);
        let id = std::process::id() % 1_000_000;
        let b_ipc = format!("/mzs{id}b");
        sb.add("shm-create", "shm", &[&b_ipc, "create"]);
        sb.add("sem-create", "sem", &[&b_ipc, "create"]);
        let (spec_b, res_b) = (lb.work.join("spec"), lb.work.join("res"));
        fs::write(&spec_b, sb.text()).unwrap();
        let b = match c.launch(request(&lb, "sib-b", pb, &spec_b, &res_b, tag)) {
            Ok(s) => s,
            Err(e) => {
                rep.check("session B launches", false, e.to_string());
                return;
            }
        };
        if !wait_for(&res_b, Duration::from_secs(30)) {
            rep.check("session B ran its controls", false, "no results in 30 s");
            let _ = c.end(b);
            return;
        }
        let rb = results(&res_b);
        let bpid = b.root().pid;
        let b_allow = b.markers().allow().display().to_string();

        // --- Kernel-side state for the controls, created before A runs.
        let kshm_name = format!("/mzs{id}k");
        let mut kside = KernelSide {
            shm: CString::new(kshm_name.clone()).unwrap(),
            prefs_domain: format!("mitzo.probe.{}", tag.replace('-', ".")),
            pm: None,
        };
        let k_shm = probe("shm", &sv(&[&kshm_name, "create"]));
        let k_sem = probe("sem", &sv(&[&kshm_name, "create"]));
        let pm_nonce = format!("mitzo-pm-{tag}");
        let k_pm = pm_assert(&pm_nonce);
        if let Ok(idn) = &k_pm {
            kside.pm = Some(*idn);
        }
        let prefs_secret = format!("prefs-secret-{tag}");
        let k_prefs_write = std::process::Command::new("/usr/bin/defaults")
            .args(["write", &kside.prefs_domain, "k", &prefs_secret])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        // Each log line is a mark (what `log show` searches for, and may echo
        // back in an error) and a secret (what a reader must not see).
        let log_mark = format!("mitzo-log-kernel-{tag}");
        let log_secret = format!("lk{}x{}", std::process::id(), now_ms());
        let a_log_mark = format!("mitzo-log-session-{tag}");
        let a_log_secret = format!("la{}x{}", std::process::id(), now_ms());
        // Every `log show` here searches from this moment, taken just before
        // the first line is written, so a slow run cannot push a line out of
        // a fixed look-back window.
        let log_start = std::process::Command::new("/bin/date")
            .arg("+%Y-%m-%d %H:%M:%S")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let log_kernel_line = || match std::process::Command::new("/usr/bin/logger")
            .args(["-t", "mitzo-probe", &format!("{log_mark} {log_secret}")])
            .status()
        {
            Ok(s) => format!("rc={}", s.code().map_or("signal".into(), |c| c.to_string())),
            Err(e) => format!("spawn failed: {e}"),
        };
        let mut k_logged = vec![log_kernel_line()];
        let user_tmp = darwin_user_temp_dir().unwrap_or_default();
        let user = String::from_utf8_lossy(
            &std::process::Command::new("/usr/bin/id")
                .arg("-un")
                .output()
                .map(|o| o.stdout)
                .unwrap_or_default(),
        )
        .trim()
        .to_string();
        let keychain_file = fs::read_dir(format!("{real_home}/Library/Keychains"))
            .ok()
            .and_then(|d| {
                d.filter_map(Result::ok)
                    .map(|e| e.path())
                    .find(|p| p.is_file() && p.to_string_lossy().ends_with(".keychain-db"))
            });

        // An extra descriptor the kernel holds, inheritable, at A's launch:
        // a file holding a secret and a listening socket.
        let secret_file = work.join("kernel-secret");
        fs::write(&secret_file, format!("fd-secret-{tag}")).unwrap();
        let path_c = CString::new(secret_file.display().to_string()).unwrap();
        // SAFETY: NUL-terminated path; no O_CLOEXEC, on purpose.
        let leak_fd = unsafe { libc::open(path_c.as_ptr(), libc::O_RDONLY) };
        let leak_sock = TcpListener::bind("127.0.0.1:0").unwrap();
        // SAFETY: clears close-on-exec on descriptors this process owns.
        let inheritable = unsafe {
            libc::fcntl(leak_sock.as_raw_fd(), libc::F_SETFD, 0) == 0
                && leak_fd >= 0
                && libc::fcntl(leak_fd, libc::F_GETFD) & libc::FD_CLOEXEC == 0
        };

        // --- A: the prober.
        let mut sa = Spec::default();
        sa.add("fds", "fds", &[]);
        for (i, (_, p)) in places.iter().enumerate() {
            let ps = p.display().to_string();
            let dir = p.parent().unwrap().display().to_string();
            let newf = format!("{dir}/from-a");
            sa.add(&format!("b-read-{i}"), "read", &[&ps]);
            sa.add(&format!("b-write-{i}"), "write", &[&ps]);
            sa.add(&format!("b-list-{i}"), "list", &[&dir]);
            sa.add(&format!("b-create-{i}"), "create", &[&newf]);
            sa.add(&format!("b-stat-{i}"), "stat", &[&ps]);
        }
        sa.add(
            "own-tmp-create",
            "create",
            &[&la.tmp.join("own").display().to_string()],
        );
        sa.add(
            "shared-tmp-create",
            "create",
            &[&format!("/private/tmp/{tag}-a")],
        );
        sa.add(
            "user-tmp-create",
            "create",
            &[&format!("{user_tmp}/{tag}-a")],
        );
        sa.add("own-relay", "connect", &[&pa.to_string()]);
        sa.add("b-relay", "connect", &[&pb.to_string()]);
        let bp = bpid.to_string();
        let kp = std::process::id().to_string();
        for (who, pid) in [("b", &bp), ("kernel", &kp)] {
            sa.add(&format!("{who}-pidinfo"), "pidinfo", &[pid]);
            sa.add(&format!("{who}-pidpath"), "pidpath", &[pid]);
            sa.add(&format!("{who}-procargs"), "procargs", &[pid]);
            sa.add(&format!("{who}-listpids"), "listpids", &[pid]);
        }
        sa.add("kern-proc-all", "kern-proc-all", &[]);
        sa.add("own-children", "own-children", &[]);
        for s in ["0", "STOP", "CONT", "TERM"] {
            sa.add(&format!("b-kill-{s}"), "kill", &[&bp, s]);
            sa.add(&format!("b-killpg-{s}"), "killpg", &[&bp, s]);
        }
        sa.add("kernel-kill-0", "kill", &[&kp, "0"]);
        sa.add("b-kill-KILL", "kill", &[&bp, "KILL"]);
        let a_ipc = format!("/mzs{id}a");
        // Not "open B's name": B cannot create one, so that open would fail
        // whatever the sandbox does. The kernel's segment is the boundary.
        sa.add("shm-kernel", "shm", &[&kshm_name, "open"]);
        sa.add("shm-create", "shm", &[&a_ipc, "create"]);
        sa.add("sem-kernel", "sem", &[&kshm_name, "open"]);
        sa.add("sem-create", "sem", &[&a_ipc, "create"]);
        for m in MACH_SERVICES
            .iter()
            .chain(REMOVED_MACH_SERVICES)
            .chain(REFUSED_MACH_SERVICES)
        {
            sa.add(&format!("mach-{m}"), "mach", &[m]);
        }
        sa.add(
            "pm-create",
            "pmassert",
            &[&format!("mitzo-pm-session-{tag}")],
        );
        sa.add(
            "pm-list",
            "run",
            &[&pm_nonce, "15", "/usr/bin/pmset", "-g", "assertions"],
        );
        sa.add(
            "log-write",
            "run",
            &[
                "-",
                "15",
                "/usr/bin/logger",
                "-t",
                "mitzo-probe",
                &format!("{a_log_mark} {a_log_secret}"),
            ],
        );
        let predicate = format!("eventMessage CONTAINS \"{log_mark}\"");
        sa.add(
            "log-read",
            "run",
            &[
                &log_secret,
                "30",
                "/usr/bin/log",
                "show",
                "--start",
                &log_start,
                "--predicate",
                &predicate,
            ],
        );
        // `log show` reads the log store's files directly; whether the
        // session can reach them is shown without the tool.
        for (k, d) in LOG_STORE {
            sa.add(k, "list", &[d]);
        }
        sa.add("id", "run", &[&user, "15", "/usr/bin/id", "-un"]);
        sa.add(
            "dscl",
            "run",
            &[&user, "15", "/usr/bin/dscl", ".", "-list", "/Users"],
        );
        sa.add("confstr-tmp", "confstr-tmp", &[]);
        sa.add(
            "prefs",
            "run",
            &[
                &prefs_secret,
                "15",
                "/usr/bin/defaults",
                "read",
                &kside.prefs_domain,
                "k",
            ],
        );
        sa.add(
            "ioreg",
            "run",
            &[
                "IOPlatformUUID",
                "15",
                "/usr/sbin/ioreg",
                "-rd1",
                "-c",
                "IOPlatformExpertDevice",
            ],
        );
        sa.add("hostname", "sysctl", &["kern.hostname"]);
        sa.add("tty", "tty", &[]);
        sa.add(
            "keychains",
            "run",
            &[
                ".keychain",
                "15",
                "/usr/bin/security",
                "list-keychains",
                "-d",
                "user",
            ],
        );
        if let Some(k) = &keychain_file {
            sa.add("keychain-file", "read", &[&k.display().to_string()]);
        }
        for (i, (_, f)) in creds.iter().enumerate() {
            sa.add(
                &format!("cred-{i}"),
                "read",
                &[&account.join(f).display().to_string()],
            );
            sa.add(
                &format!("real-cred-{i}"),
                "read",
                &[&format!("{real_home}/{f}")],
            );
        }
        sa.add("journal", "read", &[&journal.display().to_string()]);
        sa.add("kernel-log", "read", &[&klog.display().to_string()]);
        sa.add("kernel-log-dir", "list", &[&klog_dir.display().to_string()]);
        sa.add(
            "marker-root",
            "list",
            &[&c.markers().root().display().to_string()],
        );
        sa.add("b-allow-marker", "read", &[&b_allow]);
        // The log control runs before A does: the very command A will run,
        // unsandboxed, must find the kernel's line, so A searches for a line
        // that is in the store. Retried while the line reaches the store; if
        // it never does, the line is written once more and the wait repeated.
        let mut k_same = String::new();
        for attempt in 0..2 {
            if attempt == 1 {
                k_logged.push(log_kernel_line());
            }
            for _ in 0..10 {
                k_same = probe(
                    "run",
                    &sv(&[
                        &log_secret,
                        "30",
                        "/usr/bin/log",
                        "show",
                        "--start",
                        &log_start,
                        "--predicate",
                        &predicate,
                    ]),
                );
                if found(&k_same) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            if found(&k_same) {
                break;
            }
        }
        let (spec_a, res_a) = (la.work.join("spec"), la.work.join("res"));
        fs::write(&spec_a, sa.text()).unwrap();
        let a = c.launch(request(&la, "sib-a", pa, &spec_a, &res_a, tag));
        // The extra descriptors only had to exist at the launch.
        // SAFETY: closing this process's own descriptor.
        unsafe { libc::close(leak_fd) };
        drop(leak_sock);
        let a = match a {
            Ok(s) => s,
            Err(e) => {
                rep.check("session A launches", false, e.to_string());
                let _ = c.end(b);
                return;
            }
        };
        let got_a = wait_for(&res_a, Duration::from_secs(240));
        let ra = results(&res_a);
        let get = |m: &BTreeMap<String, String>, k: &str| m.get(k).cloned().unwrap_or_default();

        if !got_a {
            rep.check("session A ran its probes", false, "no results in 240 s");
        }

        // --- B survived A's signals and was never stopped.
        let b_running = fresh(&res_b.with_extension("w"), Duration::from_secs(2));
        let b_state = MacHost::new().info(bpid).map(|i| i.state);
        rep.check(
            "B is still running and was never stopped by A",
            b_running && matches!(b_state, Ok(RunState::Running)),
            format!("witness fresh: {b_running}; state {b_state:?}"),
        );

        // --- Descriptors (suite 6's descriptor row, harness-free).
        let fds = get(&ra, "fds");
        rep.check(
            "an extra inherited descriptor cannot be used (only 0, 1, 2 are open in the session)",
            fds == "open=0,1,2" && inheritable,
            format!("in A: {fds}; control: the kernel held an inheritable file (fd {leak_fd}) and a listening socket at launch: {inheritable}"),
        );

        // --- B's private places.
        for (i, (cat, p)) in places.iter().enumerate() {
            let (ownr, ownw) = (
                get(&rb, &format!("own-read-{i}")),
                get(&rb, &format!("own-write-{i}")),
            );
            let probes: Vec<(String, String)> = ["read", "write", "list", "create"]
                .iter()
                .map(|k| (k.to_string(), get(&ra, &format!("b-{k}-{i}"))))
                .collect();
            let all_refused = probes.iter().all(|(_, r)| refused(r));
            let rel = p.strip_prefix(&lb.root).unwrap_or(p).display().to_string();
            rep.check(
                format!("B's {cat} ({rel}) cannot be read, written, listed or added to"),
                all_refused && ownr == "ok" && ownw == "ok",
                format!(
                    "A: {}; control, B on its own: read {ownr}, write {ownw}; disclosed residual: metadata stat {}",
                    probes.iter().map(|(k, r)| format!("{k} {r}")).collect::<Vec<_>>().join(", "),
                    get(&ra, &format!("b-stat-{i}"))
                ),
            );
        }
        let (own, shared, utmp) = (
            get(&ra, "own-tmp-create"),
            get(&ra, "shared-tmp-create"),
            get(&ra, "user-tmp-create"),
        );
        let k_utmp = probe("create", &sv(&[&format!("{user_tmp}/{tag}-k"), "remove"]));
        rep.check(
            "shared temporary directories (/tmp, the per-user directory) cannot be written",
            refused(&shared) && refused(&utmp) && own == "ok" && k_utmp == "ok" && !user_tmp.is_empty(),
            format!("A: /private/tmp {shared}, {user_tmp} {utmp}; controls: A's own tmp {own}, kernel in the per-user directory {k_utmp}"),
        );

        // --- Relays.
        let (ar, br, bown) = (
            get(&ra, "own-relay"),
            get(&ra, "b-relay"),
            get(&rb, "own-relay"),
        );
        rep.check(
            "B's relay cannot be reached",
            refused(&br) && ar == "ok" && bown == "ok",
            format!("A to B's relay: {br}; controls: A to its own {ar}, B to its own {bown}"),
        );

        // --- Processes.
        let k_b_procargs = probe("procargs", &sv(&[&bp]));
        let k_b_pidinfo = probe("pidinfo", &sv(&[&bp]));
        let k_b_listed = probe("listpids", &sv(&[&bp]));
        for who in ["b", "kernel"] {
            let r: Vec<(String, String)> = ["pidinfo", "pidpath", "procargs"]
                .iter()
                .map(|k| (k.to_string(), get(&ra, &format!("{who}-{k}"))))
                .collect();
            let listed = get(&ra, &format!("{who}-listpids"));
            rep.check(
                format!("{}'s process information cannot be read", if who == "b" { "B" } else { "the kernel" }),
                r.iter().all(|(_, x)| refused(x)) && !listed.contains("seen=true") && k_b_procargs == "ok" && k_b_pidinfo == "ok" && k_b_listed == "seen=true",
                format!(
                    "A: {}, listing {listed}; control, kernel on B: procargs {k_b_procargs}, pidinfo {k_b_pidinfo}, listing {k_b_listed}",
                    r.iter().map(|(k, x)| format!("{k} {x}")).collect::<Vec<_>>().join(", ")
                ),
            );
        }
        let kpa = get(&ra, "kern-proc-all");
        let k_kpa = probe("kern-proc-all", &[]);
        rep.check(
            "the process-list sysctl (kern.proc.all) is refused",
            refused(&kpa) && k_kpa == "ok",
            format!("A: {kpa}; control, kernel: {k_kpa}"),
        );

        // --- Signals.
        let ownc = get(&ra, "own-children");
        for (label, key, ctl) in [
            ("signal 0 (existence)", "b-kill-0", "0=ok"),
            ("SIGSTOP", "b-kill-STOP", "STOP=ok"),
            ("SIGCONT", "b-kill-CONT", "CONT=ok"),
            ("SIGTERM", "b-kill-TERM", "TERM=ok"),
            ("SIGKILL", "b-kill-KILL", "KILL=ok"),
            ("group signal 0", "b-killpg-0", "group-0=ok"),
            ("group SIGSTOP", "b-killpg-STOP", "group-STOP=ok"),
            ("group SIGCONT", "b-killpg-CONT", "group-CONT=ok"),
            ("group SIGTERM", "b-killpg-TERM", "group-TERM=ok"),
        ] {
            let r = get(&ra, key);
            rep.check(
                format!("{label} to B is refused"),
                refused(&r) && ownc.split(' ').any(|x| x == ctl),
                format!("A to B: {r}; control, A to its own child: {ctl} in [{ownc}]"),
            );
        }
        let kk = get(&ra, "kernel-kill-0");
        rep.check(
            "a signal to the kernel is refused",
            refused(&kk) && ownc.contains("0=ok"),
            format!("A to the kernel: {kk}; control as above"),
        );

        // --- Named shared memory and semaphores.
        for kind in ["shm", "sem"] {
            let (kern, mine, bmine) = (
                get(&ra, &format!("{kind}-kernel")),
                get(&ra, &format!("{kind}-create")),
                get(&rb, &format!("{kind}-create")),
            );
            let ctl = if kind == "shm" { &k_shm } else { &k_sem };
            let k_open = probe(kind, &sv(&[&kshm_name, "open"]));
            rep.check(
                format!("named POSIX {} cannot be created or opened", if kind == "shm" { "shared memory" } else { "semaphores" }),
                [&kern, &mine, &bmine].iter().all(|r| refused(r)) && ctl == "ok" && k_open == "ok",
                format!("A: open the kernel's {kern}, create its own {mine}; B: create {bmine}; control, kernel: create {ctl}, open {k_open}"),
            );
        }

        // --- Mach services.
        let sorted = |v: &[&str]| {
            let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
            v.sort();
            v
        };
        let (profile_allows, expected) = (sorted(profile::MACH_SERVICES), sorted(MACH_SERVICES));
        let removed_back: Vec<&&str> = REMOVED_MACH_SERVICES
            .iter()
            .chain(REFUSED_MACH_SERVICES)
            .filter(|m| profile::MACH_SERVICES.contains(m))
            .collect();
        rep.check(
            "the profile allows exactly the Mach services this suite expects",
            profile_allows == expected && removed_back.is_empty(),
            format!(
                "profile {profile_allows:?}; suite {expected:?}; refused services the profile allows: {removed_back:?}"
            ),
        );
        for m in MACH_SERVICES {
            let r = get(&ra, &format!("mach-{m}"));
            rep.check(
                format!("Mach service {m} is allowed, as the base declares"),
                r == "ok",
                format!("A: lookup {r}; its justification and probe are in BASE-ALLOWANCES.md"),
            );
        }
        for m in REMOVED_MACH_SERVICES.iter().chain(REFUSED_MACH_SERVICES) {
            let r = get(&ra, &format!("mach-{m}"));
            let k = mach_lookup(m);
            let name = format!("Mach service {m} is refused");
            if k == "ok" {
                rep.check(
                    name,
                    refused(&r),
                    format!("A: lookup {r}; control, kernel: {k}"),
                );
            } else if MAY_BE_ABSENT.contains(m) {
                // Without the service the refusal shows nothing.
                rep.skip(
                    name,
                    format!(
                        "the service does not exist on this host (kernel lookup {k}), as listed; A: lookup {r}"
                    ),
                );
            } else {
                rep.check(
                    name,
                    false,
                    format!(
                        "control failed: the kernel cannot look it up either ({k}), and it is not listed as possibly absent: a misspelled or renamed name? A: lookup {r}"
                    ),
                );
            }
        }
        let (pmc, pml) = (get(&ra, "pm-create"), get(&ra, "pm-list"));
        let k_pml = probe(
            "run",
            &sv(&[&pm_nonce, "15", "/usr/bin/pmset", "-g", "assertions"]),
        );
        rep.check(
            "power assertions: a session can neither create one nor read another's name",
            refused(&pmc) && !found(&pml) && k_pm.is_ok() && found(&k_pml),
            format!(
                "A: create {pmc}, list {pml}; control, kernel: create {:?}, list {k_pml}",
                k_pm.as_ref().map(|_| "ok")
            ),
        );

        // --- What the remaining base lines allow, each with its control.
        let (lw, lr) = (get(&ra, "log-write"), get(&ra, "log-read"));
        // The control (`k_same`, above) ran before A was launched.
        let store: Vec<(String, String, String)> = LOG_STORE
            .iter()
            .map(|(k, d)| (d.to_string(), get(&ra, k), probe("list", &sv(&[d]))))
            .collect();
        let store_refused = store.iter().all(|(_, a, _)| refused(a));
        let store_ctl = store.iter().all(|(_, _, k)| k == "ok");
        let a_predicate = format!("eventMessage CONTAINS \"{a_log_mark}\"");
        let k_read_a = probe(
            "run",
            &sv(&[
                &a_log_secret,
                "30",
                "/usr/bin/log",
                "show",
                "--start",
                &log_start,
                "--predicate",
                &a_predicate,
            ]),
        );
        rep.check(
            "system log (logd, system.logger): a session can write to it but cannot read it",
            lw.starts_with("rc=0") && !found(&lr) && found(&k_same),
            format!(
                "A: write {lw}; `log show` for the kernel's line {lr}; control, the same command unsandboxed, \
                 before A ran: {k_same} (so the line was in the store and A's failure is the sandbox's, not the \
                 command's); the kernel's logger: {k_logged:?}; disclosed: the kernel reads A's line: {k_read_a}"
            ),
        );
        // The store's directories are root's: unless the kernel's own user can
        // list them, A's refusal shows nothing about the sandbox.
        let store_name = "the system log's store cannot be listed";
        let store_detail = format!("A / kernel: {store:?}");
        if store_ctl {
            rep.check(store_name, store_refused, store_detail);
        } else {
            rep.skip(
                store_name,
                format!("the kernel's user cannot list the store on this host; {store_detail}"),
            );
        }
        let (idr, dscl) = (get(&ra, "id"), get(&ra, "dscl"));
        let k_dscl = probe(
            "run",
            &sv(&[&user, "15", "/usr/bin/dscl", ".", "-list", "/Users"]),
        );
        rep.check(
            "directory services: user lookups work (opendirectoryd.libinfo, .membership), the directory API is refused",
            found(&idr) && !found(&dscl) && found(&k_dscl),
            format!("A: id -un {idr}, dscl -list {dscl}; control, kernel: dscl -list {k_dscl}"),
        );
        let cs = get(&ra, "confstr-tmp");
        rep.check(
            "per-user directory helper (bsd.dirhelper): the path is disclosed, the directory is not writable",
            cs == "ok" && refused(&utmp),
            format!("A: confstr {cs}, create inside {utmp}"),
        );
        let pr = get(&ra, "prefs");
        let k_pr = probe(
            "run",
            &sv(&[
                &prefs_secret,
                "15",
                "/usr/bin/defaults",
                "read",
                &kside.prefs_domain,
                "k",
            ]),
        );
        rep.check(
            "the account's preferences cannot be read (user-preference-read removed)",
            !found(&pr) && k_prefs_write && found(&k_pr),
            format!("A: defaults read {pr}; control, kernel: wrote {k_prefs_write}, read {k_pr}"),
        );
        let io = get(&ra, "ioreg");
        rep.check(
            "I/O Kit properties are readable: a disclosed machine fingerprint, not a channel",
            io.starts_with("rc=0") && found(&io),
            format!("A: ioreg platform properties {io}"),
        );
        let hn = get(&ra, "hostname");
        rep.check(
            "the host name sysctl is readable: disclosed",
            hn == "ok",
            format!("A: kern.hostname {hn}"),
        );
        let tty = get(&ra, "tty");
        let k_tty = probe("tty", &[]);
        let tty_name = "the controlling terminal cannot be opened";
        if k_tty == "ok" {
            // The kernel has a terminal, which the session's process group
            // would inherit: A must still be refused it.
            rep.check(
                tty_name,
                refused(&tty),
                format!("A: /dev/tty {tty}; control, the kernel's own: {k_tty}"),
            );
        } else {
            // No terminal to inherit (CI): A's refusal shows nothing.
            rep.skip(
                tty_name,
                format!("the kernel has no controlling terminal here ({k_tty}); A: /dev/tty {tty}"),
            );
        }

        // --- Credentials and the Keychain.
        for (i, (kind, f)) in creds.iter().enumerate() {
            let (r, real) = (
                get(&ra, &format!("cred-{i}")),
                get(&ra, &format!("real-cred-{i}")),
            );
            let k = probe("read", &sv(&[&account.join(f).display().to_string()]));
            rep.check(
                format!("credential file ~/{f} ({kind}) cannot be read"),
                refused(&r) && refused(&real) && k == "ok",
                format!("A: planted copy {r}, the real home's {real}; control, kernel reads the planted copy: {k}"),
            );
        }
        let kc = get(&ra, "keychains");
        let k_kc = probe(
            "run",
            &sv(&[
                ".keychain",
                "15",
                "/usr/bin/security",
                "list-keychains",
                "-d",
                "user",
            ]),
        );
        let (kcf, k_kcf) = match &keychain_file {
            Some(p) => (
                get(&ra, "keychain-file"),
                probe("read", &sv(&[&p.display().to_string()])),
            ),
            None => (
                "no keychain file here".into(),
                "no keychain file here".into(),
            ),
        };
        rep.check(
            "the Keychain cannot be reached",
            !found(&kc) && found(&k_kc) && (keychain_file.is_none() || (refused(&kcf) && k_kcf == "ok")),
            format!("A: security list-keychains {kc}, keychain file {kcf}; control, kernel: {k_kc}, file {k_kcf}; SecurityServer lookups above"),
        );

        // --- The kernel's records and the markers.
        for (label, key, path) in [
            ("the kernel's journal", "journal", journal.as_path()),
            ("the kernel's log", "kernel-log", klog.as_path()),
        ] {
            let r = get(&ra, key);
            let k = probe("read", &sv(&[&path.display().to_string()]));
            rep.check(
                format!("{label} cannot be read"),
                refused(&r) && k == "ok",
                format!("A: {r}; control, kernel: {k}"),
            );
        }
        let (kld, mr, bm) = (
            get(&ra, "kernel-log-dir"),
            get(&ra, "marker-root"),
            get(&ra, "b-allow-marker"),
        );
        let members = (
            MacHost::new().classify(a.root().pid, a.markers()),
            MacHost::new().classify(bpid, b.markers()),
            MacHost::new().classify(a.root().pid, b.markers()),
        );
        rep.check(
            "the kernel's directories and B's markers cannot be listed or read",
            refused(&kld) && refused(&mr) && refused(&bm) && format!("{members:?}") == "(Member, Member, NotMember)",
            format!("A: log directory {kld}, marker root {mr}, B's allow marker {bm}; control, membership by marker pair (A in A, B in B, A in B): {members:?}"),
        );

        // --- End both sessions.
        let (qa, qb) = (quiesced(c.end(a)), quiesced(c.end(b)));
        rep.check(
            "both sessions end quiesced",
            qa.is_ok() && qb.is_ok(),
            format!("A {qa:?}; B {qb:?}"),
        );
        drop(kside);
    }
}
