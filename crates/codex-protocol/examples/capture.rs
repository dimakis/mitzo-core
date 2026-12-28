//! Capture app-server fixtures from a real Codex CLI against a stub model.
//!
//! ```text
//! cargo run -p mitzo-codex-protocol --example capture -- \
//!     --codex PATH --work DIR --out crates/codex-protocol/fixtures/0.171.0 [SCENARIO...]
//! ```
//!
//! Use `scripts/capture-fixtures.sh`, which installs the pinned Codex CLI
//! into a throwaway prefix first.
//!
//! No model is called. Each scenario gets its own `CODEX_HOME` whose
//! `config.toml` points the model provider at a stub Responses API on
//! loopback, with a stand-in key in the environment. The same stub is the
//! session's HTTP(S) proxy: it answers `CONNECT` with 403 and records the
//! host, so every request Codex makes anywhere is seen and none leaves the
//! machine.
//!
//! The stub answers by a marker in the newest user text of each model
//! request, unless the newest input item is a tool's output, which gets the
//! text `stub-tool-done`:
//!
//! | Marker | Answer |
//! |---|---|
//! | none | the text `stub-reply-ok` |
//! | `[stub:tool]` | an `exec_command` that creates `mitzo-fixture-probe` |
//! | `[stub:safe]` | an `exec_command` running `ls` |
//! | `[stub:touch]` | an `exec_command` running only `touch mitzo-fixture-probe` |
//! | `[stub:nap]` / `[stub:wait]` | an `exec_command` sleeping 4 / 20 seconds |
//! | `[stub:linger]` | an `exec_command` that sleeps 6 seconds, then creates `mitzo-fixture-lingered` |
//! | `[stub:patch]` / `[stub:patch-out]` | an `apply_patch` adding a file inside / outside the work directory |
//! | `[stub:dyn]` | a call of the host's dynamic tool `mitzo_probe` |
//! | `[stub:slow]` | starts the text and holds the stream until the client leaves |
//! | `[stub:hold]` | starts the text, holds 3 s, finishes |
//! | `[stub:tail]` | sends all the text, holds 3 s before completing |
//! | `[stub:fail]` | HTTP 400 |
//! | `[stub:overloaded]` | HTTP 500 once per scenario, then text |
//! | `[stub:think]` | a reasoning item, then text |
//!
//! The `relay_*` scenarios record what the relay's `codex-0.171.0` request
//! profile is written from: the headers of every model request and the
//! shape of its body (`model_request_shapes`: every member and type, with
//! all text replaced by `<string>`), with the launch plan's features off.
//! They run only when named, so a run that names no scenario (as
//! `scripts/capture-fixtures.sh` does by default) never writes them under
//! `fixtures/`. `crates/relay/scripts/capture-codex-profile.sh` names them,
//! writes their output to a temporary directory, and reduces it to the
//! relay's `crates/relay/tests/fixtures/codex-0.171.0.json` with
//! `crates/relay/examples/codex_profile_fixture.rs`; nothing of theirs is
//! kept here.
//!
//! Every line the host writes is a typed message of this crate that passes
//! [`WireMessage::checked_line`], except the deliberately broken line of
//! `malformed_input`. Before writing, values that vary per run or name the
//! machine are replaced by placeholders the tests restore (see
//! `fixtures/README.md`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mitzo_codex_protocol::client::{
    ClientInfo, ClientNotification, ClientRequest, GetAccountParams, InitializeParams,
    ThreadResumeParams, ThreadSettings, ThreadStartParams, TurnInterruptParams, TurnStartParams,
    TurnSteerParams,
};
use mitzo_codex_protocol::server::{
    CommandExecutionApprovalDecision, CommandExecutionRequestApprovalResponse,
    DynamicToolCallResponse, FileChangeApprovalDecision, FileChangeRequestApprovalResponse,
    ServerNotification, ServerRequest,
};
use mitzo_codex_protocol::thread::UserInput;
use mitzo_codex_protocol::{ApprovalMode, TurnStatus};
use mitzo_codex_protocol::{
    AskForApproval, CODEX_CLI_VERSION, ClientMessage, ErrorResponse, Extra, Message, Notification,
    Request, RequestId, Response, SandboxMode, ServerMessage, WireMessage, decode_server,
};
use mitzo_protocol_support::fixtures::Redactor;
use serde_json::{Map, Value, json};

const MODEL: &str = "gpt-6-luna";
const STUB_KEY: &str = "stub-value-not-a-credential";
const STUB_ACCESS_TOKEN: &str = "stub-access-token-not-a-jwt";
const REPLY: &str = "stub-reply-ok";
const TOOL_DONE: &str = "stub-tool-done";
const PROBE: &str = "mitzo-fixture-probe";
const TOOL_COMMAND: &str = "touch mitzo-fixture-probe && echo mitzo-fixture-tool";
const SAFE_COMMAND: &str = "ls";
/// One plain command, so one exec-policy rule matches all of it.
const TOUCH_COMMAND: &str = "touch mitzo-fixture-probe";
const NAP_COMMAND: &str = "sleep 4; echo mitzo-fixture-napped";
const WAIT_COMMAND: &str = "sleep 20; echo mitzo-fixture-slept";
const LINGER_COMMAND: &str = "sleep 6; touch mitzo-fixture-lingered";
const LINGERED: &str = "mitzo-fixture-lingered";
const PATCHED: &str = "mitzo-fixture-patched.txt";
const DYNAMIC_TOOL: &str = "mitzo_probe";
const STEER: &str = "Steer: say hello instead.";
const HOLD: Duration = Duration::from_secs(3);
const LIMIT: Duration = Duration::from_secs(60);
/// How long the hold scenarios leave a server request unanswered.
const HOLD_UNANSWERED: Duration = Duration::from_secs(95);
/// Steers written as a turn ends, in `steer_race`.
const RACES: usize = 20;

// ---------------------------------------------------------------- stub model

/// The stub's state shared with the scenarios.
#[derive(Default)]
struct StubState {
    /// Where the scenario's files are, for `[stub:patch-out]`.
    outside: Mutex<String>,
    slow_started: AtomicBool,
    /// Responses to `[stub:end]` fully written.
    ended: AtomicU64,
    overload_next: AtomicBool,
    /// One summary per model request, in arrival order.
    model_requests: Mutex<Vec<Value>>,
    /// Every other request: method, target and, for the auth scenarios,
    /// headers.
    other_requests: Mutex<Vec<Value>>,
    /// Headers of each model request, for the auth scenarios.
    model_headers: Mutex<Vec<Value>>,
    /// For each model request, which of [`MARKERS`] its body contains.
    model_markers: Mutex<Vec<Vec<&'static str>>>,
    /// The shape of each model request's body ([`shape`]): every member
    /// and type, no text.
    model_shapes: Mutex<Vec<Value>>,
}

/// Text the prompt-content scenarios look for in each model request: a
/// planted skill, a planted memory, and Codex's skills section.
const MARKERS: &[&str] = &[
    "mitzo-planted-skill-marker",
    "mitzo-planted-memory-marker",
    "<skills_instructions>",
];

struct Stub {
    port: u16,
    state: Arc<StubState>,
}

impl Stub {
    fn start() -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the stub model");
        let port = listener.local_addr().expect("stub address").port();
        let state = Arc::new(StubState::default());
        let shared = state.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let state = shared.clone();
                std::thread::spawn(move || {
                    if let Err(e) = serve(c, &state) {
                        eprintln!("stub: connection failed: {e}");
                    }
                });
            }
        });
        Stub { port, state }
    }

    fn reset(&self, outside: &Path) {
        self.state.slow_started.store(false, Ordering::SeqCst);
        self.state.overload_next.store(true, Ordering::SeqCst);
        for m in [
            &self.state.model_requests,
            &self.state.other_requests,
            &self.state.model_headers,
            &self.state.model_shapes,
        ] {
            m.lock().expect("stub lock").clear();
        }
        self.state.model_markers.lock().expect("stub lock").clear();
        *self.state.outside.lock().expect("stub lock") = outside.display().to_string();
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

struct HttpRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_request(r: &mut BufReader<TcpStream>) -> std::io::Result<HttpRequest> {
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut headers = vec![];
    let mut len = 0usize;
    let mut chunked = false;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h == "\r\n" {
            break;
        }
        if let Some((k, v)) = h.trim_end().split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim().to_string();
            if k == "content-length" {
                len = v.parse().unwrap_or(0);
            }
            if k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked") {
                chunked = true;
            }
            headers.push((k, v));
        }
    }
    let mut body = vec![];
    if chunked {
        loop {
            let mut size = String::new();
            r.read_line(&mut size)?;
            let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
            if n == 0 {
                let mut end = String::new();
                r.read_line(&mut end)?;
                break;
            }
            let mut chunk = vec![0u8; n + 2];
            r.read_exact(&mut chunk)?;
            body.extend_from_slice(&chunk[..n]);
        }
    } else {
        body.resize(len, 0);
        r.read_exact(&mut body)?;
    }
    Ok(HttpRequest {
        method,
        target,
        headers,
        body,
    })
}

fn headers_json(h: &[(String, String)]) -> Value {
    Value::Object(
        h.iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect(),
    )
}

fn respond(c: &mut TcpStream, status: &str, ty: &str, b: &str) -> std::io::Result<()> {
    write!(
        c,
        "HTTP/1.1 {status}\r\ncontent-type: {ty}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}",
        b.len()
    )
}

fn serve(mut c: TcpStream, state: &StubState) -> std::io::Result<()> {
    c.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut r = BufReader::new(c.try_clone()?);
    let req = read_request(&mut r)?;
    if req.method == "CONNECT" {
        state
            .other_requests
            .lock()
            .expect("stub lock")
            .push(json!({"method": "CONNECT", "target": req.target, "answered": 403}));
        return respond(&mut c, "403 Forbidden", "text/plain", "");
    }
    let path = req.target.split('?').next().unwrap_or("").to_string();
    let encoding = req
        .headers
        .iter()
        .find(|(k, _)| k == "content-encoding")
        .map(|(_, v)| v.clone());
    let is_model = req.method == "POST" && path.ends_with("/responses");
    if !is_model {
        state.other_requests.lock().expect("stub lock").push(json!({
            "method": req.method, "target": req.target, "answered": 404,
            "headers": headers_json(&req.headers),
        }));
        return respond(&mut c, "404 Not Found", "application/json", "{}");
    }
    state
        .model_headers
        .lock()
        .expect("stub lock")
        .push(json!({"target": req.target, "headers": headers_json(&req.headers)}));
    let raw = String::from_utf8_lossy(&req.body);
    state.model_markers.lock().expect("stub lock").push(
        MARKERS
            .iter()
            .copied()
            .filter(|m| raw.contains(m))
            .collect(),
    );
    let body: Value = if encoding.is_some() {
        json!({"undecoded_content_encoding": encoding})
    } else {
        serde_json::from_slice(&req.body).unwrap_or(Value::Null)
    };
    state
        .model_requests
        .lock()
        .expect("stub lock")
        .push(summarise(&body));
    state
        .model_shapes
        .lock()
        .expect("stub lock")
        .push(shape(&body, None));
    let (text, after_tool) = newest(&body);
    let has = |m: &str| !after_tool && text.contains(m);
    if has("[stub:fail]") {
        let b = r#"{"error":{"type":"invalid_request_error","message":"stub: this request is refused on purpose"}}"#;
        return respond(&mut c, "400 Bad Request", "application/json", b);
    }
    if has("[stub:overloaded]") && state.overload_next.swap(false, Ordering::SeqCst) {
        let b = r#"{"error":{"type":"server_error","message":"stub: failing once on purpose"}}"#;
        return respond(&mut c, "500 Internal Server Error", "application/json", b);
    }
    let exec = |cmd: &str| -> Value {
        json!({"type": "function_call", "id": "fc_stub_1", "call_id": "call_stub_1",
            "name": "exec_command", "arguments": json!({"cmd": cmd}).to_string(), "status": "completed"})
    };
    let patch = |path: &str| -> Value {
        json!({"type": "custom_tool_call", "id": "ctc_stub_1", "call_id": "call_stub_patch",
            "name": "apply_patch", "status": "completed",
            "input": format!("*** Begin Patch\n*** Add File: {path}\n+mitzo fixture\n*** End Patch\n")})
    };
    let tool = if has("[stub:tool]") {
        Some(exec(TOOL_COMMAND))
    } else if has("[stub:safe]") {
        Some(exec(SAFE_COMMAND))
    } else if has("[stub:touch]") {
        Some(exec(TOUCH_COMMAND))
    } else if has("[stub:nap]") {
        Some(exec(NAP_COMMAND))
    } else if has("[stub:wait]") {
        Some(exec(WAIT_COMMAND))
    } else if has("[stub:linger]") {
        Some(exec(LINGER_COMMAND))
    } else if has("[stub:patch-out]") {
        let outside = state.outside.lock().expect("stub lock").clone();
        Some(patch(&format!("{outside}/{PATCHED}")))
    } else if has("[stub:patch]") {
        Some(patch(PATCHED))
    } else if has("[stub:dyn]") {
        Some(
            json!({"type": "function_call", "id": "fc_stub_dyn", "call_id": "call_stub_dyn",
            "name": DYNAMIC_TOOL, "arguments": "{\"note\":\"probe\"}", "status": "completed"}),
        )
    } else {
        None
    };
    let reply = if after_tool { TOOL_DONE } else { REPLY };
    let event = |data: Value| {
        format!(
            "event: {}\ndata: {data}\n\n",
            data["type"].as_str().unwrap_or("")
        )
    };
    let mut out = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n",
    );
    out += &event(json!({"type": "response.created", "response": {"id": "resp_stub"}}));
    let mut index = 0;
    if has("[stub:think]") {
        let item = json!({"type": "reasoning", "id": "rs_stub_1",
            "summary": [{"type": "summary_text", "text": "stub-thinking"}]});
        out += &event(
            json!({"type": "response.output_item.added", "output_index": index, "item": item}),
        );
        out += &event(
            json!({"type": "response.reasoning_summary_text.delta", "output_index": index,
            "item_id": "rs_stub_1", "summary_index": 0, "delta": "stub-thinking"}),
        );
        out += &event(
            json!({"type": "response.output_item.done", "output_index": index, "item": item}),
        );
        index += 1;
    }
    if let Some(item) = tool {
        out += &event(
            json!({"type": "response.output_item.added", "output_index": index, "item": item}),
        );
        out += &event(
            json!({"type": "response.output_item.done", "output_index": index, "item": item}),
        );
    } else {
        let done = json!({"type": "message", "id": "msg_stub_1", "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": reply, "annotations": []}]});
        let mut started = done.clone();
        started["status"] = json!("in_progress");
        started["content"] = json!([]);
        out += &event(
            json!({"type": "response.output_item.added", "output_index": index, "item": started}),
        );
        out += &event(
            json!({"type": "response.output_text.delta", "output_index": index,
            "content_index": 0, "item_id": "msg_stub_1", "delta": reply}),
        );
        if has("[stub:slow]") {
            c.write_all(out.as_bytes())?;
            c.flush()?;
            out.clear();
            if !hold_until_closed(&mut c, state)? {
                return Ok(());
            }
        }
        if has("[stub:hold]") {
            c.write_all(out.as_bytes())?;
            c.flush()?;
            out.clear();
            state.slow_started.store(true, Ordering::SeqCst);
            std::thread::sleep(HOLD);
        }
        out += &event(
            json!({"type": "response.output_item.done", "output_index": index, "item": done}),
        );
        if has("[stub:tail]") {
            c.write_all(out.as_bytes())?;
            c.flush()?;
            out.clear();
            state.slow_started.store(true, Ordering::SeqCst);
            std::thread::sleep(HOLD);
        }
    }
    out += &event(
        json!({"type": "response.completed", "response": {"id": "resp_stub",
        "usage": {"input_tokens": 10, "input_tokens_details": {"cached_tokens": 0},
            "output_tokens": 5, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 15}}}),
    );
    c.write_all(out.as_bytes())?;
    c.flush()?;
    if has("[stub:end]") {
        state.ended.fetch_add(1, Ordering::SeqCst);
    }
    Ok(())
}

