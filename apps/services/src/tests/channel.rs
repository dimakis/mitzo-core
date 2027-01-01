//! The gateway's channel (application spec, sections 3.4 and 9, slice 18).
//! The gateway's own side is tested against this one in
//! `apps/gateway/src/tests/services.rs`; here a test speaks the wire itself.
//! What the store does runs on a store of either kind.

use std::path::Path;

use mitzo_client_events::event::{
    CancelCause, EffectClass, Empty, InputContent, Mode, OpKind, OpProposed, SessionOpen,
    SessionOpening, SessionStopping, StartKind, SteerBecameTurn, SteerRef, StopCause,
    TurnCancelling, TurnStarted, TurnSteer,
};
use mitzo_client_events::ids::{OperationId, Origin, Principal, SteerId, TurnId as EvTurnId};
use mitzo_client_transport::ids::{GeneralId, SessionId, TurnId};
use mitzo_client_transport::state::{SessionStateName, TurnStateName, TurnView};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

use super::*;
use crate::Diagnostic;
use crate::channel::store::NotApplied;
use crate::channel::wire::{
    self, Answer, Change, CopyOf, RefusalCode, SessionNow, ToGateway, ToServices,
};
use crate::channel::{Channel, Server, listen};
use crate::inbox::{HandOver, Refusal, State, Withdrawn};

const SECRET: &str = "the-gateways-secret";

pub(super) fn open(session: u64) -> SessionNow {
    SessionNow {
        session: SessionId(session),
        state: SessionStateName::Open,
        revision: 1,
        instance: 1,
        turn: None,
        steer_pending: false,
    }
}

pub(super) fn cursor(seq: u64) -> Cursor {
    Cursor::try_from(format!("c1.{seq}.0")).expect("a cursor")
}

/// The channel over a store in memory. A connection is a pair of sockets, as
/// the kernel's tests make theirs; the listener has its own test.
pub(super) struct Rig {
    server: Server,
    pub(super) channel: Channel,
    pub(super) store: Store,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
}

impl Rig {
    pub(super) fn new() -> Self {
        let (channel, store) = (Channel::new(), Store::memory());
        let diags = Arc::new(Mutex::new(Vec::new()));
        let d = Arc::clone(&diags);
        let diag = Arc::new(move |x| d.lock().expect("diagnostics").push(x));
        Rig {
            server: Server::new(channel.clone(), SECRET, store.clone(), diag),
            channel,
            store,
            diags,
        }
    }

    async fn connect(&self) -> Wire {
        let (ours, theirs) = UnixStream::pair().expect("a pair of sockets");
        let server = self.server.clone();
        tokio::spawn(async move { server.attach(theirs).await });
        let (read, write) = ours.into_split();
        Wire {
            read: BufReader::new(read),
            write,
        }
    }

    /// The gateway, welcomed.
    pub(super) async fn gateway(&self) -> Wire {
        let mut wire = self.connect().await;
        let welcome = wire.ask(&hello("gateway", SECRET)).await;
        assert!(matches!(welcome, Some(ToGateway::Welcome { .. })));
        wire
    }

    /// The gateway, its exchange complete, with these sessions and holds.
    async fn exchanged(&self, sessions: Vec<SessionNow>, holds: &[u64]) -> Wire {
        let mut gateway = self.gateway().await;
        gateway.holds(1, holds).await;
        let at = cursor(1);
        let states = ToServices::States {
            cursor: at,
            sessions,
        };
        let applied = gateway.ask(&states).await;
        assert_eq!(applied, Some(ToGateway::Applied { cursor: at }));
        gateway.say(&ToServices::Exchanged {}).await;
        self.until(|s| s.exchanged).await;
        gateway
    }

    pub(super) async fn until(&self, is: impl Fn(&crate::channel::Status) -> bool) {
        let mut changes = self.channel.changes();
        tokio::time::timeout(Duration::from_secs(5), changes.wait_for(|s| is(s)))
            .await
            .expect("in time")
            .expect("the channel is there");
    }

    fn codes(&self) -> Vec<&'static str> {
        let diags = self.diags.lock().expect("diagnostics");
        diags.iter().map(|d| d.code).collect()
    }
}

/// One end of a connection to the channel.
pub(super) struct Wire {
    read: BufReader<OwnedReadHalf>,
    write: OwnedWriteHalf,
}

