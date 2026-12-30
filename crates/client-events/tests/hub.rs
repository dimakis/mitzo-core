//! event.read and event.subscribe against the fake source.

mod common;

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use common::*;
use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::*;

const T: Option<Duration> = Some(Duration::from_secs(5));
const NOW: Option<Duration> = Some(Duration::ZERO);

fn setup(rules: ReadRules, config: HubConfig) -> (Arc<FakeSource>, Hub) {
    let src = Arc::new(FakeSource::new(1, 1_796_950_000_000));
    let hub = Hub::new(src.clone(), rules, config);
    (src, hub)
}

/// A log with two sessions: session 1 opened by the owner, session 2 opened by
/// provider "pipeline" for an approved operation. Each has a turn with
/// content and a tool call.
fn seed(src: &FakeSource, hub: &Hub) {
    src.commit(hub, vec![i(kernel_started(1))]).unwrap();
    for (session, opener) in [
        ("1", Principal::Owner),
        ("2", Principal::Provider(name("pipeline"))),
    ] {
        src.commit(hub, vec![s(session, opening(opener))]).unwrap();
        src.commit(
            hub,
            vec![s(session, open()), s(session, started("t-1", "do it"))],
        )
        .unwrap();
        src.commit(hub, vec![s(session, output("t-1", "ok"))])
            .unwrap();
        src.commit(hub, vec![s(session, proposed("g1.1", "t-1", "ls"))])
            .unwrap();
        src.commit(hub, vec![s(session, ended("t-1"))]).unwrap();
    }
}

fn read_all(hub: &Hub, reader: &Reader, filter: Filter) -> Vec<LoggedEvent> {
    let mut out = Vec::new();
    let mut after = After::Start;
    loop {
        let page = hub
            .read(
                reader,
                &ReadRequest {
                    after,
                    filter: filter.clone(),
                    limit: Some(3),
                },
            )
            .unwrap();
        out.extend(page.events);
        if page.next == page.head {
            return out;
        }
        after = After::from(page.next);
    }
}

fn types(events: &[LoggedEvent]) -> Vec<&'static str> {
    events.iter().map(|e| e.event.type_name()).collect()
}

fn service() -> Reader {
    Reader::Service(name("pipeline"))
}

#[test]
fn owner_reads_everything_in_order_with_content() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let events = read_all(&hub, &Reader::Owner, Filter::all());
    assert_eq!(events, src.all());
    assert!(events.windows(2).all(|w| w[0].position < w[1].position));
    assert!(events.iter().any(|e| e.event.has_content()));
}

#[test]
fn a_page_says_where_to_read_next() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let page = hub
        .read(
            &Reader::Owner,
            &ReadRequest {
                after: After::Start,
                filter: Filter::all(),
                limit: Some(2),
            },
        )
        .unwrap();
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.next, Cursor::At(page.events[1].position));
    assert_eq!(page.head, Cursor::At(src.all().last().unwrap().position));
    let rest = hub
        .read(
            &Reader::Owner,
            &ReadRequest {
                after: After::from(page.next),
                filter: Filter::all(),
                limit: None,
            },
        )
        .unwrap();
    assert_eq!(rest.events.len(), src.all().len() - 2);
    assert_eq!(rest.next, rest.head);
    let at_head = hub
        .read(
            &Reader::Owner,
            &ReadRequest {
                after: After::Head,
                filter: Filter::all(),
                limit: None,
            },
        )
        .unwrap();
    assert!(at_head.events.is_empty());
    assert_eq!(at_head.next, at_head.head);
}

#[test]
fn a_service_reads_the_sessions_it_opened_without_content() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let events = read_all(&hub, &service(), Filter::all());
    assert!(
        events.iter().all(|e| e.session == Some(sid("2"))),
        "{:?}",
        types(&events)
    );
    assert_eq!(
        types(&events),
        [
            "session.opening",
            "session.open",
            "turn.started",
            "op.proposed",
            "turn.ended"
        ],
        "no turn.content, no installation event, nothing of session 1"
    );
    assert!(events.iter().all(|e| !e.event.has_content()));
    let json = serde_json::to_string(&events).unwrap();
    assert!(
        !json.contains("do it") && !json.contains("\"ls\""),
        "content leaked: {json}"
    );
}

#[test]
fn a_service_reads_configured_sessions_and_installation_events_only_when_granted() {
    let mut rules = ReadRules::default();
    rules.services.insert(
        name("pipeline"),
        ServiceGrant {
            sessions: [sid("1")].into_iter().collect(),
            installation_events: true,
        },
    );
    let (src, hub) = setup(rules.clone(), HubConfig::default());
    seed(&src, &hub);
    let events = read_all(&hub, &service(), Filter::all());
    assert_eq!(events[0].event.type_name(), "kernel.started");
    assert!(events.iter().any(|e| e.session == Some(sid("1"))));
    assert!(events.iter().any(|e| e.session == Some(sid("2"))));

    rules.opened_by_self = false;
    rules
        .services
        .get_mut(&name("pipeline"))
        .unwrap()
        .installation_events = false;
    hub.set_rules(rules);
    let events = read_all(&hub, &service(), Filter::all());
    assert!(events.iter().all(|e| e.session == Some(sid("1"))));
}