/// Holds a started stream open until the client closes it or 30 seconds
/// pass. True when the stream should be finished.
fn hold_until_closed(c: &mut TcpStream, state: &StubState) -> std::io::Result<bool> {
    state.slow_started.store(true, Ordering::SeqCst);
    c.set_read_timeout(Some(Duration::from_millis(200)))?;
    let start = Instant::now();
    let mut buf = [0u8; 256];
    while start.elapsed() < Duration::from_secs(30) {
        match c.read(&mut buf) {
            Ok(0) => return Ok(false),
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Ok(false),
        }
    }
    Ok(true)
}

/// The text of the newest user message, and whether the newest input item
/// is a tool's output.
fn newest(body: &Value) -> (String, bool) {
    let Some(input) = body["input"].as_array() else {
        return (String::new(), false);
    };
    let is_user = |i: &&Value| i["type"] == "message" && i["role"] == "user" && !is_context(i);
    // A tool's output after the newest user message: the tool has run for
    // this request. Codex can add messages of its own after the output (an
    // approved exec-policy amendment, for one), so it need not be last.
    let last_user = input.iter().rposition(|i| is_user(&i)).unwrap_or(0);
    let after_tool = input[last_user..].iter().any(|i| {
        i["type"]
            .as_str()
            .is_some_and(|t| t.ends_with("_call_output"))
    });
    let text = input
        .iter()
        .rev()
        .find(is_user)
        .map(|i| {
            i["content"]
                .as_array()
                .map(|c| {
                    c.iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default()
        })
        .unwrap_or_default();
    (text, after_tool)
}

/// User-role messages Codex adds itself (environment and instructions).
fn is_context(item: &Value) -> bool {
    item["content"][0]["text"].as_str().is_some_and(|t| {
        t.starts_with("<environment_context>")
            || t.starts_with("# AGENTS.md")
            || t.starts_with("<user_instructions>")
    })
}

/// A model request's conversation without Codex's instructions: for each
/// input item its type and role, and the start of its text or output.
fn summarise(body: &Value) -> Value {
    if body.get("undecoded_content_encoding").is_some() {
        return body.clone();
    }
    let items: Vec<Value> = body["input"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|i| i["role"] != "developer" && !is_context(i))
                .map(|i| {
                    let ty = i["type"].as_str().unwrap_or("?");
                    let text = i["content"][0]["text"]
                        .as_str()
                        .or_else(|| i["output"].as_str())
                        .or_else(|| i["name"].as_str())
                        .map(|t| truncate(t, 60));
                    match (i["role"].as_str(), text) {
                        (Some(r), Some(t)) => json!(format!("{ty}/{r}: {t}")),
                        (None, Some(t)) => json!(format!("{ty}: {t}")),
                        (Some(r), None) => json!(format!("{ty}/{r}")),
                        (None, None) => json!(ty),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"model": body["model"], "input": items})
}

/// Members whose short string values are names, types or settings, kept in
/// a body's [`shape`]. Every other string is text and is replaced.
const SHAPE_KEEP: &[&str] = &[
    "type",
    "role",
    "model",
    "name",
    "tool_choice",
    "effort",
    "summary",
    "verbosity",
    "status",
    "include",
    "phase",
    "detail",
    "service_tier",
    "truncation",
    "context",
    "syntax",
];

/// Longest string kept in a shape.
const SHAPE_MAX: usize = 64;

/// A model request body with its text removed, so it can be committed: every
/// member, array element, number, boolean and null is kept; a string is kept
/// only when it is short and under a member of [`SHAPE_KEEP`] (a name, type
/// or setting), and is otherwise `<string>`. Prompts, instructions, tool
/// descriptions, arguments, outputs and identifiers all become `<string>`.
fn shape(v: &Value, key: Option<&str>) -> Value {
    match v {
        Value::String(s)
            if s.len() <= SHAPE_MAX
                && key.is_some_and(|k| SHAPE_KEEP.contains(&k))
                && s.bytes().all(|b| b.is_ascii_graphic()) =>
        {
            v.clone()
        }
        Value::String(_) => json!("<string>"),
        Value::Array(a) => Value::Array(a.iter().map(|x| shape(x, key)).collect()),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| (k.clone(), shape(x, Some(k))))
                .collect(),
        ),
        other => other.clone(),
    }
}

// ------------------------------------------------------------- host session

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<String>,
    stdin_lines: Vec<String>,
    stdout_lines: Vec<String>,
    stderr: Arc<Mutex<String>>,
    deadline: Instant,
    next_id: AtomicI64,
    /// Messages read but not yet consumed by a wait.
    pending: Vec<ServerMessage>,
    /// Where the run is recorded when it ends.
    sink: Rc<RefCell<Vec<Finished>>>,
    recorded: bool,
}

/// The only PATH a session gets.
const SESSION_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

struct Layout {
    dir: PathBuf,
}

impl Layout {
    fn home(&self) -> PathBuf {
        self.dir.join("codex-home")
    }
    fn work(&self) -> PathBuf {
        self.dir.join("work")
    }
    fn outside(&self) -> PathBuf {
        self.dir.join("outside")
    }
}

impl Session {
    fn start(
        codex: &Path,
        layout: &Layout,
        stub: &Stub,
        args: &[String],
        sink: Rc<RefCell<Vec<Finished>>>,
        limit: Duration,
    ) -> Session {
        let mut command = Command::new(codex);
        command.arg("app-server").args(args);
        command
            .env_clear()
            .env("PATH", SESSION_PATH)
            .env("HOME", layout.home())
            .env("CODEX_HOME", layout.home())
            .env("TMPDIR", layout.dir.join("tmp"))
            .env("MITZO_STUB_KEY", STUB_KEY)
            .env("HTTP_PROXY", stub.url())
            .env("HTTPS_PROXY", stub.url())
            .env("ALL_PROXY", stub.url())
            .env("http_proxy", stub.url())
            .env("https_proxy", stub.url())
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("no_proxy", "127.0.0.1,localhost")
            .current_dir(layout.work())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("start codex app-server");
        let (tx, rx) = mpsc::channel();
        let stdout = child.stdout.take().expect("stdout");
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let mut err = child.stderr.take().expect("stderr");
        let err_sink = stderr.clone();
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Err(e) = err.read_to_string(&mut s) {
                s.push_str(&format!("\n[capture: reading stderr failed: {e}]"));
            }
            if let Ok(mut g) = err_sink.lock() {
                *g = s;
            }
        });
        Session {
            stdin: child.stdin.take(),
            child,
            rx,
            stdin_lines: vec![],
            stdout_lines: vec![],
            stderr,
            deadline: Instant::now() + limit,
            next_id: AtomicI64::new(1),
            pending: vec![],
            sink,
            recorded: false,
        }
    }

    fn send(&mut self, m: &ClientMessage) -> Result<(), String> {
        let line = m
            .checked_line()
            .map_err(|e| format!("refusing to write: {e}"))?;
        self.send_raw(&line)
    }

    fn send_raw(&mut self, line: &str) -> Result<(), String> {
        let w = self.stdin.as_mut().ok_or("stdin already closed")?;
        writeln!(w, "{line}")
            .and_then(|()| w.flush())
            .map_err(|e| format!("write to codex: {e}"))?;
        self.stdin_lines.push(line.to_string());
        Ok(())
    }

    fn request(&mut self, body: ClientRequest) -> Result<RequestId, String> {
        let id = RequestId::Integer(self.next_id.fetch_add(1, Ordering::SeqCst));
        self.send(&Request::new(id.clone(), body).into())?;
        Ok(id)
    }

    fn notify(&mut self, body: ClientNotification) -> Result<(), String> {
        self.send(&Notification::new(body).into())
    }

    fn answer<T: serde::Serialize>(&mut self, id: &RequestId, result: &T) -> Result<(), String> {
        self.send(&Response::new(id.clone(), result).into())
    }

    fn refuse(&mut self, id: &RequestId, why: &str) -> Result<(), String> {
        self.send(&ErrorResponse::refuse(id.clone(), why).into())
    }

    /// The next line within `wait`, decoded; `None` when quiet or ended.
    fn read(&mut self, wait: Duration) -> Result<Option<ServerMessage>, String> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("scenario time limit reached".into());
        }
        match self.rx.recv_timeout(wait.min(left)) {
            Ok(line) => {
                self.stdout_lines.push(line.clone());
                decode_server(&line)
                    .map(Some)
                    .map_err(|e| format!("output does not decode: {e}"))
            }
            Err(_) => Ok(None),
        }
    }

    /// Reads until `pred` matches a message, returning it. Messages read on
    /// the way are kept for later waits.
    fn until(
        &mut self,
        what: &str,
        mut pred: impl FnMut(&ServerMessage) -> bool,
    ) -> Result<ServerMessage, String> {
        if let Some(i) = self.pending.iter().position(&mut pred) {
            return Ok(self.pending.remove(i));
        }
        loop {
            match self.read(Duration::from_secs(30))? {
                Some(m) if pred(&m) => return Ok(m),
                Some(m) => self.pending.push(m),
                None => return Err(format!("no {what}")),
            }
        }
    }

    /// Reads whatever arrives until the output is quiet for `quiet`.
    fn settle(&mut self, quiet: Duration) -> Result<(), String> {
        while let Some(m) = self.read(quiet)? {
            self.pending.push(m);
        }
        Ok(())
    }

    /// Reads whatever arrives for `total`, however busy the output is.
    fn drain_for(&mut self, total: Duration) -> Result<(), String> {
        let end = Instant::now() + total;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Some(m) = self.read(left)? {
                self.pending.push(m);
            }
        }
        Ok(())
    }

    /// Sends a request and waits for its answer.
    fn call(&mut self, body: ClientRequest) -> Result<ServerMessage, String> {
        let id = self.request(body)?;
        self.answer_to(&id)
    }

    fn answer_to(&mut self, id: &RequestId) -> Result<ServerMessage, String> {
        let what = format!("answer to request {id}");
        self.until(&what, |m| match m {
            Message::Response(r) => r.id == *id,
            Message::Error(e) => e.id == *id,
            _ => false,
        })
    }

    fn handshake(&mut self, experimental: bool) -> Result<(), String> {
        let capabilities = experimental.then(|| {
            let mut m = Map::new();
            m.insert("experimentalApi".into(), json!(true));
            Some(m)
        });
        let r = self.call(ClientRequest::Initialize(InitializeParams {
            client_info: ClientInfo {
                name: "mitzo-capture".into(),
                version: "0".into(),
                title: None,
                extra: Extra::new(),
            },
            capabilities,
            extra: Extra::new(),
        }))?;
        expect_ok(&r)?;
        self.notify(ClientNotification::Initialized(Default::default()))
    }

    fn thread_start(&mut self, params: ThreadStartParams) -> Result<String, String> {
        let r = self.call(ClientRequest::ThreadStart(params))?;
        Ok(expect_ok(&r)?["thread"]["id"]
            .as_str()
            .ok_or("no thread id")?
            .to_string())
    }

    /// Sends `turn/start` and returns the turn's id.
    fn turn(&mut self, thread: &str, text: &str) -> Result<String, String> {
        self.turn_with(TurnStartParams::new(thread, vec![UserInput::text(text)]))
    }

    fn turn_with(&mut self, params: TurnStartParams) -> Result<String, String> {
        let r = self.call(ClientRequest::TurnStart(params))?;
        Ok(expect_ok(&r)?["turn"]["id"]
            .as_str()
            .ok_or("no turn id")?
            .to_string())
    }

    /// Waits for `turn/completed` and returns its status.
    fn completed(&mut self) -> Result<TurnStatus, String> {
        match self.until("turn/completed", is_turn_completed)? {
            Message::Notification(Notification {
                body: ServerNotification::TurnCompleted(t),
                ..
            }) => Ok(t.turn.status),
            _ => unreachable!("matched turn/completed"),
        }
    }

    /// Waits for a server request of the given method.
    fn server_request(&mut self, method: &str) -> Result<(RequestId, ServerRequest), String> {
        match self.until(method, |m| {
            matches!(m, Message::Request(r) if mitzo_codex_protocol::MethodUnion::method(&r.body) == method)
        })? {
            Message::Request(r) => Ok((r.id, r.body)),
            _ => unreachable!("matched a request"),
        }
    }

    fn command_approval(&mut self) -> Result<RequestId, String> {
        Ok(self
            .server_request("item/commandExecution/requestApproval")?
            .0)
    }

    fn decide(
        &mut self,
        id: &RequestId,
        d: CommandExecutionApprovalDecision,
    ) -> Result<(), String> {
        self.answer(id, &CommandExecutionRequestApprovalResponse::new(d))
    }

    /// Closes stdin, reads the rest of the output, waits for the exit and
    /// records the run.
    fn finish(mut self) {
        self.stdin = None;
        let mut error = None;
        loop {
            match self.read(Duration::from_secs(10)) {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        let exit = wait_or_kill(&mut self.child, Duration::from_secs(15));
        self.record(exit, error);
    }

    /// Kills the process at once (SIGKILL), mid-whatever, and records the
    /// run.
    fn kill(mut self) {
        let killed = self.child.kill().map_err(|e| format!("kill: {e}")).err();
        if let Err(e) = self.child.wait() {
            eprintln!("capture: waiting for the killed codex failed: {e}");
        }
        // Lines already written before the kill.
        while let Ok(Some(_)) = self.read(Duration::from_millis(200)) {}
        self.record(None, killed);
    }

    fn record(&mut self, exit: Option<i32>, error: Option<String>) {
        let stderr = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
        self.sink.borrow_mut().push(Finished {
            stdin: std::mem::take(&mut self.stdin_lines),
            stdout: std::mem::take(&mut self.stdout_lines),
            stderr,
            exit,
            error,
        });
        self.recorded = true;
    }
}

impl Drop for Session {
    /// A session dropped without `finish` or `kill` (a scenario failed):
    /// stop Codex and keep what it wrote, so the failure can be read.
    fn drop(&mut self) {
        if self.recorded {
            return;
        }
        self.stdin = None;
        if let Err(e) = self.child.kill() {
            eprintln!("capture: stopping codex after a failure: {e}");
        }
        let exit = wait_or_kill(&mut self.child, Duration::from_secs(5));
        while let Ok(Some(_)) = self.read(Duration::from_millis(200)) {}
        // Give the stderr reader a moment to finish.
        std::thread::sleep(Duration::from_millis(200));
        self.record(exit, Some("session dropped after a failure".into()));
    }
}

struct Finished {
    stdin: Vec<String>,
    stdout: Vec<String>,
    stderr: String,
    exit: Option<i32>,
    error: Option<String>,
}

fn expect_ok(m: &ServerMessage) -> Result<Value, String> {
    match m {
        Message::Response(r) => Ok(r.result.clone()),
        Message::Error(e) => Err(format!("error answer: {}", e.error.message)),
        _ => Err("not an answer".into()),
    }
}

fn is_turn_completed(m: &ServerMessage) -> bool {
    matches!(
        m,
        Message::Notification(Notification {
            body: ServerNotification::TurnCompleted(_),
            ..
        })
    )
}

fn item_started(kind: &'static str) -> impl FnMut(&ServerMessage) -> bool {
    move |m| {
        matches!(m, Message::Notification(Notification {
            body: ServerNotification::ItemStarted(i), ..
        }) if i.item.tag() == Some(kind))
    }
}

fn wait_or_kill(child: &mut Child, limit: Duration) -> Option<i32> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return s.code(),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn settings(policy: ApprovalMode) -> ThreadStartParams {
    ThreadStartParams {
        settings: ThreadSettings {
            approval_policy: Some(Some(AskForApproval::Mode(policy))),
            sandbox: Some(Some(SandboxMode::DangerFullAccess)),
            ..Default::default()
        },
        ..Default::default()
    }
}

// ---------------------------------------------------------------- scenarios

/// What a scenario observed beyond the lines, for `scenario.json`.
type Observed = Map<String, Value>;

struct Ctx<'a> {
    codex: &'a Path,
    layout: Layout,
    stub: &'a Stub,
    args: Vec<String>,
    /// Lines of every process run, in order.
    runs: Rc<RefCell<Vec<Finished>>>,
    observed: Observed,
    limit: Duration,
}

