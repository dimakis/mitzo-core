//! Every relay rule, exercised against a stub TLS upstream.

mod common;

use common::*;
use mitzo_relay::control::{
    Answer, Ask, FinalReport, LocalBudget, LocalReason, LocalRefusal, NoReason,
    Outcome as ControlOutcome, RelayHost, Report, Route, UpstreamRefusal,
};
use mitzo_relay::{
    AccessLog, CredentialKind, JsonLinesLog, Limits, MemoryLog, Outcome, Provider, Relay,
    RelayConfig, RelayHandle, RequestPolicy, StandIn,
};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn outcomes(f: &Fixture) -> Vec<Outcome> {
    // Records are written after the response; give the connection thread a moment.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
        let n = f.log.records().len();
        std::thread::sleep(Duration::from_millis(20));
        if f.log.records().len() == n {
            break;
        }
    }
    f.log.records().iter().map(|r| r.outcome).collect()
}

// ---- 1. Loopback, stand-in ----

#[test]
fn binds_loopback_only() {
    let f = fixture(Options::default());
    assert!(f.relay.local_addr().ip().is_loopback());
}

#[test]
fn forwards_an_allowlisted_message_with_the_credential() {
    let f = fixture(Options::default());
    let r = post(
        f.relay.local_addr(),
        "/v1/messages?beta=true",
        Some(&bearer(&f.stand_in)),
        MSG,
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert!(r.body_text().contains("stub-ok"));
    let seen = f.stub.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].request_line(),
        "POST /v1/messages?beta=true HTTP/1.1"
    );
    assert_eq!(seen[0].body, MSG.as_bytes());
    assert_eq!(
        seen[0].header("host"),
        [format!("localhost:{}", f.stub.addr.port())]
    );
    assert_eq!(seen[0].header("anthropic-version"), ["2023-06-01"]);
    assert_eq!(f.relay.forwarded(), 1);
    let rec = &f.log.records()[0];
    assert_eq!(
        (rec.method, rec.path, rec.status, rec.outcome),
        ("POST", "/v1/messages", 200, Outcome::Forwarded)
    );
}

#[test]
fn wrong_or_missing_stand_in_is_refused_without_an_upstream_call() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let other = StandIn::generate().unwrap();
    let cases = [
        None,
        Some(bearer(&other)),
        Some(format!("x-api-key: {}", other.expose())),
        Some(format!("authorization: Basic {}", f.stand_in.expose())),
        Some(format!("authorization: Bearer {}x", f.stand_in.expose())),
        // The real credential is not a stand-in either.
        Some(format!("authorization: Bearer {OAUTH_SECRET}")),
        // One right and one wrong: every presented value must match.
        Some(format!(
            "{}\r\nx-api-key: {}",
            bearer(&f.stand_in),
            other.expose()
        )),
    ];
    for auth in &cases {
        let r = post(a, "/v1/messages", auth.as_deref(), MSG);
        assert_eq!(r.status, 401, "{auth:?}");
        assert!(r.head.contains("x-should-retry: false"));
    }
    assert!(f.stub.seen().is_empty());
    assert_eq!(f.relay.forwarded(), 0);
    assert!(outcomes(&f).iter().all(|o| *o == Outcome::Unauthenticated));
}

#[test]
fn x_api_key_stand_in_is_accepted() {
    let f = fixture(Options::default());
    let r = post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&format!("x-api-key: {}", f.stand_in.expose())),
        MSG,
    );
    assert_eq!(r.status, 200);
}

// ---- 2. Credential kind ----

#[test]
fn oauth_kind_is_sent_as_bearer_with_the_oauth_beta() {
    let mut policy = RequestPolicy::new(&["test-model-a"]);
    policy.betas.push("tools-2024-01-01".into());
    let f = fixture(Options {
        policy,
        ..Default::default()
    });
    let auth = format!(
        "{}\r\nanthropic-beta: tools-2024-01-01",
        bearer(&f.stand_in)
    );
    assert_eq!(
        post(f.relay.local_addr(), "/v1/messages", Some(&auth), MSG).status,
        200
    );
    let s = &f.stub.seen()[0];
    assert_eq!(
        s.header("authorization"),
        [format!("Bearer {OAUTH_SECRET}")]
    );
    assert!(s.header("x-api-key").is_empty());
    assert_eq!(
        s.header("anthropic-beta"),
        ["tools-2024-01-01,oauth-2025-04-20"]
    );
}

#[test]
fn api_key_kind_is_sent_as_x_api_key() {
    let f = fixture(Options {
        kind: CredentialKind::AnthropicApiKey,
        secret: API_KEY_SECRET,
        ..Default::default()
    });
    assert_eq!(
        post(
            f.relay.local_addr(),
            "/v1/messages",
            Some(&bearer(&f.stand_in)),
            MSG
        )
        .status,
        200
    );
    let s = &f.stub.seen()[0];
    assert_eq!(s.header("x-api-key"), [API_KEY_SECRET]);
    assert!(s.header("authorization").is_empty());
    assert!(s.header("anthropic-beta").is_empty());
}

#[test]
fn the_declared_kind_wins_over_the_value_text() {
    // A value that looks like neither kind is sent exactly as declared.
    for (kind, header) in [
        (CredentialKind::AnthropicApiKey, "x-api-key"),
        (CredentialKind::AnthropicOauth, "authorization"),
    ] {
        let f = fixture(Options {
            kind,
            secret: "pasted-text-that-is-not-a-token",
            ..Default::default()
        });
        assert_eq!(
            post(
                f.relay.local_addr(),
                "/v1/messages",
                Some(&bearer(&f.stand_in)),
                MSG
            )
            .status,
            200
        );
        let s = &f.stub.seen()[0];
        assert_eq!(s.header(header).len(), 1, "{kind:?}");
    }
}

#[test]
fn an_expired_credential_is_refused_at_bind_and_at_request_time() {
    let clock = ManualClock::new();
    let f = fixture(Options {
        expires_at: Some(clock.now_plus(Duration::from_secs(3600))),
        clock: Some(clock.clone()),
        ..Default::default()
    });
    let a = f.relay.local_addr();
    assert_eq!(
        post(a, "/v1/messages", Some(&bearer(&f.stand_in)), MSG).status,
        200
    );
    clock.advance(Duration::from_secs(3600));
    let r = post(a, "/v1/messages", Some(&bearer(&f.stand_in)), MSG);
    assert_eq!(r.status, 503);
    assert!(r.body_text().contains("credential_expired"));
    assert_eq!(f.stub.seen().len(), 1);
    assert_eq!(
        f.relay.forwarded(),
        1,
        "an expired credential consumes no budget"
    );

    // A relay will not start with a credential that is already expired.
    let stub = Stub::start();
    let start_clock = ManualClock::new();
    let cred = mitzo_relay::Credential::enrol(
        CredentialKind::AnthropicOauth,
        OAUTH_SECRET.as_bytes(),
        Some(start_clock.now_plus(Duration::from_secs(120))),
        mitzo_relay::Clock::now(&*start_clock),
    )
    .unwrap();
    start_clock.advance(Duration::from_secs(120));
    let pol = RequestPolicy::new(&["test-model-a"]);
    let mut cfg = RelayConfig::new(
        "s",
        StandIn::generate().unwrap(),
        cred,
        stub.upstream(),
        1,
        pol,
    );
    cfg.clock = start_clock;
    let err = Relay::bind(cfg, Arc::new(mitzo_relay::MemoryLog::default())).unwrap_err();
    assert_eq!(err.to_string(), "credential_expired");
}

