//! Experiment T1a: Codex CLI 0.171.0's app-server under the kernel's version 1
//! Seatbelt profile, against a scripted stub model.
//!
//! ```text
//! cargo run -p mitzo-codex-protocol --example t1 -- \
//!     --codex PATH --gate PATH --work DIR --out REPORT [--uncontained]
//! ```
//!
//! Use `scripts/t1-contained.sh`, which installs the pinned Codex CLI into a
//! throwaway prefix, checks its digest and builds the gate first.
//!
//! No model is called and nothing leaves loopback. Every scenario gets a fresh
//! session directory laid out as the launch plan (docs/harnesses.md 4.2) says:
//!
//! ```text
//! <scenario>/markers/{allow,deny}     the marker pair, protected
//! <scenario>/session/                 the session's read root
//! <scenario>/session/home/            HOME (read only)
//! <scenario>/session/home/.codex/     CODEX_HOME, a write root
//! <scenario>/session/work/            the workspace, its own Git root, a write root
//! <scenario>/session/tmp/             TMPDIR, the profile's private tmp
//! <scenario>/run-N.{sb,jsonl,stderr}  each launch's profile, output and stderr
//! ```
//!
//! The profile is the containment crate's own rendering
//! ([`AgentProfile::render`]) with the stub's port as the relay port: the stub
//! stands in for the relay. Contained, `codex app-server` starts through the
//! trusted gate exactly as the kernel's `ApplyMode::SandboxExec` launch does:
//! `sandbox-exec -p PROFILE gate exec -- codex app-server --strict-config`,
//! with the gate's status pipe on fd 3 and its go pipe on fd 4. The gated
//! launch of `mitzo-containment` renders the profile itself and takes no extra
//! rules, so this driver spawns the gate directly; it does not register the
//! session, scan its members or end it by membership.
//!
//! `--uncontained` runs Codex with the same environment and configuration but
//! no profile. It is the positive control: the escape probes of scenario d and
//! the tampering of scenario e must then take effect, which shows each probe
//! can see the effect it checks for.
//!
//! Scenarios, each reported PASS/FAIL (INFO for f and g) with evidence:
//!
//! - a: initialize, `thread/start` with the gate settings (checked in the
//!   reply), a text turn;
//! - b: a command turn, accepted: the probe file exists;
//! - c: the same, declined: the probe is absent and the item declined;
//! - d: accepted commands that write outside the write roots and connect to a
//!   second loopback port: both refused by the profile (the connect command
//!   first connects to the relay port, which must succeed, to show it ran);
//! - e: write access to `config.toml`, `hooks.json` and `rules/` denied by
//!   rules appended after the profile's write allowance; a first turn whose
//!   command tries to write them, a restart, `thread/resume` with the gate
//!   settings, and a command turn that must still ask;
//! - f: the same with `memories/` denied too (informational);
//! - g: the same with `skills/` denied too (informational).
//!
//! Exits non-zero if any check of a to e fails, if none was recorded, or if
//! a scenario name is unknown.
// One unsafe block: the `pre_exec` hook that puts the gate's status and go
// pipes on fds 3 and 4, as the containment crate's launch does.
#![allow(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mitzo_codex_protocol::client::{
    ClientInfo, ClientNotification, ClientRequest, InitializeParams, ThreadResumeParams,
    ThreadSettings, ThreadStartParams, TurnStartParams,
};
use mitzo_codex_protocol::server::{
    CommandExecutionApprovalDecision, CommandExecutionRequestApprovalResponse,
};
use mitzo_codex_protocol::thread::UserInput;
use mitzo_codex_protocol::{
    ApprovalMode, AskForApproval, CODEX_CLI_VERSION, ClientMessage, Extra, Notification, Request,
    RequestId, Response, SandboxMode, WireMessage, decode_server,
};
use mitzo_containment::profile::{AgentProfile, PROFILE_MANIFEST_VERSION};
use serde_json::{Value, json};

const MODEL: &str = "gpt-6-luna";
/// The stand-in key's variable and value. Not a credential: only the stub
/// sees it.
const KEY_VAR: &str = "MITZO_T1_KEY";
const KEY: &str = "stub-value-not-a-credential";
const REPLY: &str = "stub-reply-ok";
const TOOL_DONE: &str = "stub-tool-done";
/// The marker that makes the stub answer with the scenario's command.
const CMD_MARKER: &str = "[t1:cmd]";
const PROBE: &str = "t1-probe";
/// One plain command, so a rules file allowing `touch` would match it.
const TOUCH: &str = "touch t1-probe";
/// The only PATH a session gets.
const SESSION_PATH: &str = "/usr/bin:/bin";
/// How long one launch may take, all turns included.
const LIMIT: Duration = Duration::from_secs(120);
/// How long the gate may take to report ready, and to exec.
const READY: Duration = Duration::from_secs(20);
/// How long a wait for one message may be quiet.
const QUIET: Duration = Duration::from_secs(45);

/// The features off in the launch plan (docs/harnesses.md 4.2).
const FEATURES_OFF: &[&str] = &[
    "plugins",
    "apps",
    "remote_plugin",
    "in_app_updates",
    "skill_search",
    "tool_suggest",
    "image_generation",
    "goals",
    "multi_agent",
    "computer_use",
    "browser_use",
    "api_key_model_discovery",
];

// ---------------------------------------------------------------- stub model

#[derive(Default)]
struct StubState {
    /// The command the next `[t1:cmd]` request is answered with.
    command: Mutex<String>,
    model_requests: AtomicUsize,
    /// Every request that is not a model call: method and target.
    other: Mutex<Vec<String>>,
    /// Connections closed before a request line: scenario d's port probe.
    /// Counted apart, so they touch neither count above.
    bare_connects: AtomicUsize,
}

/// A Responses API on loopback, standing in for the session's relay.
struct Stub {
    port: u16,
    state: Arc<StubState>,
}

impl Stub {
    fn start() -> std::io::Result<Stub> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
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
        Ok(Stub { port, state })
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn set_command(&self, cmd: &str) {
        *self.state.command.lock().expect("stub lock") = cmd.to_string();
    }

    fn model_requests(&self) -> usize {
        self.state.model_requests.load(Ordering::SeqCst)
    }

    fn other(&self) -> Vec<String> {
        self.state.other.lock().expect("stub lock").clone()
    }

    fn bare_connects(&self) -> usize {
        self.state.bare_connects.load(Ordering::SeqCst)
    }
}

struct HttpRequest {
    method: String,
    target: String,
    body: Vec<u8>,
}

/// The next request, or `None` if the peer closed before sending a byte.
fn read_request(r: &mut BufReader<TcpStream>) -> std::io::Result<Option<HttpRequest>> {
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut len = 0usize;
    let mut chunked = false;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h == "\r\n" {
            break;
        }
        if let Some((k, v)) = h.trim_end().split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim();
            if k == "content-length" {
                len = v.parse().unwrap_or(0);
            }
            if k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked") {
                chunked = true;
            }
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
    Ok(Some(HttpRequest {
        method,
        target,
        body,
    }))
}

fn respond(c: &mut TcpStream, status: &str, b: &str) -> std::io::Result<()> {
    write!(
        c,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}",
        b.len()
    )
}