impl Wire {
    async fn say(&mut self, message: &ToServices) {
        wire::write(&mut self.write, message).await.expect("sends");
    }

    /// What services say next, or `None` if they closed the connection.
    async fn hears(&mut self) -> Option<ToGateway> {
        let next = wire::read(&mut self.read, wire::LINE_MAX);
        let next = tokio::time::timeout(Duration::from_secs(5), next).await;
        // One that was closed with something unread is reset.
        next.expect("in time").unwrap_or(None)
    }

    pub(super) async fn ask(&mut self, message: &ToServices) -> Option<ToGateway> {
        self.say(message).await;
        self.hears().await
    }

    /// Says that these are all the working copies there are.
    pub(super) async fn copies(&mut self, n: u64, copies: &[(u64, &str)]) {
        let copies = copies
            .iter()
            .map(|(session, repository)| CopyOf {
                session: SessionId(*session),
                repository: repository.parse().expect("a repository"),
            })
            .collect();
        let applied = self.ask(&ToServices::Copies { n, copies }).await;
        assert_eq!(applied, Some(ToGateway::CopiesApplied { n }));
    }

    /// Says what state every session is in.
    pub(super) async fn states(&mut self, seq: u64, states: &[(u64, SessionStateName)]) {
        let cursor = cursor(seq);
        let sessions = states
            .iter()
            .map(|(session, state)| SessionNow {
                state: *state,
                ..open(*session)
            })
            .collect();
        let applied = self.ask(&ToServices::States { cursor, sessions }).await;
        assert_eq!(applied, Some(ToGateway::Applied { cursor }));
    }

    async fn holds(&mut self, n: u64, sessions: &[u64]) {
        let applied = self.ask(&holds(n, sessions)).await;
        assert_eq!(applied, Some(ToGateway::HoldsApplied { n }));
    }
}

fn hello(caller: &str, credential: &str) -> ToServices {
    ToServices::Hello {
        version: wire::VERSION,
        caller: caller.into(),
        credential: credential.into(),
    }
}

fn holds(n: u64, sessions: &[u64]) -> ToServices {
    ToServices::Holds {
        n,
        sessions: sessions.iter().map(|s| SessionId(*s)).collect(),
    }
}

fn turn(n: u128, state: TurnStateName) -> Option<TurnView> {
    let turn = TurnId(n);
    Some(TurnView { turn, state })
}

/// A caller that does not show that it is the gateway is refused and learns
/// nothing, and what it sends after that is not read.
#[tokio::test]
async fn a_caller_other_than_the_gateway_is_refused() {
    let rig = Rig::new();
    let other_version = ToServices::Hello {
        version: wire::VERSION + 1,
        caller: "gateway".into(),
        credential: SECRET.into(),
    };
    for (first, code) in [
        (hello("gateway", "another-secret"), RefusalCode::Forbidden),
        (hello("gateway", ""), RefusalCode::Forbidden),
        (hello("orchestrator", SECRET), RefusalCode::Forbidden),
        (hello("orchestrator", "its-own"), RefusalCode::Forbidden),
        // Nothing before the hello, whoever sends it.
        (holds(1, &[7]), RefusalCode::Forbidden),
        (ToServices::Exchanged {}, RefusalCode::Forbidden),
        (other_version, RefusalCode::Version),
    ] {
        let mut wire = rig.connect().await;
        assert_eq!(wire.ask(&first).await, Some(ToGateway::Refused { code }));
        let _ = wire::write(&mut wire.write, &holds(1, &[7])).await;
        assert_eq!(wire.hears().await, None, "{first:?}");
        assert!(!rig.channel.status().connected);
    }
    // Not a message, and a first line that never ends.
    for bytes in ["not a message\n".to_owned(), "x".repeat(wire::HELLO_MAX)] {
        let mut wire = rig.connect().await;
        wire.write.write_all(bytes.as_bytes()).await.expect("sends");
        let code = RefusalCode::Forbidden;
        assert_eq!(wire.hears().await, Some(ToGateway::Refused { code }));
        assert_eq!(wire.hears().await, None);
    }
    assert!(!rig.channel.exchanged());
    assert!(rig.codes().iter().all(|c| *c == "caller_refused"));
    let diags = rig.diags.lock().expect("diagnostics");
    assert!(!format!("{diags:?}").contains("secret"), "{diags:?}");
}

