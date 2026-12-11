//! Property tests over generated and mutated messages.
//!
//! Generated with a seeded `fastrand`, so every run checks the same cases and
//! a failure names the seed that reproduces it.

mod common;

use mitzo_claude_protocol::{InputMessage, OutputMessage, decode_input, decode_output};
use serde_json::{Map, Value, json};

const CASES: u64 = 400;

/// A random JSON value, at most `depth` levels deep.
fn value(rng: &mut fastrand::Rng, depth: u32) -> Value {
    let pick = if depth == 0 {
        rng.u8(0..5)
    } else {
        rng.u8(0..7)
    };
    match pick {
        0 => Value::Null,
        1 => Value::Bool(rng.bool()),
        2 => json!(rng.i64(-1_000_000..1_000_000)),
        3 => json!(rng.f64() * 1e6 - 5e5),
        4 => Value::String(text(rng)),
        5 => Value::Array(
            (0..rng.usize(0..4))
                .map(|_| value(rng, depth - 1))
                .collect(),
        ),
        _ => Value::Object(object(rng, depth - 1)),
    }
}

fn object(rng: &mut fastrand::Rng, depth: u32) -> Map<String, Value> {
    (0..rng.usize(0..5))
        .map(|_| (key(rng), value(rng, depth)))
        .collect()
}

/// A key no message type of this crate names, so adding it is always an
/// extra member.
fn key(rng: &mut fastrand::Rng) -> String {
    format!("x_{}", text(rng))
}

fn text(rng: &mut fastrand::Rng) -> String {
    const CHARS: &[char] = &['a', 'z', '_', '0', ' ', '"', '\\', '\n', 'é', '✓', '\u{1}'];
    (0..rng.usize(0..8))
        .map(|_| CHARS[rng.usize(0..CHARS.len())])
        .collect()
}

fn fixture_lines() -> Vec<(String, String, bool)> {
    let mut v = vec![];
    for s in common::scenarios() {
        for (i, l) in s.stdout.into_iter().enumerate() {
            v.push((format!("{}/stdout:{}", s.name, i + 1), l, true));
        }
        for (i, l) in s.stdin.into_iter().enumerate() {
            if decode_input(&l).is_ok() {
                v.push((format!("{}/stdin:{}", s.name, i + 1), l, false));
            }
        }
    }
    v
}

fn roundtrip(line: &str, output: bool) -> Result<Value, String> {
    if output {
        decode_output(line)
            .map(|m| m.to_value())
            .map_err(|e| e.to_string())
    } else {
        decode_input(line)
            .map(|m| m.to_value())
            .map_err(|e| e.to_string())
    }
}

/// Every object inside `v`, as a JSON pointer.
fn object_paths(v: &Value, at: String, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            out.push(at.clone());
            for (k, c) in m {
                let k = k.replace('~', "~0").replace('/', "~1");
                object_paths(c, format!("{at}/{k}"), out);
            }
        }
        Value::Array(a) => {
            for (i, c) in a.iter().enumerate() {
                object_paths(c, format!("{at}/{i}"), out);
            }
        }
        _ => {}
    }
}

#[test]
fn extra_members_anywhere_survive_a_round_trip() {
    let lines = fixture_lines();
    for seed in 0..CASES {
        let mut rng = fastrand::Rng::with_seed(seed);
        let (at, line, output) = &lines[rng.usize(0..lines.len())];
        let mut v: Value = serde_json::from_str(line).unwrap();
        let mut paths = vec![];
        object_paths(&v, String::new(), &mut paths);
        for _ in 0..rng.usize(1..4) {
            let p = &paths[rng.usize(0..paths.len())];
            let target = v.pointer_mut(p).and_then(Value::as_object_mut).unwrap();
            target.insert(key(&mut rng), value(&mut rng, 2));
        }
        let mutated = v.to_string();
        let back =
            roundtrip(&mutated, *output).unwrap_or_else(|e| panic!("seed {seed}, {at}: {e}"));
        assert_eq!(back, v, "seed {seed}, {at}");
    }
}

#[test]
fn unknown_message_types_are_kept_whole() {
    for seed in 0..CASES {
        let mut rng = fastrand::Rng::with_seed(seed);
        // Written by hand so `type` can sit anywhere among the members.
        let mut members: Vec<String> = object(&mut rng, 3)
            .into_iter()
            .map(|(k, v)| format!("{}:{v}", Value::String(k)))
            .collect();
        let ty = Value::String(format!("future_{}", text(&mut rng)));
        members.insert(rng.usize(0..=members.len()), format!("\"type\":{ty}"));
        let line = format!("{{{}}}", members.join(","));
        let parsed: Value = serde_json::from_str(&line).unwrap();
        let out = decode_output(&line).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert!(matches!(out, OutputMessage::Unknown(_)), "seed {seed}");
        assert_eq!(out.to_value(), parsed, "seed {seed}");
        assert_eq!(out.encode(), parsed.to_string(), "seed {seed}");
        let inp = decode_input(&line).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert!(matches!(inp, InputMessage::Unknown(_)), "seed {seed}");
        assert_eq!(inp.to_value(), parsed, "seed {seed}");
    }
}

