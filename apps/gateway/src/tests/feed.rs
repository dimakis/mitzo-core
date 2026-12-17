//! The service state feed: a named service reads the sessions configured
//! for it, without content, over the client wire; nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use mitzo_client_events::event::{InputContent, TurnStarted};
use mitzo_client_events::{After, Event, Filter, Name, Origin, TurnId};
use mitzo_client_transport::wire::{
    CommandRefusalCode, EndReason, ReadParams, ReadRefusalCode, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, SubscriptionMessage};

use super::*;
use crate::kernel::{Live, Status};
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

fn bare(socket: std::path::PathBuf) -> FeedConfig {
    FeedConfig {
        socket,
        services: BTreeMap::new(),
    }
}

fn stop(f: service_feed::Feed) {
    f.hub.shutdown();
    f.server.shutdown(Duration::from_millis(100));
}

#[test]
fn a_stale_socket_nobody_answers_is_replaced() {
    let rig = Rig::new();
    connected(&rig);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("feed.sock");
    // A socket file left behind with nobody listening on it.
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    let f = service_feed::start(
        &bare(socket.clone()),
        rig.app.kernel.clone(),
        Arc::new(|_| {}),
    )
    .expect("the stale socket is replaced");
    assert!(
        Client::connect(&socket).is_ok(),
        "the new feed serves there"
    );
    stop(f);
}

#[test]
fn a_socket_still_served_is_never_replaced() {
    let rig = Rig::new();
    let f = feed(&rig);
    let second = service_feed::start(
        &bare(f.socket.clone()),
        rig.app.kernel.clone(),
        Arc::new(|_| {}),
    );
    let Err(why) = second else {
        panic!("a second feed took over a live socket");
    };
    assert!(why.contains("another process"), "{why}");
    service(&f.socket, "maintenance", FEED_SECRET).expect("the first feed still serves");
}

#[test]
fn any_other_file_is_left_alone() {
    let rig = Rig::new();
    connected(&rig);
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain");
    std::fs::write(&plain, "keep me").unwrap();
    assert!(
        service_feed::start(
            &bare(plain.clone()),
            rig.app.kernel.clone(),
            Arc::new(|_| {})
        )
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(plain).unwrap(), "keep me");
}

fn subscribe(c: &Client, session: &str) -> mitzo_client_transport::ClientSubscription {
    c.subscribe(&SubscribeParams {
        after: After::Head,
        filter: Some(Filter {
            session: Some(EvSessionId::new(session).unwrap()),
            groups: None,
        }),
    })
    .unwrap()
}

/// The gateway's live channel, read past the pump's first subscription.
///
/// The pump sends `Resubscribed` each time it subscribes, and the bridge
/// answers it by ending every service subscription (`rules_changed`), as it
/// must: a service may have missed events. `Rig::new` starts the pump before
/// a test can take a receiver, so a receiver taken then may or may not see
/// that first `Resubscribed`, and a bridge given it may end a subscription
/// the test has just made. Here the pump is first seen subscribed at the
/// kernel's hub; then a step is made, and the receiver is read until that
/// step's batch. The pump sends its `Resubscribed` before any batch of the
/// same subscription, so none is left for the bridge.
async fn live_after_the_pump_subscribed(rig: &Rig) -> tokio::sync::broadcast::Receiver<Live> {
    use tokio::sync::broadcast::error::RecvError;
    let mut live = rig.app.kernel.live();
    let until = Instant::now() + WAIT;
    while rig.hub.subscriber_count() == 0 {
        assert!(Instant::now() < until, "the pump never subscribed");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // A session the feed does not serve, so the step is only a marker.
    rig.open_session("6");
    let marker = EvSessionId::new("6").unwrap();
    loop {
        let msg = tokio::time::timeout(WAIT, live.recv())
            .await
            .expect("the marker step was relayed");
        match msg {
            Ok(Live::Events(events))
                if events.iter().any(|e| e.session.as_ref() == Some(&marker)) =>
            {
                return live;
            }
            Ok(Live::Events(_) | Live::Resubscribed) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => panic!("the gateway's live channel closed"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_subscription_sees_live_state_without_content() {
    let rig = Rig::new();
    rig.open_session("7");
    let f = feed(&rig);
    let live = live_after_the_pump_subscribed(&rig).await;
    tokio::spawn(service_feed::bridge(f.feed.hub.clone(), live));
    let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
    let sub = subscribe(&c, "7");
    started(&rig, "7", "a live private prompt");
    let until = Instant::now() + WAIT;
    loop {
        assert!(Instant::now() < until, "the live event never arrived");
        let got = tokio::task::block_in_place(|| sub.recv_timeout(Duration::from_millis(100)));
        match got {
            Some(SubscriptionMessage::Batch(events)) => {
                if let Some(e) = events
                    .iter()
                    .find(|e| matches!(e.event, Event::TurnStarted(_)))
                {
                    let Event::TurnStarted(t) = &e.event else {
                        unreachable!()
                    };
                    assert_eq!(t.content, None, "content is never forwarded");
                    let text = serde_json::to_string(&events).unwrap();
                    assert!(!text.contains("private prompt"), "{text}");
                    break;
                }
            }
            None => {}
            Some(other) => panic!("{other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_possible_gap_ends_service_subscriptions_so_they_read_on() {
    let rig = Rig::new();
    rig.open_session("7");
    let f = feed(&rig);
    let (tx, rx) = tokio::sync::broadcast::channel(4);
    let bridge = tokio::spawn(service_feed::bridge(f.feed.hub.clone(), rx));
    let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
    let sub = subscribe(&c, "7");
    tx.send(Live::Resubscribed).unwrap();
    let until = Instant::now() + WAIT;
    loop {
        assert!(Instant::now() < until, "the subscription was not ended");
        let got = tokio::task::block_in_place(|| sub.recv_timeout(Duration::from_millis(100)));
        match got {
            Some(SubscriptionMessage::End(end)) => {
                assert_eq!(end.reason, EndReason::RulesChanged);
                break;
            }
            None | Some(SubscriptionMessage::Batch(_)) => {}
            Some(other) => panic!("{other:?}"),
        }
    }
    // When the gateway's live channel closes, the bridge ends.
    drop(tx);
    tokio::time::timeout(WAIT, bridge)
        .await
        .expect("the bridge ended")
        .unwrap();
}