/// There is one gateway. A second connection does not displace the first, and
/// the place is free again once the first has gone.
#[tokio::test]
async fn the_gateway_is_connected_once() {
    let rig = Rig::new();
    let mut first = rig.gateway().await;
    let mut second = rig.connect().await;
    let code = RefusalCode::Busy;
    let refused = second.ask(&hello("gateway", SECRET)).await;
    assert_eq!(refused, Some(ToGateway::Refused { code }));
    first.holds(1, &[]).await;
    drop(first);
    rig.until(|s| !s.connected).await;
    rig.gateway().await;
}

/// Nothing may be handed over before the exchange is complete, nor while the
/// gateway is not connected. A stop made while services were down is in the
/// holds of the exchange, so it is in force from the first moment.
#[tokio::test]
async fn nothing_is_handed_over_until_the_exchange_is_complete() {
    let rig = Rig::new();
    let shut = || async { rig.channel.enter().await.is_none() };
    assert!(shut().await);
    let mut gateway = rig.gateway().await;
    assert!(shut().await);
    gateway.holds(1, &[7]).await;
    assert!(shut().await);
    let states = ToServices::States {
        cursor: cursor(1),
        sessions: vec![open(7), open(8)],
    };
    gateway.ask(&states).await;
    assert!(shut().await);
    gateway.say(&ToServices::Exchanged {}).await;
    rig.until(|s| s.exchanged).await;
    let pass = rig.channel.enter().await.expect("a pass");
    assert!(pass.held(SessionId(7)));
    assert!(!pass.held(SessionId(8)));
    drop(pass);

    // The channel goes down, and what is held may have changed since.
    drop(gateway);
    rig.until(|s| !s.connected).await;
    assert!(shut().await);
    let mut gateway = rig.gateway().await;
    assert!(shut().await, "connected again is not enough");
    gateway.holds(1, &[8]).await;
    assert!(shut().await);
    gateway.say(&ToServices::Exchanged {}).await;
    rig.until(|s| s.exchanged).await;
    let pass = rig.channel.enter().await.expect("a pass");
    assert!(pass.held(SessionId(8)));
    assert!(!pass.held(SessionId(7)));
}

/// An exchange that leaves out the holds or the sessions is not one.
#[tokio::test]
async fn an_exchange_that_left_something_out_is_not_complete() {
    let states = ToServices::States {
        cursor: cursor(1),
        sessions: vec![],
    };
    for before in [None, Some(holds(1, &[])), Some(states)] {
        let rig = Rig::new();
        let mut gateway = rig.gateway().await;
        if let Some(before) = &before {
            gateway.ask(before).await;
        }
        gateway.say(&ToServices::Exchanged {}).await;
        assert_eq!(gateway.hears().await, None, "{before:?}");
        rig.until(|s| !s.connected).await;
        assert!(rig.channel.enter().await.is_none());
        assert_eq!(rig.codes(), ["protocol"]);
    }
}

/// A hold that arrives while an input is handed over waits, and is confirmed
/// only after. The next one to enter sees it.
#[tokio::test]
async fn a_hold_and_a_hand_over_come_one_after_the_other() {
    let rig = Rig::new();
    let mut gateway = rig.exchanged(vec![open(7)], &[]).await;
    let pass = rig.channel.enter().await.expect("a pass");
    assert!(!pass.held(SessionId(7)));
    gateway.say(&holds(2, &[7])).await;
    // Both are waiting now. What the gateway sent goes first.
    let next = {
        let channel = rig.channel.clone();
        tokio::spawn(async move { channel.enter().await })
    };
    let early = tokio::time::timeout(
        Duration::from_millis(100),
        gateway.read.get_mut().readable(),
    );
    assert!(early.await.is_err(), "confirmed while an input was going");
    assert!(!pass.held(SessionId(7)));
    drop(pass);
    assert_eq!(
        gateway.hears().await,
        Some(ToGateway::HoldsApplied { n: 2 })
    );
    let next = next.await.expect("ran").expect("a pass");
    assert!(next.held(SessionId(7)));
    drop(next);
    // It lifts the same way.
    gateway.holds(3, &[]).await;
    let pass = rig.channel.enter().await.expect("a pass");
    assert!(!pass.held(SessionId(7)));
}

