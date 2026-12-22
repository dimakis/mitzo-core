//! The gateway end to end, over the real client transport: a transport
//! server over a fake command service and the client-events fake source,
//! reached through socket pairs, and the in-memory login store. The routes
//! are driven as HTTP requests without a listening socket.
//!
//! What these show: a request with no login, an expired login or a gateway
//! holding the wrong kernel credential is refused, and nothing reaches the
//! kernel; a command passes through unchanged and a retry gets the original
//! receipt; events arrive by cursor, with no gap or duplicate; and a login's
//! expiry ends only that device's requests and stream (brief test 6, against
//! the fake service; `src/tests/real_kernel.rs` runs it, with the kernel
//! note's mid-turn disconnect, against `mitzo-kerneld`'s daemon).

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use mitzo_client_events::event::{Event, Mode, SessionOpen, SessionOpening, StartKind};
use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::{Digest, Hub, HubConfig, Principal, ReadRules, SessionId as EvSessionId};
use mitzo_client_transport::ids::SessionId;
use mitzo_client_transport::state::{StateRequest, StateResult};
use mitzo_client_transport::wire::{
    Admitted, CallerName, Command, CommandParams, CommandRefusal, CommandRefusalCode,
    CommandResult, ReadRefusal, Receipt,
};
use mitzo_client_transport::{Authenticated, CredentialKey, Server, ServerConfig, Service};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::http::{App, router};
use crate::kernel::{Kernel, Pump, Timing};
use crate::logins::Logins;
use crate::logins::memory::MemoryLogins;
use crate::passphrase::PassphraseHash;
use crate::{Diagnostic, DiagnosticSink};

const OWNER_SECRET: &str = "owner-secret";
const SERVICE_SECRET: &str = "service-secret";
const PASSPHRASE: &str = "correct horse battery";
const WAIT: Duration = Duration::from_secs(5);
const TIMING: Timing = Timing {
    retry: Duration::from_millis(20),
    deadline: Duration::from_millis(500),
};

/// A command service with the kernel's once-only rule and nothing else. It
/// records every command it is handed.
#[derive(Default)]
struct FakeService {
    admitted: Mutex<HashMap<String, (Value, Receipt)>>,
    received: Mutex<Vec<CommandParams>>,
    effects: AtomicU64,
    /// If set, the next command waits on it before answering: a kernel that
    /// accepts and then does not answer.
    hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    /// Every current-state read it was asked, with its caller.
    state_reads: Mutex<Vec<(CallerName, StateRequest)>>,
    /// The cursor its current-state answers are as of: `start` if unset.
    state_cursor: Mutex<Option<mitzo_client_events::Cursor>>,
}

impl FakeService {
    fn received(&self) -> Vec<CommandParams> {
        self.received.lock().unwrap().clone()
    }
}

impl Service for FakeService {
    /// The current-state reads, from fixed state: see [`state::answer`].
    fn state(
        &self,
        caller: &CallerName,
        request: StateRequest,
    ) -> Result<StateResult, ReadRefusal> {
        self.state_reads
            .lock()
            .unwrap()
            .push((caller.clone(), request.clone()));
        state::answer(
            caller,
            request,
            self.state_cursor
                .lock()
                .unwrap()
                .unwrap_or(mitzo_client_events::Cursor::Start),
        )
    }

    fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated> {
        let key = match (caller, credential) {
            (CallerName::Owner, OWNER_SECRET) => CredentialKey(1),
            (CallerName::Service(n), SERVICE_SECRET) if n.as_str() == "gate" => CredentialKey(2),
            _ => return None,
        };
        Some(Authenticated {
            credential: key,
            owner: "o".parse().unwrap(),
            generation: 1,
        })
    }

    fn command(
        &self,
        caller: &CallerName,
        params: CommandParams,
    ) -> Result<CommandResult, CommandRefusal> {
        self.received.lock().unwrap().push(params.clone());
        let held = self.hold.lock().unwrap().take();
        if let Some(release) = held {
            let _ = release.recv();
        }
        if *caller != CallerName::Owner {
            return Err(CommandRefusal::new(CommandRefusalCode::Forbidden));
        }
        let canonical = serde_json::to_value(&params.command).unwrap();
        let mut admitted = self.admitted.lock().unwrap();
        if let Some((payload, receipt)) = admitted.get(params.id.as_str()) {
            if *payload == canonical {
                return Ok(CommandResult::Duplicate {
                    receipt: receipt.clone(),
                });
            }
            return Err(CommandRefusal::new(CommandRefusalCode::Mismatch));
        }
        let step = self.effects.fetch_add(1, Ordering::SeqCst) + 1;
        let receipt = Receipt {
            command: params.id.clone(),
            step,
            admitted: Admitted::Applied,
        };
        admitted.insert(params.id.to_string(), (canonical, receipt.clone()));
        Ok(CommandResult::Admitted { receipt })
    }
}

