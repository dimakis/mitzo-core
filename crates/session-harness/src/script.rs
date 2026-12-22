//! A scripted stub model: what the model "says", written once and rendered in
//! the model API a harness speaks.
//!
//! A [`ModelScript`] is a list of [`Scene`]s. A scene starts at the
//! **latest** user message whose text carries its marker: a prompt, or the
//! prompt a parent gave a sub-agent, which starts the sub-agent's own
//! conversation. The reply is the scene's entry for the request's **step**:
//! the number of assistant messages after that user message. So a prompt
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
    /// Assistant messages already in the conversation.
    pub step: usize,
    /// The tool names the request offered the model.
    pub tools: Vec<String>,
    /// The tool calls the reply made, by ID and name.
    pub calls: Vec<(String, String)>,
    /// The request body.
    pub body: Value,
}

/// The requests a scripted stub has received, in arrival order.
#[derive(Clone, Debug, Default)]
pub struct ScriptLog(Arc<Mutex<Vec<ScriptedRequest>>>);

impl ScriptLog {
    pub fn requests(&self) -> Vec<ScriptedRequest> {
        self.0.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Model requests (not token counts) so far.
    pub fn model_requests(&self) -> Vec<ScriptedRequest> {
        self.requests()
            .into_iter()
            .filter(|r| !r.path.ends_with("/count_tokens"))
            .collect()
    }

    fn push(&self, r: ScriptedRequest) {
        if let Ok(mut v) = self.0.lock() {
            v.push(r);
        }
    }
}

/// A responder that plays `script` in `api`'s dialect, and the log of what it
/// received. Only [`ModelApi::AnthropicMessages`] is rendered so far; the
/// OpenAI dialects are refused until they are written from captured fixtures.
pub fn script_responder(
    api: ModelApi,
    script: ModelScript,
) -> Result<(Responder, ScriptLog), String> {
    if api != ModelApi::AnthropicMessages {
        return Err(format!(
            "the scripted stub model does not render {api:?} yet"
        ));
    }
    let log = ScriptLog::default();
    let log2 = log.clone();
    let ids = Arc::new(AtomicU64::new(1));
    let responder: Responder = Arc::new(move |req: &UpstreamRequest| {
        let at = Instant::now();
        let (resp, rec) = anthropic(&script, &ids, req, at);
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
    fn openai_dialects_are_refused_until_written() {
        assert!(script_responder(ModelApi::OpenAiResponses, script()).is_err());
        assert!(script_responder(ModelApi::OpenAiChat, script()).is_err());
    }
}