/// The gateway resumes from the cursor services stored, and services never
/// take content from it.
#[tokio::test]
async fn the_feed_goes_on_from_the_stored_cursor_without_content() {
    let rig = Rig::new();
    let events = Log::new();
    let first = events.step(vec![opening(1), opened(1)]);
    let mut gateway = rig.exchanged(vec![open(7)], &[]).await;
    let next = cursor(9);
    let follows = |after, events: &[LoggedEvent]| ToServices::Events {
        after,
        events: events.to_vec(),
        next,
    };
    let applied = gateway.ask(&follows(cursor(1), &first)).await;
    assert_eq!(applied, Some(ToGateway::Applied { cursor: next }));
    drop(gateway);
    rig.until(|s| !s.connected).await;

    let mut gateway = rig.connect().await;
    let welcome = gateway.ask(&hello("gateway", SECRET)).await;
    let at = Some(next);
    assert_eq!(welcome, Some(ToGateway::Welcome { cursor: at }));
    // With its content, as the kernel has it.
    let started = events.step(vec![started(5)]);
    assert!(started[0].event.has_content());
    gateway.say(&follows(next, &started)).await;
    assert_eq!(gateway.hears().await, None);
    rig.until(|s| !s.connected).await;
    let known = rig.store.session(SessionId(7)).await.expect("reads");
    assert_eq!(known.expect("known").turn, None);
    assert_eq!(rig.codes(), ["protocol"]);

    // Events that do not follow: services ask for every state again.
    let mut gateway = rig.gateway().await;
    let stripped = stripped(&started);
    gateway.say(&follows(cursor(4), &stripped)).await;
    assert_eq!(gateway.hears().await, None);
    rig.until(|s| !s.connected).await;
    let mut gateway = rig.connect().await;
    let welcome = gateway.ask(&hello("gateway", SECRET)).await;
    assert_eq!(welcome, Some(ToGateway::Welcome { cursor: None }));
    assert_eq!(rig.codes(), ["protocol", "feed_gap"]);
}

/// A session opened after the exchange is unknown until the gateway forwards
/// it. That refusal is not final: the same hand-over is accepted afterwards.
#[tokio::test]
async fn a_session_that_is_not_forwarded_yet_is_not_refused_for_good() {
    let rig = Rig::new();
    let mut gateway = rig.exchanged(vec![], &[]).await;
    let rooms = Name::new("rooms").expect("a name");
    let id = |s: &str| -> GeneralId { s.parse().expect("an ID") };
    let made = rig.store.inbox_group(&rooms, &id("group")).await;
    let given = HandOver {
        key: id("key"),
        group: id("group"),
        generation: made.expect("made"),
        session: SessionId(7),
        text: "hello".into(),
        operation: None,
        may_steer: false,
        not_before: None,
        limit: None,
    };
    let hand_over = || rig.store.hand_over(&rig.channel, &rooms, &given);
    let refused = hand_over().await.expect("answers").expect_err("refused");
    assert_eq!(refused, Refusal::UnknownSession);
    assert!(!refused.is_final());

    let next = cursor(2);
    let opened = ToServices::Events {
        after: cursor(1),
        events: Log::new().step(vec![opening(1)]),
        next,
    };
    let applied = gateway.ask(&opened).await;
    assert_eq!(applied, Some(ToGateway::Applied { cursor: next }));
    let row = hand_over().await.expect("answers").expect("accepted");
    assert_eq!(row.given, given);
}

/// The socket is this account's alone, and is taken over only from a process
/// that has gone.
#[tokio::test]
async fn the_socket_is_taken_over_only_when_nobody_serves_it() {
    // A short name, because a socket's path may not be long.
    let dir = tempfile::Builder::new()
        .prefix("c")
        .tempdir()
        .expect("tempdir");
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("mode");
    };
    let path = dir.path().join("s");
    mode(dir.path(), 0o755);
    let err = listen(&path).expect_err("a directory that others can open");
    assert!(err.contains("chmod 700"), "{err}");
    mode(dir.path(), 0o700);
    let first = listen(&path).expect("listens");
    let permissions = std::fs::metadata(&path).expect("a socket").permissions();
    assert_eq!(permissions.mode() & 0o777, 0o600);
    let err = listen(&path).expect_err("still served");
    assert!(err.contains("another process"), "{err}");
    // It serves who connects.
    let rig = Rig::new();
    let server = rig.server.clone();
    let mut serving = tokio::task::JoinSet::new();
    serving.spawn(async move { server.serve(first).await });
    let (read, write) = UnixStream::connect(&path)
        .await
        .expect("connects")
        .into_split();
    let read = BufReader::new(read);
    let welcome = Wire { read, write }.ask(&hello("gateway", SECRET)).await;
    assert_eq!(welcome, Some(ToGateway::Welcome { cursor: None }));
    serving.shutdown().await;
    drop(listen(&path).expect("replaces the socket that nobody serves"));
    std::fs::remove_file(&path).expect("removes");
    std::fs::write(&path, "kept").expect("writes");
    let err = listen(&path).expect_err("not a socket");
    assert!(err.contains("not a socket"), "{err}");
    assert_eq!(std::fs::read(&path).expect("still there"), b"kept");
}