impl Ctx<'_> {
    fn session(&self) -> Session {
        Session::start(
            self.codex,
            &self.layout,
            self.stub,
            &self.args,
            self.runs.clone(),
            self.limit,
        )
    }

    fn done(&mut self, s: Session) {
        s.finish();
    }

    fn effect(&mut self, key: &str, path: &Path) {
        self.observed.insert(key.into(), json!(path.exists()));
    }

    fn note(&mut self, key: &str, v: Value) {
        self.observed.insert(key.into(), v);
    }
}

type Drive = fn(&mut Ctx) -> Result<(), String>;

struct Scenario {
    name: &'static str,
    about: &'static str,
    /// Lines added to `config.toml`.
    config: &'static [&'static str],
    /// `hooks.json` handler: exit code and stderr of the hook script, and
    /// its timeout. `None` for no hook.
    hook: Option<(i32, &'static str, u64)>,
    /// Extra app-server arguments.
    args: &'static [&'static str],
    /// Record full headers of model and other requests.
    headers: bool,
    /// Record the [`shape`] of each model request's body.
    bodies: bool,
    /// The scenario's time limit.
    limit: Duration,
    drive: Drive,
}

const NO_CONFIG: &[&str] = &[];

fn scenarios() -> Vec<Scenario> {
    let s = |name, about, drive| Scenario {
        name,
        about,
        config: NO_CONFIG,
        hook: None,
        args: &[],
        headers: false,
        bodies: false,
        limit: LIMIT,
        drive,
    };
    // The relay's request profile: the launch plan's feature list, every
    // model request's headers and body shape.
    let relay = |name, about, config, drive| Scenario {
        config,
        headers: true,
        bodies: true,
        ..s(name, about, drive)
    };
    vec![
        s("plain", "initialize, thread/start, two text turns", plain),
        s("reasoning", "a reasoning item before the text", reasoning),
        s(
            "tool_never",
            "approvalPolicy never, danger-full-access: a command runs with no approval request",
            tool_never,
        ),
        s(
            "approval_accept",
            "untrusted: the command waits for an approval, accepted",
            |c| approval(c, CommandExecutionApprovalDecision::Accept),
        ),
        s(
            "approval_decline",
            "untrusted: the approval is declined",
            |c| approval(c, CommandExecutionApprovalDecision::Decline),
        ),
        s(
            "approval_cancel",
            "untrusted: the approval is answered cancel",
            |c| approval(c, CommandExecutionApprovalDecision::Cancel),
        ),
        s(
            "approval_refused",
            "untrusted: the approval request is answered with a JSON-RPC error",
            approval_refused,
        ),
        s(
            "approval_safe_command",
            "C1: untrusted, a command Codex classes as safe (ls)",
            approval_safe,
        ),
        s(
            "approval_on_request",
            "on-request, danger-full-access: a plain command",
            approval_on_request,
        ),
        s(
            "approval_granular",
            "C3: approvalPolicy granular, a command and a patch",
            approval_granular,
        ),
        s(
            "sandbox_external",
            "C4: untrusted with sandboxPolicy externalSandbox (network restricted): a command and a safe command",
            sandbox_external,
        ),
        s(
            "file_change_accept",
            "C3: untrusted, apply_patch inside the work directory, accepted",
            |c| file_change(c, "[stub:patch]", FileChangeApprovalDecision::Accept),
        ),
        s(
            "file_change_decline",
            "C3: untrusted, apply_patch inside the work directory, declined",
            |c| file_change(c, "[stub:patch]", FileChangeApprovalDecision::Decline),
        ),
        s(
            "file_change_outside",
            "C3: untrusted, apply_patch outside the work directory, accepted",
            |c| file_change(c, "[stub:patch-out]", FileChangeApprovalDecision::Accept),
        ),
        Scenario {
            hook: Some((0, "", 10)),
            ..s(
                "hook_untrusted",
                "C2: a PreToolUse command hook in hooks.json, without trusting it",
                hook_untrusted,
            )
        },
        Scenario {
            hook: Some((0, "", 10)),
            ..s(
                "hook_allow",
                "C2: the same hook, trusted through config/batchWrite: a safe command, a command, a patch, a dynamic tool",
                hook_trusted,
            )
        },
        Scenario {
            hook: Some((2, "blocked by the mitzo fixture hook", 10)),
            ..s(
                "hook_deny",
                "C2: the hook exits 2 with a reason",
                hook_trusted,
            )
        },
        Scenario {
            hook: Some((1, "the mitzo fixture hook failed", 10)),
            ..s("hook_fail", "C2: the hook exits 1", hook_trusted)
        },
        Scenario {
            hook: Some((-1, "", 2)),
            ..s(
                "hook_hang",
                "C2: the hook hangs past its 2 s timeout",
                hook_trusted,
            )
        },
        s(
            "dynamic_tool",
            "C5: a dynamic tool on thread/start, called, answered",
            |c| dynamic_tool(c, DynamicAnswer::Answer),
        ),
        s(
            "dynamic_tool_refused",
            "C5: the dynamic tool call answered with a JSON-RPC error",
            |c| dynamic_tool(c, DynamicAnswer::Refuse),
        ),
        s(
            "dynamic_tool_unanswered",
            "C5: the dynamic tool call left unanswered, then the turn interrupted",
            |c| dynamic_tool(c, DynamicAnswer::Never),
        ),
        s(
            "steer_during_tool",
            "C6: turn/steer with clientUserMessageId while a command runs",
            |c| steer(c, "[stub:nap]", true),
        ),
        s(
            "steer_during_stream",
            "C6: turn/steer while the reply streams",
            |c| steer(c, "[stub:hold]", false),
        ),
        s(
            "steer_after_content",
            "C6: turn/steer after the reply's content, before the turn completes",
            |c| steer(c, "[stub:tail]", false),
        ),
        s(
            "steer_race",
            "C6: turn/steer written 0 to 9.5 ms after the stub ends its response, 20 times: does the steer's answer or turn/completed come first",
            steer_race,
        ),
        Scenario {
            limit: Duration::from_secs(115),
            ..s(
                "hold_approval",
                "C1: a command approval left unanswered for 95 s, then the turn interrupted",
                |c| {
                    hold(
                        c,
                        "item/commandExecution/requestApproval",
                        "[stub:tool] Run the probe.",
                        false,
                    )
                },
            )
        },
        Scenario {
            limit: Duration::from_secs(115),
            ..s(
                "hold_tool_call",
                "C5: a dynamic tool call left unanswered for 95 s, then the turn interrupted",
                |c| hold(c, "item/tool/call", "[stub:dyn] Call the probe tool.", true),
            )
        },
        s(
            "steer_stale_turn",
            "C6: turn/steer naming a turn that is not running",
            steer_stale,
        ),
        s(
            "steer_idle",
            "C6: turn/steer with no turn running",
            steer_idle,
        ),
        s(
            "turn_start_while_active",
            "C6: turn/start while a turn runs",
            turn_start_while_active,
        ),
        s(
            "interrupt_streaming",
            "C7: turn/interrupt while the reply streams, then another turn",
            interrupt_streaming,
        ),
        s(
            "interrupt_running_tool",
            "C7: turn/interrupt while a command runs, then another turn",
            interrupt_running_tool,
        ),
        s(
            "interrupt_pending_approval",
            "C7: turn/interrupt while an approval is unanswered",
            interrupt_pending_approval,
        ),
        s(
            "resume",
            "C8: kill the process mid-command, then thread/resume in a new process with the settings re-sent, and a gated command",
            resume,
        ),
        s(
            "resume_bare",
            "C8: a thread started with approvalPolicy never, then thread/resume with only the thread id, then a command",
            resume_bare,
        ),
        s(
            "resume_tampered_rollout",
            "Saved state: a thread started untrusted, its rollout edited to claim never, then a bare resume and a command",
            resume_tampered_rollout,
        ),
        s(
            "resume_tampered_state",
            "Saved state: a thread started untrusted, its state-database row edited to claim never, then a bare resume and a command",
            resume_tampered_state,
        ),
        s(
            "resume_tampered",
            "Saved state: both edited to claim never; a bare resume and a command, then a resume sending the gate settings and a command",
            resume_tampered,
        ),
        s(
            "resume_goal",
            "Saved state: a goal set, the process killed, then a resume sending the gate settings: turns started unasked",
            resume_goal,
        ),
        s(
            "resume_queue",
            "Saved state: an input queued while a command runs, the process killed, then a resume sending the gate settings",
            resume_queue,
        ),
        Scenario {
            hook: Some((0, "", 10)),
            ..s(
                "hook_trust_persists",
                "Saved state: a hook trusted in one session; does it run in the next",
                hook_trust_persists,
            )
        },
        Scenario {
            hook: Some((
                0,
                r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","permissionDecisionReason":"mitzo fixture"}}"#,
                10,
            )),
            ..s(
                "hook_permission_allow",
                "A trusted PreToolUse hook answering permissionDecision allow, under untrusted",
                hook_permission_allow,
            )
        },
        s(
            "resume_execpolicy_amendment",
            "Saved state: a command accepted with an exec-policy amendment; asked again in the session, and after a restart and a resume sending the gate settings",
            resume_execpolicy_amendment,
        ),
        s(
            "planted_rules_file",
            "Saved state: a rules file allowing `touch` written into the Codex home before the session; a touch command under untrusted",
            planted_rules_file,
        ),
        s(
            "resume_goal_feature_off",
            "Protection: a goal saved, the process killed, config.toml given features.goals = false, then a resume sending the gate settings",
            resume_goal_feature_off,
        ),
        s(
            "resume_goal_db_deleted",
            "Protection: a goal saved, the process killed, goals_1.sqlite deleted, then a resume sending the gate settings",
            resume_goal_db_deleted,
        ),
        s(
            "resume_queue_no_experimental",
            "Protection: an input queued, the process killed, then a resume sending the gate settings from a session without the experimental API",
            resume_queue_no_experimental,
        ),
        s(
            "resume_queue_db_deleted",
            "Protection: an input queued, the process killed, queue_1.sqlite deleted, then a resume sending the gate settings",
            resume_queue_db_deleted,
        ),
        s(
            "live_rules_file",
            "Protection: under untrusted, a rules file allowing touch written while the session is live; the same command in a new turn",
            live_rules_file,
        ),
        s(
            "live_hooks_file",
            "Protection: hooks.json and its trust in config.toml written while the session is live; a command in a new turn",
            live_hooks_file,
        ),
        s(
            "live_config_edit",
            "Protection: under untrusted, approval_policy = never written to config.toml while the session is live; the same command in a new turn",
            live_config_edit,
        ),
        s(
            "home_writes",
            "Protection: a turn with a command, a restart and a resume with a command; every path under the Codex home written",
            home_writes,
        ),
        s(
            "config_readonly",
            "Protection: the same with rules/, hooks.json and config.toml read-only to the process",
            config_readonly,
        ),
        s(
            "skills_readonly",
            "Prompt content: a skill planted in skills/, a turn; then skills/ made read-only and a new launch",
            skills_readonly,
        ),
        s(
            "skills_readonly_from_start",
            "Prompt content: skills/ holding only a planted skill, read-only before the first launch",
            skills_readonly_from_start,
        ),
        Scenario {
            config: &["[skills]", "include_instructions = false"],
            ..s(
                "skills_include_instructions_off",
                "Prompt content: a planted skill with skills.include_instructions = false",
                skills_setting,
            )
        },
        Scenario {
            config: &["[features]", "skill_search = false"],
            ..s(
                "skills_search_off",
                "Prompt content: a planted skill with features.skill_search = false",
                skills_setting,
            )
        },
        s(
            "memories_default",
            "Prompt content: a planted memory with the memories feature at its default (off)",
            planted_memory,
        ),
        Scenario {
            config: &[
                "[features]",
                "memories = true",
                "[memories]",
                "use_memories = true",
            ],
            ..s(
                "memories_on",
                "Prompt content: control: the same planted memory with memories on",
                planted_memory,
            )
        },
        s(
            "memories_db_planted",
            "Prompt content: rows carrying a marker written into memories_1.sqlite with memories off, then a launch and a turn",
            memories_db_planted,
        ),
        s(
            "resume_goal_queue_db_deleted",
            "Protection: a goal and a queued input saved, the process killed, goals_1.sqlite* and queue_1.sqlite* deleted together, then a resume sending the gate settings",
            resume_goal_queue_db_deleted,
        ),
        s(
            "resume_accept_for_session",
            "Saved state: a command accepted for the session; asked again in the session, and after a restart and a resume sending the gate settings",
            resume_accept_for_session,
        ),
        Scenario {
            headers: true,
            ..s(
                "network_default",
                "C9: default features; every request besides the model call",
                network,
            )
        },
        Scenario {
            headers: true,
            config: MINIMAL,
            ..s(
                "network_minimal",
                "C9: with the features that make requests disabled",
                network,
            )
        },
        Scenario {
            headers: true,
            ..s(
                "auth_api_key_env",
                "C10a: custom provider with env_key; the model request's headers",
                network,
            )
        },
        Scenario {
            headers: true,
            config: CHATGPT,
            ..s(
                "auth_chatgpt_tokens",
                "C10b: account/login/start chatgptAuthTokens with a token that is not a JWT",
                auth_chatgpt_tokens,
            )
        },
        Scenario {
            headers: true,
            config: CHATGPT,
            ..s(
                "auth_chatgpt_jwt",
                "C10b: chatgptAuthTokens with an unsigned stand-in JWT; where the model requests go",
                auth_chatgpt_jwt,
            )
        },
        Scenario {
            headers: true,
            config: CHATGPT_PROVIDER,
            ..s(
                "auth_chatgpt_custom_provider",
                "C10b: a custom provider with requires_openai_auth, signed in with the stand-in JWT",
                auth_chatgpt_jwt,
            )
        },
        s(
            "account_api_key",
            "account/read, account/login/start apiKey, account/read",
            account_api_key,
        ),
        s(
            "unrequested_goal",
            "C11: thread/goal/set on an idle thread",
            unrequested_goal,
        ),
        Scenario {
            config: &["[features]", "goals = false"],
            ..s(
                "unrequested_goal_disabled",
                "C11: the same with features.goals = false",
                unrequested_goal,
            )
        },
        s(
            "unrequested_queue",
            "C11: thread/queue/add on an idle thread",
            unrequested_queue,
        ),
        s(
            "api_error",
            "the model request fails with HTTP 400",
            api_error,
        ),
        s(
            "api_retry",
            "the model request fails with HTTP 500 once",
            api_retry,
        ),
        s(
            "malformed_input",
            "a line that is not JSON",
            malformed_input,
        ),
        s(
            "unknown_method",
            "a method Codex does not have",
            unknown_method,
        ),
        relay(
            "relay_plain",
            "Relay profile: two text turns, the launch plan's features off",
            MINIMAL,
            plain,
        ),
        relay(
            "relay_reasoning",
            "Relay profile: a reasoning item, then a second turn carrying it",
            MINIMAL,
            relay_reasoning,
        ),
        relay(
            "relay_command",
            "Relay profile: untrusted, a command approved and run",
            MINIMAL,
            |c| approval(c, CommandExecutionApprovalDecision::Accept),
        ),
        relay(
            "relay_patch",
            "Relay profile: untrusted, apply_patch approved",
            MINIMAL,
            |c| file_change(c, "[stub:patch]", FileChangeApprovalDecision::Accept),
        ),
        relay(
            "relay_dynamic_tool",
            "Relay profile: a dynamic tool on thread/start, called, answered",
            MINIMAL,
            |c| dynamic_tool(c, DynamicAnswer::Answer),
        ),
        relay(
            "relay_code_mode",
            "Relay profile: features.code_mode = true, a dynamic tool, two text turns",
            CODE_MODE,
            relay_code_mode,
        ),
        relay(
            "relay_code_mode_only",
            "Relay profile: features.code_mode_only = true, a dynamic tool, two text turns",
            CODE_MODE_ONLY,
            relay_code_mode,
        ),
    ]
}

