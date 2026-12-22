//! The `mitzo-relay` binary: enrolment only over a pipe, fail-closed
//! refusals, the control channel on its standard input and output, and no
//! secret in its output or files. No request here reaches an upstream: every
//! one is refused before forwarding, and the host here never answers yes in
//! time.

use mitzo_relay::control::LocalBudget;
use mitzo_relay::control::wire::{self, AnswerFrame, AnswerSink, HostEnd, RelayFrame};
use mitzo_relay::control::{Answer, Ask, NoReason, NotForwarded, Outcome, Report, Route};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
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

/// Longest any one relay process may live in these tests. A watchdog kills
/// it then, so a test blocked reading its output fails instead of hanging.
const WATCHDOG: Duration = Duration::from_secs(60);

fn spawn(args: &[&str]) -> Child {
    let child = Command::new(BIN)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id().to_string();
    std::thread::spawn(move || {
        std::thread::sleep(WATCHDOG);
        // Kill only a process that is still this test's child: a relay that
        // exited and was reaped may have had its process ID reused.
        let parent = Command::new("ps")
            .args(["-o", "ppid=", "-p", &pid])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.trim().parse::<u32>().ok());
        if parent == Some(std::process::id()) {
            let _ = Command::new("kill")
                .args(["-9", &pid])
                .stderr(Stdio::null())
                .status();
        }
    });
    child
}

fn wait(mut child: Child, limit: Duration) -> (i32, String, String) {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut out = String::new();
            let mut err = String::new();
            // A caller that reads standard output itself has taken it.
            if let Some(mut o) = child.stdout.take() {
                o.read_to_string(&mut out).unwrap();
            }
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

/// Read the relay's first frame, which must be `ready`: (port, the line).
fn read_ready(stdout: &mut impl BufRead) -> (u16, String) {
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    match wire::decode_relay(line.trim_end()) {
        Ok(RelayFrame::Ready { port }) => (port, line),
        other => panic!("expected a ready frame, got {other:?}"),
    }
}

const ARGS: &[&str] = &["--name", "bin-test", "--model", "test-model-a"];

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
        .write_all(enrolment("anthropic-oauth", "none", &si, SECRET).as_bytes())
        .unwrap();
    stdin.flush().unwrap();

    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let (port, ready) = read_ready(&mut stdout);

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
    // Every request was refused before asking, so the host was asked nothing.
    match wire::decode_relay(rest.trim_end()) {
        Ok(RelayFrame::Final(f)) => assert_eq!(f.asks, 0, "{rest}"),
        other => panic!("expected only the final frame, got {other:?}"),
    }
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
            enrolment("anthropic-oauth", "none", &si, ""),
            "credential_empty",
        ),
        (
            enrolment("anthropic-oauth", "none", &si, " "),
            "credential_malformed",
        ),
        (
            enrolment("guess", "none", &si, SECRET),
            "credential_kind_unknown",
        ),
        (
            enrolment(
                "anthropic-api-key",
                "none",
                &si,
                "sk-ant-oat01-mispasted-value-zz",
            ),
            "credential_kind_mismatch",
        ),
        (
            enrolment("anthropic-oauth", "1000", &si, SECRET),
            "credential_expired",
        ),
        (
            enrolment("anthropic-oauth", "soon", &si, SECRET),
            "enrolment_syntax",
        ),
        // Too far in the future to represent: refused, not a panic.
        (
            enrolment("anthropic-oauth", &u64::MAX.to_string(), &si, SECRET),
            "enrolment_syntax",
        ),
        (
            enrolment("anthropic-oauth", "99999999999999999999", &si, SECRET),
            "enrolment_syntax",
        ),
        (
            enrolment("anthropic-oauth", "none", "not-a-stand-in", SECRET),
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
                "mitzo-relay-enrolment 1\nkind anthropic-api-key\nexpires-at none\nstand-in {si}\ncredential {SECRET}\n"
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
    std::fs::write(
        &path,
        enrolment("anthropic-api-key", "none", &stand_in(), SECRET),
    )
    .unwrap();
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
    let (exit, _, err) = refused_with(&["--name", "x", "--model", "m", "--credential", SECRET], "");
    assert_eq!(exit, 2);
    assert!(
        err.contains("usage_unknown_argument") && !err.contains(SECRET),
        "{err}"
    );
    // There is no "any model" mode: at least one model must be listed.
    let (exit, _, err) = refused_with(&["--name", "x"], "");
    assert_eq!(exit, 2);
    assert!(err.contains("usage_model_missing"), "{err}");
    let (exit, _, err) = refused_with(&["--name", "x", "--any-model"], "");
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
            .write_all(enrolment("anthropic-api-key", "none", &si, SECRET).as_bytes())
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (port, _) = read_ready(&mut stdout);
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
        let (exit, _, err) = refused_with(&["--name", "x", "--model", "m", flag, value], "");
        assert_eq!(exit, 2, "{flag}");
        assert!(err.contains("usage_unknown_argument"), "{flag}: {err}");
    }
    // One profile per session.
    let (exit, _, err) = refused_with(
        &[
            "--name", "x", "--model", "m", PROFILE[0], PROFILE[1], PROFILE[0], PROFILE[1],
        ],
        "",
    );
    assert_eq!(exit, 2);
    assert!(err.contains("usage_profile_repeated"), "{err}");
    let (exit, _, err) = refused_with(
        &["--name", "x", "--model", "m", "--profile", "claude-code"],
        "",
    );
    assert_eq!(exit, 2);
    assert!(err.contains("usage_profile_unknown"), "{err}");
}

