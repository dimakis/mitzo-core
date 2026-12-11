//! Claude Code completes one turn as a contained session, through the relay.
//!
//! `cargo run -p mitzo-session-harness --example claude_turn -- --claude PATH [--allow-model ID]...`
//!
//! Runs `claude -p` with [`run_session`]: the gated launch under the generated
//! version 1 profile, the model relay (with the recorded Claude Code request
//! profile) in front of a stub provider, and an always-quiesced end. No model
//! is called. Run from an ordinary macOS terminal (see
//! `crates/containment/scripts/claude-turn-terminal.sh`); an agent's own
//! sandbox cannot apply a profile.
#![allow(unsafe_code)] // waitpid on the nohup observation's own child.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("claude_turn runs only on macOS");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(mac::run());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use mitzo_containment::journal::FileJournal;
    use mitzo_containment::macos::{
        ApplyMode, Containment, LaunchRequest, SelfTestConfig, StdioSpec, self_is_sandboxed,
        self_test,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::profile::AgentProfile;
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::{EndOutcome, EndPolicy};
    use mitzo_relay::{Outcome, RequestPolicy, policy};
    use mitzo_session_harness::{End, Exit, SessionSpec, messages_responder, run_session};

    const REPLY: &str = "mitzo-containment-turn-ok";
    const MODEL: &str = "claude-haiku-5-5";

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        let Some(claude) = args
            .iter()
            .position(|a| a == "--claude")
            .and_then(|i| args.get(i + 1))
        else {
            eprintln!("usage: claude_turn --claude PATH [--allow-model ID]...");
            return 2;
        };
        let mut models = vec![MODEL.to_string()];
        for w in args.windows(2) {
            if w[0] == "--allow-model" {
                models.push(w[1].clone());
            }
        }
        if !matches!(self_is_sandboxed(), Ok(false)) {
            println!("FAIL: this process is sandboxed and cannot apply a profile");
            return 1;
        }
        let claude = match fs::canonicalize(claude) {
            Ok(p) => p,
            Err(e) => {
                println!("FAIL: {claude}: {e}");
                return 1;
            }
        };
        // Examples build into target/<profile>/examples/, the gate into target/<profile>/.
        // Both paths are resolved: Seatbelt matches resolved paths, and the
        // nohup observation below builds its profile from them directly.
        let Some(gate) = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.parent()?.join("mitzo-containment-gate")))
            .and_then(|g| fs::canonicalize(g).ok())
        else {
            println!(
                "FAIL: gate binary not found; run `cargo build -p mitzo-containment --bins` first"
            );
            return 1;
        };
        // On macOS the temporary directory is under /var, a symlink to /private/var.
        let root = std::env::temp_dir().join(format!("mitzo-claude-turn-{}", std::process::id()));
        let root = match fs::create_dir_all(&root).and_then(|()| fs::canonicalize(&root)) {
            Ok(r) => r,
            Err(e) => {
                println!("FAIL: work root: {e}");
                return 1;
            }
        };

        let model_refs: Vec<&str> = models.iter().map(String::as_str).collect();
        let request_policy = RequestPolicy::new(&model_refs).apply(&policy::CLAUDE_CODE_2_1_322);
        let mut spec = SessionSpec::new(
            "claude-turn",
            vec![
                claude.display().to_string(),
                "-p".into(),
                "Reply with exactly the stub's text.".into(),
                "--model".into(),
                MODEL.into(),
                "--output-format".into(),
                "text".into(),
            ],
            &root,
            &gate,
            request_policy,
            messages_responder(REPLY),
        );
        spec.budget = 64;
        spec.env = [
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
            ("DISABLE_AUTOUPDATER", "1"),
            ("DISABLE_TELEMETRY", "1"),
            ("DISABLE_ERROR_REPORTING", "1"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let report = match run_session(spec) {
            Ok(r) => r,
            Err(e) => {
                println!("FAIL: {e}");
                let _ = fs::remove_dir_all(&root);
                return 1;
            }
        };
        let refused: Vec<String> = report
            .relay_log
            .iter()
            .filter(|r| r.outcome != Outcome::Forwarded)
            .map(|r| format!("{} {} {}", r.path, r.status, r.outcome.code()))
            .collect();
        println!("claude: {}", claude.display());
        println!(
            "relay policy: {} with models {models:?}",
            policy::CLAUDE_CODE_2_1_322.name
        );
        println!("stub requests answered: {}", report.upstream.len());
        println!(
            "relay forwarded: {}; refused: {refused:?}",
            report.relay_forwarded
        );
        println!(
            "claude exit status: {}",
            match report.exit {
                Exit::Code(c) => format!("Some({c})"),
                Exit::Signal(s) => format!("signal {s}"),
                Exit::TimedOut => "None (still running after 120 s)".into(),
                Exit::Running => "None (still running when the session ended)".into(),
                Exit::NotStarted => "not started".into(),
            }
        );
        println!("claude stdout: {:?}", report.stdout.text().trim());
        if !report.stderr.bytes.is_empty() {
            println!("claude stderr: {:?}", report.stderr.text().trim());
        }
        println!(
            "session end: {}",
            match &report.end {
                End::Quiesced {
                    rounds,
                    killed,
                    sweep_signals,
                } => format!(
                    "quiesced in {rounds} rounds, killed {killed}, escalation signals {sweep_signals}"
                ),
                End::Unavailable { reason } => format!("UNAVAILABLE {reason}"),
                End::NotRecorded { quiesced, error } =>
                    format!("not recorded (quiesced={quiesced}): {error}"),
                End::LaunchFailed { error, .. } => format!("launch failed: {error}"),
            }
        );
        nohup_with_tty(&root, &gate);
        let pass = report.exit == Exit::Code(0)
            && report.stdout.text().contains(REPLY)
            && !report.upstream.is_empty()
            && matches!(report.end, End::Quiesced { .. });
        println!(
            "{}: Claude Code {} a turn under the generated version 1 profile, through the relay",
            if pass { "PASS" } else { "FAIL" },
            if pass {
                "completed"
            } else {
                "did not complete"
            }
        );
        let _ = fs::remove_dir_all(&root);
        if pass { 0 } else { 1 }
    }

    /// Observation, not a pass condition: does `/usr/bin/nohup` run its payload
    /// under the version 1 profile when the session has a real terminal? CI has
    /// no terminal, so there it exits 127 ("can't detach from console"). The
    /// same command also runs unsandboxed as a control.
    fn tty_io() -> std::io::Result<fs::File> {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
    }

    fn nohup_with_tty(root: &Path, gate: &Path) {
        if let Err(e) = tty_io() {
            println!("nohup with a terminal: skipped, no controlling terminal ({e})");
            return;
        }
        let tty = || tty_io().map_err(|e| format!("cannot open /dev/tty: {e}"));
        let base = root.join("nohup-session");
        for d in ["work", "tmp"] {
            if fs::create_dir_all(base.join(d)).is_err() {
                println!("nohup with a terminal: could not create session directories");
                return;
            }
        }
        let (Ok(journal), Ok(markers)) = (
            FileJournal::open(root.join("nohup-journal")),
            MarkerStore::open(root.join("nohup-markers")),
        ) else {
            println!("nohup with a terminal: could not open the journal or markers");
            return;
        };
        let mut c = Containment::new(
            journal,
            markers,
            PathBuf::from(gate),
            vec![root.join("nohup-journal")],
            ApplyMode::SandboxExec,
            EndPolicy::default(),
        );
        // Like any kernel: no launch before the self-test passes.
        let report = self_test(&SelfTestConfig {
            work_dir: root.join("nohup-selftest"),
            gate: PathBuf::from(gate),
            mode: ApplyMode::SandboxExec,
            policy: EndPolicy::default(),
        });
        let admitted = match report.proof() {
            Some(p) => c.admit(p).map_err(|e| e.to_string()),
            None => Err(format!("self-test failed: {:?}", report.checks)),
        };
        if let Err(e) = admitted {
            println!("nohup with a terminal: not admitted: {e}");
            return;
        }
        let witness = base.join("work").join("nohup-ran");
        // The launch adds the setid denials and the protected paths.
        let profile = AgentProfile {
            tag: "mitzo-nohup-tty".into(),
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![base.clone()],
            write_roots: vec![base.join("work")],
            session_tmp: base.join("tmp"),
            ..AgentProfile::default()
        };
        let mut env = profile.session_env();
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
        let (t0, t1, t2) = match (tty(), tty(), tty()) {
            (Ok(a), Ok(b), Ok(c)) => (a, b, c),
            (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => {
                println!("nohup with a terminal: skipped, {e}");
                return;
            }
        };
        let req = LaunchRequest {
            session: SessionId::new("nohup-tty").expect("valid id"),
            profile,
            argv: vec![
                "/usr/bin/nohup".into(),
                "/usr/bin/touch".into(),
                witness.display().to_string(),
            ],
            env,
            cwd: Some(base.join("work")),
            // The controlling terminal, opened explicitly for every descriptor:
            // inherited stdout and stderr may be a pipe (for example `| tee`).
            stdio: [
                StdioSpec::Fd(t0.into()),
                StdioSpec::Fd(t1.into()),
                StdioSpec::Fd(t2.into()),
            ],
            ready_timeout: Duration::from_secs(10),
        };
        let s = match c.launch(req) {
            Ok(s) => s,
            Err(e) => {
                println!("nohup with a terminal: launch failed: {e}");
                return;
            }
        };
        let pid = s.root().pid;
        let mut status = None;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            let mut st = 0;
            // SAFETY: pid is this process's own child (the gate exec'd nohup).
            if unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) } == pid {
                status = Some(st);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let ended = c.end(s);
        let rc = status.map(|st| {
            if libc::WIFEXITED(st) {
                libc::WEXITSTATUS(st)
            } else {
                -1
            }
        });
        let control_witness = base.join("control-ran");
        // Same terminal on every descriptor, and the session's directory as the
        // working directory, so nohup cannot leave nohup.out in the checkout.
        let control = (|| -> std::io::Result<std::process::ExitStatus> {
            std::process::Command::new("/usr/bin/nohup")
                .arg("/usr/bin/touch")
                .arg(&control_witness)
                .current_dir(&base)
                .stdin(tty_io()?)
                .stdout(tty_io()?)
                .stderr(tty_io()?)
                .status()
        })()
        .map(|s| format!("rc={:?} payload ran={}", s.code(), control_witness.exists()))
        .unwrap_or_else(|e| format!("could not run: {e}"));
        println!(
            "nohup with a terminal under the v1 profile: rc={rc:?} payload ran={}; session quiesced={}; unsandboxed control: {control}",
            witness.exists(),
            matches!(ended, Ok(EndOutcome::Quiesced(_)))
        );
    }
}