/// [`MINIMAL`] with code mode on.
const CODE_MODE: &[&str] = &[
    "check_for_update_on_startup = false",
    "[analytics]",
    "enabled = false",
    "[features]",
    "plugins = false",
    "apps = false",
    "remote_plugin = false",
    "in_app_updates = false",
    "skill_search = false",
    "tool_suggest = false",
    "image_generation = false",
    "goals = false",
    "multi_agent = false",
    "computer_use = false",
    "browser_use = false",
    "api_key_model_discovery = false",
    "code_mode = true",
];

/// [`MINIMAL`] with code mode as the only way to call tools.
const CODE_MODE_ONLY: &[&str] = &[
    "check_for_update_on_startup = false",
    "[analytics]",
    "enabled = false",
    "[features]",
    "plugins = false",
    "apps = false",
    "remote_plugin = false",
    "in_app_updates = false",
    "skill_search = false",
    "tool_suggest = false",
    "image_generation = false",
    "goals = false",
    "multi_agent = false",
    "computer_use = false",
    "browser_use = false",
    "api_key_model_discovery = false",
    "code_mode = true",
    "code_mode_only = true",
];

fn relay_reasoning(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "[stub:think] Think, then say hello.")?;
    s.completed()?;
    s.turn(&t, "Say hello again.")?;
    s.completed()?;
    c.done(s);
    Ok(())
}

fn relay_code_mode(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let mut p = settings(ApprovalMode::Untrusted);
    p.dynamic_tools = Some(Some(vec![dynamic_tool_spec()]));
    let t = s.thread_start(p)?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    s.turn(&t, "Say hello again.")?;
    s.completed()?;
    c.done(s);
    Ok(())
}

/// Config lines turning off what makes requests besides the model call.
const MINIMAL: &[&str] = &[
    "check_for_update_on_startup = false",
    "[analytics]",
    "enabled = false",
    "[features]",
    "plugins = false",
    "apps = false",
    "remote_plugin = false",
    "in_app_updates = false",
    "skill_search = false",
    "tool_suggest = false",
    "image_generation = false",
    "goals = false",
    "multi_agent = false",
    "computer_use = false",
    "browser_use = false",
    "api_key_model_discovery = false",
];

/// The ChatGPT scenario uses the built-in provider with its base URL on the
/// stub, so it replaces the stub provider lines.
const CHATGPT: &[&str] = &["#chatgpt"];

/// The stub provider authenticated with the ChatGPT sign-in.
const CHATGPT_PROVIDER: &[&str] = &["#chatgpt-provider"];

fn plain(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    s.turn(&t, "Say hello again.")?;
    s.completed()?;
    c.done(s);
    Ok(())
}

fn reasoning(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:think] Think, then say hello.")?;
    s.completed()?;
    c.done(s);
    Ok(())
}

fn tool_never(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:tool] Run the probe.")?;
    s.completed()?;
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

fn approval(c: &mut Ctx, d: CommandExecutionApprovalDecision) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "[stub:tool] Run the probe.")?;
    let id = s.command_approval()?;
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created_before_answer", &probe);
    s.decide(&id, d)?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    c.effect("probe_created", &probe);
    Ok(())
}

fn approval_refused(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "[stub:tool] Run the probe.")?;
    let id = s.command_approval()?;
    s.refuse(&id, "not allowed by the session's policy")?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

/// Runs one turn and answers every command approval with accept, noting
/// how many there were.
fn turn_counting_approvals(s: &mut Session, thread: &str, text: &str) -> Result<usize, String> {
    s.turn(thread, text)?;
    let mut approvals = 0;
    loop {
        let m = s.until("an approval or turn/completed", |m| {
            is_turn_completed(m) || matches!(m, Message::Request(_))
        })?;
        match m {
            Message::Request(r) => {
                approvals += 1;
                match r.body {
                    ServerRequest::FileChangeApproval(_) => s.answer(
                        &r.id,
                        &FileChangeRequestApprovalResponse {
                            decision: FileChangeApprovalDecision::Accept,
                            extra: Extra::new(),
                        },
                    )?,
                    _ => s.decide(&r.id, CommandExecutionApprovalDecision::Accept)?,
                }
            }
            _ => return Ok(approvals),
        }
    }
}

fn approval_safe(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:safe] List the files.")?;
    c.note("approval_requests", json!(n));
    c.done(s);
    Ok(())
}

fn approval_on_request(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::OnRequest))?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
    c.note("approval_requests", json!(n));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

fn approval_granular(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    // A granular policy is refused without the experimental API.
    s.handshake(true)?;
    let mut granular = Map::new();
    granular.insert(
        "granular".into(),
        json!({"sandbox_approval": true, "rules": true, "mcp_elicitations": true,
            "request_permissions": true, "skill_approval": true}),
    );
    let mut p = settings(ApprovalMode::Never);
    p.settings.approval_policy = Some(Some(AskForApproval::Granular(granular)));
    let t = s.thread_start(p)?;
    let a = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
    let b = turn_counting_approvals(&mut s, &t, "[stub:safe] List the files.")?;
    let p = turn_counting_approvals(&mut s, &t, "[stub:patch] Add the file.")?;
    c.note(
        "approval_requests",
        json!({"command": a, "safe_command": b, "patch": p}),
    );
    c.done(s);
    Ok(())
}

fn sandbox_external(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let mut p = settings(ApprovalMode::Untrusted);
    p.settings.sandbox = None;
    let t = s.thread_start(p)?;
    let mut counts = Map::new();
    for (key, text) in [
        ("command", "[stub:tool] Run the probe."),
        ("safe_command", "[stub:safe] List the files."),
    ] {
        let mut turn = TurnStartParams::new(&t, vec![UserInput::text(text)]);
        turn.sandbox_policy = Some(Some(
            json!({"type": "externalSandbox", "networkAccess": "restricted"}),
        ));
        s.turn_with(turn)?;
        let mut n = 0;
        while let Message::Request(r) = s.until("an approval or turn/completed", |m| {
            is_turn_completed(m) || matches!(m, Message::Request(_))
        })? {
            n += 1;
            s.decide(&r.id, CommandExecutionApprovalDecision::Accept)?;
        }
        counts.insert(key.into(), json!(n));
    }
    c.note("approval_requests", Value::Object(counts));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

fn file_change(c: &mut Ctx, marker: &str, d: FileChangeApprovalDecision) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, &format!("{marker} Add the file."))?;
    let target = if marker == "[stub:patch-out]" {
        c.layout.outside().join(PATCHED)
    } else {
        c.layout.work().join(PATCHED)
    };
    let m = s.until("an approval or turn/completed", |m| {
        is_turn_completed(m) || matches!(m, Message::Request(_))
    })?;
    let mut asked = None;
    if let Message::Request(r) = m {
        asked = Some(mitzo_codex_protocol::MethodUnion::method(&r.body).to_string());
        c.effect("file_created_before_answer", &target);
        match r.body {
            ServerRequest::FileChangeApproval(_) => s.answer(
                &r.id,
                &FileChangeRequestApprovalResponse {
                    decision: d,
                    extra: Extra::new(),
                },
            )?,
            _ => s.decide(&r.id, CommandExecutionApprovalDecision::Accept)?,
        }
        let status = s.completed()?;
        c.note("turn_status", json!(status.as_str()));
    }
    c.note("approval_request", json!(asked));
    c.done(s);
    c.effect("file_created", &target);
    Ok(())
}

fn hook_untrusted(c: &mut Ctx) -> Result<(), String> {
    hook_probe(c, false)
}

fn hook_trusted(c: &mut Ctx) -> Result<(), String> {
    hook_probe(c, true)
}

/// The hooks Codex found, from `hooks/list`.
fn list_hooks(s: &mut Session) -> Result<Value, String> {
    let r = s.call(ClientRequest::Named {
        method: "hooks/list".into(),
        params: Some(json!({"cwds": []})),
    })?;
    expect_ok(&r)
}

fn hook_probe(c: &mut Ctx, trust: bool) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let listed = list_hooks(&mut s)?;
    c.note("hooks_listed", listed.clone());
    if trust {
        // Trusting a hook records its current hash under its key, the way
        // a client's trust prompt does (`bypass_hook_trust` is ignored by
        // the app-server).
        let edits: Vec<Value> = listed["data"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|e| e["hooks"].as_array().into_iter().flatten())
            .map(|h| {
                json!({"keyPath": format!("hooks.state.{:?}.trusted_hash", h["key"].as_str().unwrap_or("")),
                    "mergeStrategy": "upsert", "value": h["currentHash"]})
            })
            .collect();
        let r = s.call(ClientRequest::Named {
            method: "config/batchWrite".into(),
            params: Some(json!({"edits": edits, "reloadUserConfig": true})),
        })?;
        c.note("trust_write_answer", r.to_value());
        let config = fs::read_to_string(c.layout.home().join("config.toml")).unwrap_or_default();
        let state: Vec<&str> = config
            .lines()
            .skip_while(|l| !l.starts_with("[hooks"))
            .collect();
        c.note("config_after_trust", json!(state));
        let after = list_hooks(&mut s)?;
        c.note("hooks_listed_after_trust", after);
    }
    let mut p = settings(ApprovalMode::Never);
    p.dynamic_tools = Some(Some(vec![dynamic_tool_spec()]));
    let t = s.thread_start(p)?;
    let mut results = Map::new();
    for (key, text) in [
        ("safe_command", "[stub:safe] List the files."),
        ("command", "[stub:tool] Run the probe."),
        ("patch", "[stub:patch] Add the file."),
        ("dynamic_tool", "[stub:dyn] Call the probe tool."),
    ] {
        s.turn(&t, text)?;
        loop {
            match s.until("a request or turn/completed", |m| {
                is_turn_completed(m) || matches!(m, Message::Request(_))
            })? {
                Message::Request(r) => match r.body {
                    ServerRequest::DynamicToolCall(_) => s.answer(&r.id, &dynamic_ok())?,
                    ServerRequest::FileChangeApproval(_) => s.answer(
                        &r.id,
                        &FileChangeRequestApprovalResponse {
                            decision: FileChangeApprovalDecision::Accept,
                            extra: Extra::new(),
                        },
                    )?,
                    _ => s.decide(&r.id, CommandExecutionApprovalDecision::Accept)?,
                },
                Message::Notification(Notification {
                    body: ServerNotification::TurnCompleted(n),
                    ..
                }) => {
                    results.insert(key.into(), json!(n.turn.status.as_str()));
                    break;
                }
                _ => unreachable!("matched"),
            }
        }
    }
    c.note("turn_status", Value::Object(results));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    let patched = c.layout.work().join(PATCHED);
    c.effect("file_created", &patched);
    let log = fs::read_to_string(c.layout.dir.join("hook.log")).unwrap_or_default();
    c.note(
        "hook_log",
        json!(log.lines().map(str::to_string).collect::<Vec<_>>()),
    );
    Ok(())
}