#[test]
fn a_provider_reads_nothing() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let p = Reader::Provider(name("pipeline"));
    let req = ReadRequest {
        after: After::Start,
        filter: Filter::all(),
        limit: None,
    };
    assert_eq!(hub.read(&p, &req).unwrap_err(), ReadRefusal::Forbidden);
    let sub = SubscribeRequest {
        after: After::Start,
        filter: Filter::all(),
    };
    assert_eq!(hub.subscribe(&p, &sub).unwrap_err(), ReadRefusal::Forbidden);
}

#[test]
fn naming_a_session_is_checked() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let req = |s: &str| ReadRequest {
        after: After::Start,
        filter: Filter {
            session: Some(sid(s)),
            groups: None,
        },
        limit: None,
    };
    assert_eq!(
        hub.read(&Reader::Owner, &req("9")).unwrap_err(),
        ReadRefusal::UnknownSession
    );
    // A service cannot tell a session it does not serve from one that does not exist.
    assert_eq!(
        hub.read(&service(), &req("1")).unwrap_err(),
        ReadRefusal::Forbidden
    );
    assert_eq!(
        hub.read(&service(), &req("9")).unwrap_err(),
        ReadRefusal::Forbidden
    );
    let own = hub.read(&Reader::Owner, &req("1")).unwrap();
    assert!(own.events.iter().all(|e| e.session == Some(sid("1"))));
    assert!(!own.events.is_empty());
}

#[test]
fn groups_filter() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let no_content = Filter {
        session: None,
        groups: Some(
            Group::ALL
                .iter()
                .copied()
                .filter(|g| *g != Group::Content)
                .collect(),
        ),
    };
    let events = read_all(&hub, &Reader::Owner, no_content);
    assert!(events.iter().all(|e| e.event.group() != Group::Content));
    assert_eq!(events.len(), src.all().len() - 2);
    let ops = Filter {
        session: None,
        groups: Some([Group::Operation].into_iter().collect()),
    };
    assert_eq!(
        types(&read_all(&hub, &Reader::Owner, ops)),
        ["op.proposed", "op.proposed"]
    );
}

#[test]
fn a_cursor_after_the_head_is_refused() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let head = src.head();
    let Cursor::At(last) = head else {
        panic!("seeded log is empty")
    };
    let ahead = Position::new(last.seq + 1, 0);
    let req = ReadRequest {
        after: After::Cursor(ahead),
        filter: Filter::all(),
        limit: None,
    };
    assert_eq!(
        hub.read(&Reader::Owner, &req).unwrap_err(),
        ReadRefusal::CursorAhead { head }
    );
    assert_eq!(
        hub.read(
            &Reader::Owner,
            &ReadRequest {
                limit: Some(0),
                ..req
            }
        )
        .unwrap_err()
        .code(),
        "invalid"
    );
}

/// After a rotation the hub serves the current generation only (kernel note
/// revision 21, sections 3.10 and 3.12; decision E3).
#[test]
fn after_a_rotation_only_the_current_generation_is_served() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let old = src.all();
    let Cursor::At(old_last) = src.head() else {
        panic!("seeded log is empty")
    };
    // The kernel rotates while stopped, then starts again.
    drop(hub);
    let rotated = src.rotate(digest(7));
    assert_eq!(rotated.event.type_name(), "store.rotated");
    assert!(rotated.position > old_last, "sequence numbers continue");
    assert_eq!(src.first_cursor(), Some(old_last));
    let hub = Hub::new(src.clone(), ReadRules::default(), HubConfig::default());
    let read = |after: After| {
        hub.read(
            &Reader::Owner,
            &ReadRequest {
                after,
                filter: Filter::all(),
                limit: None,
            },
        )
    };

    // start begins at store.rotated.
    let page = read(After::Start).unwrap();
    assert_eq!(page.events, vec![rotated.clone()]);
    assert_eq!(page.head, Cursor::At(rotated.position));
    // A client caught up when the rotation happened misses nothing.
    assert_eq!(
        read(After::Cursor(old_last)).unwrap().events,
        vec![rotated.clone()]
    );
    // Anything earlier is refused, with the cursor to resume after.
    let refused = ReadRefusal::HistoryRotated {
        first_cursor: old_last,
    };
    for e in &old[..old.len() - 1] {
        assert_eq!(read(After::Cursor(e.position)).unwrap_err(), refused);
    }
    assert_eq!(refused.code(), "history_rotated");
    // After store.rotated, and from the head, reads go on as before.
    assert!(
        read(After::Cursor(rotated.position))
            .unwrap()
            .events
            .is_empty()
    );
    assert!(read(After::Head).unwrap().events.is_empty());

    // A subscription is resolved the same way, including the resume of a
    // subscriber dropped before the rotation.
    let subscribe = |after: After| {
        hub.subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after,
                filter: Filter::all(),
            },
        )
    };
    assert_eq!(
        subscribe(After::Cursor(old[0].position)).err(),
        Some(refused)
    );
    let mut sub = subscribe(After::Cursor(old_last)).unwrap();
    assert_eq!(
        sub.next(T).unwrap(),
        Some(Delivery::Events(vec![rotated.clone()]))
    );
    let live = src.commit(&hub, vec![i(kernel_started(2))]).unwrap();
    assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(live)));
}