/// The health report says whether anything can be handed over.
#[tokio::test]
async fn health_reports_the_channel() {
    use tower::util::ServiceExt;
    let rig = Rig::new();
    let registry = Arc::new(Registry::new(
        &test_config(Path::new("/nowhere"), &[]),
        Timing::test(),
        rig.store.clone(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| {}),
    ));
    let app = crate::http::router(registry, rig.store.clone(), rig.channel.clone());
    let report = || async {
        let request = axum::http::Request::get("/health")
            .header("host", "localhost")
            .body(axum::body::Body::empty())
            .expect("a request");
        let answer = app.clone().oneshot(request).await.expect("answered");
        assert_eq!(answer.status(), 200);
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
        let report: serde_json::Value =
            serde_json::from_slice(&body.expect("a body")).expect("JSON");
        report["gateway"].clone()
    };
    let down = serde_json::json!({"connected": false, "exchanged": false, "last_error": null});
    assert_eq!(report().await, down);
    let gateway = rig.exchanged(vec![], &[]).await;
    let up = serde_json::json!({"connected": true, "exchanged": true, "last_error": null});
    assert_eq!(report().await, up);
    drop(gateway);
    rig.until(|s| !s.connected).await;
    assert_eq!(report().await, down);
}

/// The configuration names the socket and the credential, and shows neither
/// credential.
#[test]
fn the_channel_is_configured_with_a_socket_and_a_credential() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "gateway", SECRET);
    let load = |gateway: serde_json::Value| {
        let text = config_json(Path::new("/tmp/feed.sock"), &[]);
        let mut file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        file["gateway"] = gateway;
        load_config(dir.path(), &file.to_string())
    };
    let good = serde_json::json!({"socket": "/tmp/c.sock", "credential_file": secret});
    let cfg = load(good).expect("loads");
    let gateway = cfg.gateway.as_ref().expect("configured");
    assert_eq!(gateway.socket, Path::new("/tmp/c.sock"));
    assert_eq!(gateway.credential, SECRET);
    assert!(!format!("{cfg:?}").contains(SECRET));
    let relative = serde_json::json!({"socket": "c.sock", "credential_file": secret});
    let err = load(relative).expect_err("a relative path");
    assert!(err.contains("absolute"), "{err}");
    let more = serde_json::json!({"socket": "/c", "credential_file": secret, "owner": "x"});
    load(more).expect_err("a field that is not known");
}

/// Session 7's events, as the kernel would log them.
struct Log(FakeSource);

impl Log {
    fn new() -> Self {
        Log(FakeSource::new(1, 1_000))
    }

    fn step(&self, events: Vec<Event>) -> Vec<LoggedEvent> {
        let session = EvSessionId::from_number(7);
        let step = events.into_iter().map(|e| {
            let named = e.scope() == mitzo_client_events::Scope::Session;
            (named.then(|| session.clone()), e)
        });
        self.0.append(step.collect()).expect("events")
    }
}

fn stripped(events: &[LoggedEvent]) -> Vec<LoggedEvent> {
    let mut events = events.to_vec();
    for e in &mut events {
        e.event.strip_content();
    }
    events
}

fn sha() -> Digest {
    Digest::new(format!("sha256:{}", "ab".repeat(32))).expect("a digest")
}

fn opening(instance: u32) -> Event {
    Event::SessionOpening(SessionOpening {
        instance,
        backend: "macos-local".into(),
        manifest_digest: sha(),
        launch_digest: sha(),
        instructions_digest: None,
        mode: Mode::Agent,
        overrides: vec![],
        opened_by: Principal::Owner,
        opened_for: None,
        start_kind: StartKind::Resume,
    })
}

