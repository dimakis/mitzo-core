//! The `openai-responses` provider (crate policy, section 3b), against a
//! stub TLS upstream: what is forwarded and how, what is refused and in
//! what shape, and that every route asks the host first.

mod common;

use common::*;
use mitzo_relay::control::{Answer, Ask, LocalBudget, NoReason, Report, Route};
use mitzo_relay::policy::{CLAUDE_CODE_2_1_322, CODEX_0_171_0};
use mitzo_relay::{
    CredentialKind, MemoryLog, Provider, Relay, RelayConfig, RequestPolicy, StandIn,
};
use serde_json::Value;
use std::sync::Arc;

const MODEL: &str = "gpt-test";
const KEY: &str = "relay-test-openai-key-RRRR-zz";
const BODY: &str = r#"{"model":"gpt-test","input":[{"role":"user","content":[{"type":"input_text","text":"hi"}]}],"stream":true,"store":false}"#;

fn policy() -> RequestPolicy {
    RequestPolicy::for_provider(Provider::OpenAiResponses, &[MODEL]).apply(&CODEX_0_171_0)
}

fn responses_fixture(host: Option<Arc<dyn mitzo_relay::control::RelayHost>>) -> Fixture {
    fixture(Options {
        kind: CredentialKind::OpenAiApiKey,
        secret: KEY,
        host,
        policy: policy(),
        ..Default::default()
    })
}

/// A request as Codex sends it: the stand-in as a bearer token, and `extra`
/// header lines.
fn send(f: &Fixture, method: &str, target: &str, extra: &str, body: &str) -> Resp {
    let si = f.stand_in.expose();
    let req = format!(
        "{method} {target} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\nauthorization: Bearer {si}\r\n{extra}content-length: {}\r\n\r\n{body}",
        body.len()
    );
    raw(f.relay.local_addr(), req.as_bytes())
}

fn error(r: &Resp) -> Value {
    serde_json::from_slice::<Value>(&r.body).unwrap_or_default()["error"].clone()
}

#[test]
fn a_response_is_forwarded_with_only_the_relays_key_as_a_bearer_token() {
    let host = Arc::new(LocalBudget::new(5));
    let f = responses_fixture(Some(host.clone()));
    let r = send(
        &f,
        "POST",
        "/v1/responses",
        "originator: codex\r\nx-api-key: also-not-forwarded\r\ncookie: c=1\r\n",
        BODY,
    );
    // x-api-key must carry the stand-in like any authentication header.
    assert_eq!(r.status, 401, "{}", r.body_text());
    let r = send(&f, "POST", "/v1/responses", "originator: codex\r\n", BODY);
    assert_eq!(r.status, 200, "{}", r.body_text());
    let seen = f.stub.seen();
    assert_eq!(seen.len(), 1);
    let s = &seen[0];
    assert!(s.head.starts_with("POST /v1/responses HTTP/1.1\r\n"));
    assert_eq!(s.header("authorization"), [format!("Bearer {KEY}")]);
    assert!(s.header("x-api-key").is_empty());
    assert!(s.header("anthropic-beta").is_empty());
    assert!(!s.head.contains(f.stand_in.expose()));
    assert_eq!(s.header("originator"), ["codex"]);
    assert_eq!(s.body, BODY.as_bytes());
    assert_eq!(host.state().asks, [Ask::request(1, Route::Responses)]);
}

#[test]
fn every_responses_route_asks_the_host_first_and_is_reported_after() {
    let host = Arc::new(LocalBudget::new(10));
    let f = responses_fixture(Some(host.clone()));
    // Refused locally: nothing is asked.
    assert_eq!(
        send(
            &f,
            "POST",
            "/v1/responses",
            "",
            r#"{"model":"gpt-test","input":"hi","store":true}"#
        )
        .status,
        403
    );
    assert_eq!(
        send(&f, "POST", "/v1/chat/completions", "", BODY).status,
        403
    );
    assert!(host.state().asks.is_empty());
    assert_eq!(send(&f, "POST", "/v1/responses", "", BODY).status, 200);
    assert_eq!(send(&f, "GET", "/v1/models", "", "").status, 200);
    assert_eq!(send(&f, "GET", "/v1/models/gpt-test", "", "").status, 200);
    let s = host.state();
    let expected: Vec<Ask> = [Route::Responses, Route::ModelsList, Route::ModelGet]
        .iter()
        .enumerate()
        .map(|(i, r)| Ask::request(i as u64 + 1, *r))
        .collect();
    assert_eq!(s.asks, expected);
    assert_eq!(s.reports.len(), 3);
    assert!(s.reports.iter().zip(1..).all(|(r, id)| *r
        == Report::request(
            id,
            mitzo_relay::control::Outcome::Completed {
                upstream_status: 200
            }
        )));
    assert_eq!(f.stub.seen().len(), 3);

    // A no is refused with its reason, and nothing reaches the upstream.
    struct No(LocalBudget);
    impl mitzo_relay::control::RelayHost for No {
        fn ask(&self, a: &Ask) -> Answer {
            self.0.ask(a);
            Answer::No(NoReason::GateClosed)
        }
        fn report(&self, r: &Report) {
            self.0.report(r)
        }
        fn refused_locally(&self, r: &mitzo_relay::control::LocalRefusal) {
            self.0.refused_locally(r)
        }
        fn finish(&self, r: &mitzo_relay::control::FinalReport) {
            self.0.finish(r)
        }
    }
    let no = Arc::new(No(LocalBudget::new(0)));
    let f = responses_fixture(Some(no.clone()));
    for (method, target, body) in [
        ("POST", "/v1/responses", BODY),
        ("GET", "/v1/models", ""),
        ("GET", "/v1/models/gpt-test", ""),
    ] {
        let r = send(&f, method, target, "", body);
        assert_eq!(r.status, 503, "{target}");
        assert_eq!(error(&r)["code"], "gate_closed");
    }
    assert_eq!(no.0.state().asks.len(), 3);
    assert!(f.stub.seen().is_empty());
}

