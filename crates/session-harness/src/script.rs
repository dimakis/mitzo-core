//! A scripted stub model: what the model "says", written once and rendered in
//! the model API a harness speaks.
//!
//! A [`ModelScript`] is a list of [`Scene`]s. A scene starts at the
//! **latest** user message whose text carries its marker: a prompt, or the
//! prompt a parent gave a sub-agent, which starts the sub-agent's own
//! conversation. The reply is the scene's entry for the request's **step**:
//! the number of assistant replies after that user message. In Anthropic
//! Messages a reply is one assistant message; in OpenAI Responses it is a
//! run of adjacent assistant items (a message, reasoning, or tool calls made
//! together), so a scene's replies are counted the same way in both: one
//! entry per model answer. So a prompt
//! sent to a resumed conversation can start a scene of its own, whatever
//! history came before it. Past the end of a scene, or with no scene, the
//! reply is [`ModelScript::otherwise`]. The choice depends only on the
//! request, so a retry gets the same answer for the same state.
//!
//! [`script_responder`] returns the [`Responder`] and a [`ScriptLog`] of every
//! request, stamped on arrival, which tests use as a witness outside the
//! harness. No model is called.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mitzo_harness::ModelApi;
use serde_json::{Value, json};

use crate::stub::{Responder, StubResponse, UpstreamRequest};

/// One tool call the model makes. `name` is the harness's native name.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptedCall {
    pub name: String,
    pub input: Value,
}

/// One model reply.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// A text answer that ends the turn.
    Text(String),
    /// One assistant message calling these tools, in order.
    Calls(Vec<ScriptedCall>),
    /// An error status, with an API error body.
    Fail { status: u16 },
    /// Wait, then answer `then`: a slow model request.
    Hold { wait: Duration, then: Box<Reply> },
    /// Send `reply`'s content at once, then hold the end of the stream for
    /// `wait`: a reply whose content has started but which has not finished.
    /// Only a streamed request can be held this way; a whole one is sent at
    /// once.
    Tail { reply: Box<Reply>, wait: Duration },
    /// `reply`, reporting `input_tokens` of input in its usage instead of
    /// the usual 10: a conversation that has filled this much context.
    Usage {
        input_tokens: u64,
        reply: Box<Reply>,
    },
}

impl Reply {
    pub fn text(t: impl Into<String>) -> Reply {
        Reply::Text(t.into())
    }

    /// One call of `name` with `input`.
    pub fn call(name: impl Into<String>, input: Value) -> Reply {
        Reply::Calls(vec![ScriptedCall {
            name: name.into(),
            input,
        }])
    }
}

/// The replies for one conversation, by step.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// Text that starts the scene, in a user message.
    pub marker: String,
    pub replies: Vec<Reply>,
}

/// Every scene the stub model plays.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelScript {
    pub scenes: Vec<Scene>,
    /// The reply when no scene matches or a scene has run out.
    pub otherwise: Reply,
}

impl ModelScript {
    /// A script whose every reply is `otherwise`.
    pub fn new(otherwise: Reply) -> Self {
        ModelScript {
            scenes: Vec::new(),
            otherwise,
        }
    }

    /// Add a scene.
    pub fn scene(mut self, marker: impl Into<String>, replies: Vec<Reply>) -> Self {
        self.scenes.push(Scene {
            marker: marker.into(),
            replies,
        });
        self
    }
}

/// One model request the stub received.
#[derive(Clone, Debug)]
pub struct ScriptedRequest {
    /// When it arrived, before it was answered.
    pub at: Instant,
    /// The request path, without its query.
    pub path: String,
    /// The scene it matched.
    pub scene: Option<String>,
    /// Assistant replies already in the conversation after the scene's
    /// user message: assistant messages (Anthropic Messages), or runs of
    /// adjacent assistant items (OpenAI Responses).
    pub step: usize,
    /// The tool names the request offered the model.
    pub tools: Vec<String>,
    /// The tool calls the reply made, by ID and name.
    pub calls: Vec<(String, String)>,
    /// The request body.
    pub body: Value,
}

impl ScriptedRequest {
    /// Whether it was a model request: `/v1/messages` or `/v1/responses`.
    /// A token count, the model list or any other route the stub answered
    /// 404 is not.
    pub fn is_model_request(&self) -> bool {
        matches!(self.path.as_str(), "/v1/messages" | "/v1/responses")
    }
}

/// The requests a scripted stub has received, in arrival order.
#[derive(Clone, Debug, Default)]
pub struct ScriptLog(Arc<Mutex<Vec<ScriptedRequest>>>);