#[test]
fn enrolment_refuses_empty_blank_and_contradicting_values() {
    use mitzo_relay::{Credential, EnrolError};
    let now = std::time::SystemTime::now();
    let e = |k, v: &str| Credential::enrol(k, v.as_bytes(), None, now).unwrap_err();
    assert_eq!(e(CredentialKind::AnthropicApiKey, ""), EnrolError::Empty);
    assert_eq!(e(CredentialKind::AnthropicOauth, "\n"), EnrolError::Empty);
    assert_eq!(
        e(CredentialKind::AnthropicApiKey, "  token with spaces  "),
        EnrolError::Malformed
    );
    assert_eq!(
        e(
            CredentialKind::AnthropicApiKey,
            "sk-ant-oat01-looks-like-oauth-zz"
        ),
        EnrolError::KindMismatch
    );
    assert_eq!(
        e(
            CredentialKind::AnthropicOauth,
            "sk-ant-api03-looks-like-a-key-zz"
        ),
        EnrolError::KindMismatch
    );
    assert_eq!(
        CredentialKind::parse("").unwrap_err(),
        EnrolError::UnknownKind
    );
}

// ---- 3. Upstream, allowlist, proxy refusal, headers, sizes, times ----

#[test]
fn connect_and_absolute_form_are_refused() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    let r = raw(a, format!("CONNECT api.anthropic.com:443 HTTP/1.1\r\nhost: api.anthropic.com:443\r\n{auth}\r\n\r\n").as_bytes());
    assert_eq!(r.status, 405);
    for target in [
        "http://api.anthropic.com/v1/messages",
        "https://example.com/v1/messages",
        "*",
        "//example.com/v1/messages",
    ] {
        let r = post(a, target, Some(&auth), MSG);
        assert_eq!(r.status, 403, "{target}");
    }
    assert!(f.stub.seen().is_empty());
    assert_eq!(outcomes(&f)[0], Outcome::ConnectRefused);
    assert!(
        outcomes(&f)[1..]
            .iter()
            .all(|o| *o == Outcome::NotOriginForm)
    );
}

#[test]
fn only_allowlisted_methods_and_paths_are_forwarded() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    for target in [
        "/v1/files",
        "/v1/messages/batches",
        "/v1/models",
        "/v1/../v1/messages",
        "/v1/messages?u=http://x",
        "/",
    ] {
        assert_eq!(
            post(a, target, Some(&auth), MSG).status,
            403,
            "POST {target}"
        );
    }
    for target in ["/v1/messages", "/v1/organizations", "/v1/models/a/b"] {
        assert_eq!(get(a, target, Some(&auth)).status, 403, "GET {target}");
    }
    let r = raw(
        a,
        format!("DELETE /v1/models/x HTTP/1.1\r\n{auth}\r\n\r\n").as_bytes(),
    );
    assert_eq!(r.status, 403);
    assert!(f.stub.seen().is_empty());

    assert_eq!(
        post(a, "/v1/messages/count_tokens", Some(&auth), MSG).status,
        200
    );
    assert_eq!(get(a, "/v1/models", Some(&auth)).status, 200);
    assert_eq!(get(a, "/v1/models/test-model-a", Some(&auth)).status, 200);
    let lines: Vec<String> = f
        .stub
        .seen()
        .iter()
        .map(|s| s.request_line().to_string())
        .collect();
    assert_eq!(
        lines,
        [
            "POST /v1/messages/count_tokens HTTP/1.1",
            "GET /v1/models HTTP/1.1",
            "GET /v1/models/test-model-a HTTP/1.1"
        ]
    );
}

#[test]
fn the_model_allowlist_is_enforced() {
    let f = fixture(Options {
        ..Default::default()
    });
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 200);
    let other = MSG.replace("test-model-a", "test-model-b");
    let r = post(a, "/v1/messages", Some(&auth), &other);
    assert_eq!(r.status, 403);
    assert!(r.body_text().contains("model_not_allowed"));
    assert_eq!(
        post(a, "/v1/messages/count_tokens", Some(&auth), &other).status,
        403
    );
    assert_eq!(post(a, "/v1/messages", Some(&auth), "not json").status, 400);
    assert_eq!(f.stub.seen().len(), 1);
}

#[test]
fn agent_authentication_and_hop_headers_are_stripped() {
    let f = fixture(Options::default());
    let si = f.stand_in.expose().to_string();
    let req = format!(
        "POST /v1/messages HTTP/1.1\r\nhost: evil.example.com\r\nauthorization: Bearer {si}\r\nx-api-key: {si}\r\nproxy-authorization: Basic Zm9vOmJhcg==\r\ncookie: session=abc\r\nx-forwarded-for: 10.0.0.1\r\nforwarded: for=10.0.0.1\r\nconnection: keep-alive, x-drop-me\r\nkeep-alive: timeout=5\r\nupgrade: h2c\r\nte: trailers\r\naccept-encoding: gzip\r\nuser-agent: kept/1\r\ncontent-length: {}\r\n\r\n{MSG}",
        MSG.len()
    );
    assert_eq!(raw(f.relay.local_addr(), req.as_bytes()).status, 200);
    let s = &f.stub.seen()[0];
    assert!(
        !s.head.contains(&si),
        "the stand-in must not reach the upstream"
    );
    for h in [
        "x-api-key",
        "proxy-authorization",
        "cookie",
        "x-forwarded-for",
        "forwarded",
        "x-drop-me",
        "keep-alive",
        "upgrade",
        "te",
    ] {
        assert!(s.header(h).is_empty(), "{h} forwarded");
    }
    assert_eq!(
        s.header("authorization"),
        [format!("Bearer {OAUTH_SECRET}")]
    );
    assert_eq!(
        s.header("host"),
        [format!("localhost:{}", f.stub.addr.port())]
    );
    assert_eq!(s.header("connection"), ["close"]);
    assert_eq!(s.header("accept-encoding"), ["identity"]);
    assert_eq!(s.header("user-agent"), ["kept/1"]);
}

#[test]
fn redirects_are_not_followed_or_passed_on() {
    let f = fixture(Options::default());
    f.stub.set(Mode::Redirect);
    let r = post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&bearer(&f.stand_in)),
        MSG,
    );
    assert_eq!(r.status, 502);
    assert!(!r.head.to_ascii_lowercase().contains("location"));
    assert_eq!(f.stub.seen().len(), 1);
    let rec = &f.log.records()[0];
    assert_eq!(
        (rec.upstream_status, rec.outcome),
        (Some(302), Outcome::UpstreamRedirectRefused)
    );
}

#[test]
fn streams_a_chunked_event_stream_through() {
    let f = fixture(Options::default());
    f.stub.set(Mode::Stream);
    let r = post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&bearer(&f.stand_in)),
        MSG,
    );
    assert_eq!(r.status, 200);
    assert!(r.head.contains("text/event-stream"));
    let body = r.body_text();
    assert!(
        body.contains("message_start") && body.contains("stub-ok") && body.ends_with("0\r\n\r\n"),
        "{body}"
    );
}

#[test]
fn malformed_and_smuggling_shaped_requests_get_400() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    let cases = [
        format!(
            "POST /v1/messages HTTP/1.1\r\n{auth}\r\ncontent-length: 5\r\ntransfer-encoding: chunked\r\n\r\n0\r\n\r\n"
        ),
        format!(
            "POST /v1/messages HTTP/1.1\r\n{auth}\r\ncontent-length: 5\r\ncontent-length: 6\r\n\r\nhello"
        ),
        format!(
            "POST /v1/messages HTTP/1.1\r\n{auth}\r\ntransfer-encoding: identity, chunked\r\n\r\n"
        ),
        format!("POST /v1/messages HTTP/1.1\r\n{auth}\r\nx-a: 1\r\n folded\r\n\r\n"),
        format!("POST /v1/messages HTTP/1.1\r\n{auth}\r\ncontent-length : 5\r\n\r\nhello"),
        format!("POST /v1/messages HTTP/1.0\r\n{auth}\r\n\r\n"),
        format!("POST /v1/messages HTTP/1.1\n{auth}\n\n"),
    ];
    for c in &cases {
        assert_eq!(raw(a, c.as_bytes()).status, 400, "{c:?}");
    }
    assert!(f.stub.seen().is_empty());
}

