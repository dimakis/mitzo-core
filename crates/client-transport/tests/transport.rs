//! The transport end to end: a real Unix socket, the server, the client
//! library, a hub over the client-events fake source, and a fake command
//! service with the kernel's once-only rule (section 3.6, steps 4 and 5).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mitzo_client_events::event::{Event, Mode, SessionOpen, SessionOpening, StartKind};
use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::{
    After, CredentialId, CredentialRef, Cursor, Digest, Hub, HubConfig, Principal, ReadRules,
    SessionId as EvSessionId,
};
use mitzo_client_transport::account::{
    ADD_KEY, AccountCredential, AddKeyParams, AddKeyRefusal, AddKeyRefusalCode, AddKeyResult,
    ApiKeyKind, ChangeKeyRefusal, ChangeKeyRefusalCode, ChangeMember, KeyValue, Member, REMOVE_KEY,
    REPLACE_KEY, RemoveKeyParams, RemoveKeyResult, ReplaceKeyParams, ReplaceKeyResult,
};
use mitzo_client_transport::ids::{GeneralId, SessionId};
use mitzo_client_transport::state::{
    InstallationStateResult, InstallationView, SessionsListResult, StateAnswer, StateRequest,
    StateResult, method as state_method,
};
use mitzo_client_transport::wire::{
    Admitted, CallerName, CallerRefusalCode, Command, CommandParams, CommandRefusal,
    CommandRefusalCode, CommandResult, EndReason, ReadParams, ReadRefusalCode, Receipt,
    SubscribeParams,
};
use mitzo_client_transport::{
    Authenticated, Client, ClientError, CredentialKey, Diagnostic, Server, ServerConfig, Service,
    SubscriptionMessage,
};
use serde_json::{Value, json};

const OWNER_SECRET: &str = "owner-secret";
const SERVICE_SECRET: &str = "service-secret";
const WAIT: Duration = Duration::from_secs(5);

/// A command service with the kernel's once-only rule and nothing else.
#[derive(Default)]
struct FakeService {
    admitted: Mutex<HashMap<String, (Value, Receipt)>>,
    effects: AtomicU64,
    calls: AtomicU64,
    next_step: AtomicU64,
    revoked: Mutex<Vec<CredentialKey>>,
    /// Each key added: its label and its value.
    keys: Mutex<Vec<(String, String)>>,
    /// Each key changed: its label, the credential named, and the new value.
    changed: Mutex<Vec<(String, AccountCredential, Option<String>)>>,
    /// If set, the next command signals the first sender when it starts,
    /// then waits on the receiver before it answers.
    hold: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl Service for FakeService {
    fn add_key(&self, params: AddKeyParams) -> Result<AddKeyResult, AddKeyRefusal> {
        let mut keys = self.keys.lock().unwrap();
        if keys.iter().any(|(l, _)| *l == params.label) {
            return Err(AddKeyRefusal::bare(AddKeyRefusalCode::LabelInUse));
        }
        keys.push((params.label, params.value.expose().to_owned()));
        Ok(AddKeyResult {
            ready: true,
            credential: None,
        })
    }

    fn replace_key(&self, p: ReplaceKeyParams) -> Result<ReplaceKeyResult, ChangeKeyRefusal> {
        let value = Some(p.value.expose().to_owned());
        let mut changed = self.changed.lock().unwrap();
        changed.push((p.label, p.credential.into(), value));
        Ok(ReplaceKeyResult {
            credential: CredentialId::from_bits(changed.len() as u128),
        })
    }

    /// Always one of the refusals, so that both answers are carried.
    fn remove_key(&self, p: RemoveKeyParams) -> Result<RemoveKeyResult, ChangeKeyRefusal> {
        let mut changed = self.changed.lock().unwrap();
        changed.push((p.label, p.credential, None));
        Err(ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Stale))
    }

    fn state(
        &self,
        caller: &CallerName,
        request: StateRequest,
    ) -> Result<StateResult, mitzo_client_transport::wire::ReadRefusal> {
        use mitzo_client_transport::wire::ReadRefusal as R;
        // The owner reads the installation; a session read finds none; a
        // list is empty. Anyone else is refused, as the read rules say for
        // a provider.
        if *caller != CallerName::Owner {
            return Err(R::bare(ReadRefusalCode::Forbidden));
        }
        let answer = match request {
            StateRequest::Session(_) => return Err(R::bare(ReadRefusalCode::UnknownSession)),
            StateRequest::Sessions { .. } => StateAnswer::Sessions(Vec::new()),
            StateRequest::Installation => StateAnswer::Installation(InstallationView {
                generation: 1,
                epoch: 2,
                self_test_passed: true,
                daily_cap: None,
                day_count: 0,
                reserve_free: 4096,
                grants_all: Vec::new(),
            }),
            StateRequest::Accounts => StateAnswer::Accounts {
                accounts: Vec::new(),
                refreshed: true,
            },
            StateRequest::Manifests => StateAnswer::Manifests(Vec::new()),
        };
        Ok(StateResult {
            cursor: Cursor::Start,
            answer,
        })
    }

    fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated> {
        let key = match (caller, credential) {
            (CallerName::Owner, OWNER_SECRET) => CredentialKey(1),
            (CallerName::Service(n), SERVICE_SECRET) if n.as_str() == "gate" => CredentialKey(2),
            (CallerName::Provider(n), SERVICE_SECRET) if n.as_str() == "gate" => CredentialKey(3),
            _ => return None,
        };
        if self.revoked.lock().unwrap().contains(&key) {
            return None;
        }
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
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some((entered, release)) = self.hold.lock().unwrap().take() {
            entered.send(()).unwrap();
            release.recv().unwrap();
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
        self.effects.fetch_add(1, Ordering::SeqCst);
        let receipt = Receipt {
            command: params.id.clone(),
            step: self.next_step.fetch_add(1, Ordering::SeqCst) + 1,
            admitted: match params.command {
                Command::SessionOpen { .. } => Admitted::Opened {
                    session: SessionId(7),
                },
                _ => Admitted::Applied,
            },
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
    diags: Arc<Mutex<Vec<Diagnostic>>>,
}

impl Rig {
    fn new() -> Self {
        Self::with(HubConfig::default(), ServerConfig::default())
    }

    fn with(hub_config: HubConfig, config: ServerConfig) -> Self {
        let source = Arc::new(FakeSource::new(1, 1_000));
        let hub = Hub::new(source.clone(), ReadRules::default(), hub_config);
        let service = Arc::new(FakeService::default());
        let diags = Arc::new(Mutex::new(Vec::new()));
        let d = diags.clone();
        let server = Server::new(
            service.clone(),
            hub.clone(),
            ServerConfig {
                poll: Duration::from_millis(20),
                ..config
            },
            Arc::new(move |x| d.lock().unwrap().push(x)),
        );
        Self {
            server,
            service,
            source,
            hub,
            diags,
        }
    }

    /// A connected stream, served by the server: a socket pair, so the
    /// tests need no socket file (see `real_socket` below for one).
    fn stream(&self) -> UnixStream {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.server.attach(theirs).unwrap();
        ours
    }

    fn client(&self) -> Client {
        Client::from_stream(self.stream()).unwrap()
    }

    fn owner(&self) -> Client {
        let c = self.client();
        c.authenticate(CallerName::Owner, OWNER_SECRET).unwrap();
        c
    }

    /// Opens session `s` as the owner: one step.
    fn open_session(&self, s: &str) {
        self.source.commit(&self.hub, vec![opening(s)]).unwrap();
    }

    fn session_open(&self, s: &str) {
        let sid = EvSessionId::new(s).unwrap();
        self.source
            .commit(
                &self.hub,
                vec![(Some(sid), Event::SessionOpen(SessionOpen { instance: 1 }))],
            )
            .unwrap();
    }
}

/// Session `s`'s `session.opening`, opened by the owner.
fn opening(s: &str) -> (Option<EvSessionId>, Event) {
    {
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
        (Some(sid), opening)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.shutdown(Duration::from_millis(200));
    }
}

fn digest(b: u8) -> Digest {
    Digest::new(format!("sha256:{}", format!("{b:02x}").repeat(32))).unwrap()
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

/// A raw connection, for what the client library never sends.
struct Raw {
    stream: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Raw {
    fn connect(rig: &Rig) -> Self {
        let stream = rig.stream();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let reader = BufReader::new(stream.try_clone().unwrap());
        Self { stream, reader }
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
}

fn refusal_code(v: &Value) -> &str {
    assert_eq!(v["error"]["code"], json!(-32000), "{v}");
    v["error"]["data"]["code"].as_str().unwrap()
}

// --- callers -------------------------------------------------------------

#[test]
fn nothing_is_read_before_authenticating() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig);
    for (m, p) in [
        (
            "command",
            serde_json::to_value(close_cmd("c-1", 1)).unwrap(),
        ),
        ("event.read", json!({"after": "start"})),
        ("event.subscribe", json!({"after": "start"})),
        ("no.such.method", json!({})),
    ] {
        let v = raw.call(1, m, p);
        assert_eq!(refusal_code(&v), "unauthenticated", "{m}");
        assert_eq!(
            v["error"]["data"].as_object().unwrap().len(),
            1,
            "learns nothing else"
        );
    }
    assert_eq!(rig.service.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_wrong_credential_learns_nothing_and_a_second_authenticate_is_refused() {
    let rig = Rig::new();
    let c = rig.client();
    for (caller, cred) in [
        (CallerName::Owner, "wrong"),
        ("service:nobody".parse().unwrap(), SERVICE_SECRET),
        (CallerName::Owner, ""),
    ] {
        match c.authenticate(caller, cred) {
            Err(ClientError::Caller(r)) => assert_eq!(r.code, CallerRefusalCode::Unauthenticated),
            other => panic!("{other:?}"),
        }
    }
    let ok = c.authenticate(CallerName::Owner, OWNER_SECRET).unwrap();
    assert_eq!(ok.caller, CallerName::Owner);
    assert_eq!(ok.generation, 1);
    match c.authenticate(CallerName::Owner, OWNER_SECRET) {
        Err(ClientError::Caller(r)) => {
            assert_eq!(r.code, CallerRefusalCode::AlreadyAuthenticated)
        }
        other => panic!("{other:?}"),
    }
    // The diagnostics name the refused caller and never a credential.
    let diags = rig.diags.lock().unwrap();
    assert!(diags.iter().any(|d| d.code == "refused"));
    assert!(diags.iter().all(|d| !d.detail.contains("wrong")));
}

#[test]
fn removing_a_credential_closes_its_connections() {
    let rig = Rig::new();
    let owner = rig.owner();
    let other = rig.client();
    other
        .authenticate("service:gate".parse().unwrap(), SERVICE_SECRET)
        .unwrap();
    rig.service.revoked.lock().unwrap().push(CredentialKey(1));
    rig.server.revoke_credential(CredentialKey(1));
    // Either the write fails (not sent) or the answer never comes (sent,
    // outcome unknown), depending on when the close lands.
    assert!(matches!(
        owner.command(&close_cmd("c-1", 1)),
        Err(ClientError::Disconnected | ClientError::Io(_))
    ));
    assert_eq!(rig.service.calls.load(Ordering::SeqCst), 0);
    // The other caller's connection stays.
    assert!(
        other
            .read(&ReadParams {
                after: After::Start,
                filter: None,
                limit: None
            })
            .is_ok()
    );
    // The next connection with the removed credential is refused.
    let again = rig.client();
    assert!(matches!(
        again.authenticate(CallerName::Owner, OWNER_SECRET),
        Err(ClientError::Caller(_))
    ));
}

// --- commands ------------------------------------------------------------

#[test]
fn a_command_gets_its_receipt_and_a_duplicate_the_original() {
    let rig = Rig::new();
    let c = rig.owner();
    let first = c.command(&close_cmd("c-1", 3)).unwrap();
    let CommandResult::Admitted { receipt } = first else {
        panic!("{first:?}")
    };
    let again = c.command(&close_cmd("c-1", 3)).unwrap();
    assert_eq!(again, CommandResult::Duplicate { receipt });
    match c.command(&close_cmd("c-1", 4)) {
        Err(ClientError::Command(r)) => assert_eq!(r.code, CommandRefusalCode::Mismatch),
        other => panic!("{other:?}"),
    }
    assert_eq!(rig.service.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn an_invalid_command_is_refused_before_the_service() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig);
    let auth = raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    assert_eq!(auth["result"]["caller"], json!("owner"));
    let env = |c: Value| json!({"id": "c-1", "owner": "o", "generation": 1, "command": c});
    for c in [
        json!({"method": "session.close", "session": "s-1", "expect": 1}),
        json!({"method": "session.restart", "session": "1"}),
        json!({"method": "turn.submit", "session": "1", "expect": 1, "prompt": "p", "start": "resume", "seed": "s"}),
        json!({"method": "session.close", "session": "1", "expect": 1, "extra": true}),
        json!({"method": "unknown"}),
    ] {
        let v = raw.call(2, "command", env(c.clone()));
        assert_eq!(refusal_code(&v), "invalid", "{c}");
    }
    let v = raw.call(3, "no.such.method", json!({}));
    assert_eq!(refusal_code(&v), "invalid");
    assert_eq!(rig.service.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_line_that_is_not_json_leaves_the_connection_open() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig);
    raw.send("this is not json");
    let v = raw.recv();
    assert_eq!(v["error"]["code"], json!(-32700));
    assert_eq!(v["id"], Value::Null);
    let v = raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    assert!(v.get("result").is_some(), "{v}");
}

#[test]
fn a_line_past_the_bound_closes_the_connection() {
    let rig = Rig::with(
        HubConfig::default(),
        ServerConfig {
            max_line: 64,
            ..ServerConfig::default()
        },
    );
    let mut raw = Raw::connect(&rig);
    // The server may close before the whole line is written; a write that
    // fails for that reason is the behaviour under test.
    let line = format!("{}\n", "x".repeat(100));
    match raw.stream.write_all(line.as_bytes()) {
        Ok(()) => {}
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ) => {}
        Err(e) => panic!("{e}"),
    }
    let mut l = String::new();
    match raw.reader.read_line(&mut l) {
        Ok(0) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("not closed: {other:?} {l:?}"),
    }
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.code == "line_too_long")
    );
}

/// Brief test 8, at the transport: one effect and the original receipt,
/// including a retry after the connection dropped mid-send and after it
/// dropped before the answer was read.
#[test]
fn once_only_across_dropped_connections() {
    let rig = Rig::new();

    // Dropped mid-send: half a line, then the connection goes. Nothing was
    // read, so nothing was admitted.
    {
        let mut raw = Raw::connect(&rig);
        raw.call(
            1,
            "caller.authenticate",
            json!({"caller": "owner", "credential": OWNER_SECRET}),
        );
        let line = json!({"jsonrpc": "2.0", "id": 2, "method": "command",
            "params": serde_json::to_value(close_cmd("c-8", 3)).unwrap()})
        .to_string();
        raw.stream
            .write_all(&line.as_bytes()[..line.len() / 2])
            .unwrap();
    }
    wait_for(|| rig.server.connection_count() == 0);
    assert_eq!(rig.service.effects.load(Ordering::SeqCst), 0);

    // Sent whole, and the connection dropped before the answer was read.
    {
        let mut raw = Raw::connect(&rig);
        raw.call(
            1,
            "caller.authenticate",
            json!({"caller": "owner", "credential": OWNER_SECRET}),
        );
        raw.send(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "command",
                "params": serde_json::to_value(close_cmd("c-8", 3)).unwrap()})
            .to_string(),
        );
    }
    wait_for(|| rig.service.calls.load(Ordering::SeqCst) == 1);

    // The retry, with the same ID and payload, on a new connection.
    let c = rig.owner();
    let r1 = c.command(&close_cmd("c-8", 3)).unwrap();
    let r2 = c.command(&close_cmd("c-8", 3)).unwrap();
    let (CommandResult::Duplicate { receipt: a }, CommandResult::Duplicate { receipt: b }) =
        (&r1, &r2)
    else {
        panic!("{r1:?} {r2:?}")
    };
    assert_eq!(a, b);
    assert_eq!(a.command, "c-8".parse::<GeneralId>().unwrap());
    assert_eq!(rig.service.effects.load(Ordering::SeqCst), 1);
}

#[test]
fn going_away_sends_no_command() {
    let rig = Rig::new();
    rig.open_session("7");
    {
        let c = rig.owner();
        let _sub = c
            .subscribe(&SubscribeParams {
                after: After::Start,
                filter: None,
            })
            .unwrap();
        c.close();
    }
    wait_for(|| rig.server.connection_count() == 0);
    assert_eq!(rig.service.calls.load(Ordering::SeqCst), 0);
    wait_for(|| rig.hub.subscriber_count() == 0);
}

// --- events --------------------------------------------------------------

#[test]
fn read_pages_through_the_log() {
    let rig = Rig::new();
    rig.open_session("7");
    rig.session_open("7");
    let c = rig.owner();
    let page = c
        .read(&ReadParams {
            after: After::Start,
            filter: None,
            limit: Some(1),
        })
        .unwrap();
    assert_eq!(page.events.len(), 1);
    let rest = c
        .read(&ReadParams {
            after: page.next.into(),
            filter: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(rest.events.len(), 1);
    assert_eq!(rest.next, rest.head);
    // The wire form: the events' own JSON, cursor first.
    let v = serde_json::to_value(&rest.events[0]).unwrap();
    assert_eq!(v["type"], json!("session.open"));
    assert_eq!(v["session"], json!("7"));
}

#[test]
fn read_refusals_carry_their_codes() {
    let rig = Rig::new();
    let c = rig.owner();
    let bad = |p: ReadParams| match c.read(&p) {
        Err(ClientError::Read(r)) => r,
        other => panic!("{other:?}"),
    };
    let r = bad(ReadParams {
        after: After::Start,
        filter: None,
        limit: Some(0),
    });
    assert_eq!(r.code, ReadRefusalCode::Invalid);
    let r = bad(ReadParams {
        after: "c1.99.0".to_owned().try_into().unwrap(),
        filter: None,
        limit: None,
    });
    assert_eq!(r.code, ReadRefusalCode::CursorAhead);
    assert_eq!(r.head, Some(Cursor::Start));
    // Not a session ID: the client library cannot build such a filter, so
    // it is sent raw.
    let mut raw = Raw::connect(&rig);
    raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    let v = raw.call(
        2,
        "event.read",
        json!({"after": "start", "filter": {"session": "s-1"}}),
    );
    assert_eq!(refusal_code(&v), "invalid", "not a session ID");
    let r = bad(ReadParams {
        after: After::Start,
        filter: Some(serde_json::from_value(json!({"session": "9"})).unwrap()),
        limit: None,
    });
    assert_eq!(r.code, ReadRefusalCode::UnknownSession);

    let p = rig.client();
    p.authenticate("provider:gate".parse().unwrap(), SERVICE_SECRET)
        .unwrap();
    match p.read(&ReadParams {
        after: After::Start,
        filter: None,
        limit: None,
    }) {
        Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }
    let s = rig.client();
    s.authenticate("service:gate".parse().unwrap(), SERVICE_SECRET)
        .unwrap();
    rig.open_session("7");
    match s.read(&ReadParams {
        after: After::Start,
        filter: Some(serde_json::from_value(json!({"session": "7"})).unwrap()),
        limit: None,
    }) {
        Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }
}

/// The current-state reads (revision 21, section 3.12): a result names its
/// cursor and the method's member; params are checked strictly; a refusal
/// is a read refusal; an unknown method is still refused.
#[test]
fn current_state_reads_answer_with_a_cursor_and_refuse_as_reads() {
    let rig = Rig::new();
    let c = rig.owner();
    let r: InstallationStateResult = c
        .state(state_method::INSTALLATION_STATE, &json!({}))
        .unwrap();
    assert_eq!(r.cursor, Cursor::Start);
    assert_eq!(r.installation.reserve_free, 4096);
    let r: SessionsListResult = c
        .state(state_method::SESSIONS_LIST, &json!({"live_only": true}))
        .unwrap();
    assert!(r.sessions.is_empty());
    let refused = |m: &str, p: Value| match c.state::<Value>(m, &p) {
        Err(ClientError::Read(r)) => r.code,
        other => panic!("{m}: {other:?}"),
    };
    assert_eq!(
        refused(state_method::SESSION_STATE, json!({"session": "9"})),
        ReadRefusalCode::UnknownSession
    );
    for (m, p) in [
        (state_method::SESSION_STATE, json!({})),
        (state_method::SESSION_STATE, json!({"session": "s-1"})),
        (state_method::SESSIONS_LIST, json!({"live_only": null})),
        (state_method::INSTALLATION_STATE, json!({"x": 1})),
        (state_method::MANIFESTS_LIST, json!([])),
    ] {
        assert_eq!(refused(m, p.clone()), ReadRefusalCode::Invalid, "{m} {p}");
    }

    let p = rig.client();
    p.authenticate("provider:gate".parse().unwrap(), SERVICE_SECRET)
        .unwrap();
    match p.state::<Value>(state_method::ACCOUNTS_LIST, &json!({})) {
        Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }

    let mut raw = Raw::connect(&rig);
    raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    let v = raw.call(2, "session.states", json!({}));
    assert_eq!(refusal_code(&v), "invalid", "an unknown method");
}

/// Kernel note revision 24, `ENROL-key`: the owner adds a key, once under
/// a label. Its bytes reach the service as they were sent.
#[test]
fn the_owner_adds_a_key_and_a_second_under_the_label_is_refused() {
    let rig = Rig::new();
    let c = rig.owner();
    // Characters JSON escapes, and longer than the reader's own buffer
    // holds: the line is read in parts.
    let value = format!("k\"\\{}", "x".repeat(4_000));
    let params = AddKeyParams {
        label: "work".into(),
        kind: ApiKeyKind::Anthropic,
        models: Some(vec!["m".repeat(200); 1]),
        value: KeyValue::new(value.clone()),
    };
    assert_eq!(
        c.add_key(&params).unwrap(),
        AddKeyResult {
            ready: true,
            credential: None
        }
    );
    match c.add_key(&params) {
        Err(ClientError::AddKey(r)) => assert_eq!(r.code, AddKeyRefusalCode::LabelInUse),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        *rig.service.keys.lock().unwrap(),
        vec![("work".to_owned(), value)]
    );
    // The connection goes on.
    assert!(matches!(
        c.command(&close_cmd("after", 1)).unwrap(),
        CommandResult::Admitted { .. }
    ));
}

/// Only the owner adds a key. Anyone else is refused before the params are
/// looked at, and none of it reaches a diagnostic or an answer.
#[test]
fn a_key_from_anyone_else_or_malformed_goes_nowhere() {
    const MARK: &str = "MARK-7f3a-not-a-real-key";
    let rig = Rig::new();
    let good = json!({"label": "work", "kind": "openai-api-key", "value": MARK});
    let mut said = Vec::new();

    let mut raw = Raw::connect(&rig);
    let v = raw.call(1, ADD_KEY, good.clone());
    assert_eq!(refusal_code(&v), "unauthenticated");
    said.push(v);
    for caller in ["service:gate", "provider:gate"] {
        let mut raw = Raw::connect(&rig);
        raw.call(
            1,
            "caller.authenticate",
            json!({"caller": caller, "credential": SERVICE_SECRET}),
        );
        for params in [good.clone(), json!({"value": [MARK]})] {
            let v = raw.call(2, ADD_KEY, params);
            assert_eq!(refusal_code(&v), "forbidden", "{caller}");
            said.push(v);
        }
    }

    let mut raw = Raw::connect(&rig);
    raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    for (params, member) in [
        (
            json!({"label": MARK, "kind": MARK, "value": MARK}),
            json!("kind"),
        ),
        (
            json!({"label": "a b", "kind": "openai-api-key", "value": MARK}),
            json!("label"),
        ),
        (
            json!({"label": "w", "kind": "openai-api-key", "value": format!("{MARK} ")}),
            json!("value"),
        ),
        (
            json!({"label": "w", "kind": "openai-api-key", "models": MARK, "value": MARK}),
            json!("models"),
        ),
        (
            json!({"label": "w", "kind": "openai-api-key", "value": MARK, "note": MARK}),
            Value::Null,
        ),
    ] {
        let v = raw.call(2, ADD_KEY, params);
        assert_eq!(refusal_code(&v), "invalid");
        assert_eq!(v["error"]["data"]["member"], member, "{v}");
        said.push(v);
    }
    // Not a request at all, and params that are not an object.
    raw.send(&format!(
        "{{\"method\": \"{ADD_KEY}\", \"value\": \"{MARK}\""
    ));
    said.push(raw.recv());
    said.push(raw.call(3, ADD_KEY, json!([MARK])));

    let said = format!("{said:?} {:?}", rig.diags.lock().unwrap());
    assert!(!said.contains(MARK), "{said}");
    assert!(rig.service.keys.lock().unwrap().is_empty());

    // The client library reads the member too.
    let c = rig.owner();
    let params = AddKeyParams {
        label: "a b".into(),
        kind: ApiKeyKind::OpenAi,
        models: None,
        value: KeyValue::new(MARK),
    };
    match c.add_key(&params) {
        Err(ClientError::AddKey(r)) => {
            assert_eq!(r, AddKeyRefusal::invalid(Some(Member::Label)));
        }
        other => panic!("{other:?}"),
    }
}

/// Kernel note revision 26, `ENROL-change`: a replacement and a removal
/// name the credential, which reaches the service with the value as sent.
#[test]
fn the_owner_changes_a_key_by_the_credential_it_names() {
    let rig = Rig::new();
    let c = rig.owner();
    let value = format!("k\"\\{}", "x".repeat(4_000));
    let named = CredentialRef::Id(CredentialId::from_bits(9));
    let replaced = c.replace_key(&ReplaceKeyParams {
        label: "work".into(),
        credential: named,
        models: None,
        value: KeyValue::new(value.clone()),
    });
    assert_eq!(replaced.unwrap().credential, CredentialId::from_bits(1));
    let unreadable = AccountCredential::Unreadable;
    for credential in [CredentialRef::None.into(), unreadable] {
        let label = "work".into();
        match c.remove_key(&RemoveKeyParams { label, credential }) {
            Err(ClientError::ChangeKey(r)) => {
                assert_eq!(r, ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Stale));
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(
        *rig.service.changed.lock().unwrap(),
        vec![
            ("work".to_owned(), named.into(), Some(value)),
            ("work".to_owned(), CredentialRef::None.into(), None),
            ("work".to_owned(), unreadable, None)
        ]
    );
    // The connection goes on.
    assert!(matches!(
        c.command(&close_cmd("after", 1)).unwrap(),
        CommandResult::Admitted { .. }
    ));
}

/// Only the owner changes a key. Anyone else is refused before the params
/// are looked at, and none of what was sent reaches a diagnostic or an
/// answer.
#[test]
fn a_change_from_anyone_else_or_malformed_goes_nowhere() {
    const MARK: &str = "MARK-7f3a-not-a-real-key";
    let rig = Rig::new();
    let mut said = Vec::new();
    let replace = json!({"label": "work", "credential": "none", "value": MARK});
    let remove = json!({"label": "work", "credential": "none"});
    let calls = [(REPLACE_KEY, &replace), (REMOVE_KEY, &remove)];

    let mut raw = Raw::connect(&rig);
    for (method, params) in calls {
        let v = raw.call(1, method, params.clone());
        assert_eq!(refusal_code(&v), "unauthenticated");
        said.push(v);
    }
    for caller in ["service:gate", "provider:gate"] {
        let mut raw = Raw::connect(&rig);
        raw.call(
            1,
            "caller.authenticate",
            json!({"caller": caller, "credential": SERVICE_SECRET}),
        );
        for (method, params) in calls {
            for params in [params.clone(), json!({"value": [MARK]})] {
                let v = raw.call(2, method, params);
                assert_eq!(refusal_code(&v), "forbidden", "{caller}");
                said.push(v);
            }
        }
    }

    let mut raw = Raw::connect(&rig);
    raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    let with = |params: &Value, name: &str, v: Value| {
        let mut params = params.clone();
        params[name] = v;
        params
    };
    for (method, params, member) in [
        (
            REPLACE_KEY,
            with(&replace, "label", json!("a b")),
            json!("label"),
        ),
        (
            REPLACE_KEY,
            with(&replace, "credential", json!(MARK)),
            json!("credential"),
        ),
        (
            REPLACE_KEY,
            with(&replace, "models", json!(MARK)),
            json!("models"),
        ),
        (
            REPLACE_KEY,
            with(&replace, "value", json!(format!("{MARK} "))),
            json!("value"),
        ),
        (
            REPLACE_KEY,
            with(&replace, "kind", json!(MARK)),
            Value::Null,
        ),
        (REPLACE_KEY, json!([MARK]), Value::Null),
        (
            REMOVE_KEY,
            with(&remove, "label", json!("a b")),
            json!("label"),
        ),
        (
            REMOVE_KEY,
            with(&remove, "credential", json!(MARK)),
            json!("credential"),
        ),
        (REMOVE_KEY, with(&remove, "value", json!(MARK)), Value::Null),
    ] {
        let v = raw.call(2, method, params);
        assert_eq!(refusal_code(&v), "invalid", "{v}");
        assert_eq!(v["error"]["data"]["member"], member, "{v}");
        said.push(v);
    }
    let said = format!("{said:?} {:?}", rig.diags.lock().unwrap());
    assert!(!said.contains(MARK), "{said}");
    assert!(rig.service.changed.lock().unwrap().is_empty());

    // The client library reads the member too.
    let c = rig.owner();
    match c.remove_key(&RemoveKeyParams {
        label: "a b".into(),
        credential: CredentialRef::None.into(),
    }) {
        Err(ClientError::ChangeKey(r)) => {
            assert_eq!(r, ChangeKeyRefusal::invalid(Some(ChangeMember::Label)));
        }
        other => panic!("{other:?}"),
    }
}

/// After a rotation, a cursor before the current generation reaches the
/// client as `history_rotated` with `first_cursor`, for a read and a
/// subscription (kernel note revision 21; decision E3).
#[test]
fn a_cursor_before_a_rotation_is_refused_history_rotated() {
    let rig = Rig::new();
    rig.open_session("7");
    rig.session_open("7");
    let Cursor::At(last) = mitzo_client_events::EventSource::head(&*rig.source) else {
        panic!("the log is empty")
    };
    rig.source
        .rotate(Digest::new(format!("sha256:{}", "a".repeat(64))).unwrap());
    let c = rig.owner();
    let before = After::Cursor(mitzo_client_events::Position::new(last.seq - 1, 0));
    let check = |r: Result<(), ClientError>| match r {
        Err(ClientError::Read(r)) => {
            assert_eq!(r.code, ReadRefusalCode::HistoryRotated);
            assert_eq!(r.first_cursor, Some(last));
            assert_eq!(r.head, None);
        }
        other => panic!("{other:?}"),
    };
    check(
        c.read(&ReadParams {
            after: before,
            filter: None,
            limit: None,
        })
        .map(|_| ()),
    );
    check(
        c.subscribe(&SubscribeParams {
            after: before,
            filter: None,
        })
        .map(|_| ()),
    );
    // From first_cursor the read goes on, with store.rotated first.
    let page = c
        .read(&ReadParams {
            after: After::Cursor(last),
            filter: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].event.type_name(), "store.rotated");
}

/// A read refusal that breaks a rule between members is the kernel breaking
/// the protocol, not a refusal the caller acts on.
#[test]
fn a_read_refusal_that_breaks_a_member_rule_is_a_protocol_error() {
    for data in [
        json!({"code": "history_rotated"}),
        json!({"code": "cursor_ahead"}),
        json!({"code": "limit", "first_cursor": "c1.3.0"}),
    ] {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut reader = BufReader::new(theirs.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let reply = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "error": {"code": -32000, "message": "refused", "data": data},
            });
            let mut out = theirs;
            out.write_all(format!("{reply}\n").as_bytes()).unwrap();
            out
        });
        let c = Client::from_stream(ours).unwrap();
        let r = c.read(&ReadParams {
            after: After::Start,
            filter: None,
            limit: None,
        });
        assert!(matches!(r, Err(ClientError::Protocol(_))), "{r:?}");
        drop(peer.join().unwrap());
    }
}

#[test]
fn a_subscription_catches_up_then_follows() {
    let rig = Rig::new();
    rig.open_session("7");
    let c = rig.owner();
    let sub = c
        .subscribe(&SubscribeParams {
            after: After::Start,
            filter: None,
        })
        .unwrap();
    assert_ne!(sub.head, Cursor::Start);
    let Some(SubscriptionMessage::Batch(caught)) = sub.recv_timeout(WAIT) else {
        panic!("catch-up")
    };
    assert_eq!(caught.len(), 1);
    rig.session_open("7");
    let Some(SubscriptionMessage::Batch(live)) = sub.recv_timeout(WAIT) else {
        panic!("live")
    };
    assert_eq!(live.len(), 1);
    assert!(live[0].position > caught[0].position);

    c.unsubscribe(&sub.id).unwrap();
    wait_for(|| rig.hub.subscriber_count() == 0);
}

#[test]
fn a_slow_subscriber_is_ended_lagged_and_resumes_with_nothing_lost() {
    let rig = Rig::with(
        HubConfig {
            subscriber_buffer: 2,
            ..HubConfig::default()
        },
        ServerConfig::default(),
    );
    let c = rig.owner();
    // Subscribe at the head, then publish more than the buffer holds in one
    // step: publish overflows the buffer under one lock, every time, before
    // the subscription's thread can drain any of it.
    let sub = c
        .subscribe(&SubscribeParams {
            after: After::Head,
            filter: None,
        })
        .unwrap();
    rig.source
        .commit(&rig.hub, (0..50).map(|i| opening(&i.to_string())).collect())
        .unwrap();
    let mut got = 0;
    let resume = loop {
        match sub.recv_timeout(WAIT) {
            Some(SubscriptionMessage::Batch(b)) => got += b.len(),
            Some(SubscriptionMessage::End(e)) => {
                assert_eq!(e.reason, EndReason::Lagged);
                break e.resume_after;
            }
            other => panic!("{other:?}"),
        }
    };
    let rest = c
        .read(&ReadParams {
            after: resume.into(),
            filter: None,
            limit: None,
        })
        .unwrap();
    assert_eq!(got + rest.events.len(), 50, "nothing lost");
}

/// A bounded subscription whose consumer takes nothing holds no more than
/// its bound: the connection ends, the consumer is told why, and what it
/// had no room for is read again from the last event it took.
#[test]
fn a_bounded_subscription_ends_at_its_bound_with_nothing_lost() {
    const BOUND: usize = 2;
    let rig = Rig::new();
    let c = rig.owner();
    let params = SubscribeParams {
        after: After::Start,
        filter: None,
    };
    let sub = c.subscribe_bounded(&params, BOUND).unwrap();
    assert!(!sub.fell_behind());
    let mut opened = 0;
    while !c.is_closed() {
        assert!(opened < 5_000, "the bound was never reached");
        rig.open_session(&opened.to_string());
        opened += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(sub.fell_behind());

    let mut waiting = 0;
    let mut got = Vec::new();
    loop {
        match sub.recv_timeout(WAIT) {
            Some(SubscriptionMessage::Batch(b)) => {
                waiting += 1;
                got.extend(b);
            }
            Some(SubscriptionMessage::Disconnected) => break,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(waiting, BOUND, "no more than the bound was held");
    let again = rig.owner();
    let mut after = After::Cursor(got.last().unwrap().position);
    loop {
        let page = again
            .read(&ReadParams {
                after,
                filter: None,
                limit: None,
            })
            .unwrap();
        got.extend(page.events);
        after = page.next.into();
        if page.next == page.head {
            break;
        }
    }
    assert_eq!(got, rig.source.all(), "nothing lost and nothing twice");
}

#[test]
fn shutdown_ends_subscriptions_with_their_resume_point() {
    let rig = Rig::new();
    rig.open_session("7");
    let c = rig.owner();
    let sub = c
        .subscribe(&SubscribeParams {
            after: After::Start,
            filter: None,
        })
        .unwrap();
    assert!(matches!(
        sub.recv_timeout(WAIT),
        Some(SubscriptionMessage::Batch(_))
    ));
    rig.hub.shutdown();
    match sub.recv_timeout(WAIT) {
        Some(SubscriptionMessage::End(e)) => {
            assert_eq!(e.reason, EndReason::Shutdown);
            assert_eq!(e.resume_after, sub.head);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn kernel_failing_reaches_every_connection() {
    let rig = Rig::new();
    let c = rig.owner();
    let sub = c
        .subscribe(&SubscribeParams {
            after: After::Head,
            filter: None,
        })
        .unwrap();
    rig.server.kernel_failing();
    assert_eq!(
        sub.recv_timeout(WAIT),
        Some(SubscriptionMessage::KernelFailing)
    );
    assert!(c.kernel_failing());
}

/// A sandbox that denies binding a socket can set this to skip the two
/// tests below; CI never sets it, so there they always run.
fn socket_bind_denied_here() -> bool {
    if std::env::var_os("MITZO_TEST_NO_SOCKET_BIND").is_some() {
        eprintln!("skipped: MITZO_TEST_NO_SOCKET_BIND is set");
        return true;
    }
    false
}

fn socket_dir() -> tempfile::TempDir {
    // Short names: a socket path is bounded (104 bytes on macOS).
    tempfile::Builder::new()
        .prefix("k")
        .rand_bytes(4)
        .tempdir()
        .unwrap()
}

#[test]
fn real_socket_the_owners_alone_and_removed_at_shutdown() {
    use std::os::unix::fs::PermissionsExt;
    if socket_bind_denied_here() {
        return;
    }
    let rig = Rig::new();
    let dir = socket_dir();
    let path: PathBuf = dir.path().join("s");
    rig.server.listen(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // A second listen, and a bind over an existing path, are refused.
    assert!(rig.server.listen(&path).is_err());

    let c = Client::connect(&path).unwrap();
    c.authenticate(CallerName::Owner, OWNER_SECRET).unwrap();
    let r = c.command(&close_cmd("c-1", 1)).unwrap();
    assert!(matches!(r, CommandResult::Admitted { .. }));
    rig.server.shutdown(Duration::from_millis(100));
    assert!(!path.exists());
    assert!(matches!(
        c.command(&close_cmd("c-2", 1)),
        Err(ClientError::Disconnected | ClientError::Io(_))
    ));
}

#[test]
fn real_socket_an_existing_path_is_never_replaced() {
    if socket_bind_denied_here() {
        return;
    }
    let dir = socket_dir();
    let path = dir.path().join("s");
    std::fs::write(&path, b"not a socket").unwrap();
    let rig = Rig::new();
    assert!(rig.server.listen(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"not a socket");
}

#[test]
fn real_socket_shutdown_returns_when_the_socket_file_is_gone() {
    if socket_bind_denied_here() {
        return;
    }
    let rig = Rig::new();
    let dir = socket_dir();
    let path = dir.path().join("s");
    rig.server.listen(&path).unwrap();
    // Nothing can connect to wake an accept that blocks.
    std::fs::remove_file(&path).unwrap();
    let server = rig.server.clone();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        server.shutdown(Duration::from_millis(50));
        done.send(()).unwrap();
    });
    finished.recv_timeout(WAIT).expect("shutdown returned");
}

/// Requests already sent on a connection whose credential is revoked are
/// never handed to the service: once revoke_credential returns, nothing of
/// that connection runs or starts.
#[test]
fn requests_buffered_before_a_revocation_are_never_admitted() {
    let rig = Rig::new();
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    *rig.service.hold.lock().unwrap() = Some((entered_tx, release_rx));

    let mut raw = Raw::connect(&rig);
    raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    // Three commands in one write: the first is held in the service, the
    // other two wait in the connection's buffer.
    let mut lines = String::new();
    for (n, id) in [(2, "c-a"), (3, "c-b"), (4, "c-c")] {
        lines.push_str(
            &json!({"jsonrpc": "2.0", "id": n, "method": "command",
                "params": serde_json::to_value(close_cmd(id, 1)).unwrap()})
            .to_string(),
        );
        lines.push('\n');
    }
    raw.stream.write_all(lines.as_bytes()).unwrap();
    entered
        .recv_timeout(WAIT)
        .expect("the first command started");

    let server = rig.server.clone();
    let (revoked_tx, revoked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        server.revoke_credential(CredentialKey(1));
        revoked_tx.send(()).unwrap();
    });
    // The revocation waits for the running command.
    assert!(revoked.recv_timeout(Duration::from_millis(100)).is_err());
    release.send(()).unwrap();
    revoked.recv_timeout(WAIT).expect("revoked");
    // Only the command already running reached the service.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.service.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn kernel_failing_is_not_told_to_an_unauthenticated_connection() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig);
    rig.server.kernel_failing();
    // The next line is the answer to this request, not a notification.
    let v = raw.call(7, "event.read", json!({"after": "start"}));
    assert_eq!(v["id"], json!(7), "{v}");
    assert_eq!(refusal_code(&v), "unauthenticated");
}

#[test]
fn nothing_is_attached_after_shutdown() {
    let rig = Rig::new();
    rig.server.shutdown(Duration::from_millis(10));
    let (_ours, theirs) = UnixStream::pair().unwrap();
    assert!(rig.server.attach(theirs).is_err());
    assert_eq!(rig.server.connection_count(), 0);
}

#[test]
fn a_filter_member_is_never_null_or_repeated() {
    let rig = Rig::new();
    let mut raw = Raw::connect(&rig);
    raw.call(
        1,
        "caller.authenticate",
        json!({"caller": "owner", "credential": OWNER_SECRET}),
    );
    for (n, filter) in [
        (2, json!({"session": null})),
        (3, json!({"groups": null})),
        (4, json!({"groups": ["session", "session"]})),
    ] {
        for method in ["event.read", "event.subscribe"] {
            let v = raw.call(n, method, json!({"after": "start", "filter": filter}));
            assert_eq!(refusal_code(&v), "invalid", "{method} {filter}");
        }
    }
}

fn wait_for(cond: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + WAIT;
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}
