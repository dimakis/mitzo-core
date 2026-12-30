//! A stub TLS upstream and helpers. No test talks to a real provider.

#![allow(dead_code)]

use mitzo_crypto_provider::rcgen;
use mitzo_relay::control::RelayHost;
use mitzo_relay::{
    AccessLog, Clock, Credential, CredentialKind, HostLink, Limits, MemoryLog, Relay, RelayConfig,
    RelayHandle, RequestPolicy, StandIn, Upstream,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

pub const OAUTH_SECRET: &str = "relay-test-oauth-credential-QQQQ-zz";
pub const API_KEY_SECRET: &str = "relay-test-api-key-credential-WWWW-zz";

/// What the stub answers.
#[derive(Clone, Debug)]
pub enum Mode {
    /// 200 with a small JSON body and content-length.
    Ok,
    /// 200 with a chunked server-sent-event stream.
    Stream,
    /// 302 to another host.
    Redirect,
    /// This status with a small provider-shaped error body.
    Status(u16),
    /// 200 with a body of this many bytes.
    Big(usize),
    /// Accept, read the request, then say nothing for this long.
    Stall(Duration),
    /// Exactly these bytes, then keep the connection open this long.
    Raw(Vec<u8>, Duration),
    /// Send the response head, then stall.
    HeadThenStall(Duration),
    /// Behave like the Messages API for a harness: answer `count_tokens`,
    /// and answer a message request with text, or with one `Bash` tool call
    /// when the conversation asks for it (see [`model_reply`]).
    Model,
}

/// One request the stub received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub head: String,
    pub body: Vec<u8>,
}

impl Seen {
    /// Header values with this lower-case name.
    pub fn header(&self, name: &str) -> Vec<String> {
        self.head
            .split("\r\n")
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
            .collect()
    }

    /// Lower-case names of every header.
    pub fn header_names(&self) -> Vec<String> {
        self.head
            .split("\r\n")
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .map(|(k, _)| k.trim().to_ascii_lowercase())
            .collect()
    }

    pub fn request_line(&self) -> &str {
        self.head.split("\r\n").next().unwrap_or("")
    }
}

pub struct Stub {
    pub addr: SocketAddr,
    pub roots: rustls::RootCertStore,
    pub seen: Arc<Mutex<Vec<Seen>>>,
    pub mode: Arc<Mutex<Mode>>,
}

impl Stub {
    /// A stub upstream over TLS, as the relay requires.
    pub fn start() -> Stub {
        Self::start_with(true)
    }

    /// A plain-HTTP stub, for pointing a harness at it directly (capture only).
    pub fn start_plain() -> Stub {
        Self::start_with(false)
    }

    fn start_with(tls: bool) -> Stub {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&leaf_key, &issuer)
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(ca.der().to_vec())).unwrap();
        let provider = mitzo_crypto_provider::tls_provider();
        let server = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
            )
            .unwrap();
        let server = Arc::new(server);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mode = Arc::new(Mutex::new(Mode::Ok));
        let (s2, m2) = (seen.clone(), mode.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let (server, seen, mode) = (server.clone(), s2.clone(), m2.clone());
                std::thread::spawn(move || {
                    conn.set_read_timeout(Some(Duration::from_secs(10))).ok();
                    if tls {
                        let c = rustls::ServerConnection::new(server).unwrap();
                        let mut s = rustls::StreamOwned::new(c, conn);
                        serve(&mut s, &seen, &mode);
                        s.conn.send_close_notify();
                        let _ = s.flush();
                    } else {
                        let mut s = conn;
                        serve(&mut s, &seen, &mode);
                    }
                });
            }
        });
        Stub {
            addr,
            roots,
            seen,
            mode,
        }
    }

    pub fn upstream(&self) -> Upstream {
        Upstream::with_roots("localhost", self.addr.port(), self.roots.clone()).unwrap()
    }

    /// The stub as a base URL with a path prefix, as an account's gateway.
    pub fn upstream_at(&self, prefix: &str) -> Upstream {
        let base =
            mitzo_relay::BaseUrl::parse(&format!("https://localhost:{}{prefix}", self.addr.port()))
                .unwrap();
        Upstream::at(&base, self.roots.clone()).unwrap()
    }

    pub fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// Read one request (content-length or chunked body) and answer per mode.
