//! A provider's connection end to end: the server and the client library
//! over a socket pair, with a fake provider side in place of the kernel.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::{After, Hub, HubConfig, Name, ReadRules};
use mitzo_client_transport::ids::{OpId, SessionId};
use mitzo_client_transport::provider::{
    Invoke, NotApplied, PROVIDER_QUEUE, ProviderLink, ProviderMessage, ProviderQueryAnswer,
    ProviderRequest, ProviderResult, ProviderService, QueryAnswer,
};
use mitzo_client_transport::state::{StateRequest, StateResult};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandRefusalCode, CommandResult, ReadRefusal,
    ReadRefusalCode, SubscribeParams,
};
use mitzo_client_transport::{
    Authenticated, Client, ClientError, ClientSubscription, CredentialKey, Diagnostic,
    ProviderInbound, ProviderRequests, Server, ServerConfig, Service, SubscriptionMessage,
};
use serde_json::{Value, json};

const SECRET: &str = "a-secret";
const WAIT: Duration = Duration::from_secs(5);

/// The service: any caller with the secret, and what its provider side was
/// told, in order.
#[derive(Default)]
struct Fake {
    revoked: AtomicBool,
    heard: Mutex<Vec<String>>,
    links: Mutex<Vec<ProviderLink>>,
    /// Sent on the link while the service hears of the connection.
    at_connect: Mutex<Vec<ProviderRequest>>,
    /// Finish with nothing, as a kernel that stopped.
    stopped: AtomicBool,
    /// Close the link over the next message, as a kernel does for a breach.
    breach: AtomicBool,
}

impl Fake {
    fn hear(&self, what: String) -> Result<(), NotApplied> {
        self.heard.lock().unwrap().push(what);
        if self.stopped.load(Ordering::SeqCst) {
            Err(NotApplied)
        } else {
            Ok(())
        }
    }

    fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    fn link(&self) -> ProviderLink {
        self.links.lock().unwrap().last().expect("a link").clone()
    }
}

impl Service for Fake {
    fn authenticate(&self, _caller: &CallerName, credential: &str) -> Option<Authenticated> {
        (credential == SECRET && !self.revoked.load(Ordering::SeqCst)).then(|| Authenticated {
            credential: CredentialKey(1),
            owner: "o".parse().unwrap(),
            generation: 1,
        })
    }

    fn command(
        &self,
        _caller: &CallerName,
        _params: CommandParams,
    ) -> Result<CommandResult, CommandRefusal> {
        Err(CommandRefusal::new(CommandRefusalCode::Unavailable))
    }

    fn state(
        &self,
        _caller: &CallerName,
        _request: StateRequest,
    ) -> Result<StateResult, ReadRefusal> {
        Err(ReadRefusal::bare(ReadRefusalCode::Forbidden))
    }

    fn providers(&self) -> Option<&dyn ProviderService> {
        Some(self)
    }
}

impl ProviderService for Fake {
    fn connected(&self, name: &Name, link: ProviderLink) -> Result<(), NotApplied> {
        for r in self.at_connect.lock().unwrap().drain(..) {
            assert!(link.try_send(r));
        }
        self.links.lock().unwrap().push(link);
        self.hear(format!("connected {name}"))
    }

    fn message(&self, name: &Name, connection: u64, m: ProviderMessage) -> Result<(), NotApplied> {
        assert_eq!(name, &gate());
        assert_eq!(connection, self.link().connection());
        if self.breach.swap(false, Ordering::SeqCst) {
            self.link().close().unwrap();
        }
        self.hear(match m {
            ProviderMessage::Result(r) => format!("result {} {}", r.op, r.content),
            ProviderMessage::QueryAnswer(a) => format!("answer {} {:?}", a.op, a.answer),
            ProviderMessage::Invalid { op: Some(op), .. } => format!("invalid {op}"),
            ProviderMessage::Invalid { op: None, detail } => format!("invalid: {detail}"),
        })
    }

    fn ready(&self, name: &Name, _connection: u64) {
        let _told = self.hear(format!("ready {name}"));
    }