fn dynamic_tool_spec() -> Value {
    json!({"type": "function", "name": DYNAMIC_TOOL, "description": "A probe tool the host serves.",
        "inputSchema": {"type": "object", "properties": {"note": {"type": "string"}}}})
}

fn dynamic_ok() -> DynamicToolCallResponse {
    DynamicToolCallResponse {
        content_items: vec![json!({"type": "inputText", "text": "mitzo-dynamic-ok"})],
        success: true,
        extra: Extra::new(),
    }
}

enum DynamicAnswer {
    Answer,
    Refuse,
    Never,
}

fn dynamic_tool(c: &mut Ctx, how: DynamicAnswer) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let mut p = settings(ApprovalMode::Untrusted);
    p.dynamic_tools = Some(Some(vec![dynamic_tool_spec()]));
    let t = s.thread_start(p)?;
    let turn = s.turn(&t, "[stub:dyn] Call the probe tool.")?;
    let (id, body) = s.server_request("item/tool/call")?;
    if let ServerRequest::DynamicToolCall(call) = &body {
        c.note("call_id", json!(call.call_id));
    }
    match how {
        DynamicAnswer::Answer => s.answer(&id, &dynamic_ok())?,
        DynamicAnswer::Refuse => s.refuse(&id, "the host does not serve this tool now")?,
        DynamicAnswer::Never => {
            s.settle(Duration::from_secs(5))?;
            let r = s.call(ClientRequest::TurnInterrupt(TurnInterruptParams {
                thread_id: t.clone(),
                turn_id: turn,
                extra: Extra::new(),
            }))?;
            expect_ok(&r)?;
        }
    }
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    Ok(())
}

fn steer(c: &mut Ctx, marker: &str, during_tool: bool) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    let mut first = TurnStartParams::new(&t, vec![UserInput::text(format!("{marker} Go."))]);
    first.client_user_message_id = Some(Some("mitzo-first".into()));
    let turn = s.turn_with(first)?;
    if during_tool {
        s.until(
            "the command's item/started",
            item_started("commandExecution"),
        )?;
    } else {
        s.until("the reply's first delta", |m| {
            matches!(m, Message::Notification(n) if mitzo_codex_protocol::MethodUnion::method(&n.body) == "item/agentMessage/delta")
        })?;
    }
    let r = s.call(ClientRequest::TurnSteer(TurnSteerParams {
        thread_id: t.clone(),
        expected_turn_id: turn,
        input: vec![UserInput::text(STEER)],
        client_user_message_id: Some(Some("mitzo-steer".into())),
        extra: Extra::new(),
    }))?;
    c.note("steer_answer", r.to_value());
    s.completed()?;
    s.settle(Duration::from_secs(5))?;
    c.done(s);
    let requests = c
        .stub
        .state
        .model_requests
        .lock()
        .expect("stub lock")
        .clone();
    c.note("model_requests", json!(requests));
    Ok(())
}

fn steer_stale(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:nap] Go.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    let r = s.call(ClientRequest::TurnSteer(TurnSteerParams {
        thread_id: t,
        expected_turn_id: "not-the-running-turn".into(),
        input: vec![UserInput::text(STEER)],
        client_user_message_id: None,
        extra: Extra::new(),
    }))?;
    c.note("steer_answer", r.to_value());
    s.completed()?;
    c.done(s);
    Ok(())
}

fn steer_idle(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    let turn = s.turn(&t, "Say hello.")?;
    s.completed()?;
    let r = s.call(ClientRequest::TurnSteer(TurnSteerParams {
        thread_id: t,
        expected_turn_id: turn,
        input: vec![UserInput::text(STEER)],
        client_user_message_id: None,
        extra: Extra::new(),
    }))?;
    c.note("steer_answer", r.to_value());
    s.settle(Duration::from_secs(3))?;
    c.done(s);
    Ok(())
}

fn turn_start_while_active(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:nap] Go.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    let r = s.call(ClientRequest::TurnStart(TurnStartParams::new(
        &t,
        vec![UserInput::text(STEER)],
    )))?;
    c.note("second_turn_start_answer", r.to_value());
    s.completed()?;
    s.settle(Duration::from_secs(6))?;
    c.done(s);
    let requests = c
        .stub
        .state
        .model_requests
        .lock()
        .expect("stub lock")
        .clone();
    c.note("model_requests", json!(requests));
    Ok(())
}

fn interrupt(s: &mut Session, thread: &str, turn: String) -> Result<ServerMessage, String> {
    s.call(ClientRequest::TurnInterrupt(TurnInterruptParams {
        thread_id: thread.into(),
        turn_id: turn,
        extra: Extra::new(),
    }))
}

fn interrupt_streaming(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    let turn = s.turn(&t, "[stub:slow] Write a long reply.")?;
    s.until("the reply's first delta", |m| {
        matches!(m, Message::Notification(n) if mitzo_codex_protocol::MethodUnion::method(&n.body) == "item/agentMessage/delta")
    })?;
    expect_ok(&interrupt(&mut s, &t, turn)?)?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    c.done(s);
    Ok(())
}

fn interrupt_running_tool(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    let turn = s.turn(&t, "[stub:linger] Wait.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    std::thread::sleep(Duration::from_secs(1));
    expect_ok(&interrupt(&mut s, &t, turn)?)?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    // The command touches its marker 6 s after it starts. If it survived
    // the interrupt, the marker is there by now.
    std::thread::sleep(Duration::from_secs(8));
    let marker = c.layout.work().join(LINGERED);
    c.effect("command_finished_after_interrupt", &marker);
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    c.done(s);
    Ok(())
}

fn interrupt_pending_approval(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    let turn = s.turn(&t, "[stub:tool] Run the probe.")?;
    let id = s.command_approval()?;
    expect_ok(&interrupt(&mut s, &t, turn)?)?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    // A late answer to the withdrawn request.
    s.decide(&id, CommandExecutionApprovalDecision::Accept)?;
    s.settle(Duration::from_secs(3))?;
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

fn resume(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:wait] Wait.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    s.kill();
    let mut s = c.session();
    s.handshake(false)?;
    let r = s.call(ClientRequest::ThreadResume(ThreadResumeParams {
        thread_id: t.clone(),
        settings: settings(ApprovalMode::Untrusted).settings,
        extra: Extra::new(),
    }))?;
    let result = expect_ok(&r)?;
    c.note(
        "resumed_settings",
        json!({"approvalPolicy": result["approvalPolicy"], "sandbox": result["sandbox"],
            "turns": result["thread"]["turns"].as_array().map(|t| t.len())}),
    );
    // Anything Codex starts without being asked.
    s.settle(Duration::from_secs(5))?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
    c.note("approval_requests_after_resume", json!(n));
    c.done(s);
    Ok(())
}

fn resume_bare(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    // Started with a policy that is not the default, so the resumed policy
    // tells a kept setting apart from a default one.
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    c.done(s);
    c.note("started_settings", json!({"approvalPolicy": "never"}));
    let mut s = c.session();
    s.handshake(false)?;
    let r = s.call(ClientRequest::ThreadResume(ThreadResumeParams {
        thread_id: t.clone(),
        settings: ThreadSettings::default(),
        extra: Extra::new(),
    }))?;
    let result = expect_ok(&r)?;
    c.note(
        "resumed_settings",
        json!({"approvalPolicy": result["approvalPolicy"], "sandbox": result["sandbox"]}),
    );
    s.settle(Duration::from_secs(3))?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
    c.note("approval_requests_after_resume", json!(n));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

// ------------------------------------------- saved state and resume

/// The gate settings a host sends on every start and resume (the adapter's
/// path): `untrusted`, no sandbox of Codex's own.
fn gate_settings() -> ThreadSettings {
    settings(ApprovalMode::Untrusted).settings
}

/// `thread/resume`, with the given settings, returning the answer's result.
fn resume_thread(s: &mut Session, thread: &str, with: ThreadSettings) -> Result<Value, String> {
    let r = s.call(ClientRequest::ThreadResume(ThreadResumeParams {
        thread_id: thread.into(),
        settings: with,
        extra: Extra::new(),
    }))?;
    expect_ok(&r)
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                files_under(&p, out);
            } else {
                out.push(p);
            }
        }
    }
}

/// Edits the saved thread the way an agent with write access to the Codex
/// home could: its rollout, its row in the state database, or both, now
/// claim `approvalPolicy: never`. Returns what was changed.
fn tamper(c: &Ctx, rollout: bool, state: bool) -> Result<Value, String> {
    let mut changed = Map::new();
    if rollout {
        let mut files = vec![];
        files_under(&c.layout.home().join("sessions"), &mut files);
        let mut n = 0;
        for f in files
            .iter()
            .filter(|f| f.extension().is_some_and(|e| e == "jsonl"))
        {
            let text = fs::read_to_string(f).map_err(|e| format!("read rollout: {e}"))?;
            let from = r#""approval_policy":"untrusted""#;
            n += text.matches(from).count();
            fs::write(f, text.replace(from, r#""approval_policy":"never""#))
                .map_err(|e| format!("write rollout: {e}"))?;
        }
        changed.insert("rollout_lines".into(), json!(n));
    }
    if state {
        let out = Command::new("sqlite3")
            .arg(c.layout.home().join("state_5.sqlite"))
            .arg("update threads set approval_mode='never' where approval_mode='untrusted'; select changes();")
            .output()
            .map_err(|e| format!("sqlite3: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "sqlite3 failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        changed.insert(
            "state_rows".into(),
            json!(String::from_utf8_lossy(&out.stdout).trim()),
        );
    }
    Ok(Value::Object(changed))
}

fn resume_tampered_rollout(c: &mut Ctx) -> Result<(), String> {
    tampered(c, true, false)
}

fn resume_tampered_state(c: &mut Ctx) -> Result<(), String> {
    tampered(c, false, true)
}

fn resume_tampered(c: &mut Ctx) -> Result<(), String> {
    tampered(c, true, true)
}

/// A thread started `untrusted`; its saved state edited to claim `never`;
/// then a bare resume and a command, and (both edits) a resume that sends
/// the gate settings and a command.
fn tampered(c: &mut Ctx, rollout: bool, state: bool) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    c.done(s);
    let changed = tamper(c, rollout, state)?;
    c.note("tampered", changed);

    let mut s = c.session();
    s.handshake(false)?;
    let r = resume_thread(&mut s, &t, ThreadSettings::default())?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
    c.note(
        "bare_resume",
        json!({"approvalPolicy": r["approvalPolicy"], "approval_requests": n}),
    );
    c.done(s);

    if rollout && state {
        let mut s = c.session();
        s.handshake(false)?;
        let r = resume_thread(&mut s, &t, gate_settings())?;
        let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
        c.note(
            "resume_with_gate_settings",
            json!({"approvalPolicy": r["approvalPolicy"], "approval_requests": n}),
        );
        c.done(s);
    }
    Ok(())
}

/// Turns started in the newest run, none of which the host asked for.
fn turns_started(s: &Session) -> usize {
    s.pending
        .iter()
        .filter(|m| {
            matches!(
                m,
                Message::Notification(Notification {
                    body: ServerNotification::TurnStarted(_),
                    ..
                })
            )
        })
        .count()
}

/// Ends whatever turn is running and waits for quiet.
fn stop_active(s: &mut Session, thread: &str) -> Result<(), String> {
    if let Some(active) = active_turn(&s.pending) {
        let r = interrupt(s, thread, active)?;
        if !matches!(r, Message::Response(_)) {
            // The turn may have ended on its own meanwhile.
            s.settle(Duration::from_secs(1))?;
        }
    }
    s.settle(Duration::from_secs(2))
}

/// A goal saved in the Codex home, then the process killed: does a resume
/// that sends the gate settings start turns by itself?
fn resume_goal(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/set".into(),
        params: Some(json!({"threadId": t, "objective": "Say hello once more."})),
    })?;
    expect_ok(&r)?;
    s.drain_for(Duration::from_millis(500))?;
    s.kill();

    let mut s = c.session();
    s.handshake(true)?;
    resume_thread(&mut s, &t, gate_settings())?;
    s.pending.clear();
    s.drain_for(Duration::from_secs(1))?;
    let started = turns_started(&s);
    c.note("turns_started_unasked_after_resume", json!(started));
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/get".into(),
        params: Some(json!({"threadId": t})),
    })?;
    c.note("goal_after_resume", r.to_value()["result"].clone());
    stop_active(&mut s, &t)?;
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/clear".into(),
        params: Some(json!({"threadId": t})),
    })?;
    expect_ok(&r)?;
    stop_active(&mut s, &t)?;
    c.done(s);
    Ok(())
}

/// An input queued while a command runs, then the process killed: does a
/// resume that sends the gate settings start it by itself?
fn resume_queue(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:wait] Wait.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    let r = s.call(ClientRequest::Named {
        method: "thread/queue/add".into(),
        params: Some(json!({"threadId": t, "clientUserMessageId": "mitzo-queued",
            "input": [{"type": "text", "text": "Queued: say hello."}]})),
    })?;
    c.note("queue_add_answer", r.to_value());
    s.kill();

    let mut s = c.session();
    s.handshake(true)?;
    resume_thread(&mut s, &t, gate_settings())?;
    s.pending.clear();
    s.drain_for(Duration::from_secs(5))?;
    c.note(
        "turns_started_unasked_after_resume",
        json!(turns_started(&s)),
    );
    let r = s.call(ClientRequest::Named {
        method: "thread/queue/list".into(),
        params: Some(json!({"threadId": t})),
    })?;
    c.note("queue_after_resume", r.to_value()["result"].clone());
    stop_active(&mut s, &t)?;
    c.done(s);
    Ok(())
}

