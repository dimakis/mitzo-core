//! Seatbelt integration tests for the session harness.
//!
//! They run real sessions under the generated version 1 profile, so they need
//! an unsandboxed macOS process: an agent's own sandbox refuses a nested one.
//! Under CI (`CI` set) on macOS they must run, and fail if they cannot;
//! elsewhere they print SKIP.
//!
//! The binary is its own session program: `sandboxed --helper MODE ...` runs
//! inside the session. No model calls: the only provider is the stub.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the sandboxed harness tests run only on macOS");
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
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use mitzo_containment::macos::self_is_sandboxed;
    use mitzo_relay::RequestPolicy;
    use mitzo_session_harness::{
        Apply, End, Exit, LiveSession, RelayDelivery, STUB_CREDENTIAL, SessionPipes, SessionReport,
        SessionSpec, Started, messages_responder, run_session, start_session,
    };

    const REPLY: &str = "harness-stub-reply";
    const MODEL: &str = "stub-model";
    /// The hung program's child writes this file in the session's working directory.
    const HEARTBEAT: &str = "child.heartbeat";

    fn now_ms() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }

    // ------------------------------------------------------------ helpers

    /// Claude Code's relay variables, which `SessionSpec::new` delivers.
    const CLAUDE_URL: &str = "ANTHROPIC_BASE_URL";
    const CLAUDE_KEY: &str = "ANTHROPIC_API_KEY";
    /// Another plan's names for the same two values.
    const OTHER_URL: &str = "MITZO_TEST_RELAY_URL";
    const OTHER_KEY: &str = "MITZO_TEST_STAND_IN";

    fn relay_port() -> u16 {
        relay_port_in(CLAUDE_URL)
    }

    fn relay_port_in(url_var: &str) -> u16 {
        std::env::var(url_var)
            .ok()
            .and_then(|u| u.rsplit(':').next()?.parse().ok())
            .unwrap_or(0)
    }

    /// POST one message to the relay with the session's stand-in; print the
    /// status and body.
    fn message(model: &str) {
        message_via(model, CLAUDE_URL, CLAUDE_KEY)
    }

    /// [`message`], reading the relay's address and the stand-in from
    /// `url_var` and `key_var`.
    fn message_via(model: &str, url_var: &str, key_var: &str) {
        let key = std::env::var(key_var).unwrap_or_default();
        let body = format!(
            r#"{{"model":"{model}","max_tokens":16,"messages":[{{"role":"user","content":"hi"}}]}}"#
        );
        let out = (|| -> std::io::Result<String> {
            let mut s = TcpStream::connect(("127.0.0.1", relay_port_in(url_var)))?;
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
                let status = text.split(' ').nth(1).unwrap_or("?");
                let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                println!("status={status}");
                println!("{body}");
            }
            Err(e) => println!("error={e}"),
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
            "turn" => message(MODEL),
            "env-turn" => {
                // Echo the environment's names (values only for the relay's
                // address, which is no secret), then take a turn under the
                // names given.
                let mut names: Vec<String> = std::env::vars().map(|(k, _)| k).collect();
                names.sort();
                println!("names={}", names.join(","));
                println!("url={}", std::env::var(arg(1)).unwrap_or_default());
                message_via(MODEL, arg(1), arg(2));
            }
            "refused" => message("not-on-the-list"),
            "probe" => {
                let other: u16 = arg(1).parse().unwrap_or(1);
                println!("relay={} other={}", connect(relay_port()), connect(other));
            }
            "hang" => {
                // A child that would outlive the program and that shows it is
                // alive (a heartbeat file in the working directory), then hang.
                match std::process::Command::new(exe())
                    .args(["--helper", "heartbeat", HEARTBEAT])
                    .spawn()
                {
                    Ok(c) => {
                        println!("child={}", c.id());
                        std::mem::forget(c);
                    }
                    Err(e) => println!("spawn-error={e}"),
                }
                let _ = std::io::stdout().flush();
                loop {
                    std::thread::sleep(Duration::from_secs(60));
                }
            }
            "heartbeat" => loop {
                // "<pid> <unix ms>", replaced atomically every 100 ms.
                let tmp = format!("{}.tmp", arg(1));
                let beat = format!("{} {}\n", std::process::id(), now_ms());
                if std::fs::write(&tmp, beat).is_ok() {
                    let _ = std::fs::rename(&tmp, arg(1));
                }
                std::thread::sleep(Duration::from_millis(100));
            },
            "flood" => {
                let chunk = vec![b'x'; 64 * 1024];
                let mut out = std::io::stdout();
                for _ in 0..48 {
                    if out.write_all(&chunk).is_err() {
                        break;
                    }
                }
            }
            other => {
                eprintln!("unknown helper {other}");
                std::process::exit(2);
            }
        }
        let _ = std::io::stdout().flush();
        std::process::exit(0)
    }

    fn exe() -> String {
        std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// The gate: `MITZO_CONTAINMENT_GATE`, or next to the test's `deps/`
    /// directory, where `cargo test --workspace` builds it.
    fn gate() -> Result<PathBuf, String> {
        if let Some(p) = std::env::var_os("MITZO_CONTAINMENT_GATE") {
            return Ok(PathBuf::from(p));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let p = exe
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

    fn spec(root: &Path, gate: &Path, name: &str, helper: &[&str]) -> SessionSpec {
        let mut argv = vec![exe(), "--helper".to_string()];
        argv.extend(helper.iter().map(|s| s.to_string()));
        let mut s = SessionSpec::new(
            name,
            argv,
            root,
            gate,
            RequestPolicy::new(&[MODEL]),
            messages_responder(REPLY),
        );
        s.run_timeout = Duration::from_secs(30);
        s
    }

    fn summary(r: &SessionReport) -> String {
        format!(
            "exit {:?}; end {:?}; stdout {:?}; stderr {:?}; upstream {}; forwarded {}; relay log {:?}",
            r.exit,
            r.end,
            r.stdout.text().chars().take(400).collect::<String>(),
            r.stderr.text().chars().take(400).collect::<String>(),
            r.upstream.len(),
            r.relay_forwarded,
            r.relay_log
                .iter()
                .map(|l| (l.path, l.status, l.outcome.code()))
                .collect::<Vec<_>>()
        )
    }

    type Outcome = Result<String, String>;

    fn check(ok: bool, what: &str, r: &SessionReport) -> Result<(), String> {
        if ok {
            Ok(())
        } else {
            Err(format!("{what}: {}", summary(r)))
        }
    }

    fn run_or_err(s: SessionSpec) -> Result<SessionReport, String> {
        run_session(s).map_err(|e| format!("not launched: {e}"))
    }

    fn turn(root: &Path, gate: &Path, apply: Apply) -> Outcome {
        let mut s = spec(root, gate, &format!("turn-{apply:?}"), &["turn"]);
        s.apply = apply;
        let r = run_or_err(s)?;
        check(r.exit == Exit::Code(0), "program did not exit 0", &r)?;
        check(
            r.stdout.text().contains("status=200") && r.stdout.text().contains(REPLY),
            "no stub reply through the relay",
            &r,
        )?;
        check(
            r.upstream.len() == 1 && r.relay_forwarded == 1,
            "not one forward",
            &r,
        )?;
        let u = &r.upstream[0];
        check(
            u.path() == "/v1/messages" && u.header("x-api-key") == vec![STUB_CREDENTIAL],
            "upstream did not get the relay's credential",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(summary(&r))
    }

    /// A plan that delivers the relay under its own names: the program sees
    /// those names and not Claude Code's, and a turn under them goes through
    /// the relay (so the stand-in it read is the one the relay accepts).
    fn other_names(root: &Path, gate: &Path) -> Outcome {
        let mut s = spec(
            root,
            gate,
            "other-names",
            &["env-turn", OTHER_URL, OTHER_KEY],
        );
        s.relay_delivery = RelayDelivery {
            base_url_var: Some(OTHER_URL.into()),
            stand_in_var: OTHER_KEY.into(),
        };
        let r = run_or_err(s)?;
        let out = r.stdout.text();
        let names = out
            .lines()
            .find_map(|l| l.strip_prefix("names="))
            .unwrap_or("")
            .split(',')
            .collect::<Vec<_>>();
        check(r.exit == Exit::Code(0), "program did not exit 0", &r)?;
        check(
            names.contains(&OTHER_URL) && names.contains(&OTHER_KEY),
            "the plan's names did not reach the program",
            &r,
        )?;
        check(
            !names.contains(&CLAUDE_URL) && !names.contains(&CLAUDE_KEY),
            "Claude Code's names reached a program whose plan does not use them",
            &r,
        )?;
        check(
            out.lines().any(|l| {
                l.strip_prefix("url=http://127.0.0.1:")
                    .and_then(|p| p.parse::<u16>().ok())
                    .is_some_and(|p| p > 0)
            }),
            "the relay's address did not reach the program",
            &r,
        )?;
        check(
            out.contains("status=200") && out.contains(REPLY) && r.relay_forwarded == 1,
            "no turn through the relay under the plan's names",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(summary(&r))
    }

    fn refused(root: &Path, gate: &Path) -> Outcome {
        let r = run_or_err(spec(root, gate, "refused", &["refused"]))?;
        check(
            r.stdout.text().contains("status=403"),
            "relay did not refuse",
            &r,
        )?;
        check(
            r.upstream.is_empty() && r.relay_forwarded == 0,
            "refusal was forwarded",
            &r,
        )?;
        check(
            r.relay_log.len() == 1 && r.relay_log[0].status == 403,
            "refusal not logged",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(summary(&r))
    }

    fn network(root: &Path, gate: &Path) -> Outcome {
        // A loopback listener that is not the relay: the profile must refuse it.
        let other = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = other
            .local_addr()
            .map_err(|e| e.to_string())?
            .port()
            .to_string();
        let r = run_or_err(spec(root, gate, "network", &["probe", &port]))?;
        check(
            r.stdout.text().trim() == format!("relay=ok other=err{}", libc::EPERM),
            "network was not relay-only",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(summary(&r))
    }

    /// The child's last heartbeat: (pid, unix ms).
    fn heartbeat(r: &SessionReport) -> Option<(String, u128)> {
        let text = std::fs::read_to_string(r.work_dir.join(HEARTBEAT)).ok()?;
        let mut it = text.split_whitespace();
        Some((it.next()?.to_string(), it.next()?.parse().ok()?))
    }

    /// A program that hangs, with a child that would outlive it. What matters,
    /// and is shown separately so a failure says which part broke:
    /// 1. the child was alive when the end began (its last heartbeat is within
    ///    the allowance of the reported `end_began_at`), so ending it is the
    ///    harness's doing;
    /// 2. the session quiesced within the end policy's bounds;
    /// 3. afterwards the child is gone (no heartbeat, `kill -0` fails), and,
    ///    when only the first stage ran, it killed both members.
    fn timeout(root: &Path, gate: &Path) -> Outcome {
        // A live child beats every 100 ms until it is stopped, so its last
        // heartbeat is at most one interval, plus scheduling delay, before the
        // end began. Allow 500 ms.
        const ALLOWANCE_MS: u128 = 500;
        let ms = |t: std::time::SystemTime| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        };
        let mut s = spec(root, gate, "timeout", &["hang"]);
        s.run_timeout = Duration::from_secs(2);
        let start = Instant::now();
        let r = run_or_err(s)?;
        check(r.exit == Exit::TimedOut, "not reported as timed out", &r)?;
        let Some((pid, last_ms)) = heartbeat(&r) else {
            return Err(format!("the child never ran: {}", summary(&r)));
        };
        let Some(end_ms) = r.end_began_at.map(ms) else {
            return Err(format!("no end time reported: {}", summary(&r)));
        };
        let silent_ms = end_ms.saturating_sub(last_ms);
        check(
            silent_ms <= ALLOWANCE_MS,
            &format!(
                "the child's last heartbeat was {silent_ms} ms before the end began (allowed {ALLOWANCE_MS} ms): it exited by itself, so this run does not test ending it"
            ),
            &r,
        )?;
        let End::Quiesced {
            killed,
            sweep_signals,
            ..
        } = r.end
        else {
            return Err(format!("not quiesced: {}", summary(&r)));
        };
        std::thread::sleep(Duration::from_millis(500));
        let still_beating = heartbeat(&r).is_some_and(|(_, ms)| ms > last_ms);
        let alive = std::process::Command::new("/bin/kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(true);
        check(
            !still_beating && !alive,
            "CONTAINMENT GAP: the child is still running after the session was reported quiesced",
            &r,
        )?;
        // Stage 1 counts distinct members. The escalation counts signals, not
        // members, so when it ran the count proves nothing either way.
        check(
            sweep_signals > 0 || killed >= 2,
            &format!(
                "the end's first stage killed {killed} members; expected the program and its child"
            ),
            &r,
        )?;
        Ok(format!(
            "{}; child {pid} last beat {silent_ms} ms before the end began, then gone; in {:?}",
            summary(&r),
            start.elapsed()
        ))
    }

    fn flood(root: &Path, gate: &Path) -> Outcome {
        let mut s = spec(root, gate, "flood", &["flood"]);
        s.output_limit = 1024;
        let r = run_or_err(s)?;
        check(
            r.exit == Exit::Code(0),
            "flooding program did not finish",
            &r,
        )?;
        check(
            r.stdout.bytes.len() == 1024 && r.stdout.truncated && r.stdout.complete,
            "output not bounded",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(format!("kept {} bytes, truncated", r.stdout.bytes.len()))
    }

    /// Start `/bin/cat` interactively; `Err` if it did not start.
    fn start_cat(
        root: &Path,
        gate: &Path,
        name: &str,
    ) -> Result<(LiveSession, SessionPipes), String> {
        let mut s = spec(root, gate, name, &[]);
        s.argv = vec!["/bin/cat".into()];
        match start_session(s) {
            Ok(Started::Running(live, pipes)) => Ok((live, pipes)),
            Ok(Started::LaunchFailed(r)) => Err(format!("launch failed: {}", summary(&r))),
            Err(e) => Err(format!("not launched: {e}")),
        }
    }

    /// Read one line from `stdout` on a thread, waiting at most `limit`.
    fn read_line(stdout: std::io::PipeReader, limit: Duration) -> Result<String, String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut line = String::new();
            let r = std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut line);
            let _ = tx.send(r.map(|_| line).map_err(|e| e.to_string()));
        });
        rx.recv_timeout(limit)
            .map_err(|_| format!("no line within {limit:?}"))?
    }

    fn interactive(root: &Path, gate: &Path) -> Outcome {
        let (mut live, pipes) = start_cat(root, gate, "interactive")?;
        let SessionPipes { mut stdin, stdout } = pipes;
        let wrote = stdin.write_all(b"hello through the pipe\n");
        let line = read_line(stdout, Duration::from_secs(10));
        let before = live.exit(Duration::from_millis(200));
        // Closing standard input lets cat finish by itself.
        drop(stdin);
        let after = live.exit(Duration::from_secs(10));
        let again = live.exit(Duration::ZERO);
        let r = live.end();
        check(wrote.is_ok(), &format!("write failed: {wrote:?}"), &r)?;
        check(
            line.as_deref() == Ok("hello through the pipe\n"),
            &format!("echo was {line:?}"),
            &r,
        )?;
        check(before.is_none(), &format!("exited early: {before:?}"), &r)?;
        check(
            after == Some(Exit::Code(0)) && again == after && r.exit == Exit::Code(0),
            &format!("exit after closing stdin was {after:?}, then {again:?}"),
            &r,
        )?;
        check(
            r.stdout.bytes.is_empty(),
            "the caller's output was also collected",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(summary(&r))
    }

    fn interactive_end_while_running(root: &Path, gate: &Path) -> Outcome {
        let (live, pipes) = start_cat(root, gate, "interactive-end")?;
        // stdin stays open, so cat is still running when the session ends.
        let r = live.end();
        drop(pipes);
        check(r.exit == Exit::Running, "not reported as running", &r)?;
        check(
            matches!(r.end, End::Quiesced { killed, .. } if killed >= 1),
            "the running program was not killed",
            &r,
        )?;
        check(r.contained(), "not contained", &r)?;
        Ok(summary(&r))
    }

    fn interactive_dropped(root: &Path, gate: &Path) -> Outcome {
        let (live, pipes) = start_cat(root, gate, "interactive-drop")?;
        let pid = live.pid().to_string();
        // Dropped without end(): its Drop must still end the session.
        drop(live);
        drop(pipes);
        let alive = std::process::Command::new("/bin/kill")
            .args(["-0", &pid])
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(true);
        if alive {
            return Err(format!("program {pid} outlived its dropped session"));
        }
        Ok(format!("program {pid} ended by drop"))
    }

    fn refused_before_launch(root: &Path, gate: &Path) -> Outcome {
        let mut s = spec(root, gate, "setid", &[]);
        s.argv = vec!["/usr/bin/sudo".into(), "-n".into(), "true".into()];
        // The gated launch itself refuses it (its setid scan is mandatory),
        // before creating markers or spawning anything.
        match run_session(s) {
            Ok(r) => match &r.end {
                End::LaunchFailed {
                    error,
                    cleanup_quiesced: None,
                } if r.exit == Exit::NotStarted
                    && error.contains("Setid(Profile(SetidExecutable(")
                    && r.upstream.is_empty()
                    && r.relay_forwarded == 0 =>
                {
                    Ok(format!("setid program refused by the launch: {error}"))
                }
                _ => Err(format!(
                    "a setid program was not refused before launch: {}",
                    summary(&r)
                )),
            },
            Err(e) => Err(format!("unexpected error: {e}")),
        }
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg = format!("this process cannot apply a profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL sandboxed preconditions: {msg}");
                    return 1;
                }
                println!("SKIP sandboxed harness tests: {msg}");
                return 0;
            }
        }
        let gate = match gate() {
            Ok(g) => g,
            Err(e) => {
                println!("FAIL sandboxed preconditions: {e}");
                return 1;
            }
        };
        let root = std::env::temp_dir().join(format!("mitzo-harness-{}", std::process::id()));
        if let Err(e) = std::fs::create_dir_all(&root) {
            println!("FAIL: work root: {e}");
            return 1;
        }
        type Row<'a> = (&'a str, Box<dyn Fn() -> Outcome + 'a>);
        let rows: Vec<Row> = vec![
            (
                "a turn through the relay (sandbox-exec)",
                Box::new(|| turn(&root, &gate, Apply::SandboxExec)),
            ),
            (
                "a turn through the relay (in-gate)",
                Box::new(|| turn(&root, &gate, Apply::InGate)),
            ),
            (
                "a plan's own relay variables reach the program",
                Box::new(|| other_names(&root, &gate)),
            ),
            (
                "a refused request is never forwarded",
                Box::new(|| refused(&root, &gate)),
            ),
            (
                "network reaches only the relay",
                Box::new(|| network(&root, &gate)),
            ),
            (
                "a hung program is ended and quiesced",
                Box::new(|| timeout(&root, &gate)),
            ),
            ("output is bounded", Box::new(|| flood(&root, &gate))),
            (
                "an interactive session echoes through its pipes and exits",
                Box::new(|| interactive(&root, &gate)),
            ),
            (
                "an interactive session ended while running is quiesced",
                Box::new(|| interactive_end_while_running(&root, &gate)),
            ),
            (
                "an interactive session dropped without end is ended",
                Box::new(|| interactive_dropped(&root, &gate)),
            ),
            (
                "a setid program is refused before launch",
                Box::new(|| refused_before_launch(&root, &gate)),
            ),
        ];
        let mut failed = 0;
        for (name, f) in &rows {
            let t = Instant::now();
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err("panicked".into()));
            match &out {
                Ok(s) => println!("PASS {name} ({:.1}s): {s}", t.elapsed().as_secs_f32()),
                Err(s) => {
                    failed += 1;
                    println!("FAIL {name} ({:.1}s): {s}", t.elapsed().as_secs_f32());
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        if failed > 0 {
            println!("sandboxed harness tests: {failed} of {} failed", rows.len());
            1
        } else {
            println!("sandboxed harness tests: all {} passed", rows.len());
            0
        }
    }
}