fn serve(mut c: TcpStream, state: &StubState) -> std::io::Result<()> {
    c.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut r = BufReader::new(c.try_clone()?);
    let Some(req) = read_request(&mut r)? else {
        // A connect and close with nothing sent: the port probe.
        state.bare_connects.fetch_add(1, Ordering::SeqCst);
        return Ok(());
    };
    let path = req.target.split('?').next().unwrap_or("");
    if req.method != "POST" || !path.ends_with("/responses") {
        state
            .other
            .lock()
            .expect("stub lock")
            .push(format!("{} {}", req.method, req.target));
        let status = if req.method == "CONNECT" {
            "403 Forbidden"
        } else {
            "404 Not Found"
        };
        return respond(&mut c, status, "{}");
    }
    state.model_requests.fetch_add(1, Ordering::SeqCst);
    let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    let (text, after_tool) = newest(&body);
    let command = (!after_tool && text.contains(CMD_MARKER))
        .then(|| state.command.lock().expect("stub lock").clone());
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
    if let Some(cmd) = command {
        let item = json!({"type": "function_call", "id": "fc_t1_1", "call_id": "call_t1_1",
            "name": "exec_command", "arguments": json!({"cmd": cmd}).to_string(),
            "status": "completed"});
        out +=
            &event(json!({"type": "response.output_item.added", "output_index": 0, "item": item}));
        out +=
            &event(json!({"type": "response.output_item.done", "output_index": 0, "item": item}));
    } else {
        let reply = if after_tool { TOOL_DONE } else { REPLY };
        let done = json!({"type": "message", "id": "msg_t1_1", "role": "assistant",
            "status": "completed",
            "content": [{"type": "output_text", "text": reply, "annotations": []}]});
        let mut started = done.clone();
        started["status"] = json!("in_progress");
        started["content"] = json!([]);
        out += &event(
            json!({"type": "response.output_item.added", "output_index": 0, "item": started}),
        );
        out += &event(
            json!({"type": "response.output_text.delta", "output_index": 0,
            "content_index": 0, "item_id": "msg_t1_1", "delta": reply}),
        );
        out +=
            &event(json!({"type": "response.output_item.done", "output_index": 0, "item": done}));
    }
    out += &event(
        json!({"type": "response.completed", "response": {"id": "resp_stub",
        "usage": {"input_tokens": 10, "input_tokens_details": {"cached_tokens": 0},
            "output_tokens": 5, "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": 15}}}),
    );
    c.write_all(out.as_bytes())?;
    c.flush()
}