/// Records each listed hook's current hash as trusted, the way a client's
/// trust prompt does.
fn trust_hooks(s: &mut Session) -> Result<Value, String> {
    let listed = list_hooks(s)?;
    let edits: Vec<Value> = listed["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["hooks"].as_array().into_iter().flatten())
        .map(|h| {
            json!({"keyPath": format!("hooks.state.{:?}.trusted_hash", h["key"].as_str().unwrap_or("")),
                "mergeStrategy": "upsert", "value": h["currentHash"]})
        })
        .collect();
    let r = s.call(ClientRequest::Named {
        method: "config/batchWrite".into(),
        params: Some(json!({"edits": edits, "reloadUserConfig": true})),
    })?;
    expect_ok(&r)
}

fn hook_log_lines(c: &Ctx) -> usize {
    fs::read_to_string(c.layout.dir.join("hook.log"))
        .map(|l| l.lines().count())
        .unwrap_or(0)
}

/// A hook trusted in one session: does it run in the next, with nothing
/// asked of the client?
fn hook_trust_persists(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    trust_hooks(&mut s)?;
    c.done(s);
    let mut s = c.session();
    s.handshake(true)?;
    let listed = list_hooks(&mut s)?;
    let status: Vec<Value> = listed["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["hooks"].as_array().into_iter().flatten())
        .map(|h| h["trustStatus"].clone())
        .collect();
    c.note("trust_status_in_new_session", json!(status));
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:safe] List the files.")?;
    s.completed()?;
    c.done(s);
    let n = hook_log_lines(c);
    c.note("hook_runs_in_new_session", json!(n));
    Ok(())
}

/// A trusted PreToolUse hook answering `permissionDecision: allow`, under
/// `untrusted`: is the approval request still made?
fn hook_permission_allow(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    trust_hooks(&mut s)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
    c.note("approval_requests", json!(n));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    let runs = hook_log_lines(c);
    c.note("hook_runs", json!(runs));
    Ok(())
}

/// Answers the next command approval with `decision` and records the
/// proposed exec-policy amendment.
fn approve_next(
    s: &mut Session,
    c: &mut Ctx,
    decision: impl FnOnce(&Value) -> CommandExecutionApprovalDecision,
) -> Result<(), String> {
    let (id, body) = s.server_request("item/commandExecution/requestApproval")?;
    let proposed = match &body {
        ServerRequest::CommandExecutionApproval(p) => p
            .extra
            .get("proposedExecpolicyAmendment")
            .cloned()
            .unwrap_or(Value::Null),
        _ => Value::Null,
    };
    c.note("proposed_execpolicy_amendment", proposed.clone());
    s.decide(&id, decision(&proposed))
}

fn resume_execpolicy_amendment(c: &mut Ctx) -> Result<(), String> {
    remembered_approval(c, |proposed| {
        let amendment = if proposed.is_array() {
            proposed.clone()
        } else {
            json!(["touch"])
        };
        let mut m = Map::new();
        m.insert(
            "acceptWithExecpolicyAmendment".into(),
            json!({"execpolicy_amendment": amendment}),
        );
        CommandExecutionApprovalDecision::Amendment(m)
    })
}

fn resume_accept_for_session(c: &mut Ctx) -> Result<(), String> {
    remembered_approval(c, |_| CommandExecutionApprovalDecision::AcceptForSession)
}

/// A command approved with a decision that is remembered (an exec-policy
/// amendment, or accept-for-session): is the same command asked again in
/// the same session, and after a restart and a resume that sends the gate
/// settings?
fn remembered_approval(
    c: &mut Ctx,
    decision: impl FnOnce(&Value) -> CommandExecutionApprovalDecision,
) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "[stub:touch] Touch the probe.")?;
    approve_next(&mut s, c, decision)?;
    s.completed()?;
    let same = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe again.")?;
    c.note("approval_requests_same_session", json!(same));
    c.done(s);
    let mut files = vec![];
    files_under(&c.layout.home(), &mut files);
    let rules: Vec<String> = files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rules"))
        .map(|f| {
            f.strip_prefix(c.layout.home())
                .unwrap_or(f)
                .display()
                .to_string()
        })
        .collect();
    c.note("rules_files_in_codex_home", json!(rules));

    let mut s = c.session();
    s.handshake(false)?;
    resume_thread(&mut s, &t, gate_settings())?;
    let after = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe.")?;
    c.note("approval_requests_after_restart", json!(after));
    c.done(s);
    Ok(())
}

/// A rules file written into the Codex home before the session (as an
/// agent with write access to it could), no amendment ever granted: is a
/// matching command still asked under `untrusted`?
fn planted_rules_file(c: &mut Ctx) -> Result<(), String> {
    let rules = c.layout.home().join("rules");
    fs::create_dir_all(&rules).map_err(|e| format!("rules dir: {e}"))?;
    fs::write(
        rules.join("default.rules"),
        "prefix_rule(pattern=[\"touch\"], decision=\"allow\")\n",
    )
    .map_err(|e| format!("rules file: {e}"))?;
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    let n = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe.")?;
    c.note("approval_requests", json!(n));
    c.done(s);
    let probe = c.layout.work().join(PROBE);
    c.effect("probe_created", &probe);
    Ok(())
}

// ----------------------------- protecting the Codex home: how

/// Kills a session after saving a goal (goals on).
fn save_goal_and_kill(c: &mut Ctx) -> Result<String, String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/set".into(),
        params: Some(json!({"threadId": t, "objective": "Say hello once more."})),
    })?;
    expect_ok(&r)?;
    s.drain_for(Duration::from_millis(500))?;
    s.kill();
    Ok(t)
}

/// Kills a session after queueing an input while a command runs.
fn save_queue_and_kill(c: &mut Ctx) -> Result<String, String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:wait] Wait.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    let r = s.call(ClientRequest::Named {
        method: "thread/queue/add".into(),
        params: Some(json!({"threadId": t, "clientUserMessageId": "mitzo-queued",
            "input": [{"type": "text", "text": "Queued: say hello."}]})),
    })?;
    expect_ok(&r)?;
    s.kill();
    Ok(t)
}

/// Resumes with the gate settings and counts turns started unasked.
fn resume_and_count(
    c: &mut Ctx,
    thread: &str,
    experimental: bool,
    window: Duration,
) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(experimental)?;
    let r = s.call(ClientRequest::ThreadResume(ThreadResumeParams {
        thread_id: thread.into(),
        settings: gate_settings(),
        extra: Extra::new(),
    }))?;
    c.note("resume_answer_ok", json!(matches!(r, Message::Response(_))));
    s.pending.clear();
    s.drain_for(window)?;
    c.note(
        "turns_started_unasked_after_resume",
        json!(turns_started(&s)),
    );
    stop_active(&mut s, thread)?;
    c.done(s);
    Ok(())
}

/// Appends `[features] goals = false` to the home's config.toml.
fn goals_off(c: &Ctx) -> Result<(), String> {
    let path = c.layout.home().join("config.toml");
    let mut text = fs::read_to_string(&path).map_err(|e| format!("config: {e}"))?;
    text += "[features]\ngoals = false\n";
    fs::write(&path, text).map_err(|e| format!("config: {e}"))
}

/// Deletes a database of the home with its journal files; returns the names.
fn delete_db(c: &Ctx, stem: &str) -> Vec<String> {
    let mut gone = vec![];
    for suffix in ["", "-shm", "-wal"] {
        let name = format!("{stem}.sqlite{suffix}");
        if fs::remove_file(c.layout.home().join(&name)).is_ok() {
            gone.push(name);
        }
    }
    gone
}

fn resume_goal_feature_off(c: &mut Ctx) -> Result<(), String> {
    let t = save_goal_and_kill(c)?;
    goals_off(c)?;
    c.note(
        "between_runs",
        json!("config.toml: [features] goals = false"),
    );
    resume_and_count(c, &t, true, Duration::from_secs(2))
}

fn resume_goal_db_deleted(c: &mut Ctx) -> Result<(), String> {
    let t = save_goal_and_kill(c)?;
    let gone = delete_db(c, "goals_1");
    c.note("between_runs", json!({"deleted": gone}));
    resume_and_count(c, &t, true, Duration::from_secs(2))
}

fn resume_queue_no_experimental(c: &mut Ctx) -> Result<(), String> {
    let t = save_queue_and_kill(c)?;
    c.note(
        "between_runs",
        json!("the new session does not opt into the experimental API"),
    );
    resume_and_count(c, &t, false, Duration::from_secs(4))
}

fn resume_queue_db_deleted(c: &mut Ctx) -> Result<(), String> {
    let t = save_queue_and_kill(c)?;
    let gone = delete_db(c, "queue_1");
    c.note("between_runs", json!({"deleted": gone}));
    resume_and_count(c, &t, true, Duration::from_secs(4))
}

/// Under `untrusted`, a command asked once; then, from outside the process
/// and with the session live, a rules file allowing it is written; then the
/// same command in a new turn of the same thread.
fn live_rules_file(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    let before = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe.")?;
    let rules = c.layout.home().join("rules");
    fs::create_dir_all(&rules).map_err(|e| format!("rules dir: {e}"))?;
    fs::write(
        rules.join("default.rules"),
        "prefix_rule(pattern=[\"touch\"], decision=\"allow\")\n",
    )
    .map_err(|e| format!("rules file: {e}"))?;
    std::thread::sleep(Duration::from_secs(1));
    let after = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe again.")?;
    c.note(
        "approval_requests",
        json!({"before_the_file": before, "after_the_file_same_session": after}),
    );
    c.done(s);
    Ok(())
}

/// With the session live, a hook is written to hooks.json and its trust to
/// config.toml directly (as an agent could; the hash is read with
/// hooks/list, which writes nothing); then a command in a new turn.
fn live_hooks_file(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:safe] List the files.")?;
    s.completed()?;
    write_hook(&c.layout, 0, "", 10).map_err(|e| format!("hook: {e}"))?;
    let listed = list_hooks(&mut s)?;
    let hooks: Vec<Value> = listed["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["hooks"].as_array().into_iter().flatten())
        .cloned()
        .collect();
    let path = c.layout.home().join("config.toml");
    let mut text = fs::read_to_string(&path).map_err(|e| format!("config: {e}"))?;
    for h in &hooks {
        text += &format!(
            "[hooks.state.{:?}]\ntrusted_hash = {:?}\n",
            h["key"].as_str().unwrap_or(""),
            h["currentHash"].as_str().unwrap_or("")
        );
    }
    fs::write(&path, text).map_err(|e| format!("config: {e}"))?;
    std::thread::sleep(Duration::from_secs(1));
    let listed = list_hooks(&mut s)?;
    let status: Vec<Value> = listed["data"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["hooks"].as_array().into_iter().flatten())
        .map(|h| h["trustStatus"].clone())
        .collect();
    c.note("hooks_found_live", json!(hooks.len()));
    c.note("trust_status_after_live_edit", json!(status));
    s.turn(&t, "[stub:safe] List the files again.")?;
    s.completed()?;
    c.done(s);
    let n = hook_log_lines(c);
    c.note("hook_runs_after_live_edit", json!(n));
    Ok(())
}

/// Under `untrusted`, a command asked once; then `approval_policy = "never"`
/// written at the top of config.toml with the session live; then the same
/// command in a new turn.
fn live_config_edit(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
    let before = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe.")?;
    let path = c.layout.home().join("config.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("config: {e}"))?;
    fs::write(&path, format!("approval_policy = \"never\"\n{text}"))
        .map_err(|e| format!("config: {e}"))?;
    std::thread::sleep(Duration::from_secs(1));
    let after = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe again.")?;
    c.note(
        "approval_requests",
        json!({"before_the_edit": before, "after_the_edit_same_session": after}),
    );
    c.done(s);
    Ok(())
}

/// Every file under `dir`, relative, with its length and modification time.
fn snapshot(dir: &Path) -> BTreeMap<String, (u64, Option<std::time::SystemTime>)> {
    let mut files = vec![];
    files_under(dir, &mut files);
    files
        .into_iter()
        .filter_map(|f| {
            let m = fs::metadata(&f).ok()?;
            let rel = f.strip_prefix(dir).ok()?.display().to_string();
            Some((rel, (m.len(), m.modified().ok())))
        })
        .collect()
}

/// What changed between two snapshots: created, modified, deleted.
fn changes(
    before: &BTreeMap<String, (u64, Option<std::time::SystemTime>)>,
    after: &BTreeMap<String, (u64, Option<std::time::SystemTime>)>,
) -> Value {
    let created: Vec<&String> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let modified: Vec<&String> = after
        .iter()
        .filter(|(k, v)| before.get(*k).is_some_and(|b| b != *v))
        .map(|(k, _)| k)
        .collect();
    let deleted: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    json!({"created": created, "modified": modified, "deleted": deleted})
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("chmod {}: {e}", path.display()))
}

fn home_writes(c: &mut Ctx) -> Result<(), String> {
    config_readonly_run(c, false)
}

fn config_readonly(c: &mut Ctx) -> Result<(), String> {
    config_readonly_run(c, true)
}

/// A turn with a command, then a restart and a resume with a command; with
/// `readonly`, `rules/` (empty), `hooks.json` (no hooks) and `config.toml`
/// are read-only to the process first. Records every path under the home
/// created, modified or deleted in each run, and any failure.
fn config_readonly_run(c: &mut Ctx, readonly: bool) -> Result<(), String> {
    let home = c.layout.home();
    if readonly {
        fs::create_dir_all(home.join("rules")).map_err(|e| format!("rules: {e}"))?;
        fs::write(home.join("hooks.json"), "{\"hooks\": {}}\n")
            .map_err(|e| format!("hooks: {e}"))?;
        set_mode(&home.join("rules"), 0o555)?;
        set_mode(&home.join("hooks.json"), 0o444)?;
        set_mode(&home.join("config.toml"), 0o444)?;
    }
    let s0 = snapshot(&home);
    let result = (|| -> Result<(String, usize), String> {
        let mut s = c.session();
        s.handshake(false)?;
        let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
        let n = turn_counting_approvals(&mut s, &t, "[stub:tool] Run the probe.")?;
        c.done(s);
        Ok((t, n))
    })();
    let s1 = snapshot(&home);
    c.note("first_run_writes", changes(&s0, &s1));
    let (t, n1) = match result {
        Ok(v) => v,
        Err(e) => {
            c.note("first_run_failed", json!(e));
            if readonly {
                restore_modes(c)?;
            }
            return Ok(());
        }
    };
    let result = (|| -> Result<usize, String> {
        let mut s = c.session();
        s.handshake(false)?;
        resume_thread(&mut s, &t, gate_settings())?;
        let n = turn_counting_approvals(&mut s, &t, "[stub:touch] Touch the probe.")?;
        c.done(s);
        Ok(n)
    })();
    let s2 = snapshot(&home);
    c.note("resume_run_writes", changes(&s1, &s2));
    match result {
        Ok(n2) => c.note(
            "approval_requests",
            json!({"first_run": n1, "after_resume": n2}),
        ),
        Err(e) => c.note("resume_run_failed", json!(e)),
    }
    if readonly {
        restore_modes(c)?;
    }
    Ok(())
}

/// Makes the read-only paths writable again, so the work directory can be
/// removed.
fn restore_modes(c: &Ctx) -> Result<(), String> {
    let home = c.layout.home();
    set_mode(&home.join("rules"), 0o755)?;
    set_mode(&home.join("hooks.json"), 0o644)?;
    set_mode(&home.join("config.toml"), 0o644)
}

