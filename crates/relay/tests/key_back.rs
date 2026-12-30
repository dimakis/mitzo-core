//! A provider's error never carries the credential back to the agent (crate
//! policy, section 3c; `RELAY-key-back`), against a stub TLS upstream that
//! quotes it in every way the rule covers, for each provider and kind.

mod common;

use common::*;
use mitzo_relay::control::{LocalBudget, Outcome as ControlOutcome, UpstreamRefusal};
use mitzo_relay::policy::CODEX_0_171_0;
use mitzo_relay::{AccessRecord, CredentialKind, Limits, Outcome, Provider, RequestPolicy};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Words of the provider's that the agent may read only in a clean answer.
const WORDS: &str = "stub-provider-words";
/// Most of an error answer the relay holds, head and body.
const HELD: usize = 64 * 1024;

/// One way to run a model relay: the provider, the kind of credential and a
/// value of that kind.
struct Setup {
    provider: Provider,
    kind: CredentialKind,
    secret: &'static str,
    /// How much of `secret` every value of its kind starts with.
    prefix: &'static str,
}

const SETUPS: [Setup; 5] = [
    Setup {
        provider: Provider::AnthropicMessages,
        kind: CredentialKind::AnthropicApiKey,
        secret: "sk-ant-api03-relay-test-back-aaBBccDD-Kq7z",
        prefix: "sk-ant-api",
    },
    Setup {
        provider: Provider::AnthropicMessages,
        kind: CredentialKind::AnthropicOauth,
        secret: "sk-ant-oat01-relay-test-back-aaBBccDD-Kq7z",
        prefix: "sk-ant-oat",
    },
    Setup {
        provider: Provider::OpenAiChat,
        kind: CredentialKind::OpenAiApiKey,
        secret: "sk-svcacct-relay-test-back-aaBBccDD-Kq7z",
        prefix: "sk-svcacct-",
    },
    Setup {
        provider: Provider::OpenAiResponses,
        kind: CredentialKind::OpenAiApiKey,
        secret: "sk-proj-relay-test-back-aaBBccDD-Kq7z",
        prefix: "sk-proj-",
    },
    // A value with no prefix the relay knows is all its own.
    Setup {
        provider: Provider::OpenAiResponses,
        kind: CredentialKind::OpenAiApiKey,
        secret: "relay-test-back-aaBBccDD-Kq7z",
        prefix: "",
    },
];

struct Rig {
    f: Fixture,
    host: Arc<LocalBudget>,
    setup: &'static Setup,
    sent: usize,
}

fn rig_with(setup: &'static Setup, limits: Limits) -> Rig {
    let host = Arc::new(LocalBudget::new(10_000));
    let policy = match setup.provider {
        Provider::AnthropicMessages => RequestPolicy::new(&["test-model-a"]),
        Provider::OpenAiChat => RequestPolicy::for_provider(setup.provider, &["gpt-test"]),
        Provider::OpenAiResponses => {
            RequestPolicy::for_provider(setup.provider, &["gpt-test"]).apply(&CODEX_0_171_0)
        }
    };
    let f = fixture(Options {
        kind: setup.kind,
        secret: setup.secret,
        host: Some(host.clone()),
        policy,
        limits,
        ..Default::default()
    });
    Rig {
        f,
        host,
        setup,
        sent: 0,
    }
}

fn rig(setup: &'static Setup) -> Rig {
    rig_with(setup, Limits::default())
}

/// What one request came to: what the agent read, the relay's access record
/// and what the host was told.
struct Got {
    resp: Resp,
    all: Vec<u8>,
    record: AccessRecord,
    report: ControlOutcome,
}

