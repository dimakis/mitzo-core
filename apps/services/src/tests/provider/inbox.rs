//! The session inbox's rows, all the way to the real daemon: what sends them,
//! over the provider's connection and the service's. The gateway's channel is
//! the real one too, and the test speaks for the gateway: it passes on what the
//! kernel has logged.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;

use mitzo_client_transport::state::{SessionsListParams, SessionsListResult, method};
use mitzo_client_transport::wire::{AuthenticateResult, ServeEntry};
use tokio::task::AbortHandle;

use super::*;
use crate::channel::wire::{SessionNow, ToGateway, ToServices};
use crate::inbox::attempts::{Checks, Senders};
use crate::inbox::connections::{self, Connections, InboxService};
use crate::inbox::deliver::{Deliverer, Port};
use crate::inbox::{HandOver, InputKind, State};
use crate::tests::attempts::{id, name};
use crate::tests::channel::{Rig, Wire, stripped};

/// The grant that the owner gives with an open.
fn delivers() -> Vec<ServeEntry> {
    vec![ServeEntry {
        name: tools::provider_name(),
        deliver: true,
        restart: false,
    }]
}

/// Services with everything that sends the inbox's rows, and the kernel.
struct World {
    // Dropped first: the daemon goes last.
    deliverer: AbortHandle,
    gateway: Wire,
    rig: Rig,
    services: Services,
    /// The gateway's connection to the kernel, and how far it has read.
    owner: Client,
    at: Cursor,
    k: Kerneld,
}

impl World {
    /// Everything runs and is connected, and the gateway has passed on every
    /// session that `k` has.
    fn over(k: Kerneld, store: Store) -> Self {
        let services = k.services_sending(store.clone());
        services.registry.start_all();
        let owner = k.client();
        owner
            .authenticate(CallerName::Owner, k.owner.as_str())
            .expect("the owner");
        let all: SessionsListResult = owner
            .state(method::SESSIONS_LIST, &SessionsListParams::default())
            .expect("every session");
        let sessions = all.sessions.into_iter().map(SessionNow::from).collect();
        let rig = Rig::over(store.clone());
        let deliverer = Deliverer::new(
            store.clone(),
            rig.channel.clone(),
            services.registry.connections(),
            Checks::default(),
            Timing::test(),
            Arc::new(|_| {}),
        );
        let deliverer = services.runtime.spawn(deliverer.run()).abort_handle();
        let gateway = services.runtime.block_on(async {
            let group = store.inbox_group(&name("rooms"), &id("group")).await;
            assert_eq!(group, Ok(1));
            rig.exchanged_at(all.cursor, sessions, &[]).await
        });
        World {
            deliverer,
            gateway,
            rig,
            services,
            owner,
            at: all.cursor,
            k,
        }
    }

    fn hands_over(&self, key: &str, session: SessionId, operation: Option<OpId>) {
        let given = HandOver {
            key: id(key),
            group: id("group"),
            generation: 1,
            session: WireSession(session.0),
            text: format!("the text of {key}"),
            operation,
            may_steer: true,
            not_before: None,
            limit: None,
        };
        let rooms = name("rooms");
        let row = self.rig.store.hand_over(&self.rig.channel, &rooms, &given);
        let row = self.services.runtime.block_on(row);
        row.expect("the store answers").expect("accepted");
    }

    fn state(&self, key: &str) -> State {
        let (rooms, key) = (name("rooms"), id(key));
        let row = self.rig.store.inbox_row(&rooms, &key);
        let row = self.services.runtime.block_on(row);
        row.expect("the store answers").expect("a row").state
    }

    fn is_delivered(&self, key: &str, kind: InputKind) {
        wait_until(
            key,
            || matches!(self.state(key), State::Delivered(i) if i.kind == kind),
        );
    }

    /// The gateway passes on what the kernel has logged since.
    fn forwards(&mut self) {
        let params = ReadParams {
            after: After::from(self.at),
            filter: None,
            limit: None,
        };
        let page = self.owner.read(&params).expect("a page");
        assert_eq!(page.next, page.head, "one page holds the log");
        let mut events = stripped(&page.events);
        events.retain(|e| e.session.is_some());
        let after = std::mem::replace(&mut self.at, page.next);
        let message = ToServices::Events {
            after,
            events,
            next: page.next,
        };
        let applied = self.services.runtime.block_on(self.gateway.ask(&message));
        assert_eq!(applied, Some(ToGateway::Applied { cursor: page.next }));
    }

