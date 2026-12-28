//! A stub model provider: the relay's upstream in a harness run.
//!
//! The relay only talks TLS to a fixed upstream, so the stub is a TLS server on
//! loopback with a certificate for `localhost` signed by a CA generated for this
//! stub alone. [`StubUpstream::upstream`] gives the relay an [`Upstream`] that
//! trusts exactly that CA. Nothing here makes a network call beyond loopback.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use mitzo_crypto_provider::rcgen;
use mitzo_harness::ModelApi;
use mitzo_relay::Upstream;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};

/// Largest request head the stub reads.
const MAX_HEAD: usize = 64 * 1024;
/// Largest request body the stub reads.
const MAX_BODY: usize = 32 * 1024 * 1024;
/// How long one connection may stay silent.
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// One request the stub received from the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamRequest {
    pub method: String,
    /// The request target, including any query string.
    pub target: String,
    /// Header names in lower case, with their values, in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl UpstreamRequest {
    /// The target without its query string.
    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }

    /// Values of the header `name` (compared case-insensitively).
    pub fn header(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
}

/// What the stub sends back. It always adds `content-length` and
/// `connection: close`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StubResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    /// Send the head and the first `.0` bytes of the body, then wait `.1`
    /// before sending the rest: a reply whose content has started but whose
    /// stream has not ended. The wait is capped at the stub's I/O timeout.
    pub pause: Option<(usize, Duration)>,
}

impl StubResponse {
    /// A JSON response.
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        StubResponse {
            status,
            content_type: "application/json".into(),
            body: body.into().into_bytes(),
            pause: None,
        }
    }
}

/// Decides the stub's answer to each request.
pub type Responder = Arc<dyn Fn(&UpstreamRequest) -> StubResponse + Send + Sync>;

/// A Messages API stand-in that answers every message with one text block,
/// `reply`, streamed or not as the request asks, and every token count with
/// 10. Other paths get a 404 error body.
pub fn messages_responder(reply: &str) -> Responder {
    let reply = reply.to_string();
    Arc::new(move |req: &UpstreamRequest| messages_reply(&reply, req))
}

/// A [`ModelApi`] the stub model does not answer in yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsupportedModelApi(pub ModelApi);

impl std::fmt::Display for UnsupportedModelApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the stub model does not answer in {} yet",
            self.0.as_str()
        )
    }
}

impl std::error::Error for UnsupportedModelApi {}

/// The stub model for a harness that speaks `api` (its descriptor's
/// [`mitzo_harness::HarnessDescriptor::model_api`]), answering every model
/// request with `reply`.
///
/// Only [`ModelApi::AnthropicMessages`] is implemented
/// ([`messages_responder`]). The OpenAI dialects return
/// [`UnsupportedModelApi`] rather than an answer in the wrong dialect: they
/// are to be written from captured fixtures (the Responses provider is slice
/// R2), and a harness launched against a stub it cannot read would fail for
/// a reason that is not the one under test. The scripted stub
/// ([`crate::script_responder`]) renders Responses, from the Codex captures'
/// stub, and refuses Chat Completions.
pub fn stub_responder(api: ModelApi, reply: &str) -> Result<Responder, UnsupportedModelApi> {
    match api {
        ModelApi::AnthropicMessages => Ok(messages_responder(reply)),
        ModelApi::OpenAiResponses | ModelApi::OpenAiChat => Err(UnsupportedModelApi(api)),
    }
}

