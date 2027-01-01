//! The channel to the services process (application spec, sections 3.4 and 9,
//! slice 18), from the gateway's side: against that process's own server and
//! store, or against a [`Wire`] that a test answers itself. The two are joined
//! by a pair of sockets. What a stop does with a confirmation is tested in
//! `src/tests/deliver.rs`.

use std::collections::BTreeSet;

use mitzo_client_events::{Cursor, Group, LoggedEvent, Name};
use mitzo_client_transport::ids::GeneralId;
use mitzo_client_transport::state::SessionStateName;
use mitzo_kernel::ports::HarnessEvent;
use mitzo_services::channel::wire as theirs;
use mitzo_services::channel::{Channel, Server as Process, Status};
use mitzo_services::inbox::{HandOver, State};
use mitzo_services::pull_requests::{self, Copies as _};
use mitzo_services::store::Store;
use tokio::io::BufReader;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use super::backends::{SECRET_ARGS, SECRET_PROMPT};
use super::*;
use crate::kernel::Connector;
use crate::needs_you::{self, IndexStore, NeedsYou};
use crate::push::NoPush;
use crate::services::changes::ServiceChanges;
use crate::services::copies::SessionCopies;
use crate::services::wire::{self, Answer, Change, CopyOf, SessionNow, ToGateway, ToServices};
use crate::services::{self, HoldLink, hold_link};
use crate::working_copies::{FileWorkingCopies, WorkingCopies};

const CHANNEL_SECRET: &str = "the-channels-secret";

const PACE: services::Timing = services::Timing {
    retry: Duration::from_millis(20),
    answer: WAIT,
};

/// Long enough for something that must not happen to have happened.
const A_WHILE: Duration = Duration::from_millis(150);

/// A process that serves, if it is running, with its open connections.
type Running = Arc<Mutex<Option<(Process, JoinSet<()>)>>>;

/// The services process: its store outlives it.
struct Services {
    store: Store,
    running: Running,
}

impl Services {
    fn new() -> Self {
        Services {
            store: Store::memory(),
            running: Arc::default(),
        }
    }

    fn start(&self) -> Channel {
        let channel = Channel::new();
        let diag = Arc::new(|d: mitzo_services::Diagnostic| {
            eprintln!("services: {}: {}: {}", d.stage, d.code, d.detail);
        });
        let store = self.store.clone();
        let process = Process::new(channel.clone(), CHANNEL_SECRET, store, diag);
        *self.running.lock().unwrap() = Some((process, JoinSet::new()));
        channel
    }

    fn stop(&self) {
        *self.running.lock().unwrap() = None;
    }

    fn connector(&self) -> Connector {
        let running = self.running.clone();
        Arc::new(move || {
            let mut running = running.lock().unwrap();
            let Some((process, open)) = running.as_mut() else {
                return Err(std::io::Error::other("services are not running"));
            };
            let (ours, theirs) = pair()?;
            let process = process.clone();
            open.spawn(async move { process.attach(theirs).await });
            Ok(ours)
        })
    }

    async fn session(&self, session: u64) -> Option<theirs::SessionNow> {
        self.store.session(SessionId(session)).await.unwrap()
    }

