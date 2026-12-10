//! Capture stream-json fixtures from a real Claude Code against a stub model.
//!
//! ```text
//! cargo run -p mitzo-claude-protocol --example capture -- \
//!     --claude PATH --work DIR --out crates/claude-protocol/fixtures/2.1.322 [SCENARIO...]
//! ```
//!
//! Use `scripts/capture-fixtures.sh`, which installs the pinned Claude Code
//! into a throwaway prefix first.
//!
//! No model is called: Claude Code is pointed at a stub Messages API on
//! loopback with a stand-in key. The stub answers by a marker in the last
//! user text of each request: `[stub:tool]` asks for one `Bash` call (then
//! text once the result is back), `[stub:slow]` starts a reply and holds the
//! stream open until the client goes away, `[stub:fail]` answers 400,
//! `[stub:overloaded]` answers 529 once per scenario and then succeeds, and
//! `[stub:think]` streams a thinking block before the text; any other request
//! gets a short text reply. For the steer scenarios: `[stub:nap]` and
//! `[stub:wait]` ask for a Bash call that sleeps 4 or 20 seconds, `[stub:hold]` starts a reply and
//! holds it for a fixed time before finishing it, and `[stub:tail]` sends
//! the whole reply and holds only the end of the stream.
//!
//! With `--real-model` the steer scenarios run against the real model in
//! place of the stub, on whatever login the calling shell's `claude` has.
//! Use `scripts/steer-real-model.sh`; nothing else should pass that flag.
//!
//! Each scenario starts `claude -p --input-format stream-json
//! --output-format stream-json --verbose`, drives it as a host would, and
//! records every line in both directions. Lines the host writes are encoded
//! by this crate. Before writing, values that vary per run or could identify
//! the machine are replaced by placeholders the tests restore (see
//! `fixtures/README.md`): the work directory, UUIDs and 16- or 32-digit hex
//! identifiers.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mitzo_claude_protocol::content::{ContentBlock, MessageContent};
use mitzo_claude_protocol::control::{
    Allow, ControlCancelRequest, ControlRequestBody, ControlResponse, Deny, HookOutput,
    HookPermissionDecision, Initialize, Interrupt, PermissionResult, SetPermissionMode,
};
use mitzo_claude_protocol::input::UserInput;
use mitzo_claude_protocol::output::SystemMessage;
use mitzo_claude_protocol::{
    CLAUDE_CODE_VERSION, Extra, InputMessage, OutputMessage, PermissionMode, decode_output,
};
use serde_json::{Value, json};

const MODEL: &str = "claude-haiku-5-5";
const REPLY: &str = "stub-reply-ok";
const TOOL_DONE: &str = "stub-tool-done";
const TOOL_COMMAND: &str = "touch mitzo-fixture-probe && echo mitzo-fixture-tool";
const SLEEP_COMMAND: &str = "sleep 20 && echo mitzo-fixture-slept";
// The steer scenarios' commands are single plain commands, so that each can
// be allowed by one exact rule and nothing else needs allowing.
const NAP_COMMAND: &str = "sleep 4";
const WAIT_COMMAND: &str = "sleep 20";
/// The message a steer scenario writes while a turn is running.
const STEER: &str = "Steer: say hello instead.";
/// How long `[stub:hold]` and `[stub:tail]` hold a reply.
const HOLD: Duration = Duration::from_secs(3);
// The steer scenarios' prompts. Each starts with the marker the stub acts
// on and goes on with an instruction a real model can follow, so that one
// scenario runs against either.
const NAP_PROMPT: &str = "[stub:nap] Use the Bash tool to run exactly this command and nothing else: \
    sleep 4 \nThen reply with the single word done.";
const WAIT_PROMPT: &str = "[stub:wait] Use the Bash tool to run exactly this command and nothing else: \
    sleep 20 \nThen reply with the single word done.";
const HOLD_PROMPT: &str =
    "[stub:hold] Count from 1 to 150, one number on each line, with no other text.";
const TAIL_PROMPT: &str = "[stub:tail] Reply with the single word ready.";
/// Environment variables that would send a real-model run somewhere other
/// than the shell's own login. Their names only are ever printed.
const REDIRECTS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
];
const LIMIT: Duration = Duration::from_secs(40);
/// A scenario's time limit against the real model.
const REAL_LIMIT: Duration = Duration::from_secs(120);

// ---------------------------------------------------------------- stub model

/// The stub's state shared with the scenarios.
#[derive(Default)]
struct Flags {
    /// Set when a `[stub:slow]` reply has started streaming.
    slow_started: AtomicBool,
    /// While set, the next `[stub:overloaded]` request is answered 529 and
    /// the flag cleared.
    overload_next: AtomicBool,
    /// Set when a `[stub:tail]` reply has sent all its content and is
    /// holding the end of the stream.
    tail_started: AtomicBool,
    /// One summary for each model request, in arrival order: what the
    /// conversation looked like when Claude Code asked. The steer scenarios
    /// record it, because which request first carries a steer is the
    /// evidence of when it was taken.
    requests: Mutex<Vec<Value>>,
}

struct Stub {
    port: u16,
    flags: Arc<Flags>,
    /// The run is against the real model: the stub is not consulted and
    /// its flags never change.
    real: bool,
}

impl Stub {
    fn start(real: bool) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the stub model");
        let port = listener.local_addr().expect("stub address").port();
        let flags = Arc::new(Flags::default());
        let shared = flags.clone();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let flags = shared.clone();
                std::thread::spawn(move || {
                    if let Err(e) = serve(c, &flags) {
                        eprintln!("stub: connection failed: {e}");
                    }
                });
            }
        });
        Stub { port, flags, real }
    }

    /// Resets the state a scenario may have changed.
    fn reset(&self) {
        self.flags.slow_started.store(false, Ordering::SeqCst);
        self.flags.overload_next.store(true, Ordering::SeqCst);
        self.flags.tail_started.store(false, Ordering::SeqCst);
        if let Ok(mut r) = self.flags.requests.lock() {
            r.clear();
        }
    }
}