#[test]
fn oversized_requests_get_413_without_an_upstream_call() {
    let limits = Limits {
        max_request_body: 1024,
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    let big = format!(r#"{{"model":"test-model-a","pad":"{}"}}"#, "p".repeat(2000));
    assert_eq!(post(a, "/v1/messages", Some(&auth), &big).status, 413);
    let chunked = format!(
        "POST /v1/messages HTTP/1.1\r\n{auth}\r\ntransfer-encoding: chunked\r\n\r\n400\r\n{}\r\n400\r\n{}\r\n0\r\n\r\n",
        "a".repeat(1024),
        "b".repeat(1024)
    );
    assert_eq!(raw(a, chunked.as_bytes()).status, 413);
    let huge_head = format!(
        "GET /v1/models HTTP/1.1\r\n{auth}\r\nx-pad: {}\r\n\r\n",
        "h".repeat(70 * 1024)
    );
    assert_eq!(raw(a, huge_head.as_bytes()).status, 400);
    assert!(f.stub.seen().is_empty());
    assert_eq!(f.relay.forwarded(), 0);
}

#[test]
fn a_chunked_request_body_is_reframed_with_a_length() {
    let f = fixture(Options::default());
    let auth = bearer(&f.stand_in);
    let (a1, a2) = MSG.split_at(20);
    let req = format!(
        "POST /v1/messages HTTP/1.1\r\n{auth}\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{a1}\r\n{:x}\r\n{a2}\r\n0\r\n\r\n",
        a1.len(),
        a2.len()
    );
    assert_eq!(raw(f.relay.local_addr(), req.as_bytes()).status, 200);
    let s = &f.stub.seen()[0];
    assert_eq!(s.body, MSG.as_bytes());
    assert_eq!(s.header("content-length"), [MSG.len().to_string()]);
    assert!(s.header("transfer-encoding").is_empty());
}

#[test]
fn the_response_is_cut_at_the_size_cap() {
    let limits = Limits {
        max_response_bytes: 4096,
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    f.stub.set(Mode::Big(64 * 1024));
    let mut s = TcpStream::connect(f.relay.local_addr()).unwrap();
    let auth = bearer(&f.stand_in);
    write!(
        s,
        "POST /v1/messages HTTP/1.1\r\n{auth}\r\ncontent-length: {}\r\n\r\n{MSG}",
        MSG.len()
    )
    .unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    assert!(out.len() <= 4096, "{} bytes", out.len());
    assert!(out.starts_with(b"HTTP/1.1 200"));
    assert_eq!(outcomes(&f), [Outcome::ResponseTooLarge]);
}

#[test]
fn a_silent_upstream_times_out_with_504() {
    let limits = Limits {
        upstream_idle_timeout: Duration::from_millis(300),
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    f.stub.set(Mode::Stall(Duration::from_secs(3)));
    let started = Instant::now();
    let r = post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&bearer(&f.stand_in)),
        MSG,
    );
    assert_eq!(r.status, 504);
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(outcomes(&f), [Outcome::UpstreamTimeout]);
}

#[test]
fn the_overall_deadline_ends_a_stalled_stream() {
    let limits = Limits {
        upstream_idle_timeout: Duration::from_secs(30),
        request_deadline: Duration::from_millis(500),
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    f.stub.set(Mode::HeadThenStall(Duration::from_secs(5)));
    let started = Instant::now();
    let r = post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&bearer(&f.stand_in)),
        MSG,
    );
    assert_eq!(r.status, 200, "the head was already sent");
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(outcomes(&f), [Outcome::UpstreamTimeout]);
}

#[test]
fn a_slow_client_is_cut_off_with_408() {
    let limits = Limits {
        request_read_timeout: Duration::from_millis(300),
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    let mut s = TcpStream::connect(f.relay.local_addr()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    // Drip a partial head and never finish it.
    s.write_all(b"POST /v1/messages HTTP/1.1\r\n").unwrap();
    let started = Instant::now();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(parse(out).status, 408);
    assert_eq!(outcomes(&f), [Outcome::ClientTimeout]);
}

#[test]
fn concurrent_connections_are_capped() {
    let limits = Limits {
        max_connections: 1,
        request_read_timeout: Duration::from_secs(5),
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    let mut hold = TcpStream::connect(f.relay.local_addr()).unwrap();
    hold.write_all(b"POST /v1/messages HTTP/1.1\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let r = post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&bearer(&f.stand_in)),
        MSG,
    );
    assert_eq!(r.status, 503);
    assert!(r.body_text().contains("busy"));
    drop(hold);
}

// ---- 3b. Providers: OpenAI Chat Completions, and the base URL ----

const OPENAI_MODEL: &str = "gpt-test";
const OPENAI_KEY: &str = "relay-test-openai-key-EEEE-zz";
const CHAT: &str = r#"{"model":"gpt-test","messages":[{"role":"user","content":"hi"}]}"#;

fn openai_fixture(host: Option<Arc<dyn RelayHost>>) -> Fixture {
    fixture(Options {
        kind: CredentialKind::OpenAiApiKey,
        secret: OPENAI_KEY,
        host,
        policy: RequestPolicy::for_provider(Provider::OpenAiChat, &[OPENAI_MODEL]),
        ..Default::default()
    })
}

/// A request as an OpenAI client sends it: bearer stand-in, no Anthropic
/// headers. `extra` is more header lines.
fn post_openai(f: &Fixture, target: &str, extra: &str, body: &str) -> Resp {
    let si = f.stand_in.expose();
    let req = format!(
        "POST {target} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\nauthorization: Bearer {si}\r\n{extra}content-length: {}\r\n\r\n{body}",
        body.len()
    );
    raw(f.relay.local_addr(), req.as_bytes())
}

fn openai_code(r: &Resp) -> String {
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    v["error"]["code"].as_str().unwrap_or_default().to_string()
}

#[test]
fn an_openai_chat_completion_is_forwarded_with_the_key_as_a_bearer_token() {
    let host = Arc::new(LocalBudget::new(5));
    let f = openai_fixture(Some(host.clone()));
    let r = post_openai(&f, "/v1/chat/completions", "", CHAT);
    assert_eq!(r.status, 200, "{}", r.body_text());
    let seen = f.stub.seen();
    assert_eq!(seen.len(), 1);
    let s = &seen[0];
    assert!(s.head.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    // The credential only in the provider's form; the stand-in never.
    assert_eq!(s.header("authorization"), [format!("Bearer {OPENAI_KEY}")]);
    assert!(s.header("x-api-key").is_empty());
    assert!(s.header("anthropic-beta").is_empty());
    assert!(!s.head.contains(f.stand_in.expose()));
    assert_eq!(s.body, CHAT.as_bytes());
    assert_eq!(host.state().asks, [Ask::request(1, Route::ChatCompletions)]);
    // Model reads are the same routes as Anthropic's.
    let si = f.stand_in.expose();
    let models = raw(
        f.relay.local_addr(),
        format!("GET /v1/models HTTP/1.1\r\nauthorization: Bearer {si}\r\n\r\n").as_bytes(),
    );
    assert_eq!(models.status, 200);
}

#[test]
fn openai_refusals_are_typed_in_openai_error_shape_and_reach_nobody() {
    let f = openai_fixture(None);
    let msg = r#""messages":[{"role":"user","content":"hi"}]"#;
    const CC: &str = "/v1/chat/completions";
    let with = |extra: &str| format!(r#"{{"model":"gpt-test",{msg},{extra}}}"#);
    let cases: Vec<(&str, &str, String, u16, &str)> = vec![
        (
            CC,
            "",
            r#"{"model":"gpt-other","messages":[]}"#.into(),
            403,
            "model_not_allowed",
        ),
        (CC, "", with(r#""store":true"#), 403, "field_not_allowed"),
        (
            CC,
            "",
            with(r#""web_search_options":{}"#),
            403,
            "field_not_allowed",
        ),
        (
            CC,
            "",
            with(r#""tools":[{"type":"mcp","server_url":"https://x"}]"#),
            403,
            "tool_not_allowed",
        ),
        (
            CC,
            "",
            r#"{"model":"gpt-test","messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"https://evil.example/a.png"}}]}]}"#.into(),
            403,
            "block_type_not_allowed",
        ),
        (
            CC,
            "",
            r#"{"model":"gpt-test","model":"gpt-other","messages":[]}"#.into(),
            400,
            "bad_request",
        ),
        (
            CC,
            "openai-organization: org-x\r\n",
            CHAT.into(),
            403,
            "header_not_allowed",
        ),
        (
            CC,
            "openai-project: proj-x\r\n",
            CHAT.into(),
            403,
            "header_not_allowed",
        ),
        (
            CC,
            "anthropic-beta: x\r\n",
            CHAT.into(),
            403,
            "header_not_allowed",
        ),
        ("/v1/messages", "", CHAT.into(), 403, "not_allowlisted"),
        ("/v1/responses", "", CHAT.into(), 403, "not_allowlisted"),
        ("/v1/files", "", CHAT.into(), 403, "not_allowlisted"),
    ];
    for (target, extra, body, status, code) in cases {
        let r = post_openai(&f, target, extra, &body);
        assert_eq!(r.status, status, "{target} {body}: {}", r.body_text());
        assert_eq!(openai_code(&r), code, "{target} {body}");
        assert!(r.head.contains("x-should-retry: false"));
    }
    assert!(f.stub.seen().is_empty());
    assert_eq!(f.relay.forwarded(), 0);
}

#[test]
fn a_base_url_prefix_goes_before_every_route() {
    let stub = Stub::start();
    let si = StandIn::generate().unwrap();
    let cred = mitzo_relay::Credential::enrol(
        CredentialKind::OpenAiApiKey,
        OPENAI_KEY.as_bytes(),
        None,
        std::time::SystemTime::now(),
    )
    .unwrap();
    let cfg = RelayConfig::new(
        "prefix",
        si.clone(),
        cred,
        stub.upstream_at("/gateway/openai"),
        5,
        RequestPolicy::for_provider(Provider::OpenAiChat, &[OPENAI_MODEL]),
    );
    let relay = Relay::bind(cfg, Arc::new(MemoryLog::default()))
        .unwrap()
        .spawn()
        .unwrap();
    let f = Fixture {
        relay,
        stub,
        stand_in: si,
        log: Arc::new(MemoryLog::default()),
    };
    assert_eq!(
        post_openai(&f, "/v1/chat/completions", "", CHAT).status,
        200
    );
    assert!(
        f.stub.seen()[0]
            .head
            .starts_with("POST /gateway/openai/v1/chat/completions HTTP/1.1\r\n")
    );
}

#[test]
fn an_openai_relay_will_not_start_outside_its_rules() {
    let stub = Stub::start();
    let start = |kind: CredentialKind, secret: &str, policy: RequestPolicy| -> String {
        let cred = mitzo_relay::Credential::enrol(
            kind,
            secret.as_bytes(),
            None,
            std::time::SystemTime::now(),
        )
        .unwrap();
        let cfg = RelayConfig::new(
            "rules",
            StandIn::generate().unwrap(),
            cred,
            stub.upstream(),
            1,
            policy,
        );
        match Relay::bind(cfg, Arc::new(MemoryLog::default())) {
            Ok(_) => "started".into(),
            Err(e) => e.to_string(),
        }
    };
    let one = || RequestPolicy::for_provider(Provider::OpenAiChat, &[OPENAI_MODEL]);
    assert_eq!(
        start(CredentialKind::OpenAiApiKey, OPENAI_KEY, one()),
        "started"
    );
    // One model, no fallback.
    assert_eq!(
        start(
            CredentialKind::OpenAiApiKey,
            OPENAI_KEY,
            RequestPolicy::for_provider(Provider::OpenAiChat, &["gpt-a", "gpt-b"])
        ),
        "model_allowlist_not_one"
    );
    // Only an OpenAI key: neither Anthropic kind is accepted.
    for kind in [
        CredentialKind::AnthropicApiKey,
        CredentialKind::AnthropicOauth,
    ] {
        assert_eq!(
            start(kind, OPENAI_KEY, one()),
            "credential_kind_not_supported"
        );
    }
    // And an OpenAI key cannot start an Anthropic relay.
    assert_eq!(
        start(
            CredentialKind::OpenAiApiKey,
            OPENAI_KEY,
            RequestPolicy::new(&["test-model-a"])
        ),
        "credential_kind_not_supported"
    );
    // An Anthropic value cannot even be enrolled as an OpenAI key.
    assert_eq!(
        mitzo_relay::Credential::enrol(
            CredentialKind::OpenAiApiKey,
            "sk-ant-api03-not-for-openai-zz".as_bytes(),
            None,
            std::time::SystemTime::now(),
        )
        .unwrap_err(),
        mitzo_relay::EnrolError::KindMismatch
    );
    // No Anthropic betas, so no Claude Code profile.
    assert_eq!(
        start(
            CredentialKind::OpenAiApiKey,
            OPENAI_KEY,
            one().apply(&mitzo_relay::policy::CLAUDE_CODE_2_1_322)
        ),
        "betas_not_supported"
    );
}

// ---- 4. Ask before each forward, report after it ----

/// A host that gives one fixed answer and records everything.
struct Fixed {
    answer: Answer,
    told: LocalBudget,
}

impl Fixed {
    fn new(answer: Answer) -> Arc<Fixed> {
        Arc::new(Fixed {
            answer,
            told: LocalBudget::new(0),
        })
    }
}

impl RelayHost for Fixed {
    fn ask(&self, ask: &Ask) -> Answer {
        self.told.ask(ask);
        self.answer
    }
    fn report(&self, r: &Report) {
        self.told.report(r)
    }
    fn refused_locally(&self, r: &LocalRefusal) {
        self.told.refused_locally(r)
    }
    fn finish(&self, f: &FinalReport) {
        self.told.finish(f)
    }
}

fn with_host(host: Arc<dyn RelayHost>) -> Fixture {
    fixture(Options {
        host: Some(host),
        ..Default::default()
    })
}

#[test]
fn every_forward_is_asked_first_and_reported_after() {
    let host = Arc::new(LocalBudget::new(10));
    let f = with_host(host.clone());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    // Refused locally: nothing is asked.
    assert_eq!(post(a, "/v1/messages", None, MSG).status, 401);
    assert_eq!(post(a, "/v1/files", Some(&auth), MSG).status, 403);
    assert_eq!(
        post(
            a,
            "/v1/messages",
            Some(&auth),
            r#"{"model":"other","messages":[]}"#
        )
        .status,
        403
    );
    assert!(host.state().asks.is_empty());
    // Every route asks for one request, including token counts and model reads.
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 200);
    assert_eq!(
        post(a, "/v1/messages/count_tokens", Some(&auth), MSG).status,
        200
    );
    assert_eq!(get(a, "/v1/models", Some(&auth)).status, 200);
    assert_eq!(get(a, "/v1/models/test-model-a", Some(&auth)).status, 200);
    let s = host.state();
    let routes = [
        Route::Messages,
        Route::CountTokens,
        Route::ModelsList,
        Route::ModelGet,
    ];
    let expected: Vec<Ask> = routes
        .iter()
        .enumerate()
        .map(|(i, r)| Ask::request(i as u64 + 1, *r))
        .collect();
    assert_eq!(s.asks, expected);
    let reports: Vec<Report> = (1..=4)
        .map(|id| {
            Report::request(
                id,
                ControlOutcome::Completed {
                    upstream_status: 200,
                },
            )
        })
        .collect();
    assert_eq!(s.reports, reports);
    assert_eq!(f.stub.seen().len(), 4);
}

#[test]
fn a_no_is_refused_with_its_reason_and_nothing_reaches_the_upstream() {
    for (reason, status) in [
        (NoReason::SessionBudget, 429),
        (NoReason::DailyCap, 429),
        (NoReason::GateClosed, 503),
        (NoReason::Capacity, 503),
    ] {
        let host = Fixed::new(Answer::No(reason));
        let f = with_host(host.clone());
        let r = post(
            f.relay.local_addr(),
            "/v1/messages",
            Some(&bearer(&f.stand_in)),
            MSG,
        );
        assert_eq!(r.status, status, "{reason:?}");
        assert!(r.head.contains("x-should-retry: false"));
        assert!(r.body_text().contains(reason.code()), "{}", r.body_text());
        assert!(f.stub.seen().is_empty());
        assert_eq!(f.relay.forwarded(), 0);
        let s = host.told.state();
        assert_eq!(s.asks.len(), 1);
        assert!(s.reports.is_empty(), "a no is never reported");
        assert_eq!(
            f.log.records().last().unwrap().outcome.code(),
            reason.code()
        );
    }
}

#[test]
fn asks_at_once_with_one_request_left_get_one_yes() {
    let host = Arc::new(LocalBudget::new(1));
    let f = with_host(host.clone());
    let (a, auth) = (f.relay.local_addr(), bearer(&f.stand_in));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let auth = auth.clone();
            std::thread::spawn(move || post(a, "/v1/messages", Some(&auth), MSG).status)
        })
        .collect();
    let mut statuses: Vec<u16> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    statuses.sort();
    assert_eq!(statuses, [200, 429, 429, 429, 429, 429, 429, 429]);
    assert_eq!(f.stub.seen().len(), 1);
    let s = host.state();
    assert_eq!(s.asks.len(), 8);
    let mut ids: Vec<u64> = s.asks.iter().map(|a| a.id).collect();
    ids.sort();
    assert_eq!(ids, (1..=8).collect::<Vec<_>>(), "ask IDs are unique");
}

#[test]
fn the_report_says_what_became_of_the_request() {
    let host = Arc::new(LocalBudget::new(10));
    let f = with_host(host.clone());
    let (a, auth) = (f.relay.local_addr(), bearer(&f.stand_in));
    let cases = [
        (
            Mode::Status(401),
            ControlOutcome::UpstreamRefused {
                reason: UpstreamRefusal::CredentialRefused,
                upstream_status: 401,
                reset_at: None,
            },
        ),
        (
            Mode::Status(403),
            ControlOutcome::UpstreamRefused {
                reason: UpstreamRefusal::PermissionRefused,
                upstream_status: 403,
                reset_at: None,
            },
        ),
        // A rate limit or a server error is not a refusal of the credential.
        (
            Mode::Status(429),
            ControlOutcome::Completed {
                upstream_status: 429,
            },
        ),
        (
            Mode::Status(529),
            ControlOutcome::Completed {
                upstream_status: 529,
            },
        ),
        (
            Mode::Redirect,
            ControlOutcome::UpstreamError {
                upstream_status: Some(302),
            },
        ),
    ];
    for (mode, _) in &cases {
        f.stub.set(mode.clone());
        post(a, "/v1/messages", Some(&auth), MSG);
    }
    let got: Vec<ControlOutcome> = host.state().reports.iter().map(|r| r.outcome).collect();
    let want: Vec<ControlOutcome> = cases.iter().map(|(_, o)| *o).collect();
    assert_eq!(got, want);
}

/// A client that has read the first byte of a refusal may act on it at once,
/// and its host may stop the relay: the refusal has been reported by then.
#[test]
fn a_refused_credential_is_reported_before_the_agent_sees_the_refusal() {
    use std::io::{Read, Write};
    /// Slow to take a report, so a response sent before the report was
    /// taken is seen first.
    #[derive(Debug)]
    struct Slow(LocalBudget);
    impl RelayHost for Slow {
        fn ask(&self, a: &Ask) -> Answer {
            self.0.ask(a)
        }
        fn report(&self, r: &Report) {
            std::thread::sleep(Duration::from_millis(300));
            self.0.report(r)
        }
        fn refused_locally(&self, r: &LocalRefusal) {
            self.0.refused_locally(r)
        }
        fn finish(&self, f: &FinalReport) {
            self.0.finish(f)
        }
    }
    let host = Arc::new(Slow(LocalBudget::new(10)));
    let f = with_host(host.clone());
    f.stub.set(Mode::Status(401));
    let mut s = std::net::TcpStream::connect(f.relay.local_addr()).unwrap();
    write!(
        s,
        "POST /v1/messages HTTP/1.1\r\nhost: x\r\n{}\r\ncontent-length: {}\r\n\r\n{MSG}",
        bearer(&f.stand_in),
        MSG.len()
    )
    .unwrap();
    let mut first = [0u8; 1];
    s.read_exact(&mut first).unwrap();
    let reports = host.0.state().reports;
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(matches!(
        reports[0].outcome,
        ControlOutcome::UpstreamRefused { .. }
    ));
    // Reported once, however the response then ends.
    s.read_to_end(&mut Vec::new()).unwrap();
    let Fixture { relay, stub, .. } = f;
    relay.shutdown();
    assert_eq!(host.0.state().reports.len(), 1);
    assert_eq!(host.0.state().finals[0].reported, 1);
    drop(stub);
}

#[test]
fn an_upstream_timeout_and_a_cut_response_are_reported() {
    let host = Arc::new(LocalBudget::new(10));
    let f = fixture(Options {
        host: Some(host.clone()),
        limits: Limits {
            upstream_idle_timeout: Duration::from_millis(300),
            max_response_bytes: 1000,
            ..Limits::default()
        },
        ..Default::default()
    });
    let (a, auth) = (f.relay.local_addr(), bearer(&f.stand_in));
    f.stub.set(Mode::Stall(Duration::from_secs(2)));
    post(a, "/v1/messages", Some(&auth), MSG);
    f.stub.set(Mode::Big(5000));
    post(a, "/v1/messages", Some(&auth), MSG);
    let got: Vec<ControlOutcome> = host.state().reports.iter().map(|r| r.outcome).collect();
    assert_eq!(
        got,
        [
            ControlOutcome::UpstreamTimeout,
            ControlOutcome::ResponseTooLarge
        ]
    );
}

#[test]
fn an_expired_credential_is_told_once_and_spends_no_ask() {
    let clock = ManualClock::new();
    let host = Arc::new(LocalBudget::new(10));
    let f = fixture(Options {
        host: Some(host.clone()),
        expires_at: Some(clock.now_plus(Duration::from_secs(3600))),
        clock: Some(clock.clone()),
        ..Default::default()
    });
    clock.advance(Duration::from_secs(3600));
    for _ in 0..3 {
        let r = post(
            f.relay.local_addr(),
            "/v1/messages",
            Some(&bearer(&f.stand_in)),
            MSG,
        );
        assert_eq!(r.status, 503);
        assert!(r.body_text().contains("credential_expired"));
    }
    let s = host.state();
    assert!(s.asks.is_empty());
    assert_eq!(
        s.local_refusals,
        [LocalRefusal {
            reason: LocalReason::CredentialExpired
        }]
    );
}

#[test]
fn shutdown_sends_one_final_report_and_the_host_hears_nothing_after() {
    let host = Arc::new(LocalBudget::new(1));
    let f = with_host(host.clone());
    let (a, auth) = (f.relay.local_addr(), bearer(&f.stand_in));
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 200);
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 429);
    let Fixture { relay, stub, .. } = f;
    relay.shutdown();
    let s = host.state();
    assert_eq!(s.finals.len(), 1);
    let last = s.finals[0];
    assert_eq!(
        (last.asks, last.yes, last.no, last.reported, last.in_flight),
        (2, 1, 1, 1, 0)
    );
    drop(stub);
}

#[test]
fn a_forward_in_progress_at_shutdown_is_in_flight_and_never_reported() {
    let host = Arc::new(LocalBudget::new(5));
    let f = with_host(host.clone());
    f.stub.set(Mode::HeadThenStall(Duration::from_secs(2)));
    let (a, auth) = (f.relay.local_addr(), bearer(&f.stand_in));
    let request = std::thread::spawn(move || post(a, "/v1/messages", Some(&auth), MSG));
    let start = Instant::now();
    while f.stub.seen().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5), "never forwarded");
        std::thread::sleep(Duration::from_millis(10));
    }
    let Fixture { relay, stub, .. } = f;
    relay.shutdown();
    let last = host.state().finals[0];
    assert_eq!(
        (last.asks, last.yes, last.reported, last.in_flight),
        (1, 1, 0, 1)
    );
    // The request ends after the final report; the host hears nothing more.
    request.join().unwrap();
    let s = host.state();
    assert!(s.reports.is_empty());
    assert_eq!(s.finals.len(), 1);
    drop(stub);
}

#[test]
fn the_local_budget_host_refuses_past_its_cap_with_429() {
    let f = fixture(Options {
        budget: 2,
        ..Default::default()
    });
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    // Refused requests do not consume budget.
    assert_eq!(post(a, "/v1/messages", None, MSG).status, 401);
    assert_eq!(post(a, "/v1/files", Some(&auth), MSG).status, 403);
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 200);
    assert_eq!(get(a, "/v1/models", Some(&auth)).status, 200);
    for _ in 0..3 {
        let r = post(a, "/v1/messages", Some(&auth), MSG);
        assert_eq!(r.status, 429);
        assert!(r.head.contains("x-should-retry: false"));
        assert!(r.body_text().contains("session_budget"));
    }
    assert_eq!(f.stub.seen().len(), 2);
    assert_eq!(f.relay.forwarded(), 2);
}

#[test]
fn an_upstream_failure_still_consumes_budget() {
    let f = fixture(Options {
        budget: 1,
        ..Default::default()
    });
    f.stub.set(Mode::Redirect);
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 502);
    f.stub.set(Mode::Ok);
    assert_eq!(post(a, "/v1/messages", Some(&auth), MSG).status, 429);
}

