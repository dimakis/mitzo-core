//! Seatbelt integration tests for the launcher, through the kernel's
//! `Backend` port.
//!
//! They run the real containment self-test and real contained sessions, so
//! they need an unsandboxed macOS process: an agent's own sandbox refuses a
//! nested one. Under CI (`CI` set) on macOS they must run, and fail if they
//! cannot; elsewhere they print SKIP.
//!
//! The binary is its own session program: `contained --helper MODE ...` runs
//! inside the session. No model is called: the relay's only upstream is the
//! session harness's stub.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the launcher's contained tests run only on macOS");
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
    use std::collections::BTreeSet;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};

    use mitzo_containment::macos::self_is_sandboxed;
    use mitzo_containment::terminate::EndPolicy;
    use mitzo_kernel::ids::{InstanceNo, SessionId};
    use mitzo_kernel::ports::{
        Backend, ContainOutcome, CredentialBlock, CredentialProfile, Secret,
    };
    use mitzo_kernel::record::Digest;
    use mitzo_launcher::{
        Diagnostic, Launcher, LauncherConfig, Program, RelaySetup, Reporter, SessionIo, launch_name,
    };
    use mitzo_relay::{Credential, CredentialKind, RelayConfig, RequestPolicy};
    use mitzo_session_harness::{STUB_CREDENTIAL, StubUpstream, messages_responder};

    const REPLY: &str = "launcher-stub-reply";
    const MODEL: &str = "stub-model";
    const WAIT: Duration = Duration::from_secs(60);
    /// The hung program's child writes its PID here, in the working directory.
    const CHILD_PID: &str = "child.pid";
    /// A file at the top of the working copy, read by a path relative to the
    /// starting directory. Only a file: no harness loads it as instructions
    /// here (see the crate documentation).
    const REPO_FILE: &str = "AGENTS.md";

    /// Instructions the rig's program can deliver: a session opened with
    /// their digest gets them as its last argument.
    const TOLD: &str = "read the file first";

    /// The digest of no instructions.
    fn no_text() -> Digest {
        Digest::of(b"")
    }

    /// The blocks the kernel passes to a launch: one model credential, the
    /// stub upstream's.
    fn issued() -> Vec<CredentialBlock> {
        vec![CredentialBlock {
            credential: mitzo_kernel::ids::CredentialRef::None,
            profile: CredentialProfile::Model,
            kind: "anthropic-api-key".into(),
            expiry: None,
            metadata: Default::default(),
            value: Secret::new(STUB_CREDENTIAL),
        }]
    }

    // ---------------------------------------------------- inside a session

    fn relay_port() -> u16 {
        std::env::var("ANTHROPIC_BASE_URL")
            .ok()
            .and_then(|u| u.rsplit(':').next()?.parse().ok())
            .unwrap_or(0)
    }

    /// One message to the relay with the session's stand-in: its status and
    /// body.
    fn message() -> String {
        let key = std::env::var("ANTHROPIC_API_KEY").unwrap_or_default();
        let body = format!(
            r#"{{"model":"{MODEL}","max_tokens":16,"messages":[{{"role":"user","content":"hi"}}]}}"#
        );
        let out = (|| -> std::io::Result<String> {
            let mut s = TcpStream::connect(("127.0.0.1", relay_port()))?;
            s.set_read_timeout(Some(Duration::from_secs(30)))?;
            write!(
                s,
                "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1\r\nx-api-key: {key}\r\nanthropic-version: 2023-06-01\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )?;
            let mut out = String::new();
            s.read_to_string(&mut out)?;
            Ok(out)
        })();
        match out {
            Ok(text) => {
                let status = text.split(' ').nth(1).unwrap_or("?").to_owned();
                let replied = text.contains(REPLY);
                format!("status={status} replied={replied}")
            }
            Err(e) => format!("error={e}"),
        }
    }

    fn connect(port: u16) -> String {
        match TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)) {
            Ok(_) => "ok".into(),
            Err(e) => format!("err{}", e.raw_os_error().unwrap_or(0)),
        }
    }

    pub fn helper(a: &[String]) -> ! {
        let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        match arg(0) {
            // Read one line, then answer with it, the relay's reply, what the
            // network allows and the working directory's writability.
            "echo" => {
                let mut line = String::new();
                let _read = std::io::stdin().lock().read_line(&mut line);
                let other: u16 = arg(1).parse().unwrap_or(1);
                let wrote = std::fs::write("witness", "x").is_ok();
                println!(
                    "got={} {} relay={} other={} wrote={wrote}",
                    line.trim(),
                    message(),
                    connect(relay_port()),
                    connect(other)
                );
                let _flush = std::io::stdout().flush();
                // Wait for the input to close: the session ends us.
                let _rest = std::io::stdin().lock().read_line(&mut line);
            }
            "hang" => {
                // A child that would outlive the program, then hang.
                match std::process::Command::new(std::env::current_exe().unwrap_or_default())
                    .args(["--helper", "child"])
                    .spawn()
                {
                    Ok(c) => {
                        let _w = std::fs::write(CHILD_PID, c.id().to_string());
                        println!("ready");
                        let _flush = std::io::stdout().flush();
                    }
                    Err(e) => println!("spawn failed: {e}"),
                }
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
            "child" => loop {
                std::thread::sleep(Duration::from_secs(60));
            },
            // Write a file in a granted root and in one not granted, then
            // say which writes succeeded.
            "write" => {
                let granted = std::fs::write(Path::new(arg(1)).join("w"), "x").is_ok();
                let other = std::fs::write(Path::new(arg(2)).join("w"), "x").is_ok();
                println!("granted={granted} other={other}");
                let _flush = std::io::stdout().flush();
                let mut line = String::new();
                let _rest = std::io::stdin().lock().read_line(&mut line);
            }
            // Say where the program started, what a file at the top of the
            // working copy says (read by a path relative to the starting
            // directory, as a shell command or tool path would be), and
            // whether it can write there and in the session's own work
            // directory, and what it was told.
            "cwd" => {
                let cwd = std::env::current_dir()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|e| format!("error:{e}"));
                let file = std::fs::read_to_string(REPO_FILE)
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_else(|_| "none".into());
                let wrote = std::fs::write("witness", "x").is_ok();
                let own = std::fs::write(Path::new(arg(1)).join("own-witness"), "x").is_ok();
                let told = arg(2) == TOLD;
                println!("cwd={cwd} file={file} wrote={wrote} own={own} told={told}");
                let _flush = std::io::stdout().flush();
                let mut line = String::new();
                let _rest = std::io::stdin().lock().read_line(&mut line);
            }
            other => eprintln!("unknown helper {other}"),
        }
        std::process::exit(0)
    }

    // ------------------------------------------------------- the harness

    fn exe() -> PathBuf {
        std::env::current_exe().unwrap_or_default()
    }

    /// The gate: `MITZO_CONTAINMENT_GATE`, or next to the test's `deps/`
    /// directory, where `cargo test --workspace` builds it.
    fn gate() -> Result<PathBuf, String> {
        if let Some(p) = std::env::var_os("MITZO_CONTAINMENT_GATE") {
            return Ok(PathBuf::from(p));
        }
        let p = exe()
            .parent()
            .and_then(Path::parent)
            .map(|d| d.join("mitzo-containment-gate"))
            .ok_or("no target directory")?;
        if p.exists() {
            Ok(p)
        } else {
            Err(format!(
                "{} not built; run `cargo build -p mitzo-containment --bins` or set MITZO_CONTAINMENT_GATE",
                p.display()
            ))
        }
    }

    #[derive(Debug)]
    enum Report {
        Launched(SessionId, InstanceNo, SessionIo),
        Failed(SessionId, InstanceNo, String),
        Contained(SessionId, InstanceNo, ContainOutcome),
    }

    /// Collects reports, and checks none arrives on a thread that is inside
    /// a backend call.
    struct Collect {
        tx: Mutex<Sender<Report>>,
        diagnostics: Mutex<Vec<Diagnostic>>,
        backend_thread: Mutex<Option<std::thread::ThreadId>>,
        wrong_thread: Mutex<u32>,
    }

    impl Collect {
        fn send(&self, r: Report) {
            if *self.backend_thread.lock().unwrap() == Some(std::thread::current().id()) {
                *self.wrong_thread.lock().unwrap() += 1;
            }
            let _sent = self.tx.lock().unwrap().send(r);
        }
    }

    impl Reporter for Collect {
        fn launched(&self, s: SessionId, i: InstanceNo, io: SessionIo) {
            self.send(Report::Launched(s, i, io));
        }
        fn launch_failed(&self, s: SessionId, i: InstanceNo, detail: String) {
            self.send(Report::Failed(s, i, detail));
        }
        fn contained(&self, s: SessionId, i: InstanceNo, o: ContainOutcome) {
            self.send(Report::Contained(s, i, o));
        }
        fn diagnostic(&self, d: Diagnostic) {
            self.diagnostics.lock().unwrap().push(d);
        }
    }

    struct Rig {
        launcher: Launcher,
        reports: Receiver<Report>,
        collect: Arc<Collect>,
        _stub: Arc<StubUpstream>,
    }

    fn rig(root: &Path, gate: &Path, helper: &[&str], relay_fails: bool) -> Result<Rig, String> {
        rig_with(root, gate, helper, relay_fails, EndPolicy::default())
    }

    fn rig_with(
        root: &Path,
        gate: &Path,
        helper: &[&str],
        relay_fails: bool,
        end_policy: EndPolicy,
    ) -> Result<Rig, String> {
        let stub =
            Arc::new(StubUpstream::start(messages_responder(REPLY)).map_err(|e| e.to_string())?);
        let upstream = stub.upstream().map_err(|e| e.to_string())?;
        let relay: RelaySetup = Arc::new(move |session, instance, stand_in, blocks| {
            if relay_fails {
                return Err("relay refused by the test".into());
            }
            // The relay's credential is the launch's issued model block.
            let block = blocks
                .iter()
                .find(|b| b.profile == CredentialProfile::Model)
                .ok_or("no model credential was issued")?;
            let credential = Credential::enrol(
                CredentialKind::AnthropicApiKey,
                block.value.expose().as_bytes(),
                None,
                SystemTime::now(),
            )
            .map_err(|e| e.to_string())?;
            Ok(RelayConfig::new(
                &launch_name(session, instance),
                stand_in,
                credential,
                upstream.clone(),
                16,
                RequestPolicy::new(&[MODEL]),
            ))
        });
        let mut argv = vec![exe().display().to_string(), "--helper".into()];
        argv.extend(helper.iter().map(|s| s.to_string()));
        let mut told = argv.clone();
        told.push(TOLD.into());
        let records = root.join("kernel-journal");
        std::fs::create_dir_all(&records).map_err(|e| e.to_string())?;
        let cfg = LauncherConfig {
            root: root.join("launcher"),
            gate: gate.to_path_buf(),
            records: vec![records],
            program: Program {
                argv,
                told: Arc::new(move |named| {
                    if *named == Digest::of(TOLD.as_bytes()) {
                        Ok(told.clone())
                    } else {
                        Err("no text has that digest".into())
                    }
                }),
                env: Vec::new(),
                exec_roots: vec!["/bin".into(), "/usr/bin".into()],
                read_roots: Vec::new(),
            },
            relay,
            ready_timeout: Duration::from_secs(10),
            stderr_limit: 1 << 16,
            end_policy,
        };
        let (tx, reports) = mpsc::channel();
        let collect = Arc::new(Collect {
            tx: Mutex::new(tx),
            diagnostics: Mutex::default(),
            backend_thread: Mutex::new(Some(std::thread::current().id())),
            wrong_thread: Mutex::new(0),
        });
        let launcher =
            Launcher::new(cfg, collect.clone() as Arc<dyn Reporter>).map_err(|e| e.to_string())?;
        Ok(Rig {
            launcher,
            reports,
            collect,
            _stub: stub,
        })
    }

    impl Rig {
        fn next(&self) -> Result<Report, String> {
            self.reports
                .recv_timeout(WAIT)
                .map_err(|e| format!("no report: {e}; diagnostics {:?}", self.diagnostics()))
        }

        fn diagnostics(&self) -> Vec<Diagnostic> {
            self.collect.diagnostics.lock().unwrap().clone()
        }

        fn self_test(&mut self) -> Result<(), String> {
            let r = self.launcher.self_test(&[]);
            if r.passed && self.launcher.admitted() {
                Ok(())
            } else {
                Err(format!(
                    "self-test did not pass: {r:?}; diagnostics {:?}",
                    self.diagnostics()
                ))
            }
        }

        fn wrong_threads(&self) -> u32 {
            *self.collect.wrong_thread.lock().unwrap()
        }
    }

    /// Whether `pid` exists: `kill -0`, without unsafe code.
    fn alive(pid: i32) -> bool {
        std::process::Command::new(KILL)
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    const KILL: &str = concat!("/", "bin/kill");

    type Outcome = Result<String, String>;

    const S: SessionId = SessionId(1);
    const I: InstanceNo = InstanceNo(1);

    /// The self-test is the real one, and a launch is refused before it.
    fn self_test(root: &Path, gate: &Path) -> Outcome {
        let mut r = rig(root, gate, &["echo"], false)?;
        if r.launcher.reserve(S, I, &[]).is_ok() {
            return Err("reserved before the self-test passed".into());
        }
        r.self_test()?;
        if rig(root, gate, &["echo"], false).is_ok() {
            return Err("a second launcher opened a root another one holds".into());
        }
        Ok(format!("kind {}", r.launcher.kind()))
    }

    /// An end that is not quiesced is answered unavailable, and so is the
    /// owner's retry (row S7): a launch the launcher no longer tracks is
    /// ended again from its journal, never answered quiesced unseen.
    fn retry(root: &Path, gate: &Path) -> Outcome {
        // No end can show quiescence: it never reaches enough clean scans.
        let never = EndPolicy {
            deadline: Duration::from_millis(500),
            clean_scans_required: u32::MAX,
            sweep_deadline: Duration::ZERO,
            ..EndPolicy::default()
        };
        let mut r = rig_with(root, gate, &["hang"], false, never)?;
        r.self_test()?;
        let params = r.launcher.reserve(S, I, &[]).map_err(|e| e.0)?;
        r.launcher
            .launch(S, I, &params, &issued(), &BTreeSet::new(), no_text());
        let io = match r.next()? {
            Report::Launched(_, _, io) => io,
            other => return Err(format!("expected launched, got {other:?}")),
        };
        let mut line = String::new();
        BufReader::new(io.stdout)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        let mut outcomes = Vec::new();
        for _ in 0..2 {
            r.launcher.stop(S, I);
            match r.next()? {
                Report::Contained(_, _, o @ ContainOutcome::Unavailable(_)) => outcomes.push(o),
                other => return Err(format!("expected unavailable, got {other:?}")),
            }
        }
        // A launch that never ran is still quiesced at once.
        r.launcher.stop(S, InstanceNo(7));
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("never launched: expected quiesced, got {other:?}")),
        }
        Ok(format!("end and retry: {outcomes:?}"))
    }

    /// Open, talk, stop: the program runs contained, reaches only its relay,
    /// and the stop is answered quiesced on a worker thread.
    fn session(root: &Path, gate: &Path) -> Outcome {
        let other = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let other_port = other
            .local_addr()
            .map_err(|e| e.to_string())?
            .port()
            .to_string();
        let mut r = rig(root, gate, &["echo", &other_port], false)?;
        r.self_test()?;
        let params = r.launcher.reserve(S, I, &[]).map_err(|e| e.0)?;
        let port = params.reservation.clone().ok_or("no reservation")?;
        r.launcher
            .launch(S, I, &params, &issued(), &BTreeSet::new(), no_text());
        let io = match r.next()? {
            Report::Launched(s, i, io) if (s, i) == (S, I) => io,
            other => return Err(format!("expected launched, got {other:?}")),
        };
        let SessionIo {
            mut stdin,
            stdout,
            pid,
        } = io;
        writeln!(stdin, "hello").map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(stdout)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        let expect = format!(
            "got=hello status=200 replied=true relay=ok other=err{} wrote=true",
            libc::EPERM
        );
        if line.trim() != expect {
            return Err(format!("session said {line:?}, expected {expect:?}"));
        }
        if !r.launcher.work_dir(S).join("witness").exists() {
            return Err("the program did not run in the session's working directory".into());
        }
        r.launcher.stop(S, I);
        match r.next()? {
            Report::Contained(s, i, ContainOutcome::Quiesced) if (s, i) == (S, I) => {}
            other => return Err(format!("expected quiesced, got {other:?}")),
        }
        if alive(pid) {
            return Err(format!("pid {pid} still alive after quiescence"));
        }
        r.launcher.cleanup(S, I).map_err(|e| e.0)?;
        r.launcher.release(&params);
        if r.wrong_threads() != 0 {
            return Err("a report was made on the backend's calling thread".into());
        }
        drop(stdin);
        Ok(format!("relay port {port}; {}", line.trim()))
    }

    /// The grant's write roots reach containment: the session writes in a
    /// granted root, and not in a sibling that was not granted. A root not
    /// in its resolved form fails the launch.
    fn grant_roots(root: &Path, gate: &Path) -> Outcome {
        let granted = root.join("granted");
        let other = root.join("not-granted");
        for d in [&granted, &other] {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let resolve = |p: &Path| {
            std::fs::canonicalize(p)
                .map_err(|e| e.to_string())
                .map(|p| p.display().to_string())
        };
        let (g, o) = (resolve(&granted)?, resolve(&other)?);
        let mut r = rig(root, gate, &["write", &g, &o], false)?;
        r.self_test()?;
        let params = r.launcher.reserve(S, I, &[]).map_err(|e| e.0)?;
        r.launcher.launch(
            S,
            I,
            &params,
            &issued(),
            &BTreeSet::from([g.clone()]),
            no_text(),
        );
        let io = match r.next()? {
            Report::Launched(_, _, io) => io,
            other => return Err(format!("expected launched, got {other:?}")),
        };
        let mut line = String::new();
        BufReader::new(io.stdout)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if line.trim() != "granted=true other=false" {
            return Err(format!("session said {line:?}"));
        }
        r.launcher.stop(S, I);
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("expected quiesced, got {other:?}")),
        }
        r.launcher.cleanup(S, I).map_err(|e| e.0)?;
        r.launcher.release(&params);
        drop(io.stdin);

        // Named through a symlink: refused before anything starts.
        let link = root.join("granted-link");
        std::os::unix::fs::symlink(&granted, &link).map_err(|e| e.to_string())?;
        let i2 = InstanceNo(2);
        let params2 = r.launcher.reserve(S, i2, &[]).map_err(|e| e.0)?;
        let unresolved = BTreeSet::from([link.display().to_string()]);
        r.launcher
            .launch(S, i2, &params2, &issued(), &unresolved, no_text());
        match r.next()? {
            Report::Failed(s, i, why) if (s, i) == (S, i2) && why.contains("not resolved") => {}
            other => {
                return Err(format!(
                    "unresolved root: expected launch_failed, got {other:?}"
                ));
            }
        }
        r.launcher.stop(S, i2);
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("unresolved root: expected quiesced, got {other:?}")),
        }
        r.launcher.cleanup(S, i2).map_err(|e| e.0)?;
        r.launcher.release(&params2);
        Ok(format!("{g} writable, {o} not, a symlinked root refused"))
    }

    /// One launch of the `cwd` helper with `roots` granted and the
    /// instructions `told` names: its line, after the launch is stopped
    /// quiesced, cleaned up and released.
    fn cwd_launch(r: &mut Rig, i: InstanceNo, roots: &[&str], told: Digest) -> Outcome {
        let params = r.launcher.reserve(S, i, &[]).map_err(|e| e.0)?;
        let roots: BTreeSet<String> = roots.iter().map(|s| s.to_string()).collect();
        r.launcher.launch(S, i, &params, &issued(), &roots, told);
        let io = match r.next()? {
            Report::Launched(s, n, io) if (s, n) == (S, i) => io,
            other => return Err(format!("expected launched, got {other:?}")),
        };
        let mut line = String::new();
        BufReader::new(io.stdout)
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        r.launcher.stop(S, i);
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("expected quiesced, got {other:?}")),
        }
        r.launcher.cleanup(S, i).map_err(|e| e.0)?;
        r.launcher.release(&params);
        drop(io.stdin);
        Ok(line.trim().to_owned())
    }

    /// The harness starts in the session's working copy, the one grant root
    /// holding `.git`, and reads a file there by a relative path under the
    /// profile. The roots are unchanged: the session's own work
    /// directory stays writable. With no working copy among the roots, or
    /// several, it starts in its own work directory, and several are
    /// reported. It is given the instructions whose digest its open named,
    /// and none otherwise; a launch whose digest has no text fails, and
    /// nothing runs.
    fn working_copy(root: &Path, gate: &Path) -> Outcome {
        let resolve = |p: &Path| {
            std::fs::canonicalize(p)
                .map_err(|e| e.to_string())
                .map(|p| p.display().to_string())
        };
        let mk = |name: &str, copy: bool| -> Result<String, String> {
            let d = root.join(name);
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
            if copy {
                std::fs::create_dir_all(d.join(".git")).map_err(|e| e.to_string())?;
                std::fs::write(d.join(REPO_FILE), format!("file-of-{name}\n"))
                    .map_err(|e| e.to_string())?;
            }
            resolve(&d)
        };
        let (copy, exchange, second) = (
            mk("copy", true)?,
            mk("exchange", false)?,
            mk("second", true)?,
        );
        // The launcher resolves its root (`root/launcher`), so the session's
        // own work directory is named in resolved form.
        let work = Path::new(&resolve(root)?)
            .join("launcher")
            .join("sessions")
            .join(S.0.to_string())
            .join("work")
            .display()
            .to_string();
        let mut r = rig(root, gate, &["cwd", &work], false)?;
        r.self_test()?;

        let line = cwd_launch(
            &mut r,
            I,
            &[copy.as_str(), exchange.as_str()],
            Digest::of(TOLD.as_bytes()),
        )?;
        let expect = format!("cwd={copy} file=file-of-copy wrote=true own=true told=true");
        if line != expect {
            return Err(format!(
                "working copy: session said {line:?}, expected {expect:?}"
            ));
        }
        if !Path::new(&copy).join("witness").exists() {
            return Err("the program did not write in the working copy it started in".into());
        }

        let line = cwd_launch(&mut r, InstanceNo(2), &[exchange.as_str()], no_text())?;
        let expect = format!("cwd={work} file=none wrote=true own=true told=false");
        if line != expect {
            return Err(format!(
                "no working copy: session said {line:?}, expected {expect:?}"
            ));
        }
        if r.diagnostics()
            .iter()
            .any(|d| d.code == "workspace_undecided" || d.code == "launch_failed")
        {
            return Err(format!("reported too early: {:?}", r.diagnostics()));
        }

        let line = cwd_launch(
            &mut r,
            InstanceNo(3),
            &[copy.as_str(), second.as_str()],
            no_text(),
        )?;
        let expect = format!("cwd={work} file=none wrote=true own=true told=false");
        if line != expect {
            return Err(format!(
                "two working copies: session said {line:?}, expected {expect:?}"
            ));
        }
        if !r
            .diagnostics()
            .iter()
            .any(|d| d.code == "workspace_undecided" && d.session == Some(S))
        {
            return Err(format!(
                "two working copies not reported: {:?}",
                r.diagnostics()
            ));
        }

        let (i, unknown) = (InstanceNo(4), Digest::of(b"no text has this digest"));
        let params = r.launcher.reserve(S, i, &[]).map_err(|e| e.0)?;
        let roots = BTreeSet::from([exchange]);
        r.launcher.launch(S, i, &params, &issued(), &roots, unknown);
        match r.next()? {
            Report::Failed(s, n, why)
                if (s, n) == (S, i) && why.contains("no text has that digest") => {}
            other => return Err(format!("expected a failed launch, got {other:?}")),
        }
        r.launcher.stop(S, i);
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("expected quiesced, got {other:?}")),
        }
        r.launcher.cleanup(S, i).map_err(|e| e.0)?;
        r.launcher.release(&params);
        Ok(format!("started in {copy}; in {work} with none or two"))
    }

    /// A stop for a launch that never ran is answered quiesced; a failed
    /// launch is reported, then answered by its stop.
    fn failures(root: &Path, gate: &Path) -> Outcome {
        let mut r = rig(root, gate, &["echo"], true)?;
        r.self_test()?;
        let params = r.launcher.reserve(S, I, &[]).map_err(|e| e.0)?;
        r.launcher.stop(S, I);
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("never launched: expected quiesced, got {other:?}")),
        }
        let i2 = InstanceNo(2);
        let params2 = r.launcher.reserve(S, i2, &[]).map_err(|e| e.0)?;
        r.launcher
            .launch(S, i2, &params2, &issued(), &BTreeSet::new(), no_text());
        match r.next()? {
            Report::Failed(s, i, why)
                if (s, i) == (S, i2) && why.contains("refused by the test") => {}
            other => return Err(format!("expected launch_failed, got {other:?}")),
        }
        r.launcher.stop(S, i2);
        match r.next()? {
            Report::Contained(_, _, ContainOutcome::Quiesced) => {}
            other => return Err(format!("failed launch: expected quiesced, got {other:?}")),
        }
        // Row S5's clean-up of launches that never recorded an intent leaves
        // containment's journal without a stray record.
        r.launcher.cleanup(S, I).map_err(|e| e.0)?;
        r.launcher.cleanup(S, i2).map_err(|e| e.0)?;
        r.launcher.release(&params);
        r.launcher.release(&params2);
        let journal = root.join("launcher").join("journal").join("launches.jsonl");
        let text = std::fs::read_to_string(&journal).map_err(|e| e.to_string())?;
        if !text.trim().is_empty() {
            return Err(format!(
                "journal records for launches that never ran: {text}"
            ));
        }
        Ok("never-launched and failed launches answered".into())
    }

    /// A launcher that dies with a session running: the next one's start
    /// ends what was left, child included, and answers the kernel's
    /// recovery for that launch quiesced.
    fn recovery(root: &Path, gate: &Path) -> Outcome {
        let pids;
        let params;
        {
            let mut r = rig(root, gate, &["hang"], false)?;
            r.self_test()?;
            params = r.launcher.reserve(S, I, &[]).map_err(|e| e.0)?;
            r.launcher
                .launch(S, I, &params, &issued(), &BTreeSet::new(), no_text());
            let io = match r.next()? {
                Report::Launched(_, _, io) => io,
                other => return Err(format!("expected launched, got {other:?}")),
            };
            let mut line = String::new();
            let mut out = BufReader::new(io.stdout);
            out.read_line(&mut line).map_err(|e| e.to_string())?;
            if line.trim() != "ready" {
                return Err(format!("hang helper said {line:?}"));
            }
            let child: i32 = std::fs::read_to_string(r.launcher.work_dir(S).join(CHILD_PID))
                .map_err(|e| e.to_string())?
                .trim()
                .parse()
                .map_err(|e| format!("child pid: {e}"))?;
            pids = (io.pid, child);
            // The launcher goes away without stopping anything, as a crashed
            // kernel would.
        }
        if !alive(pids.0) || !alive(pids.1) {
            return Err("the session did not outlive its launcher".into());
        }
        let mut r = rig(root, gate, &["hang"], false)?;
        let reservation = params.reservation.clone().into_iter().collect::<Vec<_>>();
        let report = r.launcher.self_test(&reservation);
        if !report.passed {
            return Err(format!("self-test after restart: {report:?}"));
        }
        let outcome = r.launcher.recover(S, I, &params);
        if outcome != ContainOutcome::Quiesced {
            return Err(format!("recovery: {outcome:?}; {:?}", r.diagnostics()));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(pids.1) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        if alive(pids.1) {
            return Err(format!("child {} survived recovery", pids.1));
        }
        if r.launcher.recover(SessionId(9), I, &params) != ContainOutcome::Quiesced {
            return Err("an unknown launch is not quiesced".into());
        }
        r.launcher.cleanup(S, I).map_err(|e| e.0)?;
        r.launcher.release(&params);
        Ok(format!(
            "program {} and child {} ended by recovery",
            pids.0, pids.1
        ))
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg = format!("this process cannot apply a profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL contained preconditions: {msg}");
                    return 1;
                }
                println!("SKIP contained launcher tests: {msg}");
                return 0;
            }
        }
        let gate = match gate() {
            Ok(g) => g,
            Err(e) => {
                println!("FAIL contained preconditions: {e}");
                return 1;
            }
        };
        let base = std::env::temp_dir().join(format!("mitzo-launcher-{}", std::process::id()));
        type Row<'a> = (&'a str, fn(&Path, &Path) -> Outcome);
        let rows: Vec<Row> = vec![
            ("the real self-test admits launches", self_test),
            ("the grant's write roots, and no others", grant_roots),
            (
                "the harness starts in the session's working copy",
                working_copy,
            ),
            ("a contained session through its relay", session),
            ("never-launched and failed launches", failures),
            ("recovery ends a crashed launcher's session", recovery),
            ("a retry after an unavailable end is not quiesced", retry),
        ];
        let mut failed = 0;
        for (i, (name, f)) in rows.iter().enumerate() {
            let root = base.join(i.to_string());
            if let Err(e) = std::fs::create_dir_all(&root) {
                println!("FAIL {name}: root: {e}");
                failed += 1;
                continue;
            }
            match f(&root, &gate) {
                Ok(s) => println!("ok   {name}: {s}"),
                Err(e) => {
                    println!("FAIL {name}: {e}");
                    failed += 1;
                }
            }
        }
        let _removed = std::fs::remove_dir_all(&base);
        i32::from(failed > 0)
    }
}