fn serve(mut c: TcpStream, flags: &Flags) -> std::io::Result<()> {
    c.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut r = BufReader::new(c.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h == "\r\n" {
            break;
        }
        if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
            len = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    let respond = |c: &mut TcpStream, status: &str, ty: &str, b: &str| {
        write!(
            c,
            "HTTP/1.1 {status}\r\ncontent-type: {ty}\r\ncontent-length: {}\r\nrequest-id: req_stub\r\nconnection: close\r\n\r\n{b}",
            b.len()
        )
    };
    if path.contains("count_tokens") {
        return respond(
            &mut c,
            "200 OK",
            "application/json",
            r#"{"input_tokens":10}"#,
        );
    }
    if !path.starts_with("/v1/messages") {
        return respond(&mut c, "404 Not Found", "application/json", "{}");
    }
    let req: Value = serde_json::from_slice(&body).unwrap_or_default();
    if let Ok(mut r) = flags.requests.lock() {
        r.push(summarise(&req));
    }
    let (last_text, has_result) = last_user(&req);
    let offers_bash = req["tools"]
        .as_array()
        .is_some_and(|t| t.iter().any(|t| t["name"] == "Bash"));
    if last_text.contains("[stub:fail]") {
        let b = r#"{"type":"error","error":{"type":"invalid_request_error","message":"stub: this request is refused on purpose"},"request_id":"req_stub"}"#;
        return respond(&mut c, "400 Bad Request", "application/json", b);
    }
    if last_text.contains("[stub:overloaded]") && flags.overload_next.swap(false, Ordering::SeqCst)
    {
        let b = r#"{"type":"error","error":{"type":"overloaded_error","message":"stub: overloaded once on purpose"},"request_id":"req_stub"}"#;
        return respond(&mut c, "529 Overloaded", "application/json", b);
    }
    let blocks = if last_text.contains("[stub:tool]") && offers_bash && !has_result {
        vec![
            json!({"type": "tool_use", "id": "toolu_stub_1", "name": "Bash",
            "input": {"command": TOOL_COMMAND, "description": "Print a marker"}}),
        ]
    } else if last_text.contains("[stub:nap]") && offers_bash && !has_result {
        vec![
            json!({"type": "tool_use", "id": "toolu_stub_1", "name": "Bash",
            "input": {"command": NAP_COMMAND, "description": "Wait briefly"}}),
        ]
    } else if last_text.contains("[stub:wait]") && offers_bash && !has_result {
        vec![
            json!({"type": "tool_use", "id": "toolu_stub_1", "name": "Bash",
            "input": {"command": WAIT_COMMAND, "description": "Wait"}}),
        ]
    } else if last_text.contains("[stub:sleep]") && offers_bash && !has_result {
        vec![
            json!({"type": "tool_use", "id": "toolu_stub_1", "name": "Bash",
            "input": {"command": SLEEP_COMMAND, "description": "Wait"}}),
        ]
    } else if has_result {
        vec![json!({"type": "text", "text": TOOL_DONE})]
    } else if last_text.contains("[stub:think]") {
        vec![
            json!({"type": "thinking", "thinking": "stub-thinking", "signature": "stub-signature"}),
            json!({"type": "text", "text": REPLY}),
        ]
    } else {
        vec![json!({"type": "text", "text": REPLY})]
    };
    let slow = last_text.contains("[stub:slow]");
    let hold = last_text.contains("[stub:hold]");
    let tail = last_text.contains("[stub:tail]");
    let stop = if blocks.iter().any(|b| b["type"] == "tool_use") {
        "tool_use"
    } else {
        "end_turn"
    };
    let message = json!({"id": "msg_stub", "type": "message", "role": "assistant", "model": MODEL,
        "content": [], "stop_reason": null, "stop_sequence": null,
        "usage": {"input_tokens": 10, "output_tokens": 1}});
    if !req["stream"].as_bool().unwrap_or(false) {
        let mut m = message;
        m["content"] = json!(blocks);
        m["stop_reason"] = json!(stop);
        return respond(&mut c, "200 OK", "application/json", &m.to_string());
    }
    let event = |name: &str, data: Value| format!("event: {name}\ndata: {data}\n\n");
    let mut out = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nrequest-id: req_stub\r\nconnection: close\r\n\r\n",
    );
    out += &event(
        "message_start",
        json!({"type": "message_start", "message": message}),
    );
    for (i, block) in blocks.iter().enumerate() {
        let (start, deltas) = match block["type"].as_str() {
            Some("tool_use") => {
                let mut s = block.clone();
                s["input"] = json!({});
                (
                    s,
                    vec![
                        json!({"type": "input_json_delta", "partial_json": block["input"].to_string()}),
                    ],
                )
            }
            Some("thinking") => (
                json!({"type": "thinking", "thinking": "", "signature": ""}),
                vec![
                    json!({"type": "thinking_delta", "thinking": block["thinking"]}),
                    json!({"type": "signature_delta", "signature": block["signature"]}),
                ],
            ),
            _ => (
                json!({"type": "text", "text": ""}),
                vec![json!({"type": "text_delta", "text": block["text"]})],
            ),
        };
        out += &event(
            "content_block_start",
            json!({"type": "content_block_start", "index": i, "content_block": start}),
        );
        for delta in deltas {
            out += &event(
                "content_block_delta",
                json!({"type": "content_block_delta", "index": i, "delta": delta}),
            );
        }
        if slow && i == 0 {
            c.write_all(out.as_bytes())?;
            c.flush()?;
            out.clear();
            if !hold_until_closed(&mut c, flags)? {
                return Ok(());
            }
        }
        if hold && i == 0 {
            // The reply has started; finish it after a fixed time.
            c.write_all(out.as_bytes())?;
            c.flush()?;
            out.clear();
            flags.slow_started.store(true, Ordering::SeqCst);
            std::thread::sleep(HOLD);
        }
        out += &event(
            "content_block_stop",
            json!({"type": "content_block_stop", "index": i}),
        );
    }
    if tail {
        // Every content block is complete; hold only the end of the stream.
        c.write_all(out.as_bytes())?;
        c.flush()?;
        out.clear();
        flags.tail_started.store(true, Ordering::SeqCst);
        std::thread::sleep(HOLD);
    }
    out += &event(
        "message_delta",
        json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": {"output_tokens": 5}}),
    );
    out += &event("message_stop", json!({"type": "message_stop"}));
    c.write_all(out.as_bytes())
}