fn messages_reply(reply: &str, req: &UpstreamRequest) -> StubResponse {
    if req.path() == "/v1/messages/count_tokens" {
        return StubResponse::json(200, r#"{"input_tokens":10}"#);
    }
    if req.path() != "/v1/messages" {
        return StubResponse::json(
            404,
            r#"{"type":"error","error":{"type":"not_found_error","message":"stub"}}"#,
        );
    }
    let body: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or_default();
    let model = body["model"].as_str().unwrap_or("stub-model");
    let usage = serde_json::json!({"input_tokens": 10, "output_tokens": 5});
    if body["stream"] != serde_json::Value::Bool(true) {
        let msg = serde_json::json!({
            "id": "msg_stub", "type": "message", "role": "assistant", "model": model,
            "content": [{"type": "text", "text": reply}],
            "stop_reason": "end_turn", "stop_sequence": null, "usage": usage,
        });
        return StubResponse::json(200, msg.to_string());
    }
    let events = [
        (
            "message_start",
            serde_json::json!({"type": "message_start", "message": {
                "id": "msg_stub", "type": "message", "role": "assistant", "model": model,
                "content": [], "stop_reason": null, "stop_sequence": null,
                "usage": {"input_tokens": 10, "output_tokens": 1}}}),
        ),
        (
            "content_block_start",
            serde_json::json!({"type": "content_block_start", "index": 0,
                "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta",
            serde_json::json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": reply}}),
        ),
        (
            "content_block_stop",
            serde_json::json!({"type": "content_block_stop", "index": 0}),
        ),
        (
            "message_delta",
            serde_json::json!({"type": "message_delta",
                "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                "usage": {"output_tokens": 5}}),
        ),
        ("message_stop", serde_json::json!({"type": "message_stop"})),
    ];
    let mut text = String::new();
    for (name, data) in events {
        text.push_str(&format!("event: {name}\ndata: {data}\n\n"));
    }
    StubResponse {
        status: 200,
        content_type: "text/event-stream".into(),
        body: text.into_bytes(),
        pause: None,
    }
}

/// Why the stub could not start.
#[derive(Debug)]
pub enum StubError {
    /// Generating its certificate failed.
    Certificate(String),
    /// Building its TLS configuration failed.
    Tls(rustls::Error),
    /// Binding or configuring its listener failed.
    Io(io::Error),
}

impl std::fmt::Display for StubError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Certificate(e) => write!(f, "stub certificate: {e}"),
            Self::Tls(e) => write!(f, "stub TLS configuration: {e}"),
            Self::Io(e) => write!(f, "stub listener: {e}"),
        }
    }
}

impl std::error::Error for StubError {}

/// A running stub upstream. [`StubUpstream::stop`] (or dropping it) stops
/// accepting and waits for the accept loop to end.
pub struct StubUpstream {
    addr: SocketAddr,
    roots: rustls::RootCertStore,
    ca_pem: String,
    seen: Arc<Mutex<Vec<UpstreamRequest>>>,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for StubUpstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StubUpstream")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl StubUpstream {
    /// Start a TLS stub on `127.0.0.1` at an ephemeral port.
    pub fn start(responder: Responder) -> Result<StubUpstream, StubError> {
        let cert = |e: rcgen::Error| StubError::Certificate(e.to_string());
        let ca_key = rcgen::KeyPair::generate().map_err(cert)?;
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(cert)?;
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).map_err(cert)?;
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let leaf_key = rcgen::KeyPair::generate().map_err(cert)?;
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_string()])
            .map_err(cert)?
            .signed_by(&leaf_key, &issuer)
            .map_err(cert)?;
        let ca_pem = ca.pem();
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(ca.der().to_vec()))
            .map_err(StubError::Tls)?;
        let provider = mitzo_crypto_provider::tls_provider();
        let server = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(StubError::Tls)?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
            )
            .map_err(StubError::Tls)?;
        let server = Arc::new(server);

        let listener = TcpListener::bind("127.0.0.1:0").map_err(StubError::Io)?;
        let addr = listener.local_addr().map_err(StubError::Io)?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen2, stop2) = (seen.clone(), stop.clone());
        let accept = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let (server, seen, responder) = (server.clone(), seen2.clone(), responder.clone());
                std::thread::spawn(move || {
                    let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
                    let _ = conn.set_write_timeout(Some(IO_TIMEOUT));
                    let Ok(tls) = rustls::ServerConnection::new(server) else {
                        return;
                    };
                    let mut s = rustls::StreamOwned::new(tls, conn);
                    if let Some(req) = read_request(&mut s) {
                        let resp = responder(&req);
                        if let Ok(mut v) = seen.lock() {
                            v.push(req);
                        }
                        let _ = write_response(&mut s, &resp);
                    }
                    s.conn.send_close_notify();
                    let _ = s.flush();
                });
            }
        });
        Ok(StubUpstream {
            addr,
            roots,
            ca_pem,
            seen,
            stop,
            accept: Some(accept),
        })
    }

    /// The stub's address.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// An upstream for the relay: `localhost` at the stub's port, trusting
    /// only the stub's CA.
    pub fn upstream(&self) -> Result<Upstream, rustls::Error> {
        Upstream::with_roots("localhost", self.addr.port(), self.roots.clone())
    }

    /// The stub's CA certificate as PEM, for a relay in another process to
    /// trust the stub (and nothing else) as its upstream at
    /// `https://localhost:<port>`.
    pub fn ca_pem(&self) -> &str {
        &self.ca_pem
    }

    /// Every request received so far, in arrival order.
    pub fn requests(&self) -> Vec<UpstreamRequest> {
        self.seen.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Stop accepting connections. Requests already being answered finish on
    /// their own threads, each bounded by the stub's I/O timeout.
    pub fn stop(mut self) -> Vec<UpstreamRequest> {
        self.shutdown();
        self.requests()
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
    }
}