#[test]
fn unknown_subtypes_and_blocks_are_kept_whole() {
    for seed in 0..CASES {
        let mut rng = fastrand::Rng::with_seed(seed);
        let mut body = object(&mut rng, 2);
        body.insert(
            "subtype".into(),
            json!(format!("future_{}", text(&mut rng))),
        );
        let mut block = object(&mut rng, 2);
        block.insert("type".into(), json!(format!("future_{}", text(&mut rng))));
        let cases = [
            (
                json!({"type": "control_request", "request_id": "r", "request": body}),
                true,
            ),
            (
                json!({"type": "system", "subtype": format!("future_{}", text(&mut rng)), "n": value(&mut rng, 2)}),
                true,
            ),
            (
                json!({"type": "assistant", "parent_tool_use_id": null, "session_id": "s", "uuid": "u",
                    "message": {"id": "m", "model": "x", "role": "assistant", "stop_reason": null,
                        "content": [block.clone(), {"type": "text", "text": "t"}]}}),
                true,
            ),
            (
                json!({"type": "user", "parent_tool_use_id": null,
                    "message": {"role": "user", "content": [block]}}),
                false,
            ),
        ];
        for (v, output) in cases {
            let back =
                roundtrip(&v.to_string(), output).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
            assert_eq!(back, v, "seed {seed}");
        }
    }
}

#[test]
fn decoding_never_panics_on_damaged_lines() {
    let lines = fixture_lines();
    for seed in 0..CASES * 5 {
        let mut rng = fastrand::Rng::with_seed(seed);
        let (_, line, output) = &lines[rng.usize(0..lines.len())];
        let mut bytes = line.as_bytes().to_vec();
        match rng.u8(0..3) {
            0 => bytes.truncate(rng.usize(0..=bytes.len())),
            1 => {
                for _ in 0..rng.usize(1..4) {
                    let i = rng.usize(0..bytes.len());
                    bytes[i] = rng.u8(..);
                }
            }
            _ => {
                let i = rng.usize(0..=bytes.len());
                bytes.splice(i..i, b"{\"type\":null}".iter().copied());
            }
        }
        let damaged = String::from_utf8_lossy(&bytes);
        // Either result is fine; a panic is not. An error keeps the line.
        let r = if *output {
            decode_output(&damaged).map(|_| ())
        } else {
            decode_input(&damaged).map(|_| ())
        };
        if let Err(e) = r {
            assert_eq!(
                e.line,
                damaged.trim_end_matches(['\n', '\r']),
                "seed {seed}"
            );
        }
    }
}

#[test]
fn known_messages_missing_a_required_member_are_refused() {
    for s in common::scenarios() {
        for line in &s.stdout {
            let v: Value = serde_json::from_str(line).unwrap();
            let m = decode_output(line).unwrap();
            let required: &[&str] = match m {
                OutputMessage::Result(_) => &["session_id", "uuid", "is_error", "usage"],
                OutputMessage::Assistant(_) | OutputMessage::User(_) => {
                    &["session_id", "uuid", "message", "parent_tool_use_id"]
                }
                OutputMessage::ControlRequest(_) => &["request_id", "request"],
                OutputMessage::ControlResponse(_) => &["response"],
                OutputMessage::ControlCancelRequest(_) => &["request_id"],
                OutputMessage::CommandLifecycle(_) => {
                    &["command_uuid", "state", "session_id", "uuid"]
                }
                _ => &[],
            };
            for member in required {
                let mut broken = v.clone();
                broken.as_object_mut().unwrap().remove(*member);
                let e = decode_output(&broken.to_string())
                    .expect_err(&format!("{}: accepted without {member}", s.name));
                assert!(e.detail.contains(member), "{}: {e}", s.name);
            }
        }
    }
}

#[test]
fn null_is_refused_where_the_protocol_sends_a_value_or_nothing() {
    // `is_error` on a tool result, `capabilities` on system/init and
    // `still_queued`-style optional members are never null in 2.1.322;
    // reading null as absent would drop the member on re-encoding.
    let line = r#"{"type":"user","parent_tool_use_id":null,"session_id":"s","uuid":"u","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","is_error":null}]}}"#;
    let e = decode_output(line).unwrap_err();
    assert!(e.detail.contains("null"), "{e}");
    // Members that are nullable stay nullable.
    let line = r#"{"type":"user","parent_tool_use_id":null,"session_id":"s","uuid":"u","message":{"role":"user","content":"hi"}}"#;
    assert!(decode_output(line).is_ok());
}

#[test]
fn closed_sets_refuse_unknown_values() {
    for line in [
        r#"{"type":"control_response","response":{"subtype":"partial","request_id":"r"}}"#,
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"r","response":null}}"#,
        r#"{"type":"assistant","parent_tool_use_id":null,"session_id":"s","uuid":"u","message":{"id":"m","model":"x","role":"user","content":[],"stop_reason":null}}"#,
    ] {
        assert!(decode_output(line).is_err(), "{line}");
    }
    let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"r","response":{"behavior":"ask"}}}"#;
    // The payload is not read as a permission answer until asked to.
    assert!(decode_input(line).is_ok());
}