/// Holds a started stream open until the client closes it (an interrupt
/// aborts the request) or 30 seconds pass. True when the stream should be
/// finished, false when the client has gone.
fn hold_until_closed(c: &mut TcpStream, flags: &Flags) -> std::io::Result<bool> {
    flags.slow_started.store(true, Ordering::SeqCst);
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

/// What a model request's conversation looked like: for each message its
/// role and, for each content block, its type and the start of any text.
/// The system prompt and the tool list are left out. Every request to the
/// messages endpoint is recorded: a scenario that offers no tools still
/// makes its conversation requests, so nothing marks a request as one to
/// leave out.
fn summarise(req: &Value) -> Value {
    let part = |b: &Value| -> Value {
        let ty = b["type"].as_str().unwrap_or("text");
        match b["text"].as_str() {
            Some(t) => json!(format!("{ty}: {}", truncate(t, 60))),
            None => json!(ty),
        }
    };
    let messages: Vec<Value> = req["messages"]
        .as_array()
        .map(|m| {
            m.iter()
                .map(|m| {
                    let parts: Vec<Value> = match &m["content"] {
                        Value::String(s) => vec![json!(format!("text: {}", truncate(s, 60)))],
                        Value::Array(blocks) => blocks.iter().map(part).collect(),
                        _ => Vec::new(),
                    };
                    json!({"role": m["role"], "content": parts})
                })
                .collect()
        })
        .unwrap_or_default();
    json!({"messages": messages})
}

/// The text of the last user message, and whether it carries a tool result.
fn last_user(req: &Value) -> (String, bool) {
    let Some(last) = req["messages"]
        .as_array()
        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
    else {
        return (String::new(), false);
    };
    match &last["content"] {
        Value::String(s) => (s.clone(), false),
        Value::Array(blocks) => {
            let text = blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let has_result = blocks.iter().any(|b| b["type"] == "tool_result");
            (text, has_result)
        }
        _ => (String::new(), false),
    }
}

// ------------------------------------------------------------- host session

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<String>,
    stdin_lines: Vec<String>,
    stdout_lines: Vec<String>,
    stderr: Arc<std::sync::Mutex<String>>,
    deadline: Instant,
    /// Against the real model: every line is checked by `guard`.
    real: bool,
}

impl Session {
    fn start(claude: &Path, dir: &Path, stub: &Stub, extra_args: &[&str]) -> Session {
        for d in ["home", "cfg", "tmp", "work"] {
            fs::create_dir_all(dir.join(d)).expect("session directories");
        }
        let mut args = vec![
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--model",
            MODEL,
        ];
        args.extend_from_slice(extra_args);
        let mut command = Command::new(claude);
        command.args(&args);
        if stub.real {
            // The shell's own login is what this run is for, so its home
            // and configuration stay. `run` has already refused a shell
            // that redirects the model.
            command
                .env("CLAUDE_CODE_TMPDIR", dir.join("tmp"))
                .env("TMPDIR", dir.join("tmp"));
        } else {
            command
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", dir.join("home"))
                .env("CLAUDE_CONFIG_DIR", dir.join("cfg"))
                .env("CLAUDE_CODE_TMPDIR", dir.join("tmp"))
                .env("TMPDIR", dir.join("tmp"))
                .env(
                    "ANTHROPIC_BASE_URL",
                    format!("http://127.0.0.1:{}", stub.port),
                )
                .env("ANTHROPIC_API_KEY", "stub-value-not-a-credential");
        }
        let mut child = command
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .env("DISABLE_TELEMETRY", "1")
            .env("DISABLE_ERROR_REPORTING", "1")
            .current_dir(dir.join("work"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start claude");
        let (tx, rx) = mpsc::channel();
        let stdout = child.stdout.take().expect("stdout");
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(std::sync::Mutex::new(String::new()));
        let mut err = child.stderr.take().expect("stderr");
        let sink = stderr.clone();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            if let Ok(mut g) = sink.lock() {
                *g = s;
            }
        });
        Session {
            stdin: child.stdin.take(),
            child,
            rx,
            stdin_lines: Vec::new(),
            stdout_lines: Vec::new(),
            stderr,
            deadline: Instant::now() + if stub.real { REAL_LIMIT } else { LIMIT },
            real: stub.real,
        }
    }

    fn send(&mut self, m: &InputMessage) -> Result<(), String> {
        self.send_raw(&m.encode())
    }

    fn send_raw(&mut self, line: &str) -> Result<(), String> {
        let w = self.stdin.as_mut().ok_or("stdin already closed")?;
        writeln!(w, "{line}")
            .and_then(|()| w.flush())
            .map_err(|e| format!("write to claude: {e}"))?;
        self.stdin_lines.push(line.to_string());
        Ok(())
    }