fn serve<S: Read + Write>(s: &mut S, seen: &Mutex<Vec<Seen>>, mode: &Mutex<Mode>) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let header = |name: &str| {
        head.split("\r\n")
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_ascii_lowercase())
    };
    let mut rest = buf[head_end..].to_vec();
    let body = if header("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        let mut body = Vec::new();
        loop {
            while !rest.windows(2).any(|w| w == b"\r\n") {
                match s.read(&mut tmp) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => rest.extend_from_slice(&tmp[..n]),
                }
            }
            let i = rest.windows(2).position(|w| w == b"\r\n").unwrap();
            let size_line = String::from_utf8_lossy(&rest[..i]).to_string();
            let n = usize::from_str_radix(size_line.split(';').next().unwrap_or("0").trim(), 16)
                .unwrap_or(0);
            while rest.len() < i + 2 + n + 2 {
                match s.read(&mut tmp) {
                    Ok(0) | Err(_) => return,
                    Ok(m) => rest.extend_from_slice(&tmp[..m]),
                }
            }
            body.extend_from_slice(&rest[i + 2..i + 2 + n]);
            rest.drain(..i + 2 + n + 2);
            if n == 0 {
                break body;
            }
        }
    } else {
        let len: usize = header("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        while rest.len() < len {
            match s.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => rest.extend_from_slice(&tmp[..n]),
            }
        }
        rest
    };
    let request_line = head.split("\r\n").next().unwrap_or("").to_string();
    seen.lock().unwrap().push(Seen {
        head,
        body: body.clone(),
    });
    let mode = mode.lock().unwrap().clone();
    let out: Vec<u8> = match mode {
        Mode::Ok => {
            let b = r#"{"type":"message","content":[{"type":"text","text":"stub-ok"}]}"#;
            format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", b.len(), b).into_bytes()
        }
        Mode::Stream => {
            let mut o = b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n".to_vec();
            for ev in ["event: message_start\ndata: {}\n\n", "event: content_block_delta\ndata: {\"text\":\"stub-ok\"}\n\n", "event: message_stop\ndata: {}\n\n"] {
                o.extend_from_slice(format!("{:x}\r\n{}\r\n", ev.len(), ev).as_bytes());
            }
            o.extend_from_slice(b"0\r\n\r\n");
            o
        }
        Mode::Status(s) => {
            let b = r#"{"type":"error","error":{"type":"stub_error","message":"stub"}}"#;
            format!("HTTP/1.1 {s} Stub\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", b.len(), b).into_bytes()
        }
        Mode::Redirect => b"HTTP/1.1 302 Found\r\nlocation: https://elsewhere.example.com/v1/messages\r\ncontent-length: 0\r\n\r\n".to_vec(),
        Mode::Big(n) => {
            let mut o = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", n).into_bytes();
            o.resize(o.len() + n, b'x');
            o
        }
        Mode::Stall(d) => {
            std::thread::sleep(d);
            return;
        }
        Mode::HeadThenStall(d) => {
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n");
            let _ = s.flush();
            std::thread::sleep(d);
            return;
        }
        Mode::Raw(bytes, open) => {
            let _ = s.write_all(&bytes);
            let _ = s.flush();
            std::thread::sleep(open);
            return;
        }
        Mode::Model => model_reply(&request_line, &body),
    };
    let _ = s.write_all(&out);
    let _ = s.flush();
}

/// Text that makes the model stub answer with a `Bash` tool call.
pub const TOOL_MARKER: &str = "CAPTURE_TOOL_TURN";
/// Text that makes the model stub start a subagent (`Task` or `Agent`).
pub const SUBAGENT_MARKER: &str = "CAPTURE_SUBAGENT_TURN";
/// `CAPTURE_IMAGE_TURN=<absolute path>` makes the stub `Read` that file.
pub const IMAGE_MARKER: &str = "CAPTURE_IMAGE_TURN=";
/// Text that makes the stub report a nearly full context window.
pub const HIGH_USAGE_MARKER: &str = "CAPTURE_HIGH_USAGE_TURN";

/// Text that makes the stub load a deferred tool with `ToolSearch`.
pub const TOOL_SEARCH_MARKER: &str = "CAPTURE_TOOL_SEARCH_TURN";
/// The tool it loads: one Claude Code 2.1.322 defers by default.
pub const DEFERRED_TOOL: &str = "CronList";

/// The path written after `marker` in `text`, up to a space or quote.
fn marked_path(text: &str, marker: &str) -> Option<String> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let path: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\\')
        .collect();
    (!path.is_empty()).then_some(path)
}