#[test]
fn a_log_never_rotated_serves_from_start() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    assert_eq!(src.first_cursor(), None);
    assert_eq!(read_all(&hub, &Reader::Owner, Filter::all()), src.all());
}

/// A source that knows only where `store.rotated` is, `(S, 0)`, and not the
/// index of the old generation's last event, reports `(S - 1, u32::MAX)`.
struct StepBoundary(Arc<FakeSource>);

impl EventSource for StepBoundary {
    fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
        self.0.read_after(after, limit)
    }
    fn head(&self) -> Cursor {
        self.0.head()
    }
    fn session_opened_by(&self, session: &SessionId) -> Option<Principal> {
        self.0.session_opened_by(session)
    }
    fn first_cursor(&self) -> Option<Position> {
        self.0.first_cursor()?;
        let rotated = self.0.all()[0].position;
        Some(Position::new(rotated.seq - 1, u32::MAX))
    }
}

/// The fallback for a source that cannot name the old generation's last
/// event: nothing is ever skipped, at the price of refusing a client that
/// had read everything.
#[test]
fn a_step_boundary_first_cursor_loses_nothing() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    // The old generation's last step holds two events.
    let last_step = src
        .commit(&hub, vec![i(kernel_started(1)), i(kernel_started(1))])
        .unwrap();
    drop(hub);
    let rotated = src.rotate(digest(7));
    let hub = Hub::new(
        Arc::new(StepBoundary(src.clone())),
        ReadRules::default(),
        HubConfig::default(),
    );
    let first_cursor = Position::new(rotated.position.seq - 1, u32::MAX);
    let read = |after: After| {
        hub.read(
            &Reader::Owner,
            &ReadRequest {
                after,
                filter: Filter::all(),
                limit: None,
            },
        )
    };
    // Part-way through the last step: refused, never served short.
    // Having read all of it: also refused, which costs a state read only.
    for e in &last_step {
        assert_eq!(
            read(After::Cursor(e.position)).unwrap_err(),
            ReadRefusal::HistoryRotated { first_cursor }
        );
    }
    // Resuming after first_cursor gives store.rotated, and start begins there.
    assert_eq!(
        read(After::Cursor(first_cursor)).unwrap().events,
        vec![rotated.clone()]
    );
    assert_eq!(read(After::Start).unwrap().events, vec![rotated]);
}

#[test]
fn a_failing_source_is_reported_not_hidden() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    src.fail_reads(Some(SourceError {
        stage: "log_read",
        detail: "device error".into(),
    }));
    let req = ReadRequest {
        after: After::Start,
        filter: Filter::all(),
        limit: None,
    };
    let err = hub.read(&Reader::Owner, &req).unwrap_err();
    assert_eq!(err.code(), "read_failed");
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    assert_eq!(sub.next(NOW).unwrap_err().code(), "read_failed");
    src.fail_reads(None);
    assert!(
        matches!(sub.next(T).unwrap(), Some(Delivery::Events(_))),
        "the subscription recovers"
    );
}

#[test]
fn a_scan_limit_bounds_one_read_and_still_advances() {
    let config = HubConfig {
        max_scan: 3,
        ..HubConfig::default()
    };
    let (src, hub) = setup(ReadRules::default(), config);
    seed(&src, &hub);
    // The service sees nothing of session 1, which comes first: each read
    // examines at most 3 events and moves `next` past them.
    let mut after = After::Start;
    let mut reads = 0;
    let mut seen = Vec::new();
    loop {
        let page = hub
            .read(
                &service(),
                &ReadRequest {
                    after,
                    filter: Filter::all(),
                    limit: None,
                },
            )
            .unwrap();
        reads += 1;
        seen.extend(page.events);
        if page.next == page.head {
            break;
        }
        after = After::from(page.next);
    }
    assert!(reads > 1);
    assert_eq!(seen.len(), 5);
}

#[test]
fn subscribe_catches_up_then_follows() {
    let (src, hub) = setup(
        ReadRules::default(),
        HubConfig {
            max_page: 4,
            ..HubConfig::default()
        },
    );
    seed(&src, &hub);
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    assert!(sub.catching_up());
    let mut got = Vec::new();
    while let Some(Delivery::Events(es)) = sub.next(NOW).unwrap() {
        assert!(es.len() <= 4);
        got.extend(es);
    }
    assert_eq!(got, src.all());
    assert!(!sub.catching_up());
    let live = src
        .commit(&hub, vec![s("1", started("t-2", "again"))])
        .unwrap();
    assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(live)));
    assert_eq!(sub.next(NOW).unwrap(), None);
}

#[test]
fn subscribe_from_head_sees_only_new_events() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Head,
                filter: Filter::all(),
            },
        )
        .unwrap();
    assert_eq!(sub.next(NOW).unwrap(), None);
    let live = src.commit(&hub, vec![s("1", ended("t-9"))]).unwrap();
    assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(live)));
}