struct Rig {
    server: Server,
    service: Arc<FakeService>,
    source: Arc<FakeSource>,
    hub: Hub,
    app: Arc<App>,
    pump: Option<Pump>,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
}

impl Rig {
    fn new() -> Self {
        Self::with_credential(OWNER_SECRET)
    }

    fn with_credential(credential: &str) -> Self {
        Self::with_config(credential, HubConfig::default())
    }

    fn with_config(credential: &str, config: HubConfig) -> Self {
        Self::build(credential, config, false)
    }

    /// With the deliverer of the owner's messages, over a store in memory.
    fn with_deliverer() -> Self {
        Self::build(OWNER_SECRET, HubConfig::default(), true)
    }

    fn build(credential: &str, config: HubConfig, deliverer: bool) -> Self {
        let source = Arc::new(FakeSource::new(1, 1_000));
        let hub = Hub::new(source.clone(), ReadRules::default(), config);
        let service = Arc::new(FakeService::default());
        let server = Server::new(
            service.clone(),
            hub.clone(),
            ServerConfig {
                poll: Duration::from_millis(20),
                ..ServerConfig::default()
            },
            Arc::new(|_| {}),
        );
        let diags = Arc::new(Mutex::new(Vec::new()));
        let d = diags.clone();
        let diag: DiagnosticSink = Arc::new(move |x| d.lock().unwrap().push(x));
        let s = server.clone();
        let kernel = Kernel::with_timing(
            Arc::new(move || {
                let (ours, theirs) = UnixStream::pair()?;
                s.attach(theirs)?;
                Ok(ours)
            }),
            credential.to_owned(),
            diag.clone(),
            TIMING,
        );
        let deliverer = deliverer.then(|| {
            crate::deliver::spawn(
                crate::outbox::Outbox::Memory(Arc::default()),
                kernel.clone(),
                crate::outbox::HoldFile::new(None),
                diag.clone(),
                Duration::from_millis(50),
            )
            .expect("no hold file")
        });
        let pump = kernel.start_subscription().unwrap();
        let mut app = App::new(
            kernel,
            Logins::Memory(MemoryLogins::default()),
            PassphraseHash::hash_with(PASSPHRASE, 1_000).unwrap(),
            24,
            diag,
        );
        app.recheck = Duration::from_millis(50);
        app.deliverer = deliverer;
        app.index_wait = Duration::from_millis(500);
        Self {
            server,
            service,
            source,
            hub,
            app: Arc::new(app),
            pump: Some(pump),
            diags,
        }
    }

    fn memory(&self) -> &MemoryLogins {
        match &self.app.logins {
            Logins::Memory(m) => m,
            Logins::Postgres(_) => unreachable!(),
        }
    }

    async fn call(&self, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Value) {
        let r = router(self.app.clone()).oneshot(req).await.unwrap();
        let status = r.status();
        let headers = r.headers().clone();
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, headers, body)
    }

    async fn sign_in(&self) -> String {
        let (status, headers, _) = self
            .call(post(
                "/api/sign-in",
                None,
                json!({"passphrase": PASSPHRASE, "device": "phone"}),
            ))
            .await;
        assert_eq!(status, StatusCode::OK);
        let cookie = headers
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(cookie.contains("HttpOnly") && cookie.contains("Secure"));
        assert!(cookie.contains("SameSite=Strict"));
        cookie.split(';').next().unwrap().to_owned()
    }

    async fn command(&self, cookie: Option<&str>, cmd: &CommandParams) -> (StatusCode, Value) {
        let (s, _, b) = self
            .call(post(
                "/api/command",
                cookie,
                serde_json::to_value(cmd).unwrap(),
            ))
            .await;
        (s, b)
    }

    async fn events(&self, cookie: Option<&str>, after: &str, last: Option<&str>) -> Stream {
        let mut req = Request::get(format!("/api/events?after={after}"));
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        if let Some(l) = last {
            req = req.header("last-event-id", l);
        }
        let r = router(self.app.clone())
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        Stream {
            status: r.status(),
            body: r.into_body(),
            buf: String::new(),
        }
    }

    /// Opens session `s`: one step, `session.opening` then `session.open`.
    fn open_session(&self, s: &str) {
        let sid = EvSessionId::new(s).unwrap();
        let opening = Event::SessionOpening(SessionOpening {
            instance: 1,
            backend: "macos-local".into(),
            manifest_digest: digest(1),
            launch_digest: digest(2),
            instructions_digest: None,
            mode: Mode::Agent,
            overrides: vec![],
            opened_by: Principal::Owner,
            opened_for: None,
            start_kind: StartKind::Resume,
        });
        self.source
            .commit(
                &self.hub,
                vec![
                    (Some(sid.clone()), opening),
                    (Some(sid), Event::SessionOpen(SessionOpen { instance: 1 })),
                ],
            )
            .unwrap();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(p) = self.pump.take() {
            p.stop();
        }
        self.server.shutdown(Duration::from_millis(200));
    }
}