impl ScriptLog {
    pub fn requests(&self) -> Vec<ScriptedRequest> {
        self.0.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Model requests so far ([`ScriptedRequest::is_model_request`]).
    pub fn model_requests(&self) -> Vec<ScriptedRequest> {
        self.requests()
            .into_iter()
            .filter(ScriptedRequest::is_model_request)
            .collect()
    }

    fn push(&self, r: ScriptedRequest) {
        if let Ok(mut v) = self.0.lock() {
            v.push(r);
        }
    }
}

/// A responder that plays `script` in `api`'s dialect, and the log of what it
/// received. [`ModelApi::AnthropicMessages`] and [`ModelApi::OpenAiResponses`]
/// are rendered, the second as the Codex 0.171.0 captures' stub answered
/// (`crates/codex-protocol/examples/capture.rs`); OpenAI's Chat Completions
/// is refused until it is written from captured fixtures. A script the
/// dialect cannot render (in Responses, a freeform call whose input is not
/// text) is refused here, so a mistake in a script is never
/// played as a confusing harness failure.
pub fn script_responder(
    api: ModelApi,
    script: ModelScript,
) -> Result<(Responder, ScriptLog), String> {
    let play: fn(
        &ModelScript,
        &AtomicU64,
        &UpstreamRequest,
        Instant,
    ) -> (StubResponse, ScriptedRequest) = match api {
        ModelApi::AnthropicMessages => anthropic,
        ModelApi::OpenAiResponses => {
            responses::check(&script)?;
            responses::respond
        }
        other => {
            return Err(format!(
                "the scripted stub model does not render {other:?} yet"
            ));
        }
    };
    let log = ScriptLog::default();
    let log2 = log.clone();
    let ids = Arc::new(AtomicU64::new(1));
    let responder: Responder = Arc::new(move |req: &UpstreamRequest| {
        let at = Instant::now();
        let (resp, rec) = play(&script, &ids, req, at);
        log2.push(rec);
        resp
    });
    Ok((responder, log))
}

/// The text of a message's content: a string, or its text blocks joined.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn pick<'a>(script: &'a ModelScript, body: &Value) -> (Option<&'a Scene>, usize) {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    for (i, m) in messages.iter().enumerate().rev() {
        if m["role"] != "user" {
            continue;
        }
        let text = text_of(&m["content"]);
        if let Some(scene) = script.scenes.iter().find(|s| text.contains(&s.marker)) {
            let step = messages[i..]
                .iter()
                .filter(|m| m["role"] == "assistant")
                .count();
            return (Some(scene), step);
        }
    }
    (None, 0)
}

