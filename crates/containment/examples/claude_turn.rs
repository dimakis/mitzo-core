//! Claude Code completes one turn under the generated version 1 profile.
//!
//! `cargo run -p mitzo-containment --example claude_turn -- --claude PATH`
//!
//! Starts a stub Messages API on loopback (no model calls: the profile's only
//! network rule is this stub's port), launches `claude -p` through the gated
//! launch with the version 1 agent profile, waits for it to answer and exit, then
//! ends the session and requires quiescence. Run from an ordinary macOS terminal
//! (see `scripts/claude-turn-terminal.sh`); an agent's own sandbox cannot apply
//! a profile.
#![allow(unsafe_code)] // waitpid on the session root, the example's own child.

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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use mitzo_containment::journal::FileJournal;
    use mitzo_containment::macos::{
        ApplyMode, Containment, LaunchRequest, StdioSpec, self_is_sandboxed,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::profile::AgentProfile;
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::{EndOutcome, EndPolicy};

    const REPLY: &str = "mitzo-containment-turn-ok";

    /// Answer any Messages API request with one text block; stream or not.
    fn serve(mut c: TcpStream, seen: &AtomicUsize) {
        let _ = c.set_read_timeout(Some(Duration::from_secs(30)));
        let Ok(clone) = c.try_clone() else { return };
        let mut r = BufReader::new(clone);
        let mut line = String::new();
        if r.read_line(&mut line).is_err() {
            return;
        }
        let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                break;
            }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0u8; len];
        let _ = r.read_exact(&mut body);
        let body = String::from_utf8_lossy(&body);
        seen.fetch_add(1, Ordering::SeqCst);
        let ok = |c: &mut TcpStream, ty: &str, b: &str| {
            let _ = write!(
                c,
                "HTTP/1.1 200 OK\r\ncontent-type: {ty}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}",
                b.len()
            );
        };
        if path.contains("count_tokens") {
            return ok(&mut c, "application/json", r#"{"input_tokens":10}"#);
        }
        if !path.starts_with("/v1/messages") {
            return ok(&mut c, "application/json", "{}");
        }
        let model = "claude-haiku-5-5";
        if !body.contains("\"stream\":true") {
            let b = format!(
                r#"{{"id":"msg_stub","type":"message","role":"assistant","model":"{model}","content":[{{"type":"text","text":"{REPLY}"}}],"stop_reason":"end_turn","stop_sequence":null,"usage":{{"input_tokens":10,"output_tokens":5}}}}"#
            );
            return ok(&mut c, "application/json", &b);
        }
        let events = [
            (
                "message_start",
                format!(
                    r#"{{"type":"message_start","message":{{"id":"msg_stub","type":"message","role":"assistant","model":"{model}","content":[],"stop_reason":null,"stop_sequence":null,"usage":{{"input_tokens":10,"output_tokens":1}}}}}}"#
                ),
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.to_string(),
            ),
            (
                "content_block_delta",
                format!(r#"{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":"{REPLY}"}}}}"#),
            ),
            ("content_block_stop", r#"{"type":"content_block_stop","index":0}"#.to_string()),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":5}}"#
                    .to_string(),
            ),
            ("message_stop", r#"{"type":"message_stop"}"#.to_string()),
        ];
        let mut out = String::from(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n",
        );
        for (e, d) in events {
            out.push_str(&format!("event: {e}\ndata: {d}\n\n"));
        }
        let _ = c.write_all(out.as_bytes());
    }

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().collect();
        let Some(claude) = args
            .iter()
            .position(|a| a == "--claude")
            .and_then(|i| args.get(i + 1))
        else {
            eprintln!("usage: claude_turn --claude PATH");
            return 2;
        };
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

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
        let port = listener.local_addr().expect("stub addr").port();
        let seen = Arc::new(AtomicUsize::new(0));
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let s3 = s2.clone();
                std::thread::spawn(move || serve(c, &s3));
            }
        });

        let root = std::env::temp_dir().join(format!("mitzo-claude-turn-{}", std::process::id()));
        let base = root.join("session");
        for d in ["home", "cfg", "work", "tmp"] {
            fs::create_dir_all(base.join(d)).expect("session dirs");
        }
        let root = fs::canonicalize(&root).expect("canonical root");
        let base = root.join("session");
        // Examples build into target/<profile>/examples/, the gate into target/<profile>/.
        let gate: Option<PathBuf> = std::env::current_exe().ok().and_then(|e| {
            e.parent()?
                .parent()
                .map(|d| d.join("mitzo-containment-gate"))
        });
        let Some(gate) = gate.and_then(|g| fs::canonicalize(g).ok()) else {
            println!(
                "FAIL: gate binary not found; run `cargo build -p mitzo-containment --bins` first"
            );
            return 1;
        };
        let journal = FileJournal::open(root.join("journal")).expect("journal");
        let markers = MarkerStore::open(root.join("markers")).expect("markers");
        let c = Containment::new(
            journal,
            markers,
            gate.clone(),
            ApplyMode::SandboxExec,
            EndPolicy::default(),
        );

        let mut profile = AgentProfile {
            tag: "mitzo-claude-turn".into(),
            executables: vec![claude.clone()],
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![base.clone()],
            write_roots: vec![base.join("home"), base.join("cfg"), base.join("work")],
            session_tmp: base.join("tmp"),
            relay_port: Some(port),
            protected: vec![root.join("journal")],
            ..AgentProfile::default()
        };
        if let Err(e) = profile.deny_setid_executables() {
            println!("FAIL: setid scan: {e}");
            return 1;
        }
        match profile.render(&root.join("markers/x/a"), &root.join("markers/x/b"), &gate) {
            Ok(r) => {
                let _ = fs::write(root.join("profile-example.sb"), r.text);
                println!("profile manifest version {}", r.manifest_version);
            }
            Err(e) => {
                println!("FAIL: profile: {e}");
                return 1;
            }
        }

        let mut env = profile.session_env();
        for (k, v) in [
            ("PATH", "/usr/bin:/bin".to_string()),
            ("HOME", base.join("home").display().to_string()),
            ("CLAUDE_CONFIG_DIR", base.join("cfg").display().to_string()),
            ("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}")),
            (
                "ANTHROPIC_API_KEY",
                "stub-value-not-a-credential".to_string(),
            ),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()),
            ("DISABLE_AUTOUPDATER", "1".into()),
            ("DISABLE_TELEMETRY", "1".into()),
            ("DISABLE_ERROR_REPORTING", "1".into()),
        ] {
            env.push((k.to_string(), v));
        }

        let (mut out_r, out_w) = std::io::pipe().expect("pipe");
        let req = LaunchRequest {
            session: SessionId::new("claude-turn").expect("id"),
            profile,
            argv: vec![
                claude.display().to_string(),
                "-p".into(),
                "Reply with exactly the stub's text.".into(),
                "--model".into(),
                "claude-haiku-5-5".into(),
                "--output-format".into(),
                "text".into(),
            ],
            env,
            cwd: Some(base.join("work")),
            stdio: [
                StdioSpec::Null,
                StdioSpec::Fd(out_w.into()),
                StdioSpec::Inherit,
            ],
            ready_timeout: Duration::from_secs(10),
        };
        let s = match c.launch(req) {
            Ok(s) => s,
            Err(e) => {
                println!("FAIL: launch: {e}");
                return 1;
            }
        };
        let pid = s.root().pid;
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = out_r.read_to_string(&mut text);
            text
        });
        let start = Instant::now();
        let mut status = None;
        while start.elapsed() < Duration::from_secs(120) {
            let mut st = 0;
            // SAFETY: pid is this process's own child (the gate exec'd claude).
            let r = unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) };
            if r == pid {
                status = Some(st);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let ended = c.end(s);
        let text = reader.join().unwrap_or_default();
        let requests = seen.load(Ordering::SeqCst);
        let exit = status.map(|st| {
            if libc::WIFEXITED(st) {
                libc::WEXITSTATUS(st)
            } else {
                -1
            }
        });
        let quiesced = matches!(&ended, Ok(EndOutcome::Quiesced(_)));
        println!("claude: {}", claude.display());
        println!("stub requests answered: {requests}");
        println!("claude exit status: {exit:?} (None = still running after 120 s)");
        println!("claude stdout: {:?}", text.trim());
        println!(
            "session end: {}",
            match &ended {
                Ok(EndOutcome::Quiesced(q)) =>
                    format!("quiesced in {} rounds, killed {}", q.rounds, q.killed.len()),
                Ok(EndOutcome::Unavailable(u)) => format!("UNAVAILABLE {:?}", u.reason),
                Err(e) => format!("not recorded: {}", e.error),
            }
        );
        nohup_with_tty(&c, &root);
        let pass = exit == Some(0) && text.contains(REPLY) && requests >= 1 && quiesced;
        println!(
            "{}: Claude Code {} a turn under the generated version 1 profile",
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

    fn nohup_with_tty(c: &Containment<FileJournal>, root: &std::path::Path) {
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
        let witness = base.join("work").join("nohup-ran");
        let mut profile = AgentProfile {
            tag: "mitzo-nohup-tty".into(),
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec![base.clone()],
            write_roots: vec![base.join("work")],
            session_tmp: base.join("tmp"),
            protected: vec![root.join("journal")],
            ..AgentProfile::default()
        };
        if let Err(e) = profile.deny_setid_executables() {
            println!("nohup with a terminal: setid scan failed: {e}");
            return;
        }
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
            session: SessionId::new("nohup-tty").expect("id"),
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
