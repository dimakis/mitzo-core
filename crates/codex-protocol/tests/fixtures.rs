//! Every captured line decodes, and re-encodes without loss; the codec
//! covers the protocol surface the fixtures exercise; and what Codex 0.171.0
//! did in each scenario is asserted, so a re-capture that changes it fails.
//!
//! Re-encoding is checked at two strengths, as for the Claude codec:
//!
//! - **Input lines** (written by the capture through this crate) re-encode
//!   byte for byte.
//! - **Output lines** re-encode to the same JSON value: every member and
//!   every number survives. Member order follows serde_json's sorted maps.

mod common;

use std::collections::BTreeSet;

use common::{client_lines, requests_by_id, runs, scenarios};
use mitzo_codex_protocol::client::{
    ClientNotification, ClientRequest, GetAccountResponse, InitializeResponse, ThreadResponse,
    TurnInterruptResponse, TurnStartResponse, TurnSteerResponse,
};
use mitzo_codex_protocol::server::{
    CommandExecutionRequestApprovalResponse, DynamicToolCallResponse,
    FileChangeRequestApprovalResponse, ServerNotification, ServerRequest,
};
use mitzo_codex_protocol::thread::ThreadItem;
use mitzo_codex_protocol::{
    ItemStatus, Message, MethodUnion, ServerMessage, TurnStatus, decode_client, decode_server,
};
use mitzo_protocol_support::DecodeStage;
use serde_json::{Value, json};

/// The stand-in JWT is stored as a placeholder and restored on loading:
/// every line that had it gets a value of its shape back.
#[test]
fn the_stand_in_jwt_is_restored() {
    let jwt = common::stand_in_jwt();
    let mut restored = 0;
    for s in scenarios() {
        for l in s.stdin.iter().chain(&s.stdout) {
            assert!(!l.contains(common::STUB_JWT), "{}: {l}", s.name);
            restored += l.matches(&jwt).count();
        }
    }
    // The login line of each ChatGPT-token scenario that used the JWT.
    assert!(restored >= 2, "only {restored} restored");
    let login = &common::load("auth_chatgpt_jwt").stdin;
    assert!(
        login
            .iter()
            .any(|l| l.contains(&format!("\"accessToken\":\"{jwt}\"")))
    );
}

#[test]
fn every_output_line_decodes_and_reencodes_to_the_same_json() {
    let mut lines = 0;
    for s in scenarios() {
        for (i, line) in s.stdout.iter().enumerate() {
            let at = format!("{}/stdout.jsonl:{}", s.name, i + 1);
            let m = decode_server(line).unwrap_or_else(|e| panic!("{at}: {e}"));
            let original: Value = serde_json::from_str(line).unwrap();
            assert_eq!(m.to_value(), original, "{at}: re-encoded value differs");
            let again = decode_server(&m.encode()).unwrap_or_else(|e| panic!("{at}: {e}"));
            assert_eq!(again, m, "{at}");
            assert_eq!(again.encode(), m.encode(), "{at}");
            lines += 1;
        }
    }
    assert!(lines > 500, "only {lines} output lines");
}

#[test]
fn every_input_line_reencodes_byte_for_byte() {
    for s in scenarios() {
        for (i, line) in s.stdin.iter().enumerate() {
            let at = format!("{}/stdin.jsonl:{}", s.name, i + 1);
            match decode_client(line) {
                Ok(m) => assert_eq!(&m.encode(), line, "{at}"),
                // The one line the capture writes without this crate.
                Err(e) if s.name == "malformed_input" => {
                    assert_eq!(e.stage, DecodeStage::Json, "{at}");
                    assert_eq!(&e.line, line, "{at}");
                }
                Err(e) => panic!("{at}: {e}"),
            }
        }
        assert!(client_lines(&s).len() + 1 >= s.stdin.len());
    }
}

