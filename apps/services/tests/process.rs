//! The built program, started as an operator starts it: what it keeps of
//! the environment and the descriptors it is given, and that it can be
//! stopped while it is still starting. The database here is a listener that
//! accepts and never answers, so no PostgreSQL is needed and the program
//! stays where the test wants it.

use std::io::Read;
use std::net::TcpListener;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PROGRAM: &str = env!("CARGO_BIN_EXE_mitzo-services");
const SENTINEL: &str = "sentinel-owner-credential";

/// A configuration whose database is `silent`, and which names no service.
fn config(dir: &Path, silent: &TcpListener) -> PathBuf {
    let port = silent.local_addr().expect("address").port();
    let path = dir.join("services.json");
    let text = serde_json::json!({
        "listen": "127.0.0.1:0",
        "database": format!("host=127.0.0.1 port={port} dbname=x user=mitzo_services"),
        "feed_socket": dir.join("feed.sock"),
        "services": [],
    });
    std::fs::write(&path, text.to_string()).expect("write");
    path
}

/// Waits for `child` to end, and fails the test if it takes too long.
fn ended_within(child: &mut Child, limit: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().expect("wait") {
            return status;
        }
        if Instant::now() >= deadline {
            child.kill().expect("kill");
            child.wait().expect("reap");
            panic!("still running after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What `child`, which must refuse to start, says about it.
fn refusal(child: &mut Child) -> String {
    let status = ended_within(child, Duration::from_secs(3));
    assert!(!status.success(), "{status}");
    let mut said = String::new();
    child
        .stderr
        .take()
        .expect("piped")
        .read_to_string(&mut said)
        .expect("reads");
    said
}

#[cfg(target_os = "linux")]
fn terminate(child: &Child) {
    let sent = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(sent.success());
}

/// Started by a shell that holds the owner's credentials in its environment
/// and in an open descriptor, the process that serves holds neither. A
/// SIGTERM while it waits for the database stops it cleanly, well before
/// the connection attempt gives up.
#[cfg(target_os = "linux")]
#[test]
fn the_serving_process_inherits_no_credential_and_stops_while_starting() {
    let dir = tempfile::tempdir().expect("tempdir");
    let silent = TcpListener::bind("127.0.0.1:0").expect("listen");
    let held = dir.path().join("held-credential");
    std::fs::write(&held, SENTINEL).expect("write");
    let mut child = Command::new("sh")
        .args(["-c", r#"exec 9<"$1"; shift; exec "$@""#, "sh"])
        .arg(&held)
        .args([PROGRAM, "serve", "--config"])
        .arg(config(dir.path(), &silent))
        .env("GH_TOKEN", SENTINEL)
        .env("MITZO_KERNEL_CREDENTIAL", SENTINEL)
        .stderr(Stdio::null())
        .spawn()
        .expect("starts");
    // It has reached the database, so this is the process that serves.
    let _connection = silent.accept().expect("connects");

    let of = PathBuf::from(format!("/proc/{}", child.id()));
    let environment = std::fs::read(of.join("environ")).expect("environ");
    let environment = String::from_utf8_lossy(&environment);
    let open: Vec<PathBuf> = std::fs::read_dir(of.join("fd"))
        .expect("descriptors")
        .filter_map(|e| std::fs::read_link(e.expect("entry").path()).ok())
        .collect();
    terminate(&child);
    let status = ended_within(&mut child, Duration::from_secs(3));

    assert!(!environment.contains(SENTINEL), "{environment}");
    assert!(!environment.contains("GH_TOKEN"), "{environment}");
    assert!(environment.contains("PATH="), "{environment}");
    assert!(!open.contains(&held), "{open:?}");
    assert!(status.success(), "{status}");
}

/// The installer writes `kerneld.json` from this, so it is JSON and nothing
/// else.
#[test]
fn the_tool_table_is_printed_with_no_configuration() {
    let printed = Command::new(PROGRAM).arg("tools").output().expect("runs");
    assert!(printed.status.success(), "{printed:?}");
    let table: serde_json::Value = serde_json::from_slice(&printed.stdout).expect("JSON");
    assert_eq!(table, mitzo_services::tools::configured());
}

/// With a configuration it has only what that sets up: here no tool, as the
/// file names no provider. `check` says so. Both fail on a file that they
/// cannot read, with nothing on standard output for the installer to take.
#[test]
fn the_tools_and_the_check_follow_a_configuration() {
    let dir = tempfile::tempdir().expect("tempdir");
    let silent = TcpListener::bind("127.0.0.1:0").expect("listen");
    let file = config(dir.path(), &silent);
    let run = |command: &str, file: &Path| {
        let ran = Command::new(PROGRAM)
            .args([command, "--config"])
            .arg(file)
            .output()
            .expect("runs");
        let said = String::from_utf8(ran.stdout).expect("text");
        (ran.status.success(), said)
    };
    assert_eq!(run("tools", &file), (true, "[]\n".to_owned()));
    assert_eq!(run("check", &file), (true, "tools: none\n".to_owned()));
    let missing = dir.path().join("missing.json");
    for command in ["tools", "check"] {
        assert_eq!(run(command, &missing), (false, String::new()), "{command}");
    }
}

/// The variables that a refusal to start names. It may name descriptors too: a
/// CI runner leaves some of its own open in what it starts.
fn variables(said: &str) -> Option<&str> {
    let (_, named) = said.split_once("variables ")?;
    named.split([';', '\n']).next()
}

/// Started with nothing in its environment, the program gets past the check
/// and looks for its configuration, whatever the operating system adds.
#[test]
fn a_clean_start_is_not_refused() {
    let mut child = Command::new(PROGRAM)
        .args(["serve", "--config", "/nonexistent/services.json"])
        .env_clear()
        .stderr(Stdio::piped())
        .spawn()
        .expect("starts");
    let said = refusal(&mut child);
    assert!(said.contains("/nonexistent/services.json"), "{said}");
}

/// What macOS adds is not accepted with a value that macOS does not give it.
/// It replaces one that does not begin with the user's ID before the program
/// runs, so this one does.
#[test]
fn a_marked_start_with_a_credential_in_the_systems_variable_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let user = std::fs::metadata(dir.path()).expect("metadata").uid();
    let mut child = Command::new(PROGRAM)
        .args(["serve", "--config", "/nonexistent/services.json"])
        .env_clear()
        .env("MITZO_SERVICES_CLEAN_START", "1")
        .env(
            "__CF_USER_TEXT_ENCODING",
            format!("0x{user:X}:0x0:{SENTINEL}"),
        )
        .stderr(Stdio::piped())
        .spawn()
        .expect("starts");
    let said = refusal(&mut child);
    assert_eq!(variables(&said), Some("__CF_USER_TEXT_ENCODING"), "{said}");
    assert!(!said.contains(SENTINEL), "{said}");
}

/// The mark that stands for a clean start does not excuse an unclean one.
#[test]
fn a_marked_start_that_holds_a_credential_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let silent = TcpListener::bind("127.0.0.1:0").expect("listen");
    let mut child = Command::new(PROGRAM)
        .args(["serve", "--config"])
        .arg(config(dir.path(), &silent))
        .env_clear()
        .env("MITZO_SERVICES_CLEAN_START", "1")
        .env("GH_TOKEN", SENTINEL)
        .stderr(Stdio::piped())
        .spawn()
        .expect("starts");
    let said = refusal(&mut child);
    assert_eq!(variables(&said), Some("GH_TOKEN"), "{said}");
    assert!(!said.contains(SENTINEL), "{said}");
}

/// Nor does it excuse an open file, when the environment is clean.
#[test]
fn a_marked_start_that_holds_a_descriptor_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let silent = TcpListener::bind("127.0.0.1:0").expect("listen");
    let held = dir.path().join("held-credential");
    std::fs::write(&held, SENTINEL).expect("write");
    // `env -i` last: a shell adds variables of its own.
    let script = r#"exec 9<"$1"; shift; exec env -i MITZO_SERVICES_CLEAN_START=1 "$@""#;
    let mut child = Command::new("sh")
        .args(["-c", script, "sh"])
        .arg(&held)
        .args([PROGRAM, "serve", "--config"])
        .arg(config(dir.path(), &silent))
        .stderr(Stdio::piped())
        .spawn()
        .expect("starts");
    let said = refusal(&mut child);
    assert_eq!(variables(&said), None, "{said}");
    let (_, numbers) = said.split_once("descriptors ").expect("names descriptors");
    assert!(numbers.trim().split(", ").any(|n| n == "9"), "{said}");
}