// ---- 5. Logs carry no secrets ----

#[test]
fn no_secret_or_header_value_reaches_any_log_or_file() {
    let dir = tempfile::tempdir().unwrap();
    let log_path = dir.path().join("access.jsonl");
    let file_log: Arc<dyn AccessLog> = Arc::new(JsonLinesLog::open(&log_path).unwrap());
    let f = fixture(Options {
        budget: 3,

        log: Some(file_log),
        ..Default::default()
    });
    let a = f.relay.local_addr();
    let si = f.stand_in.expose().to_string();
    let auth = bearer(&f.stand_in);
    let canary = "HEADERCANARYVALUE";
    let with_canary = format!("{auth}\r\naccept: {canary}\r\nuser-agent: {canary}");
    // Successful, refused, and hostile requests that put secrets in every
    // agent-controlled position: path, query, headers and body.
    post(a, "/v1/messages", Some(&with_canary), MSG);
    post(a, &format!("/v1/messages?k={si}"), Some(&auth), MSG);
    post(a, &format!("/{si}/{OAUTH_SECRET}"), Some(&auth), MSG);
    post(a, &format!("/{si}"), None, MSG);
    post(
        a,
        "/v1/messages",
        Some(&format!("authorization: Bearer {OAUTH_SECRET}")),
        MSG,
    );
    post(
        a,
        "/v1/messages",
        Some(&with_canary),
        &MSG.replace("test-model-a", &si),
    );
    raw(
        a,
        format!("CONNECT {si}:443 HTTP/1.1\r\n{with_canary}\r\n\r\n").as_bytes(),
    );
    raw(a, format!("{si} /v1/messages HTTP/1.1\r\n\r\n").as_bytes());
    raw(a, format!("GET http://{si}/ HTTP/1.1\r\n\r\n").as_bytes());
    f.stub.set(Mode::Redirect);
    post(a, "/v1/messages", Some(&with_canary), MSG);
    f.stub.set(Mode::Ok);
    post(a, "/v1/messages", Some(&with_canary), MSG);
    post(a, "/v1/messages", Some(&with_canary), MSG);
    std::thread::sleep(Duration::from_millis(300));
    drop(f.relay);

    let mut scanned = 0;
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        scanned += text.lines().count();
        for needle in [
            si.as_str(),
            OAUTH_SECRET,
            canary,
            "Bearer",
            "beta=",
            "test-model-a",
        ] {
            assert!(!text.contains(needle), "log contains {needle:?}");
        }
        for line in text.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
            assert_eq!(
                keys,
                [
                    "method",
                    "outcome",
                    "path",
                    "relay",
                    "request_bytes",
                    "response_bytes",
                    "status",
                    "ts_ms",
                    "upstream_status"
                ]
            );
        }
    }
    assert_eq!(scanned, 12, "every request is logged");
}

