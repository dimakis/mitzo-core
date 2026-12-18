//! Property tests: the codec agrees with the pinned schema about which
//! members each typed object requires, keeps members it does not know, and
//! never panics on damaged lines.
//!
//! Generated with a seeded `fastrand`, so every run checks the same cases and
//! a failure names the seed that reproduces it.

mod common;

use std::collections::BTreeSet;

use common::{requests_by_id, runs, scenarios};
use mitzo_codex_protocol::client::{
    GetAccountResponse, InitializeResponse, ThreadResponse, TurnInterruptResponse,
    TurnStartResponse, TurnSteerResponse,
};
use mitzo_codex_protocol::server::{
    AttestationGenerateResponse, ChatgptAuthTokensRefreshResponse,
    CommandExecutionRequestApprovalResponse, DynamicToolCallResponse,
    FileChangeRequestApprovalResponse, McpServerElicitationRequestResponse,
    PermissionsRequestApprovalResponse, ReviewDecisionResponse, ToolRequestUserInputResponse,
};
use mitzo_codex_protocol::{Message, Response, decode_client, decode_server};
use mitzo_protocol_support::fixtures::random::{key, object_paths, text, value};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const CASES: u64 = 300;

/// Variants of the item union this codec types; the others are kept whole.
const TYPED_ITEMS: &[&str] = &[
    "userMessage",
    "agentMessage",
    "reasoning",
    "commandExecution",
    "fileChange",
    "mcpToolCall",
    "dynamicToolCall",
];

/// How a whole line is checked after a member is removed from it.
type Decodes = Box<dyn Fn(&Value) -> bool>;

fn server_line() -> Decodes {
    Box::new(|v: &Value| decode_server(&v.to_string()).is_ok())
}

fn client_line() -> Decodes {
    Box::new(|v: &Value| decode_client(&v.to_string()).is_ok())
}

/// A response line whose result must read as `T`.
fn answer<T: DeserializeOwned + 'static>(server: bool) -> Decodes {
    Box::new(move |v: &Value| {
        let m = if server {
            decode_server(&v.to_string()).map(|m| m.to_value())
        } else {
            decode_client(&v.to_string()).map(|m| m.to_value())
        };
        let Ok(m) = m else { return false };
        Response::new(m["id"].as_i64().unwrap_or(0).into(), &m["result"])
            .result_as::<T>()
            .is_ok()
    })
}

/// One typed object in a line: where it is, its schema type, and how the
/// line is decoded.
struct Target {
    at: String,
    line: Value,
    pointer: String,
    ty: String,
    decodes: Decodes,
}

struct Checker {
    summary: Value,
    checked: BTreeSet<String>,
    removals: usize,
}

impl Checker {
    /// Removing a required member must be refused, removing an optional
    /// one must not.
    fn check(&mut self, t: &Target) {
        let Some(obj) = t.line.pointer(&t.pointer).and_then(Value::as_object) else {
            return;
        };
        let spec = &self.summary["typed"][&t.ty];
        assert!(
            !spec.is_null(),
            "{}: {} is not in the schema summary",
            t.at,
            t.ty
        );
        let (spec, name) = match spec.get("union").and_then(Value::as_str) {
            Some(tag) => {
                let variant = obj[tag].as_str().unwrap_or("");
                if t.ty == "ThreadItem" && !TYPED_ITEMS.contains(&variant) {
                    return;
                }
                (
                    spec["variants"][variant].clone(),
                    format!("{}:{variant}", t.ty),
                )
            }
            None => (spec.clone(), t.ty.clone()),
        };
        assert!(
            (t.decodes)(&t.line),
            "{}: the line does not decode as it is",
            t.at
        );
        for (list, must_decode) in [("required", false), ("optional", true)] {
            for member in spec[list].as_array().into_iter().flatten() {
                let m = member.as_str().unwrap();
                if !obj.contains_key(m) {
                    continue;
                }
                let mut v = t.line.clone();
                v.pointer_mut(&t.pointer)
                    .and_then(Value::as_object_mut)
                    .unwrap()
                    .remove(m);
                assert_eq!(
                    (t.decodes)(&v),
                    must_decode,
                    "{}: {name} without its {list} member `{m}` (at {})",
                    t.at,
                    t.pointer
                );
                self.removals += 1;
            }
        }
        // A union counts per variant (`ThreadItem:mcpToolCall`), so a typed
        // variant that is never checked shows up as missing.
        self.checked.insert(name);
    }
}