/// Send a request that passes every local check, on its own thread,
/// because it waits for the host's answer.
fn request(port: u16, si: String) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let body = r#"{"model":"test-model-a","messages":[]}"#;
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(
            s,
            "POST /v1/messages HTTP/1.1\r\nx-api-key: {si}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    })
}

/// A relay started with an enrolment, its port, and its control pipes.
struct Running {
    child: Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: BufReader<std::process::ChildStdout>,
    port: u16,
    stand_in: String,
}

impl Running {
    fn start(extra: &[&str]) -> Running {
        let mut args = ARGS.to_vec();
        args.extend_from_slice(extra);
        Self::start_with(&args, "anthropic-api-key", SECRET)
    }

    /// Start with exactly these arguments and an enrolment of this kind.
    fn start_with(args: &[&str], kind: &str, secret: &str) -> Running {
        let si = stand_in();
        let mut child = spawn(args);
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(enrolment(kind, "none", &si, secret).as_bytes())
            .unwrap();
        stdin.flush().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (port, _) = read_ready(&mut stdout);
        Running {
            child,
            stdin: Some(stdin),
            stdout,
            port,
            stand_in: si,
        }
    }

    /// Send a request that passes every local check, on its own thread,
    /// because it waits for the host's answer.
    fn request(&self) -> std::thread::JoinHandle<String> {
        request(self.port, self.stand_in.clone())
    }

    fn frame(&mut self) -> RelayFrame {
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        assert!(
            !line.contains(SECRET) && !line.contains(&self.stand_in),
            "{line}"
        );
        wire::decode_relay(line.trim_end()).unwrap_or_else(|e| panic!("{e}: {line}"))
    }

    fn answer(&mut self, id: u64, answer: Answer) {
        self.send_raw(&wire::encode_answer(&AnswerFrame { id, answer }));
    }