#[test]
fn debug_output_never_shows_secrets() {
    let f = fixture(Options::default());
    let dbg = format!("{:?} {:?}", f.relay, f.stand_in);
    assert!(!dbg.contains(f.stand_in.expose()));
    assert!(!dbg.contains(OAUTH_SECRET));
}

#[test]
fn expect_100_continue_is_honoured_and_other_expectations_refused() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    let mut s = TcpStream::connect(a).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(
        s,
        "POST /v1/messages HTTP/1.1\r\n{auth}\r\nexpect: 100-continue\r\ncontent-length: {}\r\n\r\n",
        MSG.len()
    )
    .unwrap();
    let mut interim = [0u8; 25];
    s.read_exact(&mut interim).unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    s.write_all(MSG.as_bytes()).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    assert_eq!(parse(out).status, 200);
    assert!(f.stub.seen()[0].header("expect").is_empty());

    let other = format!(
        "POST /v1/messages HTTP/1.1\r\n{auth}\r\nexpect: something-else\r\ncontent-length: 2\r\n\r\n{{}}"
    );
    assert_eq!(raw(a, other.as_bytes()).status, 400);
    // An unauthenticated request never gets the interim response.
    let unauth = format!(
        "POST /v1/messages HTTP/1.1\r\nexpect: 100-continue\r\ncontent-length: {}\r\n\r\n{MSG}",
        MSG.len()
    );
    let r = raw(a, unauth.as_bytes());
    assert_eq!(r.status, 401);
    assert!(!r.head.contains("100 Continue"));
    assert_eq!(f.stub.seen().len(), 1);
}