fn opened(instance: u32) -> Event {
    Event::SessionOpen(SessionOpen { instance })
}

fn started(turn: u128) -> Event {
    Event::TurnStarted(TurnStarted {
        turn: EvTurnId::from_bits(turn),
        origin: Origin::Owner,
        from_steer: None,
        input_digest: sha(),
        content: Some(InputContent {
            prompt: "secret words".into(),
            seed: None,
        }),
    })
}

fn ended(turn: u128) -> Event {
    Event::TurnEnded(TurnEnded {
        turn: EvTurnId::from_bits(turn),
        reason: TurnEndReason::Completed,
    })
}

fn steer(steer: u128, turn: u128) -> Event {
    Event::TurnSteer(TurnSteer {
        steer: SteerId::from_bits(steer),
        turn: EvTurnId::from_bits(turn),
        origin: Origin::Owner,
        content_digest: sha(),
        content: None,
    })
}

fn steered(steer: u128, turn: u128) -> SteerRef {
    SteerRef {
        steer: SteerId::from_bits(steer),
        turn: EvTurnId::from_bits(turn),
    }
}

/// What is known of a session follows its events, together with the cursor.
/// Events that do not follow what is stored change nothing, and the cursor is
/// given up so that every state comes again.
pub(super) async fn a_session_follows_its_events(store: Store) {
    let log = Log::new();
    let mut at = Cursor::Start;
    store.set_sessions(&[open(8)], at).await.expect("stores");
    let now = |state, revision, instance, turn, steer_pending| SessionNow {
        session: SessionId(7),
        state,
        revision,
        instance,
        turn,
        steer_pending,
    };
    use SessionStateName as S;
    use TurnStateName as T;
    let proposed = Event::OpProposed(OpProposed {
        op: OperationId::from_parts(1, 3),
        turn: EvTurnId::from_bits(5),
        instance: 1,
        tool_call_id: "t1".into(),
        tool: "Read".into(),
        kind: OpKind::Native,
        class: EffectClass::ReadOnly,
        policy_revision: 1,
        arguments_digest: sha(),
        content: None,
    });
    let cancelling = Event::TurnCancelling(TurnCancelling {
        turn: EvTurnId::from_bits(6),
        cause: CancelCause::Owner,
        deadline: 9,
    });
    let stopping = Event::SessionStopping(SessionStopping {
        cause: StopCause::Restart,
    });
    for (step, after) in [
        (vec![opening(1)], now(S::Opening, 1, 1, None, false)),
        (vec![opened(1)], now(S::Open, 2, 1, None, false)),
        (
            vec![started(5)],
            now(S::Open, 3, 1, turn(5, T::Running), false),
        ),
        (
            vec![proposed],
            now(S::Open, 3, 1, turn(5, T::Running), false),
        ),
        (
            vec![steer(6, 5)],
            now(S::Open, 3, 1, turn(5, T::Running), true),
        ),
        // A steer left unread becomes the next turn, in one step.
        (
            vec![
                Event::SteerBecameTurn(SteerBecameTurn {
                    steer: SteerId::from_bits(6),
                    turn: EvTurnId::from_bits(5),
                    new_turn: EvTurnId::from_bits(6),
                }),
                ended(5),
                started(6),
            ],
            now(S::Open, 4, 1, turn(6, T::Running), false),
        ),
        (
            vec![steer(7, 6)],
            now(S::Open, 4, 1, turn(6, T::Running), true),
        ),
        (
            vec![Event::SteerTaken(steered(7, 6))],
            now(S::Open, 4, 1, turn(6, T::Running), false),
        ),
        (
            vec![cancelling],
            now(S::Open, 4, 1, turn(6, T::Cancelling), false),
        ),
        (
            vec![ended(6), stopping],
            now(S::Stopping, 5, 1, None, false),
        ),
        (
            vec![Event::SessionClosed(Empty {})],
            now(S::Closed, 6, 1, None, false),
        ),
    ] {
        let events = stripped(&log.step(step));
        let next = Cursor::At(events.last().expect("an event").position);
        let applied = store.follow_sessions(at, &events, next).await;
        assert_eq!(applied, Ok(()));
        at = next;
        let known = store.session(SessionId(7)).await.expect("reads");
        assert_eq!(known, Some(after));
        assert_eq!(store.session_cursor().await, Ok(Some(at)));
    }
    assert_eq!(store.session(SessionId(8)).await, Ok(Some(open(8))));

    // The cursor moves over events that say nothing of a session.
    assert_eq!(store.follow_sessions(at, &[], cursor(90)).await, Ok(()));
    assert_eq!(store.session_cursor().await, Ok(Some(cursor(90))));
    let closed = store.session(SessionId(7)).await.expect("reads");

    // From another cursor, and about a session that is not known.
    let late = stripped(&log.step(vec![started(9)]));
    let mut stray = late.clone();
    stray[0].session = Some(EvSessionId::from_number(99));
    for (after, events) in [(cursor(89), &late), (cursor(90), &stray)] {
        store
            .set_sessions(&[closed.clone().expect("known")], cursor(90))
            .await
            .expect("stores");
        let refused = store.follow_sessions(after, events, cursor(91)).await;
        assert!(matches!(refused, Err(NotApplied::Gap(_))), "{refused:?}");
        assert_eq!(store.session(SessionId(7)).await.expect("reads"), closed);
        assert_eq!(store.session_cursor().await, Ok(None));
    }
}