    /// The next output line, decoded. Lines that do not decode are recorded
    /// and reported as errors.
    fn next(&mut self) -> Result<Option<OutputMessage>, String> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(left) {
            Ok(line) => {
                self.stdout_lines.push(line.clone());
                self.guard(&line)?;
                decode_output(&line)
                    .map(Some)
                    .map_err(|e| format!("output does not decode: {e}"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => Err("timed out waiting for output".into()),
        }
    }

    /// Against the real model, refuses to go on if a turn or a reply names
    /// a model other than the pinned one, or if the turn is not on a
    /// login. The error starts with `refusing:`, which stops the whole run.
    fn guard(&self, line: &str) -> Result<(), String> {
        if !self.real {
            return Ok(());
        }
        let v: Value = serde_json::from_str(line).unwrap_or_default();
        let model = if v["type"] == "system" && v["subtype"] == "init" {
            // Both must be stated and right. A turn that says nothing about
            // its key or its model is refused like one that says the wrong
            // thing.
            if v["apiKeySource"] != "none" {
                return Err(
                    "refusing: this turn does not say it is on a login (apiKeySource is not \"none\")"
                        .into(),
                );
            }
            let Some(m) = v["model"].as_str() else {
                return Err("refusing: this turn names no model".into());
            };
            Some(m)
        } else if v["type"] == "assistant" {
            v["message"]["model"]
                .as_str()
                .filter(|m| *m != "<synthetic>")
        } else {
            None
        };
        match model {
            Some(m) if !m.starts_with(MODEL) => {
                Err(format!("refusing: the model is {m:?}, not {MODEL}"))
            }
            _ => Ok(()),
        }
    }

    /// The next output line if one arrives within `wait`; `None` if the
    /// output stays quiet that long or has ended.
    fn within(&mut self, wait: Duration) -> Result<Option<OutputMessage>, String> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(wait.min(left)) {
            Ok(line) => {
                self.stdout_lines.push(line.clone());
                self.guard(&line)?;
                decode_output(&line)
                    .map(Some)
                    .map_err(|e| format!("output does not decode: {e}"))
            }
            Err(_) => Ok(None),
        }
    }

    /// After a turn's result: records whatever Claude Code does next on its
    /// own, a further turn included. Returns once the output has been quiet
    /// for `quiet`, which must be longer than any pause the stub makes.
    fn settle(&mut self, quiet: Duration) -> Result<(), String> {
        while self.within(quiet)?.is_some() {}
        Ok(())
    }

    /// Reads until `pred` matches, returning the match.
    fn until(
        &mut self,
        what: &str,
        mut pred: impl FnMut(&OutputMessage) -> bool,
    ) -> Result<OutputMessage, String> {
        loop {
            match self.next()? {
                Some(m) if pred(&m) => return Ok(m),
                Some(_) => {}
                None => return Err(format!("output ended before {what}")),
            }
        }
    }

    fn initialize(&mut self) -> Result<(), String> {
        self.send(&InputMessage::control(
            "init",
            ControlRequestBody::Initialize(Initialize::default()),
        ))?;
        self.until("the initialize response", |m| answers(m, "init"))?;
        Ok(())
    }

    fn result(&mut self) -> Result<OutputMessage, String> {
        self.until("a result", |m| matches!(m, OutputMessage::Result(_)))
    }

    /// Closes stdin, reads the rest of the output and waits for the exit.
    fn finish(mut self) -> Finished {
        self.stdin = None;
        let mut error = None;
        loop {
            match self.next() {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        let exit = if error.as_ref().is_some_and(|e| e.starts_with("refusing:")) {
            // Not another line is wanted from it.
            let _ = self.child.kill();
            let _ = self.child.wait();
            None
        } else {
            wait_or_kill(&mut self.child, Duration::from_secs(15))
        };
        let stderr = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
        Finished {
            stdin: self.stdin_lines,
            stdout: self.stdout_lines,
            stderr,
            exit,
            error,
        }
    }

    /// Ends Claude Code at once, without closing its input first and without
    /// reading what it would go on to write. For a refusal: whatever is
    /// still queued must not reach the model.
    fn abort(mut self) -> Finished {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let stderr = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
        Finished {
            stdin: self.stdin_lines,
            stdout: self.stdout_lines,
            stderr,
            exit: None,
            error: None,
        }
    }
}

struct Finished {
    stdin: Vec<String>,
    stdout: Vec<String>,
    stderr: String,
    exit: Option<i32>,
    error: Option<String>,
}

fn answers(m: &OutputMessage, id: &str) -> bool {
    matches!(m, OutputMessage::ControlResponse(r) if r.response.request_id() == id)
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

// ---------------------------------------------------------------- scenarios

type Drive = fn(&mut Session, &Stub) -> Result<(), String>;

struct Scenario {
    name: &'static str,
    about: &'static str,
    args: &'static [&'static str],
    drive: Drive,
}

const PERMISSION_ARGS: &[&str] = &["--permission-prompt-tool", "stdio"];

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "plain",
            about: "initialize, then two text turns in one session",
            args: &[],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("Say hello."))?;
                s.result()?;
                s.send(&InputMessage::user_text("Say hello again."))?;
                s.result()?;
                Ok(())
            },
        },
        Scenario {
            name: "tool_use",
            about: "a Bash call allowed by --allowedTools: tool_use, tool_result, text",
            args: &["--allowedTools=Bash"],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:tool] Run the probe."))?;
                s.result()?;
                Ok(())
            },
        },
        Scenario {
            name: "permission_allow",
            about: "a Bash call put to the host with can_use_tool and allowed",
            args: PERMISSION_ARGS,
            drive: |s, _| permission(s, true),
        },
        Scenario {
            name: "permission_deny",
            about: "a Bash call put to the host with can_use_tool and denied",
            args: PERMISSION_ARGS,
            drive: |s, _| permission(s, false),
        },
        Scenario {
            name: "interrupt",
            about: "an interrupt while the model reply is streaming",
            args: &[],
            drive: |s, stub| {
                s.initialize()?;
                interrupt_slow_reply(s, stub)
            },
        },
        Scenario {
            name: "interrupt_then_prompt",
            about: "an interrupt while the reply streams, then another prompt in the same process",
            args: &[],
            drive: |s, stub| {
                s.initialize()?;
                interrupt_slow_reply(s, stub)?;
                s.send(&InputMessage::user_text("Say hello."))?;
                // Whether the process takes another turn is what this records.
                loop {
                    match s.next()? {
                        Some(OutputMessage::Result(_)) | None => return Ok(()),
                        Some(_) => {}
                    }
                }
            },
        },
        Scenario {
            name: "interrupt_running_tool",
            about: "an interrupt while an allowed Bash command runs, then another prompt",
            args: &["--allowedTools=Bash"],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:sleep] Wait a while."))?;
                s.until("the tool call", |m| {
                    matches!(m, OutputMessage::Assistant(a)
                        if a.message.content.iter().any(|b| matches!(b, ContentBlock::ToolUse(_))))
                })?;
                // Give the shell time to start.
                std::thread::sleep(Duration::from_secs(2));
                interrupt(s)?;
                s.send(&InputMessage::user_text("Say hello."))?;
                // Whether the process takes another turn is what this records.
                loop {
                    match s.next()? {
                        Some(OutputMessage::Result(_)) | None => return Ok(()),
                        Some(_) => {}
                    }
                }
            },
        },
        Scenario {
            name: "interrupt_pending_permission",
            about: "an interrupt while a can_use_tool request is unanswered",
            args: PERMISSION_ARGS,
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:tool] Run the probe."))?;
                s.until("can_use_tool", |m| {
                    matches!(m, OutputMessage::ControlRequest(r)
                        if matches!(r.request, ControlRequestBody::CanUseTool(_)))
                })?;
                interrupt(s)
            },
        },
        Scenario {
            name: "hook_allow",
            about: "a PreToolUse hook registered by initialize answers allow",
            args: &[],
            drive: |s, _| hook(s, HookPermissionDecision::Allow),
        },
        Scenario {
            name: "hook_deny",
            about: "a PreToolUse hook registered by initialize answers deny",
            args: &[],
            drive: |s, _| hook(s, HookPermissionDecision::Deny),
        },
        Scenario {
            name: "api_error",
            about: "the model request fails with HTTP 400",
            args: &[],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:fail] This will fail."))?;
                s.result()?;
                Ok(())
            },
        },
        Scenario {
            name: "max_turns",
            about: "a tool call with --max-turns 1 ends the turn with error_max_turns",
            args: &["--allowedTools=Bash", "--max-turns", "1"],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:tool] Run the probe."))?;
                s.result()?;
                Ok(())
            },
        },
        Scenario {
            name: "control",
            about: "set_permission_mode (valid and invalid), an unknown control request and a keep_alive",
            args: &[],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::control(
                    "mode-1",
                    ControlRequestBody::SetPermissionMode(SetPermissionMode {
                        mode: PermissionMode::Plan,
                        extra: Extra::new(),
                    }),
                ))?;
                s.until("the set_permission_mode answer", |m| answers(m, "mode-1"))?;
                s.send(&InputMessage::control(
                    "mode-2",
                    ControlRequestBody::SetPermissionMode(SetPermissionMode {
                        mode: PermissionMode::Other("not_a_mode".into()),
                        extra: Extra::new(),
                    }),
                ))?;
                s.until("the invalid set_permission_mode answer", |m| {
                    answers(m, "mode-2")
                })?;
                s.send(&InputMessage::control(
                    "unknown-1",
                    ControlRequestBody::Unknown(json!({"subtype": "no_such_request"})),
                ))?;
                s.until("the unknown request's answer", |m| answers(m, "unknown-1"))?;
                // A request withdrawn straight after it is sent: whether an
                // answer still arrives is what this records.
                s.send(&InputMessage::control(
                    "mode-3",
                    ControlRequestBody::SetPermissionMode(SetPermissionMode {
                        mode: PermissionMode::Default,
                        extra: Extra::new(),
                    }),
                ))?;
                s.send(&InputMessage::ControlCancelRequest(ControlCancelRequest {
                    request_id: "mode-3".into(),
                    extra: Extra::new(),
                }))?;
                s.send(&InputMessage::KeepAlive(Default::default()))?;
                Ok(())
            },
        },
        Scenario {
            name: "partial_messages",
            about: "--include-partial-messages with a thinking block before the text",
            args: &["--include-partial-messages"],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:think] Think first."))?;
                s.result()?;
                Ok(())
            },
        },
        Scenario {
            name: "api_retry",
            about: "the model request is answered 529 once, then succeeds on retry",
            args: &[],
            drive: |s, _| {
                s.initialize()?;
                s.send(&InputMessage::user_text("[stub:overloaded] Try again."))?;
                s.result()?;
                Ok(())
            },
        },
        Scenario {
            name: "steer_during_tool",
            about: "a second user message written while an allowed Bash command runs",
            args: STEER_NAP_ARGS,
            drive: |s, _| steer_during_tool(s),
        },
        Scenario {
            name: "steer_during_tool_no_replay",
            about: "the same without --replay-user-messages",
            args: STEER_NAP_NO_REPLAY_ARGS,
            drive: |s, _| steer_during_tool(s),
        },
        Scenario {
            name: "steer_during_model_request",
            about: "a second user message written while the model reply is streaming",
            args: STEER_ARGS,
            drive: |s, stub| {
                s.initialize()?;
                s.send(&user_with_uuid(HOLD_PROMPT))?;
                s.until("the turn's start", is_init)?;
                if stub.real {
                    // The request is in flight or its reply is streaming.
                    std::thread::sleep(Duration::from_millis(700));
                } else {
                    wait_for(&stub.flags.slow_started, "the held reply")?;
                    std::thread::sleep(Duration::from_millis(300));
                }
                s.send(&user_with_uuid(STEER))?;
                s.result()?;
                s.settle(Duration::from_secs(6))
            },
        },
        Scenario {
            name: "steer_before_result",
            about: "a second user message written after the reply's content is complete and before the turn's result",
            args: STEER_ARGS,
            drive: |s, stub| {
                s.initialize()?;
                s.send(&user_with_uuid(TAIL_PROMPT))?;
                // The reply's content is out. The stub then holds the end
                // of the stream; a real model gives no such pause, so
                // there the steer is written at once and may lose the race.
                s.until("the reply", is_text_reply)?;
                if !stub.real {
                    wait_for(&stub.flags.tail_started, "the reply's tail")?;
                }
                s.send(&user_with_uuid(STEER))?;
                s.result()?;
                s.settle(Duration::from_secs(6))
            },
        },
        Scenario {
            name: "steer_then_interrupt",
            about: "a second user message written while a Bash command runs, then an interrupt",
            args: STEER_WAIT_ARGS,
            drive: |s, _| {
                s.initialize()?;
                s.send(&user_with_uuid(WAIT_PROMPT))?;
                s.until("the tool call", is_tool_use)?;
                // Give the shell time to start.
                std::thread::sleep(Duration::from_millis(1500));
                s.send(&user_with_uuid(STEER))?;
                std::thread::sleep(Duration::from_secs(1));
                interrupt(s)?;
                // Whether the steer then starts a turn nobody submitted is
                // what this records.
                s.settle(Duration::from_secs(8))
            },
        },
        Scenario {
            name: "malformed_input",
            about: "a line that is not JSON, then a valid prompt",
            args: &[],
            drive: |s, _| {
                s.initialize()?;
                s.send_raw("this is not json")?;
                s.send(&InputMessage::user_text("Say hello."))?;
                // Whether a result follows is what this scenario records.
                loop {
                    match s.next()? {
                        Some(OutputMessage::Result(_)) | None => return Ok(()),
                        Some(_) => {}
                    }
                }
            },
        },
    ]
}