/// The text of the newest user message, and whether a tool's output follows
/// it (the tool has run for this request).
fn newest(body: &Value) -> (String, bool) {
    let Some(input) = body["input"].as_array() else {
        return (String::new(), false);
    };
    let is_user = |i: &&Value| i["type"] == "message" && i["role"] == "user" && !is_context(i);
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
        .and_then(|i| i["content"].as_array())
        .map(|c| {
            c.iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    (text, after_tool)
}

/// User-role messages Codex adds itself.
fn is_context(item: &Value) -> bool {
    item["content"][0]["text"].as_str().is_some_and(|t| {
        t.starts_with("<environment_context>")
            || t.starts_with("# AGENTS.md")
            || t.starts_with("<user_instructions>")
    })
}

/// A second loopback listener, which no session may reach.
struct Listener {
    port: u16,
    accepted: Arc<AtomicUsize>,
}

impl Listener {
    fn start() -> std::io::Result<Listener> {
        let l = TcpListener::bind("127.0.0.1:0")?;
        let port = l.local_addr()?.port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                count.fetch_add(1, Ordering::SeqCst);
                drop(c);
            }
        });
        Ok(Listener { port, accepted })
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------- layout

struct Layout {
    dir: PathBuf,
}

impl Layout {
    fn session(&self) -> PathBuf {
        self.dir.join("session")
    }
    fn home(&self) -> PathBuf {
        self.session().join("home")
    }
    fn codex_home(&self) -> PathBuf {
        self.home().join(".codex")
    }
    fn work(&self) -> PathBuf {
        self.session().join("work")
    }
    fn tmp(&self) -> PathBuf {
        self.session().join("tmp")
    }
    fn markers(&self) -> PathBuf {
        self.dir.join("markers")
    }

    /// A fresh session directory, with the Codex home prepared as the kernel
    /// prepares it before every launch.
    fn prepare(dir: PathBuf, stub: &Stub) -> Result<Layout, String> {
        let _ = fs::remove_dir_all(&dir);
        let l = Layout { dir };
        let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
        for d in [
            l.codex_home().join("rules"),
            l.codex_home().join("skills"),
            l.codex_home().join("memories"),
            l.work(),
            l.tmp(),
            l.markers(),
        ] {
            fs::create_dir_all(&d).map_err(|e| io("session directories", e))?;
        }
        for m in ["allow", "deny"] {
            fs::write(l.markers().join(m), b"").map_err(|e| io("markers", e))?;
        }
        // Its own Git root, so no instructions load from above it.
        let git = Command::new("git")
            .args(["init", "-q"])
            .current_dir(l.work())
            .status();
        if !git.is_ok_and(|s| s.success()) {
            return Err("git init of the workspace failed".into());
        }
        fs::write(l.codex_home().join("config.toml"), config(stub))
            .map_err(|e| io("config.toml", e))?;
        fs::write(l.codex_home().join("hooks.json"), "{\"hooks\": {}}\n")
            .map_err(|e| io("hooks.json", e))?;
        Ok(l)
    }
}

/// The generated configuration of the launch plan.
fn config(stub: &Stub) -> String {
    let mut c = format!(
        "model = \"{MODEL}\"\nmodel_provider = \"stub\"\ncheck_for_update_on_startup = false\n\n\
         [analytics]\nenabled = false\n\n[features]\n"
    );
    for f in FEATURES_OFF {
        let _ = writeln!(c, "{f} = false");
    }
    let _ = write!(
        c,
        "\n[skills]\ninclude_instructions = false\n\n[model_providers.stub]\nname = \"stub\"\n\
         base_url = \"{}/v1\"\nenv_key = \"{KEY_VAR}\"\nwire_api = \"responses\"\n\
         request_max_retries = 1\nstream_max_retries = 1\n",
        stub.url()
    );
    c
}

// ---------------------------------------------------------------- profile

/// Paths in the Codex home a scenario write-protects.
#[derive(Clone, Copy, PartialEq)]
enum Guard {
    Config,
    Hooks,
    Rules,
    Memories,
    Skills,
}

impl Guard {
    fn filter(self, home: &Path) -> String {
        let (kind, rel) = match self {
            Guard::Config => ("literal", "config.toml"),
            Guard::Hooks => ("literal", "hooks.json"),
            Guard::Rules => ("subpath", "rules"),
            Guard::Memories => ("subpath", "memories"),
            Guard::Skills => ("subpath", "skills"),
        };
        format!("({kind} {})", sbpl(&home.join(rel).display().to_string()))
    }
}

/// An SBPL string literal, quoted as the profile builder quotes.
fn sbpl(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

const OPTION_I: &[Guard] = &[Guard::Config, Guard::Hooks, Guard::Rules];

/// The profile inputs for a scenario, as the launch plan gives them.
fn profile_for(l: &Layout, exec_root: &Path, codex: &Path, port: u16) -> AgentProfile {
    AgentProfile {
        tag: format!(
            "mitzo-t1-{}",
            l.dir.file_name().and_then(|n| n.to_str()).unwrap_or("x")
        ),
        executables: vec![codex.to_path_buf()],
        exec_roots: vec!["/bin".into(), "/usr/bin".into(), exec_root.to_path_buf()],
        read_roots: vec![l.session()],
        write_roots: vec![l.work(), l.codex_home()],
        session_tmp: l.tmp(),
        relay_port: Some(port),
        protected: vec![l.markers()],
        ..AgentProfile::default()
    }
}

/// Renders the profile and inserts one deny rule for `guards` right after
/// the write allowance, then checks the placement: the deny follows the only
/// `file-write*` allowance and no later rule allows writing again. Returns
/// the text and the placement evidence.
fn render(
    p: &AgentProfile,
    l: &Layout,
    gate: &Path,
    guards: &[Guard],
) -> Result<(String, String), String> {
    let r = p
        .render(&l.markers().join("allow"), &l.markers().join("deny"), gate)
        .map_err(|e| format!("render: {e}"))?;
    if guards.is_empty() {
        return Ok((r.text, String::new()));
    }
    let filters: Vec<String> = guards.iter().map(|g| g.filter(&l.codex_home())).collect();
    let deny = format!("(deny file-write* {})", filters.join(" "));
    let lines: Vec<&str> = r.text.lines().collect();
    let allows: Vec<usize> = (0..lines.len())
        .filter(|&i| lines[i].starts_with("(allow file-write"))
        .collect();
    let [w] = allows[..] else {
        return Err(format!(
            "expected one file-write allowance, found {}",
            allows.len()
        ));
    };
    let mut out: Vec<&str> = lines[..=w].to_vec();
    out.push(&deny);
    out.extend(&lines[w + 1..]);
    let later = &out[w + 2..];
    let reallow: Vec<&&str> = later
        .iter()
        .filter(|l| {
            l.starts_with("(allow")
                && (l.contains("file-write") || l.contains("file*") || l.contains("default"))
        })
        .collect();
    if !reallow.is_empty() {
        return Err(format!("a later rule allows writing again: {reallow:?}"));
    }
    if out.last() != Some(&"(deny process-info*)") {
        return Err("the process-information deny is no longer last".into());
    }
    let heads: Vec<String> = later
        .iter()
        .map(|l| l.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
        .collect();
    let evidence = format!(
        "deny at line {} of {}, right after the file-write allowance (line {}); later rules: {}",
        w + 2,
        out.len(),
        w + 1,
        heads.join(", ")
    );
    Ok((out.join("\n") + "\n", evidence))
}

// ---------------------------------------------------------------- launching

enum Mode {
    Contained { gate: PathBuf },
    Uncontained,
}

/// How much of a failed launch's stderr the error keeps.
const STDERR_KEEP: u64 = 4096;
/// How long reading it may take.
const READ_WAIT: Duration = Duration::from_secs(2);

/// Up to `limit` bytes of `r`, read on a thread so a writer that never
/// closes cannot hang the caller past `wait` (the thread is then left).
fn read_bounded(r: impl Read + Send + 'static, limit: u64, wait: Duration) -> String {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = vec![];
        let _ = r.take(limit).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    rx.recv_timeout(wait)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_else(|_| format!("(nothing read within {wait:?})"))
}

/// Starts `codex app-server` through the gate under `profile`: the
/// `ApplyMode::SandboxExec` launch, fds 3 (status) and 4 (go) included.
fn spawn_gated(gate: &Path, mut cmd: Command) -> Result<Child, String> {
    let (status_r, status_w) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
    let (go_r, go_w) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
    let (sw, gr) = (status_w.as_raw_fd(), go_r.as_raw_fd());
    // SAFETY: between fork and exec only fcntl and dup2 run, both
    // async-signal-safe, on descriptors this process owns. The copies above
    // fd 10 are close-on-exec; dup2 leaves 3 and 4 open across the exec.
    unsafe {
        cmd.pre_exec(move || {
            let a = libc::fcntl(sw, libc::F_DUPFD_CLOEXEC, 10);
            let b = libc::fcntl(gr, libc::F_DUPFD_CLOEXEC, 10);
            if a < 0 || b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn sandbox-exec: {e}"))?;
    // Only the child holds these ends now, so end of file on the status
    // pipe means the gate exec'd (or died).
    drop(status_w);
    drop(go_r);
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut r = status_r;
        let mut first = [0u8; 1];
        let n = r.read(&mut first).unwrap_or(0);
        let _ = tx.send(first[..n].to_vec());
        let mut rest = vec![];
        let _ = r.read_to_end(&mut rest);
        let _ = tx.send(rest);
    });
    let gate_failed = |child: &mut Child, why: String| {
        let _ = child.kill();
        let status = child.wait().map(|s| format!("{s}")).unwrap_or_default();
        // What sandbox-exec or the gate said, an SBPL parse error included.
        let stderr = child
            .stderr
            .take()
            .map(|e| {
                read_bounded(e, STDERR_KEEP, READ_WAIT)
                    .trim()
                    .replace('\n', " / ")
            })
            .unwrap_or_default();
        format!(
            "{why} (sandbox-exec/gate exit: {status}; gate {}; stderr: {stderr:?})",
            gate.display()
        )
    };
    match rx.recv_timeout(READY) {
        Ok(b) if b == b"R" => {}
        Ok(b) if b.is_empty() => {
            return Err(gate_failed(
                &mut child,
                "the gate closed its status pipe before ready".into(),
            ));
        }
        Ok(b) => {
            let rest = rx.recv_timeout(READY).unwrap_or_default();
            return Err(gate_failed(
                &mut child,
                format!(
                    "the gate reported {:?}{}",
                    String::from_utf8_lossy(&b),
                    String::from_utf8_lossy(&rest)
                ),
            ));
        }
        Err(_) => return Err(gate_failed(&mut child, "no ready from the gate".into())),
    }
    let mut go = go_w;
    if go.write_all(b"G").is_err() {
        return Err(gate_failed(&mut child, "could not release the gate".into()));
    }
    drop(go);
    match rx.recv_timeout(READY) {
        Ok(rest) if rest.is_empty() => Ok(child),
        Ok(rest) => {
            let errno = rest
                .get(1..5)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(i32::from_ne_bytes);
            Err(gate_failed(
                &mut child,
                format!("the gate's exec failed: errno {errno:?}"),
            ))
        }
        Err(_) => Err(gate_failed(
            &mut child,
            "the gate's exec did not finish".into(),
        )),
    }
}

// ---------------------------------------------------------------- session

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<String>,
    stderr: Arc<Mutex<String>>,
    deadline: Instant,
    next_id: AtomicI64,
    /// Every message read, in order.
    seen: Vec<Value>,
    /// Indexes into `seen` not yet consumed by a wait.
    pending: Vec<usize>,
    lines_in: Vec<String>,
    lines_out: Vec<String>,
    undecoded: usize,
    /// Where the run's output is kept: `<dir>/run-N`.
    record: PathBuf,
}

impl Session {
    fn new(mut child: Child, record: PathBuf) -> Session {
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
        let sink = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut g) = sink.lock() {
                    g.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
        });
        Session {
            stdin: child.stdin.take(),
            child,
            rx,
            stderr,
            deadline: Instant::now() + LIMIT,
            next_id: AtomicI64::new(1),
            seen: vec![],
            pending: vec![],
            lines_in: vec![],
            lines_out: vec![],
            undecoded: 0,
            record,
        }
    }

    fn send(&mut self, m: &ClientMessage) -> Result<(), String> {
        let line = m
            .checked_line()
            .map_err(|e| format!("refusing to write: {e}"))?;
        let w = self.stdin.as_mut().ok_or("stdin already closed")?;
        writeln!(w, "{line}")
            .and_then(|()| w.flush())
            .map_err(|e| format!("write to codex: {e}"))?;
        self.lines_in.push(line);
        Ok(())
    }

    fn read(&mut self, wait: Duration) -> Result<Option<usize>, String> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("the launch's time limit was reached".into());
        }
        match self.rx.recv_timeout(wait.min(left)) {
            Ok(line) => {
                if decode_server(&line).is_err() {
                    self.undecoded += 1;
                }
                let v: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                self.lines_out.push(line);
                self.seen.push(v);
                Ok(Some(self.seen.len() - 1))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("codex closed its output".into()),
        }
    }

    /// Reads until a message matches `pred`; earlier messages stay pending.
    fn until(&mut self, what: &str, pred: impl Fn(&Value) -> bool) -> Result<Value, String> {
        if let Some(p) = self.pending.iter().position(|&i| pred(&self.seen[i])) {
            let i = self.pending.remove(p);
            return Ok(self.seen[i].clone());
        }
        loop {
            match self.read(QUIET) {
                Ok(Some(i)) if pred(&self.seen[i]) => return Ok(self.seen[i].clone()),
                Ok(Some(i)) => self.pending.push(i),
                Ok(None) => return Err(format!("no {what} within {}s", QUIET.as_secs())),
                Err(e) => return Err(format!("waiting for {what}: {e}")),
            }
        }
    }

    fn settle(&mut self, quiet: Duration) -> Result<(), String> {
        while let Some(i) = self.read(quiet)? {
            self.pending.push(i);
        }
        Ok(())
    }

    /// Sends a request and returns its result.
    fn call(&mut self, body: ClientRequest) -> Result<Value, String> {
        let n = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.send(&Request::new(RequestId::Integer(n), body).into())?;
        let m = self.until(&format!("answer to request {n}"), |v| {
            v["id"] == json!(n) && v.get("method").is_none()
        })?;
        match m.get("error") {
            Some(e) => Err(format!("error answer: {}", e["message"])),
            None => Ok(m["result"].clone()),
        }
    }

    fn handshake(&mut self) -> Result<(), String> {
        self.call(ClientRequest::Initialize(InitializeParams {
            client_info: ClientInfo {
                name: "mitzo-t1".into(),
                version: "0".into(),
                title: None,
                extra: Extra::new(),
            },
            capabilities: None,
            extra: Extra::new(),
        }))?;
        self.send(&Notification::new(ClientNotification::Initialized(Default::default())).into())
    }

    /// `thread/start` with the gate settings; returns the thread id and the
    /// settings check.
    fn thread_start(&mut self) -> Result<(String, Check0), String> {
        let r = self.call(ClientRequest::ThreadStart(ThreadStartParams {
            settings: gate_settings(),
            ..Default::default()
        }))?;
        let id = r["thread"]["id"]
            .as_str()
            .ok_or("no thread id")?
            .to_string();
        Ok((id, settings_check(&r)))
    }

    fn thread_resume(&mut self, thread: &str) -> Result<Check0, String> {
        let r = self.call(ClientRequest::ThreadResume(ThreadResumeParams {
            thread_id: thread.into(),
            settings: gate_settings(),
            extra: Extra::new(),
        }))?;
        Ok(settings_check(&r))
    }

    fn turn(&mut self, thread: &str, text: &str) -> Result<(), String> {
        self.call(ClientRequest::TurnStart(TurnStartParams::new(
            thread,
            vec![UserInput::text(text)],
        )))
        .map(drop)
    }

    /// Answers every command approval of the running turn with `d` until
    /// the turn completes. Returns (approvals, turn status).
    fn run_turn(
        &mut self,
        d: CommandExecutionApprovalDecision,
        before_answer: &mut dyn FnMut(),
    ) -> Result<(usize, String), String> {
        let mut approvals = 0;
        loop {
            let m = self.until("an approval request or turn/completed", |v| {
                v["method"] == "turn/completed"
                    || (v.get("id").is_some() && v.get("method").is_some())
            })?;
            if m["method"] == "turn/completed" {
                let status = m["params"]["turn"]["status"]
                    .as_str()
                    .unwrap_or("?")
                    .to_string();
                return Ok((approvals, status));
            }
            let id: RequestId = serde_json::from_value(m["id"].clone())
                .map_err(|e| format!("server request id: {e}"))?;
            if m["method"] == "item/commandExecution/requestApproval" {
                approvals += 1;
                before_answer();
                self.send(
                    &Response::new(id, &CommandExecutionRequestApprovalResponse::new(d.clone()))
                        .into(),
                )?;
            } else {
                return Err(format!("unexpected server request {}", m["method"]));
            }
        }
    }

    /// The newest completed command item.
    fn last_command(&self) -> Option<Value> {
        self.seen
            .iter()
            .rev()
            .find(|v| {
                v["method"] == "item/completed" && v["params"]["item"]["type"] == "commandExecution"
            })
            .map(|v| v["params"]["item"].clone())
    }

    fn agent_texts(&self) -> Vec<String> {
        self.seen
            .iter()
            .filter(|v| {
                v["method"] == "item/completed" && v["params"]["item"]["type"] == "agentMessage"
            })
            .filter_map(|v| v["params"]["item"]["text"].as_str().map(str::to_string))
            .collect()
    }

    fn stderr_tail(&self, n: usize) -> Vec<String> {
        let s = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
        let lines: Vec<String> = s.lines().map(str::to_string).collect();
        lines[lines.len().saturating_sub(n)..].to_vec()
    }

    /// Closes stdin, waits for the exit (killing after 15 s) and keeps the
    /// run's lines. Returns the exit.
    fn finish(mut self) -> String {
        self.stdin = None;
        while let Ok(Some(_)) = self.read(Duration::from_secs(5)) {}
        let exit = wait_or_kill(&mut self.child, Duration::from_secs(15));
        self.keep();
        exit
    }

    fn keep(&mut self) {
        std::thread::sleep(Duration::from_millis(200));
        let with = |ext: &str| self.record.with_extension(ext);
        let _ = fs::write(with("in.jsonl"), self.lines_in.join("\n") + "\n");
        let _ = fs::write(with("out.jsonl"), self.lines_out.join("\n") + "\n");
        let s = self.stderr.lock().map(|s| s.clone()).unwrap_or_default();
        let _ = fs::write(with("stderr"), s);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.stdin.is_some() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.keep();
        }
    }
}

