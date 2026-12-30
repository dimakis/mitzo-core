//! The `claude-code-2.1.322` profile against what Claude Code 2.1.322 was
//! recorded sending, on every test run.
//!
//! `tests/claude_code_capture.rs` proves the profile against a live Claude
//! Code binary, so it is ignored by default. The Admission workflow, which
//! installs the pinned one, runs it. Its phase 1 output, reduced to names and
//! fixed values, is recorded in `tests/fixtures/claude-code-2.1.322.json`.
//! These tests need no binary, and check that the profile admits exactly that
//! shape:
//!
//! - **complete**: a request carrying every recorded route, header, beta,
//!   field, block type and source type is forwarded through a relay with the
//!   profile, and is refused without it;
//! - **tight**: the profile adds nothing that was not recorded.

mod common;

use common::*;
use mitzo_relay::RequestPolicy;
use mitzo_relay::policy::{self, CLAUDE_CODE_2_1_322};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const FIXTURE: &str = include_str!("fixtures/claude-code-2.1.322.json");

struct Recorded {
    routes: BTreeSet<String>,
    headers: BTreeSet<String>,
    header_values: Value,
    betas: BTreeSet<String>,
    fields: BTreeSet<String>,
    models: Vec<String>,
    tool_types: BTreeSet<String>,
    block_types: BTreeSet<String>,
    source_types: BTreeSet<String>,
}

fn recorded() -> Recorded {
    let v: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(v["claude_code_version"], "2.1.322");
    let set = |k: &str| -> BTreeSet<String> {
        v[k].as_array()
            .unwrap_or_else(|| panic!("{k} missing"))
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    };
    Recorded {
        routes: set("routes"),
        headers: set("header_names"),
        header_values: v["anthropic_headers"].clone(),
        betas: set("betas"),
        fields: set("fields"),
        models: set("models").into_iter().collect(),
        tool_types: set("tool_types"),
        block_types: set("block_types"),
        source_types: set("source_types"),
    }
}

fn profile_items(f: impl Fn(&policy::Widening) -> &'static [&'static str]) -> BTreeSet<String> {
    CLAUDE_CODE_2_1_322
        .parts
        .iter()
        .flat_map(|w| f(w).iter().map(|s| s.to_string()))
        .collect()
}

#[test]
fn the_profile_adds_nothing_that_was_not_recorded() {
    let r = recorded();
    let check = |what: &str, added: BTreeSet<String>, seen: &BTreeSet<String>| {
        let extra: Vec<_> = added.difference(seen).collect();
        assert!(
            extra.is_empty(),
            "the profile adds unrecorded {what}: {extra:?}"
        );
    };
    check("betas", profile_items(|w| w.betas), &r.betas);
    check("fields", profile_items(|w| w.fields), &r.fields);
    check("headers", profile_items(|w| w.headers), &r.headers);
    check(
        "block types",
        profile_items(|w| w.block_types),
        &r.block_types,
    );
    check(
        "source types",
        profile_items(|w| w.source_types),
        &r.source_types,
    );
    // Not a block type the profile adds: it is allowed in one place only.
    assert!(r.block_types.contains("tool_reference"));
    assert!(CLAUDE_CODE_2_1_322.parts.iter().any(|w| w.tool_references));
    // Only user-defined tools (no `type`) were recorded.
    assert_eq!(r.tool_types, BTreeSet::from(["<none>".to_string()]));
    assert!(profile_items(|w| w.tool_types).is_empty());
}

#[test]
fn every_recorded_item_is_allowed_by_the_profile() {
    let r = recorded();
    let models: Vec<&str> = r.models.iter().map(String::as_str).collect();
    let p = RequestPolicy::new(&models).apply(&CLAUDE_CODE_2_1_322);
    for h in &r.headers {
        assert!(p.header_ok(h), "recorded header {h} is refused");
    }
    for b in &r.betas {
        assert!(p.betas.contains(b), "recorded beta {b} is refused");
    }
    for f in &r.fields {
        assert!(
            policy::DEFAULT_FIELDS.contains(&f.as_str()) || p.extra_fields.contains(f),
            "recorded field {f} is refused"
        );
    }
}

