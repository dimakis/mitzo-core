//! The inbox's rules for the creators of its rows (application spec, section
//! 9, slice 18). Each runs on a store of either kind: here in memory, and on
//! PostgreSQL from the parent module's `pg_tests`.

use mitzo_client_transport::ids::{GeneralId, SessionId, TurnId};

use super::*;
use crate::inbox::{HandOver, Input, InputKind, Refusal, Row, State, TEXT_MAX, Withdrawn};

fn id(s: &str) -> GeneralId {
    s.parse().expect("an ID")
}

/// One creator, with one group.
struct Creator {
    store: Store,
    name: Name,
    group: GeneralId,
}

impl Creator {
    async fn new(store: &Store, name: &str) -> Self {
        // Those the rules hand over to.
        let sessions: Vec<_> = (0..10).chain([u64::MAX]).map(channel::open).collect();
        let known = store.set_sessions(&sessions, Cursor::Start).await;
        known.expect("the store answers");
        let c = Creator {
            store: store.clone(),
            name: Name::new(name).expect("a name"),
            group: id("group"),
        };
        c.generation().await;
        c
    }

    async fn generation(&self) -> u64 {
        let made = self.store.inbox_group(&self.name, &self.group).await;
        made.expect("the store answers")
    }

    /// What it hands over as `key` in the group's first generation.
    fn row(&self, key: &str) -> HandOver {
        HandOver {
            key: id(key),
            group: self.group.clone(),
            generation: 1,
            session: SessionId(u64::MAX),
            text: format!("the text of {key} \u{20ac}"),
            operation: None,
            may_steer: false,
            not_before: None,
            limit: None,
        }
    }

    async fn hands_over(&self, given: &HandOver) -> Result<Row, Refusal> {
        let answer = self
            .store
            .hand_over(&Channel::new(), &self.name, given)
            .await;
        answer.expect("the store answers")
    }

    /// Hands over `key` and puts its row in `state`.
    async fn has(&self, key: &str, state: State) {
        self.hands_over(&self.row(key)).await.expect("accepted");
        self.is_now(key, state).await;
    }

    async fn is_now(&self, key: &str, state: State) {
        let key = id(key);
        self.store.set_inbox_state(&self.name, &key, state).await;
    }

    async fn reads(&self, key: &str) -> Option<Row> {
        let row = self.store.inbox_row(&self.name, &id(key)).await;
        row.expect("the store answers")
    }

    async fn state(&self, key: &str) -> State {
        self.reads(key).await.expect("a row").state
    }

    async fn cancels(&self, key: &str) -> Withdrawn {
        let answer = self.store.inbox_cancel(&self.name, &id(key)).await;
        answer.expect("the store answers")
    }

    async fn removes(&self, generation: u64) -> Result<Vec<(String, Withdrawn)>, Refusal> {
        let answer = self
            .store
            .inbox_remove_group(&self.name, &self.group, generation)
            .await;
        let rows = answer.expect("the store answers")?;
        Ok(rows
            .into_iter()
            .map(|(key, answer)| (key.to_string(), answer))
            .collect())
    }

    /// The keys of its undelivered rows.
    async fn undelivered(&self) -> Vec<String> {
        let rows = self
            .store
            .inbox_undelivered(&self.name, &self.group)
            .await
            .expect("the store answers");
        rows.into_iter().map(|r| r.given.key.to_string()).collect()
    }
}

fn delivered(kind: InputKind, turn: Option<u128>) -> State {
    let id = turn.map(TurnId);
    State::Delivered(Input { kind, id })
}