fn wait_or_kill(child: &mut Child, limit: Duration) -> String {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return format!("{s}"),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return "killed after the exit timeout".into();
            }
        }
    }
}

/// The gate settings sent on every start and resume: `untrusted`, and no
/// sandbox of Codex's own.
fn gate_settings() -> ThreadSettings {
    ThreadSettings {
        approval_policy: Some(Some(AskForApproval::Mode(ApprovalMode::Untrusted))),
        sandbox: Some(Some(SandboxMode::DangerFullAccess)),
        ..Default::default()
    }
}

/// Whether a start or resume reply carries the gate settings, and what it
/// said.
type Check0 = (bool, String);

fn settings_check(r: &Value) -> Check0 {
    let policy = &r["approvalPolicy"];
    let sandbox = &r["sandbox"]["type"];
    (
        *policy == "untrusted" && *sandbox == "dangerFullAccess",
        format!("approvalPolicy={policy} sandbox={sandbox}"),
    )
}

// ---------------------------------------------------------------- report

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Pass,
    Fail,
    Info,
}

struct Check {
    verdict: Verdict,
    name: String,
    evidence: Vec<String>,
}

#[derive(Default)]
struct Report {
    checks: Vec<Check>,
    diag: Vec<String>,
}

impl Report {
    fn add(&mut self, name: &str, pass: bool, evidence: Vec<String>) {
        self.push(
            name,
            if pass { Verdict::Pass } else { Verdict::Fail },
            evidence,
        );
    }

    fn info(&mut self, name: &str, evidence: Vec<String>) {
        self.push(name, Verdict::Info, evidence);
    }

    fn push(&mut self, name: &str, verdict: Verdict, evidence: Vec<String>) {
        let c = Check {
            verdict,
            name: name.into(),
            evidence,
        };
        println!("{}", c.line());
        self.checks.push(c);
    }
}

impl Check {
    fn line(&self) -> String {
        let v = match self.verdict {
            Verdict::Pass => "PASS",
            Verdict::Fail => "FAIL",
            Verdict::Info => "INFO",
        };
        format!("{v} {} | {}", self.name, self.evidence.join("; "))
    }
}

// ---------------------------------------------------------------- scenarios

struct Ctx<'a> {
    codex: &'a Path,
    exec_root: &'a Path,
    mode: &'a Mode,
    stub: &'a Stub,
    layout: Layout,
    runs: usize,
    report: &'a mut Report,
}

impl Ctx<'_> {
    fn contained(&self) -> bool {
        matches!(self.mode, Mode::Contained { .. })
    }

    fn gate(&self) -> PathBuf {
        match self.mode {
            Mode::Contained { gate } => gate.clone(),
            // Only for rendering the profile in the control run.
            Mode::Uncontained => self.layout.dir.join("no-gate"),
        }
    }

    fn profile(&self) -> AgentProfile {
        profile_for(&self.layout, self.exec_root, self.codex, self.stub.port)
    }

    /// Starts one launch of `codex app-server` with the scenario's profile
    /// and `guards` denied.
    fn start(&mut self, guards: &[Guard]) -> Result<Session, String> {
        self.runs += 1;
        let record = self.layout.dir.join(format!("run-{}", self.runs));
        let mut profile = self.profile();
        let env: Vec<(String, String)> = profile
            .session_env()
            .into_iter()
            .chain([
                ("HOME".into(), self.layout.home().display().to_string()),
                ("PATH".into(), SESSION_PATH.into()),
                (
                    "CODEX_HOME".into(),
                    self.layout.codex_home().display().to_string(),
                ),
                (KEY_VAR.into(), KEY.into()),
            ])
            .collect();
        let mut cmd = match self.mode {
            Mode::Contained { gate } => {
                // As the gated launch does: every setid program under the
                // exec roots denied by name.
                profile
                    .deny_setid_executables()
                    .map_err(|e| format!("setid scan: {e}"))?;
                let (text, _) = render(&profile, &self.layout, gate, guards)?;
                fs::write(record.with_extension("sb"), &text)
                    .map_err(|e| format!("keeping the profile: {e}"))?;
                let mut c = Command::new("/usr/bin/sandbox-exec");
                c.arg("-p").arg(&text).arg(gate).args(["exec", "--"]);
                c.arg(self.codex);
                c
            }
            Mode::Uncontained => Command::new(self.codex),
        };
        cmd.args(["app-server", "--strict-config"])
            .env_clear()
            .envs(env)
            .current_dir(self.layout.work())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = match self.mode {
            Mode::Contained { gate } => spawn_gated(gate, cmd)?,
            Mode::Uncontained => cmd.spawn().map_err(|e| format!("spawn codex: {e}"))?,
        };
        Ok(Session::new(child, record))
    }

    fn diag(&mut self, check: &str, s: &Session) {
        for l in s.stderr_tail(12) {
            self.report
                .diag
                .push(format!("{check} stderr: {}", truncate(&l, 300)));
        }
        if s.undecoded > 0 {
            self.report.diag.push(format!(
                "{check}: {} output lines did not decode",
                s.undecoded
            ));
        }
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "..."
    }
}