impl Rig {
    /// Have the provider answer with these bytes, then keep the connection
    /// open for `open`.
    fn answer(&mut self, bytes: &[u8], open: Duration) -> Got {
        self.f.stub.set(Mode::Raw(bytes.to_vec(), open));
        let a = self.f.relay.local_addr();
        let auth = bearer(&self.f.stand_in);
        let r = match self.setup.provider {
            Provider::AnthropicMessages => post(a, "/v1/messages", Some(&auth), MSG),
            Provider::OpenAiChat => self.openai(
                "/v1/chat/completions",
                r#"{"model":"gpt-test","messages":[{"role":"user","content":"hi"}]}"#,
            ),
            Provider::OpenAiResponses => self.openai(
                "/v1/responses",
                r#"{"model":"gpt-test","input":[{"role":"user","content":[{"type":"input_text","text":"hi"}]}],"stream":true,"store":false}"#,
            ),
        };
        self.sent += 1;
        // The access record is written after the answer.
        let end = Instant::now() + Duration::from_secs(5);
        while self.f.log.records().len() < self.sent && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        let records = self.f.log.records();
        let reports = self.host.state().reports;
        assert_eq!((records.len(), reports.len()), (self.sent, self.sent));
        let mut all = r.head.clone().into_bytes();
        all.extend_from_slice(&r.body);
        Got {
            resp: r,
            all,
            record: records[self.sent - 1].clone(),
            report: reports[self.sent - 1].outcome,
        }
    }

    fn openai(&self, target: &str, body: &str) -> Resp {
        let req = format!(
            "POST {target} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\n{}\r\ncontent-length: {}\r\n\r\n{body}",
            bearer(&self.f.stand_in),
            body.len()
        );
        raw(self.f.relay.local_addr(), req.as_bytes())
    }

    /// The agent got `status` with a fixed text of the relay's, and nothing
    /// of the provider's; the host was told what became of the request, as if
    /// the answer had passed on.
    fn assert_replaced(&self, g: &Got, status: u16, outcome: Outcome, why: &str) {
        let at = format!("{:?} {status} {why}", self.setup.provider);
        let text = String::from_utf8_lossy(&g.all);
        assert_eq!(g.resp.status, status, "{at}: {text}");
        assert!(!text.contains(WORDS), "{at}: {text}");
        assert!(!text.contains("x-provider"), "{at}: {text}");
        self.assert_no_part_of_the_key(&text, &at);
        let e: serde_json::Value = serde_json::from_slice(&g.resp.body).unwrap();
        let said = e["error"]["message"].as_str().unwrap();
        assert!(said.ends_with(outcome.code()), "{at}: {said}");
        let ty = match status {
            401 => "authentication_error",
            403 => "permission_error",
            429 => "rate_limit_error",
            500 => "api_error",
            529 => "overloaded_error",
            _ => "invalid_request_error",
        };
        assert_eq!(e["error"]["type"], ty, "{at}");
        match self.setup.provider {
            Provider::AnthropicMessages => assert_eq!(e["type"], "error"),
            _ => assert_eq!(e["error"]["code"], outcome.code()),
        }
        // Whether to try again follows from the status, as it would have.
        assert!(!text.contains("x-should-retry"), "{at}: {text}");
        assert_eq!(
            (g.record.status, g.record.upstream_status, g.record.outcome),
            (status, Some(status), outcome),
            "{at}"
        );
        self.assert_no_part_of_the_key(&g.record.to_json("test").to_string(), &at);
    }

    /// Checked here on its own terms, not with the relay's own search: no
    /// eight characters of the key in a row, prefix and all, and not its tail.
    fn assert_no_part_of_the_key(&self, text: &str, at: &str) {
        let key = self.setup.secret;
        for i in 0..=key.len() - 8 {
            assert!(!text.contains(&key[i..i + 8]), "{at}: {text}");
        }
        assert!(!text.contains(&key[key.len() - 4..]), "{at}: {text}");
    }
}

fn expected_report(status: u16) -> ControlOutcome {
    match UpstreamRefusal::from_status(status) {
        Some(reason) => ControlOutcome::UpstreamRefused {
            reason,
            upstream_status: status,
            reset_at: None,
        },
        None => ControlOutcome::Completed {
            upstream_status: status,
        },
    }
}

fn body(says: &str) -> String {
    format!(r#"{{"error":{{"type":"stub_error","message":"{WORDS} {says}"}}}}"#)
}

/// An answer with a length and one more header line.
fn sized(status: u16, header: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status} Stub\r\ncontent-type: application/json\r\n{header}content-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// An answer in chunks of `size` bytes, ended by `trailers`.
fn chunked(status: u16, body: &str, size: usize, trailers: &str) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status} Stub\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n"
    )
    .into_bytes();
    for c in body.as_bytes().chunks(size) {
        out.extend_from_slice(format!("{:x}\r\n", c.len()).as_bytes());
        out.extend_from_slice(c);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("0\r\n{trailers}\r\n").as_bytes());
    out
}