/// Every state a row can have.
fn every_state() -> [(&'static str, State, Withdrawn); 6] {
    let refused = State::Refused("budget".into());
    [
        ("pending", State::Pending, Withdrawn::Prevented),
        ("unanswered", State::Unanswered, Withdrawn::Unknown),
        (
            "turn",
            delivered(InputKind::Turn, Some(7)),
            Withdrawn::Delivered,
        ),
        (
            "steer",
            delivered(InputKind::Steer, None),
            Withdrawn::Delivered,
        ),
        ("refused", refused, Withdrawn::Prevented),
        ("cancelled", State::Cancelled, Withdrawn::Prevented),
    ]
}

/// What a row is after it was withdrawn in `state`.
fn after(state: State) -> State {
    match state {
        State::Pending => State::Cancelled,
        other => other,
    }
}

/// The same hand-over gives the same row, whole, and there is only one. The
/// same key with anything else in it is refused. Another creator's keys are
/// its own.
pub(super) async fn a_key_has_one_row(store: Store) {
    let rooms = Creator::new(&store, "rooms").await;
    let given = HandOver {
        operation: Some("g1.42".parse().expect("an operation")),
        may_steer: true,
        not_before: Some(1_796_950_000_000),
        limit: Some(3),
        ..rooms.row("k")
    };
    let row = rooms.hands_over(&given).await.expect("accepted");
    assert_eq!(row.given, given);
    assert_eq!(row.state, State::Pending);
    assert_eq!(rooms.hands_over(&given).await, Ok(row.clone()));
    assert_eq!(rooms.reads("k").await, Some(row.clone()));
    assert_eq!(rooms.undelivered().await, ["k"]);

    let other_group = id("other");
    store
        .inbox_group(&rooms.name, &other_group)
        .await
        .expect("the store answers");
    let same = || given.clone();
    for other in [
        HandOver {
            text: "another".into(),
            ..same()
        },
        HandOver {
            session: SessionId(1),
            ..same()
        },
        HandOver {
            group: other_group,
            ..same()
        },
        HandOver {
            operation: None,
            ..same()
        },
        HandOver {
            may_steer: false,
            ..same()
        },
        HandOver {
            not_before: None,
            ..same()
        },
        HandOver {
            limit: None,
            ..same()
        },
    ] {
        assert_eq!(rooms.hands_over(&other).await, Err(Refusal::KeyReused));
    }
    assert_eq!(rooms.reads("k").await, Some(row.clone()));

    // Still the same row once it is delivered.
    let turn = delivered(InputKind::Turn, Some(7));
    rooms.is_now("k", turn.clone()).await;
    let now = rooms.hands_over(&given).await.expect("the same row");
    assert_eq!((now.id, now.state), (row.id.clone(), turn));

    let flows = Creator::new(&store, "flows").await;
    assert_eq!(flows.reads("k").await, None);
    let theirs = flows.hands_over(&flows.row("k")).await.expect("accepted");
    assert_ne!(theirs.id, row.id);
}

/// Every reason to refuse, each with nothing stored.
pub(super) async fn a_refused_hand_over_stores_nothing(store: Store) {
    let rooms = Creator::new(&store, "rooms").await;
    let text = |text: String| HandOver {
        text,
        ..rooms.row("k")
    };
    let generation = |generation| HandOver {
        generation,
        ..rooms.row("k")
    };
    let unmade = HandOver {
        group: id("never-made"),
        ..rooms.row("k")
    };
    let late = HandOver {
        not_before: Some(u64::MAX),
        ..rooms.row("k")
    };
    let none_allowed = HandOver {
        limit: Some(0),
        ..rooms.row("k")
    };
    for (given, code) in [
        (text(String::new()), "invalid"),
        (text("a\0b".into()), "invalid"),
        (text("x".repeat(TEXT_MAX + 1)), "invalid"),
        // The kernel reads no line this long once it is JSON.
        (text("\u{1}".repeat(TEXT_MAX)), "invalid"),
        (late, "invalid"),
        (unmade, "unknown_group"),
        (generation(0), "unknown_group"),
        (generation(2), "unknown_group"),
        (generation(u64::MAX), "unknown_group"),
        (none_allowed, "over_limit"),
    ] {
        let refusal = rooms.hands_over(&given).await.expect_err(code);
        assert_eq!(refusal.code(), code);
        assert_eq!(rooms.reads("k").await, None, "{code}");
    }
    assert_eq!(rooms.undelivered().await, [""; 0]);
    // The longest text there may be, and the key is still free.
    let longest = text("x".repeat(TEXT_MAX));
    let row = rooms.hands_over(&longest).await.expect("accepted");
    assert_eq!(row.given.text.len(), TEXT_MAX);
}

/// A limit is for one group and one session, and counts what may have been
/// delivered until that is settled.
pub(super) async fn a_limit_counts_what_is_undelivered(store: Store) {
    let pipes = Creator::new(&store, "pipes").await;
    let one = |key: &str| HandOver {
        limit: Some(1),
        ..pipes.row(key)
    };
    let first = one("k0");
    pipes.hands_over(&first).await.expect("accepted");
    assert_eq!(pipes.hands_over(&one("k1")).await, Err(Refusal::OverLimit));
    assert_eq!(pipes.reads("k1").await, None);
    // Not counted twice when it is made again, nor against another session,
    // another group or another creator.
    pipes.hands_over(&first).await.expect("the same row");
    let elsewhere = HandOver {
        session: SessionId(1),
        ..one("k2")
    };
    pipes.hands_over(&elsewhere).await.expect("accepted");
    let other = id("other");
    store
        .inbox_group(&pipes.name, &other)
        .await
        .expect("the store answers");
    let grouped = HandOver {
        group: other,
        ..one("k3")
    };
    pipes.hands_over(&grouped).await.expect("accepted");
    let rooms = Creator::new(&store, "rooms").await;
    rooms.hands_over(&one("k0")).await.expect("accepted");

    // Only a row that has ended gives its place back.
    for (name, state, _) in every_state() {
        let flows = Creator::new(&store, &format!("flows-{name}")).await;
        flows.has("held", state.clone()).await;
        let next = flows.hands_over(&one("next")).await.map(|_| ());
        let waits = matches!(state, State::Pending | State::Unanswered);
        let expected = if waits {
            Err(Refusal::OverLimit)
        } else {
            Ok(())
        };
        assert_eq!(next, expected, "{name}");
    }

    // One that may have been delivered still counts after its group was
    // removed and made again.
    pipes.is_now("k0", State::Unanswered).await;
    pipes.removes(1).await.expect("removed");
    let again = HandOver {
        generation: 2,
        ..one("k4")
    };
    assert_eq!(pipes.hands_over(&again).await, Err(Refusal::OverLimit));
    pipes.is_now("k0", State::Cancelled).await;
    pipes.hands_over(&again).await.expect("accepted");
}

/// Two hand-overs that arrive together, with one place left.
pub(super) async fn two_hand_overs_never_share_the_last_place(store: Store) {
    let pipes = Creator::new(&store, "pipes").await;
    for round in 0..10 {
        let given = |side: &str| HandOver {
            limit: Some(1),
            session: SessionId(round),
            ..pipes.row(&format!("{side}{round}"))
        };
        let (a, b) = (given("a"), given("b"));
        let (a, b) = tokio::join!(pipes.hands_over(&a), pipes.hands_over(&b));
        let accepted = [&a, &b].iter().filter(|r| r.is_ok()).count();
        assert_eq!(accepted, 1, "{a:?} {b:?}");
        let refused = a.err().or(b.err());
        assert_eq!(refused, Some(Refusal::OverLimit));
    }
    assert_eq!(pipes.undelivered().await.len(), 10);
}

/// A cancel says what became of the key, says the same when repeated, and
/// refuses the key from then on, with a row or without one.
pub(super) async fn a_cancel_is_answered_once(store: Store) {
    let rooms = Creator::new(&store, "rooms").await;
    assert_eq!(rooms.cancels("never").await, Withdrawn::Prevented);
    assert_eq!(rooms.cancels("never").await, Withdrawn::Prevented);
    let late = rooms.hands_over(&rooms.row("never")).await;
    assert_eq!(late, Err(Refusal::KeyCancelled));
    assert_eq!(rooms.reads("never").await, None);

    for (key, state, answer) in every_state() {
        rooms.has(key, state.clone()).await;
        assert_eq!(rooms.cancels(key).await, answer, "{key}");
        assert_eq!(rooms.cancels(key).await, answer, "{key}, again");
        assert_eq!(rooms.state(key).await, after(state), "{key}");
        let again = rooms.hands_over(&rooms.row(key)).await;
        assert_eq!(again, Err(Refusal::KeyCancelled), "{key}");
    }
    assert_eq!(rooms.undelivered().await, ["unanswered"]);

    // Told "unknown", the creator reads the row to learn how it ended. The
    // cancel's own answer stays what it was.
    let turn = delivered(InputKind::Turn, Some(9));
    rooms.is_now("unanswered", turn.clone()).await;
    assert_eq!(rooms.state("unanswered").await, turn);
    assert_eq!(rooms.cancels("unanswered").await, Withdrawn::Unknown);

    // Another creator's key of the same name is not touched.
    let flows = Creator::new(&store, "flows").await;
    flows
        .hands_over(&flows.row("never"))
        .await
        .expect("its own");
}

/// A cancel and a hand-over of one key at once. Whichever is first, no row is
/// left to deliver.
pub(super) async fn a_cancel_and_a_hand_over_never_both_succeed(store: Store) {
    let rooms = Creator::new(&store, "rooms").await;
    for round in 0..10 {
        let key = format!("k{round}");
        let given = rooms.row(&key);
        let (answer, accepted) = if round % 2 == 0 {
            tokio::join!(rooms.cancels(&key), rooms.hands_over(&given))
        } else {
            let (a, c) = tokio::join!(rooms.hands_over(&given), rooms.cancels(&key));
            (c, a)
        };
        assert_eq!(answer, Withdrawn::Prevented);
        match accepted {
            Ok(_) => assert_eq!(rooms.state(&key).await, State::Cancelled),
            Err(e) => {
                assert_eq!(e, Refusal::KeyCancelled);
                assert_eq!(rooms.reads(&key).await, None);
            }
        }
    }
    assert_eq!(rooms.undelivered().await, [""; 0]);
}

/// Removing a group says what became of each of its rows and refuses what is
/// handed over late. The group can be made again, in its next generation.
pub(super) async fn a_removed_group_takes_nothing_more(store: Store) {
    let pipes = Creator::new(&store, "pipes").await;
    let mut told = Vec::new();
    for (key, state, answer) in every_state() {
        pipes.has(key, state).await;
        told.push((key.to_owned(), answer));
    }
    // One that was cancelled first, while it may have been delivered, and
    // has been settled since.
    pipes.has("settled", State::Unanswered).await;
    assert_eq!(pipes.cancels("settled").await, Withdrawn::Unknown);
    pipes.is_now("settled", State::Cancelled).await;
    told.push(("settled".into(), Withdrawn::Prevented));

    assert_eq!(pipes.removes(0).await, Err(Refusal::UnknownGroup));
    assert_eq!(pipes.removes(2).await, Err(Refusal::UnknownGroup));
    assert_eq!(pipes.generation().await, 1);
    assert_eq!(pipes.removes(1).await, Ok(told.clone()));
    assert_eq!(pipes.generation().await, 2);
    for (key, state, _) in every_state() {
        assert_eq!(pipes.state(key).await, after(state), "{key}");
    }
    // Late: a new key, and one that has a row.
    for key in ["new", "turn"] {
        let late = pipes.hands_over(&pipes.row(key)).await;
        assert_eq!(late, Err(Refusal::GroupRemoved), "{key}");
    }
    assert_eq!(pipes.reads("new").await, None);

    // The same answer when repeated, also once a row is settled and the next
    // generation has rows, which it does not touch.
    let next = HandOver {
        generation: 2,
        ..pipes.row("next")
    };
    pipes.hands_over(&next).await.expect("accepted");
    pipes
        .is_now("unanswered", delivered(InputKind::Turn, None))
        .await;
    assert_eq!(pipes.removes(1).await, Ok(told));
    assert_eq!(pipes.generation().await, 2);
    assert_eq!(pipes.undelivered().await, ["next"]);

    // A group that has no rows, and one never made.
    let flows = Creator::new(&store, "flows").await;
    assert_eq!(flows.removes(1).await, Ok(vec![]));
    let unmade = store
        .inbox_remove_group(&flows.name, &id("never-made"), 1)
        .await;
    assert_eq!(
        unmade.expect("the store answers"),
        Err(Refusal::UnknownGroup)
    );
}

/// The rules above on a store in memory.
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
    a_key_has_one_row
    a_refused_hand_over_stores_nothing
    a_limit_counts_what_is_undelivered
    two_hand_overs_never_share_the_last_place
    a_cancel_is_answered_once
    a_cancel_and_a_hand_over_never_both_succeed
    a_removed_group_takes_nothing_more
}