    /// The origins and IDs of the inputs to `session`, of this type of event.
    fn inputs(&self, kind: &str, id: &str, session: SessionId) -> Vec<(String, String)> {
        let params = ReadParams {
            after: After::Start,
            filter: None,
            limit: None,
        };
        let events = self.owner.read(&params).expect("a page").events;
        let text = |v: &Value| v.as_str().expect("text").to_owned();
        events
            .iter()
            .filter(|e| {
                e.session
                    .as_ref()
                    .is_some_and(|s| s.to_string() == session.to_string())
            })
            .map(|e| serde_json::to_value(e).expect("encodes"))
            .filter(|e| e["type"] == kind)
            .map(|e| (text(&e["data"]["origin"]), text(&e["data"][id])))
            .collect()
    }

    fn senders(&self) -> Senders {
        self.services
            .registry
            .connections()
            .senders()
            .borrow()
            .clone()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.deliverer.abort();
    }
}

/// An operation of `session`'s that the tool provider has served.
fn served(k: &Kerneld, services: &Services, session: SessionId) -> OpId {
    services.start();
    once_connected(k, session, "handover_read", json!({}));
    let mut completed = k.events().into_iter().filter(|e| e.0 == "op.completed");
    let op = completed.next_back().expect("one was served").1["op"].clone();
    serde_json::from_value(op).expect("an operation")
}

/// A row for an idle session starts a turn there, and the next goes into it as
/// a steer. The kernel says who each is from: the service, or the agent whose
/// tool call made the row.
#[test]
fn a_turn_and_a_steer_reach_the_kernel_from_either_origin() {
    for from_agent in [false, true] {
        let k = Kerneld::new();
        let agent = k.session("agent");
        let to = k.open("to", Mode::Auto, delivers());
        let mut world = World::over(k, Store::memory());
        let op = from_agent.then(|| served(&world.k, &world.services, agent));
        let origin = match op {
            Some(_) => format!("agent:{agent}"),
            None => "service:mitzo".to_owned(),
        };

        world.hands_over("turn", to, op);
        world.is_delivered("turn", InputKind::Turn);
        assert!(world.k.turn_runs(to));
        world.forwards();
        world.hands_over("steer", to, op);
        world.is_delivered("steer", InputKind::Steer);
        world.forwards();

        for (key, kind, field) in [
            ("turn", "turn.started", "turn"),
            ("steer", "turn.steer", "steer"),
        ] {
            let State::Delivered(input) = world.state(key) else {
                panic!("{key} was delivered");
            };
            let input = input.id.expect("its event was forwarded").to_string();
            let seen = world.inputs(kind, field, to);
            assert_eq!(seen, [(origin.clone(), input)], "{key}");
        }
    }
}

/// In a session where the owner granted nothing, the kernel refuses either
/// origin, and the row says so.
#[test]
fn a_session_without_the_grant_refuses_and_the_row_says_so() {
    let k = Kerneld::new();
    let agent = k.session("agent");
    let to = k.open("to", Mode::Auto, Vec::new());
    let world = World::over(k, Store::memory());
    let op = served(&world.k, &world.services, agent);
    for (key, operation) in [("service", None), ("agent", Some(op))] {
        world.hands_over(key, to, operation);
        let refused = State::Refused("forbidden".into());
        wait_until(key, || world.state(key) == refused);
    }
    assert!(!world.k.turn_runs(to));
}

/// While the service's connection is stopped its rows wait, and one from an
/// agent still goes. Once it is back they go too.
#[test]
fn a_row_waits_for_its_own_connection() {
    let k = Kerneld::new();
    let agent = k.session("agent");
    let (one, two) = (
        k.open("one", Mode::Auto, delivers()),
        k.open("two", Mode::Auto, delivers()),
    );
    let world = World::over(k, Store::memory());
    let op = served(&world.k, &world.services, agent);
    let inbox = connections::service_name();
    world.services.registry.stop(&inbox).expect("stops");
    assert!(world.senders().service.is_none());
    assert!(world.senders().provider.is_some());

    world.hands_over("service", one, None);
    world.hands_over("agent", two, Some(op));
    world.is_delivered("agent", InputKind::Turn);
    assert_eq!(world.state("service"), State::Pending);
    world.services.registry.start(&inbox).expect("starts");
    world.is_delivered("service", InputKind::Turn);
}

