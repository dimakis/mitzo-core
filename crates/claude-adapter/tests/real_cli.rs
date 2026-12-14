//! Real-CLI rows: Claude Code 2.1.322 itself, driven by the adapter, run as a
//! contained session by the session harness, behind the relay and a stub
//! model. **No model is called**: the relay's only upstream is the harness's
//! stub, which answers from the markers below.
//!
//! These rows need what CI does not have: a Claude Code 2.1.322 binary in
//! `MITZO_CLAUDE_BIN`, and an unsandboxed macOS process (Seatbelt refuses a
//! nested profile). Without the binary they print SKIP, in CI as well; with
//! it, a sandboxed process fails rather than skips. Run them from a terminal
//! with `crates/claude-adapter/scripts/real-cli.sh`.
//!
//! Rows:
//! - a turn through the relay, then end of input, exit and quiescence;
//! - an interrupt while a `Bash` call runs: the call is reported uncertain,
//!   the turn interrupted, and the same process runs the next prompt;
//! - a steer while a `Bash` call runs: the steer reaches the model, and the
//!   row reports whether Claude Code folded it into the turn or started
//!   another.
//!
//! Stub markers, read from the last user text of each request: `[stub:sleep]`
//! asks for `sleep 20` (2.1.322 refuses a leading sleep of 25 seconds or
//! more), `[stub:steer]` for `sleep 3`; after a tool result the
//! stub answers `stub-saw-steer` if any request text holds `STEER-MARKER`,
//! else `stub-tool-done`; anything else gets `stub-reply-ok`.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("SKIP: the real-CLI rows run only on macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(mac::run());
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use mitzo_claude_adapter::{
        Adapter, Config, Containment, Event, HarnessStart, Lifecycle, ProcessExit, RequestId,
        ToolOutcome, Transport, TurnOrigin, TurnOutcome, UserContent, claude_argv,
    };
    use mitzo_claude_protocol::control::Initialize;
    use mitzo_containment::macos::self_is_sandboxed;
    use mitzo_relay::{RequestPolicy, policy};
    use mitzo_session_harness::{Responder, SessionSpec, StubResponse, UpstreamRequest};
    use serde_json::{Value, json};

    const MODEL: &str = "claude-haiku-5-5";
    const STEER: &str = "STEER-MARKER";
    const ROW: Duration = Duration::from_secs(90);
    /// The command the interrupt row's tool is still running when the
    /// interrupt lands. Claude Code 2.1.322 refuses, before running it, a
    /// Bash command whose first part is `sleep N` with N of 25 or more,
    /// alone or chained (`Blocked: sleep 30 followed by: ...`), so the sleep
    /// stays under 25 seconds. This is the form the codec's
    /// `interrupt_running_tool` capture ran.
    const LONG_COMMAND: &str = "sleep 20 && echo slept";
    /// The 2.1.322 threshold, in seconds, above which a leading `sleep` is
    /// refused.
    const SLEEP_GUARD_SECS: f64 = 25.0;

    /// Whether 2.1.322's sleep guard would refuse `command`: its first part,
    /// up to `&&`, `||`, `;` or `|`, is `sleep N` with N at the threshold or
    /// above.
    fn sleep_guard_refuses(command: &str) -> bool {
        let first = command.split(['&', '|', ';']).next().unwrap_or("").trim();
        let mut words = first.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some("sleep"), Some(n), None) => n.parse::<f64>().is_ok_and(|n| n >= SLEEP_GUARD_SECS),
            _ => false,
        }
    }

    type Outcome = Result<String, String>;

    // ------------------------------------------------------------ stub model

    /// One server-sent event.
    fn sse(name: &str, data: &Value) -> String {
        format!("event: {name}\ndata: {data}\n\n")
    }

    /// What the stub answers: text, or one `Bash` call running a command.
    #[derive(Clone, Debug, PartialEq)]
    enum Reply {
        Text(&'static str),
        Bash(&'static str),
    }

    /// The reply's single content block, whole.
    fn block(r: &Reply) -> Value {
        match r {
            Reply::Text(t) => json!({"type": "text", "text": t}),
            Reply::Bash(cmd) => json!({"type": "tool_use", "id": "toolu_stub_1", "name": "Bash",
                "input": {"command": cmd, "description": "Wait"}}),
        }
    }

    fn stop_reason(r: &Reply) -> &'static str {
        match r {
            Reply::Text(_) => "end_turn",
            Reply::Bash(_) => "tool_use",
        }
    }

    /// A non-streamed Messages API response carrying `r`.
    fn whole(model: &str, r: &Reply) -> StubResponse {
        StubResponse::json(
            200,
            json!({"id": "msg_stub", "type": "message", "role": "assistant", "model": model,
                "content": [block(r)], "stop_reason": stop_reason(r), "stop_sequence": null,
                "usage": {"input_tokens": 10, "output_tokens": 5}})
            .to_string(),
        )
    }

    /// A streamed Messages API response carrying `r`, framed as the codec's
    /// capture stub frames it (the fixtures were recorded against that).
    fn streamed(model: &str, r: &Reply) -> StubResponse {
        let (block, delta, stop) = match r {
            Reply::Bash(_) => {
                let whole = block(r);
                let mut start = whole.clone();
                start["input"] = json!({});
                (
                    start,
                    json!({"type": "input_json_delta",
                        "partial_json": whole["input"].to_string()}),
                    stop_reason(r),
                )
            }
            Reply::Text(t) => (
                json!({"type": "text", "text": ""}),
                json!({"type": "text_delta", "text": t}),
                stop_reason(r),
            ),
        };
        let mut body = String::new();
        body += &sse(
            "message_start",
            &json!({"type": "message_start", "message": {
            "id": "msg_stub", "type": "message", "role": "assistant", "model": model,
            "content": [], "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 10, "output_tokens": 1}}}),
        );
        body += &sse(
            "content_block_start",
            &json!({"type": "content_block_start", "index": 0,
            "content_block": block}),
        );
        body += &sse(
            "content_block_delta",
            &json!({"type": "content_block_delta", "index": 0,
            "delta": delta}),
        );
        body += &sse(
            "content_block_stop",
            &json!({"type": "content_block_stop", "index": 0}),
        );
        body += &sse(
            "message_delta",
            &json!({"type": "message_delta",
            "delta": {"stop_reason": stop, "stop_sequence": null},
            "usage": {"output_tokens": 5}}),
        );
        body += &sse("message_stop", &json!({"type": "message_stop"}));
        StubResponse {
            status: 200,
            content_type: "text/event-stream".into(),
            body: body.into_bytes(),
            pause: None,
        }
    }

    /// The text of the last message with role `user` (as the codec's capture
    /// stub reads it), and whether it carries a tool result.
    fn last_user(body: &Value) -> (String, bool) {
        let Some(m) = body["messages"]
            .as_array()
            .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
        else {
            return (String::new(), false);
        };
        match &m["content"] {
            Value::String(s) => (s.clone(), false),
            Value::Array(blocks) => {
                let text = blocks
                    .iter()
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let result = blocks.iter().any(|b| b["type"] == "tool_result");
                (text, result)
            }
            _ => (String::new(), false),
        }
    }

    /// What the stub saw and answered, shared with the rows.
    #[derive(Default)]
    struct Stub {
        saw_steer: AtomicBool,
        /// One line per request: what came in and what went back.
        log: Mutex<Vec<String>>,
    }

    impl Stub {
        fn log(&self) -> String {
            let log = self.log.lock().map(|l| l.clone()).unwrap_or_default();
            format!(
                "stub saw {} request(s):\n    {}",
                log.len(),
                log.join("\n    ")
            )
        }
    }

    /// The reply to one Messages request body.
    fn decide(stub: &Stub, body: &Value, raw: &[u8]) -> Reply {
        if String::from_utf8_lossy(raw).contains(STEER) {
            stub.saw_steer.store(true, Ordering::SeqCst);
        }
        let (text, after_tool) = last_user(body);
        if after_tool {
            if stub.saw_steer.load(Ordering::SeqCst) {
                Reply::Text("stub-saw-steer")
            } else {
                Reply::Text("stub-tool-done")
            }
        } else if text.contains("[stub:sleep]") {
            Reply::Bash(LONG_COMMAND)
        } else if text.contains("[stub:steer]") {
            Reply::Bash("sleep 3 && echo done")
        } else if text.contains(STEER) {
            Reply::Text("stub-saw-steer")
        } else {
            Reply::Text("stub-reply-ok")
        }
    }

    /// The text of `s` up to `n` characters, on one line.
    fn clip(s: &str, n: usize) -> String {
        let one: String = s.chars().map(|c| if c == '\n' { ' ' } else { c }).collect();
        if one.chars().count() > n {
            format!("{}…", one.chars().take(n).collect::<String>())
        } else {
            one
        }
    }

    fn respond(stub: &Stub, req: &UpstreamRequest) -> StubResponse {
        let (resp, summary) = if req.path() == "/v1/messages/count_tokens" {
            (
                StubResponse::json(200, r#"{"input_tokens":10}"#),
                "count_tokens -> 200".to_string(),
            )
        } else if req.path() != "/v1/messages" {
            (
                StubResponse::json(
                    404,
                    r#"{"type":"error","error":{"type":"not_found_error","message":"stub"}}"#,
                ),
                format!("{} -> 404", req.path()),
            )
        } else {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
            let model = body["model"].as_str().unwrap_or(MODEL).to_string();
            let stream = body["stream"] == Value::Bool(true);
            let reply = decide(stub, &body, &req.body);
            let (text, after_tool) = last_user(&body);
            let tools = body["tools"]
                .as_array()
                .map(|t| {
                    t.iter()
                        .filter_map(|t| t["name"].as_str())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let summary = format!(
                "messages model={model} stream={stream} parsed={} n_messages={} tools={tools:?} \
                 last_user(tool_result={after_tool})={:?} -> {reply:?}",
                !body.is_null(),
                body["messages"].as_array().map_or(0, Vec::len),
                clip(&text, 300),
            );
            let resp = if stream {
                streamed(&model, &reply)
            } else {
                whole(&model, &reply)
            };
            (resp, summary)
        };
        if let Ok(mut l) = stub.log.lock() {
            let n = l.len() + 1;
            l.push(format!("#{n} {summary}"));
        }
        resp
    }

    fn responder(stub: Arc<Stub>) -> Responder {
        Arc::new(move |req: &UpstreamRequest| respond(&stub, req))
    }

    /// The stub's own checks, run everywhere (CI included): a tool reply is
    /// a tool call whether or not the request streams, and the marker is
    /// found in the last user message whatever follows it.
    fn stub_self_check() -> Outcome {
        let stub = Stub::default();
        let req = |body: Value| UpstreamRequest {
            method: "POST".into(),
            target: "/v1/messages?beta=true".into(),
            headers: vec![],
            body: body.to_string().into_bytes(),
        };
        let prompt = json!([
            {"type": "text", "text": "<system-reminder>context</system-reminder>"},
            {"type": "text", "text": "[stub:sleep] Wait a while."}
        ]);
        for stream in [false, true] {
            let r = respond(
                &stub,
                &req(json!({"model": MODEL, "stream": stream, "messages": [
                    {"role": "user", "content": prompt.clone()},
                    // A trailing non-user message must not hide the prompt.
                    {"role": "assistant", "content": [{"type": "text", "text": ""}]},
                ]})),
            );
            let text = String::from_utf8_lossy(&r.body).into_owned();
            if !(text.contains("tool_use") && text.contains("sleep 20")) {
                return Err(format!("stream={stream}: no Bash call in {text}"));
            }
        }
        // The stub's commands must be ones 2.1.322 runs: a refused command
        // runs nothing, so there is nothing for the interrupt to land on.
        for refused in ["sleep 30", "sleep 25 && echo x", "sleep 30;echo x"] {
            if !sleep_guard_refuses(refused) {
                return Err(format!("the sleep-guard model accepts {refused:?}"));
            }
        }
        for command in [LONG_COMMAND, "sleep 3 && echo done"] {
            if sleep_guard_refuses(command) {
                return Err(format!("2.1.322 would refuse the stub's {command:?}"));
            }
        }
        let r = respond(
            &stub,
            &req(json!({"model": MODEL, "stream": false, "messages": [
                {"role": "user", "content": "[stub:sleep] Wait."},
                {"role": "assistant", "content": [block(&Reply::Bash("x"))]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_stub_1", "content": "ok"}]},
            ]})),
        );
        if !String::from_utf8_lossy(&r.body).contains("stub-tool-done") {
            return Err("a tool result did not get the closing text".into());
        }
        Ok(stub.log())
    }

    // -------------------------------------------------------------- launch

    /// The gate: `MITZO_CONTAINMENT_GATE`, or next to the test's `deps/`.
    fn gate() -> Result<PathBuf, String> {
        if let Some(p) = std::env::var_os("MITZO_CONTAINMENT_GATE") {
            return Ok(PathBuf::from(p));
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let p = exe
            .parent()
            .and_then(Path::parent)
            .map(|d| d.join("mitzo-containment-gate"))
            .ok_or("no target directory")?;
        if p.exists() {
            Ok(p)
        } else {
            Err(format!(
                "{} not built; run `cargo build -p mitzo-containment --bins`",
                p.display()
            ))
        }
    }

    /// How to start Claude Code: the program and arguments before the
    /// protocol's, the directories it executes from and reads, and `PATH`.
    struct Claude {
        prefix: Vec<String>,
        exec_roots: Vec<PathBuf>,
        read_roots: Vec<PathBuf>,
        path: String,
    }

    /// `MITZO_CLAUDE_BIN` resolved. A `node` script runs under `node`
    /// (`MITZO_NODE_BIN`, or the first on `PATH`), with its package
    /// directory as an exec and read root.
    fn claude(bin: &str) -> Result<Claude, String> {
        let real = std::fs::canonicalize(bin).map_err(|e| format!("{bin}: {e}"))?;
        let head = std::fs::read(&real).map_err(|e| e.to_string())?;
        let dir = real.parent().ok_or("no parent")?.to_path_buf();
        let script = head.starts_with(b"#!")
            && String::from_utf8_lossy(&head[..head.len().min(200)])
                .lines()
                .next()
                .is_some_and(|l| l.contains("node"));
        if !script {
            return Ok(Claude {
                prefix: vec![real.display().to_string()],
                exec_roots: vec![dir.clone()],
                read_roots: vec![dir],
                path: "/usr/bin:/bin".into(),
            });
        }
        let node = match std::env::var("MITZO_NODE_BIN") {
            Ok(n) => PathBuf::from(n),
            Err(_) => std::env::var("PATH")
                .unwrap_or_default()
                .split(':')
                .map(|d| Path::new(d).join("node"))
                .find(|p| p.exists())
                .ok_or("no node on PATH; set MITZO_NODE_BIN")?,
        };
        let node = std::fs::canonicalize(&node).map_err(|e| e.to_string())?;
        let node_dir = node.parent().ok_or("no parent")?.to_path_buf();
        Ok(Claude {
            prefix: vec![node.display().to_string(), real.display().to_string()],
            exec_roots: vec![node_dir.clone(), dir.clone()],
            read_roots: vec![dir],
            path: format!("{}:/usr/bin:/bin", node_dir.display()),
        })
    }

    fn start(
        root: &Path,
        gate: &Path,
        c: &Claude,
        name: &str,
        stub: Arc<Stub>,
    ) -> Result<Adapter, String> {
        let extra: Vec<String> = [
            "--model",
            MODEL,
            "--allowedTools",
            "Bash",
            "--strict-mcp-config",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let mut argv = claude_argv(&c.prefix[0], false, &[]);
        // claude_argv puts the program first; a node script goes after node.
        argv.splice(1..1, c.prefix[1..].iter().cloned());
        argv.extend(extra);
        let policy = RequestPolicy::new(&[MODEL]).apply(&policy::CLAUDE_CODE_2_1_322);
        let mut spec = SessionSpec::new(name, argv, root, gate, policy, responder(stub));
        spec.exec_roots.extend(c.exec_roots.iter().cloned());
        spec.read_roots.extend(c.read_roots.iter().cloned());
        spec.env = vec![
            ("PATH".into(), c.path.clone()),
            ("DISABLE_AUTOUPDATER".into(), "1".into()),
            (
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
                "1".into(),
            ),
            ("DISABLE_TELEMETRY".into(), "1".into()),
            ("DISABLE_ERROR_REPORTING".into(), "1".into()),
        ];
        spec.budget = 64;
        spec.ready_timeout = Duration::from_secs(30);
        match Transport::harness(spec).map_err(|e| format!("not launched: {e}"))? {
            HarnessStart::Running(t) => {
                let mut a = Adapter::new(t, Config::default());
                a.initialize(RequestId::new("init").unwrap(), Initialize::default())
                    .map_err(|e| format!("initialize: {e}"))?;
                until(&mut a, |e| matches!(e, Event::Ready { .. }))?;
                Ok(a)
            }
            HarnessStart::LaunchFailed(r) => Err(format!("launch failed: {:?}", r.end)),
        }
    }

    /// Events up to the first that matches `stop`. Fails at once, rather
    /// than at the deadline, when a turn ends, the process exits or the
    /// protocol breaks before that.
    fn until(a: &mut Adapter, stop: impl Fn(&Event) -> bool) -> Result<Vec<Event>, String> {
        let deadline = Instant::now() + ROW;
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            if let Some(e) = a.next_event(Duration::from_millis(200)) {
                let done = stop(&e);
                let terminal = matches!(
                    e,
                    Event::TurnEnded { .. } | Event::Exited(_) | Event::ProtocolViolation(_)
                );
                seen.push(e);
                if done {
                    return Ok(seen);
                }
                if terminal {
                    return Err(format!(
                        "ended before the expected event; saw:\n    {}",
                        brief(&seen)
                    ));
                }
            } else if a.status().output_closed && a.status().exit.is_some() {
                break;
            }
        }
        Err(format!(
            "no matching event within {ROW:?}; saw:\n    {}",
            brief(&seen)
        ))
    }

    /// The events, one per line, with assistant content in full.
    fn brief(events: &[Event]) -> String {
        events
            .iter()
            .map(|e| match e {
                Event::Assistant { turn, message } => {
                    let blocks: Vec<String> = message
                        .message
                        .content
                        .iter()
                        .map(|b| b.to_value().to_string())
                        .collect();
                    format!(
                        "Assistant({turn:?}, model={}, error={:?}, stop_reason={:?}, content=[{}])",
                        message.message.model,
                        message.error,
                        message.message.stop_reason,
                        blocks.join(", ")
                    )
                }
                Event::TurnEnded {
                    outcome, result, ..
                } => format!(
                    "TurnEnded({outcome:?}, subtype={}, is_error={}, result={:?}, errors={:?})",
                    result.subtype, result.is_error, result.result, result.errors
                ),
                Event::ToolRequested { name, input, .. } => {
                    format!("ToolRequested({name}, {input})")
                }
                Event::ToolFinished {
                    outcome, result, ..
                } => {
                    format!(
                        "ToolFinished({outcome:?}, {})",
                        result
                            .content
                            .as_ref()
                            .map(|c| c.to_value().to_string())
                            .unwrap_or_default()
                    )
                }
                Event::SessionInit { turn, init } => format!(
                    "SessionInit({turn:?}, model={}, permissionMode={}, tools={:?})",
                    init.model, init.permission_mode, init.tools
                ),
                Event::Ready { .. } => "Ready".into(),
                other => format!("{other:?}"),
            })
            .collect::<Vec<_>>()
            .join("\n    ")
    }

    /// Runs one row with its own stub, adding the stub's request log to a
    /// failure.
    fn with_stub(f: impl FnOnce(Arc<Stub>) -> Outcome) -> Outcome {
        let stub = Arc::new(Stub::default());
        f(stub.clone()).map_err(|e| format!("{e}\n  {}", stub.log()))
    }

    fn ended(e: &Event) -> bool {
        matches!(e, Event::TurnEnded { .. })
    }

    fn outcome(events: &[Event]) -> Option<TurnOutcome> {
        events.iter().rev().find_map(|e| match e {
            Event::TurnEnded { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
    }

    /// Stop the adapter and require a quiesced session.
    fn stop_quiesced(mut a: Adapter) -> Result<String, String> {
        let s = a.stop().ok_or("already stopped")?;
        if s.containment != Containment::Quiesced {
            return Err(format!("not quiesced: {:?}", s.containment));
        }
        let forwarded = s.report.as_ref().map(|r| r.relay_forwarded).unwrap_or(0);
        Ok(format!(
            "exit {:?}, {forwarded} requests forwarded to the stub",
            s.exit
        ))
    }

    // ---------------------------------------------------------------- rows

    fn turn(root: &Path, gate: &Path, c: &Claude, stub: Arc<Stub>) -> Outcome {
        let mut a = start(root, gate, c, "real-turn", stub)?;
        a.submit(UserContent::text("Say hello."))
            .map_err(|e| e.to_string())?;
        let ev = until(&mut a, ended)?;
        if outcome(&ev) != Some(TurnOutcome::Completed) {
            return Err(format!("turn did not complete: {}", brief(&ev)));
        }
        if !format!("{ev:?}").contains("stub-reply-ok") {
            return Err(format!("no stub reply: {}", brief(&ev)));
        }
        a.close_input();
        let ev = until(&mut a, |e| matches!(e, Event::Exited(_)))?;
        if !ev.contains(&Event::Exited(ProcessExit::Code(0))) {
            return Err(format!("did not exit 0: {}", brief(&ev)));
        }
        stop_quiesced(a)
    }

    fn interrupt(root: &Path, gate: &Path, c: &Claude, stub: Arc<Stub>) -> Outcome {
        let mut a = start(root, gate, c, "real-interrupt", stub)?;
        a.submit(UserContent::text("[stub:sleep] Wait a while."))
            .map_err(|e| e.to_string())?;
        until(&mut a, |e| matches!(e, Event::ToolRequested { .. }))?;
        // Let the command start.
        std::thread::sleep(Duration::from_secs(2));
        a.interrupt(RequestId::new("interrupt-1").unwrap())
            .map_err(|e| e.to_string())?;
        let ev = until(&mut a, ended)?;
        let tools: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                Event::ToolFinished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            })
            .collect();
        if !matches!(&tools[..], [ToolOutcome::Uncertain(_)]) {
            // Say so when Claude Code refused the command before running it.
            let blocked = ev.iter().any(|e| {
                matches!(e, Event::ToolFinished { result, .. }
                    if serde_json::to_string(&result.content).is_ok_and(|t| t.contains("Blocked:")))
            });
            let why = if blocked {
                "Claude Code refused the command before it ran (Blocked:); "
            } else {
                ""
            };
            return Err(format!("tool not reported uncertain: {why}{}", brief(&ev)));
        }
        if outcome(&ev) != Some(TurnOutcome::Interrupted) {
            return Err(format!("turn not interrupted: {}", brief(&ev)));
        }
        if a.status().lifecycle() != Lifecycle::Ready {
            return Err(format!(
                "process not ready after the interrupt: {:?}",
                a.status()
            ));
        }
        a.submit(UserContent::text("Say hello."))
            .map_err(|e| e.to_string())?;
        let ev = until(&mut a, ended)?;
        if outcome(&ev) != Some(TurnOutcome::Completed) {
            return Err(format!("next prompt did not complete: {}", brief(&ev)));
        }
        Ok(format!(
            "uncertain tool, interrupted turn, next prompt ran; {}",
            stop_quiesced(a)?
        ))
    }

    fn steer(root: &Path, gate: &Path, c: &Claude, stub: Arc<Stub>) -> Outcome {
        let saw = stub.clone();
        let saw = &saw.saw_steer;
        let mut a = start(root, gate, c, "real-steer", stub.clone())?;
        let first = a
            .submit(UserContent::text("[stub:steer] Wait briefly."))
            .map_err(|e| e.to_string())?;
        until(&mut a, |e| matches!(e, Event::ToolRequested { .. }))?;
        a.steer(UserContent::text(format!("{STEER}: change course")))
            .map_err(|e| e.to_string())?;
        let mut ev = until(&mut a, ended)?;
        // Claude Code may run the steer as a turn of its own; wait for it.
        if !saw.load(Ordering::SeqCst) {
            ev.extend(until(&mut a, ended)?);
        }
        if !saw.load(Ordering::SeqCst) {
            return Err(format!("the steer never reached the model: {}", brief(&ev)));
        }
        let turns: Vec<_> = ev
            .iter()
            .filter_map(|e| match e {
                Event::TurnStarted { turn, origin } => Some((*turn, *origin)),
                _ => None,
            })
            .collect();
        let how = if turns.iter().all(|(t, _)| *t == first) {
            "folded into the running turn".to_string()
        } else {
            format!("Claude Code started another turn: {turns:?}")
        };
        if turns
            .iter()
            .skip(1)
            .any(|(_, o)| *o == TurnOrigin::Submitted)
        {
            return Err(format!("a second submitted turn appeared: {turns:?}"));
        }
        Ok(format!(
            "steer reached the model, {how}; {}\n  {}\n  events:\n    {}",
            stop_quiesced(a)?,
            stub.log(),
            brief(&ev)
        ))
    }

    // -------------------------------------------------------------- runner

    pub fn run() -> i32 {
        // The stub's own checks need no Claude Code, so CI runs them.
        match stub_self_check() {
            Ok(log) => println!("PASS stub self-check: {log}"),
            Err(e) => {
                println!("FAIL stub self-check: {e}");
                return 1;
            }
        }
        let Ok(bin) = std::env::var("MITZO_CLAUDE_BIN") else {
            println!(
                "SKIP real-CLI rows: MITZO_CLAUDE_BIN is not set. CI has no Claude Code; \
                 run crates/claude-adapter/scripts/real-cli.sh from a terminal."
            );
            return 0;
        };
        match self_is_sandboxed() {
            Ok(false) => {}
            other => {
                println!(
                    "FAIL real-CLI preconditions: this process cannot apply a profile (sandboxed: {other:?})"
                );
                return 1;
            }
        }
        let (gate, c) = match gate().and_then(|g| Ok((g, claude(&bin)?))) {
            Ok(x) => x,
            Err(e) => {
                println!("FAIL real-CLI preconditions: {e}");
                return 1;
            }
        };
        let root = std::env::temp_dir().join(format!("mitzo-real-cli-{}", std::process::id()));
        if let Err(e) = std::fs::create_dir_all(&root) {
            println!("FAIL: work root: {e}");
            return 1;
        }
        type Row<'a> = (&'a str, Box<dyn Fn() -> Outcome + 'a>);
        let rows: Vec<Row> = vec![
            (
                "REAL-CLI a turn through the relay",
                Box::new(|| with_stub(|s| turn(&root, &gate, &c, s))),
            ),
            (
                "REAL-CLI an interrupt mid-tool",
                Box::new(|| with_stub(|s| interrupt(&root, &gate, &c, s))),
            ),
            (
                "REAL-CLI a steer mid-turn",
                Box::new(|| with_stub(|s| steer(&root, &gate, &c, s))),
            ),
        ];
        let mut failed = 0;
        for (name, f) in &rows {
            let t = Instant::now();
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err("panicked".into()));
            match &out {
                Ok(s) => println!("PASS {name} ({:.1}s): {s}", t.elapsed().as_secs_f32()),
                Err(s) => {
                    failed += 1;
                    println!("FAIL {name} ({:.1}s): {s}", t.elapsed().as_secs_f32());
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        if failed > 0 {
            println!("real-CLI rows: {failed} of {} failed", rows.len());
            1
        } else {
            println!("real-CLI rows: all {} passed", rows.len());
            0
        }
    }
}
