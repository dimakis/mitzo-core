//! The `mitzo-relay` binary: enrolment only over a pipe, fail-closed
//! refusals, and no secret in its output or files. No request here reaches an
//! upstream: every one is refused before forwarding.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_mitzo-relay");
const SECRET: &str = "binary-test-credential-value-RRRR-zz";

fn stand_in() -> String {
    mitzo_relay::StandIn::generate()
        .unwrap()
        .expose()
        .to_string()
}

fn enrolment(kind: &str, expires: &str, stand_in: &str, credential: &str) -> String {
    format!(
        "mitzo-relay-enrolment 1\nkind {kind}\nexpires-at {expires}\nstand-in {stand_in}\ncredential {credential}\nend\n"
    )
}

fn spawn(args: &[&str]) -> Child {
    Command::new(BIN)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn wait(mut child: Child, limit: Duration) -> (i32, String, String) {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut out = String::new();
            let mut err = String::new();
            child
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut out)
                .unwrap();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut err)
                .unwrap();
            return (status.code().unwrap_or(-1), out, err);
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            panic!("mitzo-relay did not exit within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Run with an enrolment on a pipe and return the exit code and output.
fn refused_with(args: &[&str], input: &str) -> (i32, String, String) {
    let mut child = spawn(args);
    {
        let mut stdin = child.stdin.take().unwrap();
        let _ = stdin.write_all(input.as_bytes());
    }
    wait(child, Duration::from_secs(10))
}

const ARGS: &[&str] = &[
    "--name",
    "bin-test",
    "--budget",
    "3",
    "--model",
    "test-model-a",
];

#[test]
fn serves_after_a_piped_enrolment_and_stops_when_the_pipe_closes() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("access.jsonl");
    let si = stand_in();
    let mut args = ARGS.to_vec();
    let log_arg = log.to_str().unwrap().to_string();
    args.extend(["--access-log", &log_arg]);
    let mut child = spawn(&args);
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(enrolment("oauth-bearer", "none", &si, SECRET).as_bytes())
        .unwrap();
    stdin.flush().unwrap();

    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    stdout.read_line(&mut ready).unwrap();
    let port: u16 = ready
        .strip_prefix("READY ")
        .and_then(|p| p.trim().parse().ok())
        .expect("READY <port>");

    let send = |req: String| -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    let wrong = stand_in();
    assert!(send(format!("POST /v1/messages HTTP/1.1\r\nauthorization: Bearer {wrong}\r\ncontent-length: 0\r\n\r\n"))
        .starts_with("HTTP/1.1 401"));
    assert!(
        send(format!(
            "POST /v1/files HTTP/1.1\r\nauthorization: Bearer {si}\r\ncontent-length: 0\r\n\r\n"
        ))
        .starts_with("HTTP/1.1 403")
    );
    let other_model = r#"{"model":"test-model-b"}"#;
    assert!(
        send(format!(
            "POST /v1/messages HTTP/1.1\r\nx-api-key: {si}\r\ncontent-length: {}\r\n\r\n{other_model}",
            other_model.len()
        ))
        .starts_with("HTTP/1.1 403")
    );
    assert!(
        send(format!(
            "CONNECT example.com:443 HTTP/1.1\r\nauthorization: Bearer {si}\r\n\r\n"
        ))
        .starts_with("HTTP/1.1 405")
    );

    // Closing the pipe stops the relay.
    drop(stdin);
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "relay outlived its pipe"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(0));
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let logged = std::fs::read_to_string(&log).unwrap();
    assert_eq!(logged.lines().count(), 4);
    for text in [&ready, &rest, &err, &logged] {
        assert!(!text.contains(SECRET), "credential in output");
        assert!(!text.contains(&si), "stand-in in output");
        assert!(!text.contains(&wrong), "presented value in output");
    }
}

#[test]
fn refuses_invalid_enrolments_without_echoing_them() {
    let si = stand_in();
    let cases: Vec<(String, &str)> = vec![
        (
            enrolment("oauth-bearer", "none", &si, ""),
            "credential_empty",
        ),
        (
            enrolment("oauth-bearer", "none", &si, " "),
            "credential_malformed",
        ),
        (
            enrolment("guess", "none", &si, SECRET),
            "credential_kind_unknown",
        ),
        (
            enrolment("api-key", "none", &si, "sk-ant-oat01-mispasted-value-zz"),
            "credential_kind_mismatch",
        ),
        (
            enrolment("oauth-bearer", "1000", &si, SECRET),
            "credential_expired",
        ),
        (
            enrolment("oauth-bearer", "soon", &si, SECRET),
            "enrolment_syntax",
        ),
        // Too far in the future to represent: refused, not a panic.
        (
            enrolment("oauth-bearer", &u64::MAX.to_string(), &si, SECRET),
            "enrolment_syntax",
        ),
        (
            enrolment("oauth-bearer", "99999999999999999999", &si, SECRET),
            "enrolment_syntax",
        ),
        (
            enrolment("oauth-bearer", "none", "not-a-stand-in", SECRET),
            "stand_in_invalid",
        ),
        (
            format!(
                "mitzo-relay-enrolment 1\nexpires-at none\nstand-in {si}\ncredential {SECRET}\nend\n"
            ),
            "enrolment_syntax",
        ),
        (
            format!(
                "mitzo-relay-enrolment 1\nkind api-key\nexpires-at none\nstand-in {si}\ncredential {SECRET}\n"
            ),
            "enrolment_syntax",
        ),
        (String::new(), "enrolment_syntax"),
    ];
    for (input, code) in &cases {
        let (exit, out, err) = refused_with(ARGS, input);
        assert_eq!(exit, 2, "{code}: {err}");
        assert!(err.contains(code), "expected {code}, got {err}");
        assert!(out.is_empty());
        assert!(!err.contains(SECRET) && !err.contains(&si), "{err}");
    }
}

