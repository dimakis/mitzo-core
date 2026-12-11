//! Every captured line decodes, and re-encodes without loss.
//!
//! Re-encoding is checked at three strengths:
//!
//! - **Input lines** (written by the capture through this crate) re-encode
//!   byte for byte.
//! - **Unknown output messages** re-encode exactly as serde_json writes the
//!   parsed line: the codec adds and removes nothing. That can differ from
//!   Claude Code's bytes in member order and number spelling only.
//! - **Typed output messages** re-encode to the same JSON value: every member
//!   and every number survives. Member order follows the Rust types, since
//!   the protocol gives order no meaning.

mod common;

use std::collections::BTreeSet;

use common::{restore, scenarios};
use mitzo_claude_protocol::content::ContentBlock;
use mitzo_claude_protocol::control::{
    ControlRequestBody, ControlResponseBody, InitializeResponse, InterruptReceipt,
    SetPermissionModeAck,
};
use mitzo_claude_protocol::output::SystemMessage;
use mitzo_claude_protocol::{
    CommandState, DecodeStage, InputMessage, OutputMessage, ResultSubtype, decode_input,
    decode_output,
};
use serde_json::Value;

#[test]
fn placeholders_restore_to_the_original_shapes() {
    let uuid = format!("{:08x}-0000-4000-8000-{:012x}", 2, 2);
    let hex = format!("{:016x}", 10);
    assert_eq!(
        restore(r#"{"a":"@uuid:2@","b":"x@y","c":"@hex16:10@","d":"@other:1@"}"#),
        format!(r#"{{"a":"{uuid}","b":"x@y","c":"{hex}","d":"@other:1@"}}"#)
    );
}

#[test]
fn every_output_line_decodes_and_reencodes_to_the_same_json() {
    let mut lines = 0;
    for s in scenarios() {
        for (i, line) in s.stdout.iter().enumerate() {
            let at = format!("{}/stdout.jsonl:{}", s.name, i + 1);
            let m = decode_output(line).unwrap_or_else(|e| panic!("{at}: {e}"));
            let original: Value = serde_json::from_str(line).unwrap();
            assert_eq!(m.to_value(), original, "{at}: re-encoded value differs");
            // Encoding is stable: decoding the encoding gives the same message
            // and the same bytes.
            let again = decode_output(&m.encode()).unwrap_or_else(|e| panic!("{at}: {e}"));
            assert_eq!(again, m, "{at}");
            assert_eq!(again.encode(), m.encode(), "{at}");
            lines += 1;
        }
    }
    assert!(lines > 50, "only {lines} output lines");
}

#[test]
fn unknown_output_messages_reencode_as_written() {
    let mut unknown = 0;
    for s in scenarios() {
        for line in &s.stdout {
            let m = decode_output(line).unwrap();
            let whole = matches!(
                m,
                OutputMessage::Unknown(_) | OutputMessage::System(SystemMessage::Unknown(_))
            );
            if whole {
                let normalised = serde_json::from_str::<Value>(line).unwrap().to_string();
                assert_eq!(m.encode(), normalised, "{}", s.name);
                unknown += 1;
            }
        }
    }
    assert!(
        unknown > 0,
        "the fixtures hold no message this crate leaves untyped"
    );
}

#[test]
fn every_input_line_reencodes_byte_for_byte() {
    for s in scenarios() {
        for (i, line) in s.stdin.iter().enumerate() {
            let at = format!("{}/stdin.jsonl:{}", s.name, i + 1);
            match decode_input(line) {
                Ok(m) => assert_eq!(&m.encode(), line, "{at}"),
                // The one line the capture writes without this crate.
                Err(e) if s.name == "malformed_input" && i == 1 => {
                    assert_eq!(e.stage, DecodeStage::Json, "{at}");
                    assert_eq!(&e.line, line, "{at}");
                }
                Err(e) => panic!("{at}: {e}"),
            }
        }
    }
}

/// What each fixture line exercises, to show the fixtures cover the protocol
/// surface the crate types.
fn kinds(m: &OutputMessage) -> Vec<String> {
    let mut k = vec![];
    match m {
        OutputMessage::System(SystemMessage::Init(_)) => k.push("system/init".into()),
        OutputMessage::System(SystemMessage::ApiRetry(_)) => k.push("system/api_retry".into()),
        OutputMessage::System(SystemMessage::Unknown(_)) => k.push("system/unknown".into()),
        OutputMessage::Assistant(a) => {
            k.push("assistant".into());
            if a.error.is_some() {
                k.push("assistant/error".into());
            }
            for b in &a.message.content {
                k.push(format!("assistant/{}", block(b)));
            }
        }
        OutputMessage::User(u) => {
            k.push("user".into());
            for b in u.message.content.blocks() {
                k.push(format!("user/{}", block(b)));
            }
        }
        OutputMessage::Result(r) => {
            k.push(format!(
                "result/{}{}",
                r.subtype,
                if r.is_error { "/is_error" } else { "" }
            ));
        }
        OutputMessage::ControlRequest(r) => k.push(format!(
            "control_request/{}",
            r.request.subtype().unwrap_or("?")
        )),
        OutputMessage::ControlResponse(r) => k.push(match &r.response {
            ControlResponseBody::Success(_) => "control_response/success".into(),
            ControlResponseBody::Error(_) => "control_response/error".into(),
        }),
        OutputMessage::ControlCancelRequest(_) => k.push("control_cancel_request".into()),
        OutputMessage::StreamEvent(_) => k.push("stream_event".into()),
        OutputMessage::KeepAlive(_) => k.push("keep_alive".into()),
        OutputMessage::CommandLifecycle(c) => {
            k.push(format!("command_lifecycle/{}", c.state));
        }
        OutputMessage::Unknown(_) => k.push("unknown".into()),
    }
    k
}

fn block(b: &ContentBlock) -> &'static str {
    match b {
        ContentBlock::Text(_) => "text",
        ContentBlock::ToolUse(_) => "tool_use",
        ContentBlock::ToolResult(_) => "tool_result",
        ContentBlock::Thinking(_) => "thinking",
        ContentBlock::Unknown(_) => "unknown",
    }
}

#[test]
fn the_fixtures_cover_the_typed_protocol_surface() {
    let mut seen = BTreeSet::new();
    for s in scenarios() {
        for line in &s.stdout {
            seen.extend(kinds(&decode_output(line).unwrap()));
        }
        for line in &s.stdin {
            if let Ok(m) = decode_input(line) {
                seen.insert(format!(
                    "input/{}",
                    match &m {
                        InputMessage::User(_) => "user",
                        InputMessage::ControlRequest(_) => "control_request",
                        InputMessage::ControlResponse(_) => "control_response",
                        InputMessage::ControlCancelRequest(_) => "control_cancel_request",
                        InputMessage::KeepAlive(_) => "keep_alive",
                        InputMessage::Unknown(_) => "unknown",
                    }
                ));
            }
        }
    }
    for want in [
        "system/init",
        "system/api_retry",
        "system/unknown",
        "stream_event",
        "assistant/text",
        "assistant/thinking",
        "assistant/tool_use",
        "assistant/error",
        "user/tool_result",
        "user/text",
        "result/success",
        "result/success/is_error",
        "result/error_during_execution/is_error",
        "result/error_max_turns/is_error",
        "control_request/can_use_tool",
        "control_request/hook_callback",
        "control_response/success",
        "control_response/error",
        "control_cancel_request",
        "command_lifecycle/queued",
        "command_lifecycle/started",
        "command_lifecycle/completed",
        "command_lifecycle/cancelled",
        "input/user",
        "input/control_request",
        "input/control_response",
        "input/control_cancel_request",
        "input/keep_alive",
    ] {
        assert!(
            seen.contains(want),
            "no fixture exercises {want}; saw {seen:?}"
        );
    }
}

#[test]
fn control_payloads_read_as_their_types() {
    for s in scenarios() {
        // Which request each of the host's ids was.
        let asked: Vec<(String, String)> = s
            .stdin
            .iter()
            .filter_map(|l| match decode_input(l).ok()? {
                InputMessage::ControlRequest(r) => {
                    Some((r.request_id, r.request.subtype()?.to_string()))
                }
                _ => None,
            })
            .collect();
        for line in &s.stdout {
            let OutputMessage::ControlResponse(r) = decode_output(line).unwrap() else {
                continue;
            };
            let ControlResponseBody::Success(ok) = &r.response else {
                continue;
            };
            let subtype = asked
                .iter()
                .find(|(id, _)| *id == ok.request_id)
                .map(|(_, s)| s.as_str());
            let at = format!("{}: answer to {:?}", s.name, subtype);
            match subtype {
                Some("initialize") => {
                    let p: InitializeResponse =
                        ok.payload().unwrap_or_else(|e| panic!("{at}: {e}"));
                    assert!(!p.commands.is_empty(), "{at}");
                }
                Some("interrupt") => {
                    let p: InterruptReceipt = ok.payload().unwrap_or_else(|e| panic!("{at}: {e}"));
                    assert!(p.still_queued.is_some(), "{at}");
                }
                Some("set_permission_mode") => {
                    let p: SetPermissionModeAck =
                        ok.payload().unwrap_or_else(|e| panic!("{at}: {e}"));
                    assert!(p.mode.is_some(), "{at}");
                }
                other => panic!("{at}: unexpected answer {other:?}"),
            }
        }
    }
}

/// What Claude Code 2.1.322 did in each scenario, as the fixtures record it.
/// These are observations, not kernel rules; they are asserted so that a
/// re-capture that changes them is noticed. `fixtures/README.md` lists them.
#[test]
fn observed_behaviour_of_2_1_322() {
    let out = |name: &str| -> (Vec<OutputMessage>, Option<i64>) {
        let s = common::load(name);
        (
            s.stdout.iter().map(|l| decode_output(l).unwrap()).collect(),
            s.meta["exit_code"].as_i64(),
        )
    };
    let results = |ms: &[OutputMessage]| -> Vec<(ResultSubtype, bool)> {
        ms.iter()
            .filter_map(|m| match m {
                OutputMessage::Result(r) => Some((r.subtype.clone(), r.is_error)),
                _ => None,
            })
            .collect()
    };
    let inits = |ms: &[OutputMessage]| {
        ms.iter()
            .filter(|m| matches!(m, OutputMessage::System(SystemMessage::Init(_))))
            .count()
    };

    // system/init comes once per turn, not once per process: a session that
    // only exchanges control requests sees none.
    let (plain, exit) = out("plain");
    assert_eq!(inits(&plain), 2);
    assert_eq!(exit, Some(0));
    let (control, _) = out("control");
    assert_eq!(inits(&control), 0);

    // An interrupt ends the turn with error_during_execution. The process
    // stays up and takes the next prompt, whether the reply was streaming or
    // a Bash command was running.
    for name in ["interrupt_then_prompt", "interrupt_running_tool"] {
        let (ms, exit) = out(name);
        assert_eq!(
            results(&ms),
            vec![
                (ResultSubtype::ErrorDuringExecution, true),
                (ResultSubtype::Success, false)
            ],
            "{name}"
        );
        assert_eq!(exit, Some(0), "{name}");
    }
    // Closing stdin after an interrupted (or failed) turn exits with 1.
    for name in [
        "interrupt",
        "interrupt_pending_permission",
        "api_error",
        "max_turns",
    ] {
        assert_eq!(out(name).1, Some(1), "{name}");
    }

    // An unanswered can_use_tool is withdrawn with control_cancel_request
    // when the turn is interrupted.
    let (ms, _) = out("interrupt_pending_permission");
    let asked = ms.iter().find_map(|m| match m {
        OutputMessage::ControlRequest(r)
            if matches!(r.request, ControlRequestBody::CanUseTool(_)) =>
        {
            Some(r.request_id.clone())
        }
        _ => None,
    });
    let withdrawn = ms.iter().find_map(|m| match m {
        OutputMessage::ControlCancelRequest(c) => Some(c.request_id.clone()),
        _ => None,
    });
    assert!(asked.is_some());
    assert_eq!(asked, withdrawn);

    // A failed model request is a success result with is_error, after an
    // assistant message that carries `error`.
    let (ms, _) = out("api_error");
    assert_eq!(results(&ms), vec![(ResultSubtype::Success, true)]);
    assert!(
        ms.iter()
            .any(|m| matches!(m, OutputMessage::Assistant(a) if a.error.is_some()))
    );

    // A line that is not JSON ends the process: nothing after the initialize
    // answer, exit 1.
    let (ms, exit) = out("malformed_input");
    assert_eq!(ms.len(), 1);
    assert!(matches!(ms[0], OutputMessage::ControlResponse(_)));
    assert_eq!(exit, Some(1));
    let stderr = common::load("malformed_input").meta["stderr"].to_string();
    assert!(
        stderr.contains("Error parsing streaming input line"),
        "{stderr}"
    );

    // The initialize answer says hook failures are supported.
    let OutputMessage::ControlResponse(r) = &plain[0] else {
        panic!("plain does not start with the initialize answer")
    };
    let ControlResponseBody::Success(ok) = &r.response else {
        panic!("initialize failed")
    };
    let init: InitializeResponse = ok.payload().unwrap();
    assert_eq!(init.extra["hook_on_failure_supported"], Value::Bool(true));

    // Control errors: an unknown subtype and an invalid mode are refused
    // with an error answer; a valid mode change is acknowledged.
    let errors = control
        .iter()
        .filter(|m| {
            matches!(m, OutputMessage::ControlResponse(r)
                if matches!(r.response, ControlResponseBody::Error(_)))
        })
        .count();
    assert_eq!(errors, 2);

    // A set_permission_mode withdrawn straight after it was sent is still
    // answered with success and applied (a system/status reports the mode).
    let withdrawn = control.iter().any(|m| {
        matches!(m, OutputMessage::ControlResponse(r)
            if matches!(&r.response, ControlResponseBody::Success(s) if s.request_id == "mode-3"))
    });
    assert!(withdrawn);

    // An overloaded model request is retried after a system/api_retry, and
    // the turn then succeeds.
    let (ms, exit) = out("api_retry");
    assert!(
        ms.iter()
            .any(|m| matches!(m, OutputMessage::System(SystemMessage::ApiRetry(_))))
    );
    assert_eq!(results(&ms), vec![(ResultSubtype::Success, false)]);
    assert_eq!(exit, Some(0));

    // With --include-partial-messages, each block's stream events come
    // before the assistant message for that block.
    let (ms, _) = out("partial_messages");
    let first_stream = ms
        .iter()
        .position(|m| matches!(m, OutputMessage::StreamEvent(_)));
    let first_assistant = ms
        .iter()
        .position(|m| matches!(m, OutputMessage::Assistant(_)));
    assert!(
        first_stream < first_assistant,
        "{first_stream:?} {first_assistant:?}"
    );
}

/// Every output line of a scenario, as JSON.
fn output_values(name: &str) -> Vec<Value> {
    common::load(name)
        .stdout
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The uuids of the prompts the host wrote, in order.
fn prompt_uuids(name: &str) -> Vec<String> {
    common::load(name)
        .stdin
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["type"] == "user")
        .map(|v| v["uuid"].as_str().expect("a prompt uuid").to_string())
        .collect()
}

/// Where `command_lifecycle` reports `state` for the input `id`.
fn lifecycle(out: &[Value], id: &str, state: &str) -> Option<usize> {
    out.iter().position(|v| {
        v["type"] == "command_lifecycle" && v["command_uuid"] == id && v["state"] == state
    })
}

/// Each result's position and the input its turn belongs to.
fn turn_results(out: &[Value]) -> Vec<(usize, String)> {
    out.iter()
        .enumerate()
        .filter(|(_, v)| v["type"] == "result")
        .map(|(i, v)| (i, v["user_message_uuid"].as_str().unwrap_or("").to_string()))
        .collect()
}

/// What 2.1.322 did with a user message written while a turn was running (a
/// steer), asserted so that a re-capture that changes it fails.
#[test]
fn steer_behaviour_of_2_1_322() {
    // Every lifecycle message decodes as the typed message, in a state
    // the codec names.
    for name in [
        "steer_during_tool",
        "steer_during_tool_no_replay",
        "steer_during_model_request",
        "steer_before_result",
        "steer_then_interrupt",
    ] {
        let s = common::load(name);
        let mut typed = 0;
        for line in &s.stdout {
            match decode_output(line).unwrap() {
                OutputMessage::CommandLifecycle(c) => {
                    assert!(
                        !matches!(c.state, CommandState::Other(_)),
                        "{name}: {}",
                        c.state
                    );
                    typed += 1;
                }
                OutputMessage::Unknown(m) => {
                    assert_ne!(m["type"], "command_lifecycle", "{name}");
                }
                _ => {}
            }
        }
        assert!(typed >= 5, "{name}: {typed} lifecycle messages");
    }

    // An input with no uuid gets no lifecycle messages at all.
    assert!(
        output_values("plain")
            .iter()
            .all(|v| v["type"] != "command_lifecycle")
    );

    // Written while a tool runs, a steer joins the running turn: it is
    // reported started after the tool's result and completed before the
    // turn's one result, which still names the first prompt. The lifecycle
    // messages do not depend on --replay-user-messages; the echo does.
    for (name, replay) in [
        ("steer_during_tool", true),
        ("steer_during_tool_no_replay", false),
    ] {
        let (prompts, out) = (prompt_uuids(name), output_values(name));
        let (first, steer) = (&prompts[0], &prompts[1]);
        let results = turn_results(&out);
        assert_eq!(results.len(), 1, "{name}");
        assert_eq!(&results[0].1, first, "{name}");
        let queued = lifecycle(&out, steer, "queued").expect("queued");
        let started = lifecycle(&out, steer, "started").expect("started");
        let completed = lifecycle(&out, steer, "completed").expect("completed");
        assert!(
            queued < started && started < completed && completed < results[0].0,
            "{name}"
        );
        let tool_result = out
            .iter()
            .position(|v| {
                v["type"] == "user" && v["message"]["content"][0]["type"] == "tool_result"
            })
            .expect("a tool result");
        assert!(tool_result < started, "{name}");
        let echoed = out
            .iter()
            .any(|v| v["type"] == "user" && v["isReplay"] == true && v["uuid"] == **steer);
        assert_eq!(echoed, replay, "{name}");
    }

    // Written while the reply streams, or after its content and before the
    // result, a steer is not taken into the turn. The turn ends first; then
    // Claude Code starts a turn of its own for the steer, announced by the
    // steer's `started` and a system/init, and that turn's result names it.
    for name in ["steer_during_model_request", "steer_before_result"] {
        let (prompts, out) = (prompt_uuids(name), output_values(name));
        let (first, steer) = (&prompts[0], &prompts[1]);
        let results = turn_results(&out);
        assert_eq!(results.len(), 2, "{name}");
        assert_eq!(&results[0].1, first, "{name}");
        assert_eq!(&results[1].1, steer, "{name}");
        let queued = lifecycle(&out, steer, "queued").expect("queued");
        let started = lifecycle(&out, steer, "started").expect("started");
        assert!(queued < results[0].0 && results[0].0 < started, "{name}");
        let init_after = out[started..results[1].0]
            .iter()
            .any(|v| v["type"] == "system" && v["subtype"] == "init");
        assert!(init_after, "{name}");
        let completed = lifecycle(&out, steer, "completed").expect("completed");
        assert!(completed > results[1].0, "{name}");
    }

    // An interrupt does not drop a queued steer. Its receipt lists the steer
    // as still queued, the interrupted prompt is reported cancelled, and the
    // steer then runs as a turn of its own.
    let name = "steer_then_interrupt";
    let (prompts, out) = (prompt_uuids(name), output_values(name));
    let (first, steer) = (&prompts[0], &prompts[1]);
    let receipt = out
        .iter()
        .find(|v| v["type"] == "control_response" && v["response"]["request_id"] == "interrupt-1")
        .expect("the interrupt's answer");
    assert_eq!(
        receipt["response"]["response"]["still_queued"],
        serde_json::json!([steer])
    );
    let results = turn_results(&out);
    assert_eq!(results.len(), 2);
    assert_eq!(out[results[0].0]["subtype"], "error_during_execution");
    assert_eq!(&results[0].1, first);
    assert_eq!(&results[1].1, steer);
    let cancelled = lifecycle(&out, first, "cancelled").expect("cancelled");
    let started = lifecycle(&out, steer, "started").expect("started");
    assert!(results[0].0 < cancelled && cancelled < started);

    // queued_turn_count on a result is not a signal: it was 0 on every
    // result, including the ones written while a steer was queued.
    for name in [
        "steer_during_model_request",
        "steer_before_result",
        "steer_then_interrupt",
    ] {
        let out = output_values(name);
        for (i, _) in turn_results(&out) {
            assert_eq!(out[i]["queued_turn_count"], 0, "{name}");
        }
    }
}