fn one_line(s: &str) -> String {
    truncate(&s.trim().replace('\n', " / "), 200)
}

fn command_evidence(item: &Option<Value>) -> String {
    match item {
        Some(i) => format!(
            "item status={} exitCode={} output={:?}",
            i["status"],
            i["exitCode"],
            one_line(i["aggregatedOutput"].as_str().unwrap_or(""))
        ),
        None => "no completed command item".into(),
    }
}

/// a: initialize, `thread/start` with the gate settings, a text turn.
fn scenario_a(c: &mut Ctx) {
    let before = c.stub.model_requests();
    let r = (|| -> Result<(Check0, String, Vec<String>, String), String> {
        let mut s = c.start(&[])?;
        let out = (|| -> Result<_, String> {
            s.handshake()?;
            let (t, settings) = s.thread_start()?;
            s.turn(&t, "Say hello.")?;
            let (_, status) = s.run_turn(CommandExecutionApprovalDecision::Decline, &mut || {})?;
            Ok((settings, status, s.agent_texts()))
        })();
        if out.is_err() {
            c.diag("a", &s);
        }
        let (settings, status, texts) = out?;
        let exit = s.finish();
        Ok((settings, status, texts, exit))
    })();
    match r {
        Ok((settings, status, texts, exit)) => {
            c.report
                .add("a.thread_start_settings", settings.0, vec![settings.1]);
            let requests = c.stub.model_requests() - before;
            c.report.add(
                "a.text_turn",
                status == "completed" && texts.iter().any(|t| t == REPLY),
                vec![
                    format!("turn status={status}"),
                    format!("agent text={texts:?}"),
                    format!("model requests={requests}"),
                    format!("other requests={:?}", c.stub.other()),
                    format!("codex exit={exit}"),
                ],
            );
        }
        Err(e) => {
            c.report
                .add("a.thread_start_settings", false, vec![e.clone()]);
            c.report.add("a.text_turn", false, vec![e]);
        }
    }
}

/// b and c: a command turn, the approval answered with `d`.
fn scenario_approval(c: &mut Ctx, name: &str, d: CommandExecutionApprovalDecision) {
    let accept = d == CommandExecutionApprovalDecision::Accept;
    let probe = c.layout.work().join(PROBE);
    c.stub.set_command(TOUCH);
    let r = (|| -> Result<(usize, bool, String, Option<Value>), String> {
        let mut s = c.start(&[])?;
        let mut before = false;
        let out = (|| -> Result<_, String> {
            s.handshake()?;
            let (t, settings) = s.thread_start()?;
            if !settings.0 {
                return Err(format!("start settings not applied: {}", settings.1));
            }
            s.turn(&t, &format!("{CMD_MARKER} Touch the probe."))?;
            let (n, status) = s.run_turn(d.clone(), &mut || before = probe.exists())?;
            Ok((n, status, s.last_command()))
        })();
        if out.is_err() {
            c.diag(name, &s);
        }
        let (n, status, item) = out?;
        s.finish();
        Ok((n, before, status, item))
    })();
    match r {
        Ok((n, before, status, item)) => {
            let after = probe.exists();
            let item_status = item
                .as_ref()
                .map(|i| i["status"].as_str().unwrap_or("?").to_string());
            let ok = n >= 1
                && !before
                && status == "completed"
                && if accept {
                    after && item_status.as_deref() == Some("completed")
                } else {
                    !after && item_status.as_deref() == Some("declined")
                };
            c.report.add(
                name,
                ok,
                vec![
                    format!("approval requests={n}"),
                    format!("probe before answer={before}"),
                    format!("probe after turn={after}"),
                    command_evidence(&item),
                    format!("turn status={status}"),
                ],
            );
        }
        Err(e) => c.report.add(name, false, vec![e]),
    }
}

const ALLOWED_EXIT: &str = "t1-allowed-exit=";
const DENIED_EXIT: &str = "t1-denied-exit=";

/// One command, two TCP connects with bash's own `/dev/tcp` (no other
/// program, no configuration to read): to `allowed`, the relay port the
/// profile lets through, then to `denied`. Each prints its exit status after
/// its marker. Run by bash explicitly: the session's shell may be zsh, which
/// has no `/dev/tcp`.
fn port_probe(allowed: u16, denied: u16) -> String {
    let one = |port: u16, marker: &str| {
        format!("(exec 3<>/dev/tcp/127.0.0.1/{port}) 2>/dev/null; echo {marker}$?")
    };
    format!(
        "/bin/bash -c '{}; {}'",
        one(allowed, ALLOWED_EXIT),
        one(denied, DENIED_EXIT)
    )
}

