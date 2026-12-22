//! The `codex-0.171.0` profile against what Codex 0.171.0 was recorded
//! sending, on every test run.
//!
//! The `relay_*` scenarios of the Codex capture driver
//! (`crates/codex-protocol/examples/capture.rs`) ran the pinned Codex
//! against a stub Responses API with the launch plan's features off. Their
//! output, reduced to names, types and fixed values (every text string is
//! `<string>`), is recorded in `tests/fixtures/codex-0.171.0.json`, with the
//! last request of three scenarios kept whole in that form. These tests
//! check that the profile admits exactly that shape:
//!
//! - **complete**: every recorded header, field, item type, part type and
//!   tool type is allowed, and each recorded request, sent with every
//!   recorded header, is forwarded through a relay with the profile carrying
//!   only the relay's credential, and is refused without the profile;
//! - **tight**: the profile adds nothing that was not recorded.

mod common;

use common::*;
use mitzo_relay::control::{Ask, LocalBudget, Route};
use mitzo_relay::policy::{self, CODEX_0_171_0};
use mitzo_relay::provider::{self, RESPONSES_FIELDS};
use mitzo_relay::{CredentialKind, Provider, RequestPolicy};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

const FIXTURE: &str = include_str!("fixtures/codex-0.171.0.json");
const KEY: &str = "relay-test-openai-key-CCCC-zz";

fn fixture_json() -> Value {
    let v: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(v["codex_cli_version"], "0.171.0");
    v
}

fn set(v: &Value) -> BTreeSet<String> {
    match v {
        Value::Array(a) => a.iter().map(|x| x.as_str().unwrap().to_string()).collect(),
        Value::Object(m) => m.keys().cloned().collect(),
        _ => panic!("not a list: {v}"),
    }
}

fn profile_items(f: impl Fn(&policy::Widening) -> &'static [&'static str]) -> BTreeSet<String> {
    CODEX_0_171_0
        .parts
        .iter()
        .flat_map(|w| f(w).iter().map(|s| s.to_string()))
        .collect()
}

fn model(v: &Value) -> String {
    let models = set(&v["models"]);
    assert_eq!(models.len(), 1, "one model recorded");
    models.into_iter().next().unwrap()
}

fn codex_policy(v: &Value) -> RequestPolicy {
    RequestPolicy::for_provider(Provider::OpenAiResponses, &[&model(v)]).apply(&CODEX_0_171_0)
}

#[test]
fn the_profile_adds_nothing_that_was_not_recorded() {
    let v = fixture_json();
    let check = |what: &str, added: BTreeSet<String>, seen: &BTreeSet<String>| {
        let extra: Vec<_> = added.difference(seen).collect();
        assert!(
            extra.is_empty(),
            "the profile adds unrecorded {what}: {extra:?}"
        );
    };
    assert_eq!(CODEX_0_171_0.provider, Provider::OpenAiResponses);
    check("fields", profile_items(|w| w.fields), &set(&v["fields"]));
    check(
        "headers",
        profile_items(|w| w.headers),
        &set(&v["header_names"]),
    );
    let types: BTreeSet<String> = set(&v["item_types"])
        .union(&set(&v["part_types"]))
        .cloned()
        .collect();
    check(
        "item or part types",
        profile_items(|w| w.block_types),
        &types,
    );
    // Every recorded tool type is one the client runs: no widening is needed.
    assert!(profile_items(|w| w.tool_types).is_empty());
    assert!(profile_items(|w| w.source_types).is_empty());
    assert!(profile_items(|w| w.betas).is_empty());
    // Each part of the profile is needed: every field it adds was recorded
    // and is not already a default.
    for f in profile_items(|w| w.fields) {
        assert!(!RESPONSES_FIELDS.contains(&f.as_str()), "{f} is a default");
    }
}

