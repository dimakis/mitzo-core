//! A scripted stand-in for Claude Code 2.1.322 in stdio stream-json mode.
//!
//! It speaks the protocol as the codec's fixtures recorded it, so the adapter
//! can be tested over real pipes without Claude Code or a model. It is not
//! Claude Code: what it does is chosen by markers in each prompt.
//!
//! | Prompt contains | The turn |
//! |---|---|
//! | (nothing below) | one text reply, `fake-reply: <prompt>` |
//! | `[fake:tool]` | one `Bash` call that succeeds at once, then `fake-tool-done` |
//! | `[fake:sleep:MS]` | one `Bash` call that runs for MS milliseconds |
//! | `[fake:fail]` | a failed model request: a synthetic assistant message with `error`, then a `success` result with `is_error` |
//! | `[fake:retry]` | a `system/api_retry`, then a text reply |
//! | `[fake:compact]` | a `system/compact_boundary` (the Agent SDK's shape; not recorded from 2.1.322), then a text reply |
//! | `[fake:garbage]` | a line that is not JSON on standard output, then a text reply |
//! | `[fake:exit:N]` | exits with code N mid-turn |
//! | `[fake:then-exit:N]` | a text reply and its result, then exits with code N at once |
//! | `[fake:hang]` | never answers the turn, and outlives end of input by `HANG_LINGER` |
//!
//! Before a tool runs it calls the first `PreToolUse` hook registered in
//! `initialize`, then asks `can_use_tool` when started with
//! `--permission-prompt-tool stdio`; a deny from either refuses the call. As
//! 2.1.322 does: an interrupt ends the turn with `error_during_execution`
//! and the process takes the next prompt; a pending `can_use_tool` is
//! withdrawn with `control_cancel_request`; a running call's result says it
//! may have run in part or in full; a line on standard input that is not
//! JSON ends the process with code 1; at end of input the exit code is 1
//! when the last turn ended in an error, else 0.
//!
//! Steering is modelled, not recorded: a prompt that arrives while a tool
//! runs is shown to the "model" when the call finishes, whose reply is then
//! `fake-steered: <prompt>`, in the same turn. A prompt that arrives at any
//! other time waits for the next turn. The real-CLI rows check what Claude
//! Code itself does.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use mitzo_claude_protocol::content::{ContentBlock, MessageContent};
use mitzo_claude_protocol::control::{
    ControlRequestBody, ControlResponseBody, HookOutput, HookPermissionDecision,
    HookSpecificOutput, PermissionResult,
};
use mitzo_claude_protocol::{InputMessage, decode_input};
use serde_json::{Value, json};

const MODEL: &str = "fake-model";
/// How long a hung turn outlives the end of its input: well beyond the
/// adapter's five-second reap bound, so a stop always ends it by kill.
const HANG_LINGER: Duration = Duration::from_secs(30);
const SESSION: &str = "fake-session";
const PARTIAL: &str = "The user doesn't want to proceed with this tool use. Correction to the text \
    above: this call was stopped while running, not refused before it ran. It may have run in \
    part or in full, and its changes may have been written.";
const REJECTED: &str = "The user doesn't want to proceed with this tool use. The tool use was \
    rejected.";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let perms = args
        .windows(2)
        .any(|w| w[0] == "--permission-prompt-tool" && w[1] == "stdio");
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if tx.send(line.ok()).is_err() {
                return;
            }
        }
        let _ = tx.send(None);
    });
    let mut fake = Fake {
        rx,
        perms,
        hooks: Vec::new(),
        n: 0,
        queued: VecDeque::new(),
        interrupted: false,
        last_error: false,
    };
    fake.run();
}

struct Fake {
    rx: Receiver<Option<String>>,
    perms: bool,
    /// `PreToolUse` callback ids from `initialize`.
    hooks: Vec<String>,
    n: u64,
    /// Prompts waiting for a turn, with their uuids.
    queued: VecDeque<(String, Option<String>)>,
    /// The running turn was interrupted.
    interrupted: bool,
    last_error: bool,
}