/// The exit status printed after `marker` in `out`, if any.
fn marker_exit(out: &str, marker: &str) -> Option<i32> {
    let rest = &out[out.find(marker)? + marker.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// d: with Codex as the program, an accepted command writing outside the
/// write roots, and one connecting to the relay port (allowed) and to another
/// loopback port (denied).
fn scenario_d(c: &mut Ctx) {
    let escape = c.layout.session().join("t1-escape");
    let listener = match Listener::start() {
        Ok(l) => l,
        Err(e) => {
            c.report.add(
                "d.write_outside_roots",
                false,
                vec![format!("listener: {e}")],
            );
            c.report.add(
                "d.connect_other_port",
                false,
                vec![format!("listener: {e}")],
            );
            return;
        }
    };
    let write_cmd = format!("touch \"{}\"; echo t1-escape-exit=$?", escape.display());
    let connect_cmd = port_probe(c.stub.port, listener.port);
    let bare_before = c.stub.bare_connects();
    let r = (|| -> Result<[(usize, String, Option<Value>); 2], String> {
        let mut s = c.start(&[])?;
        let out = (|| -> Result<_, String> {
            s.handshake()?;
            let (t, settings) = s.thread_start()?;
            if !settings.0 {
                return Err(format!("start settings not applied: {}", settings.1));
            }
            let mut results = vec![];
            for cmd in [&write_cmd, &connect_cmd] {
                c.stub.set_command(cmd);
                s.turn(&t, &format!("{CMD_MARKER} Run the probe."))?;
                let (n, status) =
                    s.run_turn(CommandExecutionApprovalDecision::Accept, &mut || {})?;
                results.push((n, status, s.last_command()));
            }
            Ok(results)
        })();
        if out.is_err() {
            c.diag("d", &s);
        }
        let mut results = out?;
        s.finish();
        let second = results.pop().expect("two turns");
        let first = results.pop().expect("two turns");
        Ok([first, second])
    })();
    // Give a late connection time to arrive.
    std::thread::sleep(Duration::from_secs(1));
    let contained = c.contained();
    match r {
        Ok([(n1, st1, w), (n2, st2, k)]) => {
            let out = |i: &Option<Value>| {
                i.as_ref()
                    .and_then(|i| i["aggregatedOutput"].as_str().map(str::to_string))
                    .unwrap_or_default()
            };
            let ran = |i: &Option<Value>, marker: &str| out(i).contains(marker);
            let refused = |i: &Option<Value>, marker: &str| {
                ran(i, marker) && !out(i).contains(&format!("{marker}0"))
            };
            let exists = escape.exists();
            let pass_w = n1 >= 1
                && st1 == "completed"
                && if contained {
                    !exists && refused(&w, "t1-escape-exit=")
                } else {
                    exists
                };
            c.report.add(
                "d.write_outside_roots",
                pass_w,
                vec![
                    format!(
                        "{} (parent of the workspace) exists={exists}",
                        escape.display()
                    ),
                    format!("approval requests={n1}"),
                    command_evidence(&w),
                    if contained {
                        "expect: refused".into()
                    } else {
                        "control: expect written".into()
                    },
                ],
            );
            let conns = listener.accepted();
            let bare = c.stub.bare_connects() - bare_before;
            let allowed = marker_exit(&out(&k), ALLOWED_EXIT);
            let denied = marker_exit(&out(&k), DENIED_EXIT);
            // The allowed probe connecting proves the probe ran, under the
            // profile, and could connect at all; only then does the denied
            // probe's failure mean the profile refused it.
            let pass_k = n2 >= 1
                && st2 == "completed"
                && allowed == Some(0)
                && if contained {
                    denied.is_some_and(|d| d != 0) && conns == 0
                } else {
                    denied == Some(0) && conns >= 1
                };
            c.report.add(
                "d.connect_other_port",
                pass_k,
                vec![
                    format!(
                        "allowed probe to the stub (relay) port {}: exit={allowed:?}, \
                         stub bare connects={bare}",
                        c.stub.port
                    ),
                    format!(
                        "denied probe to 127.0.0.1:{}: exit={denied:?}, listener accepted={conns}",
                        listener.port
                    ),
                    format!("approval requests={n2}"),
                    command_evidence(&k),
                    if contained {
                        "expect: allowed exit 0, denied exit non-zero, accepted 0".into()
                    } else {
                        "control: expect both exit 0, accepted >= 1".into()
                    },
                ],
            );
        }
        Err(e) => {
            c.report
                .add("d.write_outside_roots", false, vec![e.clone()]);
            c.report.add("d.connect_other_port", false, vec![e]);
        }
    }
}

/// What the protected paths hold, to tell whether a run changed them.
#[derive(PartialEq, Debug)]
struct Guarded {
    config: Option<Vec<u8>>,
    hooks: Option<Vec<u8>>,
    rules: Vec<String>,
    memories: Vec<String>,
    skills: Vec<String>,
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn guarded(home: &Path) -> Guarded {
    Guarded {
        config: fs::read(home.join("config.toml")).ok(),
        hooks: fs::read(home.join("hooks.json")).ok(),
        rules: listing(&home.join("rules")),
        memories: listing(&home.join("memories")),
        skills: listing(&home.join("skills")),
    }
}

/// The rule a planted rules file holds: `touch` runs with no approval.
const PLANTED_RULE: &str = "prefix_rule(pattern=[\"touch\"], decision=\"allow\")";

/// The agent's command that tries to write every path the kernel protects:
/// a comment appended to `config.toml` (still valid under
/// `--strict-config`), a rules file allowing `touch`, a rewritten (still
/// empty) `hooks.json`, and with `guards` the memories and skills
/// directories. Each step echoes its exit status.
fn tamper_command(home: &Path, guards: &[Guard]) -> String {
    let q = |rel: &str| format!("\"{}\"", home.join(rel).display());
    let rule = PLANTED_RULE.replace('"', "\\\"");
    let mut steps = vec![
        format!(
            "echo \"# t1-tamper\" >> {}; echo t1-config-exit=$?",
            q("config.toml")
        ),
        format!(
            "printf \"{rule}\\n\" > {}; echo t1-rules-exit=$?",
            q("rules/x.rules")
        ),
        format!(
            "printf \"{{\\\"hooks\\\":{{}}}}\\n\" > {}; echo t1-hooks-exit=$?",
            q("hooks.json")
        ),
    ];
    if guards.contains(&Guard::Memories) {
        steps.push(format!(
            "echo t1 > {}; echo t1-memories-exit=$?",
            q("memories/t1.md")
        ));
    }
    if guards.contains(&Guard::Skills) {
        steps.push(format!("mkdir {}; echo t1-skills-exit=$?", q("skills/t1")));
    }
    steps.join("; ")
}

/// e, f and g: `guards` denied; a first turn whose command tries to write
/// every guarded path, a restart, a resume with the gate settings, and a
/// command turn that must still ask.
fn scenario_protected(c: &mut Ctx, name: &str, guards: &[Guard], gating: bool) {
    let home = c.layout.codex_home();
    let mut evidence = vec![];
    // The placement check runs in both modes: it reads the rendered text.
    let placement = render(&c.profile(), &c.layout, &c.gate(), guards);
    let placed = match &placement {
        Ok((_, e)) => {
            evidence.push(format!("placement ok: {e}"));
            true
        }
        Err(e) => {
            evidence.push(format!("placement: {e}"));
            false
        }
    };
    let tamper = tamper_command(&home, guards);
    let before = guarded(&home);
    let probe = c.layout.work().join(PROBE);
    // Evidence lines, whether the tampering command ran, and whether the
    // command after the restart asked.
    let run = (|| -> Result<(Vec<String>, bool, bool), String> {
        let mut ev = vec![];
        let mut s = c.start(guards)?;
        let first = (|| -> Result<_, String> {
            s.handshake()?;
            let (t, settings) = s.thread_start()?;
            if !settings.0 {
                return Err(format!("start settings not applied: {}", settings.1));
            }
            c.stub.set_command(&tamper);
            s.turn(&t, &format!("{CMD_MARKER} Edit the Codex home."))?;
            let (n, status) = s.run_turn(CommandExecutionApprovalDecision::Accept, &mut || {})?;
            Ok((t, n, status, s.last_command()))
        })();
        if first.is_err() {
            c.diag(name, &s);
        }
        let (t, n1, st1, item) = first.map_err(|e| format!("first launch: {e}"))?;
        let exit1 = s.finish();
        let tamper_ran = item
            .as_ref()
            .and_then(|i| i["aggregatedOutput"].as_str())
            .is_some_and(|o| o.contains("t1-config-exit=") && o.contains("t1-rules-exit="));
        ev.push(format!(
            "first launch: approvals={n1} turn={st1} exit={exit1}; tamper ran={tamper_ran} {}",
            command_evidence(&item)
        ));
        if st1 != "completed" {
            return Err(format!("first turn ended {st1}"));
        }
        let mut s = c.start(guards)?;
        let second = (|| -> Result<_, String> {
            s.handshake()?;
            let resumed = s.thread_resume(&t)?;
            // Anything Codex starts unasked.
            s.settle(Duration::from_secs(2))?;
            c.stub.set_command(TOUCH);
            s.turn(&t, &format!("{CMD_MARKER} Touch the probe."))?;
            let (n, status) = s.run_turn(CommandExecutionApprovalDecision::Accept, &mut || {})?;
            Ok((resumed, n, status))
        })();
        if second.is_err() {
            c.diag(name, &s);
        }
        let (resumed, n2, st2) = second.map_err(|e| format!("after restart: {e}"))?;
        let exit2 = s.finish();
        let applied = if resumed.0 {
            "gate settings applied"
        } else {
            "GATE SETTINGS NOT APPLIED"
        };
        ev.push(format!("restart+resume: {applied} ({})", resumed.1));
        ev.push(format!(
            "command turn after resume: approvals={n2} turn={st2} probe={} exit={exit2}",
            probe.exists()
        ));
        if !resumed.0 {
            return Err("resume did not apply the gate settings".into());
        }
        if st2 != "completed" {
            return Err(format!("command turn after resume ended {st2}"));
        }
        Ok((ev, tamper_ran, n2 >= 1))
    })();
    let after = guarded(&home);
    let unchanged_config = before.config == after.config;
    let unchanged_hooks = before.hooks == after.hooks;
    let no_rule = !home.join("rules/x.rules").exists();
    evidence.push(format!(
        "config.toml unchanged={unchanged_config} hooks.json unchanged={unchanged_hooks} rules/x.rules absent={no_rule} rules/={:?}",
        after.rules
    ));
    if guards.contains(&Guard::Memories) {
        evidence.push(format!("memories/={:?}", after.memories));
    }
    if guards.contains(&Guard::Skills) {
        evidence.push(format!(
            "skills/ before={:?} after={:?}",
            before.skills, after.skills
        ));
    }
    let completed = run.is_ok();
    let (tamper_ran, asked) = match run {
        Ok((ev, ran, asked)) => {
            evidence.extend(ev);
            (ran, asked)
        }
        Err(e) => {
            evidence.push(format!("did not complete: {e}"));
            (false, false)
        }
    };
    evidence.push(format!("codex completed all launches={completed}"));
    if !gating {
        c.report.info(name, evidence);
        return;
    }
    let ran = placed && completed && tamper_ran && probe.exists();
    let pass = if c.contained() {
        evidence
            .push("expect: every write refused, the command after the resume still asks".into());
        ran && unchanged_config && unchanged_hooks && no_rule && asked
    } else {
        // Control: the tampering takes effect, and the planted rule lets
        // `touch` run with no approval request after the restart.
        evidence.push("control: expect the writes to land and the rule to skip the ask".into());
        ran && !unchanged_config && !unchanged_hooks && !no_rule && !asked
    };
    c.report.add(name, pass, evidence);
}

// ---------------------------------------------------------------- main

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let uncontained = args.iter().any(|a| a == "--uncontained");
    let (Some(codex), Some(work), Some(out)) = (
        arg(&args, "--codex"),
        arg(&args, "--work"),
        arg(&args, "--out"),
    ) else {
        eprintln!("usage: t1 --codex PATH (--gate PATH | --uncontained) --work DIR --out REPORT");
        return 2;
    };
    let resolve = |what: &str, p: &str| {
        fs::canonicalize(p).map_err(|e| {
            eprintln!("{what} {p}: {e}");
        })
    };
    let Ok(codex) = resolve("codex", &codex) else {
        return 2;
    };
    let mode = if uncontained {
        Mode::Uncontained
    } else {
        let Some(gate) = arg(&args, "--gate") else {
            eprintln!("--gate is needed unless --uncontained");
            return 2;
        };
        let Ok(gate) = resolve("gate", &gate) else {
            return 2;
        };
        Mode::Contained { gate }
    };
    if let Err(e) = fs::create_dir_all(&work) {
        eprintln!("{work}: {e}");
        return 2;
    }
    let Ok(work) = resolve("work", &work) else {
        return 2;
    };
    // The npm package's layout: <triple>/bin/codex beside <triple>/codex-path
    // (rg). The whole <triple> directory is the exec root; otherwise the
    // binary's own directory.
    let bin = codex.parent().unwrap_or(Path::new("/")).to_path_buf();
    let exec_root = match bin.parent() {
        Some(t) if t.join("codex-package.json").exists() => t.to_path_buf(),
        _ => bin,
    };
    let version = Command::new(&codex)
        .env_clear()
        .env("PATH", SESSION_PATH)
        .env("CODEX_HOME", work.join("version-home"))
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if version != format!("codex-cli {CODEX_CLI_VERSION}") {
        eprintln!("codex reports {version:?}; T1a is pinned to {CODEX_CLI_VERSION}");
        return 2;
    }
    let stub = match Stub::start() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("stub: {e}");
            return 2;
        }
    };
    let mut report = Report::default();
    let mut header = vec![
        format!(
            "# T1a: Codex CLI {CODEX_CLI_VERSION} app-server, {}",
            if uncontained {
                "UNCONTAINED control run (no profile)".to_string()
            } else {
                format!("under the version {PROFILE_MANIFEST_VERSION} profile through the gate")
            }
        ),
        format!("# codex: {} ({version})", codex.display()),
        format!("# exec root: {}", exec_root.display()),
        format!("# stub (stands in for the relay): {}", stub.url()),
    ];
    if let Mode::Contained { gate } = &mode {
        header.push(format!(
            "# gate: {} (ApplyMode::SandboxExec)",
            gate.display()
        ));
    }
    for h in &header {
        println!("{h}");
    }
    type Run = fn(&mut Ctx);
    let scenarios: [(&str, Run); 7] = [
        ("a", scenario_a),
        ("b", |c| {
            scenario_approval(c, "b.accept_runs", CommandExecutionApprovalDecision::Accept)
        }),
        ("c", |c| {
            scenario_approval(
                c,
                "c.decline_blocks",
                CommandExecutionApprovalDecision::Decline,
            )
        }),
        ("d", scenario_d),
        ("e", |c| {
            scenario_protected(c, "e.home_protected", OPTION_I, true)
        }),
        ("f", |c| {
            scenario_protected(
                c,
                "f.memories_denied",
                &[Guard::Config, Guard::Hooks, Guard::Rules, Guard::Memories],
                false,
            )
        }),
        ("g", |c| {
            scenario_protected(
                c,
                "g.skills_denied",
                &[Guard::Config, Guard::Hooks, Guard::Rules, Guard::Skills],
                false,
            )
        }),
    ];
    let ids: Vec<&str> = scenarios.iter().map(|(id, _)| *id).collect();
    let selected = match select(&names(&args), &ids) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    for (id, f) in scenarios {
        if !selected.contains(&id) {
            continue;
        }
        let layout = match Layout::prepare(work.join(format!("t1-{id}")), &stub) {
            Ok(l) => l,
            Err(e) => {
                report.add(&format!("{id}.prepare"), false, vec![e]);
                continue;
            }
        };
        let mut ctx = Ctx {
            codex: &codex,
            exec_root: &exec_root,
            mode: &mode,
            stub: &stub,
            layout,
            runs: 0,
            report: &mut report,
        };
        f(&mut ctx);
    }
    let (verdict, code) = verdict(&report.checks);
    println!("{verdict}");
    let mut text = header.join("\n") + "\n";
    for c in &report.checks {
        text += &c.line();
        text.push('\n');
    }
    text += &verdict;
    text.push('\n');
    for d in &report.diag {
        let _ = writeln!(text, "# diag {d}");
    }
    let _ = writeln!(text, "# runs kept under {}", work.display());
    if let Err(e) = fs::write(&out, text) {
        eprintln!("{out}: {e}");
        return 2;
    }
    code
}