impl Drop for StubUpstream {
    fn drop(&mut self) {
        if self.accept.is_some() {
            self.shutdown();
        }
    }
}

/// Read one request with a `content-length` body (the relay always sends one).
fn read_request(s: &mut impl Read) -> Option<UpstreamRequest> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end - 4]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let len = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    if len > MAX_BODY {
        return None;
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        match s.read(&mut tmp) {
            Ok(0) | Err(_) => return None,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
        }
    }
    body.truncate(len);
    Some(UpstreamRequest {
        method,
        target,
        headers,
        body,
    })
}

fn write_response(s: &mut impl Write, r: &StubResponse) -> io::Result<()> {
    let reason = match r.status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {} {reason}\r\ncontent-type: {}\r\ncontent-length: {}\r\nrequest-id: req_stub\r\nconnection: close\r\n\r\n",
        r.status,
        r.content_type,
        r.body.len()
    );
    s.write_all(head.as_bytes())?;
    match r.pause {
        Some((at, wait)) if at < r.body.len() => {
            s.write_all(&r.body[..at])?;
            s.flush()?;
            std::thread::sleep(wait.min(IO_TIMEOUT));
            s.write_all(&r.body[at..])?;
        }
        _ => s.write_all(&r.body)?,
    }
    s.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(target: &str, body: &str) -> UpstreamRequest {
        UpstreamRequest {
            method: "POST".into(),
            target: target.into(),
            headers: vec![("x-api-key".into(), "k".into())],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn messages_reply_json_and_stream() {
        let r = messages_reply("hello", &req("/v1/messages?beta=true", r#"{"model":"m"}"#));
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "application/json");
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(v["content"][0]["text"], "hello");
        assert_eq!(v["model"], "m");

        let r = messages_reply(
            "hello",
            &req("/v1/messages", r#"{"model":"m","stream":true}"#),
        );
        assert_eq!(r.content_type, "text/event-stream");
        let text = String::from_utf8(r.body).unwrap();
        assert!(text.starts_with("event: message_start\n"));
        assert!(text.contains(r#""text":"hello""#));
        assert!(text.ends_with("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"));
    }

    #[test]
    fn messages_reply_tokens_and_unknown_paths() {
        let r = messages_reply("x", &req("/v1/messages/count_tokens", "{}"));
        assert_eq!(
            (r.status, r.body),
            (200, br#"{"input_tokens":10}"#.to_vec())
        );
        assert_eq!(messages_reply("x", &req("/v1/models", "")).status, 404);
    }

    #[test]
    fn the_stub_answers_by_model_api_and_refuses_one_it_cannot_speak() {
        let r = stub_responder(ModelApi::AnthropicMessages, "by-api").unwrap();
        let a = r(&req("/v1/messages", r#"{"model":"m"}"#));
        assert_eq!(
            a,
            messages_reply("by-api", &req("/v1/messages", r#"{"model":"m"}"#))
        );
        for api in [ModelApi::OpenAiResponses, ModelApi::OpenAiChat] {
            let e = stub_responder(api, "x").err();
            assert_eq!(e, Some(UnsupportedModelApi(api)));
            assert!(e.unwrap().to_string().contains(api.as_str()));
        }
    }

    #[test]
    fn reads_a_request_with_a_body() {
        let raw = b"POST /v1/messages?beta=true HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhelloEXTRA";
        let r = read_request(&mut &raw[..]).unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(r.path(), "/v1/messages");
        assert_eq!(r.header("HOST"), vec!["localhost"]);
        assert_eq!(r.body, b"hello");
        assert!(read_request(&mut &b"GET / HTTP/1.1\r\n"[..]).is_none());
        let short = b"POST / HTTP/1.1\r\ncontent-length: 9\r\n\r\nabc";
        assert!(read_request(&mut &short[..]).is_none());
    }

    #[test]
    fn writes_content_length_and_close() {
        let mut out = Vec::new();
        write_response(&mut out, &StubResponse::json(404, "{}")).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 404 Not Found\r\n"));
        assert!(text.contains("content-length: 2\r\n"));
        assert!(text.contains("connection: close\r\n"));
        assert!(text.ends_with("\r\n\r\n{}"));
    }
}