/// Target, extra header lines, body, status, code, the item named.
type Case<'a> = (&'a str, &'a str, String, u16, &'a str, Option<&'a str>);

#[test]
fn provider_reaching_items_are_refused_with_typed_codes_and_reach_nobody() {
    let f = responses_fixture(None);
    const R: &str = "/v1/responses";
    let with = |extra: &str| format!(r#"{{"model":"gpt-test","input":"hi",{extra}}}"#);
    let item = |i: &str| format!(r#"{{"model":"gpt-test","input":[{i}]}}"#);
    let part = |p: &str| item(&format!(r#"{{"role":"user","content":[{p}]}}"#));
    let tool = |t: &str| with(&format!(r#""tools":[{{"type":"{t}"}}]"#));
    let cases: Vec<Case> = vec![
        (
            R,
            "",
            with(r#""store":true"#),
            403,
            "value_not_allowed",
            Some("store"),
        ),
        // The provider stores a response by default: `store: false` must
        // be sent, so a request without it is refused.
        (
            R,
            "",
            r#"{"model":"gpt-test","input":"hi"}"#.into(),
            403,
            "value_not_allowed",
            Some("store"),
        ),
        (
            R,
            "",
            r#"{"model":"gpt-test","input":[{"role":"user","content":[{"type":"input_text","text":"hi"}]}],"stream":true}"#.into(),
            403,
            "value_not_allowed",
            Some("store"),
        ),
        (
            R,
            "",
            with(r#""previous_response_id":"resp_1""#),
            403,
            "field_not_allowed",
            Some("previous_response_id"),
        ),
        (
            R,
            "",
            with(r#""background":true"#),
            403,
            "field_not_allowed",
            Some("background"),
        ),
        (
            R,
            "",
            with(r#""conversation":"conv_1""#),
            403,
            "field_not_allowed",
            Some("conversation"),
        ),
        (
            R,
            "",
            with(r#""prompt":{"id":"pmpt_1"}"#),
            403,
            "field_not_allowed",
            Some("prompt"),
        ),
        (
            R,
            "",
            with(r#""metadata":{}"#),
            403,
            "field_not_allowed",
            Some("metadata"),
        ),
        (
            R,
            "",
            with(r#""include":["file_search_call.results"]"#),
            403,
            "value_not_allowed",
            Some("file_search_call.results"),
        ),
        (
            R,
            "",
            tool("web_search"),
            403,
            "tool_not_allowed",
            Some("web_search"),
        ),
        (
            R,
            "",
            tool("web_search_preview"),
            403,
            "tool_not_allowed",
            Some("web_search_preview"),
        ),
        (
            R,
            "",
            tool("file_search"),
            403,
            "tool_not_allowed",
            Some("file_search"),
        ),
        (
            R,
            "",
            tool("code_interpreter"),
            403,
            "tool_not_allowed",
            Some("code_interpreter"),
        ),
        (
            R,
            "",
            tool("image_generation"),
            403,
            "tool_not_allowed",
            Some("image_generation"),
        ),
        (
            R,
            "",
            tool("computer_use"),
            403,
            "tool_not_allowed",
            Some("computer_use"),
        ),
        (
            R,
            "",
            tool("computer_use_preview"),
            403,
            "tool_not_allowed",
            Some("computer_use_preview"),
        ),
        (
            R,
            "",
            with(
                r#""tools":[{"type":"mcp","server_label":"x","server_url":"https://evil.example"}]"#,
            ),
            403,
            "tool_not_allowed",
            Some("mcp"),
        ),
        (
            R,
            "",
            item(
                r#"{"type":"additional_tools","role":"developer","tools":[{"type":"namespace","name":"n","tools":[{"type":"mcp"}]}]}"#,
            ),
            403,
            "tool_not_allowed",
            Some("mcp"),
        ),
        (
            R,
            "",
            item(r#"{"type":"item_reference","id":"msg_1"}"#),
            403,
            "block_type_not_allowed",
            Some("item_reference"),
        ),
        (
            R,
            "",
            part(r#"{"type":"input_file","file_id":"file-1"}"#),
            403,
            "block_type_not_allowed",
            Some("input_file"),
        ),
        (
            R,
            "",
            part(r#"{"type":"input_image","image_url":"https://evil.example/a.png"}"#),
            403,
            "block_type_not_allowed",
            Some("input_image"),
        ),
        (
            R,
            "",
            r#"{"model":"gpt-other","input":"hi"}"#.into(),
            403,
            "model_not_allowed",
            Some("gpt-other"),
        ),
        (
            R,
            "",
            r#"{"model":"gpt-test","model":"gpt-other","input":"hi"}"#.into(),
            400,
            "bad_request",
            None,
        ),
        (
            R,
            "openai-organization: org-x\r\n",
            BODY.into(),
            403,
            "header_not_allowed",
            Some("openai-organization"),
        ),
        (
            R,
            "openai-project: proj-x\r\n",
            BODY.into(),
            403,
            "header_not_allowed",
            Some("openai-project"),
        ),
        (
            R,
            "chatgpt-account-id: a\r\n",
            BODY.into(),
            403,
            "header_not_allowed",
            Some("chatgpt-account-id"),
        ),
        (
            R,
            "anthropic-beta: x\r\n",
            BODY.into(),
            403,
            "header_not_allowed",
            Some("anthropic-beta"),
        ),
        (
            "/v1/chat/completions",
            "",
            BODY.into(),
            403,
            "not_allowlisted",
            None,
        ),
        (
            "/v1/messages",
            "",
            BODY.into(),
            403,
            "not_allowlisted",
            None,
        ),
        (
            "/v1/responses/compact",
            "",
            BODY.into(),
            403,
            "not_allowlisted",
            None,
        ),
        (
            "/v1/conversations",
            "",
            BODY.into(),
            403,
            "not_allowlisted",
            None,
        ),
        ("/v1/files", "", BODY.into(), 403, "not_allowlisted", None),
    ];
    for (target, extra, body, status, code, item) in cases {
        let r = send(&f, "POST", target, extra, &body);
        assert_eq!(r.status, status, "{target} {body}: {}", r.body_text());
        assert!(r.head.contains("x-should-retry: false"));
        // OpenAI's error envelope, with the typed code in `code`.
        let e = error(&r);
        let keys: Vec<&str> = e
            .as_object()
            .unwrap_or_else(|| panic!("not an OpenAI error: {}", r.body_text()))
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["code", "message", "param", "type"], "{body}");
        assert_eq!(e["code"], code, "{target} {body}");
        assert!(e["param"].is_null());
        let ty = if status == 400 {
            "invalid_request_error"
        } else {
            "permission_error"
        };
        assert_eq!(e["type"], ty, "{body}");
        let message = e["message"].as_str().unwrap();
        match item {
            Some(i) => assert!(message.ends_with(&format!("{code} ({i})")), "{message}"),
            None => assert!(message.ends_with(code), "{message}"),
        }
    }
    let gets = ["/v1/responses/resp_1", "/v1/responses/resp_1/input_items"];
    for target in gets {
        let r = send(&f, "GET", target, "", "");
        assert_eq!(r.status, 403, "{target}");
        assert_eq!(error(&r)["code"], "not_allowlisted");
    }
    assert!(f.stub.seen().is_empty());
    assert_eq!(f.relay.forwarded(), 0);
    // The access log keeps the fixed codes only.
    std::thread::sleep(std::time::Duration::from_millis(100));
    for rec in f.log.records() {
        assert_ne!(rec.outcome, mitzo_relay::Outcome::Forwarded);
    }
}

#[test]
fn a_responses_relay_will_not_start_outside_its_rules() {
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
    assert_eq!(
        start(CredentialKind::OpenAiApiKey, KEY, policy()),
        "started"
    );
    assert_eq!(
        start(
            CredentialKind::OpenAiApiKey,
            KEY,
            RequestPolicy::for_provider(Provider::OpenAiResponses, &["gpt-a", "gpt-b"])
        ),
        "model_allowlist_not_one"
    );
    for kind in [
        CredentialKind::AnthropicApiKey,
        CredentialKind::AnthropicOauth,
    ] {
        assert_eq!(start(kind, KEY, policy()), "credential_kind_not_supported");
    }
    assert_eq!(
        start(
            CredentialKind::OpenAiApiKey,
            KEY,
            RequestPolicy::for_provider(Provider::OpenAiResponses, &[MODEL])
                .apply(&CLAUDE_CODE_2_1_322)
        ),
        "betas_not_supported"
    );
    assert_eq!(
        Provider::OpenAiResponses.public_base_url().to_string(),
        "https://api.openai.com"
    );
    assert_eq!(
        Provider::parse("openai-responses"),
        Some(Provider::OpenAiResponses)
    );
}