fn anthropic(
    script: &ModelScript,
    ids: &AtomicU64,
    req: &UpstreamRequest,
    at: Instant,
) -> (StubResponse, ScriptedRequest) {
    let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    let mut rec = ScriptedRequest {
        at,
        path: req.path().to_string(),
        scene: None,
        step: 0,
        tools: body["tools"]
            .as_array()
            .map(|t| {
                t.iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        calls: Vec::new(),
        body: body.clone(),
    };
    if req.path() == "/v1/messages/count_tokens" {
        return (StubResponse::json(200, r#"{"input_tokens":10}"#), rec);
    }
    if req.path() != "/v1/messages" {
        return (
            StubResponse::json(
                404,
                r#"{"type":"error","error":{"type":"not_found_error","message":"stub"}}"#,
            ),
            rec,
        );
    }
    let (scene, step) = pick(script, &body);
    rec.scene = scene.map(|s| s.marker.clone());
    rec.step = step;
    let reply = scene
        .and_then(|s| s.replies.get(step))
        .unwrap_or(&script.otherwise);
    let model = body["model"].as_str().unwrap_or("stub-model");
    let stream = body["stream"] == Value::Bool(true);
    let resp = render(reply, model, stream, 10, ids, &mut rec.calls);
    (resp, rec)
}

fn render(
    reply: &Reply,
    model: &str,
    stream: bool,
    input_tokens: u64,
    ids: &AtomicU64,
    calls: &mut Vec<(String, String)>,
) -> StubResponse {
    match reply {
        Reply::Hold { wait, then } => {
            std::thread::sleep(*wait);
            render(then, model, stream, input_tokens, ids, calls)
        }
        Reply::Tail { reply, wait } => {
            let mut r = render(reply, model, stream, input_tokens, ids, calls);
            if stream {
                // Hold just before the stream's end: the content is sent.
                let body = String::from_utf8_lossy(&r.body).into_owned();
                if let Some(at) = body.find("event: message_delta") {
                    r.pause = Some((at, *wait));
                }
            }
            r
        }
        Reply::Usage {
            input_tokens,
            reply,
        } => render(reply, model, stream, *input_tokens, ids, calls),
        Reply::Fail { status } => StubResponse::json(
            *status,
            json!({"type": "error", "error": {"type": "api_error",
                "message": "scripted stub failure"}})
            .to_string(),
        ),
        Reply::Text(t) => message(
            vec![json!({"type": "text", "text": t})],
            "end_turn",
            model,
            stream,
            input_tokens,
            &msg_id(ids),
        ),
        Reply::Calls(cs) => {
            let blocks = cs
                .iter()
                .map(|c| {
                    let id = format!("toolu_mitzo_stub_{:04}", ids.fetch_add(1, Ordering::SeqCst));
                    calls.push((id.clone(), c.name.clone()));
                    json!({"type": "tool_use", "id": id, "name": c.name, "input": c.input})
                })
                .collect();
            message(
                blocks,
                "tool_use",
                model,
                stream,
                input_tokens,
                &msg_id(ids),
            )
        }
    }
}

/// A message ID unique within this stub. Claude Code merges assistant
/// messages that share an ID into one, so a fixed ID would make every reply
/// look like part of the first.
fn msg_id(ids: &AtomicU64) -> String {
    format!("msg_mitzo_stub_{:04}", ids.fetch_add(1, Ordering::SeqCst))
}

fn sse(out: &mut String, name: &str, data: &Value) {
    out.push_str(&format!("event: {name}\ndata: {data}\n\n"));
}

/// A Messages API response with `blocks`, whole or as a stream.
fn message(
    blocks: Vec<Value>,
    stop: &str,
    model: &str,
    stream: bool,
    input_tokens: u64,
    id: &str,
) -> StubResponse {
    if !stream {
        return StubResponse::json(
            200,
            json!({"id": id, "type": "message", "role": "assistant", "model": model,
                "content": blocks, "stop_reason": stop, "stop_sequence": null,
                "usage": {"input_tokens": input_tokens, "output_tokens": 5}})
            .to_string(),
        );
    }
    let mut out = String::new();
    sse(
        &mut out,
        "message_start",
        &json!({"type": "message_start", "message": {
            "id": id, "type": "message", "role": "assistant", "model": model,
            "content": [], "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": input_tokens, "output_tokens": 1}}}),
    );
    for (i, b) in blocks.iter().enumerate() {
        let (start, delta) = if b["type"] == "tool_use" {
            let mut start = b.clone();
            start["input"] = json!({});
            (
                start,
                json!({"type": "input_json_delta", "partial_json": b["input"].to_string()}),
            )
        } else {
            (
                json!({"type": "text", "text": ""}),
                json!({"type": "text_delta", "text": b["text"]}),
            )
        };
        sse(
            &mut out,
            "content_block_start",
            &json!({"type": "content_block_start", "index": i, "content_block": start}),
        );
        sse(
            &mut out,
            "content_block_delta",
            &json!({"type": "content_block_delta", "index": i, "delta": delta}),
        );
        sse(
            &mut out,
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": i}),
        );
    }
    sse(
        &mut out,
        "message_delta",
        &json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": {"input_tokens": input_tokens, "output_tokens": 5}}),
    );
    sse(&mut out, "message_stop", &json!({"type": "message_stop"}));
    StubResponse {
        status: 200,
        content_type: "text/event-stream".into(),
        body: out.into_bytes(),
        pause: None,
    }
}

/// The OpenAI Responses dialect (`POST /v1/responses`), as the stub of the
/// Codex 0.171.0 captures answered: a streamed `response.created`, one
/// output item per text answer or tool call (added, then done), and
/// `response.completed` with usage.
///
/// A request's conversation is its `input` items. A scene starts at the
/// latest user message carrying its marker; its step is the number of
/// assistant replies after it, where a run of adjacent assistant items (a
/// message, reasoning, or tool calls made together) is one reply.
///
/// A [`ScriptedCall`] of one of Codex's [`FREEFORM`] tools is a
/// `custom_tool_call` whose input is the call's input text (a string, or
/// its `input` member). Every other call (`exec_command`, a dynamic tool)
/// is a `function_call` whose arguments are the input as a JSON string. A
/// call named `NAMESPACE.TOOL` is of `TOOL` in that namespace; no tool name
/// has a dot in it.
mod responses {
    use super::*;

    /// Codex's tools that take text and not JSON: a patch, and a script that
    /// calls other tools.
    const FREEFORM: [&str; 2] = ["apply_patch", "exec"];

    /// The text of a freeform call's input: a string, or an object's string
    /// `input` member.
    fn freeform_text(input: &Value) -> Option<&str> {
        input.as_str().or_else(|| input["input"].as_str())
    }

    /// Every reply in `script` can be rendered: each freeform call's input is
    /// text.
    pub(super) fn check(script: &ModelScript) -> Result<(), String> {
        fn reply(r: &Reply) -> Result<(), String> {
            match r {
                Reply::Hold { then: inner, .. }
                | Reply::Tail { reply: inner, .. }
                | Reply::Usage { reply: inner, .. } => reply(inner),
                Reply::Calls(cs) => {
                    for c in cs {
                        if FREEFORM.contains(&c.name.as_str()) && freeform_text(&c.input).is_none()
                        {
                            return Err(format!(
                                "an {} call's input must be text (a string, or an object with \
                                 a string `input`), not {}",
                                c.name, c.input
                            ));
                        }
                    }
                    Ok(())
                }
                Reply::Text(_) | Reply::Fail { .. } => Ok(()),
            }
        }
        script
            .scenes
            .iter()
            .flat_map(|s| &s.replies)
            .chain([&script.otherwise])
            .try_for_each(reply)
    }

    /// Item types the model produced: one reply's parts.
    fn is_assistant(item: &Value) -> bool {
        match item["type"].as_str() {
            Some("message") => item["role"] == "assistant",
            Some(
                "reasoning" | "function_call" | "custom_tool_call" | "local_shell_call"
                | "web_search_call",
            ) => true,
            _ => false,
        }
    }

    /// The text of a user message's content: a string, or its text parts.
    fn user_text(item: &Value) -> Option<String> {
        if item["type"] != "message" || item["role"] != "user" {
            return None;
        }
        Some(match &item["content"] {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        })
    }

    fn pick<'a>(script: &'a ModelScript, body: &Value) -> (Option<&'a Scene>, usize) {
        let items = body["input"].as_array().cloned().unwrap_or_default();
        for (i, item) in items.iter().enumerate().rev() {
            let Some(text) = user_text(item) else {
                continue;
            };
            if let Some(scene) = script.scenes.iter().find(|s| text.contains(&s.marker)) {
                let mut step = 0;
                let mut in_reply = false;
                for later in &items[i + 1..] {
                    let assistant = is_assistant(later);
                    if assistant && !in_reply {
                        step += 1;
                    }
                    in_reply = assistant;
                }
                return (Some(scene), step);
            }
        }
        (None, 0)
    }

    pub(super) fn respond(
        script: &ModelScript,
        ids: &AtomicU64,
        req: &UpstreamRequest,
        at: Instant,
    ) -> (StubResponse, ScriptedRequest) {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let mut rec = ScriptedRequest {
            at,
            path: req.path().to_string(),
            scene: None,
            step: 0,
            tools: body["tools"]
                .as_array()
                .map(|t| {
                    t.iter()
                        .filter_map(|t| t["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            calls: Vec::new(),
            body: body.clone(),
        };
        if req.method != "POST" || req.path() != "/v1/responses" {
            return (
                StubResponse::json(
                    404,
                    json!({"error": {"type": "not_found", "message": "stub"}}).to_string(),
                ),
                rec,
            );
        }
        let (scene, step) = pick(script, &body);
        rec.scene = scene.map(|s| s.marker.clone());
        rec.step = step;
        let reply = scene
            .and_then(|s| s.replies.get(step))
            .unwrap_or(&script.otherwise);
        let stream = body["stream"] == Value::Bool(true);
        let resp = render(reply, stream, 10, ids, &mut rec.calls);
        (resp, rec)
    }

    fn render(
        reply: &Reply,
        stream: bool,
        input_tokens: u64,
        ids: &AtomicU64,
        calls: &mut Vec<(String, String)>,
    ) -> StubResponse {
        match reply {
            Reply::Hold { wait, then } => {
                std::thread::sleep(*wait);
                render(then, stream, input_tokens, ids, calls)
            }
            Reply::Tail { reply, wait } => {
                let mut r = render(reply, stream, input_tokens, ids, calls);
                if stream {
                    // Hold just before the stream's end: the content is sent.
                    let body = String::from_utf8_lossy(&r.body).into_owned();
                    if let Some(at) = body.find("event: response.completed") {
                        r.pause = Some((at, *wait));
                    }
                }
                r
            }
            Reply::Usage {
                input_tokens,
                reply,
            } => render(reply, stream, *input_tokens, ids, calls),
            Reply::Fail { status } => StubResponse::json(
                *status,
                json!({"error": {"type": "server_error",
                    "message": "scripted stub failure"}})
                .to_string(),
            ),
            Reply::Text(t) => {
                let id = format!("msg_mitzo_stub_{:04}", ids.fetch_add(1, Ordering::SeqCst));
                let done = json!({"type": "message", "id": id, "role": "assistant",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": t, "annotations": []}]});
                output(vec![done], stream, input_tokens, ids)
            }
            Reply::Calls(cs) => {
                let items = cs
                    .iter()
                    .map(|c| {
                        let n = ids.fetch_add(1, Ordering::SeqCst);
                        let call_id = format!("call_mitzo_stub_{n:04}");
                        calls.push((call_id.clone(), c.name.clone()));
                        if FREEFORM.contains(&c.name.as_str()) {
                            // `check` refused a script with any other input.
                            let input = freeform_text(&c.input).unwrap_or_else(|| {
                                unreachable!("{} input checked: {}", c.name, c.input)
                            });
                            return json!({"type": "custom_tool_call",
                                "id": format!("ctc_mitzo_stub_{n:04}"), "call_id": call_id,
                                "name": c.name, "status": "completed", "input": input});
                        }
                        let (namespace, name) = match c.name.split_once('.') {
                            Some((namespace, name)) => (Some(namespace), name),
                            None => (None, c.name.as_str()),
                        };
                        let mut item = json!({"type": "function_call",
                            "id": format!("fc_mitzo_stub_{n:04}"), "call_id": call_id,
                            "name": name, "status": "completed",
                            "arguments": c.input.to_string()});
                        if let Some(namespace) = namespace {
                            item["namespace"] = namespace.into();
                        }
                        item
                    })
                    .collect();
                output(items, stream, input_tokens, ids)
            }
        }
    }

    fn usage(input_tokens: u64) -> Value {
        json!({"input_tokens": input_tokens, "input_tokens_details": {"cached_tokens": 0},
            "output_tokens": 5, "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": input_tokens + 5})
    }

    fn event(out: &mut String, data: &Value) {
        let name = data["type"].as_str().unwrap_or("");
        out.push_str(&format!("event: {name}\ndata: {data}\n\n"));
    }

    /// A response with these output items, whole or as a stream.
    fn output(items: Vec<Value>, stream: bool, input_tokens: u64, ids: &AtomicU64) -> StubResponse {
        let id = format!("resp_mitzo_stub_{:04}", ids.fetch_add(1, Ordering::SeqCst));
        if !stream {
            return StubResponse::json(
                200,
                json!({"id": id, "object": "response", "status": "completed",
                    "output": items, "usage": usage(input_tokens)})
                .to_string(),
            );
        }
        let mut out = String::new();
        event(
            &mut out,
            &json!({"type": "response.created", "response": {"id": id}}),
        );
        for (index, done) in items.iter().enumerate() {
            if done["type"] == "message" {
                let mut started = done.clone();
                started["status"] = json!("in_progress");
                started["content"] = json!([]);
                event(
                    &mut out,
                    &json!({"type": "response.output_item.added", "output_index": index,
                        "item": started}),
                );
                event(
                    &mut out,
                    &json!({"type": "response.output_text.delta", "output_index": index,
                        "content_index": 0, "item_id": done["id"],
                        "delta": done["content"][0]["text"]}),
                );
            } else {
                event(
                    &mut out,
                    &json!({"type": "response.output_item.added", "output_index": index,
                        "item": done}),
                );
            }
            event(
                &mut out,
                &json!({"type": "response.output_item.done", "output_index": index,
                    "item": done}),
            );
        }
        event(
            &mut out,
            &json!({"type": "response.completed",
                "response": {"id": id, "usage": usage(input_tokens)}}),
        );
        StubResponse {
            status: 200,
            content_type: "text/event-stream".into(),
            body: out.into_bytes(),
            pause: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(body: Value) -> UpstreamRequest {
        UpstreamRequest {
            method: "POST".into(),
            target: "/v1/messages?beta=true".into(),
            headers: vec![],
            body: body.to_string().into_bytes(),
        }
    }

    fn convo(first: &str, assistants: usize, stream: bool) -> Value {
        let mut messages = vec![json!({"role": "user", "content": first})];
        for _ in 0..assistants {
            messages.push(json!({"role": "assistant", "content": [{"type": "text", "text": "x"}]}));
            messages.push(json!({"role": "user", "content": [{"type": "tool_result",
                "tool_use_id": "t", "content": "r"}]}));
        }
        json!({"model": "m", "stream": stream, "messages": messages,
            "tools": [{"name": "Bash"}, {"name": "Read"}]})
    }

    fn script() -> ModelScript {
        ModelScript::new(Reply::text("done")).scene(
            "[scene:a]",
            vec![
                Reply::call("Bash", json!({"command": "true"})),
                Reply::text("after-tool"),
            ],
        )
    }

    #[test]
    fn scenes_are_picked_by_the_first_user_message_and_the_step() {
        let (r, log) = script_responder(ModelApi::AnthropicMessages, script()).unwrap();
        let first: Value =
            serde_json::from_slice(&r(&req(convo("go [scene:a]", 0, false))).body).unwrap();
        assert_eq!(first["content"][0]["type"], "tool_use");
        assert_eq!(first["content"][0]["name"], "Bash");
        assert_eq!(first["stop_reason"], "tool_use");
        let second: Value =
            serde_json::from_slice(&r(&req(convo("go [scene:a]", 1, false))).body).unwrap();
        assert_eq!(second["content"][0]["text"], "after-tool");
        let past: Value =
            serde_json::from_slice(&r(&req(convo("go [scene:a]", 2, false))).body).unwrap();
        assert_eq!(past["content"][0]["text"], "done");
        let other: Value =
            serde_json::from_slice(&r(&req(convo("no marker", 0, false))).body).unwrap();
        assert_eq!(other["content"][0]["text"], "done");
        let seen = log.model_requests();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0].scene.as_deref(), Some("[scene:a]"));
        assert_eq!(seen[0].calls.len(), 1);
        assert_eq!(seen[0].tools, ["Bash", "Read"]);
        assert_eq!(seen[1].step, 1);
        assert_eq!(seen[3].scene, None);
    }

    #[test]
    fn a_later_prompt_starts_its_scene_after_any_history() {
        let s = script().scene("[scene:b]", vec![Reply::text("b-first")]);
        let (r, log) = script_responder(ModelApi::AnthropicMessages, s).unwrap();
        // A resumed conversation: scene a's history, then a prompt for b.
        let mut body = convo("[scene:a]", 2, false);
        body["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role": "user", "content": "go on [scene:b]"}));
        let reply: Value = serde_json::from_slice(&r(&req(body)).body).unwrap();
        assert_eq!(reply["content"][0]["text"], "b-first");
        let seen = log.model_requests();
        assert_eq!(seen[0].scene.as_deref(), Some("[scene:b]"));
        assert_eq!(seen[0].step, 0);
    }

    #[test]
    fn tool_call_ids_are_unique() {
        let (r, log) = script_responder(ModelApi::AnthropicMessages, script()).unwrap();
        r(&req(convo("[scene:a]", 0, false)));
        r(&req(convo("[scene:a]", 0, true)));
        let ids: Vec<String> = log
            .requests()
            .into_iter()
            .flat_map(|r| r.calls.into_iter().map(|c| c.0))
            .collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn a_streamed_call_carries_its_input_as_a_json_delta() {
        let (r, _) = script_responder(ModelApi::AnthropicMessages, script()).unwrap();
        let resp = r(&req(convo("[scene:a]", 0, true)));
        assert_eq!(resp.content_type, "text/event-stream");
        let text = String::from_utf8(resp.body).unwrap();
        assert!(text.contains(r#""partial_json":"{\"command\":\"true\"}""#));
        assert!(text.contains(r#""stop_reason":"tool_use""#));
        assert!(resp.pause.is_none());
    }

    #[test]
    fn a_tail_holds_only_the_end_of_a_stream() {
        let s = ModelScript::new(Reply::Tail {
            reply: Box::new(Reply::text("hi")),
            wait: Duration::from_millis(5),
        });
        let (r, _) = script_responder(ModelApi::AnthropicMessages, s).unwrap();
        let resp = r(&req(convo("x", 0, true)));
        let (at, wait) = resp.pause.unwrap();
        let body = String::from_utf8(resp.body).unwrap();
        assert!(body[..at].contains(r#""text":"hi""#));
        assert!(body[at..].starts_with("event: message_delta"));
        assert_eq!(wait, Duration::from_millis(5));
    }

    #[test]
    fn a_usage_reply_reports_its_input_whole_or_streamed_and_others_report_10() {
        let s = ModelScript::new(Reply::text("low")).scene(
            "[scene:full]",
            vec![Reply::Usage {
                input_tokens: 195_000,
                reply: Box::new(Reply::text("full")),
            }],
        );
        let (r, _) = script_responder(ModelApi::AnthropicMessages, s).unwrap();
        let whole: Value =
            serde_json::from_slice(&r(&req(convo("[scene:full]", 0, false))).body).unwrap();
        assert_eq!(whole["usage"]["input_tokens"], 195_000);
        assert_eq!(whole["content"][0]["text"], "full");
        let streamed = String::from_utf8(r(&req(convo("[scene:full]", 0, true))).body).unwrap();
        // In message_start and in message_delta.
        assert_eq!(streamed.matches(r#""input_tokens":195000"#).count(), 2);
        // A later step falls through to the low reply.
        let later = String::from_utf8(r(&req(convo("[scene:full]", 1, true))).body).unwrap();
        assert!(!later.contains("195000"));
        assert_eq!(later.matches(r#""input_tokens":10"#).count(), 2);
    }

    #[test]
    fn failures_and_other_paths() {
        let s = ModelScript::new(Reply::Fail { status: 529 });
        let (r, _) = script_responder(ModelApi::AnthropicMessages, s).unwrap();
        assert_eq!(r(&req(convo("x", 0, false))).status, 529);
        let mut count = req(json!({}));
        count.target = "/v1/messages/count_tokens".into();
        assert_eq!(r(&count).status, 200);
        let mut other = req(json!({}));
        other.target = "/v1/models".into();
        assert_eq!(r(&other).status, 404);
    }

    #[test]
    fn a_freeform_call_whose_input_is_not_text_is_refused_up_front() {
        let bad = || Reply::call("apply_patch", json!({"patch": "*** Begin Patch"}));
        let e = script_responder(
            ModelApi::OpenAiResponses,
            ModelScript::new(Reply::call("exec", json!({"cmd": "text(1)"}))),
        );
        assert!(e.err().unwrap().contains("an exec call"));
        for script in [
            ModelScript::new(bad()),
            ModelScript::new(Reply::text("x")).scene("[s]", vec![Reply::text("a"), bad()]),
            ModelScript::new(Reply::Tail {
                reply: Box::new(Reply::Hold {
                    wait: Duration::ZERO,
                    then: Box::new(bad()),
                }),
                wait: Duration::ZERO,
            }),
        ] {
            let e = script_responder(ModelApi::OpenAiResponses, script)
                .err()
                .unwrap();
            assert!(e.contains("apply_patch"), "{e}");
        }
        for good in [
            json!("*** Begin Patch\n"),
            json!({"input": "*** Begin Patch\n"}),
        ] {
            let s = ModelScript::new(Reply::call("apply_patch", good));
            assert!(script_responder(ModelApi::OpenAiResponses, s).is_ok());
        }
        // Anthropic has no such tool shape: its calls are never checked.
        let s = ModelScript::new(bad());
        assert!(script_responder(ModelApi::AnthropicMessages, s).is_ok());
    }

    #[test]
    fn only_model_routes_count_as_model_requests() {
        let (r, log) = script_responder(
            ModelApi::OpenAiResponses,
            ModelScript::new(Reply::text("hi")),
        )
        .unwrap();
        r(&responses_req(codex_convo("x", 0, true)));
        let mut models = responses_req(json!({}));
        models.method = "GET".into();
        models.target = "/v1/models".into();
        r(&models);
        let mut compact = responses_req(json!({}));
        compact.target = "/v1/responses/compact".into();
        r(&compact);
        assert_eq!(log.requests().len(), 3);
        let model: Vec<String> = log.model_requests().into_iter().map(|q| q.path).collect();
        assert_eq!(model, ["/v1/responses"]);

        let (r, log) = script_responder(ModelApi::AnthropicMessages, script()).unwrap();
        r(&req(convo("x", 0, false)));
        let mut count = req(json!({}));
        count.target = "/v1/messages/count_tokens".into();
        r(&count);
        let mut other = req(json!({}));
        other.target = "/v1/models".into();
        r(&other);
        let model: Vec<String> = log.model_requests().into_iter().map(|q| q.path).collect();
        assert_eq!(model, ["/v1/messages"]);
    }

    #[test]
    fn chat_completions_is_refused_until_written() {
        assert!(script_responder(ModelApi::OpenAiChat, script()).is_err());
    }

    fn responses_req(body: Value) -> UpstreamRequest {
        UpstreamRequest {
            method: "POST".into(),
            target: "/v1/responses".into(),
            headers: vec![],
            body: body.to_string().into_bytes(),
        }
    }

    /// A Codex conversation: developer and user messages, then `replies`
    /// tool-call replies, each a reasoning item and a call (one reply)
    /// followed by its output.
    fn codex_convo(first: &str, replies: usize, stream: bool) -> Value {
        let mut input = vec![
            json!({"type": "message", "role": "developer",
                "content": [{"type": "input_text", "text": "[scene:a] in the instructions"}]}),
            json!({"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": first}]}),
        ];
        for n in 0..replies {
            input.push(json!({"type": "reasoning", "id": format!("rs_{n}"), "summary": []}));
            input.push(json!({"type": "function_call", "call_id": format!("c{n}"),
                "name": "exec_command", "arguments": "{}"}));
            input.push(
                json!({"type": "function_call_output", "call_id": format!("c{n}"),
                "output": "ok"}),
            );
        }
        json!({"model": "m", "stream": stream, "store": false, "input": input,
            "tools": [{"type": "function", "name": "exec_command"},
                      {"type": "custom", "name": "apply_patch"}]})
    }

    /// The SSE events of a streamed body, as JSON.
    fn events(body: &[u8]) -> Vec<Value> {
        String::from_utf8(body.to_vec())
            .unwrap()
            .split("\n\n")
            .filter(|e| !e.is_empty())
            .map(|e| {
                let mut lines = e.lines();
                let name = lines.next().unwrap().strip_prefix("event: ").unwrap();
                let data: Value =
                    serde_json::from_str(lines.next().unwrap().strip_prefix("data: ").unwrap())
                        .unwrap();
                assert_eq!(data["type"], name);
                data
            })
            .collect()
    }

    #[test]
    fn responses_scenes_count_replies_after_the_marked_user_message() {
        let s = ModelScript::new(Reply::text("done")).scene(
            "[scene:a]",
            vec![
                Reply::call("exec_command", json!({"cmd": "touch x"})),
                Reply::call("apply_patch", json!("*** Begin Patch\n*** End Patch\n")),
                Reply::text("finished"),
            ],
        );
        let (r, log) = script_responder(ModelApi::OpenAiResponses, s).unwrap();

        let first = events(&r(&responses_req(codex_convo("go [scene:a]", 0, true))).body);
        let types: Vec<&str> = first.iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(
            types,
            [
                "response.created",
                "response.output_item.added",
                "response.output_item.done",
                "response.completed"
            ]
        );
        let call = &first[2]["item"];
        assert_eq!(call["type"], "function_call");
        assert_eq!(call["name"], "exec_command");
        let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(args, json!({"cmd": "touch x"}));

        // One earlier reply (reasoning and a call, together): step 1.
        let second = events(&r(&responses_req(codex_convo("go [scene:a]", 1, true))).body);
        let patch = &second[2]["item"];
        assert_eq!(patch["type"], "custom_tool_call");
        assert_eq!(patch["input"], "*** Begin Patch\n*** End Patch\n");

        let third = events(&r(&responses_req(codex_convo("go [scene:a]", 2, true))).body);
        assert_eq!(third[1]["item"]["status"], "in_progress");
        assert_eq!(third[2]["type"], "response.output_text.delta");
        assert_eq!(third[2]["delta"], "finished");
        assert_eq!(third[3]["item"]["content"][0]["text"], "finished");
        assert_eq!(third[4]["response"]["usage"]["total_tokens"], 15);

        // Past the scene's end, and with no marked user message (the marker
        // in the developer message does not count): `otherwise`.
        let past = events(&r(&responses_req(codex_convo("go [scene:a]", 3, true))).body);
        assert_eq!(past[2]["delta"], "done");
        let none = events(&r(&responses_req(codex_convo("plain", 0, true))).body);
        assert_eq!(none[2]["delta"], "done");

        let reqs = log.model_requests();
        assert_eq!(
            reqs.iter().map(|q| q.step).collect::<Vec<_>>(),
            [0, 1, 2, 3, 0]
        );
        assert_eq!(reqs[0].scene.as_deref(), Some("[scene:a]"));
        assert_eq!(reqs[4].scene, None);
        assert_eq!(reqs[0].tools, ["exec_command", "apply_patch"]);
        assert_eq!(reqs[0].calls.len(), 1);
        assert_eq!(reqs[0].calls[0].1, "exec_command");
        assert_eq!(reqs[0].calls[0].0, call["call_id"].as_str().unwrap());
    }

    #[test]
    fn responses_ids_are_unique_and_calls_made_together_are_one_reply() {
        let s = ModelScript::new(Reply::Calls(vec![
            ScriptedCall {
                name: "exec_command".into(),
                input: json!({"cmd": "a"}),
            },
            ScriptedCall {
                name: "mitzo_probe".into(),
                input: json!({"note": "b"}),
            },
        ]));
        let (r, log) = script_responder(ModelApi::OpenAiResponses, s).unwrap();
        let e = events(&r(&responses_req(codex_convo("x", 0, true))).body);
        let done: Vec<&Value> = e
            .iter()
            .filter(|e| e["type"] == "response.output_item.done")
            .map(|e| &e["item"])
            .collect();
        assert_eq!(done.len(), 2);
        assert_eq!(done[1]["name"], "mitzo_probe");
        assert_ne!(done[0]["call_id"], done[1]["call_id"]);
        assert_eq!(log.model_requests()[0].calls.len(), 2);
    }

    #[test]
    fn responses_calls_carry_a_script_as_text_and_a_namespace_of_their_own() {
        let s = ModelScript::new(Reply::Calls(vec![
            ScriptedCall {
                name: "exec".into(),
                input: json!("text(1)"),
            },
            ScriptedCall {
                name: "mitzo.probe".into(),
                input: json!({"note": "b"}),
            },
            ScriptedCall {
                name: "exec_command".into(),
                input: json!({"cmd": "c"}),
            },
        ]));
        let (r, _) = script_responder(ModelApi::OpenAiResponses, s).unwrap();
        let e = events(&r(&responses_req(codex_convo("x", 0, true))).body);
        let done: Vec<&Value> = e
            .iter()
            .filter(|e| e["type"] == "response.output_item.done")
            .map(|e| &e["item"])
            .collect();
        assert_eq!(done[0]["type"], "custom_tool_call");
        assert_eq!(done[0]["input"], "text(1)");
        assert_eq!(done[1]["type"], "function_call");
        assert_eq!(done[1]["namespace"], "mitzo");
        assert_eq!(done[1]["name"], "probe");
        for plain in [done[0], done[2]] {
            assert!(plain.get("namespace").is_none(), "{plain}");
        }
    }

    #[test]
    fn a_responses_usage_reply_reports_its_input_whole_or_streamed() {
        let full = |reply| Reply::Usage {
            input_tokens: 195_000,
            reply: Box::new(reply),
        };
        let s = ModelScript::new(Reply::text("low"))
            .scene("[scene:full]", vec![full(Reply::text("full"))]);
        let (r, _) = script_responder(ModelApi::OpenAiResponses, s).unwrap();
        let whole: Value =
            serde_json::from_slice(&r(&responses_req(codex_convo("[scene:full]", 0, false))).body)
                .unwrap();
        assert_eq!(whole["usage"]["input_tokens"], 195_000);
        assert_eq!(whole["usage"]["total_tokens"], 195_005);
        let streamed = events(&r(&responses_req(codex_convo("[scene:full]", 0, true))).body);
        let usage = &streamed.last().unwrap()["response"]["usage"];
        assert_eq!(usage["input_tokens"], 195_000);
        // A later step falls through to the low reply.
        let later = events(&r(&responses_req(codex_convo("[scene:full]", 1, true))).body);
        let usage = &later.last().unwrap()["response"]["usage"];
        assert_eq!(usage["input_tokens"], 10);

        // The check on freeform text sees through it.
        let bad = ModelScript::new(full(Reply::call("apply_patch", json!({"cmd": "x"}))));
        assert!(script_responder(ModelApi::OpenAiResponses, bad).is_err());
    }

    #[test]
    fn responses_whole_held_failed_and_other_paths() {
        let (r, _) = script_responder(
            ModelApi::OpenAiResponses,
            ModelScript::new(Reply::text("hi")),
        )
        .unwrap();
        let whole = r(&responses_req(codex_convo("x", 0, false)));
        let v: Value = serde_json::from_slice(&whole.body).unwrap();
        assert_eq!(v["object"], "response");
        assert_eq!(v["output"][0]["content"][0]["text"], "hi");

        let s = ModelScript::new(Reply::Tail {
            reply: Box::new(Reply::text("hi")),
            wait: Duration::from_millis(5),
        });
        let (r, _) = script_responder(ModelApi::OpenAiResponses, s).unwrap();
        let resp = r(&responses_req(codex_convo("x", 0, true)));
        let (at, wait) = resp.pause.unwrap();
        let body = String::from_utf8(resp.body).unwrap();
        assert!(body[..at].contains(r#""delta":"hi""#));
        assert!(body[at..].starts_with("event: response.completed"));
        assert_eq!(wait, Duration::from_millis(5));

        let (r, _) = script_responder(
            ModelApi::OpenAiResponses,
            ModelScript::new(Reply::Fail { status: 500 }),
        )
        .unwrap();
        let failed = r(&responses_req(codex_convo("x", 0, true)));
        assert_eq!(failed.status, 500);
        let v: Value = serde_json::from_slice(&failed.body).unwrap();
        assert_eq!(v["error"]["type"], "server_error");
        let mut other = responses_req(json!({}));
        other.target = "/v1/responses/compact".into();
        assert_eq!(r(&other).status, 404);
        let mut models = responses_req(json!({}));
        models.method = "GET".into();
        models.target = "/v1/models".into();
        assert_eq!(r(&models).status, 404);
    }
}