// The steer scenarios can also run against a real model, on the owner's own
// machine and login. So they give the model as little as possible, and the
// stub captures use the same arguments, which tests the restriction itself:
// no user settings and no MCP server; no tool at all, or only Bash with the
// one exact command the scenario asks for allowed; and anything not allowed
// is denied without asking.
const STEER_ARGS: &[&str] = &[
    "--replay-user-messages",
    "--setting-sources",
    "project,local",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--tools",
    "",
];
const STEER_NAP_ARGS: &[&str] = &[
    "--replay-user-messages",
    "--setting-sources",
    "project,local",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--tools",
    "Bash",
    "--allowedTools=Bash(sleep 4)",
];
const STEER_NAP_NO_REPLAY_ARGS: &[&str] = &[
    "--setting-sources",
    "project,local",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--tools",
    "Bash",
    "--allowedTools=Bash(sleep 4)",
];
const STEER_WAIT_ARGS: &[&str] = &[
    "--replay-user-messages",
    "--setting-sources",
    "project,local",
    "--strict-mcp-config",
    "--permission-mode",
    "dontAsk",
    "--tools",
    "Bash",
    "--allowedTools=Bash(sleep 20)",
];

/// A prompt carrying a host-chosen `uuid`, so that an echo of it and an
/// interrupt receipt's `still_queued` can be matched to it.
fn user_with_uuid(text: &str) -> InputMessage {
    static COUNT: AtomicU64 = AtomicU64::new(1);
    let n = COUNT.fetch_add(1, Ordering::SeqCst);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut u = UserInput::new(MessageContent::Text(text.into()));
    u.uuid = Some(format!(
        "{:08x}-{:04x}-4{:03x}-8{:03x}-{:012x}",
        (t >> 32) as u32,
        (t >> 16) as u16,
        t & 0xfff,
        n & 0xfff,
        t & 0xffff_ffff_ffff
    ));
    InputMessage::User(u)
}