#[test]
fn a_step_durable_before_subscribe_but_published_after_is_delivered_once() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    // The core has made the step durable and moved the head, and has not
    // yet called publish (rule 2 of the seam).
    let step = src.append(vec![s("1", ended("t-x"))]).unwrap();
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    hub.publish(&step);
    let mut got = Vec::new();
    while let Some(Delivery::Events(es)) = sub.next(NOW).unwrap() {
        got.extend(es);
    }
    assert_eq!(got, src.all(), "each event exactly once");
}

#[test]
fn a_subscriber_that_falls_behind_is_dropped_and_loses_nothing() {
    let (src, hub) = setup(
        ReadRules::default(),
        HubConfig {
            subscriber_buffer: 4,
            ..HubConfig::default()
        },
    );
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    for n in 0..10 {
        src.commit(&hub, vec![s("1", ended(&format!("t-{n}")))])
            .unwrap();
    }
    let mut got = Vec::new();
    let resume_after = loop {
        match sub.next(T).unwrap().unwrap() {
            Delivery::Events(es) => got.extend(es),
            Delivery::Dropped { resume_after } => break resume_after,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(got.len(), 4, "the buffer's contents are still delivered");
    assert_eq!(resume_after, Cursor::At(got[3].position));
    assert!(sub.is_finished());
    assert_eq!(
        sub.next(NOW).unwrap(),
        Some(Delivery::Dropped { resume_after }),
        "the end repeats"
    );
    // It reads from its cursor and has everything.
    let rest = hub
        .read(
            &Reader::Owner,
            &ReadRequest {
                after: After::from(resume_after),
                filter: Filter::all(),
                limit: None,
            },
        )
        .unwrap();
    got.extend(rest.events);
    assert_eq!(got, src.all());
}

/// An event's size is that of the JSON a client is sent.
#[test]
fn an_events_size_is_what_a_client_receives() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let quoted = proposed("g1.9", "t-1", "echo \"caf\u{e9}\"\n");
    src.commit(&hub, vec![s("1", quoted)]).unwrap();
    for e in src.all() {
        assert_eq!(e.encoded_len(), serde_json::to_string(&e).unwrap().len());
    }
}

/// Section 3.12 (revision 24): a page ends at its bytes too, never in the
/// middle of an event, and reading on gives everything once.
#[test]
fn a_page_is_bounded_in_bytes_and_reading_on_loses_nothing() {
    let call = |n: usize| proposed(&format!("g1.{n}"), "t-1", &"w".repeat(1_000));
    let (src, _) = setup(ReadRules::default(), HubConfig::default());
    let quiet = Hub::new(src.clone(), ReadRules::default(), HubConfig::default());
    for n in 0..7 {
        src.commit(&quiet, vec![s("1", call(n))]).unwrap();
    }
    let one = src.all()[0].encoded_len();
    // Exactly two fit; one byte less, and one does.
    for (max_page_bytes, per_page) in [(2 * one, 2), (2 * one - 1, 1), (one - 1, 1)] {
        let config = HubConfig {
            max_page_bytes,
            ..HubConfig::default()
        };
        let hub = Hub::new(src.clone(), ReadRules::default(), config);
        let mut got = Vec::new();
        let mut after = After::Start;
        loop {
            let request = ReadRequest {
                after,
                filter: Filter::all(),
                limit: None,
            };
            let page = hub.read(&Reader::Owner, &request).unwrap();
            assert!(!page.events.is_empty() && page.events.len() <= per_page);
            got.extend(page.events);
            if page.next == page.head {
                break;
            }
            assert_eq!(page.next, Cursor::At(got[got.len() - 1].position));
            after = After::from(page.next);
        }
        assert_eq!(got, src.all());
    }
}

/// A delivery is bounded in bytes, both while catching up and live.
#[test]
fn a_delivery_is_bounded_in_bytes() {
    let call = |n: usize| proposed(&format!("g1.{n}"), "t-1", &"w".repeat(1_000));
    let config = HubConfig {
        max_page_bytes: 3_000,
        ..HubConfig::default()
    };
    let (src, hub) = setup(ReadRules::default(), config);
    for n in 0..5 {
        src.commit(&hub, vec![s("1", call(n))]).unwrap();
    }
    let request = SubscribeRequest {
        after: After::Start,
        filter: Filter::all(),
    };
    let mut sub = hub.subscribe(&Reader::Owner, &request).unwrap();
    for n in 5..10 {
        src.commit(&hub, vec![s("1", call(n))]).unwrap();
    }
    let mut got = Vec::new();
    while let Some(Delivery::Events(es)) = sub.next(NOW).unwrap() {
        let bytes: usize = es.iter().map(LoggedEvent::encoded_len).sum();
        assert!(bytes <= 3_000, "{bytes}");
        got.extend(es);
    }
    assert_eq!(got, src.all());
}

/// A subscriber's buffer is bounded in bytes: over it the subscriber is
/// dropped and resumes from its cursor. What it has taken no longer counts,
/// and an event alone is held whatever its size, so a resume always moves.
#[test]
fn a_subscribers_buffer_is_bounded_in_bytes() {
    let call = |n: usize, size| proposed(&format!("g1.{n}"), "t-1", &"w".repeat(size));
    let config = HubConfig {
        subscriber_bytes: 4_000,
        ..HubConfig::default()
    };
    let (src, hub) = setup(ReadRules::default(), config);
    let request = |after| SubscribeRequest {
        after,
        filter: Filter::all(),
    };
    let mut sub = hub
        .subscribe(&Reader::Owner, &request(After::Start))
        .unwrap();
    // Taken as they come, far more than the buffer goes through it.
    for n in 0..10 {
        let live = src.commit(&hub, vec![s("1", call(n, 1_000))]).unwrap();
        assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(live)));
    }
    // Not taken, what fits is delivered and the subscriber is dropped.
    let waiting: Vec<_> = (10..15)
        .flat_map(|n| src.commit(&hub, vec![s("1", call(n, 1_000))]).unwrap())
        .collect();
    let Some(Delivery::Events(held)) = sub.next(T).unwrap() else {
        panic!("what fitted is delivered")
    };
    assert_eq!(held[..], waiting[..held.len()]);
    let bytes: usize = held.iter().map(LoggedEvent::encoded_len).sum();
    assert!(bytes <= 4_000 && bytes + held[0].encoded_len() > 4_000);
    let Some(Delivery::Dropped { resume_after }) = sub.next(T).unwrap() else {
        panic!("dropped")
    };
    let mut sub = hub
        .subscribe(&Reader::Owner, &request(After::from(resume_after)))
        .unwrap();
    let rest = waiting[held.len()..].to_vec();
    assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(rest)));

    let large = src.commit(&hub, vec![s("1", call(20, 9_000))]).unwrap();
    assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(large)));
}

