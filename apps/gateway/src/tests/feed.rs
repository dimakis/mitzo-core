//! The service state feed: a named service reads the sessions configured
//! for it, without content, over the client wire; nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use mitzo_client_events::event::{InputContent, TurnStarted};
use mitzo_client_events::{After, Event, Filter, Name, Origin, TurnId};
use mitzo_client_transport::wire::{CommandRefusalCode, ReadParams, ReadRefusalCode};
use mitzo_client_transport::{Client, ClientError};

use super::*;
use crate::kernel::Status;
use crate::service_feed::{self, FeedConfig, FeedService};

const FEED_SECRET: &str = "feed-secret";

fn connected(rig: &Rig) {
    let until = Instant::now() + WAIT;
    while !matches!(*rig.app.kernel.status().borrow(), Status::Connected { .. }) {
        assert!(
            Instant::now() < until,
            "the gateway never reached the kernel"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn started(rig: &Rig, s: &str, prompt: &str) {
    let sid = EvSessionId::new(s).unwrap();
    rig.source
        .commit(
            &rig.hub,
            vec![(
                Some(sid),
                Event::TurnStarted(TurnStarted {
                    turn: TurnId::from_bits(7),
                    origin: Origin::Owner,
                    from_steer: None,
                    input_digest: digest(3),
                    content: Some(InputContent {
                        prompt: prompt.into(),
                        seed: None,
                    }),
                }),
            )],
        )
        .unwrap();
}

struct Feed {
    _dir: tempfile::TempDir,
    socket: std::path::PathBuf,
    feed: service_feed::Feed,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.feed.hub.shutdown();
        self.feed.server.shutdown(Duration::from_millis(100));
    }
}

fn feed(rig: &Rig) -> Feed {
    connected(rig);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("feed.sock");
    let config = FeedConfig {
        socket: socket.clone(),
        services: BTreeMap::from([(
            Name::new("maintenance").unwrap(),
            FeedService {
                credential: FEED_SECRET.into(),
                sessions: BTreeSet::from([EvSessionId::new("7").unwrap()]),
            },
        )]),
    };
    let feed = service_feed::start(&config, rig.app.kernel.clone(), Arc::new(|_| {})).unwrap();
    Feed {
        _dir: dir,
        socket,
        feed,
    }
}

fn service(socket: &std::path::Path, name: &str, secret: &str) -> Result<Client, ClientError> {
    let c = Client::connect(socket).map_err(ClientError::Io)?;
    c.authenticate(CallerName::Service(Name::new(name).unwrap()), secret)?;
    Ok(c)
}

fn read(c: &Client, session: Option<&str>) -> Result<Vec<LoggedEvent>, ClientError> {
    Ok(c.read(&ReadParams {
        after: After::Start,
        filter: session.map(|s| Filter {
            session: Some(EvSessionId::new(s).unwrap()),
            groups: None,
        }),
        limit: Some(100),
    })?
    .events)
}

use mitzo_client_events::LoggedEvent;

#[test]
fn a_service_reads_its_sessions_state_without_content() {
    let rig = Rig::new();
    rig.open_session("7");
    rig.open_session("8");
    started(&rig, "7", "private prompt seven");
    started(&rig, "8", "private prompt eight");
    let f = feed(&rig);
    let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();

    let events = read(&c, Some("7")).unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(
        events
            .iter()
            .all(|e| e.session.as_ref().map(EvSessionId::as_str) == Some("7"))
    );
    let Event::TurnStarted(t) = &events[2].event else {
        panic!("{:?}", events[2]);
    };
    assert_eq!(t.content, None, "content is never forwarded");
    assert_eq!(events[2].session_revision, Some(2));

    // Without a filter: still only its own session's events.
    let all = read(&c, None).unwrap();
    assert_eq!(all.len(), 3);
    let text = serde_json::to_string(&all).unwrap();
    assert!(!text.contains("private prompt"), "{text}");
}

#[test]
fn another_session_is_refused() {
    let rig = Rig::new();
    rig.open_session("7");
    rig.open_session("8");
    let f = feed(&rig);
    let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
    match read(&c, Some("8")) {
        Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_configured_services_with_their_credential_get_in() {
    let rig = Rig::new();
    let f = feed(&rig);
    assert!(matches!(
        service(&f.socket, "maintenance", "wrong"),
        Err(ClientError::Caller(_))
    ));
    assert!(matches!(
        service(&f.socket, "other", FEED_SECRET),
        Err(ClientError::Caller(_))
    ));
    let owner = Client::connect(&f.socket).unwrap();
    assert!(matches!(
        owner.authenticate(CallerName::Owner, OWNER_SECRET),
        Err(ClientError::Caller(_))
    ));
}

#[test]
fn the_feed_refuses_every_command_and_forwards_none() {
    let rig = Rig::new();
    let f = feed(&rig);
    let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
    match c.command(&close_cmd("c1", 1)) {
        Err(ClientError::Command(r)) => assert_eq!(r.code, CommandRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }
    assert!(rig.service.received().is_empty());
}

#[test]
fn a_stale_socket_is_replaced_and_any_other_file_is_left_alone() {
    let rig = Rig::new();
    let f = feed(&rig);
    let socket = f.socket.clone();
    let dir = socket.parent().unwrap().to_owned();
    // The same path again: a socket file left there is removed and bound anew.
    let config = |socket: std::path::PathBuf| FeedConfig {
        socket,
        services: BTreeMap::new(),
    };
    f.feed.server.shutdown(Duration::from_millis(100));
    let again = service_feed::start(
        &config(socket.clone()),
        rig.app.kernel.clone(),
        Arc::new(|_| {}),
    );
    assert!(again.is_ok(), "{:?}", again.as_ref().err());
    let plain = dir.join("plain");
    std::fs::write(&plain, "keep me").unwrap();
    let refused = service_feed::start(
        &config(plain.clone()),
        rig.app.kernel.clone(),
        Arc::new(|_| {}),
    );
    assert!(refused.is_err());
    assert_eq!(std::fs::read_to_string(plain).unwrap(), "keep me");
    if let Ok(a) = again {
        a.hub.shutdown();
        a.server.shutdown(Duration::from_millis(100));
    }
}
