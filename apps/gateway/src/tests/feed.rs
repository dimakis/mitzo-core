//! The service state feed: a named service reads the sessions configured
//! for it, without content, over the client wire; nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use mitzo_client_events::{After, Event, Filter, Group, LoggedEvent, Name};
use mitzo_client_transport::state::{SessionsListParams, SessionsListResult, method};
use mitzo_client_transport::wire::{
    CommandRefusalCode, EndReason, ReadParams, ReadRefusalCode, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, SubscriptionMessage};

use super::*;
use crate::kernel::{Live, Status};
use crate::service_feed::{self, FeedConfig, FeedService};

const FEED_SECRET: &str = "feed-secret";

fn connected<R: TestRig>(rig: &R) {
    let until = Instant::now() + WAIT;
    while !matches!(
        *rig.app().kernel.status().borrow(),
        Status::Connected { .. }
    ) {
        assert!(
            Instant::now() < until,
            "the gateway never reached the kernel"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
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

/// The feed, serving `session` to the service "maintenance".
fn feed<R: TestRig>(rig: &R, session: &str) -> Feed {
    connected(rig);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("feed.sock");
    let config = FeedConfig {
        socket: socket.clone(),
        services: BTreeMap::from([(
            Name::new("maintenance").unwrap(),
            FeedService {
                credential: FEED_SECRET.into(),
                sessions: BTreeSet::from([EvSessionId::new(session).unwrap()]),
            },
        )]),
    };
    let feed = service_feed::start(&config, rig.app().kernel.clone(), Arc::new(|_| {})).unwrap();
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

both!(a_service_reads_its_sessions_state_without_content);
async fn a_service_reads_its_sessions_state_without_content<R: TestRig>() {
    let rig = R::start(Setup::default());
    let seven = rig.open_session().await;
    let eight = rig.open_session().await;
    rig.turn(&seven, "private prompt seven").await;
    rig.turn(&eight, "private prompt eight").await;
    // What the service may read: the session's events but content.
    let log = rig.log();
    let expected: Vec<&LoggedEvent> = in_session(&log, &seven)
        .into_iter()
        .filter(|e| e.event.group() != Group::Content)
        .collect();
    let started = *expected.last().unwrap();
    assert!(
        matches!(started.event, Event::TurnStarted(_)),
        "{started:?}"
    );
    let f = feed(&rig, &seven);
    let (events, all) = tokio::task::block_in_place(|| {
        let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
        (read(&c, Some(&seven)).unwrap(), read(&c, None).unwrap())
    });

    assert_eq!(
        cursors(&events),
        cursors(expected.iter().copied()),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .all(|e| e.session.as_ref().map(EvSessionId::as_str) == Some(seven.as_str()))
    );
    let last = events.last().unwrap();
    let Event::TurnStarted(t) = &last.event else {
        panic!("{last:?}");
    };
    assert_eq!(t.content, None, "content is never forwarded");
    assert!(started.session_revision.is_some());
    assert_eq!(last.session_revision, started.session_revision);

    // Without a filter: still only its own session's events.
    assert_eq!(cursors(&all), cursors(expected.iter().copied()));
    let text = serde_json::to_string(&all).unwrap();
    assert!(!text.contains("private prompt"), "{text}");
}

both!(another_session_is_refused);
async fn another_session_is_refused<R: TestRig>() {
    let rig = R::start(Setup::default());
    let seven = rig.open_session().await;
    let eight = rig.open_session().await;
    let f = feed(&rig, &seven);
    let got = tokio::task::block_in_place(|| {
        let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
        read(&c, Some(&eight))
    });
    match got {
        Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::Forbidden),
        other => panic!("{other:?}"),
    }
}

both!(only_configured_services_with_their_credential_get_in);
async fn only_configured_services_with_their_credential_get_in<R: TestRig>() {
    let rig = R::start(Setup::default());
    let f = feed(&rig, "1");
    tokio::task::block_in_place(|| {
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
    });
}

both!(a_service_reads_the_current_state_of_its_sessions_alone);
/// What a service goes on from after the log was rotated past its cursor:
/// its own sessions as the kernel has them now, and the cursor that is as of.
async fn a_service_reads_the_current_state_of_its_sessions_alone<R: TestRig>() {
    let rig = R::start(Setup::default());
    let one = rig.open_session().await;
    rig.open_session().await;
    let f = feed(&rig, &one);
    tokio::task::block_in_place(|| {
        let c = service(&f.socket, "maintenance", FEED_SECRET).unwrap();
        let all = SessionsListParams::default();
        let now: SessionsListResult = c.state(method::SESSIONS_LIST, &all).unwrap();
        let named: Vec<String> = now.sessions.iter().map(|s| s.session.to_string()).collect();
        assert_eq!(named, std::slice::from_ref(&one));
        assert!(now.sessions.iter().all(|s| s.pending.seed.is_none()));
        assert!(now.sessions.iter().all(|s| s.overrides.is_none()));
        // It can go on from there.
        c.read(&ReadParams {
            after: After::from(now.cursor),
            filter: None,
            limit: None,
        })
        .unwrap();
        // No other current-state read, of its own session either.
        let params = serde_json::json!({ "session": one });
        for (read, params) in [
            (method::SESSION_STATE, params),
            (method::INSTALLATION_STATE, serde_json::json!({})),
            (method::ACCOUNTS_LIST, serde_json::json!({})),
        ] {
            match c.state::<Value>(read, &params) {
                Err(ClientError::Read(r)) => assert_eq!(r.code, ReadRefusalCode::Forbidden),
                other => panic!("{read}: {other:?}"),
            }
        }
    });
}

#[test]
fn the_feed_refuses_every_command_and_forwards_none() {
    let rig = Rig::new();
    let f = feed(&rig, "7");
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

both!(a_stale_socket_nobody_answers_is_replaced);
async fn a_stale_socket_nobody_answers_is_replaced<R: TestRig>() {
    let rig = R::start(Setup::default());
    connected(&rig);
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("feed.sock");
    // A socket file left behind with nobody listening on it.
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
    let f = service_feed::start(
        &bare(socket.clone()),
        rig.app().kernel.clone(),
        Arc::new(|_| {}),
    )
    .expect("the stale socket is replaced");
    assert!(
        Client::connect(&socket).is_ok(),
        "the new feed serves there"
    );
    stop(f);
}

both!(a_socket_still_served_is_never_replaced);
async fn a_socket_still_served_is_never_replaced<R: TestRig>() {
    let rig = R::start(Setup::default());
    let f = feed(&rig, "1");
    let second = service_feed::start(
        &bare(f.socket.clone()),
        rig.app().kernel.clone(),
        Arc::new(|_| {}),
    );
    let Err(why) = second else {
        panic!("a second feed took over a live socket");
    };
    assert!(why.contains("another process"), "{why}");
    tokio::task::block_in_place(|| service(&f.socket, "maintenance", FEED_SECRET))
        .expect("the first feed still serves");
}

both!(any_other_file_is_left_alone);
async fn any_other_file_is_left_alone<R: TestRig>() {
    let rig = R::start(Setup::default());
    connected(&rig);
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("plain");
    std::fs::write(&plain, "keep me").unwrap();
    assert!(
        service_feed::start(
            &bare(plain.clone()),
            rig.app().kernel.clone(),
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
/// must: a service may have missed events. A rig starts the pump before a
/// test can take a receiver, so a receiver taken then may or may not see
/// that first `Resubscribed`, and a bridge given it may end a subscription
/// the test has just made. Here the pump is first seen subscribed at the
/// kernel's hub; then a step is made, and the receiver is read until that
/// step's batch. The pump sends its `Resubscribed` before any batch of the
/// same subscription, so none is left for the bridge.
async fn live_after_the_pump_subscribed<R: TestRig>(
    rig: &R,
) -> tokio::sync::broadcast::Receiver<Live> {
    use tokio::sync::broadcast::error::RecvError;
    let mut live = rig.app().kernel.live();
    let until = Instant::now() + WAIT;
    while !rig.pump_subscribed() {
        assert!(Instant::now() < until, "the pump never subscribed");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // A session the feed does not serve, so the step is only a marker.
    let marker = EvSessionId::new(rig.open_session().await).unwrap();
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

both!(a_service_subscription_sees_live_state_without_content);
async fn a_service_subscription_sees_live_state_without_content<R: TestRig>() {
    let rig = R::start(Setup::default());
    let seven = rig.open_session().await;
    let f = feed(&rig, &seven);
    let live = live_after_the_pump_subscribed(&rig).await;
    tokio::spawn(service_feed::bridge(f.feed.hub.clone(), live));
    let c = tokio::task::block_in_place(|| service(&f.socket, "maintenance", FEED_SECRET)).unwrap();
    let sub = tokio::task::block_in_place(|| subscribe(&c, &seven));
    rig.turn(&seven, "a live private prompt").await;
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

both!(a_possible_gap_ends_service_subscriptions_so_they_read_on);
async fn a_possible_gap_ends_service_subscriptions_so_they_read_on<R: TestRig>() {
    let rig = R::start(Setup::default());
    let seven = rig.open_session().await;
    let f = feed(&rig, &seven);
    let (tx, rx) = tokio::sync::broadcast::channel(4);
    let bridge = tokio::spawn(service_feed::bridge(f.feed.hub.clone(), rx));
    let c = tokio::task::block_in_place(|| service(&f.socket, "maintenance", FEED_SECRET)).unwrap();
    let sub = tokio::task::block_in_place(|| subscribe(&c, &seven));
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