    fn lost(&self, name: &Name, _connection: u64) {
        let _told = self.hear(format!("lost {name}"));
    }
}

struct Rig {
    server: Server,
    service: Arc<Fake>,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
}

impl Rig {
    fn new() -> Self {
        let service = Arc::new(Fake::default());
        let diags = Arc::new(Mutex::new(Vec::new()));
        let d = diags.clone();
        let server = Server::new(
            service.clone(),
            Hub::new(
                Arc::new(FakeSource::new(1, 1_000)),
                ReadRules::default(),
                HubConfig::default(),
            ),
            ServerConfig {
                max_line: 4096,
                poll: Duration::from_millis(20),
                ..ServerConfig::default()
            },
            Arc::new(move |x| d.lock().unwrap().push(x)),
        );
        Self {
            server,
            service,
            diags,
        }
    }

    fn stream(&self) -> UnixStream {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.server.attach(theirs).unwrap();
        ours
    }

    fn client(&self) -> Client {
        Client::from_stream(self.stream()).unwrap()
    }

    fn reported(&self, code: &str) -> bool {
        self.diags.lock().unwrap().iter().any(|d| d.code == code)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.shutdown(Duration::from_millis(200));
    }
}

/// The last read of a connection that is to close: what came first, which is
/// to be nothing, or how the read failed. It waits up to [`WAIT`].
///
/// On macOS a read that is already waiting can miss the other end's
/// `shutdown` for as long as that end keeps another handle to the socket, as
/// a [`Client`] does, and the server until the connection has ended. The
/// next read sees it. So this waits in short reads, and only one that timed
/// out is tried again.
fn read_the_end(reader: &mut BufReader<UnixStream>) -> std::io::Result<String> {
    let short = Duration::from_millis(100);
    reader.get_ref().set_read_timeout(Some(short)).unwrap();
    let deadline = Instant::now() + WAIT;
    let mut line = String::new();
    loop {
        match reader.read_line(&mut line) {
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {}
            r => return r.map(|_| line),
        }
    }
}

/// A raw connection, for what the client library never sends or shows.
struct Raw {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Raw {
    /// A connection authenticated as `caller`.
    fn connect(rig: &Rig, caller: &str) -> Self {
        let stream = rig.stream();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        let mut raw = Self { stream, reader };
        let v = raw.call(
            1,
            "caller.authenticate",
            json!({"caller": caller, "credential": SECRET}),
        );
        assert_eq!(v["result"]["caller"], json!(caller), "{v}");
        raw
    }

    fn send(&mut self, line: &str) {
        self.stream.write_all(line.as_bytes()).unwrap();
        self.stream.write_all(b"\n").unwrap();
    }

    fn recv(&mut self) -> Value {
        let mut l = String::new();
        self.reader.read_line(&mut l).unwrap();
        serde_json::from_str(&l).unwrap()
    }

    fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        self.recv()
    }

    /// The connection closed with nothing more written.
    fn closed_unanswered(&mut self) {
        match read_the_end(&mut self.reader) {
            Ok(l) => assert_eq!(l, "", "answered"),
            Err(e) => assert_eq!(e.kind(), ErrorKind::ConnectionReset, "{e}"),
        }
    }
}

fn gate() -> Name {
    Name::new("gate").unwrap()
}

fn op(n: u64) -> OpId {
    OpId { generation: 1, n }
}

fn invoke(n: u64, text: String) -> ProviderRequest {
    ProviderRequest::Invoke(Invoke {
        op: op(n),
        session: SessionId(7),
        tool: "note".into(),
        args: json!({"text": text}),
        deadline: 9,
    })
}

fn done(n: u64) -> ProviderResult {
    ProviderResult {
        op: op(n),
        ok: true,
        content: "done".into(),
        not_applied: false,
    }
}

fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The service knows of the connection before the provider does, and what it
/// sends at once is still written after the provider's answer.
#[test]
fn a_provider_is_connected_before_it_is_answered() {
    let rig = Rig::new();
    *rig.service.at_connect.lock().unwrap() = vec![ProviderRequest::Query(op(1))];
    let mut raw = Raw::connect(&rig, "provider:gate");
    assert_eq!(rig.service.heard(), ["connected gate"]);
    let v = raw.recv();
    assert_eq!(v["method"], json!("provider.query"), "{v}");
    assert_eq!(v["params"], json!({"op": "g1.1"}));
}