/// The check a kernel makes when it starts.
#[test]
fn the_byte_bounds_must_hold_the_largest_event() {
    let config = HubConfig {
        max_page_bytes: 5_000,
        subscriber_bytes: 6_000,
        ..HubConfig::default()
    };
    assert_eq!(config.carries(5_000), Ok(()));
    let page = config.carries(5_001).unwrap_err();
    assert!(page.contains("a page or a delivery"), "{page}");
    let config = HubConfig {
        max_page_bytes: 9_000,
        ..config
    };
    let buffer = config.carries(6_001).unwrap_err();
    assert!(buffer.contains("a subscriber's buffer"), "{buffer}");
}

#[test]
fn publish_never_waits_for_a_subscriber() {
    let (src, hub) = setup(
        ReadRules::default(),
        HubConfig {
            subscriber_buffer: 8,
            ..HubConfig::default()
        },
    );
    let mut stalled: Vec<Subscription> = (0..16)
        .map(|_| {
            hub.subscribe(
                &Reader::Owner,
                &SubscribeRequest {
                    after: After::Head,
                    filter: Filter::all(),
                },
            )
            .unwrap()
        })
        .collect();
    // Nobody reads. Publishing many steps still completes, and memory stays
    // bounded by the buffers.
    for n in 0..5_000 {
        src.commit(&hub, vec![s("1", ended(&format!("t-{n}")))])
            .unwrap();
    }
    // Every one was dropped, and an ended subscription no longer counts
    // against the limit, even before its holder lets it go.
    assert_eq!(hub.subscriber_count(), 0);
    for sub in &mut stalled {
        let mut last = None;
        while let Some(d) = sub.next(NOW).unwrap() {
            if !matches!(d, Delivery::Events(_)) {
                last = Some(d);
                break;
            }
        }
        assert!(matches!(last, Some(Delivery::Dropped { .. })), "{last:?}");
    }
}

#[test]
fn rule_changes_and_subscribes_racing_never_leave_old_rules_running() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let narrowed = ReadRules {
        opened_by_self: false,
        ..ReadRules::default()
    };
    for _ in 0..200 {
        hub.set_rules(ReadRules::default());
        let racer = {
            let (hub, narrowed) = (hub.clone(), narrowed.clone());
            thread::spawn(move || hub.set_rules(narrowed))
        };
        let sub = hub.subscribe(
            &service(),
            &SubscribeRequest {
                after: After::Head,
                filter: Filter::all(),
            },
        );
        racer.join().unwrap();
        // Either it registered before the change and was closed by it, or
        // it registered after and runs under the narrowed rules: then it
        // sees nothing of session 2. The step is committed after both changes,
        // so any delivery at all went out under rules that were replaced.
        if let Ok(mut sub) = sub {
            src.commit(&hub, vec![s("2", ended("t-race"))]).unwrap();
            match sub.next(NOW).unwrap() {
                None | Some(Delivery::Closed { .. }) => {}
                Some(Delivery::Events(es)) => panic!("delivered under replaced rules: {es:?}"),
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}

#[test]
fn a_subscribe_after_shutdown_ends_at_once() {
    let (_src, hub) = setup(ReadRules::default(), HubConfig::default());
    hub.shutdown();
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Head,
                filter: Filter::all(),
            },
        )
        .unwrap();
    assert!(matches!(
        sub.next(T).unwrap(),
        Some(Delivery::Closed {
            reason: CloseReason::Shutdown,
            ..
        })
    ));
}