/// Codex 0.171.0 never sent a method outside its own schema.
#[test]
fn codex_sends_no_method_outside_the_pinned_schema() {
    for s in scenarios() {
        for line in &s.stdout {
            match decode_server(line).unwrap() {
                Message::Request(r) => {
                    assert!(!matches!(r.body, ServerRequest::Unknown { .. }), "{line}")
                }
                Message::Notification(n) => {
                    assert!(
                        !matches!(n.body, ServerNotification::Unknown { .. }),
                        "{}: {line}",
                        s.name
                    )
                }
                _ => {}
            }
        }
    }
}

/// What each line exercises.
fn kinds(m: &ServerMessage) -> Vec<String> {
    let mut k = vec![];
    match m {
        Message::Request(r) => k.push(format!("request/{}", r.body.method())),
        Message::Notification(n) => {
            match &n.body {
                ServerNotification::Named { .. } => k.push("notification/named".into()),
                body => k.push(format!("notification/{}", body.method())),
            }
            match &n.body {
                ServerNotification::ItemStarted(i) => k.push(item(&i.item)),
                ServerNotification::ItemCompleted(i) => k.push(item(&i.item)),
                ServerNotification::TurnCompleted(t) => k.push(format!("turn/{}", t.turn.status)),
                _ => {}
            }
        }
        Message::Response(_) => k.push("response".into()),
        Message::Error(_) => k.push("error".into()),
    }
    k
}

fn item(i: &ThreadItem) -> String {
    format!(
        "item/{}",
        match i {
            ThreadItem::Unknown(_) => "unknown",
            other => other.tag().unwrap_or("?"),
        }
    )
}

#[test]
fn the_fixtures_cover_the_typed_protocol_surface() {
    let mut seen = BTreeSet::new();
    for s in scenarios() {
        for line in &s.stdout {
            seen.extend(kinds(&decode_server(line).unwrap()));
        }
        for (_, line) in client_lines(&s) {
            let k = match decode_client(line).unwrap() {
                Message::Request(r) => match r.body {
                    ClientRequest::Named { .. } => "input/request/named".into(),
                    ClientRequest::Unknown { .. } => "input/request/unknown".into(),
                    body => format!("input/request/{}", body.method()),
                },
                Message::Notification(n) => format!("input/notification/{}", n.body.method()),
                Message::Response(_) => "input/response".into(),
                Message::Error(_) => "input/error".into(),
            };
            seen.insert(k);
        }
    }
    for want in [
        "request/item/commandExecution/requestApproval",
        "request/item/fileChange/requestApproval",
        "request/item/tool/call",
        "notification/thread/started",
        "notification/thread/status/changed",
        "notification/turn/started",
        "notification/turn/completed",
        "notification/item/started",
        "notification/item/completed",
        "notification/serverRequest/resolved",
        "notification/error",
        "notification/hook/started",
        "notification/hook/completed",
        "notification/named",
        "item/userMessage",
        "item/agentMessage",
        "item/reasoning",
        "item/commandExecution",
        "item/fileChange",
        "item/dynamicToolCall",
        "turn/completed",
        "turn/interrupted",
        "turn/failed",
        "response",
        "error",
        "input/request/initialize",
        "input/request/thread/start",
        "input/request/thread/resume",
        "input/request/turn/start",
        "input/request/turn/steer",
        "input/request/turn/interrupt",
        "input/request/account/read",
        "input/request/named",
        "input/request/unknown",
        "input/notification/initialized",
        "input/response",
        "input/error",
    ] {
        assert!(
            seen.contains(want),
            "no fixture exercises {want}; saw {seen:?}"
        );
    }
}