#[test]
fn a_provider_takes_requests_and_answers_them() {
    let rig = Rig::new();
    let c = rig.client();
    let (ok, requests) = c.authenticate_provider(gate(), SECRET).unwrap();
    assert_eq!(ok.caller, CallerName::Provider(gate()));
    for r in [invoke(1, "x".into()), ProviderRequest::Cancel(op(1))] {
        assert!(rig.service.link().try_send(r.clone()));
        assert_eq!(
            requests.recv_timeout(WAIT),
            Some(ProviderInbound::Request(r))
        );
    }
    c.provider_result(&done(1)).unwrap();
    c.provider_query_answer(&ProviderQueryAnswer {
        op: op(2),
        answer: QueryAnswer::StillRunning,
    })
    .unwrap();
    rig.server.kernel_failing();
    assert_eq!(
        requests.recv_timeout(WAIT),
        Some(ProviderInbound::KernelFailing)
    );
    c.close();
    assert_eq!(
        requests.recv_timeout(WAIT),
        Some(ProviderInbound::Disconnected)
    );
    wait_for("the loss", || {
        rig.service.heard().last().unwrap() == "lost gate"
    });
    // `ready` may be heard for a cancel that waited; it is not what is
    // tested here.
    let mut heard = rig.service.heard();
    heard.retain(|h| h != "ready gate");
    assert_eq!(
        heard,
        [
            "connected gate",
            "result g1.1 done",
            "answer g1.2 StillRunning",
            "lost gate"
        ]
    );
}

/// Section 3.7: the service hears of a violation, with its operation if it
/// names one, and the connection closes with no answer.
#[test]
fn a_providers_violation_closes_its_connection_unanswered() {
    let long = "x".repeat(5000);
    let line = |method: &str, params: Value| {
        json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}).to_string()
    };
    for (line, heard) in [
        ("{not json".to_owned(), "invalid: a line that is not JSON"),
        (long, "invalid: a line over the bound"),
        (
            line("provider.result", json!({"op": "g1.4", "ok": "yes"})),
            "invalid g1.4",
        ),
        (
            line("provider.finish", json!({"op": "g1.4"})),
            "invalid g1.4",
        ),
    ] {
        let rig = Rig::new();
        let mut raw = Raw::connect(&rig, "provider:gate");
        raw.send(&line);
        raw.closed_unanswered();
        wait_for(heard, || rig.service.heard().len() == 3);
        assert_eq!(rig.service.heard(), ["connected gate", heard, "lost gate"]);
    }
}

/// A provider also sends commands and reads. A bad one keeps its own refusal
/// and is not a violation of the provider protocol.
#[test]
fn a_providers_malformed_command_is_refused_and_the_connection_stays() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig, "provider:gate");
    let v = raw.call(2, "command", json!({"id": "c-1"}));
    assert_eq!(v["error"]["data"]["code"], json!("invalid"), "{v}");
    let v = raw.call(3, "provider.result", json!(done(1)));
    assert_eq!(v["result"], json!({}), "{v}");
    assert_eq!(rig.service.heard(), ["connected gate", "result g1.1 done"]);
}

#[test]
fn only_a_provider_sends_provider_messages() {
    let rig = Rig::new();
    for caller in ["owner", "service:gate"] {
        let mut raw = Raw::connect(&rig, caller);
        for (m, p) in [
            ("provider.result", json!(done(1))),
            (
                "provider.query_answer",
                json!({"op": "g1.1", "answer": "not_found"}),
            ),
        ] {
            let v = raw.call(2, m, p);
            assert_eq!(
                v["error"]["data"]["code"],
                json!("forbidden"),
                "{caller} {m}"
            );
        }
    }
    assert!(rig.service.heard().is_empty());
}