/// A minimal Messages API response for a harness under test. A message
/// request whose newest user turn contains [`TOOL_MARKER`] (and no tool
/// result yet) gets one `Bash` tool call; anything else gets text.
pub fn model_reply(request_line: &str, body: &[u8]) -> Vec<u8> {
    let json = |status: &str, b: String| {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nrequest-id: req_stub\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}",
            b.len()
        )
        .into_bytes()
    };
    let path = request_line.split(' ').nth(1).unwrap_or("");
    let path = path.split('?').next().unwrap_or("");
    if path.ends_with("/count_tokens") {
        return json("200 OK", r#"{"input_tokens":10}"#.to_string());
    }
    if path != "/v1/messages" {
        return json(
            "404 Not Found",
            r#"{"type":"error","error":{"type":"not_found_error","message":"stub"}}"#.to_string(),
        );
    }
    let req: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    let model = req["model"].as_str().unwrap_or("stub-model").to_string();
    let last_user = req["messages"]
        .as_array()
        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
        .cloned()
        .unwrap_or_default();
    let last_text = last_user["content"].to_string();
    let has_result = last_text.contains("tool_result");
    let has_tool = |name: &str| {
        req["tools"]
            .as_array()
            .is_some_and(|t| t.iter().any(|x| x["name"] == name))
    };
    let subagent_tool = ["Task", "Agent"].into_iter().find(|n| has_tool(n));
    let tool_use = |name: &str, input: serde_json::Value| serde_json::json!({"type": "tool_use", "id": "toolu_stub_1", "name": name, "input": input});
    let block = if has_result {
        serde_json::json!({"type": "text", "text": "capture-ok"})
    } else if last_text.contains(TOOL_MARKER) && has_tool("Bash") {
        tool_use(
            "Bash",
            serde_json::json!({"command": "echo capture-tool-ok", "description": "capture probe"}),
        )
    } else if let (true, Some(task)) = (last_text.contains(SUBAGENT_MARKER), subagent_tool) {
        tool_use(
            task,
            serde_json::json!({"description": "capture probe", "prompt": "Reply with one word.",
                "subagent_type": "general-purpose"}),
        )
    } else if last_text.contains(TOOL_SEARCH_MARKER) && has_tool("ToolSearch") {
        tool_use(
            "ToolSearch",
            serde_json::json!({"query": format!("select:{DEFERRED_TOOL}"), "max_results": 5}),
        )
    } else if let (Some(path), true) = (marked_path(&last_text, IMAGE_MARKER), has_tool("Read")) {
        tool_use("Read", serde_json::json!({"file_path": path}))
    } else {
        serde_json::json!({"type": "text", "text": "capture-ok"})
    };
    let stop = if block["type"] == "tool_use" {
        "tool_use"
    } else {
        "end_turn"
    };
    // Report near-full context when asked, to provoke automatic compaction.
    let input_tokens = if last_text.contains(HIGH_USAGE_MARKER) {
        195_000
    } else {
        10
    };
    let usage = serde_json::json!({"input_tokens": input_tokens, "output_tokens": 5});
    if !req["stream"].as_bool().unwrap_or(false) {
        let b = serde_json::json!({"id": "msg_stub", "type": "message", "role": "assistant",
            "model": model, "content": [block], "stop_reason": stop, "stop_sequence": null,
            "usage": usage});
        return json("200 OK", b.to_string());
    }
    let mut ev: Vec<(&str, serde_json::Value)> = vec![(
        "message_start",
        serde_json::json!({"type": "message_start", "message": {"id": "msg_stub",
            "type": "message", "role": "assistant", "model": model, "content": [],
            "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 10, "output_tokens": 1}}}),
    )];
    let (start, delta) = if block["type"] == "tool_use" {
        let mut start = block.clone();
        start["input"] = serde_json::json!({});
        (
            start,
            serde_json::json!({"type": "input_json_delta", "partial_json": block["input"].to_string()}),
        )
    } else {
        (
            serde_json::json!({"type": "text", "text": ""}),
            serde_json::json!({"type": "text_delta", "text": block["text"]}),
        )
    };
    ev.push((
        "content_block_start",
        serde_json::json!({"type": "content_block_start", "index": 0, "content_block": start}),
    ));
    ev.push((
        "content_block_delta",
        serde_json::json!({"type": "content_block_delta", "index": 0, "delta": delta}),
    ));
    ev.push((
        "content_block_stop",
        serde_json::json!({"type": "content_block_stop", "index": 0}),
    ));
    ev.push((
        "message_delta",
        serde_json::json!({"type": "message_delta",
            "delta": {"stop_reason": stop, "stop_sequence": null}, "usage": {"output_tokens": 5}}),
    ));
    ev.push(("message_stop", serde_json::json!({"type": "message_stop"})));
    let mut out = String::from(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nrequest-id: req_stub\r\nconnection: close\r\n\r\n",
    );
    for (e, d) in ev {
        out.push_str(&format!("event: {e}\ndata: {d}\n\n"));
    }
    out.into_bytes()
}

/// A clock the test moves by hand.
pub struct ManualClock(pub Mutex<SystemTime>);

impl ManualClock {
    pub fn new() -> Arc<Self> {
        Arc::new(ManualClock(Mutex::new(SystemTime::now())))
    }
    pub fn now_plus(&self, d: Duration) -> SystemTime {
        *self.0.lock().unwrap() + d
    }
    pub fn advance(&self, d: Duration) {
        *self.0.lock().unwrap() += d;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

pub struct Fixture {
    pub relay: RelayHandle,
    pub stub: Stub,
    pub stand_in: StandIn,
    pub log: Arc<MemoryLog>,
}

pub struct Options {
    pub kind: CredentialKind,
    pub secret: &'static str,
    pub expires_at: Option<SystemTime>,
    pub budget: u64,
    /// The host to ask; when set, `budget` is not used.
    pub host: Option<Arc<dyn RelayHost>>,
    pub policy: RequestPolicy,
    pub limits: Limits,
    pub clock: Option<Arc<dyn Clock>>,
    pub log: Option<Arc<dyn AccessLog>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            kind: CredentialKind::AnthropicOauth,
            secret: OAUTH_SECRET,
            expires_at: None,
            budget: 100,
            host: None,
            policy: RequestPolicy::new(&["test-model-a"]),
            limits: Limits::default(),
            clock: None,
            log: None,
        }
    }
}

pub fn fixture(o: Options) -> Fixture {
    let stub = Stub::start();
    let stand_in = StandIn::generate().unwrap();
    let now = o
        .clock
        .as_ref()
        .map(|c| c.now())
        .unwrap_or_else(SystemTime::now);
    let cred = Credential::enrol(o.kind, o.secret.as_bytes(), o.expires_at, now).unwrap();
    let mut cfg = match o.host {
        Some(h) => RelayConfig::with_host(
            "test-session",
            stand_in.clone(),
            cred,
            stub.upstream(),
            HostLink::embedded(h),
            o.policy,
        ),
        None => RelayConfig::new(
            "test-session",
            stand_in.clone(),
            cred,
            stub.upstream(),
            o.budget,
            o.policy,
        ),
    };
    cfg.limits = o.limits;
    if let Some(c) = o.clock {
        cfg.clock = c;
    }
    let mem = Arc::new(MemoryLog::default());
    let log: Arc<dyn AccessLog> = match o.log {
        Some(l) => l,
        None => mem.clone(),
    };
    let relay = Relay::bind(cfg, log).unwrap().spawn().unwrap();
    Fixture {
        relay,
        stub,
        stand_in,
        log: mem,
    }
}

/// A parsed relay response.
#[derive(Debug)]
pub struct Resp {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// Send raw bytes to the relay and read until it closes.
pub fn raw(addr: SocketAddr, req: &[u8]) -> Resp {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let _ = s.write_all(req);
    let _ = s.shutdown(Shutdown::Write);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    parse(out)
}

pub fn parse(out: Vec<u8>) -> Resp {
    let end = out
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
        .unwrap_or(out.len());
    let head = String::from_utf8_lossy(&out[..end]).to_string();
    let status = head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0);
    Resp {
        status,
        head,
        body: out[end..].to_vec(),
    }
}

/// A POST with a JSON body and the given auth header line (or none).
pub fn post(addr: SocketAddr, target: &str, auth: Option<&str>, body: &str) -> Resp {
    let auth = auth.map(|a| format!("{a}\r\n")).unwrap_or_default();
    let req = format!(
        "POST {target} HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\nanthropic-version: 2023-06-01\r\n{auth}content-length: {}\r\n\r\n{body}",
        body.len()
    );
    raw(addr, req.as_bytes())
}

pub fn get(addr: SocketAddr, target: &str, auth: Option<&str>) -> Resp {
    let auth = auth.map(|a| format!("{a}\r\n")).unwrap_or_default();
    raw(
        addr,
        format!("GET {target} HTTP/1.1\r\nhost: 127.0.0.1\r\n{auth}\r\n").as_bytes(),
    )
}

pub fn bearer(s: &StandIn) -> String {
    format!("authorization: Bearer {}", s.expose())
}

pub const MSG: &str =
    r#"{"model":"test-model-a","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#;