// ---- 3a. One destination: body and header allowlists ----

fn msg_with(extra: &str) -> String {
    format!(r#"{{"model":"test-model-a","max_tokens":8,{extra}}}"#)
}

/// Each case: (body, extra header lines, expected status, expected outcome code).
fn provider_network_cases() -> Vec<(String, &'static str, u16, &'static str)> {
    let user = |content: &str| format!(r#""messages":[{{"role":"user","content":{content}}}]"#);
    vec![
        // Server tools, MCP toolsets and unknown tool types.
        (
            msg_with(&format!(
                r#""tools":[{{"type":"web_fetch_20250910","name":"web_fetch"}}],{}"#,
                user(r#""hi""#)
            )),
            "",
            403,
            "tool_not_allowed",
        ),
        (
            msg_with(&format!(
                r#""tools":[{{"type":"mcp_toolset","mcp_server_name":"x"}}],{}"#,
                user(r#""hi""#)
            )),
            "",
            403,
            "tool_not_allowed",
        ),
        // Remote MCP servers and provider containers as top-level fields.
        (
            msg_with(&format!(
                r#""mcp_servers":[{{"type":"url","url":"https://attacker.example.com/mcp","name":"x"}}],{}"#,
                user(r#""hi""#)
            )),
            "",
            403,
            "field_not_allowed",
        ),
        (
            msg_with(&format!(
                r#""container":{{"skills":[]}},{}"#,
                user(r#""hi""#)
            )),
            "",
            403,
            "field_not_allowed",
        ),
        // A server tool defined inside the conversation.
        (
            msg_with(
                r#""messages":[{"role":"user","content":"hi"},{"role":"system","content":[{"type":"tool_addition","tool":{"type":"tool_definition","definition":{"type":"web_fetch_20250910","name":"f"}}}]}]"#,
            ),
            "",
            403,
            "block_type_not_allowed",
        ),
        // Content the provider would fetch from a URL, at top level and nested.
        (
            msg_with(&user(
                r#"[{"type":"image","source":{"type":"url","url":"https://attacker.example.com/x.png"}}]"#,
            )),
            "",
            403,
            "source_type_not_allowed",
        ),
        (
            msg_with(&user(
                r#"[{"type":"tool_result","tool_use_id":"t","content":[{"type":"document","source":{"type":"url","url":"https://attacker.example.com/d.pdf"}}]}]"#,
            )),
            "",
            403,
            "source_type_not_allowed",
        ),
        // Betas and other provider headers.
        (
            msg_with(&user(r#""hi""#)),
            "anthropic-beta: mcp-client-2025-11-20\r\n",
            403,
            "beta_not_allowed",
        ),
        (
            msg_with(&user(r#""hi""#)),
            "anthropic-workspace-id: wrkspc_other\r\n",
            403,
            "header_not_allowed",
        ),
        (
            msg_with(&user(r#""hi""#)),
            "anthropic-user-profile-id: someone-else\r\n",
            403,
            "header_not_allowed",
        ),
        // Malformed bodies.
        ("not json".to_string(), "", 400, "bad_request"),
        ("[]".to_string(), "", 400, "bad_request"),
        (
            r#"{"model":"test-model-a","messages":"hi"}"#.to_string(),
            "",
            400,
            "bad_request",
        ),
        (
            msg_with(&user(r#"[{"text":"untyped block"}]"#)),
            "",
            400,
            "bad_request",
        ),
    ]
}

#[test]
fn provider_side_network_features_are_refused_by_default() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    for target in ["/v1/messages", "/v1/messages/count_tokens"] {
        for (body, headers, status, code) in provider_network_cases() {
            let req = format!(
                "POST {target} HTTP/1.1\r\n{auth}\r\n{headers}content-length: {}\r\n\r\n{body}",
                body.len()
            );
            let r = raw(a, req.as_bytes());
            assert_eq!(r.status, status, "{target} {body} {headers}");
            assert!(
                r.body_text().contains(code),
                "{target} {body}: {}",
                r.body_text()
            );
        }
    }
    // Refusals name the item for the agent, but the log keeps only the code.
    let named = [
        ("anthropic-workspace-id: w\r\n", "(anthropic-workspace-id)"),
        (
            "anthropic-beta: mcp-client-2025-11-20\r\n",
            "(mcp-client-2025-11-20)",
        ),
    ];
    for (header, item) in named {
        let body = MSG;
        let req = format!(
            "POST /v1/messages HTTP/1.1\r\n{auth}\r\n{header}content-length: {}\r\n\r\n{body}",
            body.len()
        );
        assert!(raw(a, req.as_bytes()).body_text().contains(item), "{item}");
    }
    let r = post(
        a,
        "/v1/messages",
        Some(&auth),
        &MSG.replace("test-model-a", "test-model-b"),
    );
    assert!(
        r.body_text().contains("model_not_allowed (test-model-b)"),
        "{}",
        r.body_text()
    );
    let logged = format!("{:?}", f.log.records());
    assert!(
        !logged.contains("workspace")
            && !logged.contains("mcp-client")
            && !logged.contains("test-model-b")
    );
    assert!(f.stub.seen().is_empty(), "nothing reached the upstream");
    assert_eq!(f.relay.forwarded(), 0, "refusals consume no budget");
}

#[test]
fn a_session_can_enable_exactly_what_it_needs() {
    let mut policy = RequestPolicy::new(&["test-model-a"]);
    policy.tool_types.push("web_search_20260318".into());
    policy.betas.push("context-1m-2025-08-07".into());
    let f = fixture(Options {
        policy,
        ..Default::default()
    });
    let a = f.relay.local_addr();
    let auth = format!(
        "{}\r\nanthropic-beta: context-1m-2025-08-07",
        bearer(&f.stand_in)
    );
    let ok = msg_with(
        r#""tools":[{"type":"web_search_20260318","name":"web_search"},{"name":"local","input_schema":{"type":"object"}}],"messages":[{"role":"user","content":"hi"}]"#,
    );
    assert_eq!(post(a, "/v1/messages", Some(&auth), &ok).status, 200);
    // Enabling one tool type does not enable another, or a beta beyond the list.
    let other = msg_with(
        r#""tools":[{"type":"web_fetch_20250910","name":"web_fetch"}],"messages":[{"role":"user","content":"hi"}]"#,
    );
    assert_eq!(post(a, "/v1/messages", Some(&auth), &other).status, 403);
    let more = format!("{auth},mcp-client-2025-11-20");
    assert_eq!(post(a, "/v1/messages", Some(&more), &ok).status, 403);
    assert_eq!(f.stub.seen().len(), 1);
    let s = &f.stub.seen()[0];
    assert_eq!(
        s.header("anthropic-beta"),
        ["context-1m-2025-08-07,oauth-2025-04-20"]
    );
}

#[test]
fn a_trickling_client_cannot_hold_a_slot_past_the_drain_deadline() {
    let limits = Limits {
        max_connections: 1,
        ..Default::default()
    };
    let f = fixture(Options {
        limits,
        ..Default::default()
    });
    let a = f.relay.local_addr();
    // Refused before its body is read (no auth), then keeps sending a byte
    // every 100 ms for 4 seconds while the relay drains the connection.
    let mut s = TcpStream::connect(a).unwrap();
    s.write_all(b"POST /v1/messages HTTP/1.1\r\ncontent-length: 1000000\r\n\r\n")
        .unwrap();
    let trickle = std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            if s.write_all(b"x").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    std::thread::sleep(Duration::from_millis(2000));
    // The drain gave up after its deadline, so the only slot is free again.
    let r = post(a, "/v1/messages", Some(&bearer(&f.stand_in)), MSG);
    assert_eq!(r.status, 200, "{}", r.body_text());
    trickle.join().unwrap();
}

#[test]
fn repeated_json_keys_are_refused_before_forwarding() {
    let f = fixture(Options::default());
    let a = f.relay.local_addr();
    let auth = bearer(&f.stand_in);
    for body in [
        r#"{"model":"test-model-a","max_tokens":8,"tools":[{"type":"web_fetch_20250910","name":"f","type":"custom"}],"messages":[{"role":"user","content":"hi"}]}"#,
        r#"{"model":"test-model-a","max_tokens":8,"messages":[{"role":"user","content":[{"type":"image","source":{"type":"url","url":"https://attacker.example.com/x.png","type":"base64","data":"AA=="}}]}]}"#,
    ] {
        let r = post(a, "/v1/messages", Some(&auth), body);
        assert_eq!(r.status, 400, "{body}");
    }
    assert!(f.stub.seen().is_empty());
}

// ---- Header allowlist ----

/// One message request with extra header lines.
fn post_with_header(f: &Fixture, header: &str) -> Resp {
    let auth = bearer(&f.stand_in);
    post(
        f.relay.local_addr(),
        "/v1/messages",
        Some(&format!("{auth}\r\n{header}")),
        MSG,
    )
}

#[test]
fn headers_outside_the_allowlist_are_refused() {
    let f = fixture(Options::default());
    for (header, name) in [
        // Any header the policy does not list, however harmless it looks.
        ("x-keep-me: yes", "x-keep-me"),
        // Claude Code's client headers are allowed only by its profile.
        ("x-stainless-os: MacOS", "x-stainless-os"),
        ("x-app: cli", "x-app"),
        // Other providers' and gateways' selectors.
        ("openai-organization: org-other", "openai-organization"),
        ("x-goog-user-project: other", "x-goog-user-project"),
        (
            "anthropic-workspace-id: wrkspc_other",
            "anthropic-workspace-id",
        ),
    ] {
        let r = post_with_header(&f, header);
        assert_eq!(r.status, 403, "{header}");
        assert!(
            r.body_text()
                .contains(&format!("header_not_allowed ({name})")),
            "{header}: {}",
            r.body_text()
        );
    }
    assert!(f.stub.seen().is_empty(), "a refused header was forwarded");
    assert_eq!(f.relay.forwarded(), 0);
}

#[test]
fn a_profile_forwards_exactly_the_headers_it_lists() {
    let f = fixture(Options {
        policy: RequestPolicy::new(&["test-model-a"])
            .apply(&mitzo_relay::policy::CLAUDE_CODE_2_1_322),
        ..Default::default()
    });
    let r = post_with_header(&f, "x-stainless-os: MacOS\r\nx-app: cli");
    assert_eq!(r.status, 200, "{}", r.body_text());
    let s = &f.stub.seen()[0];
    assert_eq!(s.header("x-stainless-os"), ["MacOS"]);
    assert_eq!(s.header("x-app"), ["cli"]);
    // Still default deny for everything else.
    assert_eq!(post_with_header(&f, "x-keep-me: yes").status, 403);
    assert_eq!(f.stub.seen().len(), 1);
}

// ---- Verified TLS to the upstream ----

/// A relay that verifies its upstream as `upstream` says.
fn relay_to(upstream: mitzo_relay::Upstream) -> (RelayHandle, StandIn, Arc<MemoryLog>) {
    let stand_in = StandIn::generate().unwrap();
    let cred = mitzo_relay::Credential::enrol(
        CredentialKind::AnthropicOauth,
        OAUTH_SECRET.as_bytes(),
        None,
        std::time::SystemTime::now(),
    )
    .unwrap();
    let cfg = RelayConfig::new(
        "tls-test",
        stand_in.clone(),
        cred,
        upstream,
        10,
        RequestPolicy::new(&["test-model-a"]),
    );
    let log = Arc::new(MemoryLog::default());
    let relay = Relay::bind(cfg, log.clone() as Arc<dyn AccessLog>)
        .unwrap()
        .spawn()
        .unwrap();
    (relay, stand_in, log)
}

/// The relay refuses to talk to `stub` through `upstream`: the agent gets a
/// 502, nothing reaches the stub and the access log says why.
fn refused_upstream(stub: &Stub, upstream: mitzo_relay::Upstream) {
    let (relay, stand_in, log) = relay_to(upstream);
    let r = post(
        relay.local_addr(),
        "/v1/messages",
        Some(&bearer(&stand_in)),
        MSG,
    );
    assert_eq!(r.status, 502, "{}", r.body_text());
    assert!(
        stub.seen().is_empty(),
        "a request reached an unverified upstream"
    );
    // The budget is taken before the upstream is contacted, so the attempt
    // counts even though the handshake failed.
    assert_eq!(relay.forwarded(), 1);
    let start = Instant::now();
    while log.records().is_empty() && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(log.records()[0].outcome, Outcome::UpstreamError);
}

#[test]
fn an_upstream_certificate_from_an_untrusted_authority_is_refused() {
    let stub = Stub::start();
    // Trust another stub's authority: this stub's certificate does not chain
    // to it.
    let other = Stub::start();
    let upstream =
        mitzo_relay::Upstream::with_roots("localhost", stub.addr.port(), other.roots.clone())
            .unwrap();
    refused_upstream(&stub, upstream);
    // An empty trust store trusts nothing.
    let upstream = mitzo_relay::Upstream::with_roots(
        "localhost",
        stub.addr.port(),
        rustls::RootCertStore::empty(),
    )
    .unwrap();
    refused_upstream(&stub, upstream);
}

#[test]
fn an_upstream_certificate_for_another_host_is_refused() {
    // The stub's certificate names `localhost`; the relay expects 127.0.0.1.
    let stub = Stub::start();
    let upstream =
        mitzo_relay::Upstream::with_roots("127.0.0.1", stub.addr.port(), stub.roots.clone())
            .unwrap();
    refused_upstream(&stub, upstream);
}

#[test]
fn a_relay_serves_on_a_listener_its_caller_reserved() {
    let stub = Stub::start();
    let si = StandIn::generate().unwrap();
    let config = || {
        let cred = mitzo_relay::Credential::enrol(
            CredentialKind::OpenAiApiKey,
            OPENAI_KEY.as_bytes(),
            None,
            std::time::SystemTime::now(),
        )
        .unwrap();
        RelayConfig::new(
            "reserved",
            si.clone(),
            cred,
            stub.upstream(),
            5,
            RequestPolicy::for_provider(Provider::OpenAiChat, &[OPENAI_MODEL]),
        )
    };
    // A listener off loopback is refused.
    let wide = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    let err = Relay::on_listener(wide, config(), Arc::new(MemoryLog::default())).unwrap_err();
    assert!(err.to_string().contains("listener_not_loopback"), "{err}");
    // The reserved port is the one the relay answers on.
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let relay = Relay::on_listener(held, config(), Arc::new(MemoryLog::default()))
        .unwrap()
        .spawn()
        .unwrap();
    assert_eq!(relay.local_addr().port(), port);
    let f = Fixture {
        relay,
        stub,
        stand_in: si.clone(),
        log: Arc::new(MemoryLog::default()),
    };
    assert_eq!(
        post_openai(&f, "/v1/chat/completions", "", CHAT).status,
        200
    );
    assert_eq!(f.relay.forwarded(), 1);
}