    /// Waits until `session` is known to be in `state`.
    async fn knows(&self, session: u64, state: SessionStateName) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while self.session(session).await.map(|s| s.state) != Some(state) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{session} {state:?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

fn pair() -> std::io::Result<(UnixStream, tokio::net::UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    theirs.set_nonblocking(true)?;
    Ok((ours, tokio::net::UnixStream::from_std(theirs)?))
}

async fn until(channel: &Channel, what: &str, is: impl Fn(&Status) -> bool) {
    let mut changes = channel.changes();
    let is = changes.wait_for(|s| is(s));
    let waited = tokio::time::timeout(WAIT, is).await;
    waited.unwrap_or_else(|_| panic!("never {what}")).unwrap();
}

async fn exchanged(channel: &Channel) {
    until(channel, "exchanged", |s| s.exchanged).await;
}

/// The gateway's end, until it is dropped.
struct Link {
    holds: HoldLink,
    changes: Arc<ServiceChanges>,
    diags: Arc<Mutex<Vec<Diagnostic>>>,
    _running: JoinSet<()>,
}

impl Link {
    /// With no hold passed on yet, as before the gateway's store is read.
    fn starts(app: &App, connect: Connector) -> Self {
        Self::with(app, connect, CHANNEL_SECRET, PACE)
    }

    /// With every hold passed on: none.
    fn ready(app: &App, connect: Connector) -> Self {
        let link = Self::starts(app, connect);
        link.holds(&[], true);
        link
    }

    /// With every hold passed on, and the sessions' working copies.
    fn with_copies(app: &App, connect: Connector, copies: Arc<SessionCopies>) -> Self {
        let link = Self::over(app, connect, CHANNEL_SECRET, PACE, Some(copies));
        link.holds(&[], true);
        link
    }

    fn with(app: &App, connect: Connector, credential: &str, timing: services::Timing) -> Self {
        Self::over(app, connect, credential, timing, None)
    }

    fn over(
        app: &App,
        connect: Connector,
        credential: &str,
        timing: services::Timing,
        copies: Option<Arc<SessionCopies>>,
    ) -> Self {
        let (holds, end) = hold_link(WAIT);
        let changes = Arc::new(ServiceChanges::memory());
        let diags: Arc<Mutex<Vec<Diagnostic>>> = Arc::default();
        let d = diags.clone();
        let services = services::Services {
            connect,
            credential: credential.into(),
            kernel: app.kernel.clone(),
            holds: end,
            changes: changes.clone(),
            copies,
            diag: Arc::new(move |x| {
                eprintln!("gateway: {}: {}: {}", x.stage, x.code, x.detail);
                d.lock().unwrap().push(x);
            }),
            timing,
        };
        let mut running = JoinSet::new();
        running.spawn(services.run());
        Link {
            holds,
            changes,
            diags,
            _running: running,
        }
    }

    fn holds(&self, sessions: &[u64], complete: bool) {
        self.holds.pass_on(sessions.iter().copied(), complete);
    }

    /// Waits until a failure is reported under `code`.
    async fn reported(&self, code: &str) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !self.diags.lock().unwrap().iter().any(|d| d.code == code) {
            assert!(tokio::time::Instant::now() < deadline, "{code}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// Which of sessions 1 and 2 are held, or `None` if nothing may be handed
/// over.
async fn held(channel: &Channel) -> Option<[bool; 2]> {
    let pass = channel.enter().await?;
    Some([1, 2].map(|s| pass.held(SessionId(s))))
}

/// Nothing leaves services until the gateway has passed on everything it
/// holds for them: also a stop made while they were down, also when either of
/// the two starts again, and not while a hold is only in the gateway's file.
#[tokio::test(flavor = "multi_thread")]
async fn the_exchange_comes_before_anything_is_handed_over() {
    let rig = Rig::new();
    let services = Services::new();
    let mut gateway = Link::starts(&rig.app, services.connector());
    // Services are down, and a stop does not wait for them.
    gateway.holds(&[1], false);
    assert!(!gateway.holds.confirms().await);
    gateway.reported("services_unreachable").await;
    // They come up. The hold is confirmed, but the gateway's store has not
    // been read: there may be more.
    let channel = services.start();
    until(&channel, "connected", |s| s.connected).await;
    while !gateway.holds.confirmed() {
        gateway.holds.changed().await;
    }
    tokio::time::sleep(A_WHILE).await;
    assert!(!channel.exchanged());
    assert_eq!(held(&channel).await, None);
    gateway.holds(&[1], true);
    exchanged(&channel).await;
    assert_eq!(held(&channel).await, Some([true, false]));
    // A hold made now is in force once it is confirmed.
    gateway.holds(&[1, 2], true);
    assert!(gateway.holds.confirms().await);
    assert_eq!(held(&channel).await, Some([true, true]));

    // Services start again. What changed meanwhile is there first.
    services.stop();
    until(&channel, "gone", |s| !s.connected).await;
    assert_eq!(held(&channel).await, None);
    gateway.holds(&[2], true);
    let channel = services.start();
    assert_eq!(held(&channel).await, None);
    exchanged(&channel).await;
    assert_eq!(held(&channel).await, Some([false, true]));

    // The gateway starts again: what services were told before is not enough.
    drop(gateway);
    until(&channel, "gone", |s| !s.connected).await;
    assert_eq!(held(&channel).await, None);
    let gateway = Link::starts(&rig.app, services.connector());
    until(&channel, "connected", |s| s.connected).await;
    tokio::time::sleep(A_WHILE).await;
    assert_eq!(held(&channel).await, None);
    gateway.holds(&[1], true);
    exchanged(&channel).await;
    assert_eq!(held(&channel).await, Some([true, false]));
}

/// With another credential the gateway is not the gateway: services tell it
/// nothing, and no stop waits for them.
#[tokio::test(flavor = "multi_thread")]
async fn a_gateway_with_another_credential_is_refused() {
    let rig = Rig::new();
    let services = Services::new();
    let channel = services.start();
    let connect = services.connector();
    let mut gateway = Link::with(&rig.app, connect, "another-secret", PACE);
    gateway.holds(&[1], true);
    gateway.reported("services_refused").await;
    assert!(!gateway.holds.confirms().await);
    assert!(!channel.exchanged());
    assert_eq!(held(&channel).await, None);
    assert_eq!(services.store.session_cursor().await, Ok(None));
    // Reported once, though it is tried again and again.
    tokio::time::sleep(A_WHILE).await;
    let diags = gateway.diags.lock().unwrap();
    assert_eq!(diags.len(), 1, "{diags:?}");
    assert!(!format!("{diags:?}").contains("another-secret"));
}

/// The log was rotated past where services are: they are sent every
/// session's current state, as of the new log, and follow it from there.
/// The same after a rotation while they are connected.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_rotation_services_are_sent_the_current_states() {
    let rig = Rig::new();
    rig.open_session("7");
    let services = Services::new();
    // They know nothing yet, so they are sent the states: the fake's, which
    // are sessions 1 and 2 whatever its log has.
    let at = |c| *rig.service.state_cursor.lock().unwrap() = Some(c);
    at(Cursor::At(rig.source.all()[1].position));
    let channel = services.start();
    let _gateway = Link::ready(&rig.app, services.connector());
    exchanged(&channel).await;
    assert_eq!(services.session(7).await, None);
    services.knows(1, SessionStateName::Open).await;
    // The log goes on, and they follow it.
    rig.open_session("8");
    services.knows(8, SessionStateName::Open).await;

    // While they are down the log goes on, and what they missed is rotated
    // away. At its end they would have missed nothing.
    services.stop();
    until(&channel, "gone", |s| !s.connected).await;
    rig.open_session("11");
    let rotated = rig.source.rotate(digest(9));
    at(Cursor::At(rotated.position));
    let channel = services.start();
    exchanged(&channel).await;
    assert_eq!(services.session(8).await, None, "not among the states");
    services.knows(1, SessionStateName::Open).await;
    services.knows(2, SessionStateName::Closed).await;
    let cursor = Cursor::At(rotated.position);
    assert_eq!(services.store.session_cursor().await, Ok(Some(cursor)));
    rig.open_session("9");
    services.knows(9, SessionStateName::Open).await;

    // Steps nobody was told of, a rotation, and the kernel's connections
    // drop, as when it starts again.
    rig.source
        .append(vec![(
            None,
            Event::KernelStarted(mitzo_client_events::event::KernelStarted { epoch: 1 }),
        )])
        .unwrap();
    let rotated = rig.source.rotate(digest(9));
    at(Cursor::At(rotated.position));
    rig.server.revoke_credential(CredentialKey(1));
    let deadline = tokio::time::Instant::now() + WAIT;
    while services.session(9).await.is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "still the old states"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(channel.exchanged(), "the channel stayed up");
    rig.open_session("10");
    services.knows(10, SessionStateName::Open).await;
}

/// Services' end of the channel, in a test's hands.
struct Wire {
    read: BufReader<OwnedReadHalf>,
    write: OwnedWriteHalf,
    /// The changes it was sent.
    changes: Vec<GeneralId>,
    /// The sets of working copies it was sent.
    copies: Vec<BTreeSet<CopyOf>>,
    /// The events it was sent.
    events: Vec<LoggedEvent>,
    /// Where it is.
    at: Option<Cursor>,
}

/// The gateway's connections, for a test to answer.
fn scripted() -> (Connector, mpsc::UnboundedReceiver<tokio::net::UnixStream>) {
    let (send, connections) = mpsc::unbounded_channel();
    let connect: Connector = Arc::new(move || {
        let (ours, theirs) = pair()?;
        send.send(theirs).map_err(std::io::Error::other)?;
        Ok(ours)
    });
    (connect, connections)
}

impl Wire {
    /// The next connection, its hello answered with `at`.
    async fn next(
        connections: &mut mpsc::UnboundedReceiver<tokio::net::UnixStream>,
        at: Option<Cursor>,
    ) -> Self {
        let next = tokio::time::timeout(WAIT, connections.recv()).await;
        let (read, write) = next.expect("in time").unwrap().into_split();
        let mut wire = Wire {
            read: BufReader::new(read),
            write,
            changes: Vec::new(),
            copies: Vec::new(),
            events: Vec::new(),
            at,
        };
        match wire.hears().await {
            ToServices::Hello {
                version,
                caller,
                credential,
            } => {
                assert_eq!((version, caller.as_str()), (wire::VERSION, wire::CALLER));
                assert_eq!(credential, CHANNEL_SECRET);
            }
            other => panic!("{other:?}"),
        }
        wire.says(ToGateway::Welcome { cursor: at }).await;
        wire
    }

    async fn hears(&mut self) -> ToServices {
        let line = wire::read(&mut self.read, wire::LINE_MAX);
        let line = tokio::time::timeout(WAIT, line).await.expect("in time");
        line.unwrap().expect("the gateway is there")
    }

    async fn says(&mut self, message: ToGateway) {
        wire::write(&mut self.write, &message).await.unwrap();
    }

    /// Takes and answers what is sent, until `enough`. A change is answered
    /// only if `answer` is given.
    async fn takes(&mut self, answer: Option<Answer>, enough: impl Fn(&Self, &str) -> bool) {
        loop {
            let message = self.hears().await;
            let kind = message.kind();
            match message {
                ToServices::Holds { n, .. } => self.says(ToGateway::HoldsApplied { n }).await,
                ToServices::Copies { n, copies } => {
                    self.copies.push(copies);
                    assert_eq!(n, self.copies.len() as u64, "each has the next number");
                    self.says(ToGateway::CopiesApplied { n }).await;
                }
                ToServices::Change { id, .. } => {
                    self.changes.push(id.clone());
                    if let Some(answer) = answer {
                        self.says(ToGateway::Answered { id, answer }).await;
                    }
                }
                ToServices::States { cursor, .. } => {
                    self.at = Some(cursor);
                    self.says(ToGateway::Applied { cursor }).await;
                }
                ToServices::Events {
                    after,
                    events,
                    next,
                } => {
                    assert_eq!(Some(after), self.at, "each follows the last");
                    self.events.extend(events);
                    self.at = Some(next);
                    self.says(ToGateway::Applied { cursor: next }).await;
                }
                ToServices::Exchanged {} => {}
                hello @ ToServices::Hello { .. } => panic!("{hello:?}"),
            }
            if enough(self, kind) {
                return;
            }
        }
    }

    fn kinds(&self) -> Vec<&'static str> {
        self.events.iter().map(|e| e.event.type_name()).collect()
    }
}

both!(operations_are_forwarded_without_their_content);
/// A room watches a run by its operations, from the first moment of each. It
/// is told that there is one and what became of it, and nothing of what the
/// agent or the owner wrote.
async fn operations_are_forwarded_without_their_content<R: TestRig>() {
    let rig = R::start(Setup::default());
    TestRig::open_session(&rig).await;
    let from = Cursor::At(rig.log()[0].position);
    let waiting = rig.approval_waiting().await;
    let (connect, mut connections) = scripted();
    let _gateway = Link::ready(rig.app(), connect);
    let mut services = Wire::next(&mut connections, Some(from)).await;
    // What the log had before the channel came up.
    services.takes(None, |_, kind| kind == "exchanged").await;
    let kinds = services.kinds();
    for kind in ["turn.started", "op.proposed", "op.awaiting_approval"] {
        assert!(kinds.contains(&kind), "{kind}: {kinds:?}");
    }
    // What it gets while the channel is up.
    rig.answer(&waiting).await;
    let log = rig.log();
    let forwarded = |e: &&LoggedEvent| {
        let groups = [Group::Session, Group::Turn, Group::Operation];
        Cursor::At(e.position) > from && groups.contains(&e.event.group())
    };
    let all: Vec<_> = log.iter().filter(forwarded).map(|e| e.position).collect();
    let to_the_last =
        |w: &Wire, _: &str| w.events.last().map(|e| e.position) == all.last().copied();
    services.takes(None, to_the_last).await;
    assert!(services.kinds().contains(&"op.dispatching"));
    let sent: Vec<_> = services.events.iter().map(|e| e.position).collect();
    assert_eq!(sent, all, "each once, in order");
    assert!(log.iter().any(|e| e.event.has_content()), "there is some");
    assert!(services.events.iter().all(|e| !e.event.has_content()));
    let sent = serde_json::to_string(&services.events).unwrap();
    assert!(!sent.contains(SECRET_PROMPT) && !sent.contains(SECRET_ARGS));
}

/// The owner's change is sent on every connection until it is answered, and
/// the answer is recorded; then no more. The exchange is not complete while
/// a change has no answer, or while the gateway cannot read which there are.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_sent_until_it_is_answered() {
    let rig = Rig::new();
    let (connect, mut connections) = scripted();
    let gateway = Link::ready(&rig.app, connect);
    let id: GeneralId = "change-1".parse().unwrap();
    let change = Change::CancelRow { row: "r1".into() };
    let make = || gateway.changes.make(&id, &change);
    assert_eq!(make().await, Ok(Ok(None)), "pending, and not failed");
    for _ in 0..2 {
        // Services take it and are gone before they answer.
        let mut services = Wire::next(&mut connections, None).await;
        services.takes(None, |w, _| !w.changes.is_empty()).await;
        assert_eq!(make().await, Ok(Ok(None)));
    }
    // It is answered, but the answer cannot be recorded.
    let mut services = Wire::next(&mut connections, None).await;
    let one = |w: &Wire, _: &str| !w.changes.is_empty();
    services.takes(None, one).await;
    gateway.changes.set_unavailable(true);
    let answer = Answer::Prevented;
    let id_again = id.clone();
    services
        .says(ToGateway::Answered {
            id: id_again,
            answer,
        })
        .await;
    gateway.reported("store_unavailable").await;
    tokio::time::sleep(A_WHILE).await;
    gateway.changes.set_unavailable(false);
    let done = |_: &Wire, kind: &str| kind == "exchanged";
    services.takes(Some(answer), done).await;
    assert_eq!(services.changes, [id.clone(), id.clone()]);
    assert_eq!(make().await, Ok(Ok(Some(answer))));
    // One made while the channel is up is sent at once. Those that have an
    // answer are not sent again.
    let second: GeneralId = "change-2".parse().unwrap();
    let made = gateway.changes.make(&second, &change).await;
    assert_eq!(made, Ok(Ok(None)));
    let two = |w: &Wire, _: &str| w.changes.contains(&second);
    services.takes(Some(Answer::Delivered), two).await;
    assert_eq!(services.changes.len(), 3);
    // Once the gateway has recorded the answer, and not before.
    let deadline = tokio::time::Instant::now() + WAIT;
    while gateway.changes.make(&second, &change).await != Ok(Ok(Some(Answer::Delivered))) {
        assert!(tokio::time::Instant::now() < deadline, "never recorded");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(services);
    let mut services = Wire::next(&mut connections, None).await;
    services.takes(None, done).await;
    assert!(services.changes.is_empty());
}

/// A change that services applied before their answer was lost is applied
/// once, and gets the answer it had.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_applied_once() {
    let rig = Rig::new();
    let services = Services::new();
    let channel = services.start();
    let gateway = Link::ready(&rig.app, services.connector());
    exchanged(&channel).await;
    let creator = Name::new("orchestrator").unwrap();
    let group: GeneralId = "g".parse().unwrap();
    let generation = services.store.inbox_group(&creator, &group).await.unwrap();
    let given = HandOver {
        key: "k".parse().unwrap(),
        group,
        generation,
        session: SessionId(1),
        text: "a wake".into(),
        operation: None,
        may_steer: false,
        not_before: None,
        limit: None,
    };
    let row = services.store.hand_over(&channel, &creator, &given).await;
    let row = row.unwrap().unwrap().id;
    services.stop();
    until(&channel, "gone", |s| !s.connected).await;
    let id: GeneralId = "change-1".parse().unwrap();
    let change = Change::CancelRow { row: row.clone() };
    let made = gateway.changes.make(&id, &change).await;
    assert_eq!(made, Ok(Ok(None)), "pending, and not failed");
    // They took it, and were gone before the gateway had their answer.
    let taken = theirs::Change::CancelRow { row };
    let applied = services.store.apply_change(&id, &taken).await;
    assert_eq!(applied, Ok(theirs::Answer::Prevented));
    let channel = services.start();
    exchanged(&channel).await;
    let made = gateway.changes.make(&id, &change).await;
    assert_eq!(made, Ok(Ok(Some(Answer::Prevented))));
    let row = services.store.inbox_row(&creator, &given.key).await;
    assert_eq!(row.unwrap().unwrap().state, State::Cancelled);
}

/// Services that take a message and do not answer it are left, and the
/// channel is made again.
#[tokio::test(flavor = "multi_thread")]
async fn services_that_do_not_answer_are_connected_to_again() {
    let rig = Rig::new();
    let (connect, mut connections) = scripted();
    let quick = services::Timing {
        answer: Duration::from_millis(100),
        ..PACE
    };
    let gateway = Link::with(&rig.app, connect, CHANNEL_SECRET, quick);
    gateway.holds(&[], true);
    let _silent = Wire::next(&mut connections, None).await;
    gateway.reported("services_silent").await;
    Wire::next(&mut connections, None).await;
}

/// What services make of the forwarded events is what the kernel says of
/// each session, at every step.
#[tokio::test(flavor = "multi_thread")]
async fn services_know_a_session_as_the_kernel_does() {
    let rig = RealRig::start(Setup::default());
    let services = Services::new();
    // From the log's first event on, so that no state is sent and every one
    // is made of events.
    let first = Cursor::At(rig.log()[0].position);
    services.store.set_sessions(&[], first).await.unwrap();
    let channel = services.start();
    let _gateway = Link::ready(rig.app(), services.connector());
    exchanged(&channel).await;
    let same = async |session: &str, step: &str| {
        let session: u64 = session.parse().unwrap();
        let kernel = SessionNow::from(rig.state(session).session);
        let kernel = serde_json::to_value(kernel).unwrap();
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let known = services.session(session).await;
            let known = serde_json::to_value(known).unwrap();
            if known == kernel {
                return kernel;
            }
            if tokio::time::Instant::now() > deadline {
                assert_eq!(known, kernel, "{step}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };

    let session = TestRig::open_session(&rig).await;
    assert_eq!(same(&session, "opened").await["state"], "open");
    let turn = rig.turn(&session, "one").await;
    let running = same(&session, "a turn").await;
    assert_eq!(running["turn"]["state"], "running");
    // The first turn ends and the next begins.
    let second = rig.turn(&session, "two").await;
    let next = same(&session, "the next turn").await;
    assert_ne!(turn.position, second.position);
    assert_ne!(running["turn"]["turn"], next["turn"]["turn"]);
    rig.set_mode(&session, Mode::Ask).await;
    same(&session, "a change of mode").await;
    let turn: mitzo_client_transport::ids::TurnId =
        serde_json::from_value(next["turn"]["turn"].clone()).unwrap();
    let s = SessionId(session.parse().unwrap());
    rig.admit(Command::CancelTurn { session: s, turn });
    let cancelling = same(&session, "a cancel").await;
    assert_eq!(cancelling["turn"]["state"], "cancelling");
    rig.harness(
        &session,
        HarnessEvent::TurnResult {
            input: mitzo_kernel::ids::TurnId(turn.0),
            is_error: false,
        },
    );
    let ended = same(&session, "the cancelled turn's end").await;
    assert_eq!(ended["turn"], Value::Null);

    // Another session, whose turn's operation waits, runs and is stopped.
    let waiting = rig.approval_waiting().await;
    same(&waiting.session, "an operation waits").await;
    rig.answer(&waiting).await;
    same(&waiting.session, "an operation runs").await;

    let expect = rig.state(s.0).session.session_revision;
    rig.admit(Command::Close { session: s, expect });
    let closing = same(&session, "a close").await;
    assert_ne!(closing["state"], "open");
}

/// Two configured repositories, of which `project` is on GitHub, and where
/// their copies go. No copy is made: only its path counts.
fn repositories(dir: &std::path::Path) -> WorkingCopies {
    let [root, project, local] = ["copies", "project", "local"].map(|d| dir.join(d));
    for d in [&root, &project, &local] {
        std::fs::create_dir(d).unwrap();
    }
    WorkingCopies::load(FileWorkingCopies {
        root,
        repositories: [("project".into(), project), ("local".into(), local)].into(),
        github: [("project".into(), "Example/Project".parse().unwrap())].into(),
        git: None,
        clone_timeout_s: None,
    })
    .unwrap()
}

/// The index of `app`'s kernel's log, kept up to date in `index` and `store`.
fn follow(app: &App, index: &Arc<NeedsYou>, store: &Arc<IndexStore>) -> JoinSet<()> {
    let mut running = JoinSet::new();
    running.spawn(needs_you::follow(
        index.clone(),
        app.kernel.clone(),
        store.clone(),
        Arc::new(NoPush),
        Arc::new(|d: Diagnostic| eprintln!("index: {}: {}", d.code, d.detail)),
    ));
    running
}

/// Waits until services know of the working copies. Returns the first answer.
async fn first_told(copies: &pull_requests::Gateway) -> Vec<u64> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match copies.open().await {
            Ok(open) => {
                let on = |c: &pull_requests::WorkingCopy| c.repository.to_string();
                assert!(open.iter().all(|c| on(c) == "example/project"));
                return open.iter().map(|c| c.session.0).collect();
            }
            Err(why) => assert!(tokio::time::Instant::now() < deadline, "{why}"),
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn told(copies: &pull_requests::Gateway, sessions: &[u64]) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while first_told(copies).await != sessions {
        assert!(tokio::time::Instant::now() < deadline, "never {sessions:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The session that the gateway's answer to an open names.
fn opened((status, body): (StatusCode, Value)) -> u64 {
    assert_eq!(status, StatusCode::OK, "{body}");
    let session = &body["result"]["receipt"]["admitted"]["session"];
    let session = session.as_str().unwrap_or_else(|| panic!("{body}"));
    session.parse().unwrap()
}

/// Services know which open sessions work in a copy of which repository, from
/// the open that a device makes and the log. They are told of all of them or of
/// none: also after either process starts again, and when the gateway's index is
/// lost (slice 25).
#[tokio::test(flavor = "multi_thread")]
async fn services_know_the_repository_of_every_session_with_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = RealRig::start(Setup::default());
    let repositories = repositories(dir.path());
    let root = dir.path().join("copies").canonicalize().unwrap();
    let copy = |of: &str| root.join(of).to_str().unwrap().to_owned();
    let app = rig.app_mut();
    let record = SessionCopies::memory(repositories.github().clone(), app.needs_you.clone());
    let record = Arc::new(record);
    app.working_copies = Some(repositories);
    app.session_copies = Some(record.clone());
    let index = Arc::new(IndexStore::memory());
    let following = follow(rig.app(), &rig.app().needs_you, &index);
    let cookie = rig.sign_in().await;
    let open = async |id: &str, root: &str| {
        let open = rig.open_in(id, root);
        rig.command(Some(&cookie), &open).await
    };

    let services = Services::new();
    let channel = services.start();
    let said = pull_requests::Gateway::new(channel.clone(), services.store.clone());
    assert!(said.open().await.is_err(), "the gateway has said nothing");
    let gateway = Link::with_copies(rig.app(), services.connector(), record.clone());
    assert_eq!(first_told(&said).await, [] as [u64; 0]);
    // Neither a session without a copy, nor one whose repository is not on
    // GitHub, is in it.
    opened(open("no-copy", "/workspace").await);
    opened(open("not-on-github", &copy("local/r1")).await);
    let first = opened(open("first", &copy("project/r1")).await);
    told(&said, &[first]).await;

    // What cannot be recorded is not sent to the kernel.
    record.set_unavailable(true);
    let before = rig.log().len();
    let (status, body) = open("second", &copy("project/r2")).await;
    assert_eq!(
        (status, gateway_code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    );
    assert_eq!(rig.log().len(), before);
    record.set_unavailable(false);

    // One that is opened while services are down is there when they are back.
    services.stop();
    until(&channel, "gone", |s| !s.connected).await;
    assert!(said.open().await.is_err());
    let second = opened(open("second", &copy("project/r2")).await);
    let channel = services.start();
    let said = pull_requests::Gateway::new(channel.clone(), services.store.clone());
    told(&said, &[first, second]).await;

    // The gateway stops right after an open, before its index has read of it.
    drop(following);
    let third = opened(open("third", &copy("project/r3")).await);
    drop(gateway);
    until(&channel, "gone", |s| !s.connected).await;
    assert!(said.open().await.is_err());
    // It starts again. What it says first has all that was known before.
    let view = Arc::new(NeedsYou::new());
    let record = Arc::new(record.restarted(view.clone()));
    let gateway = Link::with_copies(rig.app(), services.connector(), record.clone());
    assert_eq!(first_told(&said).await, [first, second]);
    let following = follow(rig.app(), &view, &index);
    told(&said, &[first, second, third]).await;

    // And again, with an index that knows nothing.
    drop((gateway, following));
    until(&channel, "gone", |s| !s.connected).await;
    let record = Arc::new(record.restarted(Arc::new(NeedsYou::new())));
    let _gateway = Link::with_copies(rig.app(), services.connector(), record);
    assert_eq!(first_told(&said).await, [first, second, third]);

    // A session that is closed works in nothing. Until its instance has
    // stopped it is not closed.
    let session = SessionId(second);
    let expect = rig.state(second).session.session_revision;
    rig.admit(Command::Close { session, expect });
    services.knows(second, SessionStateName::Stopping).await;
    assert_eq!(first_told(&said).await, [first, second, third]);
    rig.stopped(second);
    told(&said, &[first, third]).await;
}

/// While the gateway cannot read the working copies it says none, rather than
/// that there are none; and nothing that is delivered waits for them.
#[tokio::test(flavor = "multi_thread")]
async fn copies_that_cannot_be_read_are_not_said_and_hold_nothing_up() {
    let rig = Rig::new();
    let (connect, mut connections) = scripted();
    let github = [("project".to_owned(), "example/project".parse().unwrap())].into();
    let record = Arc::new(SessionCopies::memory(github, rig.app.needs_you.clone()));
    record.set_unavailable(true);
    let gateway = Link::with_copies(&rig.app, connect, record.clone());
    let mut services = Wire::next(&mut connections, None).await;
    services.takes(None, |_, kind| kind == "exchanged").await;
    gateway.reported("store_unavailable").await;
    assert_eq!(services.copies, [] as [BTreeSet<CopyOf>; 0]);
    record.set_unavailable(false);
    services.takes(None, |_, kind| kind == "copies").await;
    assert_eq!(services.copies, [BTreeSet::new()]);
    // Once while it repeats.
    let failures = gateway.diags.lock().unwrap().len();
    assert_eq!(failures, 1);
}

/// A gateway without working copies says that there are none.
#[tokio::test(flavor = "multi_thread")]
async fn without_working_copies_services_are_told_that_there_are_none() {
    let rig = Rig::new();
    let (connect, mut connections) = scripted();
    let _gateway = Link::ready(&rig.app, connect);
    let mut services = Wire::next(&mut connections, None).await;
    services.takes(None, |_, kind| kind == "copies").await;
    assert_eq!(services.copies, [BTreeSet::new()]);
}