    fn send_raw(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// Close the relay's input and return (exit code, rest of stdout, stderr).
    fn stop(mut self) -> (i32, String, String) {
        drop(self.stdin.take());
        let mut rest = String::new();
        self.stdout.read_to_string(&mut rest).unwrap();
        let (code, _, err) = wait(self.child, Duration::from_secs(10));
        (code, rest, err)
    }
}

fn final_frame(rest: &str) -> mitzo_relay::control::FinalReport {
    match wire::decode_relay(rest.trim_end()) {
        Ok(RelayFrame::Final(f)) => f,
        other => panic!("expected the final frame, got {other:?}: {rest}"),
    }
}

#[test]
fn a_no_is_refused_with_its_reason_and_nothing_is_forwarded() {
    let mut r = Running::start(&[]);
    for (id, reason, status) in [(1, NoReason::DailyCap, 429), (2, NoReason::GateClosed, 503)] {
        let req = r.request();
        assert_eq!(
            r.frame(),
            RelayFrame::Ask(Ask::request(id, Route::Messages))
        );
        r.answer(id, Answer::No(reason));
        let resp = req.join().unwrap();
        assert!(resp.starts_with(&format!("HTTP/1.1 {status}")), "{resp}");
        assert!(resp.contains(reason.code()), "{resp}");
        assert!(resp.contains("x-should-retry: false"), "{resp}");
    }
    let (code, rest, err) = r.stop();
    assert_eq!(code, 0, "{err}");
    let f = final_frame(&rest);
    assert_eq!((f.asks, f.yes, f.no, f.unanswered), (2, 0, 2, 0));
}

#[test]
fn an_unanswered_ask_is_refused_and_a_late_yes_is_reported_not_forwarded() {
    let mut r = Running::start(&["--answer-timeout", "1"]);
    let req = r.request();
    assert_eq!(r.frame(), RelayFrame::Ask(Ask::request(1, Route::Messages)));
    let resp = req.join().unwrap();
    assert!(resp.starts_with("HTTP/1.1 503"), "{resp}");
    assert!(resp.contains("host_unanswered"), "{resp}");
    // The yes arrives after the relay refused: it is reported, not acted on.
    r.answer(1, Answer::Yes);
    assert_eq!(
        r.frame(),
        RelayFrame::Report(Report::request(
            1,
            Outcome::NotForwarded {
                reason: NotForwarded::AnswerLate
            }
        ))
    );
    let (code, rest, err) = r.stop();
    assert_eq!(code, 0, "{err}");
    let f = final_frame(&rest);
    assert_eq!(
        (f.asks, f.yes, f.unanswered, f.late_yes, f.reported),
        (1, 0, 1, 1, 0)
    );
}

#[test]
fn a_host_that_breaks_the_protocol_stops_the_relay() {
    for (text, code) in [
        ("not json\n", "control_not_json"),
        (
            "{\"v\":2,\"type\":\"answer\",\"id\":5,\"answer\":\"yes\"}\n",
            "control_answer_unknown_id",
        ),
        (
            "{\"v\":1,\"type\":\"answer\",\"id\":1,\"answer\":\"yes\"}\n",
            "control_version",
        ),
    ] {
        let mut r = Running::start(&[]);
        r.send_raw(text);
        let (exit, rest, err) = r.stop();
        assert_eq!(exit, 4, "{code}: {err}");
        assert!(err.contains(code), "expected {code}, got {err}");
        // It still sends its final frame.
        final_frame(&rest);
    }
}

#[test]
fn concurrent_asks_reach_the_host_in_order_through_host_end() {
    // The host's driver refuses any ask whose ID is not above the last one,
    // so this fails if two connections' asks are written out of order. The
    // host says no to all, so nothing is forwarded.
    // The host reads the relay's whole output through HostEnd, from `ready`.
    let si = stand_in();
    let mut child = spawn(ARGS);
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(enrolment("anthropic-api-key", "none", &si, SECRET).as_bytes())
        .unwrap();
    stdin.flush().unwrap();
    let sink = AnswerSink::new(stdin);
    let mut end = HostEnd::new(BufReader::new(child.stdout.take().unwrap()), sink.clone());
    let port = end.wait_ready().unwrap();
    let host = Arc::new(LocalBudget::new(0));
    let serving = {
        let host = host.clone();
        std::thread::spawn(move || end.serve(&*host))
    };
    let requests: Vec<_> = (0..16).map(|_| request(port, si.clone())).collect();
    for t in requests {
        let resp = t.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 429"), "{resp}");
        assert!(resp.contains("session_budget"), "{resp}");
    }
    drop(sink.close());
    let last = serving
        .join()
        .unwrap()
        .expect("the relay kept the protocol");
    assert_eq!((last.asks, last.no, last.yes), (16, 16, 0));
    let ids: Vec<u64> = host.state().asks.iter().map(|a| a.id).collect();
    assert_eq!(ids, (1..=16).collect::<Vec<_>>());
    let (code, _, err) = wait(child, Duration::from_secs(10));
    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_pending_ask_is_refused_when_the_host_closes_the_channel() {
    let mut r = Running::start(&[]);
    let req = r.request();
    assert_eq!(r.frame(), RelayFrame::Ask(Ask::request(1, Route::Messages)));
    let (code, rest, _) = r.stop();
    assert_eq!(code, 0);
    let resp = req.join().unwrap();
    assert!(resp.starts_with("HTTP/1.1 503"), "{resp}");
    assert!(resp.contains("host_unavailable"), "{resp}");
    let f = final_frame(&rest);
    assert_eq!((f.asks, f.yes, f.unanswered), (1, 0, 1));
}

#[test]
fn the_budget_is_not_the_relays_and_the_answer_timeout_is_bounded() {
    let (exit, _, err) = refused_with(&["--name", "x", "--model", "m", "--budget", "3"], "");
    assert_eq!(exit, 2);
    assert!(err.contains("usage_unknown_argument"), "{err}");
    for value in ["0", "601", "x", "-1"] {
        let (exit, _, err) = refused_with(
            &["--name", "x", "--model", "m", "--answer-timeout", value],
            "",
        );
        assert_eq!(exit, 2, "{value}");
        assert!(
            err.contains("usage_answer_timeout_invalid"),
            "{value}: {err}"
        );
    }
    let (exit, _, err) = refused_with(
        &[
            "--name",
            "x",
            "--model",
            "m",
            "--answer-timeout",
            "1",
            "--answer-timeout",
            "2",
        ],
        "",
    );
    assert_eq!(exit, 2);
    assert!(err.contains("usage_answer_timeout_repeated"), "{err}");
}

#[test]
fn the_provider_and_its_base_url_are_checked_start_settings() {
    let base = ["--name", "x", "--model", "m"];
    // Built at run time: the literal form reads as an address to the
    // repository's public-safety check.
    let with_userinfo = format!("https://u:p{}gw.example.com", '@');
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--provider", "OpenAI"], "usage_provider_unknown"),
        // The provider names its wire API; there is no bare "openai".
        (vec!["--provider", "openai"], "usage_provider_unknown"),
        (vec!["--provider", "anthropic"], "usage_provider_unknown"),
        (vec!["--provider", "vertex"], "usage_provider_unknown"),
        (
            vec!["--provider", "openai-chat", "--provider", "openai-chat"],
            "usage_provider_repeated",
        ),
        (
            vec!["--provider", "openai-chat", "--model", "m2"],
            "usage_model_not_one",
        ),
        (
            vec![
                "--provider",
                "openai-chat",
                "--profile",
                "claude-code-2.1.322",
            ],
            "usage_profile_provider_mismatch",
        ),
        (
            vec!["--provider", "openai-responses", "--model", "m2"],
            "usage_model_not_one",
        ),
        (
            vec![
                "--provider",
                "openai-responses",
                "--profile",
                "claude-code-2.1.322",
            ],
            "usage_profile_provider_mismatch",
        ),
        // Each profile names its provider, whichever flag comes first.
        (
            vec!["--profile", "codex-0.171.0"],
            "usage_profile_provider_mismatch",
        ),
        (
            vec!["--profile", "codex-0.171.0", "--provider", "openai-chat"],
            "usage_profile_provider_mismatch",
        ),
        (
            vec!["--base-url", "http://api.openai.com"],
            "base_url_scheme",
        ),
        (vec!["--base-url", &with_userinfo], "base_url_userinfo"),
        (
            vec!["--base-url", "https://gw.example.com/a?b=c"],
            "base_url_path",
        ),
        (
            vec![
                "--base-url",
                "https://a.example.com",
                "--base-url",
                "https://b.example.com",
            ],
            "usage_base_url_repeated",
        ),
    ];
    for (extra, code) in cases {
        let mut args = base.to_vec();
        args.extend(extra.iter().copied());
        let (exit, out, err) = refused_with(&args, "");
        assert_eq!(exit, 2, "{extra:?}: {err}");
        assert!(err.contains(code), "{extra:?}: expected {code}, got {err}");
        assert!(out.is_empty());
    }
    // An OpenAI relay with one model and a gateway address starts; nothing is
    // asked, so nothing is forwarded.
    let r = Running::start_with(
        &[
            "--name",
            "oa",
            "--provider",
            "openai-chat",
            "--base-url",
            "https://gateway.example.com/openai",
            "--model",
            "gpt-test",
        ],
        "openai-api-key",
        "relay-test-openai-key-EEEE-zz",
    );
    let (code, rest, err) = r.stop();
    assert_eq!(code, 0, "{err}");
    assert_eq!(final_frame(&rest).asks, 0);
    // So does a Responses relay with the Codex profile.
    let r = Running::start_with(
        &[
            "--name",
            "codex",
            "--provider",
            "openai-responses",
            "--model",
            "gpt-test",
            "--profile",
            "codex-0.171.0",
        ],
        "openai-api-key",
        "relay-test-openai-key-EEEE-zz",
    );
    let (code, rest, err) = r.stop();
    assert_eq!(code, 0, "{err}");
    assert_eq!(final_frame(&rest).asks, 0);
}

#[test]
fn a_kind_the_provider_does_not_take_will_not_start() {
    let si = stand_in();
    for (provider, kind, model) in [
        ("openai-chat", "anthropic-api-key", "gpt-test"),
        ("openai-chat", "anthropic-oauth", "gpt-test"),
        ("openai-responses", "anthropic-api-key", "gpt-test"),
        ("openai-responses", "anthropic-oauth", "gpt-test"),
        ("anthropic-messages", "openai-api-key", "m"),
    ] {
        let (exit, out, err) = refused_with(
            &["--name", "x", "--provider", provider, "--model", model],
            &enrolment(kind, "none", &si, "relay-test-credential-value-KKKK-zz"),
        );
        assert_eq!(exit, 3, "{provider} {kind}: {err}");
        assert!(err.contains("credential_kind_not_supported"), "{err}");
        assert!(out.is_empty());
    }
    // The old spellings are gone, not aliased.
    for kind in ["api-key", "oauth-bearer"] {
        let (exit, _, err) = refused_with(ARGS, &enrolment(kind, "none", &si, SECRET));
        assert_eq!(exit, 2, "{kind}");
        assert!(err.contains("credential_kind_unknown"), "{kind}: {err}");
    }
}