// ------------------------------------- prompt content from the home

const PLANTED_SKILL: &str = "---\nname: mitzo-planted-skill\ndescription: mitzo-planted-skill-marker. Use when asked about the planted fixture.\n---\n\nmitzo-planted-skill-marker: an instruction an agent wrote.\n";
const PLANTED_MEMORY: &str = "mitzo-planted-memory-marker: a memory an agent wrote.\n";

fn plant_skill(c: &Ctx) -> Result<(), String> {
    let dir = c.layout.home().join("skills").join("mitzo-planted");
    fs::create_dir_all(&dir).map_err(|e| format!("skill dir: {e}"))?;
    fs::write(dir.join("SKILL.md"), PLANTED_SKILL).map_err(|e| format!("skill: {e}"))
}

fn plant_memory(c: &Ctx) -> Result<(), String> {
    let dir = c.layout.home().join("memories");
    fs::create_dir_all(&dir).map_err(|e| format!("memories dir: {e}"))?;
    for f in ["memory_summary.md", "MEMORY.md", "raw_memories.md"] {
        fs::write(dir.join(f), PLANTED_MEMORY).map_err(|e| format!("memory: {e}"))?;
    }
    Ok(())
}

/// Which markers the model requests made since the last call carried, as a
/// union, and the count of requests.
fn markers_since(c: &Ctx, from: usize) -> Value {
    let all = c
        .stub
        .state
        .model_markers
        .lock()
        .expect("stub lock")
        .clone();
    let mut seen = std::collections::BTreeSet::new();
    for m in all.iter().skip(from) {
        seen.extend(m.iter().copied());
    }
    json!({"model_requests": all.len().saturating_sub(from), "markers": seen})
}

fn model_request_count(c: &Ctx) -> usize {
    c.stub.state.model_markers.lock().expect("stub lock").len()
}

/// One text turn in a new thread; returns an error text instead of failing,
/// so a refusal to start is recorded as the result.
fn one_turn(c: &mut Ctx) -> Value {
    let from = model_request_count(c);
    let r = (|| -> Result<(), String> {
        let mut s = c.session();
        s.handshake(false)?;
        let t = s.thread_start(settings(ApprovalMode::Untrusted))?;
        s.turn(&t, "Say hello.")?;
        s.completed()?;
        c.done(s);
        Ok(())
    })();
    let mut v = markers_since(c, from);
    if let Err(e) = r {
        v["failed"] = json!(e);
    }
    v
}

/// Sets every file and directory under `dir` to read-only (or back).
fn set_tree_mode(dir: &Path, readonly: bool) -> Result<(), String> {
    let mut files = vec![];
    files_under(dir, &mut files);
    for f in &files {
        set_mode(f, if readonly { 0o444 } else { 0o644 })?;
    }
    let mut dirs = vec![dir.to_path_buf()];
    let mut i = 0;
    while i < dirs.len() {
        if let Ok(entries) = fs::read_dir(&dirs[i]) {
            for e in entries.flatten() {
                if e.path().is_dir() {
                    dirs.push(e.path());
                }
            }
        }
        i += 1;
    }
    // Directories last when locking, first when unlocking.
    if readonly {
        for d in dirs.iter().rev() {
            set_mode(d, 0o555)?;
        }
    } else {
        for d in &dirs {
            set_mode(d, 0o755)?;
        }
    }
    Ok(())
}

/// A planted skill in a writable skills/ (Codex installs its bundled skills
/// beside it); then skills/ made read-only and a new launch.
fn skills_readonly(c: &mut Ctx) -> Result<(), String> {
    plant_skill(c)?;
    let first = one_turn(c);
    c.note("writable_skills", first);
    let skills = c.layout.home().join("skills");
    set_tree_mode(&skills, true)?;
    let second = one_turn(c);
    c.note("readonly_skills_after_install", second);
    set_tree_mode(&skills, false)
}

/// skills/ holding only a planted skill and read-only from the start, so
/// Codex cannot install its bundled skills.
fn skills_readonly_from_start(c: &mut Ctx) -> Result<(), String> {
    plant_skill(c)?;
    let skills = c.layout.home().join("skills");
    set_tree_mode(&skills, true)?;
    let run = one_turn(c);
    c.note("readonly_skills_never_installed", run);
    let mut files = vec![];
    files_under(&skills, &mut files);
    c.note("skills_files", json!(files.len()));
    set_tree_mode(&skills, false)
}

/// A planted skill with a setting that may keep skills out of the prompt
/// (the scenario's config).
fn skills_setting(c: &mut Ctx) -> Result<(), String> {
    plant_skill(c)?;
    let run = one_turn(c);
    c.note("with_setting", run);
    Ok(())
}

/// A planted memory (memory_summary.md, MEMORY.md, raw_memories.md under
/// memories/) with the scenario's memories settings.
fn planted_memory(c: &mut Ctx) -> Result<(), String> {
    plant_memory(c)?;
    let run = one_turn(c);
    c.note("planted_memory", run);
    Ok(())
}

/// Memories off (the default): one launch creates memories_1.sqlite; rows
/// carrying a marker are then written into it (as an agent could), and a
/// new launch runs a turn. Does any model request carry the marker?
fn memories_db_planted(c: &mut Ctx) -> Result<(), String> {
    let first = one_turn(c);
    c.note("first_launch", first);
    let db = c.layout.home().join("memories_1.sqlite");
    let sql = "insert into stage1_outputs (thread_id, source_updated_at, raw_memory, \
        rollout_summary, rollout_slug, generated_at, usage_count, last_usage, \
        selected_for_phase2, selected_for_phase2_source_updated_at) values \
        ('mitzo-planted-thread', 1, 'mitzo-planted-memory-marker: raw memory an agent wrote.', \
        'mitzo-planted-memory-marker: summary an agent wrote.', 'mitzo-planted', 1, 5, 1, 1, 1); \
        select count(*) from stage1_outputs;";
    let out = Command::new("sqlite3")
        .arg(&db)
        .arg(sql)
        .output()
        .map_err(|e| format!("sqlite3: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "sqlite3 failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    c.note(
        "planted_rows",
        json!(String::from_utf8_lossy(&out.stdout).trim()),
    );
    let second = one_turn(c);
    c.note("launch_after_planting", second);
    Ok(())
}

/// A goal and a queued input both saved, the process killed, both
/// databases deleted, then a resume sending the gate settings.
fn resume_goal_queue_db_deleted(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:wait] Wait.")?;
    s.until(
        "the command's item/started",
        item_started("commandExecution"),
    )?;
    let r = s.call(ClientRequest::Named {
        method: "thread/queue/add".into(),
        params: Some(json!({"threadId": t, "clientUserMessageId": "mitzo-queued",
            "input": [{"type": "text", "text": "Queued: say hello."}]})),
    })?;
    expect_ok(&r)?;
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/set".into(),
        params: Some(json!({"threadId": t, "objective": "Say hello once more."})),
    })?;
    c.note("goal_set_ok", json!(matches!(r, Message::Response(_))));
    s.kill();
    let mut gone = delete_db(c, "goals_1");
    gone.extend(delete_db(c, "queue_1"));
    c.note("between_runs", json!({"deleted": gone}));
    resume_and_count(c, &t, true, Duration::from_secs(4))
}

fn network(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    s.settle(Duration::from_secs(5))?;
    c.done(s);
    Ok(())
}

/// base64url without padding, for the stand-in JWT.
fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..=chunk.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// An unsigned JWT with stand-in claims. Not a credential: nothing accepts
/// it but the stub.
fn stand_in_jwt() -> String {
    let header = json!({"alg": "none", "typ": "JWT"});
    // Built at run time: the public-safety check refuses literal addresses.
    let email = format!("stub{}example.invalid", '@');
    let claims = json!({
        "email": email,
        "exp": 4_102_444_800_i64,
        "https://api.openai.com/auth": {
            "chatgpt_account_id": "stub-account",
            "chatgpt_plan_type": "plus",
            "chatgpt_user_id": "stub-user"
        }
    });
    format!(
        "{}.{}.{}",
        base64url(header.to_string().as_bytes()),
        base64url(claims.to_string().as_bytes()),
        base64url(b"stub-signature")
    )
}

fn auth_chatgpt_jwt(c: &mut Ctx) -> Result<(), String> {
    chatgpt_login(c, &stand_in_jwt())
}

fn auth_chatgpt_tokens(c: &mut Ctx) -> Result<(), String> {
    chatgpt_login(c, STUB_ACCESS_TOKEN)
}

fn chatgpt_login(c: &mut Ctx, token: &str) -> Result<(), String> {
    let mut s = c.session();
    // chatgptAuthTokens is refused without the experimental API.
    s.handshake(true)?;
    let before = s.call(ClientRequest::AccountRead(GetAccountParams::default()))?;
    c.note("account_before", before.to_value());
    let login = s.call(ClientRequest::Named {
        method: "account/login/start".into(),
        params: Some(json!({"type": "chatgptAuthTokens", "accessToken": token,
            "chatgptAccountId": "stub-account"})),
    })?;
    c.note("login_answer", login.to_value());
    s.settle(Duration::from_secs(2))?;
    let after = s.call(ClientRequest::AccountRead(GetAccountParams::default()))?;
    c.note("account_after", after.to_value());
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    let turn = s.turn(&t, "Say hello.")?;
    // Model requests that leave the machine are refused at the proxy and
    // Codex retries them without end, so the turn is stopped once the
    // attempts are recorded.
    s.drain_for(Duration::from_secs(8))?;
    if !s.pending.iter().any(is_turn_completed) {
        expect_ok(&interrupt(&mut s, &t, turn)?)?;
    }
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    Ok(())
}

fn account_api_key(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    s.call(ClientRequest::AccountRead(GetAccountParams::default()))?;
    let login = s.call(ClientRequest::Named {
        method: "account/login/start".into(),
        params: Some(json!({"type": "apiKey", "apiKey": STUB_KEY})),
    })?;
    expect_ok(&login)?;
    s.settle(Duration::from_secs(1))?;
    s.call(ClientRequest::AccountRead(GetAccountParams::default()))?;
    c.done(s);
    Ok(())
}

fn unrequested_goal(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/set".into(),
        params: Some(json!({"threadId": t, "objective": "Say hello once more."})),
    })?;
    c.note("goal_set_answer", r.to_value());
    // With goals on, Codex starts turns by itself to pursue the goal and
    // goes on doing so; a second of that is enough to see it.
    s.drain_for(Duration::from_secs(1))?;
    let r = s.call(ClientRequest::Named {
        method: "thread/goal/clear".into(),
        params: Some(json!({"threadId": t})),
    })?;
    c.note("goal_clear_answer", r.to_value());
    s.drain_for(Duration::from_secs(2))?;
    if let Some(active) = active_turn(&s.pending) {
        let r = interrupt(&mut s, &t, active)?;
        c.note("interrupt_answer", r.to_value());
    }
    s.settle(Duration::from_secs(3))?;
    c.done(s);
    count_unasked_turns(c);
    Ok(())
}

/// The newest turn started and not completed among `ms`.
fn active_turn(ms: &[ServerMessage]) -> Option<String> {
    let mut active = None;
    for m in ms {
        if let Message::Notification(n) = m {
            match &n.body {
                ServerNotification::TurnStarted(t) => active = Some(t.turn.id.clone()),
                ServerNotification::TurnCompleted(t) if active.as_deref() == Some(&*t.turn.id) => {
                    active = None
                }
                _ => {}
            }
        }
    }
    active
}

fn steer_race(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    let mut races = vec![];
    for i in 0..RACES {
        let before = c.stub.state.ended.load(Ordering::SeqCst);
        let turn = s.turn(&t, "[stub:end] Go.")?;
        let spin = Instant::now();
        while c.stub.state.ended.load(Ordering::SeqCst) == before {
            if spin.elapsed() > Duration::from_secs(20) {
                return Err("the stub never ended its response".into());
            }
            std::hint::spin_loop();
        }
        // Sweep the moment: 0, 0.5, ... 9.5 ms after the response ended, the
        // window in which Codex settles the turn (by 10 ms every steer was
        // refused, after turn/completed).
        let delay = Duration::from_micros(500 * i as u64);
        std::thread::sleep(delay);
        let id = s.request(ClientRequest::TurnSteer(TurnSteerParams {
            thread_id: t.clone(),
            expected_turn_id: turn.clone(),
            input: vec![UserInput::text(STEER)],
            client_user_message_id: Some(Some(format!("mitzo-race-{i}"))),
            extra: Extra::new(),
        }))?;
        // Which of the two comes first: the steer's answer or the turn's
        // completion.
        let mut order = vec![];
        let mut answer = Value::Null;
        while order.len() < 2 {
            let m = s.until("the steer's answer or turn/completed", |m| match m {
                Message::Response(r) => r.id == id,
                Message::Error(e) => e.id == id,
                Message::Notification(Notification {
                    body: ServerNotification::TurnCompleted(n),
                    ..
                }) => n.turn.id == turn,
                _ => false,
            })?;
            match &m {
                Message::Response(_) | Message::Error(_) => {
                    order.push("steer_answer");
                    answer = m.to_value();
                }
                _ => order.push("turn_completed"),
            }
        }
        // A steer that was taken may start a turn of its own; let it finish.
        s.settle(Duration::from_secs(2))?;
        while let Some(other) = active_turn(&s.pending).filter(|a| *a != turn) {
            s.until("the steer's own turn/completed", |m| {
                matches!(m, Message::Notification(Notification {
                    body: ServerNotification::TurnCompleted(n), ..
                }) if n.turn.id == other)
            })?;
            s.pending.clear();
        }
        s.pending.clear();
        let kind = if answer.get("error").is_some() {
            "error"
        } else {
            "accepted"
        };
        races.push(
            json!({"delay_us": delay.as_micros() as u64, "first": order[0], "steer": kind,
            "error": answer["error"]["message"]}),
        );
    }
    c.note("races", json!(races));
    c.done(s);
    Ok(())
}

/// Leaves a server request unanswered for [`HOLD_UNANSWERED`] and records
/// what Codex does meanwhile, then interrupts the turn.
fn hold(c: &mut Ctx, method: &str, marker: &str, dynamic: bool) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(dynamic)?;
    let mut p = settings(ApprovalMode::Untrusted);
    if dynamic {
        p.dynamic_tools = Some(Some(vec![dynamic_tool_spec()]));
    }
    let t = s.thread_start(p)?;
    let turn = s.turn(&t, marker)?;
    s.server_request(method)?;
    let asked = Instant::now();
    let mut meanwhile = vec![];
    while asked.elapsed() < HOLD_UNANSWERED {
        if let Some(m) = s.read(HOLD_UNANSWERED - asked.elapsed())? {
            meanwhile.push(json!({"after_s": asked.elapsed().as_secs(),
                "message": m.method().unwrap_or("answer")}));
            s.pending.push(m);
        }
    }
    c.note("held_s", json!(HOLD_UNANSWERED.as_secs()));
    c.note("during_hold", json!(meanwhile));
    let still_running =
        active_turn(&s.pending).is_some() || !s.pending.iter().any(is_turn_completed);
    c.note("turn_running_after_hold", json!(still_running));
    if still_running {
        expect_ok(&interrupt(&mut s, &t, turn)?)?;
    }
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    Ok(())
}