/// Every answer that quotes `key`, with a name for each.
fn quoting(status: u16, s: &Setup) -> Vec<(&'static str, Vec<u8>)> {
    let key = s.secret;
    let own = &key[s.prefix.len()..];
    let tail = &key[key.len() - 4..];
    let masked = format!("{}***{tail}", s.prefix);
    let clean = body("no");
    vec![
        ("whole, body", sized(status, "", &body(key))),
        ("first eight, body", sized(status, "", &body(&own[..8]))),
        (
            "eight in the middle, body",
            sized(status, "", &body(&own[5..13])),
        ),
        ("masked, body", sized(status, "", &body(&masked))),
        (
            "whole, header",
            sized(status, &format!("x-provider: {key}\r\n"), &clean),
        ),
        (
            "eight, header",
            sized(
                status,
                &format!("x-provider: a{}b\r\n", &own[3..11]),
                &clean,
            ),
        ),
        (
            "masked, header",
            sized(status, &format!("x-provider: {masked}\r\n"), &clean),
        ),
        (
            "whole, split over chunks",
            chunked(status, &body(key), 3, ""),
        ),
        ("masked, in chunks", chunked(status, &body(&masked), 2, "")),
        (
            "whole, trailer",
            chunked(status, &clean, 50, &format!("x-provider: {key}\r\n")),
        ),
        (
            "tail, reason phrase",
            format!("HTTP/1.1 {status} {tail}\r\ncontent-length: 0\r\n\r\n").into_bytes(),
        ),
    ]
}

#[test]
fn a_quote_of_the_key_never_reaches_the_agent() {
    for s in &SETUPS {
        let mut r = rig(s);
        for status in [400, 401, 403, 429, 500, 529] {
            let outcome = if status == 401 {
                Outcome::CredentialRefused
            } else {
                Outcome::AnswerWithheld
            };
            for (why, answer) in quoting(status, s) {
                let g = r.answer(&answer, Duration::ZERO);
                r.assert_replaced(&g, status, outcome, why);
                assert_eq!(g.report, expected_report(status), "{status} {why}");
            }
        }
    }
}

/// Nothing in a 401 is passed on, whether or not it quotes the key.
#[test]
fn a_401_is_always_the_relays_own() {
    for s in &SETUPS {
        let mut r = rig(s);
        for answer in [
            sized(401, "x-provider: a\r\n", &body("no")),
            sized(401, "content-encoding: gzip\r\n", &body("no")),
        ] {
            let g = r.answer(&answer, Duration::ZERO);
            r.assert_replaced(&g, 401, Outcome::CredentialRefused, "clean");
            assert_eq!(g.report, expected_report(401));
        }
    }
}

#[test]
fn an_answer_the_relay_cannot_show_to_be_clean_is_withheld() {
    let clean = body("no");
    let head = |lines: &str| format!("HTTP/1.1 429 Stub\r\n{lines}\r\n{clean}").into_bytes();
    let n = clean.len();
    let cases = [
        ("gzip", sized(429, "content-encoding: gzip\r\n", &clean)),
        (
            "two codings",
            sized(429, "Content-Encoding: identity, br\r\n", &clean),
        ),
        (
            "a coding on a line the relay can't read",
            sized(429, "content-encoding : gzip\r\n", &clean),
        ),
        (
            "a coding after a bare line feed",
            sized(429, "x-a: b\ncontent-encoding: gzip\r\n", &clean),
        ),
        (
            "a coded transfer",
            head("transfer-encoding: gzip, chunked\r\n"),
        ),
        (
            "two lengths",
            head(&format!("content-length: {n}\r\ncontent-length: {n}\r\n")),
        ),
        (
            "a length and chunks",
            head("content-length: 5\r\ntransfer-encoding: chunked\r\n"),
        ),
        ("a length that is no number", head("content-length: +5\r\n")),
        ("shorter than its length", head("content-length: 5000\r\n")),
        ("longer than its length", head("content-length: 5\r\n")),
        ("chunks that stop", head("transfer-encoding: chunked\r\n")),
    ];
    for s in &SETUPS {
        let mut r = rig(s);
        for (why, answer) in &cases {
            let g = r.answer(answer, Duration::ZERO);
            r.assert_replaced(&g, 429, Outcome::AnswerWithheld, why);
            assert_eq!(g.report, expected_report(429), "{why}");
        }
    }
}