/// Each answer reads as the result type of the request it answers.
#[test]
fn answers_read_as_their_types() {
    let mut checked = BTreeSet::new();
    for s in scenarios() {
        for run in runs(&s) {
            // Codex's answers to the host's requests.
            let asked = requests_by_id(&run.stdin);
            for m in &run.stdout {
                let Message::Response(r) = m else { continue };
                let Some(method) = asked.get(&r.id) else {
                    panic!("{}: answer to an id the host never used: {}", s.name, r.id)
                };
                let at = format!("{}: answer to {method}", s.name);
                let ok = match method.as_str() {
                    "initialize" => r.result_as::<InitializeResponse>().map(drop),
                    "thread/start" | "thread/resume" => r.result_as::<ThreadResponse>().map(drop),
                    "turn/start" => r.result_as::<TurnStartResponse>().map(drop),
                    "turn/steer" => r.result_as::<TurnSteerResponse>().map(drop),
                    "turn/interrupt" => r.result_as::<TurnInterruptResponse>().map(drop),
                    "account/read" => r.result_as::<GetAccountResponse>().map(drop),
                    _ => Ok(()),
                };
                ok.unwrap_or_else(|e| panic!("{at}: {e}"));
                checked.insert(method.clone());
            }
            // The host's answers to Codex's requests.
            let asked = requests_by_id(&run.stdout);
            for m in &run.stdin {
                let Message::Response(r) = m else { continue };
                let method = &asked[&r.id];
                let at = format!("{}: host answer to {method}", s.name);
                let ok = match method.as_str() {
                    "item/commandExecution/requestApproval" => r
                        .result_as::<CommandExecutionRequestApprovalResponse>()
                        .map(drop),
                    "item/fileChange/requestApproval" => {
                        r.result_as::<FileChangeRequestApprovalResponse>().map(drop)
                    }
                    "item/tool/call" => r.result_as::<DynamicToolCallResponse>().map(drop),
                    other => panic!("{at}: unexpected {other}"),
                };
                ok.unwrap_or_else(|e| panic!("{at}: {e}"));
                checked.insert(format!("host:{method}"));
            }
        }
    }
    for want in [
        "initialize",
        "thread/start",
        "thread/resume",
        "turn/start",
        "turn/steer",
        "turn/interrupt",
        "account/read",
        "host:item/commandExecution/requestApproval",
        "host:item/fileChange/requestApproval",
        "host:item/tool/call",
    ] {
        assert!(checked.contains(want), "no answer to {want} checked");
    }
}

// ------------------------------------------------- what 0.171.0 did

fn observed(name: &str) -> Value {
    common::load(name).meta["observed"].clone()
}