/// The variants of each typed union this codec types; every other variant
/// is kept whole as `Unknown`.
fn typed_variants(summary: &Value, union: &str) -> Vec<String> {
    match union {
        "ThreadItem" => TYPED_ITEMS.iter().map(|s| s.to_string()).collect(),
        "UserInput" => vec!["text".into()],
        _ => summary["typed"][union]["variants"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect(),
    }
}

fn summary_type(summary: &Value, kind: &str, method: &str) -> Option<String> {
    summary[kind][method].as_str().map(str::to_string)
}

/// The typed objects inside a server line.
fn server_targets(summary: &Value, at: &str, line: &Value, out: &mut Vec<Target>) {
    let mut add = |pointer: &str, ty: &str, decodes: Decodes| {
        out.push(Target {
            at: at.to_string(),
            line: line.clone(),
            pointer: pointer.to_string(),
            ty: ty.to_string(),
            decodes,
        })
    };
    let Some(method) = line["method"].as_str() else {
        if line.get("error").is_some() {
            add("/error", "JSONRPCErrorError", server_line());
        }
        return;
    };
    let kind = if line.get("id").is_some() {
        "server_requests"
    } else {
        "server_notifications"
    };
    let typed: &[&str] = if kind == "server_requests" {
        mitzo_codex_protocol::server::ServerRequest::TYPED
    } else {
        mitzo_codex_protocol::server::ServerNotification::TYPED
    };
    if !typed.contains(&method) {
        return;
    }
    if let Some(ty) = summary_type(summary, kind, method) {
        add("/params", &ty, server_line());
    }
    match method {
        "turn/started" | "turn/completed" => {
            add("/params/turn", "Turn", server_line());
            for i in 0..line["params"]["turn"]["items"]
                .as_array()
                .map_or(0, Vec::len)
            {
                add(
                    &format!("/params/turn/items/{i}"),
                    "ThreadItem",
                    server_line(),
                );
            }
        }
        "item/started" | "item/completed" => add("/params/item", "ThreadItem", server_line()),
        "thread/started" => {
            add("/params/thread", "Thread", server_line());
            add("/params/thread/status", "ThreadStatus", server_line());
        }
        "thread/status/changed" => add("/params/status", "ThreadStatus", server_line()),
        "error" => add("/params/error", "TurnError", server_line()),
        "hook/started" | "hook/completed" => add("/params/run", "HookRunSummary", server_line()),
        _ => {}
    }
}

fn client_targets(summary: &Value, at: &str, line: &Value, out: &mut Vec<Target>) {
    let Some(method) = line["method"].as_str() else {
        return;
    };
    let typed = mitzo_codex_protocol::client::ClientRequest::TYPED;
    if line.get("id").is_none() || !typed.contains(&method) {
        return;
    }
    let mut add = |pointer: &str, ty: &str| {
        out.push(Target {
            at: at.to_string(),
            line: line.clone(),
            pointer: pointer.to_string(),
            ty: ty.to_string(),
            decodes: client_line(),
        })
    };
    if let Some(ty) = summary_type(summary, "client_requests", method) {
        add("/params", &ty);
    }
    match method {
        "initialize" => add("/params/clientInfo", "ClientInfo"),
        "turn/start" | "turn/steer" => add("/params/input/0", "UserInput"),
        _ => {}
    }
}

/// The result type of the answer to each typed host request.
fn answer_target(method: &str) -> Option<(&'static str, Decodes)> {
    Some(match method {
        "initialize" => ("InitializeResponse", answer::<InitializeResponse>(true)),
        "thread/start" => ("ThreadStartResponse", answer::<ThreadResponse>(true)),
        "thread/resume" => ("ThreadResumeResponse", answer::<ThreadResponse>(true)),
        "turn/start" => ("TurnStartResponse", answer::<TurnStartResponse>(true)),
        "turn/steer" => ("TurnSteerResponse", answer::<TurnSteerResponse>(true)),
        "turn/interrupt" => (
            "TurnInterruptResponse",
            answer::<TurnInterruptResponse>(true),
        ),
        "account/read" => ("GetAccountResponse", answer::<GetAccountResponse>(true)),
        _ => return None,
    })
}

/// The result type of the host's answer to each server request.
fn host_answer_target(method: &str) -> Option<(&'static str, Decodes)> {
    Some(match method {
        "item/commandExecution/requestApproval" => (
            "CommandExecutionRequestApprovalResponse",
            answer::<CommandExecutionRequestApprovalResponse>(false),
        ),
        "item/fileChange/requestApproval" => (
            "FileChangeRequestApprovalResponse",
            answer::<FileChangeRequestApprovalResponse>(false),
        ),
        "item/tool/call" => (
            "DynamicToolCallResponse",
            answer::<DynamicToolCallResponse>(false),
        ),
        _ => return None,
    })
}

/// Server requests never observed in a capture, built from their schema
/// shapes (required members only), with an answer to each. They are read
/// from the schema, not observed; `fixtures/README.md` says so.
fn from_schema_only() -> Vec<(Value, &'static str, Value, &'static str, Decodes)> {
    let req = |method: &str, params: Value| json!({"id": 9, "method": method, "params": params});
    let ans = |result: Value| json!({"id": 9, "result": result});
    vec![
        (
            req(
                "item/tool/requestUserInput",
                json!({"threadId": "t", "turnId": "u", "itemId": "i", "isBlocking": true, "questions": []}),
            ),
            "ToolRequestUserInputParams",
            ans(json!({"answers": {}})),
            "ToolRequestUserInputResponse",
            answer::<ToolRequestUserInputResponse>(false),
        ),
        (
            req(
                "mcpServer/elicitation/request",
                json!({"threadId": "t", "serverName": "s"}),
            ),
            "McpServerElicitationRequestParams",
            ans(json!({"action": "decline"})),
            "McpServerElicitationRequestResponse",
            answer::<McpServerElicitationRequestResponse>(false),
        ),
        (
            req(
                "item/permissions/requestApproval",
                json!({"threadId": "t", "turnId": "u", "itemId": "i", "startedAtMs": 1, "cwd": "/w", "permissions": {}}),
            ),
            "PermissionsRequestApprovalParams",
            ans(json!({"permissions": {}})),
            "PermissionsRequestApprovalResponse",
            answer::<PermissionsRequestApprovalResponse>(false),
        ),
        (
            req(
                "account/chatgptAuthTokens/refresh",
                json!({"reason": "unauthorized"}),
            ),
            "ChatgptAuthTokensRefreshParams",
            ans(json!({"accessToken": "a", "chatgptAccountId": "b"})),
            "ChatgptAuthTokensRefreshResponse",
            answer::<ChatgptAuthTokensRefreshResponse>(false),
        ),
        (
            req("attestation/generate", json!({})),
            "AttestationGenerateParams",
            ans(json!({"token": "t"})),
            "AttestationGenerateResponse",
            answer::<AttestationGenerateResponse>(false),
        ),
        (
            req(
                "applyPatchApproval",
                json!({"conversationId": "c", "callId": "k", "fileChanges": {}}),
            ),
            "ApplyPatchApprovalParams",
            ans(json!({"decision": "approved"})),
            "ApplyPatchApprovalResponse",
            answer::<ReviewDecisionResponse>(false),
        ),
        (
            req(
                "execCommandApproval",
                json!({"conversationId": "c", "callId": "k", "command": ["ls"], "cwd": "/w", "parsedCmd": []}),
            ),
            "ExecCommandApprovalParams",
            ans(json!({"decision": {"denied": {}}})),
            "ExecCommandApprovalResponse",
            answer::<ReviewDecisionResponse>(false),
        ),
    ]
}

#[test]
fn typed_objects_require_exactly_the_schemas_required_members() {
    let summary = common::summary();
    let mut c = Checker {
        summary: summary.clone(),
        checked: BTreeSet::new(),
        removals: 0,
    };
    for s in scenarios() {
        let mut targets = vec![];
        for (i, l) in s.stdout.iter().enumerate() {
            let v: Value = serde_json::from_str(l).unwrap();
            server_targets(
                &summary,
                &format!("{}/stdout:{}", s.name, i + 1),
                &v,
                &mut targets,
            );
        }
        for (i, l) in common::client_lines(&s) {
            let v: Value = serde_json::from_str(l).unwrap();
            client_targets(
                &summary,
                &format!("{}/stdin:{}", s.name, i + 1),
                &v,
                &mut targets,
            );
        }
        // Answers, correlated by id within each run.
        for (r, run) in runs(&s).iter().enumerate() {
            let asked = requests_by_id(&run.stdin);
            for m in &run.stdout {
                let Message::Response(resp) = m else { continue };
                if let Some((ty, decodes)) = asked.get(&resp.id).and_then(|m| answer_target(m)) {
                    let method = &asked[&resp.id];
                    let line = m.to_value();
                    let at = format!("{} run {r}: answer to {method}", s.name);
                    if method == "turn/start" {
                        targets.push(Target {
                            at: at.clone(),
                            line: line.clone(),
                            pointer: "/result/turn".into(),
                            ty: "Turn".into(),
                            decodes: answer::<TurnStartResponse>(true),
                        });
                    }
                    if method.starts_with("thread/") {
                        targets.push(Target {
                            at: at.clone(),
                            line: line.clone(),
                            pointer: "/result/thread".into(),
                            ty: "Thread".into(),
                            decodes: answer::<ThreadResponse>(true),
                        });
                    }
                    targets.push(Target {
                        at,
                        line,
                        pointer: "/result".into(),
                        ty: ty.into(),
                        decodes,
                    });
                }
            }
            let asked = requests_by_id(&run.stdout);
            for m in &run.stdin {
                let Message::Response(resp) = m else { continue };
                if let Some((ty, decodes)) = asked.get(&resp.id).and_then(|m| host_answer_target(m))
                {
                    targets.push(Target {
                        at: format!("{} run {r}: host answer", s.name),
                        line: m.to_value(),
                        pointer: "/result".into(),
                        ty: ty.into(),
                        decodes,
                    });
                }
            }
        }
        for t in &targets {
            c.check(t);
        }
    }
    for (req, req_ty, ans, ans_ty, decodes) in from_schema_only() {
        let method = req["method"].as_str().unwrap().to_string();
        assert_eq!(
            summary["server_requests"][&method], req_ty,
            "{method}: params type"
        );
        c.check(&Target {
            at: format!("schema example {method}"),
            line: req,
            pointer: "/params".into(),
            ty: req_ty.into(),
            decodes: server_line(),
        });
        c.check(&Target {
            at: format!("schema example answer to {method}"),
            line: ans,
            pointer: "/result".into(),
            ty: ans_ty.into(),
            decodes,
        });
    }
    let thread_closed = json!({"method": "thread/closed", "params": {"threadId": "t"}});
    c.check(&Target {
        at: "schema example thread/closed".into(),
        line: thread_closed,
        pointer: "/params".into(),
        ty: "ThreadClosedNotification".into(),
        decodes: server_line(),
    });
    // Variants no capture produced, built from their schema shapes.
    for account in [
        json!({"type": "chatgpt", "email": null, "planType": "plus"}),
        json!({"type": "apiKey"}),
        json!({"type": "amazonBedrock"}),
        json!({"type": "gcp"}),
    ] {
        c.check(&Target {
            at: format!("schema example account {}", account["type"]),
            line: json!({"id": 1, "result": {"requiresOpenaiAuth": false, "account": account}}),
            pointer: "/result/account".into(),
            ty: "Account".into(),
            decodes: answer::<GetAccountResponse>(true),
        });
    }
    for status in [
        json!({"type": "notLoaded"}),
        json!({"type": "idle"}),
        json!({"type": "systemError"}),
        json!({"type": "active", "activeFlags": ["waitingOnApproval"]}),
    ] {
        c.check(&Target {
            at: format!("schema example status {}", status["type"]),
            line: json!({"method": "thread/status/changed", "params": {"threadId": "t", "status": status}}),
            pointer: "/params/status".into(),
            ty: "ThreadStatus".into(),
            decodes: server_line(),
        });
    }
    let mcp = json!({"method": "item/completed", "params": {"threadId": "t", "turnId": "u",
        "completedAtMs": 1, "item": {"type": "mcpToolCall", "id": "i", "server": "s", "tool": "x",
        "arguments": {"a": 1}, "status": "completed", "durationMs": 3}}});
    c.check(&Target {
        at: "schema example mcpToolCall item".into(),
        line: mcp,
        pointer: "/params/item".into(),
        ty: "ThreadItem".into(),
        decodes: server_line(),
    });

    // Every typed type, and every typed variant of a typed union.
    let mut all = BTreeSet::new();
    for (ty, spec) in summary["typed"].as_object().unwrap() {
        if spec.get("union").is_some() {
            for v in typed_variants(&summary, ty) {
                all.insert(format!("{ty}:{v}"));
            }
        } else {
            all.insert(ty.clone());
        }
    }
    let missing: Vec<&String> = all.difference(&c.checked).collect();
    assert!(missing.is_empty(), "typed types never checked: {missing:?}");
    assert!(c.removals > 1000, "only {} removals", c.removals);
}

// ------------------------------------------------------ tolerance

fn fixture_lines() -> Vec<(String, String, bool)> {
    let mut v = vec![];
    for s in scenarios() {
        for (i, l) in s.stdout.iter().enumerate() {
            v.push((format!("{}/stdout:{}", s.name, i + 1), l.clone(), true));
        }
        for (i, l) in common::client_lines(&s) {
            v.push((format!("{}/stdin:{}", s.name, i + 1), l.clone(), false));
        }
    }
    v
}

fn roundtrip(line: &str, server: bool) -> Result<Value, String> {
    if server {
        decode_server(line)
            .map(|m| m.to_value())
            .map_err(|e| e.to_string())
    } else {
        decode_client(line)
            .map(|m| m.to_value())
            .map_err(|e| e.to_string())
    }
}

#[test]
fn extra_members_anywhere_survive_a_round_trip() {
    let lines = fixture_lines();
    for seed in 0..CASES {
        let mut rng = fastrand::Rng::with_seed(seed);
        let (at, line, server) = &lines[rng.usize(0..lines.len())];
        let mut v: Value = serde_json::from_str(line).unwrap();
        let mut paths = vec![];
        object_paths(&v, String::new(), &mut paths);
        let path = &paths[rng.usize(0..paths.len())];
        if let Some(Value::Object(target)) = v.pointer_mut(path) {
            target.insert(key(&mut rng), value(&mut rng, 2));
        }
        let got = roundtrip(&v.to_string(), *server)
            .unwrap_or_else(|e| panic!("seed {seed}, {at} at {path:?}: {e}"));
        assert_eq!(got, v, "seed {seed}, {at} at {path:?}");
    }
}

#[test]
fn unknown_methods_are_kept_whole() {
    for seed in 0..CASES {
        let mut rng = fastrand::Rng::with_seed(seed);
        let method = format!("future/{}", text(&mut rng));
        let params = value(&mut rng, 2);
        for v in [
            json!({"method": method, "params": params}),
            json!({"id": seed, "method": method, "params": params}),
            json!({"id": seed, "method": method}),
        ] {
            for server in [true, false] {
                assert_eq!(
                    roundtrip(&v.to_string(), server),
                    Ok(v.clone()),
                    "seed {seed}"
                );
            }
        }
    }
}

#[test]
fn decoding_never_panics_on_damaged_lines() {
    let lines = fixture_lines();
    for seed in 0..CASES * 3 {
        let mut rng = fastrand::Rng::with_seed(seed);
        let (_, line, _) = &lines[rng.usize(0..lines.len())];
        let mut b = line.clone().into_bytes();
        match rng.u8(0..3) {
            0 => b.truncate(rng.usize(0..=b.len())),
            1 => {
                let i = rng.usize(0..b.len());
                b[i] = rng.u8(..);
            }
            _ => {
                let i = rng.usize(0..=b.len());
                b.insert(i, b"{}[]\":,0"[rng.usize(0..8)]);
            }
        }
        let s = String::from_utf8_lossy(&b);
        let _ = decode_server(&s);
        let _ = decode_client(&s);
    }
}

/// Closed sets refuse values they do not know: a host must not send, or act
/// on, a decision it does not understand.
#[test]
fn closed_decision_sets_refuse_unknown_values() {
    for (decodes, bad) in [
        (
            answer::<CommandExecutionRequestApprovalResponse>(false),
            json!({"decision": "maybe"}),
        ),
        (
            answer::<CommandExecutionRequestApprovalResponse>(false),
            json!({"decision": {"other": 1}}),
        ),
        (
            answer::<FileChangeRequestApprovalResponse>(false),
            json!({"decision": "later"}),
        ),
        (
            answer::<McpServerElicitationRequestResponse>(false),
            json!({"action": "perhaps"}),
        ),
        (
            answer::<ReviewDecisionResponse>(false),
            json!({"decision": "sure"}),
        ),
    ] {
        assert!(!decodes(&json!({"id": 1, "result": bad})), "{bad}");
    }
}