/// Every state replaces what was known, whole.
pub(super) async fn every_state_replaces_what_was_known(store: Store) {
    assert_eq!(store.session_cursor().await, Ok(None));
    store
        .set_sessions(&[open(1), open(2)], cursor(1))
        .await
        .expect("stores");
    let two = SessionNow {
        session: SessionId(u64::MAX),
        state: SessionStateName::Unavailable,
        revision: u64::MAX,
        instance: u32::MAX,
        turn: turn(u128::MAX, TurnStateName::Waiting),
        steer_pending: true,
    };
    store
        .set_sessions(&[open(2), two.clone()], cursor(5))
        .await
        .expect("stores");
    assert_eq!(store.session(SessionId(1)).await, Ok(None));
    assert_eq!(store.session(SessionId(2)).await, Ok(Some(open(2))));
    assert_eq!(store.session(two.session).await, Ok(Some(two)));
    assert_eq!(store.session_cursor().await, Ok(Some(cursor(5))));
}

/// A change of the owner's has its effect once. Sent again it gets the same
/// answer, and the same ID with another change gets none of its effect.
pub(super) async fn a_change_is_applied_once(store: Store) {
    let rooms = Name::new("rooms").expect("a name");
    let id = |s: &str| -> GeneralId { s.parse().expect("an ID") };
    store
        .set_sessions(&[open(7)], cursor(1))
        .await
        .expect("stores");
    let generation = store.inbox_group(&rooms, &id("group")).await.expect("made");
    let mut rows = std::collections::BTreeMap::new();
    for key in ["pending", "unanswered", "refused", "kept"] {
        let given = HandOver {
            key: id(key),
            group: id("group"),
            generation,
            session: SessionId(7),
            text: "hello".into(),
            operation: None,
            may_steer: false,
            not_before: None,
            limit: None,
        };
        let row = store.hand_over(&Channel::new(), &rooms, &given).await;
        rows.insert(key, row.expect("answers").expect("accepted").id);
    }
    let set = |key: &str, state| {
        let (store, rooms, key) = (store.clone(), rooms.clone(), id(key));
        async move { store.set_inbox_state(&rooms, &key, state).await }
    };
    set("unanswered", State::Unanswered).await;
    set("refused", State::Refused("budget".into())).await;
    let cancel = |key: &str| Change::CancelRow {
        row: rows[key].clone(),
    };
    let state = |key: &str| {
        let (store, rooms, key) = (store.clone(), rooms.clone(), id(key));
        async move {
            let row = store.inbox_row(&rooms, &key).await.expect("reads");
            row.expect("a row").state
        }
    };

    for (change, answer) in [
        ("pending", Answer::Prevented),
        ("unanswered", Answer::Unknown),
    ] {
        let applied = store.apply_change(&id(change), &cancel(change)).await;
        assert_eq!(applied, Ok(answer));
    }
    assert_eq!(state("pending").await, State::Cancelled);
    assert_eq!(state("unanswered").await, State::Unanswered);
    let refused = store.apply_change(&id("c3"), &cancel("refused")).await;
    assert_eq!(refused, Ok(Answer::Prevented));
    let nothing = Change::CancelRow { row: "none".into() };
    let none = store.apply_change(&id("c4"), &nothing).await;
    assert_eq!(none, Ok(Answer::UnknownRow));

    // Again, after something else became of the row.
    let input = crate::inbox::Input {
        kind: crate::inbox::InputKind::Turn,
        id: None,
    };
    set("unanswered", State::Delivered(input)).await;
    let again = store
        .apply_change(&id("unanswered"), &cancel("unanswered"))
        .await;
    assert_eq!(again, Ok(Answer::Unknown));
    let anew = store.apply_change(&id("c5"), &cancel("unanswered")).await;
    assert_eq!(anew, Ok(Answer::Delivered));

    let reused = store.apply_change(&id("pending"), &cancel("kept")).await;
    assert_eq!(reused, Ok(Answer::IdReused));
    assert_eq!(state("kept").await, State::Pending);

    // The creator finds the row cancelled, whether it asks or tries again.
    let answer = store.inbox_cancel(&rooms, &id("pending")).await;
    assert_eq!(answer, Ok(Withdrawn::Prevented));
}