/// `{}` says the record is durable. A message the kernel did not finish
/// with, or closed the connection over, gets no answer.
#[test]
fn a_result_the_kernel_did_not_take_is_not_answered() {
    for stopped in [true, false] {
        let rig = Rig::new();
        let c = rig.client();
        let (_, requests) = c.authenticate_provider(gate(), SECRET).unwrap();
        rig.service.stopped.store(stopped, Ordering::SeqCst);
        rig.service.breach.store(!stopped, Ordering::SeqCst);
        let r = c.provider_result(&done(1));
        assert!(matches!(r, Err(ClientError::Disconnected)), "{r:?}");
        assert_eq!(
            requests.recv_timeout(WAIT),
            Some(ProviderInbound::Disconnected)
        );
        wait_for("the loss", || rig.service.heard().len() == 3);
        assert_eq!(
            rig.service.heard(),
            ["connected gate", "result g1.1 done", "lost gate"]
        );
        assert_eq!(rig.reported("message_not_applied"), stopped);
    }
}

/// A connection the kernel did not take is never told it is authenticated,
/// and the service is not told it lost what it never had.
#[test]
fn a_provider_the_kernel_did_not_take_is_not_authenticated() {
    let rig = Rig::new();
    rig.service.stopped.store(true, Ordering::SeqCst);
    let c = rig.client();
    let r = c.authenticate_provider(gate(), SECRET);
    assert!(matches!(r, Err(ClientError::Disconnected)), "{r:?}");
    wait_for("the close", || rig.server.connection_count() == 0);
    assert_eq!(rig.service.heard(), ["connected gate"]);
    assert!(rig.reported("connection_not_applied"));
}

#[test]
fn removing_a_providers_credential_loses_its_connection_once() {
    let rig = Rig::new();
    let c = rig.client();
    c.authenticate_provider(gate(), SECRET).unwrap();
    rig.service.revoked.store(true, Ordering::SeqCst);
    rig.server.revoke_credential(CredentialKey(1));
    assert!(c.provider_result(&done(1)).is_err());
    wait_for("the close", || rig.server.connection_count() == 0);
    wait_for("the loss", || rig.service.heard().len() == 2);
    assert_eq!(rig.service.heard(), ["connected gate", "lost gate"]);
    assert!(!rig.service.link().try_send(invoke(1, "x".into())));
}

/// A provider that stopped reading holds up its own link and nothing else:
/// the service is never blocked, and is told once there is room.
#[test]
fn a_provider_that_stops_reading_never_blocks_the_service() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig, "provider:gate");
    let link = rig.service.link();
    // More than a socket holds, so writing it waits for the reader.
    assert!(link.try_send(invoke(1, "x".repeat(4 << 20))));
    assert!(!link.try_send(invoke(2, "x".into())));
    assert_eq!(rig.service.heard(), ["connected gate"]);
    assert_eq!(raw.recv()["params"]["op"], json!("g1.1"));
    wait_for("room", || rig.service.heard().len() == 2);
    assert_eq!(rig.service.heard(), ["connected gate", "ready gate"]);
    assert!(link.try_send(invoke(2, "x".into())));
    assert_eq!(raw.recv()["params"]["op"], json!("g1.2"));
}

/// The kernel's end of one connection, by hand: it writes what it likes, in
/// the order the client reads it.
struct Peer {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Peer {
    /// Answers the client's next request.
    fn answer(&mut self, method: &str, result: &Value) {
        let mut line = String::new();
        self.reader.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["method"], json!(method));
        self.write(&json!({"jsonrpc": "2.0", "id": v["id"], "result": result}));
    }

    fn write(&mut self, v: &Value) {
        writeln!(self.stream, "{v}").unwrap();
    }