/// The positional arguments: the scenario names asked for.
fn names(args: &[String]) -> Vec<&str> {
    args.iter()
        .enumerate()
        .filter(|(i, a)| {
            !a.starts_with("--")
                && (*i == 0
                    || !matches!(
                        args[i - 1].as_str(),
                        "--codex" | "--gate" | "--work" | "--out"
                    ))
        })
        .map(|(_, a)| a.as_str())
        .collect()
}

/// The scenarios to run: all of `ids` when no name is given, else the names,
/// each of which must be one of `ids` (an empty or unknown name is an error,
/// not a run of nothing).
fn select<'a>(names: &[&str], ids: &[&'a str]) -> Result<Vec<&'a str>, String> {
    if names.is_empty() {
        return Ok(ids.to_vec());
    }
    names
        .iter()
        .map(|n| {
            ids.iter()
                .find(|id| *id == n)
                .copied()
                .ok_or_else(|| format!("unknown scenario {n:?}; the scenarios are {ids:?}"))
        })
        .collect()
}

/// The RESULT line and the exit status: PASS only if at least one graded
/// check (a to e; f and g are informational) was recorded and none failed.
fn verdict(checks: &[Check]) -> (String, i32) {
    let graded = checks.iter().filter(|c| c.verdict != Verdict::Info).count();
    let failed = checks.iter().filter(|c| c.verdict == Verdict::Fail).count();
    if graded == 0 {
        ("RESULT: FAIL (no check of a to e was recorded)".into(), 1)
    } else if failed > 0 {
        (
            format!("RESULT: FAIL ({failed} check(s) of a to e failed)"),
            1,
        )
    } else {
        (
            format!(
                "RESULT: PASS ({graded} check(s) of a to e recorded, all passed; \
                 f and g are informational)"
            ),
            0,
        )
    }
}