#[test]
fn refuses_an_enrolment_that_is_not_on_a_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("enrolment");
    std::fs::write(&path, enrolment("api-key", "none", &stand_in(), SECRET)).unwrap();
    let child = Command::new(BIN)
        .args(ARGS)
        .stdin(std::fs::File::open(&path).unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (exit, out, err) = wait(child, Duration::from_secs(10));
    assert_eq!(exit, 2);
    assert!(err.contains("stdin_not_pipe"), "{err}");
    assert!(out.is_empty());
}

#[test]
fn takes_no_credential_in_arguments_and_requires_a_model_allowlist() {
    let (exit, _, err) = refused_with(
        &[
            "--name",
            "x",
            "--budget",
            "1",
            "--model",
            "m",
            "--credential",
            SECRET,
        ],
        "",
    );
    assert_eq!(exit, 2);
    assert!(
        err.contains("usage_unknown_argument") && !err.contains(SECRET),
        "{err}"
    );
    // There is no "any model" mode: at least one model must be listed.
    let (exit, _, err) = refused_with(&["--name", "x", "--budget", "1"], "");
    assert_eq!(exit, 2);
    assert!(err.contains("usage_model_missing"), "{err}");
    let (exit, _, err) = refused_with(&["--name", "x", "--budget", "1", "--any-model"], "");
    assert_eq!(exit, 2);
    assert!(err.contains("usage_unknown_argument"), "{err}");
}

#[test]
fn only_a_named_profile_widens_the_default_deny_policy() {
    // A beta the session did not enable is refused (403) before forwarding;
    // with the profile that lists it, the same request passes the policy and
    // is only refused by the model allowlist, which proves the profile took
    // effect without any upstream call.
    let si = stand_in();
    let run = |extra: &[&str], beta: &str| -> String {
        let mut args = ARGS.to_vec();
        args.extend_from_slice(extra);
        let mut child = spawn(&args);
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(enrolment("api-key", "none", &si, SECRET).as_bytes())
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        stdout.read_line(&mut ready).unwrap();
        let port: u16 = ready
            .trim()
            .strip_prefix("READY ")
            .unwrap()
            .parse()
            .unwrap();
        let body = r#"{"model":"other","messages":[]}"#;
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(
            s,
            "POST /v1/messages HTTP/1.1\r\nx-api-key: {si}\r\nanthropic-beta: {beta}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        drop(stdin);
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "relay outlived its pipe"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        out
    };
    const CC_BETA: &str = "claude-code-20250219";
    const PROFILE: [&str; 2] = ["--profile", "claude-code-2.1.322"];
    assert!(run(&[], CC_BETA).contains(&format!("beta_not_allowed ({CC_BETA})")));
    assert!(run(&PROFILE, CC_BETA).contains("model_not_allowed (other)"));
    // A profile widens only what it lists.
    assert!(run(&PROFILE, "b-1").contains("beta_not_allowed (b-1)"));
    // No flag widens the policy outside a named profile.
    for (flag, value) in [
        ("--beta", "b-1"),
        ("--tool-type", "web_search_20250305"),
        ("--field", "mcp_servers"),
        ("--block-type", "server_tool_use"),
        ("--source-type", "url"),
        ("--anthropic-header", "anthropic-workspace-id"),
        ("--header", "x-anything"),
    ] {
        let (exit, _, err) = refused_with(
            &["--name", "x", "--budget", "1", "--model", "m", flag, value],
            "",
        );
        assert_eq!(exit, 2, "{flag}");
        assert!(err.contains("usage_unknown_argument"), "{flag}: {err}");
    }
    // One profile per session.
    let (exit, _, err) = refused_with(
        &[
            "--name", "x", "--budget", "1", "--model", "m", PROFILE[0], PROFILE[1], PROFILE[0],
            PROFILE[1],
        ],
        "",
    );
    assert_eq!(exit, 2);
    assert!(err.contains("usage_profile_repeated"), "{err}");
    let (exit, _, err) = refused_with(
        &[
            "--name",
            "x",
            "--budget",
            "1",
            "--model",
            "m",
            "--profile",
            "claude-code",
        ],
        "",
    );
    assert_eq!(exit, 2);
    assert!(err.contains("usage_profile_unknown"), "{err}");
}
