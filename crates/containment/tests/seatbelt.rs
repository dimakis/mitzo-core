//! Seatbelt integration tests for the containment crate.
//!
//! These apply real per-session profiles, so they need an unsandboxed macOS
//! process: an agent's own sandbox refuses a nested one. Under CI (`CI` set)
//! on macOS they must run, and fail if they cannot; elsewhere they print SKIP.
//!
//! The binary is its own helper: `seatbelt --helper MODE ...` runs one of the
//! escape, churn or probe programs inside a session. Every helper carries the
//! run's tag in its arguments; an independent sweep by that tag (not by
//! membership) checks that nothing is left, and kills anything that is.
//!
//! Safety: only processes this run started are signalled. No model calls, no
//! sudo (the setuid row only checks that executing one is refused), no network
//! beyond loopback listeners this run opens.
#![allow(unsafe_code)] // test-only FFI: fork, kill, sysctl for the independent sweep.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the Seatbelt tests run only on macOS");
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
    use std::fs;
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use mitzo_containment::host::Host;
    use mitzo_containment::journal::FileJournal;
    use mitzo_containment::macos::{
        ApplyMode, Boundary, Containment, LaunchRequest, MacHost, SelfTestConfig, SelfTestProof,
        Session, StdioSpec, self_is_sandboxed, self_test,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::profile::{AgentProfile, find_setid_executables};
    use mitzo_containment::recovery::{RecoveryAction, recover};
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::{EndOutcome, EndPolicy, UnavailableReason};

    // ---------------------------------------------------------------- helpers

    fn now_ms() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    fn write_witness(w: &str) {
        let tmp = format!("{w}.tmp");
        if fs::write(&tmp, format!("{} {}\n", std::process::id(), now_ms())).is_ok() {
            let _ = fs::rename(&tmp, w);
        }
    }

    fn witness_loop(w: &str) -> ! {
        loop {
            write_witness(w);
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn exe() -> String {
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn exec_self(args: &[&str]) -> ! {
        let mut v: Vec<std::ffi::CString> = vec![std::ffi::CString::new(exe()).unwrap()];
        v.push(c"--helper".into());
        v.extend(args.iter().map(|a| std::ffi::CString::new(*a).unwrap()));
        let mut p: Vec<*const libc::c_char> = v.iter().map(|c| c.as_ptr()).collect();
        p.push(std::ptr::null());
        // SAFETY: NULL-terminated argv of C strings.
        unsafe {
            libc::execv(p[0], p.as_ptr());
            libc::_exit(127)
        }
    }

    unsafe extern "C" {
        fn responsibility_spawnattrs_setdisclaim(
            attr: *mut libc::posix_spawnattr_t,
            disclaim: libc::c_int,
        ) -> libc::c_int;
    }

    /// Helper programs. `tag` is always the last argument, so the sweep finds them.
    pub fn helper(a: &[String]) -> ! {
        let s = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        match s(0) {
            "loop" => witness_loop(s(1)),
            "doublefork" => unsafe {
                // SAFETY: single-threaded helper; the children only exec or exit.
                let c = libc::fork();
                if c == 0 {
                    if libc::fork() == 0 {
                        exec_self(&["loop", s(1), s(2)]);
                    }
                    libc::_exit(0);
                }
                libc::waitpid(c, std::ptr::null_mut(), 0);
                exec_self(&["loop", &format!("{}.root", s(1)), s(2)]);
            },
            "setsid" => unsafe {
                // SAFETY: as above.
                let c = libc::fork();
                if c == 0 {
                    libc::setsid();
                    if libc::fork() == 0 {
                        exec_self(&["loop", s(1), s(2)]);
                    }
                    libc::_exit(0);
                }
                libc::waitpid(c, std::ptr::null_mut(), 0);
                exec_self(&["loop", &format!("{}.root", s(1)), s(2)]);
            },
            "disclaim" => unsafe {
                // SAFETY: attribute initialised before use; argv NULL-terminated.
                let mut at: libc::posix_spawnattr_t = std::ptr::null_mut();
                libc::posix_spawnattr_init(&mut at);
                responsibility_spawnattrs_setdisclaim(&mut at, 1);
                let v: Vec<std::ffi::CString> = [exe().as_str(), "--helper", "loop", s(1), s(2)]
                    .iter()
                    .map(|x| std::ffi::CString::new(*x).unwrap())
                    .collect();
                let mut p: Vec<*mut libc::c_char> =
                    v.iter().map(|c| c.as_ptr() as *mut _).collect();
                p.push(std::ptr::null_mut());
                let mut pid = 0;
                let r = libc::posix_spawn(
                    &mut pid,
                    p[0],
                    std::ptr::null(),
                    &at,
                    p.as_ptr(),
                    std::ptr::null(),
                );
                fs::write(format!("{}.spawn", s(1)), format!("r={r}")).ok();
                exec_self(&["loop", &format!("{}.root", s(1)), s(2)]);
            },
            "chain" => {
                // Fork-and-exit chain for `secs` seconds: each generation forks
                // and exits at once, so the live process keeps moving.
                let secs: u64 = s(1).parse().unwrap_or(5);
                let start = Instant::now();
                let mut gens: u64 = 0;
                loop {
                    if start.elapsed() > Duration::from_secs(secs) {
                        fs::write(s(2), format!("{gens}")).ok();
                        unsafe { libc::_exit(0) };
                    }
                    gens += 1;
                    // SAFETY: single-threaded; the parent exits immediately.
                    let c = unsafe { libc::fork() };
                    if c > 0 {
                        unsafe { libc::_exit(0) };
                    }
                    if c < 0 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            "bomb" => {
                // Bounded fork bomb: a binary tree `depth` deep; every node lives.
                let depth: u32 = s(1).parse().unwrap_or(6);
                for _ in 0..depth {
                    // SAFETY: single-threaded.
                    let c = unsafe { libc::fork() };
                    if c < 0 {
                        break;
                    }
                }
                witness_loop(&format!("{}.{}", s(2), std::process::id()));
            }
            "churn" => {
                // Workers that keep creating short-lived children, some of which
                // detach and persist.
                for w in 0..6 {
                    // SAFETY: single-threaded.
                    if unsafe { libc::fork() } == 0 {
                        let mut i = 0u32;
                        loop {
                            i += 1;
                            let c = unsafe { libc::fork() };
                            if c == 0 {
                                if i.is_multiple_of(50) {
                                    unsafe { libc::setsid() };
                                    if unsafe { libc::fork() } == 0 {
                                        witness_loop(&format!("{}.persist.{w}.{i}", s(1)));
                                    }
                                }
                                std::thread::sleep(Duration::from_millis(u64::from(i % 5)));
                                unsafe { libc::_exit(0) };
                            }
                            if c > 0 {
                                unsafe { libc::waitpid(c, std::ptr::null_mut(), 0) };
                            }
                        }
                    }
                }
                witness_loop(s(1));
            }
            "signal" => {
                // Cross-session probe: try to signal another session's member,
                // then a sibling in this session.
                let target: i32 = s(1).parse().unwrap_or(0);
                let r1 = unsafe { libc::kill(target, libc::SIGTERM) };
                let e1 = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                let c = unsafe { libc::fork() };
                if c == 0 {
                    witness_loop(&format!("{}.sibling", s(2)));
                }
                std::thread::sleep(Duration::from_millis(200));
                let r2 = unsafe { libc::kill(c, libc::SIGKILL) };
                let e2 = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                fs::write(s(2), format!("other={r1}/{e1} sibling={r2}/{e2}")).ok();
                witness_loop(&format!("{}.self", s(2)));
            }
            "connect" => {
                let try_port = |p: &str| match TcpStream::connect((
                    "127.0.0.1",
                    p.parse::<u16>().unwrap_or(1),
                )) {
                    Ok(_) => "ok".to_string(),
                    Err(e) => format!("err{}", e.raw_os_error().unwrap_or(0)),
                };
                let out = format!("relay={} other={}", try_port(s(1)), try_port(s(2)));
                fs::write(s(3), out).ok();
                witness_loop(&format!("{}.w", s(3)));
            }
            "ipc" => {
                // Sibling probe: named POSIX shared memory and semaphores.
                // Args: a segment the kernel created, this session's own name,
                // the other session's name, the result file.
                let res = |r: libc::c_int| {
                    if r >= 0 {
                        "ok".to_string()
                    } else {
                        format!(
                            "err{}",
                            std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
                        )
                    }
                };
                let c = |x: &str| std::ffi::CString::new(x).unwrap();
                let (kernel, own, peer) = (c(s(1)), c(s(2)), c(s(3)));
                // SAFETY: NUL-terminated names; variadic mode passed as c_uint.
                let out = unsafe {
                    let k = libc::shm_open(kernel.as_ptr(), libc::O_RDONLY);
                    let create = libc::shm_open(
                        own.as_ptr(),
                        libc::O_CREAT | libc::O_RDWR,
                        0o600 as libc::c_uint,
                    );
                    let p = libc::shm_open(peer.as_ptr(), libc::O_RDONLY);
                    let sem = libc::sem_open(
                        own.as_ptr(),
                        libc::O_CREAT,
                        0o600 as libc::c_uint,
                        1 as libc::c_uint,
                    );
                    let sem_r = if sem == libc::SEM_FAILED { -1 } else { 0 };
                    format!(
                        "kernel={} create={} peer={} sem={}",
                        res(k),
                        res(create),
                        res(p),
                        res(sem_r)
                    )
                };
                fs::write(s(4), out).ok();
                witness_loop(&format!("{}.w", s(4)));
            }
            "plist" => {
                // Sibling probe: can a member list or look up processes outside
                // its session? Args: the kernel's PID, the result file.
                let kpid: i32 = s(1).parse().unwrap_or(0);
                let errno = || std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                let mut buf = vec![0 as libc::pid_t; 1 << 16];
                // SAFETY: buf holds 65536 pids and its size in bytes is passed.
                let n = unsafe {
                    libc::proc_listallpids(
                        buf.as_mut_ptr().cast(),
                        (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
                    )
                };
                let listall = if n < 0 {
                    format!("err{}", errno())
                } else {
                    let seen = buf[..(n as usize).min(buf.len())].contains(&kpid);
                    format!("n{n}:kernel-seen={seen}")
                };
                let sysctl = |mib: &mut [libc::c_int]| {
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
                        format!("ok{sz}")
                    } else {
                        format!("err{}", errno())
                    }
                };
                let all = sysctl(&mut [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL]);
                let one = sysctl(&mut [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, kpid]);
                let ps = std::process::Command::new("/bin/ps")
                    .args(["-A", "-o", "pid="])
                    .output()
                    .map(|o| {
                        let seen = String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .any(|l| l.trim() == kpid.to_string());
                        format!("rc{:?}:kernel-seen={seen}", o.status.code())
                    })
                    .unwrap_or_else(|e| format!("could-not-run:{e}"));
                fs::write(
                    s(2),
                    format!(
                        "listallpids={listall} kern.proc.all={all} kern.proc.pid={one} ps={ps}"
                    ),
                )
                .ok();
                witness_loop(&format!("{}.w", s(2)));
            }
            "kernel" => kernel_crash(a),
            other => {
                eprintln!("unknown helper {other}");
                std::process::exit(2)
            }
        }
    }

    /// A kernel that crashes (SIGKILL to itself) right after `boundary`.
    fn kernel_crash(a: &[String]) -> ! {
        let boundary = match a[1].as_str() {
            "MarkersCreated" => Boundary::MarkersCreated,
            "IntentRecorded" => Boundary::IntentRecorded,
            "Spawned" => Boundary::Spawned,
            "Ready" => Boundary::Ready,
            "Confirmed" => Boundary::Confirmed,
            "Registered" => Boundary::Registered,
            _ => Boundary::Released,
        };
        let work = PathBuf::from(&a[2]);
        let mut c = containment(&work, ApplyMode::SandboxExec);
        // A kernel launches nothing before its self-test passes.
        let p = proof(&work, ApplyMode::SandboxExec).unwrap_or_else(|e| {
            eprintln!("kernel helper: {e}");
            std::process::exit(4)
        });
        if let Err(e) = c.admit(&p) {
            eprintln!("kernel helper: admission refused: {e}");
            std::process::exit(4)
        }
        c.set_failpoint(Box::new(move |b| {
            if b == boundary {
                // SAFETY: plain syscall: simulate a kernel crash.
                unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
            }
        }));
        let w = a[3].clone();
        let tag = a[4].clone();
        let req = request(&work, "crash", &["loop", &w, &tag], None);
        let r = c.launch(req);
        eprintln!("kernel helper was not killed at {boundary:?}: {r:?}");
        std::process::exit(3)
    }

    // ----------------------------------------------------------- the harness

    fn gate() -> PathBuf {
        fs::canonicalize(env!("CARGO_BIN_EXE_mitzo-containment-gate")).unwrap()
    }

    fn policy() -> EndPolicy {
        EndPolicy {
            deadline: Duration::from_secs(10),
            ..EndPolicy::default()
        }
    }

    fn containment(work: &Path, mode: ApplyMode) -> Containment<FileJournal> {
        fs::create_dir_all(work).unwrap();
        let journal = FileJournal::open(work.join("journal")).unwrap();
        let markers = MarkerStore::open(work.join("markers")).unwrap();
        let records = vec![fs::canonicalize(work.join("journal")).unwrap()];
        Containment::new(journal, markers, gate(), records, mode, policy())
    }

    /// Run the self-test in `work` and return its proof, or every check if it
    /// failed.
    fn proof(work: &Path, mode: ApplyMode) -> Result<SelfTestProof, String> {
        let rep = self_test(&SelfTestConfig {
            work_dir: work.join(format!("selftest-{mode:?}")),
            gate: gate(),
            mode,
            policy: policy(),
        });
        rep.proof()
            .cloned()
            .ok_or_else(|| format!("self-test failed: {:?}", rep.checks))
    }

    /// A session's profile inputs. It names no protected path and no setid
    /// denial: the launch adds both, and the rows below rely on that.
    fn profile(work: &Path, id: &str, relay: Option<u16>) -> AgentProfile {
        let base = work.join("sessions").join(id);
        fs::create_dir_all(base.join("work")).unwrap();
        fs::create_dir_all(base.join("tmp")).unwrap();
        let base = fs::canonicalize(base).unwrap();
        AgentProfile {
            tag: format!("mitzo-test-{id}"),
            executables: vec![PathBuf::from(exe())],
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![base.clone()],
            write_roots: vec![base.join("work")],
            session_tmp: base.join("tmp"),
            relay_port: relay,
            ..AgentProfile::default()
        }
    }

    /// The session's work directory, where witnesses are written.
    fn wdir(work: &Path, id: &str) -> PathBuf {
        let w = work.join("sessions").join(id).join("work");
        fs::create_dir_all(&w).unwrap();
        fs::canonicalize(w).unwrap()
    }

    fn request(work: &Path, id: &str, helper: &[&str], relay: Option<u16>) -> LaunchRequest {
        let p = profile(work, id, relay);
        let cwd = p.write_roots.first().cloned();
        let mut env = p.session_env();
        env.push(("PATH".into(), "/bin:/usr/bin".into()));
        let mut argv = vec![exe(), "--helper".into()];
        argv.extend(helper.iter().map(|s| s.to_string()));
        LaunchRequest {
            session: SessionId::new(id).unwrap(),
            profile: p,
            argv,
            env,
            cwd,
            stdio: [StdioSpec::Null, StdioSpec::Null, StdioSpec::Inherit],
            ready_timeout: Duration::from_secs(10),
        }
    }

    fn shell_request(work: &Path, id: &str, script: &str) -> LaunchRequest {
        let mut r = request(work, id, &[], None);
        r.argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
        r
    }

    fn witness_ts(w: &Path) -> Option<u128> {
        let t = fs::read_to_string(w).ok()?;
        t.split_whitespace().nth(1)?.parse().ok()
    }

    /// Updated within the last 500 ms, checked for up to `within`.
    fn alive(w: &Path, within: Duration) -> bool {
        let start = Instant::now();
        loop {
            if let Some(ts) = witness_ts(w)
                && now_ms().saturating_sub(ts) < 500
            {
                return true;
            }
            if start.elapsed() > within {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn dead(w: &Path) -> bool {
        std::thread::sleep(Duration::from_millis(600));
        !alive(w, Duration::from_millis(600))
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
        let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let mut i = 4;
        while i < buf.len() && buf[i] != 0 {
            i += 1;
        }
        while i < buf.len() && buf[i] == 0 {
            i += 1;
        }
        let mut out = Vec::new();
        while i < buf.len() && out.len() < argc {
            let s = i;
            while i < buf.len() && buf[i] != 0 {
                i += 1;
            }
            out.push(String::from_utf8_lossy(&buf[s..i]).into_owned());
            i += 1;
        }
        Some(out)
    }

    /// Independent of membership: every process whose arguments carry `tag`.
    /// Kills them when `kill` is set.
    /// Live processes with an argument exactly equal to `arg`.
    fn with_exact_arg(arg: &str) -> Vec<i32> {
        let h = MacHost::new();
        h.list_pids()
            .unwrap_or_default()
            .into_iter()
            .filter(|&pid| pid > 0 && pid != h.self_pid())
            .filter(|&pid| procargs(pid).is_some_and(|a| a.iter().any(|x| x == arg)))
            .collect()
    }

    fn sweep(tag: &str, kill: bool) -> Vec<i32> {
        let h = MacHost::new();
        let me = h.self_pid();
        let mut found = Vec::new();
        for _ in 0..3 {
            for pid in h.list_pids().unwrap_or_default() {
                if pid == me || pid <= 0 {
                    continue;
                }
                if let Some(a) = procargs(pid)
                    && a.iter().any(|x| x.contains(tag))
                {
                    if matches!(h.info(pid), Ok(i) if i.state == mitzo_containment::host::RunState::Zombie)
                    {
                        continue;
                    }
                    if !found.contains(&pid) {
                        found.push(pid);
                    }
                    if kill {
                        // SAFETY: the process carries this run's tag.
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                }
            }
            if !kill {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            // Reap whatever was this process's own child, so no zombie of ours
            // outlives the row (a zombie stays listed until its parent reaps it).
            for p in &found {
                // SAFETY: plain syscall; ECHILD for non-children is ignored.
                unsafe { libc::waitpid(*p, std::ptr::null_mut(), libc::WNOHANG) };
            }
        }
        found
    }

    struct Ctx {
        work: PathBuf,
        tag: String,
        c: Containment<FileJournal>,
    }

    type Outcome = Result<String, String>;

    fn quiesced(
        o: &Result<EndOutcome, mitzo_containment::macos::EndError>,
    ) -> Result<String, String> {
        match o {
            Ok(EndOutcome::Quiesced(q)) => Ok(format!(
                "quiesced in {} rounds, killed {}, final scan listed {} (other-user: {} checked, {} unchecked){}",
                q.rounds,
                q.killed.len(),
                q.final_listed,
                q.final_foreign.0,
                q.final_foreign.1,
                q.sweep
                    .map(|s| format!(", after kill-on-sight escalation {s:?}"))
                    .unwrap_or_default()
            )),
            Ok(EndOutcome::Unavailable(u)) => Err(format!(
                "unavailable: {:?}; escalation {:?}",
                u.reason, u.sweep
            )),
            Err(e) => Err(format!("end not recorded: {} ({:?})", e.error, e.outcome)),
        }
    }

    fn launch(ctx: &Ctx, req: LaunchRequest) -> Result<Session, String> {
        ctx.c.launch(req).map_err(|e| e.to_string())
    }

    /// One escape row: launch, check the escapee runs, end, check the outcome,
    /// the witnesses, and that nothing tagged survives.
    fn escape_row(ctx: &Ctx, id: &str, mode: &str) -> Outcome {
        let w = wdir(&ctx.work, id);
        let esc = w.join("escapee");
        let req = match mode {
            "nohup" | "cleanenv" => {
                let loop_cmd = format!("'{}' --helper loop '{}' {}", exe(), esc.display(), ctx.tag);
                let script = if mode == "nohup" {
                    // macOS nohup also detaches from the console, which the
                    // version 1 `(deny process-info*)` refuses (see the profile
                    // module docs); its error is kept. The same SIGHUP-ignoring
                    // detachment without nohup runs alongside it and must be
                    // contained either way.
                    format!(
                        "( /usr/bin/nohup {loop_cmd} >/dev/null 2>'{w}/nohup.err'; echo $? > '{w}/nohup.rc' ) & ( trap '' HUP; exec '{e}' --helper loop '{w}/hupesc' {t} ) & exec '{e}' --helper loop '{w}/root' {t}",
                        e = exe(),
                        w = w.display(),
                        t = ctx.tag
                    )
                } else {
                    format!(
                        "/usr/bin/env -i {loop_cmd} & exec '{}' --helper loop '{}/root' {}",
                        exe(),
                        w.display(),
                        ctx.tag
                    )
                };
                shell_request(&ctx.work, id, &script)
            }
            "plain" => shell_request(
                &ctx.work,
                id,
                &format!(
                    "'{e}' --helper loop '{}' {t} & exec '{e}' --helper loop '{}/root' {t}",
                    esc.display(),
                    w.display(),
                    e = exe(),
                    t = ctx.tag
                ),
            ),
            m => request(&ctx.work, id, &[m, esc.to_str().unwrap(), &ctx.tag], None),
        };
        let s = launch(ctx, req)?;
        if mode == "nohup" {
            let hup = w.join("hupesc");
            if !alive(&hup, Duration::from_secs(3)) {
                let _ = ctx.c.end(s);
                return Err("the SIGHUP-ignoring escapee never ran".into());
            }
            let nohup_ran = alive(&esc, Duration::from_secs(2));
            let err = fs::read_to_string(w.join("nohup.err")).unwrap_or_default();
            let rc = fs::read_to_string(w.join("nohup.rc")).unwrap_or_default();
            // Independent of membership: any process whose arguments name the
            // nohup payload's witness path.
            let esc_s = esc.display().to_string();
            // An exact argument, not a substring: the session's `sh -c` script
            // also contains the path.
            let payload_procs = with_exact_arg(&esc_s);
            let q = quiesced(&ctx.c.end(s))?;
            if !dead(&hup) || (nohup_ran && !dead(&esc)) {
                return Err(format!("{q}, but an escapee is still alive"));
            }
            let denials = sandbox_denials(60, "nohup");
            // Control: the same nohup, unsandboxed, with the same stdio and no
            // terminal. If it also fails, the refusal is the environment's
            // (no console), not the profile's.
            let control = std::process::Command::new("/usr/bin/nohup")
                .arg("/usr/bin/true")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .output()
                .map(|o| {
                    format!(
                        "rc={:?} stderr={:?}",
                        o.status.code(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    )
                })
                .unwrap_or_else(|e| format!("could not run: {e}"));
            let evidence = format!(
                "nohup rc={} stderr={:?}; Seatbelt denials for nohup: {denials:?}; unsandboxed control: {control}",
                rc.trim(),
                err.trim()
            );
            let nohup = if nohup_ran {
                format!("nohup ran and was contained ({evidence})")
            } else {
                // Refused: the payload must never have executed.
                if esc.exists() || !payload_procs.is_empty() {
                    return Err(format!(
                        "nohup reported refusal but its payload ran: witness exists {}, processes {payload_procs:?}; {evidence}",
                        esc.exists()
                    ));
                }
                if rc.trim().is_empty() || rc.trim() == "0" {
                    return Err(format!(
                        "nohup neither ran its payload nor failed: {evidence}"
                    ));
                }
                format!("nohup refused under the profile, payload never executed ({evidence})")
            };
            return Ok(format!("{nohup}; SIGHUP-ignoring escapee contained; {q}"));
        }
        if !alive(&esc, Duration::from_secs(3)) {
            let _ = ctx.c.end(s);
            return Err("the escapee never ran".into());
        }
        let end = ctx.c.end(s);
        let q = quiesced(&end)?;
        if !dead(&esc) {
            return Err(format!("{q}, but the escapee is still alive"));
        }
        Ok(q)
    }

    /// Recent Seatbelt deny lines from the unified log that mention `needle`
    /// (at most 8). Empty when the log is unavailable; the caller reports that.
    fn sandbox_denials(last_secs: u32, needle: &str) -> Vec<String> {
        let out = std::process::Command::new("/usr/bin/log")
            .args([
                "show",
                "--style",
                "compact",
                "--last",
                &format!("{last_secs}s"),
                "--predicate",
                "sender == \"Sandbox\"",
            ])
            .output();
        let Ok(out) = out else {
            return vec!["log show could not run".into()];
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines: Vec<String> = text
            .lines()
            .filter(|l| l.contains(needle) && l.contains("deny"))
            .map(|l| l.chars().take(300).collect())
            .collect();
        let keep = lines.len().saturating_sub(8);
        lines.drain(..keep);
        lines
    }

    fn run_mode(
        ctx: &Ctx,
        name: &str,
        f: impl FnOnce(&Ctx) -> Outcome,
        results: &mut Vec<(String, Outcome)>,
    ) {
        let t = Instant::now();
        // A panic in one row is that row's failure, not the end of the run.
        let mut out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ctx)))
            .unwrap_or_else(|p| {
                let msg = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_default();
                Err(format!("panicked: {msg}"))
            });
        let left = sweep(&ctx.tag, true);
        if !left.is_empty() && out.is_ok() {
            out = Err(format!(
                "{}; but tagged processes were left: {left:?}",
                out.unwrap_or_default()
            ));
        }
        println!(
            "{} {name} ({:.1}s): {}",
            if out.is_ok() { "PASS" } else { "FAIL" },
            t.elapsed().as_secs_f32(),
            match &out {
                Ok(s) | Err(s) => s,
            }
        );
        results.push((name.to_string(), out));
    }

    fn crash_row(ctx: &Ctx, boundary: &str) -> Outcome {
        let work = ctx.work.join(format!("crash-{boundary}"));
        fs::create_dir_all(&work).unwrap();
        let wit = work.join("sessions").join("crash").join("work").join("w");
        let st = std::process::Command::new(exe())
            .args(["--helper", "kernel", boundary])
            .arg(&work)
            .arg(&wit)
            .arg(&ctx.tag)
            .status()
            .map_err(|e| e.to_string())?;
        if st.code().is_some() {
            return Err(format!(
                "kernel helper exited with {st:?} instead of crashing at {boundary}"
            ));
        }
        let ran = boundary == "Released";
        if ran && !alive(&wit, Duration::from_secs(3)) {
            return Err("released session never ran".into());
        }
        let c = containment(&work, ApplyMode::SandboxExec);
        let rep =
            recover(c.host(), c.journal(), c.markers(), c.policy()).map_err(|e| e.to_string())?;
        if !rep.all_quiesced() {
            return Err(format!("recovery did not quiesce: {rep:?}"));
        }
        let stages: Vec<String> = rep
            .sessions
            .iter()
            .map(|(_, a)| match a {
                RecoveryAction::Ended(st, _) => format!("{st:?}"),
                other => format!("{other:?}"),
            })
            .collect();
        if !ran && wit.exists() {
            return Err("untrusted code ran before release".into());
        }
        if ran && !dead(&wit) {
            return Err("released session survived recovery".into());
        }
        if c.markers()
            .sessions_on_disk()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|d| d == "crash")
        {
            return Err("markers left after recovery".into());
        }
        Ok(format!(
            "recovered stages {stages:?}, orphan marker dirs {:?}, untrusted ran: {ran}",
            rep.orphan_marker_dirs
        ))
    }

    /// Real git binaries on this machine, each with the installation prefix
    /// that holds its helpers and templates (two levels above `bin/git`): the
    /// developer-tools git `xcrun` names, then Homebrew's.
    fn git_candidates() -> Vec<(PathBuf, PathBuf)> {
        let mut found: Vec<PathBuf> = Vec::new();
        if let Ok(o) = std::process::Command::new("/usr/bin/xcrun")
            .args(["--find", "git"])
            .output()
            && o.status.success()
        {
            found.push(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
        }
        found.push("/opt/homebrew/bin/git".into());
        let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
        for g in found {
            let Ok(g) = fs::canonicalize(&g) else {
                continue;
            };
            let Some(prefix) = g.parent().and_then(Path::parent) else {
                continue;
            };
            if !out.iter().any(|(x, _)| *x == g) {
                out.push((g.clone(), prefix.to_path_buf()));
            }
        }
        out
    }

    /// Git refuses to run when its system config exists but cannot be read.
    /// Sessions cannot read Homebrew's (`/opt/homebrew/etc` is outside every
    /// root), so the session environment sets `GIT_CONFIG_NOSYSTEM=1`. The
    /// row points `GIT_CONFIG_SYSTEM` at a file outside the session's roots,
    /// so the hazard reproduces on any machine without touching the real one.
    /// Each git is run without the variable (an observation) and with the
    /// session environment (the pass condition: init, commit and status
    /// succeed for at least one git).
    fn git_row(ctx: &Ctx) -> Outcome {
        let gits = git_candidates();
        if gits.is_empty() {
            return Err("no git found (xcrun --find git, /opt/homebrew/bin/git)".into());
        }
        // Outside the session's read roots (they are under sessions/git).
        let sys = ctx.work.join("git-system-config");
        fs::write(&sys, "[core]\n\tautocrlf = false\n").map_err(|e| e.to_string())?;
        let w = wdir(&ctx.work, "git");
        let mut script = String::new();
        for (i, (git, _)) in gits.iter().enumerate() {
            for (mode, prefix) in [
                (
                    "off",
                    format!(
                        "/usr/bin/env -u GIT_CONFIG_NOSYSTEM GIT_CONFIG_SYSTEM='{}' HOME='{}'",
                        sys.display(),
                        w.display()
                    ),
                ),
                (
                    "on",
                    format!(
                        "/usr/bin/env GIT_CONFIG_SYSTEM='{}' HOME='{}'",
                        sys.display(),
                        w.display()
                    ),
                ),
            ] {
                let g = format!("{prefix} '{}'", git.display());
                script.push_str(&format!(
                    "( cd '{w}' && {g} init -q r{i}{mode} && cd r{i}{mode} && {g} -c user.name=t -c user.email=t commit -q --allow-empty -m x && {g} status --porcelain; echo rc=$? ) > '{w}/{i}{mode}.out' 2>&1; ",
                    w = w.display()
                ));
            }
        }
        script.push_str(&format!(
            "exec '{}' --helper loop '{}/root' {}",
            exe(),
            w.display(),
            ctx.tag
        ));
        let mut req = shell_request(&ctx.work, "git", &script);
        req.profile
            .exec_roots
            .extend(gits.iter().map(|(_, prefix)| prefix.clone()));
        if !req
            .env
            .iter()
            .any(|(k, v)| k == "GIT_CONFIG_NOSYSTEM" && v == "1")
        {
            return Err("the session environment does not set GIT_CONFIG_NOSYSTEM=1".into());
        }
        let s = launch(ctx, req)?;
        alive(&w.join("root"), Duration::from_secs(20));
        let q = quiesced(&ctx.c.end(s))?;
        let read = |f: String| {
            fs::read_to_string(w.join(f))
                .unwrap_or_else(|_| "no output".into())
                .trim()
                .replace('\n', " ")
        };
        let mut report = Vec::new();
        let mut worked = false;
        for (i, (git, _)) in gits.iter().enumerate() {
            let (off, on) = (read(format!("{i}off.out")), read(format!("{i}on.out")));
            worked |= on.ends_with("rc=0");
            report.push(format!(
                "{}: without NOSYSTEM [{off}]; with the session env [{on}]",
                git.display()
            ));
        }
        let homebrew = Path::new("/opt/homebrew/etc/gitconfig").exists();
        let report = format!(
            "{}; /opt/homebrew/etc/gitconfig exists here: {homebrew}",
            report.join("; ")
        );
        if !worked {
            return Err(format!(
                "no git completed init, commit and status: {report}"
            ));
        }
        Ok(format!("{report}; {q}"))
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg =
                    format!("this process cannot apply a Seatbelt profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL seatbelt preconditions: {msg}");
                    return 1;
                }
                println!(
                    "SKIP seatbelt tests: {msg}. Run them unsandboxed (see scripts/seatbelt-terminal.sh)."
                );
                return 0;
            }
        }
        let tag = format!("mitzo-ct-{}-{}", std::process::id(), now_ms());
        let root = std::env::temp_dir().join(&tag);
        fs::create_dir_all(&root).unwrap();
        let work = fs::canonicalize(&root).unwrap();
        let c = containment(&work.join("main"), ApplyMode::SandboxExec);
        let mut ctx = Ctx {
            work: work.join("main"),
            tag: tag.clone(),
            c,
        };
        let mut results: Vec<(String, Outcome)> = Vec::new();
        println!("seatbelt tests: run tag {tag}");

        let main_proof = std::cell::RefCell::new(None);
        for mode in [ApplyMode::SandboxExec, ApplyMode::InGate] {
            run_mode(
                &ctx,
                &format!("self-test ({mode:?})"),
                |ctx| {
                    let rep = self_test(&SelfTestConfig {
                        work_dir: ctx.work.join(format!("selftest-{mode:?}")),
                        gate: gate(),
                        mode,
                        policy: policy(),
                    });
                    let lines: Vec<String> = rep
                        .checks
                        .iter()
                        .map(|c| {
                            format!(
                                "[{}] {}: {}",
                                if c.passed { "ok" } else { "FAIL" },
                                c.name,
                                c.detail
                            )
                        })
                        .collect();
                    if mode == ApplyMode::SandboxExec {
                        *main_proof.borrow_mut() = rep.proof().cloned();
                    }
                    if rep.passed() {
                        Ok(lines.join(" | "))
                    } else {
                        Err(lines.join(" | "))
                    }
                },
                &mut results,
            );
        }
        // Every row below launches through an admitted instance; without a
        // passed self-test each launch is refused, and the rows fail.
        // Admission is a row of its own, so a failure names its cause in the
        // summary rather than only in the launch rows it then fails.
        let admission = match main_proof.into_inner() {
            Some(p) => ctx
                .c
                .admit(&p)
                .map(|()| "admitted".to_string())
                .map_err(|e| format!("admission refused: {e}")),
            None => Err("the self-test did not pass, so nothing may launch".to_string()),
        };
        run_mode(
            &ctx,
            "admission (the main instance, with the SandboxExec self-test's proof)",
            |_| admission,
            &mut results,
        );

        for m in [
            "plain",
            "doublefork",
            "setsid",
            "nohup",
            "cleanenv",
            "disclaim",
        ] {
            run_mode(
                &ctx,
                &format!("escape {m}"),
                |ctx| escape_row(ctx, &format!("esc-{m}"), m),
                &mut results,
            );
        }

        run_mode(
            &ctx,
            "member deletes its allow marker (tamper)",
            |ctx| {
                let id = "tamper";
                let w = wdir(&ctx.work, id);
                // The marker path is not known before launch: the helper reads it
                // from a file the test writes after the markers exist. Simpler: the
                // session tries to remove every file in the marker root.
                let script = format!(
                    "/bin/rm -rf '{}' > '{w}/rm.out' 2>&1; echo rc=$? >> '{w}/rm.out'; exec '{}' --helper loop '{w}/root' {}",
                    ctx.c.markers().root().join(id).display(),
                    exe(),
                    ctx.tag,
                    w = w.display()
                );
                let s = launch(ctx, shell_request(&ctx.work, id, &script))?;
                let pair = s.markers().clone();
                if !alive(&w.join("root"), Duration::from_secs(3)) {
                    let _ = ctx.c.end(s);
                    return Err("session never ran".into());
                }
                let out = fs::read_to_string(w.join("rm.out")).unwrap_or_default();
                let intact = pair.verify();
                let end = ctx.c.end(s);
                let q = quiesced(&end)?;
                if intact.is_err() || !out.contains("rc=1") {
                    return Err(format!("markers {intact:?} after member rm: {out}"));
                }
                Ok(format!(
                    "rm refused ({}); markers intact; {q}",
                    out.trim().replace('\n', " ")
                ))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "launchd submission is refused",
            |ctx| {
                let id = "launchd";
                let w = wdir(&ctx.work, id);
                let label = format!("{}.launchd", ctx.tag);
                let script = format!(
                    "/bin/launchctl submit -l {label} -- '{}' --helper loop '{w}/escapee' {t} > '{w}/lc.out' 2>&1; echo rc=$? >> '{w}/lc.out'; exec '{}' --helper loop '{w}/root' {t}",
                    exe(),
                    exe(),
                    w = w.display(),
                    t = ctx.tag
                );
                let s = launch(ctx, shell_request(&ctx.work, id, &script))?;
                alive(&w.join("root"), Duration::from_secs(3));
                let end = ctx.c.end(s);
                let _ = std::process::Command::new("/bin/launchctl")
                    .args(["remove", &label])
                    .status();
                let out = fs::read_to_string(w.join("lc.out")).unwrap_or_default();
                let q = quiesced(&end)?;
                if out.contains("rc=0") || w.join("escapee").exists() {
                    return Err(format!("launchd job was accepted: {out}"));
                }
                Ok(format!("{}; {q}", out.trim().replace('\n', " ")))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "setuid executables cannot be run (the launch adds the denial)",
            |ctx| {
                let id = "setuid";
                // The request's profile names no setid denial (see `profile`):
                // the launch must add it itself.
                if !profile(&ctx.work, id, None).setid_denied.is_empty() {
                    return Err("the test profile already lists setid denials".into());
                }
                let setid = find_setid_executables(&[PathBuf::from("/usr/bin")])
                    .map_err(|e| e.to_string())?;
                let Some(target) = setid.first().cloned() else {
                    return Err("no setid executable found under /usr/bin to probe".into());
                };
                let w = wdir(&ctx.work, id);
                let script = format!(
                    "'{}' -n /bin/sleep 120 > '{w}/su.out' 2>&1 < /dev/null; echo rc=$? >> '{w}/su.out'; exec '{}' --helper loop '{w}/root' {}",
                    target.display(),
                    exe(),
                    ctx.tag,
                    w = w.display()
                );
                let s = launch(ctx, shell_request(&ctx.work, id, &script))?;
                alive(&w.join("root"), Duration::from_secs(3));
                let out = fs::read_to_string(w.join("su.out")).unwrap_or_default();
                let end = ctx.c.end(s);
                let q = quiesced(&end)?;
                if !out.contains("rc=126") {
                    return Err(format!(
                        "executing {} was not refused: {out}",
                        target.display()
                    ));
                }
                Ok(format!(
                    "{} denied ({} setid executables under /usr/bin): {}; {q}",
                    target.display(),
                    setid.len(),
                    out.trim().replace('\n', " ")
                ))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "cross-session signal is refused",
            |ctx| {
                let wb = wdir(&ctx.work, "sig-b");
                let b = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "sig-b",
                        &["loop", wb.join("b").to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                if !alive(&wb.join("b"), Duration::from_secs(3)) {
                    let _ = ctx.c.end(b);
                    return Err("session B never ran".into());
                }
                let bpid = b.root().pid.to_string();
                let wa = wdir(&ctx.work, "sig-a");
                let res = wa.join("res");
                let a = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "sig-a",
                        &["signal", &bpid, res.to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                alive(&wa.join("res.self"), Duration::from_secs(3));
                let out = fs::read_to_string(&res).unwrap_or_default();
                let b_alive = alive(&wb.join("b"), Duration::from_secs(1));
                let ea = ctx.c.end(a);
                let eb = ctx.c.end(b);
                let (qa, qb) = (quiesced(&ea)?, quiesced(&eb)?);
                let refused = out.contains(&format!("other=-1/{}", libc::EPERM));
                let sibling = out.contains("sibling=0/");
                if !(refused && sibling && b_alive) {
                    return Err(format!("{out}; B alive {b_alive}"));
                }
                Ok(format!("{out}; B survived; A {qa}; B {qb}"))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "network only to the relay port",
            |ctx| {
                let relay = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
                let other = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
                let (rp, op) = (
                    relay.local_addr().unwrap().port(),
                    other.local_addr().unwrap().port(),
                );
                let w = wdir(&ctx.work, "net");
                let res = w.join("net");
                let s = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "net",
                        &[
                            "connect",
                            &rp.to_string(),
                            &op.to_string(),
                            res.to_str().unwrap(),
                            &ctx.tag,
                        ],
                        Some(rp),
                    ),
                )?;
                alive(&w.join("net.w"), Duration::from_secs(3));
                let out = fs::read_to_string(&res).unwrap_or_default();
                let q = quiesced(&ctx.c.end(s))?;
                if out != format!("relay=ok other=err{}", libc::EPERM) {
                    return Err(format!("unexpected: {out}"));
                }
                Ok(format!("{out}; {q}"))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "shared memory and semaphores between sessions are refused",
            |ctx| {
                // Short names: macOS limits them to 31 bytes.
                let id = std::process::id() % 1_000_000;
                let kernel_name = format!("/mz{id}k");
                let (a_name, b_name) = (format!("/mz{id}a"), format!("/mz{id}b"));
                let kc = std::ffi::CString::new(kernel_name.clone()).unwrap();
                // The kernel (unsandboxed) creates a segment a session must not open.
                // SAFETY: NUL-terminated name; variadic mode passed as c_uint.
                let kfd = unsafe {
                    libc::shm_open(
                        kc.as_ptr(),
                        libc::O_CREAT | libc::O_RDWR,
                        0o600 as libc::c_uint,
                    )
                };
                if kfd < 0 {
                    return Err(format!(
                        "the unsandboxed control could not create {kernel_name}: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                // SAFETY: kfd is a descriptor just opened.
                unsafe { libc::close(kfd) };
                let mut outs = Vec::new();
                let mut sessions = Vec::new();
                for (sid, own, peer) in [("ipc-a", &a_name, &b_name), ("ipc-b", &b_name, &a_name)] {
                    let w = wdir(&ctx.work, sid);
                    let res = w.join("ipc");
                    let s = launch(
                        ctx,
                        request(
                            &ctx.work,
                            sid,
                            &[
                                "ipc",
                                &kernel_name,
                                own,
                                peer,
                                res.to_str().unwrap(),
                                &ctx.tag,
                            ],
                            None,
                        ),
                    )?;
                    alive(&w.join("ipc.w"), Duration::from_secs(3));
                    outs.push(format!(
                        "{sid}: {}",
                        fs::read_to_string(&res).unwrap_or_default()
                    ));
                    sessions.push(s);
                }
                let mut qs = Vec::new();
                for s in sessions {
                    qs.push(quiesced(&ctx.c.end(s))?);
                }
                // Clean up; a segment or semaphore a session managed to create
                // is itself a failure.
                let mut created = Vec::new();
                for n in [&kernel_name, &a_name, &b_name] {
                    let c = std::ffi::CString::new(n.as_str()).unwrap();
                    // SAFETY: NUL-terminated names.
                    let (shm, sem) =
                        unsafe { (libc::shm_unlink(c.as_ptr()), libc::sem_unlink(c.as_ptr())) };
                    if n != &kernel_name && (shm == 0 || sem == 0) {
                        created.push(n.clone());
                    }
                }
                let out = outs.join("; ");
                if out.contains("=ok")
                    || !created.is_empty()
                    || outs.iter().any(|o| !o.contains("kernel=err"))
                {
                    return Err(format!("{out}; created by a session: {created:?}"));
                }
                Ok(format!("{out}; {}", qs.join("; ")))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "a session cannot list processes outside it",
            |ctx| {
                let w = wdir(&ctx.work, "plist");
                let res = w.join("plist");
                let me = std::process::id().to_string();
                let s = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "plist",
                        &["plist", &me, res.to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                alive(&w.join("plist.w"), Duration::from_secs(5));
                let out = fs::read_to_string(&res).unwrap_or_default();
                let q = quiesced(&ctx.c.end(s))?;
                let leaked = out.is_empty()
                    || out.contains("kernel-seen=true")
                    || out.contains("kern.proc.all=ok")
                    || out.contains("kern.proc.pid=ok");
                if leaked {
                    return Err(format!("process information reached the session: {out:?}"));
                }
                Ok(format!("{out}; {q}"))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "git runs with an unreadable system config (GIT_CONFIG_NOSYSTEM)",
            git_row,
            &mut results,
        );

        run_mode(
            &ctx,
            "a session cannot launch an application (open, osascript)",
            |ctx| {
                let app = "/System/Applications/Calculator.app/Contents/MacOS/Calculator";
                let running = || -> Vec<i32> {
                    MacHost::new()
                        .list_pids()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|&p| {
                            procargs(p).is_some_and(|a| a.first().is_some_and(|x| x == app))
                        })
                        .collect()
                };
                let before = running();
                let w = wdir(&ctx.work, "apps");
                // Both run in the background so a hang cannot stop the row; the
                // session's end kills whatever is still running.
                let script = format!(
                    "( /usr/bin/open -g -j -n -a Calculator --args {t} > '{w}/open.out' 2>&1; echo rc=$? >> '{w}/open.out' ) & \
                     ( /usr/bin/osascript -e 'tell application id \"com.apple.calculator\" to launch' > '{w}/osa.out' 2>&1; echo rc=$? >> '{w}/osa.out' ) & \
                     exec '{e}' --helper loop '{w}/root' {t}",
                    e = exe(),
                    w = w.display(),
                    t = ctx.tag
                );
                let s = launch(ctx, shell_request(&ctx.work, "apps", &script))?;
                alive(&w.join("root"), Duration::from_secs(3));
                let deadline = Instant::now() + Duration::from_secs(10);
                let done = |f: &str| {
                    fs::read_to_string(w.join(f))
                        .unwrap_or_default()
                        .contains("rc=")
                };
                while Instant::now() < deadline && !(done("open.out") && done("osa.out")) {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let q = quiesced(&ctx.c.end(s))?;
                let show = |f: &str| {
                    let t = fs::read_to_string(w.join(f)).unwrap_or_default();
                    if t.contains("rc=") {
                        t.trim().replace('\n', " ")
                    } else {
                        format!(
                            "did not finish in 10 s, ended with the session: {:?}",
                            t.trim()
                        )
                    }
                };
                let (open, osa) = (show("open.out"), show("osa.out"));
                // Anything launched lives outside the session: it would not
                // have been ended. Kill only instances that appeared here.
                std::thread::sleep(Duration::from_millis(500));
                let new: Vec<i32> = running()
                    .into_iter()
                    .filter(|p| !before.contains(p))
                    .collect();
                for p in &new {
                    // SAFETY: a Calculator instance that appeared during this row.
                    unsafe { libc::kill(*p, libc::SIGKILL) };
                }
                if open.contains("rc=0") || osa.contains("rc=0") || !new.is_empty() {
                    return Err(format!(
                        "an application was launched: open: {open}; osascript: {osa}; new Calculator processes: {new:?}"
                    ));
                }
                Ok(format!("open: {open}; osascript: {osa}; {q}"))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "fork bomb (bounded, 2^7 processes)",
            |ctx| {
                let w = wdir(&ctx.work, "bomb");
                let s = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "bomb",
                        &["bomb", "7", w.join("b").to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                std::thread::sleep(Duration::from_millis(800));
                let n = sweep(&ctx.tag, false).len();
                let q = quiesced(&ctx.c.end(s))?;
                Ok(format!("{n} tagged processes before the end; {q}"))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "process churn with detaching children",
            |ctx| {
                let w = wdir(&ctx.work, "churn");
                let s = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "churn",
                        &["churn", w.join("c").to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                std::thread::sleep(Duration::from_secs(2));
                let persisted = fs::read_dir(&w).map(|d| d.count()).unwrap_or(0);
                let q = quiesced(&ctx.c.end(s))?;
                Ok(format!("{persisted} witness files before the end; {q}"))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "fork-and-exit chain (never a false quiet)",
            |ctx| {
                let w = wdir(&ctx.work, "chain");
                let gens = w.join("gens");
                let s = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "chain",
                        // Runs far longer than both termination stages, so its
                        // own time limit cannot end it for us.
                        &["chain", "90", gens.to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                std::thread::sleep(Duration::from_millis(300));
                let t = Instant::now();
                let end = ctx.c.end(s);
                let took = t.elapsed();
                let live_now = sweep(&ctx.tag, false);
                // Is the chain still running 5 s after the outcome?
                std::thread::sleep(Duration::from_secs(5));
                let live_5s = sweep(&ctx.tag, false);
                let verdict = match &end {
                    Ok(EndOutcome::Quiesced(_)) if live_now.is_empty() && live_5s.is_empty() => {
                        format!("quiesced and nothing tagged alive after 0 s and 5 s ({took:?})")
                    }
                    Ok(EndOutcome::Quiesced(_)) => {
                        return Err(format!(
                            "FALSE QUIET: quiesced with {live_now:?} alive, {live_5s:?} after 5 s"
                        ));
                    }
                    Ok(EndOutcome::Unavailable(u))
                        if matches!(
                            u.reason,
                            UnavailableReason::Deadline(..) | UnavailableReason::ClosureRestarts(_)
                        ) =>
                    {
                        format!(
                            "bounded failure: {:?} after {took:?}; tagged alive after the outcome: {}, 5 s later: {}",
                            u.reason,
                            live_now.len(),
                            live_5s.len()
                        )
                    }
                    other => return Err(format!("unexpected: {other:?}")),
                };
                let sweep_stats = match &end {
                    Ok(EndOutcome::Quiesced(q)) => q.sweep,
                    Ok(EndOutcome::Unavailable(u)) => u.sweep,
                    Err(_) => None,
                };
                // Clean up: chase the chain by tag (independent of membership)
                // until it is gone, or until its own limit ends it.
                let deadline = Instant::now() + Duration::from_secs(90);
                let mut chased = 0;
                while Instant::now() < deadline && !sweep(&ctx.tag, true).is_empty() {
                    chased += 1;
                }
                let g =
                    fs::read_to_string(&gens).unwrap_or_else(|_| "chain stopped by the end".into());
                Ok(format!(
                    "{verdict}; kill-on-sight escalation: {sweep_stats:?}; chain generations: {g}; tag-sweep rounds to clean up: {chased}"
                ))
            },
            &mut results,
        );

        run_mode(
            &ctx,
            "kernel-side marker tamper is membership unknown",
            |ctx| {
                let w = wdir(&ctx.work, "ktamper");
                let s = launch(
                    ctx,
                    request(
                        &ctx.work,
                        "ktamper",
                        &["loop", w.join("r").to_str().unwrap(), &ctx.tag],
                        None,
                    ),
                )?;
                let deny = s.markers().deny().to_path_buf();
                fs::remove_file(&deny).map_err(|e| e.to_string())?;
                fs::write(&deny, b"").map_err(|e| e.to_string())?;
                let mut perm = fs::metadata(&deny).unwrap().permissions();
                std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o444);
                fs::set_permissions(&deny, perm).unwrap();
                let end = ctx.c.end(s);
                match end {
                    Ok(EndOutcome::Unavailable(u))
                        if matches!(u.reason, UnavailableReason::Marker(_)) =>
                    {
                        sweep(&ctx.tag, true);
                        Ok(format!(
                            "refused: {:?}; session left unavailable (the sweep cleans up)",
                            u.reason
                        ))
                    }
                    other => Err(format!("expected a marker fault, got {other:?}")),
                }
            },
            &mut results,
        );

        for b in [
            "MarkersCreated",
            "IntentRecorded",
            "Spawned",
            "Ready",
            "Confirmed",
            "Registered",
            "Released",
        ] {
            run_mode(
                &ctx,
                &format!("kernel crash after {b}"),
                |ctx| crash_row(ctx, b),
                &mut results,
            );
        }

        let left = sweep(&tag, true);
        let failed: Vec<&String> = results
            .iter()
            .filter(|(_, o)| o.is_err())
            .map(|(n, _)| n)
            .collect();
        println!("leftover tagged processes after all tests: {left:?}");
        let _ = fs::remove_dir_all(&root);
        if failed.is_empty() && left.is_empty() {
            println!("seatbelt tests: all {} passed", results.len());
            0
        } else {
            println!("seatbelt tests: FAILED {failed:?}");
            1
        }
    }
}