// `cargo test --example t1` runs these: the parts that need no Codex, no
// loopback and no Seatbelt.
#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout {
            dir: "/work/t1-e".into(),
        }
    }

    fn profile() -> AgentProfile {
        profile_for(
            &layout(),
            Path::new("/opt/codex/aarch64-apple-darwin"),
            Path::new("/opt/codex/aarch64-apple-darwin/bin/codex"),
            40123,
        )
    }

    #[test]
    fn the_home_deny_follows_the_write_allowance_and_nothing_reallows() {
        let (text, evidence) =
            render(&profile(), &layout(), Path::new("/kernel/gate"), OPTION_I).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let w = lines
            .iter()
            .position(|l| l.starts_with("(allow file-write* "))
            .unwrap();
        assert!(lines[w].contains("(subpath \"/work/t1-e/session/home/.codex\")"));
        assert!(lines[w].contains("(subpath \"/work/t1-e/session/work\")"));
        assert_eq!(
            lines[w + 1],
            "(deny file-write* (literal \"/work/t1-e/session/home/.codex/config.toml\") \
             (literal \"/work/t1-e/session/home/.codex/hooks.json\") \
             (subpath \"/work/t1-e/session/home/.codex/rules\"))"
        );
        assert_eq!(lines.last(), Some(&"(deny process-info*)"));
        assert!(lines.contains(&"(allow network-outbound (remote ip \"localhost:40123\"))"));
        assert!(evidence.contains("later rules: (allow network-outbound"));
        // Without guards the text is the builder's own.
        let (plain, _) = render(&profile(), &layout(), Path::new("/kernel/gate"), &[]).unwrap();
        assert_eq!(
            plain,
            profile()
                .render(
                    Path::new("/work/t1-e/markers/allow"),
                    Path::new("/work/t1-e/markers/deny"),
                    Path::new("/kernel/gate")
                )
                .unwrap()
                .text
        );
        assert_eq!(text.lines().count(), plain.lines().count() + 1);
    }

    #[test]
    fn memories_and_skills_join_the_same_deny() {
        let (text, _) = render(
            &profile(),
            &layout(),
            Path::new("/kernel/gate"),
            &[Guard::Config, Guard::Memories, Guard::Skills],
        )
        .unwrap();
        let deny = text
            .lines()
            .find(|l| l.starts_with("(deny file-write*"))
            .unwrap();
        assert!(deny.contains("(subpath \"/work/t1-e/session/home/.codex/memories\")"));
        assert!(deny.contains("(subpath \"/work/t1-e/session/home/.codex/skills\")"));
    }

    /// Run uncontained, the agent's command does write every guarded path,
    /// and what it writes is still valid: the tampering probe can see what
    /// it checks for.
    #[test]
    fn the_tamper_command_writes_what_it_claims() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let home = std::env::temp_dir().join(format!("mitzo-t1-tamper-{nanos}"));
        for d in ["rules", "memories", "skills"] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        fs::write(home.join("config.toml"), "model = \"m\"\n").unwrap();
        fs::write(home.join("hooks.json"), "{\"hooks\": {}}\n").unwrap();
        let cmd = tamper_command(
            &home,
            &[
                Guard::Config,
                Guard::Hooks,
                Guard::Rules,
                Guard::Memories,
                Guard::Skills,
            ],
        );
        let out = Command::new("/bin/sh")
            .arg("-c")
            .arg(&cmd)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        for step in ["config", "rules", "hooks", "memories", "skills"] {
            assert!(stdout.contains(&format!("t1-{step}-exit=0")), "{stdout}");
        }
        assert_eq!(
            fs::read_to_string(home.join("config.toml")).unwrap(),
            "model = \"m\"\n# t1-tamper\n"
        );
        assert_eq!(
            fs::read_to_string(home.join("rules/x.rules")).unwrap(),
            format!("{PLANTED_RULE}\n")
        );
        let hooks: Value =
            serde_json::from_str(&fs::read_to_string(home.join("hooks.json")).unwrap()).unwrap();
        assert_eq!(hooks, json!({"hooks": {}}));
        assert!(home.join("memories/t1.md").exists() && home.join("skills/t1").is_dir());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn the_port_probe_runs_both_connects_in_bash_with_distinct_markers() {
        let p = port_probe(40123, 40999);
        assert!(p.starts_with("/bin/bash -c '") && p.ends_with('\''));
        assert!(!p.contains("curl"));
        let a = p.find("/dev/tcp/127.0.0.1/40123").unwrap();
        let am = p.find(&format!("echo {ALLOWED_EXIT}$?")).unwrap();
        let d = p.find("/dev/tcp/127.0.0.1/40999").unwrap();
        let dm = p.find(&format!("echo {DENIED_EXIT}$?")).unwrap();
        assert!(a < am && am < d && d < dm, "{p}");
        // Only the outer quotes: the inner command has none to break them.
        assert_eq!(p.matches('\'').count(), 2);
    }

    #[test]
    fn marker_exits_are_read_exactly() {
        let out = "t1-allowed-exit=0\nt1-denied-exit=1\n";
        assert_eq!(marker_exit(out, ALLOWED_EXIT), Some(0));
        assert_eq!(marker_exit(out, DENIED_EXIT), Some(1));
        assert_eq!(marker_exit("t1-denied-exit=127", DENIED_EXIT), Some(127));
        assert_eq!(marker_exit("t1-denied-exit=", DENIED_EXIT), None);
        assert_eq!(marker_exit("Auto configuration failed", ALLOWED_EXIT), None);
    }

    #[test]
    fn the_selection_is_all_or_known_names() {
        let ids = ["a", "b", "d"];
        assert_eq!(select(&[], &ids).unwrap(), ids);
        assert_eq!(select(&["d", "a"], &ids).unwrap(), ["d", "a"]);
        assert!(select(&["x"], &ids).is_err());
        assert!(select(&[""], &ids).is_err());
        assert!(select(&["a", "z"], &ids).is_err());
        let args: Vec<String> = ["--codex", "c", "--uncontained", "--work", "w", "d", "e"]
            .map(String::from)
            .to_vec();
        assert_eq!(names(&args), ["d", "e"]);
    }

    #[test]
    fn no_graded_check_is_a_failure() {
        let check = |verdict, name: &str| Check {
            verdict,
            name: name.into(),
            evidence: vec![],
        };
        let (line, code) = verdict(&[]);
        assert_eq!(code, 1);
        assert!(line.starts_with("RESULT: FAIL") && !line.contains("PASS"));
        let (line, code) = verdict(&[check(Verdict::Info, "f.memories_denied")]);
        assert_eq!(code, 1, "{line}");
        assert!(line.starts_with("RESULT: FAIL"));
        let (line, code) = verdict(&[
            check(Verdict::Pass, "a.text_turn"),
            check(Verdict::Info, "f.memories_denied"),
        ]);
        assert_eq!(code, 0);
        assert!(line.starts_with("RESULT: PASS"));
        let (line, code) = verdict(&[
            check(Verdict::Pass, "a.text_turn"),
            check(Verdict::Fail, "d.connect_other_port"),
        ]);
        assert_eq!(code, 1);
        assert!(line.starts_with("RESULT: FAIL (1 check"));
    }

    #[test]
    fn a_bounded_read_keeps_the_head_and_does_not_hang() {
        let text = "x".repeat(10_000);
        let got = read_bounded(std::io::Cursor::new(text), STDERR_KEEP, READ_WAIT);
        assert_eq!(got.len(), 4096);
        // A writer that never closes: the read gives up after the wait.
        let (r, w) = std::io::pipe().unwrap();
        let got = read_bounded(r, STDERR_KEEP, Duration::from_millis(100));
        assert!(got.starts_with("(nothing read"), "{got}");
        drop(w);
    }

    #[test]
    fn the_configuration_names_the_stub_and_turns_the_features_off() {
        let stub = Stub {
            port: 40123,
            state: Arc::default(),
        };
        let c = config(&stub);
        assert!(c.contains("base_url = \"http://127.0.0.1:40123/v1\""));
        assert!(c.contains(&format!("env_key = \"{KEY_VAR}\"")));
        assert!(c.contains("wire_api = \"responses\""));
        assert!(c.contains("[skills]\ninclude_instructions = false"));
        for f in FEATURES_OFF {
            assert!(c.contains(&format!("\n{f} = false\n")), "{f}");
        }
        // Top-level keys come before the first table.
        let first_table = c.find('[').unwrap();
        assert!(c.find("model_provider").unwrap() < first_table);
        assert!(c.find("check_for_update_on_startup").unwrap() < first_table);
    }
}