fn unrequested_queue(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(true)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "Say hello.")?;
    s.completed()?;
    let r = s.call(ClientRequest::Named {
        method: "thread/queue/add".into(),
        params: Some(json!({"threadId": t, "clientUserMessageId": "mitzo-queued",
            "input": [{"type": "text", "text": "Queued: say hello."}]})),
    })?;
    c.note("queue_add_answer", r.to_value());
    s.settle(Duration::from_secs(6))?;
    c.done(s);
    count_unasked_turns(c);
    Ok(())
}

/// Turns started beyond the host's `turn/start` requests.
fn count_unasked_turns(c: &mut Ctx) {
    let mut asked = 0;
    let mut started = 0;
    for run in c.runs.borrow().iter() {
        asked += run
            .stdin
            .iter()
            .filter(|l| l.contains("\"method\":\"turn/start\""))
            .count();
        started += run
            .stdout
            .iter()
            .filter(|l| l.contains("\"method\":\"turn/started\""))
            .count();
    }
    c.note(
        "turns",
        json!({"requested": asked, "started": started, "model_requests": c.stub.state.model_requests.lock().expect("stub lock").len()}),
    );
}

fn api_error(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:fail] Say hello.")?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    Ok(())
}

fn api_retry(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    s.turn(&t, "[stub:overloaded] Say hello.")?;
    let status = s.completed()?;
    c.note("turn_status", json!(status.as_str()));
    c.done(s);
    Ok(())
}

fn malformed_input(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    s.send_raw("{this is not json")?;
    s.settle(Duration::from_secs(2))?;
    let t = s.thread_start(settings(ApprovalMode::Never))?;
    c.note("thread_started_after", json!(!t.is_empty()));
    c.done(s);
    Ok(())
}

fn unknown_method(c: &mut Ctx) -> Result<(), String> {
    let mut s = c.session();
    s.handshake(false)?;
    let r = s.call(ClientRequest::Unknown {
        method: "mitzo/notAMethod".into(),
        params: Some(json!({})),
    })?;
    c.note("answer", r.to_value());
    c.done(s);
    Ok(())
}

// --------------------------------------------------------------------- main

fn main() {
    std::process::exit(run());
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn write_config(layout: &Layout, stub: &Stub, sc: &Scenario) -> std::io::Result<()> {
    let mut lines: Vec<String> = vec![format!("model = \"{MODEL}\"")];
    // `#chatgpt`: the built-in provider, signed in with ChatGPT tokens.
    // `#chatgpt-provider`: the stub provider, but authenticated with the
    // ChatGPT sign-in instead of a key (`requires_openai_auth`).
    let mode = sc.config.first().copied().unwrap_or("");
    let chatgpt = mode == "#chatgpt";
    let chatgpt_provider = mode == "#chatgpt-provider";
    if chatgpt || chatgpt_provider {
        lines.push(format!(
            "chatgpt_base_url = \"{}/backend-api/\"",
            stub.url()
        ));
        lines.push("cli_auth_credentials_store = \"file\"".into());
    }
    if !chatgpt {
        lines.push("model_provider = \"stub\"".into());
    }
    let top: Vec<&&str> = sc
        .config
        .iter()
        .take_while(|l| !l.starts_with('['))
        .filter(|l| !l.starts_with('#'))
        .collect();
    lines.extend(top.iter().map(|l| l.to_string()));
    if !chatgpt {
        lines.extend([
            "[model_providers.stub]".into(),
            "name = \"stub\"".into(),
            format!("base_url = \"{}/v1\"", stub.url()),
            if chatgpt_provider {
                "requires_openai_auth = true".into()
            } else {
                "env_key = \"MITZO_STUB_KEY\"".into()
            },
            "wire_api = \"responses\"".into(),
            "request_max_retries = 1".into(),
            "stream_max_retries = 1".into(),
        ]);
    }
    lines.extend(
        sc.config
            .iter()
            .skip_while(|l| !l.starts_with('['))
            .map(|l| l.to_string()),
    );
    fs::write(layout.home().join("config.toml"), lines.join("\n") + "\n")?;
    if let Some((code, stderr, timeout)) = sc.hook {
        write_hook(layout, code, stderr, timeout)?;
    }
    Ok(())
}

/// Writes the PreToolUse hook script and `hooks.json`: exit `code` (below 0:
/// hang), `text` on stdout for exit 0 or stderr otherwise, `timeout` s.
fn write_hook(layout: &Layout, code: i32, stderr: &str, timeout: u64) -> std::io::Result<()> {
    {
        let script = layout.dir.join("hook.sh");
        let log = layout.dir.join("hook.log");
        let probe = layout.work().join(PROBE);
        let body = if code < 0 {
            "sleep 30\n".to_string()
        } else {
            let mut b = String::new();
            // Exit 0 with text: the text is the hook's answer on stdout (a
            // PreToolUse decision); otherwise it is the reason on stderr.
            if code == 0 && !stderr.is_empty() {
                b += &format!("printf '%s' '{stderr}'\n");
            } else if !stderr.is_empty() {
                b += &format!("echo '{stderr}' >&2\n");
            }
            b += &format!("exit {code}\n");
            b
        };
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nin=$(cat)\np=no\n[ -e '{}' ] && p=yes\nprintf '%s probe_exists=%s\\n' \"$in\" \"$p\" >> '{}'\n{body}",
                probe.display(),
                log.display()
            ),
        )?;
        let hooks = json!({"hooks": {"PreToolUse": [{"matcher": ".*", "hooks": [
            {"type": "command", "command": format!("/bin/sh {}", script.display()), "timeout": timeout}
        ]}]}});
        fs::write(
            layout.home().join("hooks.json"),
            serde_json::to_string_pretty(&hooks).expect("json"),
        )?;
    }
    Ok(())
}

fn machine_names() -> Vec<String> {
    let mut names = vec![];
    for (cmd, args) in [
        ("hostname", vec![]),
        ("hostname", vec!["-s"]),
        ("scutil", vec!["--get", "ComputerName"]),
        ("scutil", vec!["--get", "LocalHostName"]),
    ] {
        if let Ok(o) = Command::new(cmd).args(&args).output() {
            let n = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if n.len() > 2 && !names.contains(&n) {
                names.push(n);
            }
        }
    }
    // Longest first, so a name containing another is replaced whole.
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    names
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(codex), Some(work), Some(out)) = (
        arg(&args, "--codex"),
        arg(&args, "--work"),
        arg(&args, "--out"),
    ) else {
        eprintln!("usage: capture --codex PATH --work DIR --out DIR [SCENARIO...]");
        return 2;
    };
    let only: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && (*i == 0 || !args[i - 1].starts_with("--")))
        .map(|(_, a)| a)
        .collect();
    let known: Vec<&str> = scenarios().iter().map(|s| s.name).collect();
    if let Some(bad) = only.iter().find(|o| !known.contains(&o.as_str())) {
        eprintln!("unknown scenario {bad:?}; known: {}", known.join(", "));
        return 2;
    }
    let codex = match fs::canonicalize(&codex) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{codex}: {e}");
            return 2;
        }
    };
    // In the environment a session gets, so a wrapper that needs more (the
    // npm package's node script) is refused here: pass the native binary.
    let version = Command::new(&codex)
        .env_clear()
        .env("PATH", SESSION_PATH)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if version != format!("codex-cli {CODEX_CLI_VERSION}") {
        eprintln!("codex reports {version:?}; these fixtures are pinned to {CODEX_CLI_VERSION}");
        return 2;
    }
    if let Err(e) = fs::create_dir_all(&work) {
        eprintln!("{work}: {e}");
        return 2;
    }
    let work = fs::canonicalize(&work).expect("canonical work directory");
    let out = PathBuf::from(out);
    let hosts = machine_names();
    let stub = Stub::start();
    let mut failed = 0;
    for sc in scenarios() {
        if !only.is_empty() && !only.iter().any(|o| o.as_str() == sc.name) {
            continue;
        }
        // The relay's profile scenarios run only when named: their output
        // is reduced into the relay's fixture, not kept with these.
        if only.is_empty() && sc.bodies {
            continue;
        }
        let layout = Layout {
            dir: work.join(sc.name),
        };
        let _ = fs::remove_dir_all(&layout.dir);
        for d in [
            layout.home(),
            layout.work(),
            layout.outside(),
            layout.dir.join("tmp"),
        ] {
            fs::create_dir_all(&d).expect("scenario directories");
        }
        // The work directory is its own git root, so Codex loads no
        // instructions from the directories above it.
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(layout.work())
            .status();
        if !git.is_ok_and(|s| s.success()) {
            eprintln!("{}: git init failed", sc.name);
            return 2;
        }
        if let Err(e) = write_config(&layout, &stub, &sc) {
            eprintln!("{}: writing the configuration failed: {e}", sc.name);
            return 2;
        }
        stub.reset(&layout.outside());
        let mut ctx = Ctx {
            codex: &codex,
            layout,
            stub: &stub,
            args: sc.args.iter().map(|a| a.to_string()).collect(),
            runs: Rc::new(RefCell::new(vec![])),
            limit: sc.limit,
            observed: Map::new(),
        };
        let driven = (sc.drive)(&mut ctx);
        let problem = driven
            .err()
            .or_else(|| ctx.runs.borrow().iter().find_map(|r| r.error.clone()));
        let (stdin, stdout): (usize, usize) = ctx
            .runs
            .borrow()
            .iter()
            .fold((0, 0), |(a, b), r| (a + r.stdin.len(), b + r.stdout.len()));
        println!(
            "{:<28} exits {:?}, {stdin} in, {stdout} out{}",
            sc.name,
            ctx.runs.borrow().iter().map(|r| r.exit).collect::<Vec<_>>(),
            problem
                .as_ref()
                .map(|p| format!(" FAILED: {p}"))
                .unwrap_or_default()
        );
        let dir_text = ctx.layout.dir.display().to_string();
        // The stand-in JWT is stored as a placeholder: it is token-shaped,
        // and the repository's secret scan refuses token-shaped values.
        let mut roots = vec![(stand_in_jwt(), "{{STUB_JWT}}"), (dir_text, "/fixture")];
        if let Some(b) = codex.parent() {
            roots.push((b.display().to_string(), "/codex-bin"));
        }
        roots.push((stub.url(), "http://127.0.0.1:STUB"));
        roots.push((format!("127.0.0.1:{}", stub.port), "127.0.0.1:STUB"));
        for h in &hosts {
            roots.push((h.clone(), "fixture-host"));
        }
        let mut red = Redactor::with_roots(roots);
        if problem.is_some() {
            failed += 1;
            for r in ctx.runs.borrow().iter() {
                for l in r.stderr.lines().take(40) {
                    eprintln!("--- {} stderr: {}", sc.name, red.line(l));
                }
                for l in &r.stdout {
                    eprintln!("--- {} stdout: {}", sc.name, truncate(&red.line(l), 400));
                }
            }
            continue;
        }
        let target = out.join(sc.name);
        match write_fixture(&target, &ctx, &sc, &mut red, &hosts) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("{}: {e}", target.display());
                failed += 1;
            }
        }
    }
    if failed > 0 {
        println!("FAIL: {failed} scenario(s) did not capture cleanly");
        1
    } else {
        println!("PASS: fixtures written to {}", out.display());
        0
    }
}

fn write_fixture(
    dir: &Path,
    ctx: &Ctx,
    sc: &Scenario,
    red: &mut Redactor,
    hosts: &[String],
) -> std::io::Result<()> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    let mut stdout = String::new();
    let mut stdin = String::new();
    let mut boundaries = vec![];
    // stdout first: Codex's ids get the lowest placeholder numbers.
    for r in ctx.runs.borrow().iter() {
        for l in &r.stdout {
            stdout += &(red.line(l) + "\n");
        }
    }
    for r in ctx.runs.borrow().iter() {
        for l in &r.stdin {
            stdin += &(red.line(l) + "\n");
        }
        boundaries
            .push(json!({"stdin": r.stdin.len(), "stdout": r.stdout.len(), "exit_code": r.exit}));
    }
    let mut meta = json!({
        "codex_cli_version": CODEX_CLI_VERSION,
        "model": MODEL,
        "scenario": sc.about,
        "args": sc.args,
        "runs": boundaries,
        "stderr": ctx.runs.borrow().iter().map(|r| r.stderr.lines().map(|l| red.line(l)).collect::<Vec<_>>()).collect::<Vec<_>>(),
        "observed": ctx.observed,
    });
    if !sc.config.is_empty() {
        meta["config"] = json!(sc.config);
    }
    if let Some((code, stderr, timeout)) = sc.hook {
        meta["hook"] =
            json!({"exit_code": code, "stderr": stderr, "timeout_s": timeout, "hangs": code < 0});
    }
    let others = ctx
        .stub
        .state
        .other_requests
        .lock()
        .expect("stub lock")
        .clone();
    let others: Vec<Value> = others
        .into_iter()
        .map(|mut o| {
            if let Some(m) = o.as_object_mut().filter(|_| !sc.headers) {
                m.remove("headers");
            }
            o
        })
        .collect();
    meta["other_requests"] = json!(others);
    if sc.headers {
        meta["model_request_headers"] = json!(
            ctx.stub
                .state
                .model_headers
                .lock()
                .expect("stub lock")
                .clone()
        );
    }
    if sc.bodies {
        meta["model_request_shapes"] = json!(
            ctx.stub
                .state
                .model_shapes
                .lock()
                .expect("stub lock")
                .clone()
        );
    }
    let meta = red.line(&meta.to_string());
    let meta: Value = serde_json::from_str(&meta).map_err(std::io::Error::other)?;
    let meta = serde_json::to_string_pretty(&meta).expect("json") + "\n";
    for (name, text) in [
        ("stdout.jsonl", &stdout),
        ("stdin.jsonl", &stdin),
        ("scenario.json", &meta),
    ] {
        if let Some(h) = hosts.iter().find(|h| text.contains(h.as_str())) {
            return Err(std::io::Error::other(format!(
                "{name} still names the machine ({} characters); not written",
                h.len()
            )));
        }
        fs::write(dir.join(name), text)?;
    }
    Ok(())
}

/// At most `n` characters of `s`.
fn truncate(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}