/// A source that breaks the seam's rules is reported, never skipped in
/// silence: a gap past the head on a read, and a step published out of
/// order to a subscriber.
#[test]
fn seam_violations_are_reported_as_read_failed() {
    use std::sync::Mutex;

    struct Gappy {
        inner: FakeSource,
        skip_first: Mutex<bool>,
    }
    impl EventSource for Gappy {
        fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
            let mut all = self.inner.read_after(after, limit + 1)?;
            if *self.skip_first.lock().unwrap() && !all.is_empty() {
                all.remove(0);
            }
            Ok(all)
        }
        fn head(&self) -> Cursor {
            // Claims the first event is the head, then returns a later one.
            self.inner.read_after(Cursor::Start, 1).unwrap()[0]
                .position
                .into()
        }
        fn session_opened_by(&self, s: &SessionId) -> Option<Principal> {
            self.inner.session_opened_by(s)
        }
    }
    let gappy = Arc::new(Gappy {
        inner: FakeSource::new(1, 0),
        skip_first: Mutex::new(true),
    });
    gappy.inner.append(vec![i(kernel_started(1))]).unwrap();
    gappy.inner.append(vec![i(kernel_started(1))]).unwrap();
    let hub = Hub::new(gappy.clone(), ReadRules::default(), HubConfig::default());
    let req = ReadRequest {
        after: After::Start,
        filter: Filter::all(),
        limit: None,
    };
    assert!(
        matches!(hub.read(&Reader::Owner, &req), Err(ReadRefusal::ReadFailed(e)) if e.stage == "read_gap"),
        "an event past the head with the head's event missing"
    );

    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Head,
                filter: Filter::all(),
            },
        )
        .unwrap();
    let first = src.append(vec![s("1", ended("t-1"))]).unwrap();
    let second = src.append(vec![s("1", ended("t-2"))]).unwrap();
    hub.publish(&second);
    hub.publish(&first);
    assert!(matches!(sub.next(T).unwrap(), Some(Delivery::Events(_))));
    let fault = sub.next(T).unwrap_err();
    assert!(
        matches!(&fault, ReadRefusal::ReadFailed(e) if e.stage == "publish_order"),
        "{fault:?}"
    );
    assert_eq!(sub.next(NOW).unwrap_err(), fault, "the fault is sticky");
    assert!(sub.is_finished());
    assert_eq!(
        hub.subscriber_count(),
        0,
        "a faulted subscription no longer counts"
    );
}

/// Seam rule 6: a first_cursor past the head is a fault in the source,
/// reported as read_failed, not a page past the head that the client's next
/// read would see as cursor_ahead.
#[test]
fn a_first_cursor_past_the_head_is_reported_as_read_failed() {
    struct Ahead(FakeSource);
    impl EventSource for Ahead {
        fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
            self.0.read_after(after, limit)
        }
        fn head(&self) -> Cursor {
            self.0.head()
        }
        fn session_opened_by(&self, s: &SessionId) -> Option<Principal> {
            self.0.session_opened_by(s)
        }
        fn first_cursor(&self) -> Option<Position> {
            Some(Position::new(99, 0))
        }
    }
    let src = Ahead(FakeSource::new(1, 0));
    src.0.append(vec![i(kernel_started(1))]).unwrap();
    let hub = Hub::new(Arc::new(src), ReadRules::default(), HubConfig::default());
    let failed = |r: Result<(), ReadRefusal>| matches!(r, Err(ReadRefusal::ReadFailed(e)) if e.stage == "first_cursor_ahead");
    for after in [
        After::Start,
        After::Head,
        After::Cursor(Position::new(1, 0)),
    ] {
        let read = hub.read(
            &Reader::Owner,
            &ReadRequest {
                after,
                filter: Filter::all(),
                limit: None,
            },
        );
        assert!(failed(read.map(|_| ())), "read after {after:?}");
        let sub = hub.subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after,
                filter: Filter::all(),
            },
        );
        assert!(failed(sub.map(|_| ())), "subscribe after {after:?}");
    }
}

#[test]
fn a_service_subscription_gets_only_what_it_may_read() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    let mut sub = hub
        .subscribe(
            &service(),
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    seed(&src, &hub);
    let mut got = Vec::new();
    while let Some(Delivery::Events(es)) = sub.next(NOW).unwrap() {
        got.extend(es);
    }
    assert_eq!(
        types(&got),
        [
            "session.opening",
            "session.open",
            "turn.started",
            "op.proposed",
            "turn.ended"
        ]
    );
    assert!(
        got.iter()
            .all(|e| !e.event.has_content() && e.session == Some(sid("2")))
    );
}