#[test]
fn every_recorded_item_is_allowed_by_the_profile() {
    let v = fixture_json();
    let p = codex_policy(&v);
    assert_eq!(
        set(&v["routes"]),
        BTreeSet::from(["POST /v1/responses".to_string()])
    );
    assert_eq!(v["other_requests"], 0, "Codex made no other request");
    for h in set(&v["header_names"]) {
        assert!(p.header_ok(&h), "recorded header {h} is refused");
    }
    for f in set(&v["fields"]) {
        assert!(
            RESPONSES_FIELDS.contains(&f.as_str()) || p.extra_fields.contains(&f),
            "recorded field {f} is refused"
        );
    }
    for t in set(&v["item_types"]) {
        assert!(
            provider::RESPONSES_ITEM_TYPES.contains(&t.as_str())
                || p.extra_block_types.contains(&t),
            "recorded item type {t} is refused"
        );
    }
    for t in set(&v["part_types"]) {
        assert!(
            provider::RESPONSES_PART_TYPES.contains(&t.as_str())
                || p.extra_block_types.contains(&t),
            "recorded part type {t} is refused"
        );
    }
    for t in set(&v["tool_types"]) {
        assert!(
            provider::RESPONSES_CLIENT_TOOL_TYPES.contains(&t.as_str()),
            "recorded tool type {t} is refused"
        );
    }
    for i in set(&v["include"]) {
        assert!(
            provider::RESPONSES_INCLUDE.contains(&i.as_str()),
            "recorded include value {i} is refused"
        );
    }
    // Codex sends `store: false`, which is allowed; `true` never is.
    assert_eq!(v["fixed_values"]["store"], serde_json::json!([false]));
}

/// One recorded request, with every recorded header.
fn recorded_request(v: &Value, stand_in: &str, body: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(body).unwrap();
    let mut head = String::from("POST /v1/responses HTTP/1.1\r\n");
    for h in set(&v["header_names"]) {
        let value = match h.as_str() {
            // The relay frames and authenticates the request itself.
            "content-length" => continue,
            "authorization" => format!("Bearer {stand_in}"),
            "host" => "127.0.0.1".to_string(),
            "accept-encoding" => "zstd,gzip".to_string(),
            name => match v["header_values"][name].as_array() {
                Some(vals) => vals[0].as_str().unwrap().to_string(),
                None => "v".to_string(),
            },
        };
        head.push_str(&format!("{h}: {value}\r\n"));
    }
    head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
    let mut out = head.into_bytes();
    out.extend_from_slice(&body);
    out
}

#[test]
fn each_recorded_request_is_forwarded_with_the_profile_and_refused_without_it() {
    let v = fixture_json();
    let examples = v["examples"].as_object().unwrap();
    assert!(examples.len() >= 3);
    let host = Arc::new(LocalBudget::new(100));
    let with = fixture(Options {
        kind: CredentialKind::OpenAiApiKey,
        secret: KEY,
        host: Some(host.clone()),
        policy: codex_policy(&v),
        ..Default::default()
    });
    for (name, body) in examples {
        let req = recorded_request(&v, with.stand_in.expose(), body);
        let resp = raw(with.relay.local_addr(), &req);
        assert_eq!(resp.status, 200, "{name}: {}", resp.body_text());
    }
    let seen = with.stub.seen();
    assert_eq!(seen.len(), examples.len());
    for (s, body) in seen.iter().zip(examples.values()) {
        assert!(s.head.starts_with("POST /v1/responses HTTP/1.1\r\n"));
        // Only the relay's credential, as a bearer token.
        assert_eq!(s.header("authorization"), [format!("Bearer {KEY}")]);
        assert!(!s.head.contains(with.stand_in.expose()));
        assert!(s.header("x-api-key").is_empty());
        assert_eq!(s.header("accept-encoding"), ["identity"]);
        for h in set(&v["header_names"]) {
            if policy::CONSUMED_HEADERS.contains(&h.as_str()) {
                continue;
            }
            assert!(!s.header(&h).is_empty(), "{h} was not forwarded");
        }
        assert_eq!(s.body, serde_json::to_vec(body).unwrap());
    }
    let asks: Vec<Ask> = (1..=examples.len() as u64)
        .map(|id| Ask::request(id, Route::Responses))
        .collect();
    assert_eq!(host.state().asks, asks);

    let without = fixture(Options {
        kind: CredentialKind::OpenAiApiKey,
        secret: KEY,
        policy: RequestPolicy::for_provider(Provider::OpenAiResponses, &[&model(&v)]),
        ..Default::default()
    });
    for (name, body) in examples {
        let req = recorded_request(&v, without.stand_in.expose(), body);
        let resp = raw(without.relay.local_addr(), &req);
        assert_eq!(resp.status, 403, "{name}: {}", resp.body_text());
    }
    assert!(without.stub.seen().is_empty());
}
