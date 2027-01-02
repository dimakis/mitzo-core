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
//! Before that, on every platform, the rule that judges the old process's
//! dials is itself checked against real sockets, in orders of events forced
//! step by step: see `forced`.
//!
//! The quarantine list stands in for the kernel's log, which records the port
//! of every launch; containment holds the ports, the kernel decides which.
//!
//! Like `tests/seatbelt.rs`, this needs an unsandboxed macOS process. Under CI
//! (`CI` set) on macOS it must run, and fails if it cannot; elsewhere it prints
//! SKIP. Safety: no model calls, no sudo, loopback only; the abandoned
//! session's process is killed by its run tag at the end.
#![allow(unsafe_code)] // test-only FFI: a clock, and kill and sysctl for the independent sweep.

#[cfg(not(target_os = "macos"))]
fn main() {
    let work = std::env::temp_dir().join(format!("mitzo-dials-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let mut rep = Report(Vec::new());
    forced::checks(&work, &mut rep);
    let _ = std::fs::remove_dir_all(&work);
    println!("SKIP: the port history itself runs only on macOS");
    std::process::exit(i32::from(!rep.0.iter().all(|x| *x)));
}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        std::process::exit(mac::helper(&args[2..]));
    }
    std::process::exit(mac::run());
}

/// The checks so far, printed as they are made.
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

/// The dialer, its witness, and the rule its dials are judged by.
mod dials {
    use std::fs::{File, OpenOptions};
    use std::io::{self, Write as _};
    use std::net::TcpStream;
    use std::path::Path;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[cfg(target_os = "macos")]
    const UPTIME: libc::clockid_t = libc::CLOCK_UPTIME_RAW;
    #[cfg(not(target_os = "macos"))]
    const UPTIME: libc::clockid_t = libc::CLOCK_MONOTONIC;

    pub fn now_ms() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    /// Nanoseconds since boot, on the one clock every process here shares.
    /// Setting the wall clock does not move it, so a dial's start in one
    /// process can be ordered against an event in another.
    pub fn uptime_ns() -> u64 {
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `t` is a timespec this call may write.
        let r = unsafe { libc::clock_gettime(UPTIME, &mut t) };
        assert_eq!(r, 0, "reading the uptime clock failed");
        t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
    }

    /// One finished dial.
    #[derive(Clone, Debug)]
    pub struct Dial {
        /// [`uptime_ns`] just before it connected.
        pub started: u64,
        /// [`now_ms`] once it had its result.
        pub ended_ms: u128,
        /// `ok`, or `err` and the OS error.
        pub result: String,
    }

    impl Dial {
        pub fn connected(&self) -> bool {
            self.result == "ok"
        }
    }

    /// Dial the port once, for at most a second.
    pub fn dial(port: u16) -> Dial {
        let started = uptime_ns();
        let r = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(1));
        Dial {
            started,
            ended_ms: now_ms(),
            result: match r {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("err{}", e.raw_os_error().unwrap_or(-1)),
            },
        }
    }

    pub fn open_witness(w: &Path) -> io::Result<File> {
        OpenOptions::new().create(true).append(true).open(w)
    }

    /// Add a dial to the witness: one line, `start-ns end-ms result`.
    pub fn record(witness: &mut File, d: &Dial) -> io::Result<()> {
        let line = format!("{} {} {}\n", d.started, d.ended_ms, d.result);
        witness.write_all(line.as_bytes())
    }

    /// Every dial recorded, in order. None if there is none yet, or if any
    /// complete line cannot be read: no dial is ever skipped.
    pub fn dials(w: &Path) -> Option<Vec<Dial>> {
        let t = std::fs::read_to_string(w).ok()?;
        // A line still being written has no newline yet.
        let (whole, _) = t.rsplit_once('\n')?;
        whole
            .lines()
            .map(|l| {
                let mut f = l.split_whitespace();
                Some(Dial {
                    started: f.next()?.parse().ok()?,
                    ended_ms: f.next()?.parse().ok()?,
                    result: f.next()?.to_string(),
                })
            })
            .collect()
    }

    /// The rule, for the dials that started once the port was bound again:
    /// at least two failed, and none connected.
    pub fn never_connected(since_bound: &[Dial]) -> bool {
        since_bound.len() >= 2 && !since_bound.iter().any(Dial::connected)
    }
}

/// The rule checked in forced orders of events, on real sockets and with the
/// dialer's own code: every step below happens after the one before it, so
/// nothing depends on timing.
mod forced {
    use std::path::Path;

    use mitzo_containment::ports::{RelayPorts, reservation};

    use super::Report;
    use super::dials::{Dial, dial, dials, never_connected, open_witness, record, uptime_ns};

    /// When the dial that is recorded late was made.
    #[derive(Clone, Copy, PartialEq)]
    enum Late {
        /// Before the crash, to the old relay.
        BeforeCrash,
        /// After the bind, to a listener that then went away.
        AfterBind,
    }

    /// The dials of one forced history, and the rule's verdict on them.
    struct Outcome {
        dials: Vec<Dial>,
        passes: bool,
    }

