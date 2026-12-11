//! Admission suite 7, its history (kernel-v1 §4.6 row 7, §3.5): a session is
//! abandoned with a process still running, the kernel restarts, and a new
//! session opens. The new relay is never given the old port.
//!
//! Kernel 1 (a child process of this test) reserves a relay port, launches a
//! session whose program dials that port every 100 ms and records what it
//! gets, sees it reach its relay (the positive control), makes the session
//! impossible to show quiesced (its deny marker is replaced, so membership is
//! unknown and recovery leaves it unavailable), and crashes. Its relay dies
//! with it. Kernel 2 (this process) then does what step R1 and row S1 say:
//! binds the quarantined port again without listening, recovers, passes its
//! self-test, admits, and opens a new session. Each check prints PASS or FAIL.
//!
//! The quarantine list stands in for the kernel's log, which records the port
//! of every launch; containment holds the ports, the kernel decides which.
//!
//! Like `tests/seatbelt.rs`, this needs an unsandboxed macOS process. Under CI
//! (`CI` set) on macOS it must run, and fails if it cannot; elsewhere it prints
//! SKIP. Safety: no model calls, no sudo, loopback only; the abandoned
//! session's process is killed by its run tag at the end.
#![allow(unsafe_code)] // test-only FFI: kill and sysctl for the independent sweep.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the port history runs only on macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        std::process::exit(mac::helper(&args[2..]));
    }
    std::process::exit(mac::run());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use mitzo_containment::host::{Host, RunState};
    use mitzo_containment::journal::FileJournal;
    use mitzo_containment::macos::{
        ApplyMode, Containment, LaunchFailure, LaunchRequest, MacHost, SelfTestConfig, StdioSpec,
        self_is_sandboxed, self_test,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::ports::reservation;
    use mitzo_containment::profile::AgentProfile;
    use mitzo_containment::recovery::{RecoveryAction, recover};
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::{EndOutcome, EndPolicy};

    fn now_ms() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    fn exe() -> String {
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn gate() -> PathBuf {
        fs::canonicalize(env!("CARGO_BIN_EXE_mitzo-containment-gate")).unwrap()
    }

    fn policy() -> EndPolicy {
        EndPolicy {
            deadline: Duration::from_secs(10),
            ..EndPolicy::default()
        }
    }

    /// A kernel over `work`: its journal and markers, admitted with the proof
    /// of its own self-test.
    fn kernel(work: &Path) -> Result<Containment<FileJournal>, String> {
        fs::create_dir_all(work).map_err(|e| e.to_string())?;
        let journal = FileJournal::open(work.join("journal")).map_err(|e| format!("{e:?}"))?;
        let markers = MarkerStore::open(work.join("markers")).map_err(|e| format!("{e:?}"))?;
        let records = vec![fs::canonicalize(work.join("journal")).map_err(|e| e.to_string())?];
        Ok(Containment::new(
            journal,
            markers,
            gate(),
            records,
            ApplyMode::SandboxExec,
            policy(),
        ))
    }

    fn admit(c: &mut Containment<FileJournal>, work: &Path) -> Result<(), String> {
        let rep = self_test(&SelfTestConfig {
            work_dir: work.join(format!("selftest-{}", std::process::id())),
            gate: gate(),
            mode: ApplyMode::SandboxExec,
            policy: policy(),
        });
        let p = rep
            .proof()
            .cloned()
            .ok_or_else(|| format!("self-test failed: {:?}", rep.checks))?;
        c.admit(&p).map_err(|e| e.to_string())
    }

    fn request(work: &Path, id: &str, port: u16, argv: Vec<String>) -> LaunchRequest {
        let base = work.join("sessions").join(id);
        fs::create_dir_all(base.join("work")).unwrap();
        fs::create_dir_all(base.join("tmp")).unwrap();
        let base = fs::canonicalize(base).unwrap();
        let profile = AgentProfile {
            tag: format!("mitzo-ports-{id}"),
            executables: vec![PathBuf::from(exe())],
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![base.clone()],
            write_roots: vec![base.join("work")],
            session_tmp: base.join("tmp"),
            relay_port: Some(port),
            ..AgentProfile::default()
        };
        let mut env = profile.session_env();
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
        LaunchRequest {
            session: SessionId::new(id).unwrap(),
            profile,
            argv,
            env,
            cwd: Some(base.join("work")),
            stdio: [StdioSpec::Null, StdioSpec::Null, StdioSpec::Null],
            ready_timeout: Duration::from_secs(10),
        }
    }

    /// The dialer's witness: `ok-count err-count last-result ms`.
    fn dial_state(w: &Path) -> Option<(u64, u64, String, u128)> {
        let t = fs::read_to_string(w).ok()?;
        let f: Vec<&str> = t.split_whitespace().collect();
        Some((
            f.first()?.parse().ok()?,
            f.get(1)?.parse().ok()?,
            f.get(2)?.to_string(),
            f.get(3)?.parse().ok()?,
        ))
    }

    fn wait_dial(
        w: &Path,
        within: Duration,
        cond: impl Fn(&(u64, u64, String, u128)) -> bool,
    ) -> Option<(u64, u64, String, u128)> {
        let t = Instant::now();
        loop {
            let s = dial_state(w);
            if let Some(s) = &s
                && cond(s)
            {
                return Some(s.clone());
            }
            if t.elapsed() > within {
                return s;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Helpers: `dial PORT WITNESS TAG` (the session's program) and
    /// `kernel1 WORK TAG` (the kernel that crashes).
    pub fn helper(a: &[String]) -> i32 {
        match a.first().map(String::as_str) {
            Some("dial") => {
                let port: u16 = a[1].parse().unwrap_or(1);
                let w = PathBuf::from(&a[2]);
                let (mut ok, mut err) = (0u64, 0u64);
                loop {
                    let last = match TcpStream::connect_timeout(
                        &([127, 0, 0, 1], port).into(),
                        Duration::from_secs(1),
                    ) {
                        Ok(_) => {
                            ok += 1;
                            "ok".to_string()
                        }
                        Err(e) => {
                            err += 1;
                            format!("err{}", e.raw_os_error().unwrap_or(-1))
                        }
                    };
                    let tmp = w.with_extension("tmp");
                    if fs::write(&tmp, format!("{ok} {err} {last} {}\n", now_ms())).is_ok() {
                        let _ = fs::rename(&tmp, &w);
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Some("kernel1") => kernel1(Path::new(&a[1]), &a[2]),
            _ => 2,
        }
    }

    fn kernel1(work: &Path, tag: &str) -> i32 {
        let fail = |m: String| {
            let _ = fs::write(work.join("kernel1.err"), m);
            3
        };
        let mut c = match kernel(work) {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        if let Err(e) = admit(&mut c, work) {
            return fail(e);
        }
        let relay = match c.ports_mut().reserve(&[]) {
            Ok(l) => l,
            Err(e) => return fail(e.to_string()),
        };
        let port = relay.local_addr().map(|a| a.port()).unwrap_or(0);
        std::thread::spawn(move || {
            for s in relay.incoming() {
                drop(s);
            }
        });
        let w = work.join("sessions/abandoned/work/dial");
        let argv = vec![
            exe(),
            "--helper".into(),
            "dial".into(),
            port.to_string(),
            w.display().to_string(),
            tag.into(),
        ];
        let s = match c.launch(request(work, "abandoned", port, argv)) {
            Ok(s) => s,
            Err(e) => return fail(e.to_string()),
        };
        if wait_dial(&w, Duration::from_secs(5), |d| d.0 > 0).is_none_or(|d| d.0 == 0) {
            return fail("the session never reached its relay".into());
        }
        // Make it impossible to show quiesced: its deny marker is replaced.
        let deny = s.markers().deny().to_path_buf();
        if fs::remove_file(&deny)
            .and_then(|_| fs::write(&deny, b""))
            .is_err()
        {
            return fail("could not replace the deny marker".into());
        }
        let _ = fs::write(work.join("port"), port.to_string());
        // The kernel crashes; its relay dies with it.
        // SAFETY: plain syscall: simulate a kernel crash.
        unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        4
    }

    fn sweep(tag: &str) -> Vec<i32> {
        let h = MacHost::new();
        let me = h.self_pid();
        let mut found = Vec::new();
        for pid in h.list_pids().unwrap_or_default() {
            if pid <= 0 || pid == me {
                continue;
            }
            let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
            let mut buf = vec![0u8; 1 << 16];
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
            let tagged = r == 0 && String::from_utf8_lossy(&buf[..sz]).contains(tag);
            if tagged && !matches!(h.info(pid), Ok(i) if i.state == RunState::Zombie) {
                found.push(pid);
                // SAFETY: the process carries this run's tag.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        found
    }

    struct Report(Vec<bool>);

    impl Report {
        fn check(&mut self, name: &str, ok: bool, detail: impl AsRef<str>) {
            println!(
                "{} suite7 history: {name}: {}",
                if ok { "PASS" } else { "FAIL" },
                detail.as_ref()
            );
            self.0.push(ok);
        }
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg =
                    format!("this process cannot apply a Seatbelt profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL suite7 history: preconditions: {msg}");
                    return 1;
                }
                println!(
                    "SKIP port history: {msg}. Run it unsandboxed (CI=1 cargo test -p mitzo-containment --test port_history)."
                );
                return 0;
            }
        }
        let tag = format!("mitzo-ports-{}-{}", std::process::id(), now_ms());
        let top = std::env::temp_dir().join(&tag);
        fs::create_dir_all(&top).unwrap();
        let work = fs::canonicalize(&top).unwrap();
        let mut rep = Report(Vec::new());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            history(&work, &tag, &mut rep)
        }));
        if r.is_err() {
            rep.check("run completed", false, "panicked");
        }
        // Kill by tag until a sweep finds nothing, then require that it did.
        let mut killed = Vec::new();
        let mut remaining = Vec::new();
        for _ in 0..20 {
            remaining = sweep(&tag);
            if remaining.is_empty() {
                break;
            }
            killed.extend(remaining.iter().copied());
            std::thread::sleep(Duration::from_millis(100));
        }
        rep.check(
            "the abandoned session's process is cleaned up by tag",
            remaining.is_empty(),
            format!("killed {killed:?}; still alive after the sweeps: {remaining:?}"),
        );
        let _ = fs::remove_dir_all(&work);
        if rep.0.iter().all(|x| *x) {
            println!("port history: all {} checks passed", rep.0.len());
            0
        } else {
            println!("port history: FAILED");
            1
        }
    }

    #[allow(clippy::too_many_lines)]
    fn history(work: &Path, tag: &str, rep: &mut Report) {
        // Kernel 1: launch, see the relay reached, make the session
        // unquiescable, crash.
        let st = std::process::Command::new(exe())
            .args(["--helper", "kernel1"])
            .arg(work)
            .arg(tag)
            .status();
        let port: Option<u16> = fs::read_to_string(work.join("port"))
            .ok()
            .and_then(|p| p.trim().parse().ok());
        let crashed = matches!(&st, Ok(s) if s.code().is_none());
        let w = work.join("sessions/abandoned/work/dial");
        let before = dial_state(&w);
        rep.check(
            "kernel 1 launched a session that reached its relay, then crashed",
            crashed && port.is_some() && before.as_ref().is_some_and(|d| d.0 > 0),
            format!(
                "exit {st:?}; port {port:?}; dialer before the crash {before:?}; {}",
                fs::read_to_string(work.join("kernel1.err")).unwrap_or_default()
            ),
        );
        let Some(port) = port else { return };
        let res = reservation(port);

        // Kernel 2, step R1: bind the quarantined port again, then recover.
        let mut c = match kernel(work) {
            Ok(c) => c,
            Err(e) => return rep.check("kernel 2 opens", false, e),
        };
        let unbound = c.ports_mut().rebind(std::slice::from_ref(&res));
        rep.check(
            "the quarantined port is bound again, without listening, before any session opens",
            unbound.is_empty() && c.ports().holds(port),
            format!("unbound {unbound:?}"),
        );
        let rec = recover(c.host(), c.journal(), c.markers(), c.policy());
        let abandoned = match &rec {
            Ok(r) => r.sessions.iter().any(|(s, a)| {
                s.as_str() == "abandoned"
                    && matches!(
                        a,
                        RecoveryAction::Ended(_, EndOutcome::Unavailable(_))
                            | RecoveryAction::BadMarkers(_)
                    )
            }),
            Err(_) => false,
        };
        let alive = wait_dial(&w, Duration::from_secs(3), |d| {
            now_ms().saturating_sub(d.3) < 500
        });
        rep.check(
            "recovery cannot show the session quiesced, and its process is still running",
            abandoned
                && alive
                    .as_ref()
                    .is_some_and(|d| now_ms().saturating_sub(d.3) < 1000),
            format!("recovery {:?}; dialer {alive:?}", rec.map(|r| r.sessions)),
        );
        // Held without listening, a dial never connects: on Linux it is
        // refused at once, on macOS it times out (the dialer waits 1 s).
        let (base_ok, base_err) = alive.as_ref().map(|d| (d.0, d.1)).unwrap_or((0, 0));
        let failing = wait_dial(&w, Duration::from_secs(8), |d| d.1 >= base_err + 2);
        rep.check(
            "the old process's dials to its port never connect (nothing listens there)",
            failing
                .as_ref()
                .is_some_and(|d| d.1 >= base_err + 2 && d.0 == base_ok),
            format!(
                "dialer before {:?}, after {failing:?} (ok count must not rise)",
                (base_ok, base_err)
            ),
        );

        // A new session: self-test, admission, a reservation.
        if let Err(e) = admit(&mut c, work) {
            return rep.check("kernel 2 is admitted", false, e);
        }
        let mut offered = Vec::new();
        for _ in 0..32 {
            match c.ports_mut().reserve(std::slice::from_ref(&res)) {
                Ok(l) => offered.push(l.local_addr().map(|a| a.port()).unwrap_or(0)),
                Err(e) => return rep.check("reserve", false, e.to_string()),
            }
        }
        rep.check(
            "a new relay is never given the old port",
            !offered.contains(&port),
            format!(
                "old port {port}; 32 reservations offered {} distinct ports, none of them it",
                {
                    let mut d = offered.clone();
                    d.sort();
                    d.dedup();
                    d.len()
                }
            ),
        );
        let dial_argv = |p: u16, f: &str| {
            vec![
                exe(),
                "--helper".into(),
                "dial".into(),
                p.to_string(),
                work.join("sessions")
                    .join(f)
                    .join("work/dial")
                    .display()
                    .to_string(),
                tag.into(),
            ]
        };
        let r = c.launch(request(
            work,
            "new-old-port",
            port,
            dial_argv(port, "new-old-port"),
        ));
        let refused_launch = matches!(&r, Err(e) if matches!(e.failure, LaunchFailure::PortQuarantined(p) if p == port));
        let relay = c.ports_mut().reserve(std::slice::from_ref(&res));
        let ctl = match relay {
            Ok(l) => {
                let q = l.local_addr().map(|a| a.port()).unwrap_or(0);
                std::thread::spawn(move || {
                    for s in l.incoming() {
                        drop(s);
                    }
                });
                match c.launch(request(work, "new", q, dial_argv(q, "new"))) {
                    Ok(s) => {
                        let reached = wait_dial(
                            &work.join("sessions/new/work/dial"),
                            Duration::from_secs(5),
                            |d| d.0 > 0,
                        );
                        let end = c.end(s);
                        format!(
                            "control on port {q}: reached its relay {:?}, ended quiesced {}",
                            reached.map(|d| d.0 > 0),
                            matches!(end, Ok(EndOutcome::Quiesced(_)))
                        )
                    }
                    Err(e) => format!("control did not start: {e}"),
                }
            }
            Err(e) => format!("control: no reservation: {e}"),
        };
        rep.check(
            "a launch given the old port is refused; one given a fresh port starts",
            refused_launch && ctl.contains("reached its relay Some(true), ended quiesced true"),
            format!(
                "old port: {:?}; {ctl}",
                r.as_ref()
                    .map(|_| "started")
                    .map_err(|e| format!("{:?}", e.failure))
            ),
        );

        // What the quarantine prevents: once released, a new listener on the
        // port is reached by the abandoned process.
        c.ports_mut().release(&res);
        let exposed = TcpListener::bind(("127.0.0.1", port));
        let base_ok = dial_state(&w).map(|d| d.0).unwrap_or(0);
        let reached = exposed.is_ok()
            && wait_dial(&w, Duration::from_secs(3), |d| d.0 > base_ok)
                .is_some_and(|d| d.0 > base_ok);
        rep.check(
            "control: without the quarantine, a new listener on the port is reached by the abandoned process",
            reached,
            format!("bound {}: reached {reached}", exposed.is_ok()),
        );
    }
}