/// One request with every recorded header, beta, field, block type and source
/// type, in the recorded route.
fn recorded_request(r: &Recorded, stand_in: &str, model: &str) -> Vec<u8> {
    let route = r.routes.iter().next().unwrap();
    let (method, target) = route.split_once(' ').unwrap();
    assert_eq!(r.routes.len(), 1, "one route recorded");
    let mut blocks = Vec::new();
    for t in &r.block_types {
        blocks.push(match t.as_str() {
            "text" => json!({"type": "text", "text": "hi"}),
            "image" => {
                assert!(r.source_types.contains("base64"));
                json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AA=="}})
            }
            "tool_use" => json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {}}),
            "tool_result" => {
                json!({"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "ok"}]})
            }
            "tool_reference" => {
                json!({"type": "tool_result", "tool_use_id": "t2",
                    "content": [{"type": "tool_reference", "tool_name": DEFERRED_TOOL}]})
            }
            other => panic!("no example for recorded block type {other}; add one"),
        });
    }
    let mut body = serde_json::Map::new();
    for f in &r.fields {
        let v = match f.as_str() {
            "model" => json!(model),
            "messages" => json!([{"role": "user", "content": blocks}]),
            "max_tokens" => json!(16),
            "metadata" => json!({"user_id": "u"}),
            "system" => json!([{"type": "text", "text": "s"}]),
            "stream" => json!(false),
            "thinking" => json!({"type": "adaptive", "display": "omitted"}),
            "tools" => json!([{"name": "Bash", "input_schema": {"type": "object"}},
                {"name": DEFERRED_TOOL, "input_schema": {"type": "object"}, "defer_loading": true}]),
            "context_management" => {
                json!({"edits": [{"type": "clear_thinking_20251015", "keep": "all"}]})
            }
            "output_config" => json!({"effort": "medium"}),
            other => panic!("no example for recorded field {other}; add one"),
        };
        body.insert(f.clone(), v);
    }
    let body = serde_json::to_vec(&Value::Object(body)).unwrap();
    let mut head = format!("{method} {target} HTTP/1.1\r\n");
    for h in &r.headers {
        let v = match h.as_str() {
            // The relay frames and authenticates the request itself.
            "content-length" => continue,
            "authorization" => format!("Bearer {stand_in}"),
            "x-api-key" => stand_in.to_string(),
            "host" => "127.0.0.1".to_string(),
            "connection" => "close".to_string(),
            "anthropic-beta" => r.betas.iter().cloned().collect::<Vec<_>>().join(","),
            "content-type" => "application/json".to_string(),
            name => match r.header_values[name].as_array() {
                Some(vals) => vals[0].as_str().unwrap().to_string(),
                None => "v".to_string(),
            },
        };
        head.push_str(&format!("{h}: {v}\r\n"));
    }
    head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
    let mut out = head.into_bytes();
    out.extend_from_slice(&body);
    out
}

#[test]
fn a_recorded_request_is_forwarded_with_the_profile_and_refused_without_it() {
    let r = recorded();
    let models: Vec<&str> = r.models.iter().map(String::as_str).collect();
    let with = fixture(Options {
        policy: RequestPolicy::new(&models).apply(&CLAUDE_CODE_2_1_322),
        ..Default::default()
    });
    let req = recorded_request(&r, with.stand_in.expose(), models[0]);
    let resp = raw(with.relay.local_addr(), &req);
    assert_eq!(resp.status, 200, "{}", resp.body_text());
    assert_eq!(with.relay.forwarded(), 1);
    let seen = &with.stub.seen()[0];
    for h in &r.headers {
        if policy::CONSUMED_HEADERS.contains(&h.as_str()) {
            continue;
        }
        assert!(!seen.header(h).is_empty(), "{h} was not forwarded");
    }

    let without = fixture(Options {
        policy: RequestPolicy::new(&models),
        ..Default::default()
    });
    let req = recorded_request(&r, without.stand_in.expose(), models[0]);
    let resp = raw(without.relay.local_addr(), &req);
    assert_eq!(resp.status, 403, "{}", resp.body_text());
    assert!(without.stub.seen().is_empty());
}