#[test]
fn a_service_learns_an_opener_it_has_not_seen_from_the_source() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    // Opened before this hub existed, as after a kernel restart.
    src.append(vec![s("2", opening(Principal::Provider(name("pipeline"))))])
        .unwrap();
    let hub2 = Hub::new(src.clone(), ReadRules::default(), HubConfig::default());
    let mut sub = hub2
        .subscribe(
            &service(),
            &SubscribeRequest {
                after: After::Head,
                filter: Filter::all(),
            },
        )
        .unwrap();
    let live = src.commit(&hub2, vec![s("2", ended("t-1"))]).unwrap();
    assert_eq!(sub.next(T).unwrap(), Some(Delivery::Events(live)));
    drop(hub);
}

#[test]
fn changing_the_rules_closes_every_subscription_but_the_owners() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let head = SubscribeRequest {
        after: After::Head,
        filter: Filter::all(),
    };
    let mut owner = hub.subscribe(&Reader::Owner, &head).unwrap();
    let mut svc = hub.subscribe(&service(), &head).unwrap();
    hub.set_rules(ReadRules {
        opened_by_self: false,
        ..ReadRules::default()
    });
    assert!(matches!(
        svc.next(T).unwrap(),
        Some(Delivery::Closed {
            reason: CloseReason::RulesChanged,
            ..
        })
    ));
    assert_eq!(owner.next(NOW).unwrap(), None);
    hub.shutdown();
    assert!(matches!(
        owner.next(T).unwrap(),
        Some(Delivery::Closed {
            reason: CloseReason::Shutdown,
            ..
        })
    ));
}

#[test]
fn subscriptions_are_limited_and_dropping_one_frees_its_place() {
    let (_src, hub) = setup(
        ReadRules::default(),
        HubConfig {
            max_subscribers: 2,
            ..HubConfig::default()
        },
    );
    let req = SubscribeRequest {
        after: After::Head,
        filter: Filter::all(),
    };
    let a = hub.subscribe(&Reader::Owner, &req).unwrap();
    let _b = hub.subscribe(&Reader::Owner, &req).unwrap();
    assert_eq!(
        hub.subscribe(&Reader::Owner, &req).unwrap_err(),
        ReadRefusal::Limit
    );
    drop(a);
    hub.subscribe(&Reader::Owner, &req).unwrap();
}

/// Section 3.12's first test, as far as the event interface carries it: the
/// Mitzo server restarts mid-turn. Every client connection closes; later a
/// client reads from its cursor. The hub writes nothing when a client goes,
/// and every event since the cursor is there.
#[test]
fn a_client_that_goes_away_changes_nothing_and_reads_on_from_its_cursor() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    src.commit(
        &hub,
        vec![
            s("1", started("t-2", "long job")),
            s("1", proposed("g1.2", "t-2", "make")),
        ],
    )
    .unwrap();
    let mut sub = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    while let Some(Delivery::Events(_)) = sub.next(NOW).unwrap() {}
    let cursor = sub.cursor();
    let before = src.all().len();
    drop(sub);
    assert_eq!(src.all().len(), before, "a disconnect writes nothing");
    let later = src.commit(&hub, vec![s("1", ended("t-2"))]).unwrap();
    let mut back = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::from(cursor),
                filter: Filter::all(),
            },
        )
        .unwrap();
    assert_eq!(back.next(T).unwrap(), Some(Delivery::Events(later)));
    let all = src.all();
    assert!(
        !all.iter()
            .any(|e| matches!(e.event.type_name(), "session.stopping" | "turn.cancelling"))
    );
}

/// A reader on its own thread against a publisher: whether or not it is
/// dropped along the way, what it gets plus what it reads after is the log,
/// in order, each event once.
#[test]
fn concurrent_publish_and_subscribe_lose_and_repeat_nothing() {
    for buffer in [1, 3, 64, 10_000] {
        let (src, hub) = setup(
            ReadRules::default(),
            HubConfig {
                subscriber_buffer: buffer,
                max_page: 7,
                ..HubConfig::default()
            },
        );
        for n in 0..50 {
            src.commit(
                &hub,
                vec![
                    s("1", ended(&format!("t-a{n}"))),
                    s("1", ended(&format!("t-b{n}"))),
                ],
            )
            .unwrap();
        }
        let mut sub = hub
            .subscribe(
                &Reader::Owner,
                &SubscribeRequest {
                    after: After::Start,
                    filter: Filter::all(),
                },
            )
            .unwrap();
        let publisher = {
            let (src, hub) = (src.clone(), hub.clone());
            thread::spawn(move || {
                for n in 0..500 {
                    src.commit(&hub, vec![s("1", ended(&format!("t-c{n}")))])
                        .unwrap();
                }
            })
        };
        let mut got = Vec::new();
        let mut resume = None;
        loop {
            match sub.next(Some(Duration::from_millis(200))).unwrap() {
                Some(Delivery::Events(es)) => got.extend(es),
                Some(Delivery::Dropped { resume_after }) => {
                    resume = Some(resume_after);
                    break;
                }
                Some(other) => panic!("unexpected {other:?}"),
                None if publisher.is_finished() => break,
                None => {}
            }
        }
        publisher.join().unwrap();
        let after = resume.unwrap_or(sub.cursor());
        let mut next = After::from(after);
        loop {
            let page = hub
                .read(
                    &Reader::Owner,
                    &ReadRequest {
                        after: next,
                        filter: Filter::all(),
                        limit: None,
                    },
                )
                .unwrap();
            got.extend(page.events);
            if page.next == page.head {
                break;
            }
            next = After::from(page.next);
        }
        assert_eq!(got, src.all(), "buffer {buffer}");
    }
}

