//! The built `mitzo-kerneld` binary as its own process: its credential
//! command, its real Unix socket, and a kill and restart, with
//! `mitzo-client-transport` as the client. Brief tests 4 and 8 against the
//! process that ships.
//!
//! This build has no session launcher (step I4): its self-test does not
//! pass, so every `session.open` is refused `self_test`, and test 4 is run
//! on the installation's record. The session variant of test 4 runs with
//! the kernel's fake backend in `tests/daemon.rs`
//! (`a_kernel_restart_keeps_the_record`).
//!
//! Binding a Unix socket needs a host that allows it; CI does.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, Stdio};
use std::time::{Duration, Instant};

use mitzo_client_events::{After, Cursor, LoggedEvent};
use mitzo_client_transport::ids::Digest;
use mitzo_client_transport::wire::{
    CallerName, Command, CommandParams, CommandResult, Mode, ReadParams, SessionConfig,
};
use mitzo_client_transport::{Client, ClientError};

const BIN: &str = env!("CARGO_BIN_EXE_mitzo-kerneld");
const OWNER: &str = "owner";
const WAIT: Duration = Duration::from_secs(20);

/// A running `mitzo-kerneld serve`, killed when dropped.
struct Served {
    child: Child,
}

impl Served {
    fn start(dir: &Path) -> Self {
        let socket = dir.join("kernel.sock");
        let child = Process::new(BIN)
            .args(["serve", "--data-dir"])
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("the binary starts");
        let mut served = Self { child };
        // Ready when it accepts a connection. The file alone proves
        // nothing: a killed daemon leaves its socket file behind, and the
        // next one removes it and binds again.
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = served.child.try_wait().unwrap() {
                panic!("mitzo-kerneld serve exited: {status}");
            }
            if UnixStream::connect(&socket).is_ok() {
                return served;
            }
            assert!(Instant::now() < deadline, "not listening after {WAIT:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// SIGKILL: a crash, with nothing written on the way out.
    fn kill(mut self) {
        self.child.kill().expect("killed");
        self.child.wait().expect("reaped");
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _gone = self.child.kill();
        let _reaped = self.child.wait();
    }
}

/// Under `/tmp` where it can be: a socket's path is bounded (about 104
/// bytes), and a host's own temporary directory can be long.
fn data_dir() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("kd")
        .tempdir_in("/tmp")
        .or_else(|_| tempfile::tempdir())
        .unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(
        dir.path().join("kerneld.json"),
        format!(r#"{{"owner": "{OWNER}", "capacity": 4194304}}"#),
    )
    .unwrap();
    dir
}

/// `mitzo-kerneld credential add owner`: the secret is the second line of
/// its output.
fn add_credential(dir: &Path) -> String {
    let out = Process::new(BIN)
        .args(["credential", "add", "owner", "--data-dir"])
        .arg(dir)
        .output()
        .expect("the binary runs");
    assert!(
        out.status.success(),
        "credential add: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let mut lines = text.lines();
    assert!(lines.next().unwrap().starts_with("credential "), "{text}");
    lines.next().expect("the secret").trim().to_owned()
}

fn socket(dir: &Path) -> PathBuf {
    dir.join("kernel.sock")
}

fn owner(dir: &Path, secret: &str) -> (Client, u64) {
    let c = Client::connect(&socket(dir)).expect("connects to the socket");
    let ok = c.authenticate(CallerName::Owner, secret).expect("owner");
    assert_eq!(ok.owner.as_str(), OWNER);
    (c, ok.generation)
}

fn cap(id: &str, generation: u64, value: u64) -> CommandParams {
    CommandParams {
        id: id.parse().unwrap(),
        owner: OWNER.parse().unwrap(),
        generation,
        command: Command::SetDailyCap { value: Some(value) },
    }
}

fn read_all(c: &Client, after: After) -> Vec<LoggedEvent> {
    let mut out = Vec::new();
    let mut after = after;
    loop {
        let page = c
            .read(&ReadParams {
                after,
                filter: None,
                limit: None,
            })
            .unwrap();
        out.extend(page.events);
        if page.next == page.head {
            return out;
        }
        after = page.next.into();
    }
}

fn types(events: &[LoggedEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| {
            serde_json::to_value(e).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// Brief tests 4 and 8 against the binary: a credential made with its
/// command, the real socket, and a SIGKILL and restart between.
#[test]
fn the_binary_keeps_its_record_and_answers_once_across_a_kill() {
    let dir = data_dir();
    let secret = add_credential(dir.path());
    let served = Served::start(dir.path());
    let (c, generation) = owner(dir.path(), &secret);

    // This build launches nothing, and says so.
    let open = c.command(&CommandParams {
        command: Command::SessionOpen {
            config: SessionConfig {
                harness: "claude-code".into(),
                account: "acct-a".into(),
                model: "model-a".into(),
                instructions: Digest([7; 32]),
                mode: Mode::Agent,
                overrides: None,
                budget: 100,
                grant_expiry: None,
                write_roots: Some(vec!["/workspace".into()]),
            },
            opened_for: None,
            serves: Vec::new(),
        },
        ..cap("open-1", generation, 0)
    });
    match open {
        Err(ClientError::Command(r)) => assert_eq!(r.code.code(), "self_test", "{r:?}"),
        other => panic!("session.open on a build with no launcher: {other:?}"),
    }

    // Test 8: the same command ID twice is one effect and one receipt.
    let first = c.command(&cap("cap-1", generation, 40)).unwrap();
    let CommandResult::Admitted { receipt } = first else {
        panic!("{first:?}")
    };
    assert_eq!(
        c.command(&cap("cap-1", generation, 40)).unwrap(),
        CommandResult::Duplicate {
            receipt: receipt.clone()
        }
    );
    // A connection that drops mid-send: half a command line, then gone.
    {
        let mut raw = UnixStream::connect(socket(dir.path())).unwrap();
        let auth = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "caller.authenticate",
            "params": {"caller": "owner", "credential": secret}});
        raw.write_all(format!("{auth}\n").as_bytes()).unwrap();
        let cmd = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "command",
            "params": serde_json::to_value(cap("cap-2", generation, 41)).unwrap()})
        .to_string();
        raw.write_all(&cmd.as_bytes()[..cmd.len() / 2]).unwrap();
    }
    assert_eq!(
        c.command(&cap("cap-1", generation, 40)).unwrap(),
        CommandResult::Duplicate {
            receipt: receipt.clone()
        }
    );

    // Test 4: what a client read before the kill, and its cursor.
    let before = read_all(&c, After::Start);
    let t = types(&before);
    assert_eq!(
        t.first().map(String::as_str),
        Some("kernel.started"),
        "{t:?}"
    );
    assert!(t.contains(&"budget.cap".to_owned()), "{t:?}");
    let cursor: Cursor = before.last().unwrap().position.into();

    drop(c);
    served.kill();
    let _served = Served::start(dir.path());
    let (c, generation) = owner(dir.path(), &secret);

    // The record is intact, and from the cursor there is no gap and no
    // duplicate: only the restart's own events.
    let again = read_all(&c, After::Start);
    assert_eq!(&again[..before.len()], &before[..]);
    let after = read_all(&c, cursor.into());
    assert_eq!(&again[before.len()..], &after[..]);
    assert!(after.iter().all(|e| Cursor::At(e.position) > cursor));
    let t = types(&after);
    assert_eq!(
        t.first().map(String::as_str),
        Some("kernel.started"),
        "{t:?}"
    );

    // Test 8 after the restart: the original receipt, still one effect, and
    // nothing from the half-sent command.
    assert_eq!(
        c.command(&cap("cap-1", generation, 40)).unwrap(),
        CommandResult::Duplicate { receipt }
    );
    let all = read_all(&c, After::Start);
    let caps = types(&all).iter().filter(|t| *t == "budget.cap").count();
    assert_eq!(caps, 1, "{:?}", types(&all));
}

/// Revision 21, section 3.5, through the shipped binary: a name the owner
/// grants in `serves` must be configured, and `kerneld.json`'s `services`
/// configures it. Without it the open is refused `invalid` at step 2; with
/// it the open passes that step and, on this build with no launcher, is
/// refused `self_test` instead. A malformed name stops the start.
#[test]
fn kerneld_json_services_configures_the_names_an_open_may_grant() {
    use mitzo_client_transport::wire::ServeEntry;
    let open = |c: &Client, generation: u64| {
        c.command(&CommandParams {
            command: Command::SessionOpen {
                config: SessionConfig {
                    harness: "claude-code".into(),
                    account: "acct-a".into(),
                    model: "model-a".into(),
                    instructions: Digest([7; 32]),
                    mode: Mode::Agent,
                    overrides: None,
                    budget: 100,
                    grant_expiry: None,
                    write_roots: None,
                },
                opened_for: None,
                serves: vec![ServeEntry {
                    name: mitzo_client_events::Name::new("maintenance").unwrap(),
                    deliver: true,
                    restart: false,
                }],
            },
            ..cap("open-served", generation, 0)
        })
    };
    let code = |r| match r {
        Err(ClientError::Command(r)) => r.code.code().to_owned(),
        other => panic!("session.open on a build with no launcher: {other:?}"),
    };

    let unconfigured = data_dir();
    let secret = add_credential(unconfigured.path());
    let served = Served::start(unconfigured.path());
    let (c, generation) = owner(unconfigured.path(), &secret);
    assert_eq!(code(open(&c, generation)), "invalid");
    drop(c);
    drop(served);

    let configured = data_dir();
    std::fs::write(
        configured.path().join("kerneld.json"),
        format!(r#"{{"owner": "{OWNER}", "capacity": 4194304, "services": ["maintenance"]}}"#),
    )
    .unwrap();
    let secret = add_credential(configured.path());
    let served = Served::start(configured.path());
    let (c, generation) = owner(configured.path(), &secret);
    assert_eq!(code(open(&c, generation)), "self_test");
    drop(c);
    drop(served);

    let bad = data_dir();
    std::fs::write(
        bad.path().join("kerneld.json"),
        format!(r#"{{"owner": "{OWNER}", "capacity": 4194304, "services": ["Not A Name"]}}"#),
    )
    .unwrap();
    let out = Process::new(BIN)
        .args(["serve", "--data-dir"])
        .arg(bad.path())
        .output()
        .expect("the binary runs");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("kerneld.json services"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `account enrol` with `input` on standard input.
fn enrol(dir: &Path, label: &str, input: &[u8]) -> std::process::Output {
    let mut child = Process::new(BIN)
        .args(["account", "enrol", label, "--kind", "anthropic-api-key"])
        .arg("--data-dir")
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    // The binary may stop reading at its bound; a broken pipe is fine.
    let _written = child.stdin.take().expect("stdin").write_all(input);
    child.wait_with_output().expect("the binary ends")
}

/// The owner's enrolment command: the value comes from standard input, a
/// value over the bound is refused rather than cut short, and the list
/// shows the label and kind, never the value.
#[test]
fn account_enrol_refuses_a_value_it_would_cut_short() {
    let dir = data_dir();
    let long = vec![b'k'; 8193];
    let out = enrol(dir.path(), "long", &long);
    assert!(!out.status.success(), "a cut value was enrolled");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("longer than"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!dir.path().join("accounts").join("long.json").exists());

    let value = "mitzo-process-test-credential-value";
    let out = enrol(dir.path(), "work", format!("{value}\n").as_bytes());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let list = Process::new(BIN)
        .args(["account", "list", "--data-dir"])
        .arg(dir.path())
        .output()
        .expect("the binary runs");
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(text.contains("work\tanthropic-api-key\tUsable"), "{text}");
    assert!(!text.contains(value), "{text}");
}

/// The daemon that ships never writes a core dump: a key passes through its
/// memory (kernel note revision 24, `ENROL-key`). Linux shows a running
/// process's limits; the same call is tested on every host in
/// `src/process.rs`.
#[cfg(target_os = "linux")]
#[test]
fn a_running_daemon_can_write_no_core_dump() {
    let dir = data_dir();
    let served = Served::start(dir.path());
    let limits = std::fs::read_to_string(format!("/proc/{}/limits", served.child.id())).unwrap();
    let core = limits
        .lines()
        .find(|l| l.starts_with("Max core file size"))
        .expect("a core limit");
    let fields: Vec<&str> = core.split_whitespace().collect();
    assert_eq!(&fields[4..6], ["0", "0"], "{core}");
}