fn is_init(m: &OutputMessage) -> bool {
    matches!(m, OutputMessage::System(SystemMessage::Init(_)))
}

fn is_text_reply(m: &OutputMessage) -> bool {
    matches!(m, OutputMessage::Assistant(a)
        if a.message.content.iter().any(|b| matches!(b, ContentBlock::Text(_))))
}

fn is_tool_use(m: &OutputMessage) -> bool {
    matches!(m, OutputMessage::Assistant(a)
        if a.message.content.iter().any(|b| matches!(b, ContentBlock::ToolUse(_))))
}

/// Waits for a stub flag, for at most 30 seconds.
fn wait_for(flag: &AtomicBool, what: &str) -> Result<(), String> {
    let start = Instant::now();
    while !flag.load(Ordering::SeqCst) {
        if start.elapsed() > Duration::from_secs(30) {
            return Err(format!("{what} never started"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// A prompt that starts a short Bash command, and a steer written while it
/// runs. Whether the steer joins the running turn or starts one of its own
/// is what this records.
fn steer_during_tool(s: &mut Session) -> Result<(), String> {
    s.initialize()?;
    s.send(&user_with_uuid(NAP_PROMPT))?;
    s.until("the tool call", is_tool_use)?;
    // Give the shell time to start.
    std::thread::sleep(Duration::from_millis(1500));
    s.send(&user_with_uuid(STEER))?;
    s.result()?;
    s.settle(Duration::from_secs(6))
}

/// Sends a slow prompt and interrupts it once the reply is streaming.
fn interrupt_slow_reply(s: &mut Session, stub: &Stub) -> Result<(), String> {
    s.send(&InputMessage::user_text("[stub:slow] Take your time."))?;
    let start = Instant::now();
    while !stub.flags.slow_started.load(Ordering::SeqCst) {
        if start.elapsed() > Duration::from_secs(30) {
            return Err("the slow reply never started".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    interrupt(s)
}

/// Sends an interrupt and reads until both its answer and the turn's result
/// have arrived, in whatever order.
fn interrupt(s: &mut Session) -> Result<(), String> {
    s.send(&InputMessage::control(
        "interrupt-1",
        ControlRequestBody::Interrupt(Interrupt::default()),
    ))?;
    let mut answered = false;
    let mut ended = false;
    while !(answered && ended) {
        match s.next()? {
            Some(m) if answers(&m, "interrupt-1") => answered = true,
            Some(OutputMessage::Result(_)) => ended = true,
            Some(_) => {}
            None => return Err("output ended before the interrupt settled".into()),
        }
    }
    Ok(())
}

/// Registers a PreToolUse hook for Bash, asks for a Bash call and answers
/// the hook with `decision`.
fn hook(s: &mut Session, decision: HookPermissionDecision) -> Result<(), String> {
    let mut init = Initialize::default();
    init.extra.insert(
        "hooks".into(),
        json!({"PreToolUse": [{"matcher": "Bash", "hookCallbackIds": ["gate"]}]}),
    );
    s.send(&InputMessage::control(
        "init",
        ControlRequestBody::Initialize(init),
    ))?;
    s.until("the initialize response", |m| answers(m, "init"))?;
    s.send(&InputMessage::user_text("[stub:tool] Run the probe."))?;
    let m = s.until("hook_callback", |m| {
        matches!(m, OutputMessage::ControlRequest(r)
            if matches!(r.request, ControlRequestBody::HookCallback(_)))
    })?;
    let OutputMessage::ControlRequest(req) = m else {
        unreachable!()
    };
    let reason = match decision {
        HookPermissionDecision::Deny => Some("denied by the fixture host's hook".to_string()),
        _ => None,
    };
    s.send(&InputMessage::ControlResponse(ControlResponse::hook(
        &req.request_id,
        &HookOutput::pre_tool_use(decision, reason),
    )))?;
    s.result()?;
    Ok(())
}

fn permission(s: &mut Session, allow: bool) -> Result<(), String> {
    s.initialize()?;
    s.send(&InputMessage::user_text("[stub:tool] Run the probe."))?;
    let m = s.until("can_use_tool", |m| {
        matches!(m, OutputMessage::ControlRequest(r)
            if matches!(r.request, ControlRequestBody::CanUseTool(_)))
    })?;
    let OutputMessage::ControlRequest(req) = m else {
        unreachable!()
    };
    let ControlRequestBody::CanUseTool(ask) = &req.request else {
        unreachable!()
    };
    let answer = if allow {
        PermissionResult::Allow(Allow {
            updated_input: Some(ask.input.clone()),
            ..Allow::default()
        })
    } else {
        PermissionResult::Deny(Deny {
            message: "denied by the fixture host".into(),
            interrupt: None,
            extra: Extra::new(),
        })
    };
    s.send(&InputMessage::ControlResponse(ControlResponse::permission(
        &req.request_id,
        &answer,
    )))?;
    s.result()?;
    Ok(())
}

// --------------------------------------------------------------- redaction

/// Replaces run-specific and identifying values with numbered placeholders,
/// one table per scenario so stdin and stdout agree.
#[derive(Default)]
struct Redactor {
    roots: Vec<(String, &'static str)>,
    seen: HashMap<String, String>,
    counts: HashMap<&'static str, usize>,
}

impl Redactor {
    /// Redacts one line. In a line that is JSON, identifiers are replaced
    /// only inside strings, so a number whose digits look like one (a cost
    /// with 16 decimals, say) is left alone. Other lines (stderr, the broken
    /// input line) are redacted throughout.
    fn line(&mut self, line: &str) -> String {
        let mut s = line.to_string();
        for (root, with) in &self.roots {
            s = s.replace(root.as_str(), with);
        }
        let json = serde_json::from_str::<Value>(&s).is_ok();
        let mut in_string = !json;
        let mut out = String::with_capacity(s.len());
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if json && b[i] == b'"' {
                in_string = !in_string;
            } else if json && in_string && b[i] == b'\\' {
                // An escape: copy it and the escaped character as they are.
                out.push('\\');
                i += 1;
                if let Some(ch) = s[i..].chars().next() {
                    out.push(ch);
                    i += ch.len_utf8();
                }
                continue;
            }
            if let Some((len, kind)) = in_string.then(|| id_at(b, i)).flatten() {
                let id = &s[i..i + len];
                let ph = match self.seen.get(id) {
                    Some(p) => p.clone(),
                    None => {
                        let c = self.counts.entry(kind).or_insert(0);
                        *c += 1;
                        let p = format!("@{kind}:{}@", *c);
                        self.seen.insert(id.to_string(), p.clone());
                        p
                    }
                };
                out.push_str(&ph);
                i += len;
            } else {
                let ch = s[i..].chars().next().expect("in bounds");
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out
    }
}

/// A UUID, or a run of exactly 16 or 32 hex digits, starting at `i` and not
/// preceded by a hex digit.
fn id_at(b: &[u8], i: usize) -> Option<(usize, &'static str)> {
    let hex = |j: usize| b.get(j).is_some_and(u8::is_ascii_hexdigit);
    if i > 0 && hex(i - 1) {
        return None;
    }
    let run = |from: usize| (from..).take_while(|&j| hex(j)).count();
    let groups = [8, 4, 4, 4, 12];
    let mut j = i;
    let mut uuid = true;
    for (k, g) in groups.iter().enumerate() {
        if run(j) != *g {
            uuid = false;
            break;
        }
        j += g;
        if k < 4 {
            if b.get(j) != Some(&b'-') {
                uuid = false;
                break;
            }
            j += 1;
        }
    }
    if uuid {
        return Some((36, "uuid"));
    }
    match run(i) {
        16 => Some((16, "hex16")),
        32 => Some((32, "hex32")),
        _ => None,
    }
}

// --------------------------------------------------------------------- main

/// At most `n` characters of `s`.
fn truncate(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn main() {
    std::process::exit(run());
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(claude), Some(work), Some(out)) = (
        arg(&args, "--claude"),
        arg(&args, "--work"),
        arg(&args, "--out"),
    ) else {
        eprintln!("usage: capture --claude PATH --work DIR --out DIR [--real-model] [SCENARIO...]");
        return 2;
    };
    let only: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            !a.starts_with("--")
                && (*i == 0 || !args[i - 1].starts_with("--") || args[i - 1] == "--real-model")
        })
        .map(|(_, a)| a)
        .collect();
    let real = args.iter().any(|a| a == "--real-model");
    if real {
        // Only the steer scenarios make sense against a real model: the
        // others rely on what the stub does.
        if only.is_empty() || only.iter().any(|o| !o.starts_with("steer_")) {
            eprintln!("refusing: --real-model needs steer scenarios, named one by one");
            return 2;
        }
        if let Some(v) = REDIRECTS.iter().find(|v| std::env::var_os(v).is_some()) {
            eprintln!(
                "refusing: {v} is set, so the model would not be reached on this shell's login"
            );
            return 2;
        }
    }
    let known: Vec<&str> = scenarios().iter().map(|s| s.name).collect();
    if let Some(bad) = only.iter().find(|o| !known.contains(&o.as_str())) {
        eprintln!("unknown scenario {bad:?}; known: {}", known.join(", "));
        return 2;
    }
    let claude = match fs::canonicalize(&claude) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{claude}: {e}");
            return 2;
        }
    };
    let version = Command::new(&claude)
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if !version.starts_with(CLAUDE_CODE_VERSION) {
        eprintln!("claude reports {version:?}; these fixtures are pinned to {CLAUDE_CODE_VERSION}");
        return 2;
    }
    if let Err(e) = fs::create_dir_all(&work) {
        eprintln!("{work}: {e}");
        return 2;
    }
    let work = fs::canonicalize(&work).expect("canonical work directory");
    let out = PathBuf::from(out);
    let stub = Stub::start(real);
    let mut failed = 0;
    for sc in scenarios() {
        if !only.is_empty() && !only.iter().any(|o| o.as_str() == sc.name) {
            continue;
        }
        stub.reset();
        let dir = work.join(sc.name);
        let _ = fs::remove_dir_all(&dir);
        let mut s = Session::start(&claude, &dir, &stub, sc.args);
        let driven = (sc.drive)(&mut s, &stub);
        let refused = driven.as_ref().is_err_and(|e| e.starts_with("refusing:"));
        let f = if refused { s.abort() } else { s.finish() };
        let problem = driven.err().or(f.error.clone());
        println!(
            "{:<30} exit {:?}, {} in, {} out{}",
            sc.name,
            f.exit,
            f.stdin.len(),
            f.stdout.len(),
            problem
                .as_ref()
                .map(|p| format!(" FAILED: {p}"))
                .unwrap_or_default()
        );
        let mut red = Redactor::default();
        let dir_text = dir.display().to_string();
        // Claude Code names a project's transcript folder after its path with
        // every character other than a letter or digit replaced by '-'.
        let mangled: String = dir_text
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let mut roots = vec![(dir_text.clone(), "/fixture"), (mangled, "-fixture")];
        if let Some(p) = dir_text.strip_prefix("/private") {
            roots.push((p.to_string(), "/fixture"));
        }
        let bin = claude.parent().map(|p| p.display().to_string());
        if let Some(b) = bin {
            roots.push((b, "/claude-bin"));
        }
        if stub.real {
            // A real run keeps the owner's home and configuration, so their
            // paths are in the output. The configuration directory first:
            // it is usually inside the home directory.
            for (var, with, mangled_with) in [
                ("CLAUDE_CONFIG_DIR", "/owner-config", "-owner-config"),
                ("HOME", "/owner-home", "-owner-home"),
            ] {
                let Some(v) = std::env::var(var).ok().filter(|v| v.len() > 1) else {
                    continue;
                };
                let m: String = v
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect();
                roots.push((v, with));
                roots.push((m, mangled_with));
            }
        }
        red.roots = roots;
        if problem.as_ref().is_some_and(|p| p.starts_with("refusing:")) {
            println!("STOP: no further scenario is run");
            return 3;
        }
        if problem.is_some() {
            failed += 1;
            // The session's own lines, to see where it stopped. They are
            // redacted like a fixture's, because a real run's lines name
            // the owner's directories.
            for l in f.stderr.lines() {
                eprintln!("--- {} stderr: {}", sc.name, red.line(l));
            }
            for l in &f.stdout {
                eprintln!("--- {} stdout: {}", sc.name, truncate(&red.line(l), 600));
            }
            continue;
        }
        let requests = (sc.name.starts_with("steer_") && !stub.real).then(|| {
            stub.flags
                .requests
                .lock()
                .map(|r| r.clone())
                .unwrap_or_default()
        });
        let target = out.join(sc.name);
        if let Err(e) = write_fixture(&target, &f, &mut red, sc.about, requests) {
            eprintln!("{}: {e}", target.display());
            failed += 1;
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
    f: &Finished,
    red: &mut Redactor,
    about: &str,
    requests: Option<Vec<Value>>,
) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut lines =
        |v: &[String]| -> String { v.iter().map(|l| red.line(l) + "\n").collect::<String>() };
    // stdout first: the CLI's ids get the lowest placeholder numbers, and the
    // host's echoes of them reuse those.
    let stdout = lines(&f.stdout);
    let stdin = lines(&f.stdin);
    fs::write(dir.join("stdout.jsonl"), stdout)?;
    fs::write(dir.join("stdin.jsonl"), stdin)?;
    let stderr: Vec<String> = f.stderr.lines().map(|l| red.line(l)).collect();
    let mut meta = json!({
        "claude_code_version": CLAUDE_CODE_VERSION,
        "scenario": about,
        "exit_code": f.exit,
        "stderr": stderr,
    });
    if let Some(requests) = requests {
        // Redacted like every other line of the fixture.
        let lines: Vec<Value> = requests
            .iter()
            .map(|r| serde_json::from_str(&red.line(&r.to_string())).unwrap_or(Value::Null))
            .collect();
        meta["model_requests"] = json!(lines);
    }
    fs::write(
        dir.join("scenario.json"),
        serde_json::to_string_pretty(&meta).expect("json") + "\n",
    )
}

#[cfg(test)]
mod tests {
    use super::Redactor;

    #[test]
    fn identifiers_are_redacted_in_strings_only() {
        // Built at run time: the public-safety check refuses literal ids.
        let uuid = format!("{:08x}-1111-4222-8333-{:012x}", 0xabcd_ef12_u32, 0x1234_u64);
        let digits = format!("{:016}", 1_050_000_000_000_001_u64);
        let mut r = Redactor::default();
        let line = format!(r#"{{"cost":0.{digits},"n":{digits},"id":"{uuid}","s":"a\"{uuid}"}}"#);
        let out = r.line(&line);
        assert_eq!(
            out,
            format!(r#"{{"cost":0.{digits},"n":{digits},"id":"@uuid:1@","s":"a\"@uuid:1@"}}"#)
        );
        assert!(serde_json::from_str::<serde_json::Value>(&out).is_ok());
        // Plain text, such as stderr, is redacted throughout.
        assert_eq!(
            r.line(&format!("failed: {uuid} {digits}")),
            "failed: @uuid:1@ @hex16:1@"
        );
    }
}