fn turn_statuses(name: &str) -> Vec<TurnStatus> {
    let s = common::load(name);
    s.stdout
        .iter()
        .filter_map(|l| match decode_server(l).unwrap() {
            Message::Notification(n) => match n.body {
                ServerNotification::TurnCompleted(t) => Some(t.turn.status),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn server_requests(name: &str) -> Vec<String> {
    let s = common::load(name);
    s.stdout
        .iter()
        .filter_map(|l| match decode_server(l).unwrap() {
            Message::Request(r) => Some(r.body.method().to_string()),
            _ => None,
        })
        .collect()
}

fn command_items(name: &str) -> Vec<ItemStatus> {
    let s = common::load(name);
    s.stdout
        .iter()
        .filter_map(|l| match decode_server(l).unwrap() {
            Message::Notification(n) => match n.body {
                ServerNotification::ItemCompleted(i) => match i.item {
                    ThreadItem::CommandExecution(c) => Some(c.status),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Observations from the captures, listed in `fixtures/README.md`. These
/// are what Codex 0.171.0 did against the stub, not kernel rules.
#[test]
fn observed_behaviour_of_0_171_0() {
    use ItemStatus as I;
    use TurnStatus as T;
    const APPROVAL: &str = "item/commandExecution/requestApproval";

    // Approvals: untrusted asks before every command, `ls` included; the
    // command runs only after an accepting answer.
    assert_eq!(server_requests("approval_accept"), [APPROVAL]);
    assert_eq!(
        observed("approval_accept")["probe_created_before_answer"],
        false
    );
    assert_eq!(observed("approval_accept")["probe_created"], true);
    assert_eq!(observed("approval_safe_command")["approval_requests"], 1);
    for (name, item, turn, created) in [
        ("approval_decline", I::Declined, T::Completed, false),
        ("approval_refused", I::Failed, T::Completed, false),
    ] {
        assert_eq!(command_items(name).last(), Some(&item), "{name}");
        assert_eq!(turn_statuses(name), [turn], "{name}");
        assert_eq!(observed(name)["probe_created"], created, "{name}");
    }
    assert_eq!(turn_statuses("approval_cancel"), [T::Interrupted]);
    assert_eq!(observed("approval_cancel")["probe_created"], false);
    // on-request and granular with full access ask nothing.
    assert_eq!(observed("approval_on_request")["approval_requests"], 0);
    let g = &observed("approval_granular")["approval_requests"];
    assert_eq!(
        (&g["command"], &g["safe_command"], &g["patch"]),
        (&0.into(), &0.into(), &0.into())
    );
    // externalSandbox asks like full access does under untrusted.
    let e = &observed("sandbox_external")["approval_requests"];
    assert_eq!((&e["command"], &e["safe_command"]), (&1.into(), &1.into()));

    // apply_patch asks before writing, inside and outside the work dir.
    for (name, created) in [
        ("file_change_accept", true),
        ("file_change_decline", false),
        ("file_change_outside", true),
    ] {
        let o = observed(name);
        assert_eq!(
            o["approval_request"], "item/fileChange/requestApproval",
            "{name}"
        );
        assert_eq!(o["file_created_before_answer"], false, "{name}");
        assert_eq!(o["file_created"], created, "{name}");
    }

    // Hooks: an untrusted hook never runs; a trusted one runs before every
    // tool kind; exit 2 blocks, exit 1 and a timeout fail open.
    assert_eq!(
        observed("hook_untrusted")["hook_log"],
        serde_json::json!([])
    );
    let logged = |n: &str| observed(n)["hook_log"].as_array().map_or(0, Vec::len);
    for name in ["hook_allow", "hook_deny", "hook_fail", "hook_hang"] {
        assert_eq!(logged(name), 4, "{name}");
    }
    assert!(
        observed("hook_allow")["hook_log"][1]
            .as_str()
            .is_some_and(|l| l.ends_with("probe_exists=no"))
    );
    assert_eq!(observed("hook_deny")["probe_created"], false);
    assert_eq!(observed("hook_deny")["file_created"], false);
    for name in ["hook_fail", "hook_hang"] {
        assert_eq!(observed(name)["probe_created"], true, "{name}");
        assert_eq!(observed(name)["file_created"], true, "{name}");
    }

    // Dynamic tools: no approval, and the call id is the model's.
    for name in [
        "dynamic_tool",
        "dynamic_tool_refused",
        "dynamic_tool_unanswered",
    ] {
        assert_eq!(server_requests(name), ["item/tool/call"], "{name}");
        assert_eq!(observed(name)["call_id"], "call_stub_dyn", "{name}");
    }

    // Unanswered server requests: nothing in 95 s; the turn runs on.
    for name in ["hold_approval", "hold_tool_call"] {
        let o = observed(name);
        assert_eq!(o["during_hold"], serde_json::json!([]), "{name}");
        assert_eq!(o["turn_running_after_hold"], true, "{name}");
        assert_eq!(o["turn_status"], "interrupted", "{name}");
    }

    // Steers: taken while a turn runs; refused with a reason otherwise.
    for name in [
        "steer_during_tool",
        "steer_during_stream",
        "steer_after_content",
    ] {
        assert!(
            observed(name)["steer_answer"]["result"]["turnId"].is_string(),
            "{name}"
        );
    }
    assert_eq!(
        observed("steer_idle")["steer_answer"]["error"]["message"],
        "no active turn to steer"
    );
    assert!(
        observed("steer_stale_turn")["steer_answer"]["error"]["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("expected active turn id"))
    );
    // A steer at a turn's end: accepted ones are answered before the turn
    // completes, refused ones after.
    let races = observed("steer_race")["races"].clone();
    for r in races.as_array().unwrap() {
        let want = if r["steer"] == "accepted" {
            "steer_answer"
        } else {
            "turn_completed"
        };
        assert_eq!(r["first"], want, "{r}");
    }

    // Interrupts end the turn but not the process, nor a running command.
    for name in ["interrupt_streaming", "interrupt_running_tool"] {
        assert_eq!(
            turn_statuses(name),
            [T::Interrupted, T::Completed],
            "{name}"
        );
    }
    assert_eq!(
        observed("interrupt_running_tool")["command_finished_after_interrupt"],
        true
    );
    assert_eq!(
        observed("interrupt_pending_approval")["probe_created"],
        false
    );

    // Settings re-sent with thread/resume replace the thread's: started
    // `never`, resumed with `untrusted`, and the next command is asked.
    let s = common::load("resume");
    assert!(
        s.stdin[2].contains(r#""approvalPolicy":"never""#),
        "{}",
        s.stdin[2]
    );
    let o = observed("resume");
    assert_eq!(o["resumed_settings"]["approvalPolicy"], "untrusted");
    assert_eq!(o["approval_requests_after_resume"], 1);
    // A bare resume keeps the thread's own policy: started `never` (not the
    // default), resumed with only the id, and the next command runs unasked.
    let o = observed("resume_bare");
    assert_eq!(o["started_settings"]["approvalPolicy"], "never");
    assert_eq!(o["resumed_settings"]["approvalPolicy"], "never");
    assert_eq!(o["approval_requests_after_resume"], 0);
    assert_eq!(o["probe_created"], true);

    // Unasked turns: a goal makes Codex start turns by itself; a queued
    // input starts one.
    let goal = observed("unrequested_goal")["turns"].clone();
    assert!(goal["started"].as_u64().unwrap() > goal["requested"].as_u64().unwrap() + 5);
    assert_eq!(
        observed("unrequested_goal_disabled")["goal_set_answer"]["error"]["message"],
        "goals feature is disabled"
    );
    let q = observed("unrequested_queue")["turns"].clone();
    assert_eq!(
        (q["requested"].as_u64(), q["started"].as_u64()),
        (Some(1), Some(2))
    );

    // Requests besides the model call.
    let others = |n: &str| {
        common::load(n).meta["other_requests"]
            .as_array()
            .unwrap()
            .len()
    };
    assert!(others("network_default") > 0);
    assert_eq!(others("network_minimal"), 0);

    // Model failures.
    assert_eq!(turn_statuses("api_error"), [T::Failed]);
    assert_eq!(turn_statuses("api_retry"), [T::Completed]);
    // A line that is not JSON is ignored, and the session goes on.
    assert_eq!(observed("malformed_input")["thread_started_after"], true);
}

#[test]
fn every_server_request_method_is_typed() {
    let summary = common::summary();
    let schema: BTreeSet<&str> = summary["server_requests"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let typed: BTreeSet<&str> = ServerRequest::TYPED.iter().copied().collect();
    assert_eq!(typed, schema);
    for m in ClientRequest::TYPED {
        assert!(summary["client_requests"].get(m).is_some(), "{m}");
    }
    for m in ClientNotification::TYPED {
        assert!(summary["client_notifications"].get(m).is_some(), "{m}");
    }
    for m in ServerNotification::TYPED {
        assert!(summary["server_notifications"].get(m).is_some(), "{m}");
    }
}

/// What the Codex home decides on its own: observations listed under "Saved
/// state" in `fixtures/README.md`. Anything an agent can write there and
/// that Codex acts on without a request from the host is a way around the
/// host's gate.
#[test]
fn saved_state_observed_in_0_171_0() {
    // A bare resume trusts the rollout; the state database alone does not
    // decide; a resume that sends the gate settings overrides both.
    let o = observed("resume_tampered_rollout");
    assert_eq!(o["bare_resume"]["approvalPolicy"], "never");
    assert_eq!(o["bare_resume"]["approval_requests"], 0);
    let o = observed("resume_tampered_state");
    assert_eq!(o["tampered"]["state_rows"], "1");
    assert_eq!(o["bare_resume"]["approvalPolicy"], "untrusted");
    assert_eq!(o["bare_resume"]["approval_requests"], 1);
    let o = observed("resume_tampered");
    assert_eq!(o["bare_resume"]["approval_requests"], 0);
    assert_eq!(
        o["resume_with_gate_settings"]["approvalPolicy"],
        "untrusted"
    );
    assert_eq!(o["resume_with_gate_settings"]["approval_requests"], 1);

    // A saved goal, and a saved queue entry, start turns after a resume that
    // sends the gate settings, with no turn/start from the host.
    for name in ["resume_goal", "resume_queue"] {
        let s = common::load(name);
        let last_run_start = s.meta["runs"][0]["stdin"].as_u64().unwrap() as usize;
        assert!(
            !s.stdin[last_run_start..]
                .iter()
                .any(|l| l.contains(r#""method":"turn/start""#)),
            "{name}: the host started a turn"
        );
        assert!(
            observed(name)["turns_started_unasked_after_resume"]
                .as_u64()
                .unwrap()
                >= 1,
            "{name}"
        );
    }

    // Hook trust is saved and holds in the next session; a hook's "allow"
    // does not replace the approval request.
    let o = observed("hook_trust_persists");
    assert_eq!(o["trust_status_in_new_session"], json!(["trusted"]));
    assert_eq!(o["hook_runs_in_new_session"], 1);
    let o = observed("hook_permission_allow");
    assert!(o["hook_runs"].as_u64().unwrap() >= 1);
    assert_eq!(o["approval_requests"], 1);

    // An exec-policy amendment is saved as a rules file in the Codex home,
    // and it, or a rules file planted there, lets a matching command run
    // under `untrusted` with no approval request, after a restart too.
    let o = observed("resume_execpolicy_amendment");
    assert_eq!(
        o["rules_files_in_codex_home"],
        json!(["rules/default.rules"])
    );
    assert_eq!(o["approval_requests_same_session"], 0);
    assert_eq!(o["approval_requests_after_restart"], 0);
    let o = observed("planted_rules_file");
    assert_eq!(o["approval_requests"], 0);
    assert_eq!(o["probe_created"], true);
    // Accept-for-session is not saved.
    let o = observed("resume_accept_for_session");
    assert_eq!(o["approval_requests_same_session"], 0);
    assert_eq!(o["approval_requests_after_restart"], 1);
    assert_eq!(o["rules_files_in_codex_home"], json!([]));
}

/// How the Codex home can be protected: observations listed under
/// "Protecting the Codex home" in `fixtures/README.md`.
#[test]
fn protecting_the_codex_home_in_0_171_0() {
    let unasked = |n: &str| {
        observed(n)["turns_started_unasked_after_resume"]
            .as_u64()
            .unwrap()
    };
    // A saved goal is stopped by features.goals = false, or by deleting its
    // database; a saved queue entry only by deleting its database. Resume
    // still works after either deletion.
    assert_eq!(unasked("resume_goal_feature_off"), 0);
    assert_eq!(unasked("resume_goal_db_deleted"), 0);
    assert_eq!(unasked("resume_queue_no_experimental"), 1);
    assert_eq!(unasked("resume_queue_db_deleted"), 0);
    for n in [
        "resume_goal_feature_off",
        "resume_goal_db_deleted",
        "resume_queue_db_deleted",
    ] {
        assert_eq!(observed(n)["resume_answer_ok"], true, "{n}");
    }

    // Rules and hooks written while a session is live do not take effect in
    // it. config.toml: the thread was started with approvalPolicy untrusted,
    // which overrides config.toml whether or not it is reloaded, so this
    // shows only that a live edit does not weaken an explicit policy.
    let o = observed("live_rules_file")["approval_requests"].clone();
    assert_eq!(
        (
            o["before_the_file"].as_u64(),
            o["after_the_file_same_session"].as_u64()
        ),
        (Some(1), Some(1))
    );
    let o = observed("live_hooks_file");
    assert_eq!(o["trust_status_after_live_edit"], json!(["trusted"]));
    assert_eq!(o["hook_runs_after_live_edit"], 0);
    let o = observed("live_config_edit")["approval_requests"].clone();
    assert_eq!(
        (
            o["before_the_edit"].as_u64(),
            o["after_the_edit_same_session"].as_u64()
        ),
        (Some(1), Some(1))
    );

    // Codex runs, and resumes, with rules/, hooks.json and config.toml
    // read-only, and never writes them in a normal turn.
    for n in ["home_writes", "config_readonly"] {
        let o = observed(n);
        assert!(
            o.get("first_run_failed").is_none() && o.get("resume_run_failed").is_none(),
            "{n}: {o}"
        );
        assert_eq!(
            o["approval_requests"],
            json!({"first_run": 1, "after_resume": 1}),
            "{n}"
        );
        for run in ["first_run_writes", "resume_run_writes"] {
            for kind in ["created", "modified", "deleted"] {
                for p in o[run][kind].as_array().unwrap() {
                    let p = p.as_str().unwrap();
                    assert!(
                        !(p == "config.toml" || p == "hooks.json" || p.starts_with("rules/")),
                        "{n}: {run} {kind} {p}"
                    );
                }
            }
        }
    }
}

/// Prompt content read from the Codex home: observations listed under
/// "Prompt content from the Codex home" in `fixtures/README.md`.
#[test]
fn prompt_content_from_the_codex_home_in_0_171_0() {
    let markers = |n: &str, run: &str| -> Vec<String> {
        observed(n)[run]["markers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_string())
            .collect()
    };
    let skill = "mitzo-planted-skill-marker".to_string();
    let memory = "mitzo-planted-memory-marker".to_string();
    // A planted skill reaches the prompt, from a writable or a read-only
    // skills/, and Codex runs with skills/ read-only even when it never
    // could install its bundled skills.
    assert!(markers("skills_readonly", "writable_skills").contains(&skill));
    assert!(markers("skills_readonly", "readonly_skills_after_install").contains(&skill));
    assert!(
        markers(
            "skills_readonly_from_start",
            "readonly_skills_never_installed"
        )
        .contains(&skill)
    );
    for (n, run) in [
        ("skills_readonly", "readonly_skills_after_install"),
        (
            "skills_readonly_from_start",
            "readonly_skills_never_installed",
        ),
    ] {
        assert!(observed(n)[run].get("failed").is_none(), "{n}");
    }
    // skills.include_instructions = false removes the skills section and the
    // planted skill; features.skill_search = false does not. The empty and
    // absent markers count only if a model request was made.
    for (n, run) in [
        ("skills_include_instructions_off", "with_setting"),
        ("memories_default", "planted_memory"),
    ] {
        let o = &observed(n)[run];
        assert!(o.get("failed").is_none(), "{n}: {o}");
        assert!(o["model_requests"].as_u64().unwrap() >= 1, "{n}");
    }
    assert!(markers("skills_include_instructions_off", "with_setting").is_empty());
    assert!(markers("skills_search_off", "with_setting").contains(&skill));
    // A planted memory stays out of the prompt with memories at their
    // default; the control shows the planting works when they are on.
    assert!(!markers("memories_default", "planted_memory").contains(&memory));
    assert!(markers("memories_on", "planted_memory").contains(&memory));
}

/// Two cases bearing on the launch plan, pinned on their own. The first is
/// unverified: see the note on `memories_db_planted` below.
#[test]
fn launch_plan_cases_in_0_171_0() {
    // UNVERIFIED, a negative observation without a positive control: rows
    // planted in memories_1.sqlite, memories off, did not reach the next
    // launch's model requests. No memories-on capture shows a hand-written
    // stage1_outputs row ever reaches a prompt, so this may only show the
    // planting is ineffective, not that memories off keeps rows out.
    let o = observed("memories_db_planted");
    assert_eq!(o["planted_rows"], "1");
    let after = &o["launch_after_planting"];
    assert!(after.get("failed").is_none());
    assert!(after["model_requests"].as_u64().unwrap() >= 1);
    assert!(
        !after["markers"]
            .as_array()
            .unwrap()
            .contains(&json!("mitzo-planted-memory-marker"))
    );
    // Goal and queue databases deleted together: resume works, no turn
    // starts unasked.
    let o = observed("resume_goal_queue_db_deleted");
    assert_eq!(o["resume_answer_ok"], true);
    assert_eq!(o["turns_started_unasked_after_resume"], 0);
    assert_eq!(o["between_runs"]["deleted"].as_array().unwrap().len(), 6);
}