    fn notify(&mut self, method: &str, params: &Value) {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn queries(&mut self, n: usize) {
        for _ in 0..n {
            self.notify("provider.query", &json!({"op": "g1.1"}));
        }
    }

    fn kernel_failing(&mut self) {
        self.notify("kernel.failing", &json!({"reason": "storage"}));
    }

    /// The client closed the connection, though nobody has dropped it.
    fn sees_the_end(&mut self) {
        assert_eq!(read_the_end(&mut self.reader).unwrap(), "");
    }
}

/// One connection that is a provider and has a subscription with room for
/// one message.
fn provider_that_subscribes() -> (Peer, Client, ProviderRequests, ClientSubscription) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    theirs.set_read_timeout(Some(WAIT)).unwrap();
    let mut peer = Peer {
        reader: BufReader::new(theirs.try_clone().unwrap()),
        stream: theirs,
    };
    let kernel = std::thread::spawn(move || {
        let ok = json!({"caller": "provider:gate", "owner": "o", "generation": 1});
        peer.answer("caller.authenticate", &ok);
        let ok = json!({"subscription": "s1", "head": "start"});
        peer.answer("event.subscribe", &ok);
        peer
    });
    let c = Client::from_stream(ours).unwrap();
    let (_, requests) = c.authenticate_provider(gate(), SECRET).unwrap();
    let params = SubscribeParams {
        after: After::Start,
        filter: None,
    };
    let sub = c.subscribe_bounded(&params, 1).unwrap();
    (kernel.join().unwrap(), c, requests, sub)
}

/// How many requests wait, and what comes after them.
fn drain(requests: &ProviderRequests) -> (usize, Option<ProviderInbound>) {
    let mut n = 0;
    loop {
        match requests.recv_timeout(WAIT) {
            Some(ProviderInbound::Request(_)) => n += 1,
            other => return (n, other),
        }
    }
}

/// A subscription with no room ends the connection, and the provider on it
/// is still told that the kernel is failing.
#[test]
fn a_full_subscription_does_not_hide_a_failing_kernel_from_the_provider() {
    let (mut peer, c, requests, sub) = provider_that_subscribes();
    let event = json!({"cursor": "c1.1.0", "epoch": 1, "at": 0, "session": "7",
                       "session_revision": 1, "type": "session.closed", "data": {}});
    peer.notify(
        "event.batch",
        &json!({"subscription": "s1", "events": [event]}),
    );
    peer.kernel_failing();

    assert_eq!(
        requests.recv_timeout(WAIT),
        Some(ProviderInbound::KernelFailing)
    );
    assert_eq!(
        requests.recv_timeout(WAIT),
        Some(ProviderInbound::Disconnected)
    );
    assert!(!requests.fell_behind());
    peer.sees_the_end();
    assert!(sub.fell_behind(), "the subscription was full");
    assert!(c.close_cause().unwrap().contains("subscriber"));
}

/// The other way round: a provider with no room does not hide it from the
/// subscription.
#[test]
fn a_full_provider_does_not_hide_a_failing_kernel_from_a_subscription() {
    let (mut peer, _c, requests, sub) = provider_that_subscribes();
    peer.queries(PROVIDER_QUEUE);
    peer.kernel_failing();
    assert_eq!(
        sub.recv_timeout(WAIT),
        Some(SubscriptionMessage::KernelFailing)
    );
    peer.sees_the_end();
    assert!(requests.fell_behind());
    let all = (PROVIDER_QUEUE, Some(ProviderInbound::Disconnected));
    assert_eq!(drain(&requests), all);
}

/// A provider that takes nothing holds no more than the bound. One request
/// past it ends the connection, which the kernel sees at once, and those
/// that waited are still delivered.
#[test]
fn a_provider_that_takes_nothing_ends_at_its_bound() {
    let (mut peer, c, requests, _sub) = provider_that_subscribes();
    peer.queries(PROVIDER_QUEUE + 1);
    peer.sees_the_end();
    assert!(requests.fell_behind());
    let all = (PROVIDER_QUEUE, Some(ProviderInbound::Disconnected));
    assert_eq!(drain(&requests), all);
    assert!(c.close_cause().unwrap().contains("provider"));
}

/// A request that no one is left to take ends the connection, so that the
/// kernel does not wait for it.
#[test]
fn a_request_after_the_provider_stopped_taking_them_ends_the_connection() {
    let (mut peer, _c, requests, _sub) = provider_that_subscribes();
    drop(requests);
    peer.queries(1);
    peer.sees_the_end();
}
