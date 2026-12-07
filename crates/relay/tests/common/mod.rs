//! A stub TLS upstream and helpers. No test talks to a real provider.

#![allow(dead_code)]

use mitzo_relay::{
    AccessLog, Clock, Credential, CredentialKind, Limits, MemoryLog, Relay, RelayConfig,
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
    /// 200 with a body of this many bytes.
    Big(usize),
    /// Accept, read the request, then say nothing for this long.
    Stall(Duration),
    /// Send the response head, then stall.
    HeadThenStall(Duration),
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
    pub fn start() -> Stub {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&leaf_key, &ca, &ca_key)
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(ca.der().to_vec())).unwrap();
        let server = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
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
                std::thread::spawn(move || serve(conn, server, seen, mode));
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

    pub fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn serve(
    sock: TcpStream,
    server: Arc<rustls::ServerConfig>,
    seen: Arc<Mutex<Vec<Seen>>>,
    mode: Arc<Mutex<Mode>>,
) {
    sock.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let conn = rustls::ServerConnection::new(server).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, sock);
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        match tls.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let len: usize = head
        .split("\r\n")
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        match tls.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
        }
    }
    seen.lock().unwrap().push(Seen { head, body });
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
            let _ = tls.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n");
            let _ = tls.flush();
            std::thread::sleep(d);
            return;
        }
    };
    let _ = tls.write_all(&out);
    let _ = tls.flush();
    tls.conn.send_close_notify();
    let _ = tls.flush();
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
    pub policy: RequestPolicy,
    pub limits: Limits,
    pub clock: Option<Arc<dyn Clock>>,
    pub log: Option<Arc<dyn AccessLog>>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            kind: CredentialKind::OAuthBearer,
            secret: OAUTH_SECRET,
            expires_at: None,
            budget: 100,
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
    let mut cfg = RelayConfig::new(
        "test-session",
        stand_in.clone(),
        cred,
        stub.upstream(),
        o.budget,
        o.policy,
    );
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