    /// A relay is dialled; it stops, unless it `survives`; its port is bound
    /// again; one dial, made when `late` says, is recorded only now; two more
    /// dials follow.
    fn history(w: &Path, late: Late, survives: bool) -> Result<Outcome, String> {
        let io = |e: std::io::Error| e.to_string();
        let mut ports = RelayPorts::new();
        let mut relay = Some(ports.reserve(&[]).map_err(|e| e.to_string())?);
        let port = match &relay {
            Some(l) => l.local_addr().map_err(io)?.port(),
            None => 0,
        };
        let mut witness = open_witness(w).map_err(io)?;
        record(&mut witness, &dial(port)).map_err(io)?;

        let mut unrecorded = (late == Late::BeforeCrash).then(|| dial(port));
        if late == Late::BeforeCrash && !survives {
            relay = None;
        }
        // A port a listener still has cannot be bound again; its dials are
        // what the rule must then catch.
        ports.rebind(&[reservation(port)]);
        let bound_at = uptime_ns();
        if late == Late::AfterBind {
            unrecorded = Some(dial(port));
            if !survives {
                relay = None;
                ports.rebind(&[reservation(port)]);
            }
        }
        // Here the history test first reads the witness.
        if let Some(d) = &unrecorded {
            record(&mut witness, d).map_err(io)?;
        }
        for _ in 0..2 {
            record(&mut witness, &dial(port)).map_err(io)?;
        }
        drop(relay);

        let all = dials(w).ok_or("the witness cannot be read")?;
        let since: Vec<Dial> = all
            .iter()
            .filter(|d| d.started >= bound_at)
            .cloned()
            .collect();
        Ok(Outcome {
            passes: never_connected(&since),
            dials: all,
        })
    }

    pub fn checks(work: &Path, rep: &mut Report) {
        // (name, late dial, surviving listener, which dials must connect for
        // the order to have happened, the verdict wanted)
        let cases = [
            (
                "a connection made before the crash and recorded after the bind is not blamed on the held port",
                Late::BeforeCrash,
                false,
                [true, true, false, false],
                true,
            ),
            (
                "a connection made after the bind fails the rule, even recorded late and followed by failures",
                Late::AfterBind,
                false,
                [true, true, false, false],
                false,
            ),
            (
                "a listener that survives the crash fails the rule",
                Late::BeforeCrash,
                true,
                [true, true, true, true],
                false,
            ),
        ];
        for (i, (name, late, survives, connected, want)) in cases.into_iter().enumerate() {
            let r = history(&work.join(format!("forced-{i}")), late, survives);
            let (ok, detail) = match r {
                Ok(o) => (
                    o.passes == want && o.dials.iter().map(Dial::connected).eq(connected),
                    format!(
                        "passes {} (want {want}); dials {:?} (connected must be {connected:?})",
                        o.passes, o.dials
                    ),
                ),
                Err(e) => (false, e),
            };
            rep.check(name, ok, detail);
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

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

    use super::dials::{Dial, dial, dials, never_connected, now_ms, record, uptime_ns};
    use super::{Report, forced};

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

    /// The witness summed up: `(ok-count, err-count, last-result, ms)`.
    fn dial_state(w: &Path) -> Option<(u64, u64, String, u128)> {
        let all = dials(w)?;
        let ok = all.iter().filter(|d| d.connected()).count() as u64;
        let last = all.last()?;
        Some((
            ok,
            all.len() as u64 - ok,
            last.result.clone(),
            last.ended_ms,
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
                let Ok(mut witness) = super::dials::open_witness(Path::new(&a[2])) else {
                    return 5;
                };
                loop {
                    // A dial that cannot be recorded ends the dialer, which
                    // fails the checks: a gap could hide a connection.
                    if record(&mut witness, &dial(port)).is_err() {
                        return 5;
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
            forced::checks(&work, &mut rep);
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
        let bound_at = uptime_ns();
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
        // Each dial is judged by when it started. One that started while the
        // old relay still ran may connect and be recorded only after the
        // crash, so counting results from the last one read would blame the
        // held port for it. From the bind on, no dial at all may connect.
        let since_bound = || {
            dials(&w).map(|all| {
                all.into_iter()
                    .filter(|d| d.started >= bound_at)
                    .collect::<Vec<Dial>>()
            })
        };
        let t = Instant::now();
        let mut after = since_bound();
        while after
            .as_ref()
            .is_none_or(|d| d.iter().filter(|d| !d.connected()).count() < 2)
            && t.elapsed() < Duration::from_secs(8)
        {
            std::thread::sleep(Duration::from_millis(100));
            after = since_bound();
        }
        rep.check(
            "the old process's dials to its port never connect (nothing listens there)",
            after.as_deref().is_some_and(never_connected),
            format!(
                "port bound at {bound_at}; dials started since {after:?} (at least 2, none ok); last one started before {:?}",
                dials(&w).and_then(|all| all.into_iter().rfind(|d| d.started < bound_at))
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