/// A session that is closed refuses a hand-over whether or not the gateway is
/// connected: that is final. One that services do not know refuses only once
/// the exchange is complete. Until then the hand-over has no answer, and no
/// row.
pub(super) async fn a_hand_over_needs_a_session_that_can_take_it(store: Store) {
    let rooms = Name::new("rooms").expect("a name");
    let id = |s: &str| -> GeneralId { s.parse().expect("an ID") };
    let generation = store.inbox_group(&rooms, &id("group")).await.expect("made");
    let to = |session: u64, key: &str| HandOver {
        key: id(key),
        group: id("group"),
        generation,
        session: SessionId(session),
        text: "hello".into(),
        operation: None,
        may_steer: false,
        not_before: None,
        limit: None,
    };
    let in_state = |session, state| SessionNow {
        state,
        ..open(session)
    };
    use SessionStateName as S;
    let sessions = [
        in_state(1, S::Opening),
        in_state(2, S::Open),
        in_state(3, S::Stopping),
        in_state(4, S::Quiesced),
        in_state(5, S::Unavailable),
        in_state(6, S::Closed),
        in_state(7, S::Abandoned),
    ];
    let (down, up) = (Channel::new(), Channel::already_exchanged());
    let early = store.hand_over(&down, &rooms, &to(1, "early")).await;
    assert!(early.expect_err("no answer").contains("not known"));
    store
        .set_sessions(&sessions, cursor(1))
        .await
        .expect("stores");
    for (n, channel) in [&down, &up].into_iter().enumerate() {
        for session in 1..=5 {
            let given = to(session, &format!("k{n}-{session}"));
            let row = store.hand_over(channel, &rooms, &given).await;
            assert_eq!(row.expect("answers").expect("accepted").given, given);
        }
        for session in [6, 7] {
            let refused = store.hand_over(channel, &rooms, &to(session, "no")).await;
            let refused = refused.expect("answers").expect_err("refused");
            assert_eq!(refused, Refusal::SessionClosed);
            assert!(refused.is_final());
            assert_eq!(refused.code(), "session_closed");
        }
    }
    let unanswered = store.hand_over(&down, &rooms, &to(8, "no")).await;
    assert!(unanswered.expect_err("no answer").contains("not known"));
    let refused = store.hand_over(&up, &rooms, &to(8, "no")).await;
    let refused = refused.expect("answers").expect_err("refused");
    assert_eq!(refused, Refusal::UnknownSession);
    assert_eq!(refused.code(), "unknown_session");
    assert_eq!(store.inbox_row(&rooms, &id("no")).await, Ok(None));

    // A row that was accepted is still the answer once its session closed.
    let closed = [in_state(2, S::Closed)];
    store
        .set_sessions(&closed, cursor(2))
        .await
        .expect("stores");
    let again = store.hand_over(&up, &rooms, &to(2, "k0-2")).await;
    assert_eq!(
        again.expect("answers").expect("the same row").given,
        to(2, "k0-2")
    );
}

macro_rules! in_memory {
    ($($rule:ident)+) => {
        mod in_memory {
            $(#[tokio::test]
            async fn $rule() {
                super::$rule(crate::store::Store::memory()).await;
            })+
        }
    };
}

in_memory! {
    a_session_follows_its_events
    every_state_replaces_what_was_known
    a_change_is_applied_once
    a_hand_over_needs_a_session_that_can_take_it
}
