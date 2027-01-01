//! The walking skeleton: a real contained session through the built
//! `mitzo-kerneld`, over its Unix socket, across a SIGKILL and restart.
//!
//! It runs the real containment self-test and real contained launches, so
//! it needs an unsandboxed macOS process: an agent's own sandbox refuses a
//! nested profile. Under CI (`CI` set) on macOS it must run, and fails if it
//! cannot; elsewhere it prints SKIP. Linux has no containment.
//!
//! No model is called. The harness is `mitzo-fake-claude` (or Claude Code
//! itself with `MITZO_CLAUDE_BIN`), and the relay's only upstream is the
//! session harness's TLS stub.
//!
//! 1. The owner enrols a model credential with `account enrol` (value on
//!    standard input) and a caller credential with `credential add`.
//! 2. `serve` starts with a `launcher` section; its self-test is the real
//!    one and passes.
//! 3. The owner opens a `claude-code` session and runs one turn. The
//!    manifest's digest that `serve` logged and `session.opening` recorded is
//!    the one built from `kerneld.json` by `mitzo_kerneld::installation`.
//! 4. The daemon is killed with SIGKILL and started again. The record is
//!    intact, a reader's cursor sees no gap and no duplicate, and the launch
//!    the kill left is recovered.
//! 5. A second turn reopens the session (row S8) and completes.
//! 6. A second session is opened with a working copy and the digest of the
//!    working-copy line, as the client opens a chat on a repository: its
//!    harness has the line, and the first session's has not. It is closed.
//! 7. The first session is closed: it quiesces, and no harness process is
//!    left.
//! 8. The credential's value is nowhere in the events, the journal or the
//!    daemon's standard error.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: real sessions need macOS containment");
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(mac::run());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command as Process, Stdio};
    use std::time::{Duration, Instant};

    use mitzo_client_events::{After, Cursor, LoggedEvent};
    use mitzo_client_transport::Client;
    use mitzo_client_transport::ids::{Digest, SessionId};
    use mitzo_client_transport::wire::{
        Admitted, CallerName, Command, CommandParams, CommandResult, Mode, ReadParams,
        SessionConfig,
    };
    use mitzo_containment::macos::self_is_sandboxed;
    use mitzo_crypto_provider::digest::sha256 as digest;
    use mitzo_kerneld::installation::FileConfig;
    use mitzo_kerneld::session::{WORKING_COPY_INSTRUCTIONS, manifest_line};
    use mitzo_session_harness::{STUB_CREDENTIAL, StubUpstream, messages_responder};

    const BIN: &str = env!("CARGO_BIN_EXE_mitzo-kerneld");
    const OWNER: &str = "owner";
    const ACCOUNT: &str = "smoke";
    const MODEL: &str = "claude-haiku-5-5";
    const WAIT: Duration = Duration::from_secs(60);

    type Outcome = Result<String, String>;

    /// The target directory the test runs from: `target/<profile>`.
    fn target_dir() -> Result<PathBuf, String> {
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .ok_or_else(|| "no target directory".into())
    }

    /// A binary named by `var`, or built next to the test.
    fn binary(var: &str, name: &str) -> Result<PathBuf, String> {
        if let Some(p) = std::env::var_os(var) {
            return Ok(PathBuf::from(p));
        }
        let p = target_dir()?.join(name);
        if p.exists() {
            Ok(p)
        } else {
            Err(format!(
                "{} not built; run `cargo test --workspace` or set {var}",
                p.display()
            ))
        }
    }

    fn sha256(path: &Path) -> Result<String, String> {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let hex: String = digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!("sha256:{hex}"))
    }

    /// A private directory under `/tmp`: a socket's path is bounded.
    fn private_dir(prefix: &str) -> Result<tempfile::TempDir, String> {
        let dir = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in("/tmp")
            .map_err(|e| e.to_string())?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        Ok(dir)
    }

    /// Runs the binary with `args` and `input` on standard input.
    fn cli(dir: &Path, args: &[&str], input: &str) -> Result<String, String> {
        let mut child = Process::new(BIN)
            .args(args)
            .arg("--data-dir")
            .arg(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(input.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        String::from_utf8(out.stdout).map_err(|e| e.to_string())
    }

    /// A running `mitzo-kerneld serve`, its standard error kept in a file.
    struct Served {
        child: Child,
    }

    impl Served {
        fn start(dir: &Path, stderr: &Path) -> Result<Self, String> {
            let log = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(stderr)
                .map_err(|e| e.to_string())?;
            let child = Process::new(BIN)
                .args(["serve", "--data-dir"])
                .arg(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .map_err(|e| e.to_string())?;
            let mut served = Self { child };
            let socket = dir.join("kernel.sock");
            let deadline = Instant::now() + WAIT;
            loop {
                if let Some(status) = served.child.try_wait().map_err(|e| e.to_string())? {
                    return Err(format!(
                        "serve exited {status}: {}",
                        fs::read_to_string(stderr).unwrap_or_default()
                    ));
                }
                if UnixStream::connect(&socket).is_ok() {
                    return Ok(served);
                }
                if Instant::now() > deadline {
                    return Err(format!("not listening after {WAIT:?}"));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }

        /// SIGKILL: a crash, with nothing written on the way out.
        fn kill(mut self) -> Result<(), String> {
            self.child.kill().map_err(|e| e.to_string())?;
            self.child.wait().map_err(|e| e.to_string())?;
            Ok(())
        }
    }

    impl Drop for Served {
        fn drop(&mut self) {
            let _gone = self.child.kill();
            let _reaped = self.child.wait();
        }
    }

    /// One owner connection.
    struct Owner {
        client: Client,
        generation: u64,
        next: u32,
    }

    impl Owner {
        fn connect(dir: &Path, secret: &str) -> Result<Self, String> {
            let client = Client::connect(&dir.join("kernel.sock")).map_err(|e| format!("{e:?}"))?;
            let ok = client
                .authenticate(CallerName::Owner, secret)
                .map_err(|e| format!("{e:?}"))?;
            Ok(Self {
                client,
                generation: ok.generation,
                next: 0,
            })
        }

        fn command(&mut self, tag: &str, command: Command) -> Result<CommandResult, String> {
            self.next += 1;
            let params = CommandParams {
                id: format!("{tag}-{}", self.next)
                    .parse()
                    .map_err(|e| format!("{e:?}"))?,
                owner: OWNER.parse().map_err(|e| format!("{e:?}"))?,
                generation: self.generation,
                command,
            };
            self.client
                .command(&params)
                .map_err(|e| format!("{tag}: {e:?}"))
        }

        fn read_all(&self, after: After) -> Result<Vec<LoggedEvent>, String> {
            let mut out = Vec::new();
            let mut after = after;
            loop {
                let page = self
                    .client
                    .read(&ReadParams {
                        after,
                        filter: None,
                        limit: None,
                    })
                    .map_err(|e| format!("read: {e:?}"))?;
                out.extend(page.events);
                if page.next == page.head {
                    return Ok(out);
                }
                after = page.next.into();
            }
        }
    }

    fn kind(e: &LoggedEvent) -> String {
        serde_json::to_value(e)
            .ok()
            .and_then(|v| v["type"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn kinds(events: &[LoggedEvent]) -> Vec<String> {
        events.iter().map(kind).collect()
    }

    /// The session's newest revision.
    fn revision(events: &[LoggedEvent], session: &SessionId) -> u64 {
        events
            .iter()
            .filter(|e| e.session.as_ref().map(ToString::to_string) == Some(session.to_string()))
            .filter_map(|e| e.session_revision)
            .next_back()
            .unwrap_or(0)
    }

    /// The number of events in the record now: a step's own events are
    /// those after it.
    fn mark(owner: &Owner) -> Result<usize, String> {
        Ok(owner.read_all(After::Start)?.len())
    }

    /// Waits until `count` events of type `want` are in the record after
    /// the first `since`. Fails at once if, after `since`, the session stops
    /// for any cause but a close, becomes unavailable, has a protocol
    /// violation, or a turn ends other than completed.
    fn wait_for(
        owner: &Owner,
        want: &str,
        count: usize,
        since: usize,
        stderr: &Path,
    ) -> Result<(), String> {
        let deadline = Instant::now() + WAIT;
        loop {
            let all = owner.read_all(After::Start)?;
            let step = all.get(since..).unwrap_or_default();
            let failed = step.iter().any(|e| {
                let v = serde_json::to_value(e).unwrap_or_default();
                match kind(e).as_str() {
                    "session.unavailable" | "adapter.protocol_violation" => true,
                    "session.stopping" => v["data"]["cause"] != "close",
                    "turn.ended" => v["data"]["reason"] != "completed",
                    _ => false,
                }
            });
            if !failed && kinds(step).iter().filter(|t| *t == want).count() >= count {
                return Ok(());
            }
            if failed || Instant::now() > deadline {
                return Err(format!(
                    "waiting for {want} x{count}: {}\nevents: {}\nstderr: {}",
                    if failed {
                        "the session failed"
                    } else {
                        "timed out"
                    },
                    serde_json::to_string(&all).unwrap_or_default(),
                    fs::read_to_string(stderr).unwrap_or_default()
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn submit(owner: &mut Owner, session: &SessionId, prompt: &str) -> Result<(), String> {
        let expect = revision(&owner.read_all(After::Start)?, session);
        match owner.command(
            "submit",
            Command::SubmitTurn {
                session: *session,
                expect,
                prompt: prompt.into(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: None,
            },
        )? {
            CommandResult::Admitted { .. } => Ok(()),
            other => Err(format!("submit: {other:?}")),
        }
    }

    /// Opens a session, and waits until its harness runs.
    fn open(
        owner: &mut Owner,
        instructions: Digest,
        write_roots: Option<Vec<String>>,
        stderr: &Path,
    ) -> Result<SessionId, String> {
        let at = mark(owner)?;
        let opened = owner.command(
            "open",
            Command::SessionOpen {
                config: SessionConfig {
                    harness: "claude-code".into(),
                    account: ACCOUNT.into(),
                    model: MODEL.into(),
                    instructions,
                    mode: Mode::Agent,
                    overrides: None,
                    budget: 100,
                    grant_expiry: None,
                    write_roots,
                },
                opened_for: None,
                serves: Vec::new(),
            },
        )?;
        let session = match opened {
            CommandResult::Admitted { receipt } => match receipt.admitted {
                Admitted::Opened { session } => session,
                other => return Err(format!("open: {other:?}")),
            },
            other => return Err(format!("open: {other:?}")),
        };
        wait_for(owner, "session.open", 1, at, stderr)?;
        Ok(session)
    }

    /// Closes a session, and waits until it is closed.
    fn close(owner: &mut Owner, session: SessionId, stderr: &Path) -> Result<(), String> {
        let at = mark(owner)?;
        let expect = revision(&owner.read_all(After::Start)?, &session);
        owner.command("close", Command::Close { session, expect })?;
        wait_for(owner, "session.closed", 1, at, stderr)
    }

    /// Processes whose command line names the harness binary, each with its
    /// whole command line.
    fn harness_processes(program: &Path) -> Vec<String> {
        let out = Process::new("/bin/ps")
            .args(["-axww", "-o", "pid=,command="])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let name = program.display().to_string();
        out.lines()
            .filter(|l| l.contains(&name) && l.contains(MODEL))
            .map(|l| l.trim().to_owned())
            .collect()
    }

    fn every_file_under(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    every_file_under(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
    }

    fn contains(path: &Path, needle: &str) -> bool {
        fs::read(path)
            .map(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
            .unwrap_or(false)
    }

    /// `serve` logged `manifest` (`manifest <harness> <digest>`), and every
    /// `session.opening` in `events`, of which there is one at least, has its
    /// digest.
    fn same_manifest(manifest: &str, events: &[LoggedEvent], stderr: &Path) -> Result<(), String> {
        let log = fs::read_to_string(stderr).map_err(|e| e.to_string())?;
        if !log
            .lines()
            .any(|l| l.strip_prefix("mitzo-kerneld: ") == Some(manifest))
        {
            return Err(format!("serve did not log {manifest:?}: {log}"));
        }
        let digest = manifest.rsplit(' ').next().unwrap_or_default();
        let recorded = events
            .iter()
            .filter(|e| kind(e) == "session.opening")
            .map(|e| serde_json::to_value(e).map(|v| v["data"]["manifest_digest"].clone()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if recorded.is_empty() || recorded.iter().any(|d| d != digest) {
            return Err(format!(
                "session.opening recorded {recorded:?}, not {digest}"
            ));
        }
        Ok(())
    }

    fn session(gate: &Path, harness: &Path) -> Outcome {
        let data = private_dir("kd")?;
        let logs = private_dir("kl")?;
        // Not in /tmp: each session's directories are write roots under the
        // launcher's root, and containment refuses a write root in a shared
        // temporary directory. The user's own temporary directory is fine.
        let root = tempfile::Builder::new()
            .prefix("kr")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let dir = data.path();
        let stderr = logs.path().join("kerneld.stderr");

        let stub =
            StubUpstream::start(messages_responder("stub-reply")).map_err(|e| e.to_string())?;
        let ca = logs.path().join("stub-ca.pem");
        fs::write(&ca, stub.ca_pem()).map_err(|e| e.to_string())?;
        let config = serde_json::json!({
            "owner": OWNER,
            "capacity": 16_777_216,
            "launcher": {
                "root": root.path().join("launcher"),
                "gate": gate,
                "harness": {
                    "program": harness,
                    "digest": sha256(harness)?,
                    "model": MODEL,
                    "exec_roots": ["/bin", "/usr/bin"],
                    "tools": ["read", "shell"],
                },
                "relay": {
                    "base_url": format!("https://localhost:{}", stub.addr().port()),
                    "ca_pem": ca,
                },
            },
        });
        fs::write(dir.join("kerneld.json"), config.to_string()).map_err(|e| e.to_string())?;

        // 1. Enrolment at the Mac.
        cli(
            dir,
            &["account", "enrol", ACCOUNT, "--kind", "anthropic-api-key"],
            &format!("{STUB_CREDENTIAL}\n"),
        )?;
        let added = cli(dir, &["credential", "add", "owner"], "")?;
        let secret = added.lines().nth(1).ok_or("no secret")?.trim().to_owned();

        // What anyone else who reads this `kerneld.json` says it runs.
        let installed = FileConfig::read(dir)?
            .installed()?
            .ok_or("no launcher section")?;
        let manifest = manifest_line(&installed.manifest);

        // 2. The real self-test passes.
        let served = Served::start(dir, &stderr)?;
        let mut owner = Owner::connect(dir, &secret)?;
        let started = owner.read_all(After::Start)?;
        let self_test = started
            .iter()
            .find(|e| kind(e) == "kernel.self_test")
            .ok_or("no kernel.self_test")?;
        let st = serde_json::to_value(self_test).map_err(|e| e.to_string())?;
        if st["data"]["passed"] != true {
            return Err(format!(
                "self-test: {st}; stderr: {}",
                fs::read_to_string(&stderr).unwrap_or_default()
            ));
        }

        // 3. Open, and one turn.
        let sid = open(&mut owner, Digest(digest(b"")), None, &stderr)?;
        let at = mark(&owner)?;
        submit(&mut owner, &sid, "first")?;
        wait_for(&owner, "turn.ended", 1, at, &stderr)?;
        let before = owner.read_all(After::Start)?;
        let t = kinds(&before);
        if !t.contains(&"relay.credential_issued".to_owned()) {
            return Err(format!("no relay.credential_issued: {t:?}"));
        }
        same_manifest(&manifest, &before, &stderr)?;
        let cursor: Cursor = before.last().ok_or("no events")?.position.into();

        // 4. SIGKILL and restart.
        drop(owner);
        served.kill()?;
        let served = Served::start(dir, &stderr)?;
        let mut owner = Owner::connect(dir, &secret)?;
        let again = owner.read_all(After::Start)?;
        if again.len() < before.len() || again[..before.len()] != before[..] {
            return Err("the record before the kill changed across the restart".into());
        }
        let after = owner.read_all(cursor.into())?;
        if again[before.len()..] != after[..] {
            return Err("a reader's cursor saw a gap or a duplicate".into());
        }
        if after.iter().any(|e| Cursor::At(e.position) <= cursor) {
            return Err("an event at or before the cursor came again".into());
        }
        let restart = kinds(&after);
        if restart.first().map(String::as_str) != Some("kernel.started") {
            return Err(format!("after the restart: {restart:?}"));
        }
        // Step R1: the launch the kill left is recovered by containment and
        // shown quiesced, never unavailable, before anything reopens it.
        let ours =
            |e: &&LoggedEvent| e.session.as_ref().map(ToString::to_string) == Some(sid.to_string());
        let recovered: Vec<String> = after.iter().filter(ours).map(kind).collect();
        if recovered.first().map(String::as_str) != Some("session.quiesced")
            || recovered.iter().any(|t| t == "session.unavailable")
        {
            return Err(format!(
                "the killed launch was not recovered quiesced: {recovered:?}"
            ));
        }

        // 5. A second turn reopens the session and completes.
        let at = mark(&owner)?;
        submit(&mut owner, &sid, "second")?;
        wait_for(&owner, "turn.ended", 1, at, &stderr)?;
        let opens = kinds(&owner.read_all(After::Start)?)
            .iter()
            .filter(|t| *t == "session.open")
            .count();
        if opens != 2 {
            return Err(format!("expected a reopen, saw {opens} session.open"));
        }

        // 6. A chat with a working copy is told to read the repository's
        // instruction files, and one without is not.
        let copy = root.path().join("copy");
        fs::create_dir_all(copy.join(".git")).map_err(|e| e.to_string())?;
        let copy = fs::canonicalize(&copy).map_err(|e| e.to_string())?;
        let with_copy = open(
            &mut owner,
            Digest(digest(WORKING_COPY_INSTRUCTIONS.as_bytes())),
            Some(vec![copy.display().to_string()]),
            &stderr,
        )?;
        let (told, untold): (Vec<_>, Vec<_>) = harness_processes(harness)
            .into_iter()
            .partition(|p| p.contains(WORKING_COPY_INSTRUCTIONS));
        if told.len() != 1 || untold.is_empty() {
            return Err(format!(
                "one harness should have the working-copy line and the other not: {told:?}, {untold:?}"
            ));
        }
        close(&mut owner, with_copy, &stderr)?;
        let log = fs::read_to_string(&stderr).unwrap_or_default();
        if log.contains("instructions_unknown") {
            return Err(format!("a digest the client sends was not known: {log}"));
        }

        // 7. Close: it quiesces, and nothing of it is left.
        close(&mut owner, sid, &stderr)?;
        let left = harness_processes(harness);
        if !left.is_empty() {
            return Err(format!("processes left after close: {left:?}"));
        }

        // 8. The credential's value is nowhere but the custodian's store.
        //
        // A hand run only: with Claude Code itself (`MITZO_CLAUDE_BIN`), both
        // turns reached the model only through the session's relay, each
        // request with the enrolled credential alone and never the stand-in.
        // CI runs `mitzo-fake-claude`, which answers without a model, so
        // there CI has no upstream request to check; `tests/model_path.rs`
        // covers the relay path in CI.
        let upstream = stub.requests();
        if std::env::var_os("MITZO_CLAUDE_BIN").is_some() {
            if upstream.is_empty() {
                return Err("no turn reached the upstream".into());
            }
            if let Some(r) = upstream.iter().find(|r| {
                r.header("x-api-key") != [STUB_CREDENTIAL] || !r.header("authorization").is_empty()
            }) {
                return Err(format!(
                    "an upstream request did not carry the enrolled credential alone: {:?}",
                    r.headers.iter().map(|(k, _)| k).collect::<Vec<_>>()
                ));
            }
        }
        let all = owner.read_all(After::Start)?;
        let text = serde_json::to_string(&all).map_err(|e| e.to_string())?;
        if text.contains(STUB_CREDENTIAL) {
            return Err("the credential's value is in the events".into());
        }
        drop(owner);
        drop(served);
        let mut files = Vec::new();
        every_file_under(&dir.join("journal"), &mut files);
        every_file_under(root.path(), &mut files);
        files.push(stderr.clone());
        if let Some(f) = files.iter().find(|f| contains(f, STUB_CREDENTIAL)) {
            return Err(format!("the credential's value is in {}", f.display()));
        }
        drop(stub);
        Ok(format!(
            "{} events; after the restart: {}",
            all.len(),
            restart.join(" ")
        ))
    }

    pub fn run() -> i32 {
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                let msg = format!("this process cannot apply a profile (sandboxed: {other:?})");
                if std::env::var_os("CI").is_some() {
                    println!("FAIL session preconditions: {msg}");
                    return 1;
                }
                println!("SKIP kerneld session test: {msg}");
                return 0;
            }
        }
        let bins = binary("MITZO_CONTAINMENT_GATE", "mitzo-containment-gate")
            .and_then(|g| binary("MITZO_CLAUDE_BIN", "mitzo-fake-claude").map(|h| (g, h)));
        let (gate, harness) = match bins {
            Ok(b) => b,
            Err(e) => {
                println!("FAIL session preconditions: {e}");
                return 1;
            }
        };
        match session(&gate, &harness) {
            Ok(s) => {
                println!("ok   a real contained session across a SIGKILL: {s}");
                0
            }
            Err(e) => {
                println!("FAIL a real contained session across a SIGKILL: {e}");
                1
            }
        }
    }
}