/// The store's rows are about another kernel data directory. The provider's
/// credential tells that, and nothing is sent in the service's name either.
#[test]
fn nothing_is_sent_to_a_replaced_data_directory() {
    let k = Kerneld::new();
    let to = k.open("to", Mode::Auto, delivers());
    let store = Store::memory();
    directly(store.claim("another directory's"));
    let world = World::over(k, store);
    world.services.failed_with("kernel_store_changed");
    wait_until("the service to connect", || {
        // The gateway's is the other.
        world.k.daemon.server().connection_count() == 2
    });
    world.hands_over("row", to, None);
    assert_eq!(world.senders(), Senders::default());
    assert_eq!(world.state("row"), State::Pending);
    assert!(!world.k.turn_runs(to));
}

/// Health says that the kernel refused the service, and not with what. Without
/// a credential there is no such service.
#[test]
fn the_services_connection_is_in_health() {
    let k = Kerneld::new();
    let inbox = connections::service_name();
    let services = k.services(Store::memory());
    assert!(services.registry.status(&inbox).is_err());

    let services = k.services_from(
        Store::memory(),
        config::Provider {
            inbox: Some("not-the-services".into()),
            ..k.provider(&k.credential)
        },
        None,
    );
    services.registry.start(&inbox).expect("starts");
    let error = || {
        let status = services.registry.status(&inbox).expect("status");
        status.last_error.unwrap_or_default()
    };
    wait_until("the refusal", || error().starts_with("caller_refused"));
    assert!(!error().contains("not-the-services"), "{}", error());
}

/// A turn for session 1, in `generation` of the kernel's store.
fn command(generation: u64) -> CommandParams {
    CommandParams {
        id: id("in.a.1"),
        owner: id(OWNER),
        generation,
        command: Command::SubmitTurn {
            session: WireSession(1),
            expect: 1,
            prompt: "x".into(),
            start: None,
            seed: None,
            operation: None,
            expect_policy: None,
        },
    }
}

/// A command for another generation of the kernel's store is not sent, and the
/// connection stays. One that gets no answer in time ends the connection, and
/// nothing goes over it again.
#[test]
fn a_connection_ends_with_a_command_that_has_no_answer() {
    let (heard, hears) = mpsc::channel();
    // A kernel that takes every caller and answers nothing else.
    let connect: crate::feed::Connect = Arc::new(move || {
        let (ours, theirs) = UnixStream::pair()?;
        let heard = heard.clone();
        std::thread::spawn(move || {
            let mut to = theirs.try_clone().expect("a second handle");
            for line in BufReader::new(theirs).lines().map_while(Result::ok) {
                let asked: Value = serde_json::from_str(&line).expect("JSON");
                if asked["method"] == "caller.authenticate" {
                    let caller = asked["params"]["caller"].clone();
                    let result = AuthenticateResult {
                        caller: serde_json::from_value(caller).expect("a caller"),
                        owner: id(OWNER),
                        generation: 3,
                    };
                    let answer = json!({"jsonrpc": "2.0", "id": asked["id"], "result": result});
                    writeln!(to, "{answer}").expect("sent");
                } else {
                    heard.send(asked["params"]["id"].clone()).expect("heard");
                }
            }
        });
        Ok(ours)
    });
    let connections = Arc::new(Connections::default());
    let service = InboxService {
        credential: "x".into(),
        timing: Timing {
            call_timeout: Duration::from_secs(1),
            ..Timing::test()
        },
        connect: Arc::clone(&connect),
        connections: Arc::clone(&connections),
    };
    // The provider has connected once, and is gone.
    let stop = Arc::new(AtomicBool::new(false));
    let provider = crate::provider::attach(
        &tools::provider_name(),
        "x",
        &connect,
        service.timing,
        &stop,
    );
    let (link, caller, _requests) = provider.expect("the provider");
    drop(connections.add(&Arc::new(link), caller));

    let status = Mutex::new(crate::feed::Status::stopped());
    std::thread::scope(|scope| {
        let session = scope.spawn(|| connections::run_session(&service, &stop, &status));
        wait_until("the service to connect", || {
            connections.senders().borrow().service.is_some()
        });
        connections.command(&command(2)).expect_err("not sent");
        assert!(connections.senders().borrow().service.is_some());
        connections.command(&command(3)).expect_err("no answer");
        assert_eq!(*connections.senders().borrow(), Senders::default());
        connections.command(&command(3)).expect_err("not sent");
        let ended = session.join().expect("no panic").expect_err("it ended");
        assert_eq!(ended.code(), "kernel_unavailable", "{ended}");
    });
    assert_eq!(hears.try_iter().count(), 1);
}