fn digest(b: u8) -> Digest {
    Digest::new(format!("sha256:{}", format!("{b:02x}").repeat(32))).unwrap()
}

fn post(path: &str, cookie: Option<&str>, body: Value) -> Request<Body> {
    let mut r = Request::post(path).header(header::CONTENT_TYPE, "application/json");
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::from(body.to_string())).unwrap()
}

fn close_cmd(id: &str, expect: u64) -> CommandParams {
    CommandParams {
        id: id.parse().unwrap(),
        owner: "o".parse().unwrap(),
        generation: 1,
        command: Command::Close {
            session: SessionId(7),
            expect,
        },
    }
}

fn gateway_code(body: &Value) -> &str {
    body["gateway"]["code"].as_str().unwrap()
}

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Sse {
    event: String,
    id: Option<String>,
    data: String,
}

struct Stream {
    status: StatusCode,
    body: Body,
    buf: String,
}

impl Stream {
    /// The next event that is not a keep-alive comment, or `None` when the
    /// stream ended. Panics after [`WAIT`].
    async fn next(&mut self) -> Option<Sse> {
        loop {
            if let Some(at) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..at + 2).collect();
                let mut e = Sse::default();
                for line in block.lines() {
                    if let Some(v) = line.strip_prefix("event: ") {
                        e.event = v.to_owned();
                    } else if let Some(v) = line.strip_prefix("id: ") {
                        e.id = Some(v.to_owned());
                    } else if let Some(v) = line.strip_prefix("data: ") {
                        e.data.push_str(v);
                    }
                }
                if e.event.is_empty() && e.data.is_empty() {
                    continue;
                }
                return Some(e);
            }
            let frame = tokio::time::timeout(WAIT, self.body.frame())
                .await
                .expect("an event in time");
            match frame {
                None => return None,
                Some(f) => {
                    if let Ok(data) = f.unwrap().into_data() {
                        self.buf.push_str(std::str::from_utf8(&data).unwrap());
                    }
                }
            }
        }
    }

    /// The next `kernel` event, skipping `status` events.
    async fn next_kernel(&mut self) -> Sse {
        loop {
            let e = self.next().await.expect("the stream is open");
            if e.event == "kernel" {
                return e;
            }
            assert_eq!(e.event, "status", "{e:?}");
        }
    }

    /// Waits until the stream ends, returning its last event.
    async fn end(&mut self) -> Sse {
        let mut last = None;
        while let Some(e) = self.next().await {
            last = Some(e);
        }
        last.expect("an event before the end")
    }
}