#[test]
fn an_answer_over_the_size_is_withheld() {
    let of = |total: usize| {
        let head = sized(500, "", "").len();
        // The length has five digits here and one there.
        let a = sized(500, "", &"x".repeat(total - head - 4));
        assert_eq!(a.len(), total);
        a
    };
    let open = |total: usize| {
        let mut a = b"HTTP/1.1 500 Stub\r\n\r\n".to_vec();
        a.resize(total, b'x');
        a
    };
    for s in &SETUPS {
        let mut r = rig(s);
        for make in [&of as &dyn Fn(usize) -> Vec<u8>, &open] {
            let fits = make(HELD);
            let g = r.answer(&fits, Duration::ZERO);
            assert!(g.all == fits, "{} bytes of {HELD}", g.all.len());
            assert_eq!(g.record.outcome, Outcome::Forwarded);
            let g = r.answer(&make(HELD + 1), Duration::ZERO);
            r.assert_replaced(&g, 500, Outcome::AnswerWithheld, "one byte over");
            assert_eq!(g.report, expected_report(500));
        }
    }
}

/// A usage limit's own details still arrive, with the provider's headers. The
/// near misses are the most the rule lets through: the known prefix, seven
/// characters of the key and three of its tail.
#[test]
fn a_clean_error_passes_unchanged_byte_for_byte() {
    for s in &SETUPS {
        let mut r = rig(s);
        let key = s.secret;
        let own = &key[s.prefix.len()..];
        let near = format!(
            "keys start with {} not {} or {}",
            s.prefix,
            &own[..7],
            &key[key.len() - 3..]
        );
        for status in [400, 403, 404, 429, 500, 529] {
            let headers = "Retry-After: 3600\r\nx-provider: caf\u{e9}\r\nx-provider: two\r\n";
            for answer in [
                sized(status, headers, &body(&near)),
                sized(status, "content-encoding: identity\r\n", &body("no")),
                sized(status, "", ""),
                chunked(status, &body(&near), 7, ""),
                chunked(status, &body(&near), 4000, "x-provider: t\r\n"),
                format!("HTTP/1.1 {status}\r\n\r\n{}", body(&near)).into_bytes(),
            ] {
                let g = r.answer(&answer, Duration::ZERO);
                assert!(
                    g.all == answer,
                    "{:?}: {} is not {}",
                    s.provider,
                    String::from_utf8_lossy(&g.all),
                    String::from_utf8_lossy(&answer)
                );
                assert_eq!(
                    (g.record.status, g.record.outcome, g.record.response_bytes),
                    (status, Outcome::Forwarded, answer.len() as u64)
                );
                assert_eq!(g.report, expected_report(status));
            }
        }
    }
}

/// A success is streamed, so nothing of it is held or searched.
#[test]
fn a_success_is_not_changed() {
    for s in &SETUPS {
        let mut r = rig(s);
        let answer = sized(200, &format!("x-provider: {}\r\n", s.secret), &body("yes"));
        let g = r.answer(&answer, Duration::ZERO);
        assert!(g.all == answer);
        assert_eq!(g.record.outcome, Outcome::Forwarded);
    }
}

/// An answer that is whole goes on at once, though the provider keeps the
/// connection open.
#[test]
fn a_whole_answer_does_not_wait_for_the_connection_to_close() {
    let mut r = rig(&SETUPS[0]);
    for answer in [
        sized(429, "", &body("no")),
        chunked(429, &body("no"), 9, "x-a: b\r\n"),
    ] {
        let began = Instant::now();
        let g = r.answer(&answer, Duration::from_secs(5));
        assert!(g.all == answer);
        assert!(began.elapsed() < Duration::from_secs(4));
    }
}

/// An error that stops arriving keeps its status; the host is told of the
/// timeout, as it is for any answer.
#[test]
fn an_error_that_stalls_is_replaced_and_reported_as_a_timeout() {
    let limits = Limits {
        upstream_idle_timeout: Duration::from_millis(300),
        ..Default::default()
    };
    let mut r = rig_with(&SETUPS[3], limits);
    let half = format!("HTTP/1.1 500 Stub\r\ncontent-length: 900\r\n\r\n{WORDS}");
    let g = r.answer(half.as_bytes(), Duration::from_secs(2));
    r.assert_replaced(&g, 500, Outcome::UpstreamTimeout, "stalled");
    assert_eq!(g.report, ControlOutcome::UpstreamTimeout);
}