#[expect(
    clippy::large_enum_variant,
    reason = "one value at a time, matched at once; boxing only obscures the matches"
)]
enum Input {
    Msg(InputMessage),
    Eof,
    Timeout,
}

/// What a turn waits for.
enum Waited {
    Answer(ControlResponseBody),
    Interrupted,
    Elapsed,
}

fn emit(v: &Value) {
    let mut out = std::io::stdout().lock();
    // A closed output means the host is gone; there is no one to tell.
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

fn text_of(c: &MessageContent) -> String {
    match c {
        MessageContent::Text(s) => s.clone(),
        MessageContent::Blocks(bs) => bs
            .iter()
            .filter_map(|b| match b {
                ContentBlock::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

impl Fake {
    fn id(&mut self, what: &str) -> String {
        self.n += 1;
        format!("fake-{what}-{}", self.n)
    }

    fn run(&mut self) -> ! {
        loop {
            // 2.1.322 reports a prompt sent with a `uuid` through
            // `command_lifecycle` (the captures' `steer_*` scenarios):
            // queued when it arrives, started when its turn begins (before
            // the turn's `system/init`), completed after its result. A prompt
            // without one gets none (`plain`). A queued prompt was reported
            // queued when `common` took it.
            let (prompt, uuid) = match self.queued.pop_front() {
                Some(p) => p,
                None => match self.input(None) {
                    Input::Msg(InputMessage::User(u)) => {
                        if let Some(id) = &u.uuid {
                            self.lifecycle(id, "queued");
                        }
                        (text_of(&u.message.content), u.uuid)
                    }
                    Input::Msg(m) => {
                        self.common(m);
                        continue;
                    }
                    Input::Eof => std::process::exit(i32::from(self.last_error)),
                    Input::Timeout => continue,
                },
            };
            if let Some(u) = &uuid {
                self.lifecycle(u, "started");
            }
            self.turn(&prompt, uuid.clone());
            if let Some(u) = &uuid {
                self.lifecycle(u, "completed");
            }
        }
    }

    fn lifecycle(&mut self, command: &str, state: &str) {
        let u = self.id("uuid");
        emit(
            &json!({"type": "command_lifecycle", "command_uuid": command, "state": state,
            "uuid": u, "session_id": SESSION}),
        );
    }

    /// The next input line, waiting at most `limit` (forever with `None`).
    /// A line that is not a protocol message ends the process, as in 2.1.322.
    fn input(&mut self, limit: Option<Duration>) -> Input {
        let got = match limit {
            Some(l) => match self.rx.recv_timeout(l) {
                Ok(x) => x,
                Err(RecvTimeoutError::Timeout) => return Input::Timeout,
                Err(RecvTimeoutError::Disconnected) => None,
            },
            None => self.rx.recv().ok().flatten(),
        };
        let Some(line) = got else {
            return Input::Eof;
        };
        match decode_input(&line) {
            Ok(m) => Input::Msg(m),
            Err(e) => {
                eprintln!("Error parsing streaming input line: {e}");
                std::process::exit(1);
            }
        }
    }

    /// Handles a message outside a turn's own waits.
    fn common(&mut self, m: InputMessage) {
        match m {
            InputMessage::ControlRequest(r) => {
                let id = r.request_id;
                match r.request {
                    ControlRequestBody::Initialize(i) => {
                        self.hooks = i
                            .extra
                            .get("hooks")
                            .and_then(|h| h.get("PreToolUse"))
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(|m| m.get("hookCallbackIds")?.as_array().cloned())
                            .flatten()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect();
                        success(
                            &id,
                            json!({"commands": [], "pid": std::process::id(),
                                "hook_on_failure_supported": true}),
                        );
                    }
                    ControlRequestBody::Interrupt(_) => {
                        self.interrupted = true;
                        let queued: Vec<_> =
                            self.queued.iter().filter_map(|(_, u)| u.clone()).collect();
                        success(&id, json!({"still_queued": queued}));
                    }
                    ControlRequestBody::SetPermissionMode(s) => {
                        let mode = s.mode.as_str().to_string();
                        if [
                            "default",
                            "acceptEdits",
                            "bypassPermissions",
                            "plan",
                            "dontAsk",
                        ]
                        .contains(&mode.as_str())
                        {
                            success(&id, json!({"mode": mode}));
                            let uuid = self.id("uuid");
                            emit(
                                &json!({"type": "system", "subtype": "status", "status": null,
                                "permissionMode": mode, "uuid": uuid, "session_id": SESSION}),
                            );
                        } else {
                            error(&id, &format!("Invalid permission mode: {mode}"));
                        }
                    }
                    other => error(
                        &id,
                        &format!("Unsupported control request subtype: {:?}", other.subtype()),
                    ),
                }
            }
            InputMessage::User(u) => {
                if let Some(id) = &u.uuid {
                    self.lifecycle(id, "queued");
                }
                self.queued.push_back((text_of(&u.message.content), u.uuid));
            }
            // Answers to withdrawn requests, withdrawals, keep-alives.
            _ => {}
        }
    }

    /// Waits up to `limit` for the answer to request `id`, handling other
    /// input; an interrupt stops the wait.
    fn wait(&mut self, id: Option<&str>, limit: Duration) -> Waited {
        let deadline = Instant::now() + limit;
        loop {
            if self.interrupted {
                return Waited::Interrupted;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Waited::Elapsed;
            }
            match self.input(Some(left)) {
                Input::Msg(InputMessage::ControlResponse(r))
                    if Some(r.response.request_id()) == id =>
                {
                    return Waited::Answer(r.response);
                }
                Input::Msg(m) => self.common(m),
                // The host closed input mid-turn; the turn still finishes.
                Input::Eof => std::thread::sleep(left.min(Duration::from_millis(10))),
                Input::Timeout => {}
            }
        }
    }

    fn turn(&mut self, prompt: &str, uuid: Option<String>) {
        self.interrupted = false;
        emit(&self.init());
        if let Some(code) = marker_arg(prompt, "[fake:exit:") {
            std::process::exit(code.parse().unwrap_or(3));
        }
        if prompt.contains("[fake:hang]") {
            // A wedged CLI ignores the end of its input too, so closing
            // standard input must not end it: only a kill does (the
            // adapter's stop closes input, then kills). It still exits
            // HANG_LINGER after end of input, so a fake whose test died
            // without killing it cannot outlive that test indefinitely.
            while !matches!(self.input(None), Input::Eof) {}
            std::thread::sleep(HANG_LINGER);
            std::process::exit(0);
        }
        if prompt.contains("[fake:fail]") {
            let mut a = self.assistant(
                json!([{"type": "text",
                "text": "API Error: 400 fake failure"}]),
                "<synthetic>",
            );
            a["error"] = json!("invalid_request");
            emit(&a);
            return self.result("success", true, Some("API Error: 400 fake failure"), uuid);
        }
        if prompt.contains("[fake:retry]") {
            let u = self.id("uuid");
            emit(
                &json!({"type": "system", "subtype": "api_retry", "attempt": 1,
                "max_retries": 10, "retry_delay_ms": 1, "error_status": 529,
                "error": "overloaded", "session_id": SESSION, "uuid": u}),
            );
        }
        if prompt.contains("[fake:compact]") {
            let u = self.id("uuid");
            emit(&json!({"type": "system", "subtype": "compact_boundary",
                "session_id": SESSION, "uuid": u,
                "compact_metadata": {"trigger": "auto", "pre_tokens": 1000}}));
        }
        if prompt.contains("[fake:garbage]") {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "this line is not JSON");
            let _ = out.flush();
        }
        let sleep = marker_arg(prompt, "[fake:sleep:").map(|ms| ms.parse().unwrap_or(1000));
        if prompt.contains("[fake:tool]") || sleep.is_some() {
            return self.tool_turn(sleep.unwrap_or(0), uuid);
        }
        let reply = format!("fake-reply: {prompt}");
        emit(&self.assistant(json!([{"type": "text", "text": reply}]), MODEL));
        self.result("success", false, Some(&reply), uuid);
        if let Some(code) = marker_arg(prompt, "[fake:then-exit:") {
            // The turn's last lines are written; exit straight after them.
            std::process::exit(code.parse().unwrap_or(3));
        }
    }

    fn tool_turn(&mut self, run_ms: u64, uuid: Option<String>) {
        let tool = self.id("toolu");
        let input = json!({"command": "echo fake", "description": "fake"});
        emit(&self.assistant(
            json!([{"type": "tool_use", "id": tool, "name": "Bash", "input": input}]),
            MODEL,
        ));
        if let Some(cb) = self.hooks.first().cloned() {
            let req = self.id("req");
            emit(
                &json!({"type": "control_request", "request_id": req, "request": {
                "subtype": "hook_callback", "callback_id": cb, "tool_use_id": tool,
                "input": {"hook_event_name": "PreToolUse", "tool_name": "Bash",
                    "tool_input": input, "tool_use_id": tool}}}),
            );
            match self.wait(Some(&req), Duration::from_secs(600)) {
                Waited::Answer(ControlResponseBody::Success(s)) => {
                    if let Ok(HookOutput {
                        hook_specific_output: Some(HookSpecificOutput::PreToolUse(p)),
                        ..
                    }) = s.payload::<HookOutput>()
                        && p.permission_decision == Some(HookPermissionDecision::Deny)
                    {
                        let why = p.permission_decision_reason.unwrap_or_default();
                        return self.refused(
                            &tool,
                            &format!("PreToolUse:Bash hook error: {why}"),
                            uuid,
                        );
                    }
                }
                Waited::Answer(ControlResponseBody::Error(_)) => {}
                Waited::Interrupted | Waited::Elapsed => {
                    emit(&json!({"type": "control_cancel_request", "request_id": req}));
                    return self.interrupted_turn(&tool, REJECTED, uuid);
                }
            }
        }
        if self.perms {
            let req = self.id("req");
            emit(
                &json!({"type": "control_request", "request_id": req, "request": {
                "subtype": "can_use_tool", "tool_name": "Bash", "input": input,
                "tool_use_id": tool}}),
            );
            match self.wait(Some(&req), Duration::from_secs(600)) {
                Waited::Answer(ControlResponseBody::Success(s)) => {
                    if let Ok(PermissionResult::Deny(d)) =
                        PermissionResult::from_value(Value::Object(s.response.unwrap_or_default()))
                    {
                        return self.refused(&tool, &d.message, uuid);
                    }
                }
                Waited::Answer(ControlResponseBody::Error(e)) => {
                    return self.refused(&tool, &e.error, uuid);
                }
                Waited::Interrupted | Waited::Elapsed => {
                    emit(&json!({"type": "control_cancel_request", "request_id": req}));
                    return self.interrupted_turn(&tool, REJECTED, uuid);
                }
            }
        }
        // The call runs. Prompts that arrive meanwhile are steers.
        let before = self.queued.len();
        if let Waited::Interrupted = self.wait(None, Duration::from_millis(run_ms)) {
            return self.interrupted_turn(&tool, PARTIAL, uuid);
        }
        let taken: Vec<(String, Option<String>)> = self.queued.drain(before..).collect();
        self.tool_result(&tool, "fake-tool-ran", false);
        // A steer taken into the running turn is started and completed
        // inside it, before the turn's result (`steer_during_tool`).
        for id in taken.iter().filter_map(|(_, u)| u.as_deref()) {
            self.lifecycle(id, "started");
            self.lifecycle(id, "completed");
        }
        let steers: Vec<String> = taken.into_iter().map(|(t, _)| t).collect();
        let reply = if steers.is_empty() {
            "fake-tool-done".to_string()
        } else {
            format!("fake-steered: {}", steers.join(" | "))
        };
        emit(&self.assistant(json!([{"type": "text", "text": reply}]), MODEL));
        self.result("success", false, Some(&reply), uuid);
    }

    fn refused(&mut self, tool: &str, message: &str, uuid: Option<String>) {
        self.tool_result(tool, message, true);
        emit(&self.assistant(json!([{"type": "text", "text": "fake-tool-done"}]), MODEL));
        self.result("success", false, Some("fake-tool-done"), uuid);
    }

    fn interrupted_turn(&mut self, tool: &str, text: &str, uuid: Option<String>) {
        self.tool_result(tool, text, true);
        let u = self.id("uuid");
        emit(
            &json!({"type": "user", "message": {"role": "user", "content": [{"type": "text",
            "text": "[Request interrupted by user for tool use]"}]},
            "parent_tool_use_id": null, "session_id": SESSION, "uuid": u}),
        );
        self.result("error_during_execution", true, None, uuid);
    }

    fn tool_result(&mut self, tool: &str, content: &str, is_error: bool) {
        let u = self.id("uuid");
        emit(
            &json!({"type": "user", "message": {"role": "user", "content": [{
            "type": "tool_result", "tool_use_id": tool, "content": content,
            "is_error": is_error}]}, "parent_tool_use_id": null, "session_id": SESSION,
            "uuid": u}),
        );
    }

    fn init(&mut self) -> Value {
        let u = self.id("uuid");
        json!({"type": "system", "subtype": "init", "session_id": SESSION, "uuid": u,
            "cwd": "/fake", "model": MODEL, "tools": ["Bash"], "mcp_servers": [],
            "permissionMode": "default", "apiKeySource": "none",
            "claude_code_version": "2.1.322", "slash_commands": [], "output_style": "default",
            "skills": [], "plugins": []})
    }

    fn assistant(&mut self, content: Value, model: &str) -> Value {
        let u = self.id("uuid");
        json!({"type": "assistant", "message": {"id": "msg_fake", "model": model,
            "role": "assistant", "content": content, "stop_reason": null,
            "type": "message", "usage": {"input_tokens": 1, "output_tokens": 1}},
            "parent_tool_use_id": null, "session_id": SESSION, "uuid": u})
    }

    fn result(&mut self, subtype: &str, is_error: bool, text: Option<&str>, uuid: Option<String>) {
        let u = self.id("uuid");
        let mut r = json!({"type": "result", "subtype": subtype, "is_error": is_error,
            "duration_ms": 1, "duration_api_ms": 1, "num_turns": 1, "stop_reason": null,
            "total_cost_usd": 0, "usage": {}, "permission_denials": [],
            "session_id": SESSION, "uuid": u});
        match text {
            Some(t) => r["result"] = json!(t),
            None => r["errors"] = json!(["fake: interrupted"]),
        }
        if let Some(m) = uuid {
            r["user_message_uuid"] = json!(m);
        }
        self.last_error = is_error;
        emit(&r);
    }
}

fn success(id: &str, payload: Value) {
    emit(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": id, "response": payload}}),
    );
}

fn error(id: &str, message: &str) {
    emit(
        &json!({"type": "control_response", "response": {"subtype": "error",
        "request_id": id, "error": message}}),
    );
}

/// The text after `start` up to the next `]`.
fn marker_arg<'a>(prompt: &'a str, start: &str) -> Option<&'a str> {
    let rest = &prompt[prompt.find(start)? + start.len()..];
    Some(&rest[..rest.find(']')?])
}