fn event_type(e: &Sse) -> String {
    let v: Value = serde_json::from_str(&e.data).unwrap();
    v["type"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_login_is_refused_and_nothing_reaches_the_kernel() {
    let rig = Rig::new();
    let (s, b) = rig.command(None, &close_cmd("c1", 1)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    let (s, b) = rig
        .command(Some("mitzo_login=forged"), &close_cmd("c1", 1))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    let stream = rig.events(None, "start", None).await;
    assert_eq!(stream.status, StatusCode::UNAUTHORIZED);
    let (s, _, _) = rig
        .call(Request::get("/api/me").body(Body::empty()).unwrap())
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(rig.service.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_passphrase_is_refused_then_throttled() {
    let rig = Rig::new();
    let wrong = json!({"passphrase": "not the passphrase", "device": "phone"});
    let (s, h, b) = rig.call(post("/api/sign-in", None, wrong.clone())).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "sign_in_refused")
    );
    assert!(h.get(header::SET_COOKIE).is_none());
    let right = json!({"passphrase": PASSPHRASE, "device": "phone"});
    let (s, _, b) = rig.call(post("/api/sign-in", None, right)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::TOO_MANY_REQUESTS, "sign_in_throttled")
    );
    let (s, _, b) = rig
        .call(post(
            "/api/sign-in",
            None,
            json!({"passphrase": PASSPHRASE}),
        ))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_passes_through_unchanged_and_a_retry_gets_the_original_receipt() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let cmd = close_cmd("c1", 3);
    let (s, first) = rig.command(Some(&cookie), &cmd).await;
    assert_eq!(s, StatusCode::OK, "{first}");
    assert_eq!(first["result"]["answer"], "admitted", "{first}");
    // The kernel got exactly what the device made.
    assert_eq!(rig.service.received(), vec![cmd.clone()]);
    // A retry, as after a lost answer: the original receipt, no second effect.
    let (s, again) = rig.command(Some(&cookie), &cmd).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(again["result"]["answer"], "duplicate", "{again}");
    assert_eq!(again["result"]["receipt"], first["result"]["receipt"]);
    assert_eq!(rig.service.effects.load(Ordering::SeqCst), 1);
    // The kernel's refusal, in its own shape.
    let (s, b) = rig.command(Some(&cookie), &close_cmd("c1", 4)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(b["refused"]["code"], "mismatch", "{b}");
    // A body that is not a command envelope never reaches the kernel.
    let (s, _, b) = rig
        .call(post("/api/command", Some(&cookie), json!({"id": "c2"})))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
    assert_eq!(rig.service.received().len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_from_another_origin_is_refused() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let mut req = post(
        "/api/command",
        Some(&cookie),
        serde_json::to_value(close_cmd("c1", 1)).unwrap(),
    );
    req.headers_mut()
        .insert(header::HOST, "gateway.example:8443".parse().unwrap());
    req.headers_mut()
        .insert(header::ORIGIN, "https://elsewhere.example".parse().unwrap());
    let (s, _, b) = rig.call(req).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::FORBIDDEN, "forbidden_origin")
    );
    assert!(rig.service.received().is_empty());
}

/// Over HTTP/2 (a phone's browser over TLS) a request has no `Host` header:
/// its authority is in the URI. A browser's POST from the gateway's own
/// origin is accepted, and one from another origin refused.
#[tokio::test(flavor = "multi_thread")]
async fn an_http2_request_is_judged_by_its_authority() {
    let rig = Rig::new();
    let h2 = |uri: &str, origin: &str, cookie: Option<&str>, body: Value| {
        let mut req = post(uri, cookie, body);
        assert!(req.headers().get(header::HOST).is_none());
        req.headers_mut()
            .insert(header::ORIGIN, origin.parse().unwrap());
        req
    };
    let sign_in = json!({"passphrase": PASSPHRASE, "device": "phone"});
    let (s, h, _) = rig
        .call(h2(
            "https://gateway.example:8443/api/sign-in",
            "https://gateway.example:8443",
            None,
            sign_in,
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    let cookie = h[header::SET_COOKIE].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let cmd = serde_json::to_value(close_cmd("c1", 1)).unwrap();
    let (s, _, b) = rig
        .call(h2(
            "https://gateway.example:8443/api/command",
            "https://gateway.example:8443",
            Some(&cookie),
            cmd.clone(),
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (s, _, b) = rig
        .call(h2(
            "https://gateway.example:8443/api/command",
            "https://elsewhere.example",
            Some(&cookie),
            cmd,
        ))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::FORBIDDEN, "forbidden_origin")
    );
    assert_eq!(rig.service.received().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wrong_kernel_credential_refuses_every_command() {
    // A service's credential presented as the owner's.
    let rig = Rig::with_credential(SERVICE_SECRET);
    let cookie = rig.sign_in().await;
    let (s, b) = rig.command(Some(&cookie), &close_cmd("c1", 1)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "kernel_credential_refused")
    );
    assert!(rig.service.received().is_empty());
    let (_, _, me) = rig
        .call(
            Request::get("/api/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(me["kernel"]["state"], "unreachable", "{me}");
    assert_eq!(me["kernel"]["code"], "kernel_credential_refused", "{me}");
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.code == "kernel_credential_refused")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_kernel_is_said_so() {
    let diag: DiagnosticSink = Arc::new(|_| {});
    let kernel = Kernel::with_timing(
        Arc::new(|| Err(std::io::Error::other("no socket"))),
        OWNER_SECRET.into(),
        diag.clone(),
        TIMING,
    );
    let app = Arc::new(App::new(
        kernel,
        Logins::Memory(MemoryLogins::default()),
        PassphraseHash::hash_with(PASSPHRASE, 1_000).unwrap(),
        24,
        diag,
    ));
    let r = router(app.clone())
        .oneshot(post(
            "/api/sign-in",
            None,
            json!({"passphrase": PASSPHRASE, "device": "phone"}),
        ))
        .await
        .unwrap();
    let cookie = r.headers()[header::SET_COOKIE].to_str().unwrap();
    let cookie = cookie.split(';').next().unwrap().to_owned();
    let r = router(app)
        .oneshot(post(
            "/api/command",
            Some(&cookie),
            serde_json::to_value(close_cmd("c1", 1)).unwrap(),
        ))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    let b: Value =
        serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(gateway_code(&b), "kernel_unreachable");
}

#[tokio::test(flavor = "multi_thread")]
async fn events_arrive_by_cursor_with_no_gap_or_duplicate() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    rig.open_session("1");
    let mut stream = rig.events(Some(&cookie), "start", None).await;
    assert_eq!(stream.status, StatusCode::OK);
    let a = stream.next_kernel().await;
    let b = stream.next_kernel().await;
    assert_eq!(event_type(&a), "session.opening");
    assert_eq!(event_type(&b), "session.open");
    // The kernel's own shape: the logged event, as the kernel's wire has it.
    let logged: Value = serde_json::from_str(&a.data).unwrap();
    assert_eq!(logged["cursor"].as_str(), a.id.as_deref());
    // Live, from the one subscription.
    rig.open_session("2");
    let c = stream.next_kernel().await;
    let d = stream.next_kernel().await;
    assert_eq!(
        [event_type(&c), event_type(&d)],
        ["session.opening", "session.open"]
    );
    let all: Vec<_> = rig
        .source
        .all()
        .iter()
        .map(|e| e.position.to_string())
        .collect();
    assert_eq!(
        vec![a.id.clone(), b.id.clone(), c.id.clone(), d.id.clone()],
        all.iter().cloned().map(Some).collect::<Vec<_>>()
    );
    // A reconnecting device sends its last cursor and gets what follows.
    drop(stream);
    let mut again = rig.events(Some(&cookie), "start", b.id.as_deref()).await;
    assert_eq!(again.next_kernel().await.id, c.id);
    assert_eq!(again.next_kernel().await.id, d.id);
    // From an explicit cursor, too.
    let mut from = rig
        .events(Some(&cookie), c.id.as_deref().unwrap(), None)
        .await;
    assert_eq!(from.next_kernel().await.id, d.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cursor_ahead_of_the_log_gets_the_kernels_refusal() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let mut stream = rig.events(Some(&cookie), "c1.99.0", None).await;
    let end = stream.end().await;
    assert_eq!(end.event, "refused");
    let r: Value = serde_json::from_str(&end.data).unwrap();
    assert_eq!(r["code"], "cursor_ahead", "{r}");
}

/// After a rotation the kernel refuses the gateway's resume cursor
/// `history_rotated`. The gateway resumes after `first_cursor` once, rather
/// than retrying the refused cursor for ever, so live events reach devices
/// again (kernel note revision 21; decision E3).
#[tokio::test(flavor = "multi_thread")]
async fn the_live_relay_resumes_after_a_rotation() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    // The subscription relays session 1 live, so its resume cursor is there.
    let mut stream = rig.events(Some(&cookie), "start", None).await;
    rig.open_session("1");
    stream.next_kernel().await;
    stream.next_kernel().await;
    drop(stream);
    // Steps it never relayed, then a rotation past its cursor while it is
    // connected, then the connection drops, as on a kernel restart.
    rig.source
        .append(vec![(
            None,
            Event::KernelStarted(mitzo_client_events::event::KernelStarted { epoch: 1 }),
        )])
        .unwrap();
    let rotated = rig.source.rotate(digest(9));
    rig.server.revoke_credential(CredentialKey(1));
    // A device reading on from store.rotated gets the next step live, which
    // only the gateway's one subscription delivers.
    let mut stream = rig
        .events(Some(&cookie), &rotated.position.to_string(), None)
        .await;
    rig.open_session("2");
    let next = tokio::time::timeout(WAIT, stream.next_kernel())
        .await
        .expect("the live relay resumed");
    assert_eq!(event_type(&next), "session.opening");
    // It was refused once, not on every retry.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let refused = rig
        .diags
        .lock()
        .unwrap()
        .iter()
        .filter(|d| d.code == "subscribe_refused")
        .count();
    assert!(refused <= 1, "refused {refused} times");
}

/// Brief test 6, at the gateway: a login's expiry refuses that device and
/// changes nothing else. No command reaches the kernel, the log gains
/// nothing, and after signing in again the same owner's command is admitted.
#[tokio::test(flavor = "multi_thread")]
async fn a_login_expiry_is_harmless() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    rig.open_session("7");
    let mut stream = rig.events(Some(&cookie), "start", None).await;
    stream.next_kernel().await;
    stream.next_kernel().await;
    let logged = rig.source.all().len();

    let login = match rig.memory().check(cookie.split_once('=').unwrap().1) {
        crate::logins::Check::Live(l) => l,
        other => panic!("{other:?}"),
    };
    rig.memory().expire(login.id);

    // The device's command is refused; nothing reaches the kernel.
    let (s, b) = rig.command(Some(&cookie), &close_cmd("c1", 2)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "login_expired")
    );
    assert!(rig.service.received().is_empty());
    // Its stream ends, saying why.
    let end = stream.end().await;
    assert_eq!(end.event, "login");
    assert_eq!(end.data, r#"{"code":"login_expired"}"#);
    // Nothing was written to the log, and no command was composed.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rig.source.all().len(), logged);
    assert!(rig.service.received().is_empty());

    // Signed in again, the same owner's command is admitted.
    let cookie = rig.sign_in().await;
    let (s, b) = rig.command(Some(&cookie), &close_cmd("c1", 2)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(rig.service.received(), vec![close_cmd("c1", 2)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_out_ends_only_that_login() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let mut stream = rig.events(Some(&phone), "start", None).await;
    assert_eq!(stream.next().await.unwrap().event, "status");
    let req = Request::post("/api/sign-out")
        .header(header::COOKIE, &phone)
        .body(Body::empty())
        .unwrap();
    let (s, h, _) = rig.call(req).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let end = stream.end().await;
    assert_eq!(
        (end.event.as_str(), end.data.as_str()),
        ("login", r#"{"code":"not_signed_in"}"#)
    );
    let (s, b) = rig.command(Some(&phone), &close_cmd("c1", 1)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    let (s, _) = rig.command(Some(&laptop), &close_cmd("c1", 1)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(rig.service.received().len(), 1);
}

fn from_peer(mut req: Request<Body>, ip: [u8; 4]) -> Request<Body> {
    let addr = std::net::SocketAddr::from((ip, 50_000));
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(addr));
    req
}

/// One device's wrong passphrases never lock out another.
#[tokio::test(flavor = "multi_thread")]
async fn the_sign_in_throttle_is_per_peer() {
    let rig = Rig::new();
    let wrong = json!({"passphrase": "not the passphrase", "device": "stranger"});
    let right = json!({"passphrase": PASSPHRASE, "device": "phone"});
    let (s, _, _) = rig
        .call(from_peer(
            post("/api/sign-in", None, wrong),
            [100, 64, 0, 9],
        ))
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, b) = rig
        .call(from_peer(
            post("/api/sign-in", None, right.clone()),
            [100, 64, 0, 9],
        ))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::TOO_MANY_REQUESTS, "sign_in_throttled")
    );
    let (s, _, _) = rig
        .call(from_peer(
            post("/api/sign-in", None, right),
            [100, 64, 0, 2],
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
}

/// While the kernel cannot be read, a sign-out elsewhere still ends the
/// device's stream within the recheck interval.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_ends_a_stream_while_the_kernel_is_down() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    rig.server.shutdown(Duration::from_millis(100));
    let mut stream = rig.events(Some(&cookie), "start", None).await;
    assert_eq!(stream.status, StatusCode::OK);
    let req = Request::post("/api/sign-out")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    let (s, _, _) = rig.call(req).await;
    assert_eq!(s, StatusCode::OK);
    let end = stream.end().await;
    assert_eq!(
        (end.event.as_str(), end.data.as_str()),
        ("login", r#"{"code":"not_signed_in"}"#)
    );
}

/// A kernel that takes a command and never answers holds no request past the
/// deadline: the answer is `outcome_unknown` (resend with the same ID), and
/// the next command gets a fresh connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_kernel_that_does_not_answer_is_cut_off_at_the_deadline() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let (release, held) = std::sync::mpsc::channel();
    *rig.service.hold.lock().unwrap() = Some(held);
    let started = std::time::Instant::now();
    let (s, b) = rig.command(Some(&cookie), &close_cmd("c1", 1)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "outcome_unknown")
    );
    assert!(started.elapsed() < WAIT, "{:?}", started.elapsed());
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.code == "kernel_deadline")
    );
    release.send(()).unwrap();
    // The held command is applied on the fake service's own thread, some
    // time after the release. A resend that raced it would be admitted
    // afresh, so wait until the first one has taken effect.
    let until = std::time::Instant::now() + WAIT;
    while rig.service.effects.load(Ordering::SeqCst) < 1 {
        assert!(
            std::time::Instant::now() < until,
            "the held command was never applied"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The resent command, on a new connection: the kernel's once-only rule
    // answers with the original receipt.
    let (s, b) = rig.command(Some(&cookie), &close_cmd("c1", 1)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["result"]["answer"], "duplicate", "{b}");
    assert_eq!(rig.service.effects.load(Ordering::SeqCst), 1);
}

/// The kernel status follows the live connection: after a reconnect, it is
/// `connected` again, whatever order the old connection's loss was seen in.
#[tokio::test(flavor = "multi_thread")]
async fn the_status_is_connected_again_after_a_reconnect() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let me = |rig: &Rig, cookie: String| {
        let app = rig.app.clone();
        async move {
            let r = router(app)
                .oneshot(
                    Request::get("/api/me")
                        .header(header::COOKIE, cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let b: Value =
                serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
            b["kernel"]["state"].as_str().unwrap().to_owned()
        }
    };
    let (s, _) = rig.command(Some(&cookie), &close_cmd("c1", 1)).await;
    assert_eq!(s, StatusCode::OK);
    // Every connection drops, as on a kernel restart; a command reconnects
    // at once, possibly before the subscription sees its loss.
    rig.server.revoke_credential(CredentialKey(1));
    let (s, _) = rig.command(Some(&cookie), &close_cmd("c2", 1)).await;
    assert!(s == StatusCode::OK || s == StatusCode::SERVICE_UNAVAILABLE);
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let (s, _) = rig.command(Some(&cookie), &close_cmd("c3", 1)).await;
        if s == StatusCode::OK && me(&rig, cookie.clone()).await == "connected" {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "status stuck");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Stays connected once the subscription has settled.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(me(&rig, cookie.clone()).await, "connected");
}

/// An app with no kernel behind it, serving `client` if given.
fn bare_app(client: Option<crate::client_files::ClientFiles>) -> Arc<App> {
    let diag: DiagnosticSink = Arc::new(|_| {});
    let kernel = Kernel::with_timing(
        Arc::new(|| Err(std::io::Error::other("no kernel"))),
        OWNER_SECRET.into(),
        diag.clone(),
        TIMING,
    );
    let mut app = App::new(
        kernel,
        Logins::Memory(MemoryLogins::default()),
        PassphraseHash::hash_with(PASSPHRASE, 1_000).unwrap(),
        24,
        diag,
    );
    app.client = client;
    Arc::new(app)
}

fn assert_security_headers(r: &axum::response::Response, what: &str) {
    let h = r.headers();
    assert_eq!(
        h[header::CONTENT_SECURITY_POLICY],
        crate::client_files::CONTENT_SECURITY_POLICY,
        "{what}"
    );
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff", "{what}");
    assert_eq!(h[header::REFERRER_POLICY], "no-referrer", "{what}");
    assert_eq!(h[header::X_FRAME_OPTIONS], "DENY", "{what}");
}

/// Every response, the page, the API and a refusal alike, carries the
/// security headers; without a client, a page route is 404.
#[tokio::test(flavor = "multi_thread")]
async fn every_response_carries_the_security_headers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<html>app</html>").unwrap();
    let files = crate::client_files::ClientFiles::load(dir.path()).unwrap();
    let app = bare_app(Some(files));
    for (path, status) in [
        ("/", StatusCode::OK),
        ("/chat/v1.2", StatusCode::OK),
        ("/api/me", StatusCode::UNAUTHORIZED),
        ("/api/events?after=start", StatusCode::UNAUTHORIZED),
        ("/api/sessions", StatusCode::UNAUTHORIZED),
    ] {
        let r = router(app.clone())
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), status, "{path}");
        assert_security_headers(&r, path);
    }
    let r = router(bare_app(None))
        .oneshot(Request::get("/sign-in").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_security_headers(&r, "no client");
}

// ----- Push registration -----

fn push_device(method: &str, cookie: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut r = Request::builder()
        .method(method)
        .uri("/api/push/device")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_registers_for_push_and_signing_out_ends_it() {
    let rig = Rig::new();
    let token = "ab".repeat(32);
    let (s, _, b) = rig
        .call(push_device("POST", None, Some(json!({"token": token}))))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    let phone = rig.sign_in().await;
    for bad in [
        json!({"token": "zz"}),
        json!({"token": token, "x": 1}),
        json!({}),
    ] {
        let (s, _, b) = rig.call(push_device("POST", Some(&phone), Some(bad))).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request")
        );
    }
    // An uppercase token, as some devices print it, is stored lowercase.
    let (s, _, _) = rig
        .call(push_device(
            "POST",
            Some(&phone),
            Some(json!({"token": token.to_uppercase()})),
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    let devices = rig.memory().push_devices();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].token, token);
    let (s, _, _) = rig.call(push_device("DELETE", Some(&phone), None)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(rig.memory().push_devices().is_empty());
    rig.call(push_device(
        "POST",
        Some(&phone),
        Some(json!({"token": token})),
    ))
    .await;
    let req = Request::post("/api/sign-out")
        .header(header::COOKIE, &phone)
        .body(Body::empty())
        .unwrap();
    assert_eq!(rig.call(req).await.0, StatusCode::OK);
    assert!(
        rig.memory().push_devices().is_empty(),
        "signing out ends push"
    );
    assert!(
        rig.service.received().is_empty(),
        "nothing reaches the kernel"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn push_registration_from_another_origin_is_refused() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let mut req = push_device(
        "POST",
        Some(&phone),
        Some(json!({"token": "ab".repeat(32)})),
    );
    req.headers_mut()
        .insert(header::ORIGIN, "https://elsewhere.example".parse().unwrap());
    req.headers_mut()
        .insert(header::HOST, "gateway.example".parse().unwrap());
    let (s, _, b) = rig.call(req).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::FORBIDDEN, "forbidden_origin")
    );
    assert!(rig.memory().push_devices().is_empty());
}

// ----- The service state feed (decision D1, route (b)) -----

mod feed;
mod work;

// ----- The current-state reads and one session's events -----

mod state;

// ----- The owner's messages and stops, through the routes -----

mod outbox;
// ----- A chat's working copy (slice 13) -----

mod working_copies;

// ----- Needs you -----

mod needs_you;

// ----- The real kernel (docs/app.md section 9, slice 12) -----

mod real_kernel;

// ----- Devices (docs/app.md section 3.8, slice 2) -----

fn get_devices(cookie: Option<&str>) -> Request<Body> {
    let mut r = Request::get("/api/devices");
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::empty()).unwrap()
}

impl Rig {
    /// The live login a cookie carries.
    fn login_of(&self, cookie: &str) -> crate::logins::Login {
        match self.memory().check(cookie.split_once('=').unwrap().1) {
            crate::logins::Check::Live(l) => l,
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_are_listed_and_removing_one_ends_only_its_login() {
    let rig = Rig::new();
    let (s, _, b) = rig.call(get_devices(None)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let (phone_id, laptop_id) = (rig.login_of(&phone).id, rig.login_of(&laptop).id);
    assert!(rig.memory().register_push(laptop_id, &"e5".repeat(32)));

    let (s, _, b) = rig.call(get_devices(Some(&phone))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let listed: Vec<(i64, &str, bool, bool)> = b["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["id"].as_i64().unwrap(),
                d["state"].as_str().unwrap(),
                d["push"].as_bool().unwrap(),
                d["this"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (phone_id, "live", false, true),
            (laptop_id, "live", true, false)
        ]
    );

    for bad in [
        json!({}),
        json!({"id": "x"}),
        json!({"id": laptop_id, "x": 1}),
    ] {
        let (s, _, b) = rig
            .call(post("/api/devices/remove", Some(&phone), bad))
            .await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request")
        );
    }
    let remove = json!({"id": laptop_id});
    let mut foreign = post("/api/devices/remove", Some(&phone), remove.clone());
    foreign
        .headers_mut()
        .insert(header::ORIGIN, "https://elsewhere.example".parse().unwrap());
    let (s, _, b) = rig.call(foreign).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::FORBIDDEN, "forbidden_origin")
    );

    // Removing the laptop ends its login and its push, and nothing else.
    // The same request again has no further effect.
    for _ in 0..2 {
        let (s, h, _) = rig
            .call(post("/api/devices/remove", Some(&phone), remove.clone()))
            .await;
        assert_eq!(s, StatusCode::OK);
        assert!(
            h.get(header::SET_COOKIE).is_none(),
            "the phone stays signed in"
        );
    }
    let (s, _, b) = rig.call(get_devices(Some(&laptop))).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    assert!(rig.memory().push_devices().is_empty());
    let (s, _, b) = rig.call(get_devices(Some(&phone))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["devices"].as_array().unwrap().len(), 1);

    // Removing the asking device signs it out.
    let (s, h, _) = rig
        .call(post(
            "/api/devices/remove",
            Some(&phone),
            json!({"id": phone_id}),
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let (s, _, _) = rig.call(get_devices(Some(&phone))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(
        rig.service.received().is_empty(),
        "nothing reaches the kernel"
    );
}

/// A stream open when its login is renewed outlives the expiry it started
/// with (Centaur CEN-092D08764141).
#[tokio::test(flavor = "multi_thread")]
async fn a_renewed_login_keeps_its_open_stream_past_the_old_expiry() {
    let rig = Rig::new();
    let wall_ms = || {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    };
    // A login that expires 1.5 seconds from now on the wall clock: the
    // store's clock is set back by the login's hours, less that.
    rig.memory()
        .now_ms
        .store(wall_ms() - 24 * 3_600_000 + 1_500, Ordering::SeqCst);
    let phone = rig.sign_in().await;
    let mut stream = rig.events(Some(&phone), "start", None).await;
    assert_eq!(stream.next().await.unwrap().event, "status");

    // Renewed now: it lasts the login's hours from now.
    rig.memory().now_ms.store(wall_ms(), Ordering::SeqCst);
    let (s, _, b) = rig
        .call(post(
            "/api/devices/renew",
            Some(&phone),
            json!({"passphrase": PASSPHRASE}),
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");

    // Past the old expiry, the stream is still open and still relays.
    tokio::time::sleep(Duration::from_millis(2_000)).await;
    rig.open_session("7");
    assert_eq!(event_type(&stream.next_kernel().await), "session.opening");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_login_is_renewed_with_the_passphrase_and_an_expired_one_is_not() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let before = rig.login_of(&phone);
    let renew = |passphrase: &str, ip: [u8; 4]| {
        from_peer(
            post(
                "/api/devices/renew",
                Some(&phone),
                json!({"passphrase": passphrase}),
            ),
            ip,
        )
    };

    // A wrong passphrase renews nothing, and that peer then waits.
    let (s, _, b) = rig.call(renew("not the passphrase", [100, 64, 0, 9])).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "sign_in_refused")
    );
    let (s, _, b) = rig.call(renew(PASSPHRASE, [100, 64, 0, 9])).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::TOO_MANY_REQUESTS, "sign_in_throttled")
    );
    assert_eq!(rig.login_of(&phone), before);

    // An hour on, the right passphrase moves the expiry an hour later, with
    // the same token.
    rig.memory().now_ms.fetch_add(3_600_000, Ordering::SeqCst);
    let (s, h, b) = rig.call(renew(PASSPHRASE, [100, 64, 0, 2])).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let after = rig.login_of(&phone);
    assert_eq!(after.id, before.id);
    assert_eq!(after.expires_at_ms, before.expires_at_ms + 3_600_000);
    assert_eq!(b["expires_at"].as_i64(), Some(after.expires_at_ms));
    let cookie = h[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.starts_with(&format!("{phone};")), "the same token");
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));

    // An expired login is refused as expired: it is renewed by signing in.
    rig.memory().expire(after.id);
    let (s, _, b) = rig.call(renew(PASSPHRASE, [100, 64, 0, 3])).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "login_expired")
    );
    assert!(rig.service.received().is_empty());
}