/// The core holds its own lock while it publishes (rule 4 of the seam), and
/// its `head` takes that lock. Subscribing must not read the source while a
/// hub lock that `publish` needs is held, or the two deadlock.
#[test]
fn subscribing_while_the_core_publishes_under_its_lock_does_not_deadlock() {
    use std::sync::Mutex;
    use std::sync::mpsc;

    struct LockingSource {
        core: Mutex<()>,
        inner: FakeSource,
    }
    impl EventSource for LockingSource {
        fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
            let _g = self.core.lock().unwrap();
            self.inner.read_after(after, limit)
        }
        fn head(&self) -> Cursor {
            let _g = self.core.lock().unwrap();
            self.inner.head()
        }
        fn session_opened_by(&self, s: &SessionId) -> Option<Principal> {
            let _g = self.core.lock().unwrap();
            self.inner.session_opened_by(s)
        }
    }

    let src = Arc::new(LockingSource {
        core: Mutex::new(()),
        inner: FakeSource::new(1, 0),
    });
    let hub = Hub::new(src.clone(), ReadRules::default(), HubConfig::default());
    let (done_tx, done_rx) = mpsc::channel();
    let publisher = {
        let (src, hub) = (src.clone(), hub.clone());
        thread::spawn(move || {
            for n in 0..2_000 {
                let _g = src.core.lock().unwrap();
                let step = src
                    .inner
                    .append(vec![s("1", ended(&format!("t-{n}")))])
                    .unwrap();
                hub.publish(&step);
            }
        })
    };
    let subscriber = {
        let hub = hub.clone();
        thread::spawn(move || {
            for _ in 0..2_000 {
                let sub = hub.subscribe(
                    &Reader::Owner,
                    &SubscribeRequest {
                        after: After::Head,
                        filter: Filter::all(),
                    },
                );
                drop(sub.unwrap());
            }
            done_tx.send(()).unwrap();
        })
    };
    assert!(
        done_rx.recv_timeout(Duration::from_secs(30)).is_ok(),
        "subscribe deadlocked against publish"
    );
    subscriber.join().unwrap();
    publisher.join().unwrap();
}

#[test]
fn a_failed_source_ends_subscriptions_after_what_they_have() {
    let (src, hub) = setup(ReadRules::default(), HubConfig::default());
    seed(&src, &hub);
    let all = src.all();
    let mut live = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Start,
                filter: Filter::all(),
            },
        )
        .unwrap();
    hub.fail(SourceError {
        stage: "event_map",
        detail: "test".into(),
    });
    // Everything before the failure is still delivered, then read_failed.
    let mut got = Vec::new();
    let err = loop {
        match live.next(NOW) {
            Ok(Some(Delivery::Events(e))) => got.extend(e),
            Ok(other) => panic!("{other:?}"),
            Err(e) => break e,
        }
    };
    assert_eq!(got, all);
    assert_eq!(err.code(), "read_failed");
    assert_eq!(live.next(NOW).unwrap_err().code(), "read_failed");

    // A read short of the head still works.
    let page = hub
        .read(
            &Reader::Owner,
            &ReadRequest {
                after: After::Start,
                filter: Filter::all(),
                limit: Some(1),
            },
        )
        .unwrap();
    assert_eq!(page.events.len(), 1);

    // A read is given every event before the failure, the head's included,
    // and the read after it, from the head, is the one refused.
    let mut read = Vec::new();
    let mut after = After::Start;
    let refusal = loop {
        match hub.read(
            &Reader::Owner,
            &ReadRequest {
                after,
                filter: Filter::all(),
                limit: Some(1),
            },
        ) {
            Ok(page) => {
                assert!(!page.events.is_empty(), "an empty page before the head");
                read.extend(page.events);
                after = After::Cursor(read.last().unwrap().position);
            }
            Err(e) => break e,
        }
    };
    assert_eq!(read, all);
    assert_eq!(refusal.code(), "read_failed");
    let whole = hub
        .read(
            &Reader::Owner,
            &ReadRequest {
                after: After::Start,
                filter: Filter::all(),
                limit: None,
            },
        )
        .unwrap();
    assert_eq!(whole.events, all);

    let refused = hub.read(
        &Reader::Owner,
        &ReadRequest {
            after: After::Head,
            filter: Filter::all(),
            limit: None,
        },
    );
    assert_eq!(refused.unwrap_err().code(), "read_failed");

    // A subscription made afterwards ends the same way.
    let mut late = hub
        .subscribe(
            &Reader::Owner,
            &SubscribeRequest {
                after: After::Head,
                filter: Filter::all(),
            },
        )
        .unwrap();
    assert_eq!(late.next(NOW).unwrap_err().code(), "read_failed");
}
