//! The rules for the attempts to deliver a row (application spec, section 9,
//! slice 18). The kernel is not here: each rule says what it answered, and
//! what its log said. They run on a store of either kind, as the inbox's do.

use mitzo_client_events::event::{SteerRef, TurnSteer};
use mitzo_client_events::ids::{CommandId, Origin, SteerId, TurnId as EvTurnId};
use mitzo_client_transport::ids::{GeneralId, SessionId, TurnId};
use mitzo_client_transport::state::{SessionStateName, TurnStateName, TurnView};
use mitzo_client_transport::wire::{Admitted, Command, Receipt};

use super::channel::{Log, cursor, ended, open, opened, opening, sha, started, stripped};
use super::*;
use crate::channel::Pass;
use crate::channel::wire::{Change, SessionNow};
use crate::inbox::attempts::{
    Asked, AttemptId, AttemptState, Case, Check, Checks, Fence, HandedOver, Sender, Senders,
    Verdict,
};
use crate::inbox::tables::Tables;
use crate::inbox::{HandOver, Input, InputKind, Row, State, Withdrawn};
use CommandRefusalCode as Code;

/// The session every row here is for.
pub(super) const SESSION: SessionId = SessionId(7);

pub(super) fn id(s: &str) -> GeneralId {
    s.parse().expect("an ID")
}

pub(super) fn name(s: &str) -> Name {
    Name::new(s).expect("a name")
}

/// One creator, `rooms`, and whoever sends for it.
struct Rooms {
    store: Store,
    senders: Senders,
    checks: Checks,
}

impl Rooms {
    /// With the session open and at rest, at revision 1.
    async fn new(store: Store) -> Self {
        let rooms = Rooms {
            store,
            senders: senders(1),
            checks: Checks::default(),
        };
        rooms.session_is(open(7)).await;
        let made = rooms.store.inbox_group(&name("rooms"), &id("group")).await;
        made.expect("the store answers");
        rooms
    }

    async fn session_is(&self, now: SessionNow) {
        let set = self.store.set_sessions(&[now], cursor(1)).await;
        set.expect("the store answers");
    }

    fn given(key: &str) -> HandOver {
        HandOver {
            key: id(key),
            group: id("group"),
            generation: 1,
            session: SESSION,
            text: format!("the text of {key}"),
            operation: None,
            may_steer: false,
            not_before: None,
            limit: None,
        }
    }

    async fn hands_over(&self, given: HandOver) {
        let row = self
            .store
            .hand_over(&Channel::new(), &name("rooms"), &given)
            .await;
        row.expect("the store answers").expect("accepted");
    }

    async fn row(&self, key: &str) -> Row {
        let row = self.store.inbox_row(&name("rooms"), &id(key)).await;
        row.expect("the store answers").expect("a row")
    }

    async fn state(&self, key: &str) -> State {
        self.row(key).await.state
    }

    /// The states of the attempts for `key`.
    async fn attempts(&self, key: &str) -> Vec<AttemptState> {
        let attempts = self.store.inbox_attempts(&name("rooms"), &id(key)).await;
        let attempts = attempts.expect("the store answers");
        attempts.into_iter().map(|a| a.state).collect()
    }

    async fn cancels(&self, key: &str) -> Withdrawn {
        let answer = self.store.inbox_cancel(&name("rooms"), &id(key)).await;
        answer.expect("the store answers")
    }

    async fn next(&self) -> Option<AttemptId> {
        let next = self
            .store
            .attempt_next(SESSION, 1_000, &self.senders, &self.checks)
            .await;
        next.expect("the store answers")
    }

    async fn hand_over(&self, id: &AttemptId) -> HandedOver {
        self.hand_over_past(id, &[]).await
    }

    /// While the owner holds the sessions `holds`.
    async fn hand_over_past(&self, id: &AttemptId, holds: &[u64]) -> HandedOver {
        let pass = Pass::with_holds(holds);
        let handed = self
            .store
            .attempt_hand_over(id, &pass, &self.senders, &self.checks)
            .await;
        handed.expect("the store answers")
    }

    /// Stores the next attempt and hands it over.
    async fn sends(&self) -> (AttemptId, CommandParams) {
        let next = self.next().await.expect("something to send");
        match self.hand_over(&next).await {
            HandedOver::Send(command) => (next, *command),
            other => panic!("{other:?}"),
        }
    }

    async fn recovers(&self) -> Option<(AttemptId, CommandParams)> {
        self.recovers_past(&[]).await
    }

    async fn recovers_past(&self, holds: &[u64]) -> Option<(AttemptId, CommandParams)> {
        let pass = Pass::with_holds(holds);
        let again = self
            .store
            .attempt_recover(SESSION, &pass, &self.senders, &self.checks)
            .await;
        again.expect("the store answers")
    }

    async fn answered(&self, id: &AttemptId, answer: Result<CommandResult, Code>) {
        let recorded = self.store.attempt_answered(id, &answer).await;
        recorded.expect("the store answers");
    }

    /// The kernel's log says this next.
    async fn learns(&self, events: &[LoggedEvent]) {
        let at = self.store.session_cursor().await.expect("reads");
        let next = Cursor::At(events.last().expect("an event").position);
        let learned = self
            .store
            .follow_sessions(at.expect("a cursor"), &stripped(events), next)
            .await;
        assert_eq!(learned, Ok(()));
    }
}

pub(super) fn senders(generation: u64) -> Senders {
    let sender = |caller| {
        Some(Sender {
            caller,
            owner: id("owner"),
            generation,
        })
    };
    Senders {
        service: sender(CallerName::Service(name("mitzo"))),
        provider: sender(CallerName::Provider(name("mitzo"))),
    }
}

fn receipt(id: &AttemptId) -> Receipt {
    receipt_of(&id.command())
}

pub(super) fn receipt_of(command: &str) -> Receipt {
    Receipt {
        command: id(command),
        step: 9,
        admitted: Admitted::Applied,
    }
}

fn admitted(id: &AttemptId) -> Result<CommandResult, Code> {
    Ok(CommandResult::Admitted {
        receipt: receipt(id),
    })
}

fn duplicate(id: &AttemptId) -> Result<CommandResult, Code> {
    Ok(CommandResult::Duplicate {
        receipt: receipt(id),
    })
}

fn refused(why: &str) -> AttemptState {
    AttemptState::Refused(why.into())
}

fn delivered(kind: InputKind, input: Option<u128>) -> State {
    let id = input.map(TurnId);
    State::Delivered(Input { kind, id })
}

/// The session with the turn 5 running, at revision 2.
fn running() -> SessionNow {
    SessionNow {
        revision: 2,
        turn: Some(TurnView {
            turn: TurnId(5),
            state: TurnStateName::Running,
        }),
        ..open(7)
    }
}

/// `events`, written by the step of the command `id`.
fn by(id: &AttemptId, mut events: Vec<LoggedEvent>) -> Vec<LoggedEvent> {
    for e in &mut events {
        e.command_id = Some(CommandId::new(id.command()).expect("an ID"));
    }
    events
}

pub(super) fn from(origin: Origin, mut event: Event) -> Event {
    match &mut event {
        Event::TurnStarted(d) => d.origin = origin,
        Event::TurnSteer(d) => d.origin = origin,
        other => panic!("{other:?} has no origin"),
    }
    event
}

pub(super) fn steer(steer: u128) -> Event {
    Event::TurnSteer(TurnSteer {
        steer: SteerId::from_bits(steer),
        turn: EvTurnId::from_bits(5),
        origin: Origin::Service(name("mitzo")),
        content_digest: sha(),
        content: None,
    })
}

fn steerable(key: &str) -> HandOver {
    HandOver {
        may_steer: true,
        ..Rooms::given(key)
    }
}

/// Each moment of an attempt is recorded, its command says what it must, and
/// its creator reads what it became.
pub(super) async fn an_attempt_has_three_moments(store: Store) {
    let rooms = Rooms::new(store).await;
    assert_eq!(rooms.next().await, None);
    rooms.hands_over(Rooms::given("k")).await;
    let next = rooms.next().await.expect("an attempt");
    assert_eq!(rooms.attempts("k").await, [AttemptState::Stored]);
    assert_eq!(rooms.state("k").await, State::Pending);
    // Found again, also by a process that was started since.
    assert_eq!(rooms.next().await, Some(next.clone()));

    let HandedOver::Send(command) = rooms.hand_over(&next).await else {
        panic!("it may go");
    };
    assert_eq!(
        *command,
        CommandParams {
            id: id(&format!("in.{}.1", rooms.row("k").await.id)),
            owner: id("owner"),
            generation: 1,
            command: Command::SubmitTurn {
                session: SESSION,
                expect: 1,
                prompt: "the text of k".into(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: None,
            },
        }
    );
    assert_eq!(rooms.attempts("k").await, [AttemptState::HandedOver]);
    assert_eq!(rooms.state("k").await, State::Unanswered);
    // It is handed over once.
    assert_eq!(rooms.hand_over(&next).await, HandedOver::Again);
    assert_eq!(rooms.next().await, None);

    rooms.answered(&next, admitted(&next)).await;
    assert_eq!(rooms.attempts("k").await, [AttemptState::Admitted]);
    assert_eq!(rooms.state("k").await, delivered(InputKind::Turn, None));
    // The log has the turn's ID.
    let ours = Origin::Service(name("mitzo"));
    let log = Log::new();
    rooms
        .learns(&by(&next, log.step(vec![from(ours, started(9))])))
        .await;
    assert_eq!(rooms.state("k").await, delivered(InputKind::Turn, Some(9)));
    assert_eq!(rooms.next().await, None);
    assert_eq!(rooms.recovers().await, None);

    // An agent's row names its operation and goes over the provider's
    // connection, and only over that.
    rooms.session_is(open(7)).await;
    let operation = Some("g1.42".parse().expect("an operation"));
    let from_an_agent = HandOver {
        operation,
        ..Rooms::given("agent")
    };
    rooms.hands_over(from_an_agent).await;
    let without = Rooms {
        senders: Senders {
            provider: None,
            ..senders(1)
        },
        store: rooms.store.clone(),
        checks: Checks::default(),
    };
    assert_eq!(without.next().await, None);
    let (sent, command) = rooms.sends().await;
    let Command::SubmitTurn {
        operation: named, ..
    } = command.command
    else {
        panic!("{command:?}");
    };
    assert_eq!(named, operation);
    let attempts = rooms
        .store
        .inbox_attempts(&name("rooms"), &id("agent"))
        .await;
    let attempts = attempts.expect("the store answers");
    assert_eq!(attempts[0].id, sent);
    assert_eq!(attempts[0].caller, CallerName::Provider(name("mitzo")));
    assert_eq!(attempts[0].fence, Fence::Turn { revision: 1 });
}

/// A refusal ends its attempt. Its reason says whether the row waits for
/// another, which is a new command, or is refused with it.
pub(super) async fn a_refusal_ends_one_attempt(store: Store) {
    let rooms = Rooms::new(store).await;
    for (n, code) in [
        Code::Busy,
        Code::Stale,
        Code::Unavailable,
        Code::OutcomeUnknown,
        Code::Capacity,
        Code::Reservation,
        Code::SelfTest,
        Code::IdentifierUnavailable,
    ]
    .into_iter()
    .enumerate()
    {
        let key = format!("waits{n}");
        rooms.hands_over(Rooms::given(&key)).await;
        let (first, sent) = rooms.sends().await;
        rooms.answered(&first, Err(code)).await;
        assert_eq!(rooms.state(&key).await, State::Pending, "{code:?}");
        let (second, again) = rooms.sends().await;
        assert_eq!(
            (second.row.as_str(), second.number),
            (first.row.as_str(), 2)
        );
        assert_ne!(again.id, sent.id);
        rooms.answered(&second, admitted(&second)).await;
        let both = [refused(code.code()), AttemptState::Admitted];
        assert_eq!(rooms.attempts(&key).await, both);
    }
    for (n, code) in [
        Code::Budget,
        Code::Forbidden,
        Code::Closed,
        Code::Limit,
        Code::Unsupported,
        Code::Mismatch,
    ]
    .into_iter()
    .enumerate()
    {
        let key = format!("ends{n}");
        rooms.hands_over(Rooms::given(&key)).await;
        let (attempt, _) = rooms.sends().await;
        rooms.answered(&attempt, Err(code)).await;
        // What the kernel said, on the row.
        let why = State::Refused(code.code().into());
        assert_eq!(rooms.state(&key).await, why);
        assert_eq!(rooms.next().await, None);
    }
}

/// An attempt whose answer was lost is repeated exactly, and never a second
/// time once it has its answer.
pub(super) async fn a_lost_answer_repeats_the_same_command(store: Store) {
    let rooms = Rooms::new(store).await;
    rooms.hands_over(Rooms::given("k")).await;
    let (attempt, sent) = rooms.sends().await;
    // Nothing new is made for the row meanwhile.
    assert_eq!(rooms.next().await, None);
    let again = Some((attempt.clone(), sent));
    assert_eq!(rooms.recovers().await, again);
    // A kernel that could not write cannot tell what it wrote.
    rooms.answered(&attempt, Err(Code::StorageFailed)).await;
    assert_eq!(rooms.state("k").await, State::Unanswered);
    assert_eq!(rooms.recovers().await, again);
    // Not over another connection than its own.
    let elsewhere = Rooms {
        senders: Senders {
            service: None,
            ..senders(1)
        },
        store: rooms.store.clone(),
        checks: Checks::default(),
    };
    assert_eq!(elsewhere.recovers().await, None);
    // Not while the owner holds the session.
    assert_eq!(rooms.recovers_past(&[7]).await, None);

    rooms.answered(&attempt, duplicate(&attempt)).await;
    assert_eq!(rooms.state("k").await, delivered(InputKind::Turn, None));
    assert_eq!(rooms.recovers().await, None);

    // The log may show it first. The answer then changes nothing.
    rooms.hands_over(Rooms::given("shown")).await;
    let (attempt, _) = rooms.sends().await;
    let log = Log::new();
    let ours = Origin::Service(name("mitzo"));
    rooms
        .learns(&by(&attempt, log.step(vec![from(ours, started(9))])))
        .await;
    let turn = delivered(InputKind::Turn, Some(9));
    assert_eq!(rooms.state("shown").await, turn);
    rooms.answered(&attempt, admitted(&attempt)).await;
    assert_eq!(rooms.state("shown").await, turn);

    // It may also show it last. A repeat is refused once its caller may not
    // reach the session any more, whether or not the first one was admitted.
    rooms.session_is(open(7)).await;
    rooms.hands_over(Rooms::given("late")).await;
    let (attempt, _) = rooms.sends().await;
    rooms.answered(&attempt, Err(Code::Forbidden)).await;
    let why = State::Refused("forbidden".into());
    assert_eq!(rooms.state("late").await, why);
    let ours = Origin::Service(name("mitzo"));
    let shown = log.step(vec![from(ours, started(10))]);
    rooms.learns(&by(&attempt, shown)).await;
    let turn = delivered(InputKind::Turn, Some(10));
    assert_eq!(rooms.state("late").await, turn);
}

/// An ID is its caller's own. The owner's command that has the ID of an
/// attempt says nothing of the attempt.
pub(super) async fn another_callers_command_settles_nothing(store: Store) {
    let rooms = Rooms::new(store).await;
    rooms.hands_over(Rooms::given("k")).await;
    let (attempt, _) = rooms.sends().await;
    let log = Log::new();
    for origin in [Origin::Owner, Origin::Service(name("other"))] {
        let theirs = by(&attempt, log.step(vec![from(origin, started(9)), ended(9)]));
        rooms.learns(&theirs).await;
        assert_eq!(rooms.state("k").await, State::Unanswered);
    }
}

/// A stored attempt never goes once its row is withdrawn, whoever does that.
/// Nothing is unknown then.
pub(super) async fn a_stored_attempt_can_be_taken_back(store: Store) {
    let rooms = Rooms::new(store).await;
    for who in ["creator", "owner", "group"] {
        let generation = rooms.store.inbox_group(&name("rooms"), &id("group")).await;
        let generation = generation.expect("the store answers");
        let given = HandOver {
            generation,
            ..Rooms::given(who)
        };
        rooms.hands_over(given).await;
        let attempt = rooms.next().await.expect("an attempt");
        match who {
            "creator" => assert_eq!(rooms.cancels(who).await, Withdrawn::Prevented),
            "owner" => {
                let row = attempt.row.clone();
                let change = Change::CancelRow { row };
                let answer = rooms.store.apply_change(&id("change"), &change).await;
                assert_eq!(answer, Ok(crate::channel::wire::Answer::Prevented));
            }
            _ => {
                let removed = rooms
                    .store
                    .inbox_remove_group(&name("rooms"), &id("group"), generation)
                    .await;
                let answers = removed.expect("the store answers").expect("removed");
                let last = answers.last().expect("an answer");
                assert_eq!(*last, (id(who), Withdrawn::Prevented));
            }
        }
        assert_eq!(rooms.attempts(who).await, [AttemptState::Withdrawn]);
        assert_eq!(rooms.hand_over(&attempt).await, HandedOver::Again);
        assert_eq!(rooms.state(who).await, State::Cancelled);
        assert_eq!(rooms.next().await, None);
        assert_eq!(rooms.recovers().await, None);
    }
}

/// The hand-over looks at everything again. What the attempt names may have
/// passed since it was stored: it is taken back, and the next one names what
/// is current. While the owner holds the session it stays where it is.
pub(super) async fn a_hand_over_looks_again(store: Store) {
    let mut rooms = Rooms::new(store).await;
    rooms.hands_over(Rooms::given("k")).await;
    let first = rooms.next().await.expect("an attempt");
    assert_eq!(rooms.hand_over_past(&first, &[7]).await, HandedOver::Stop);
    assert_eq!(rooms.attempts("k").await, [AttemptState::Stored]);

    let quiesced = SessionNow {
        state: SessionStateName::Quiesced,
        revision: 4,
        ..open(7)
    };
    rooms.session_is(quiesced).await;
    assert_eq!(rooms.hand_over(&first).await, HandedOver::Again);
    let second = rooms.next().await.expect("another");
    // The kernel's store is another generation now.
    rooms.senders = senders(2);
    assert_eq!(rooms.hand_over(&second).await, HandedOver::Again);
    let (third, sent) = rooms.sends().await;
    assert_eq!((third.number, sent.generation), (3, 2));
    let Command::SubmitTurn { expect, .. } = sent.command else {
        panic!("{sent:?}");
    };
    assert_eq!(expect, 4);
    let states = [
        AttemptState::Withdrawn,
        AttemptState::Withdrawn,
        AttemptState::HandedOver,
    ];
    assert_eq!(rooms.attempts("k").await, states);
}

/// Nothing is made for a session that cannot take it now, nor for a row
/// whose time has not come.
pub(super) async fn a_row_waits_until_it_can_go(store: Store) {
    let rooms = Rooms::new(store).await;
    let late = HandOver {
        not_before: Some(1_001),
        ..Rooms::given("late")
    };
    rooms.hands_over(late).await;
    assert_eq!(rooms.next().await, None);
    rooms.hands_over(Rooms::given("k")).await;
    for state in [
        SessionStateName::Opening,
        SessionStateName::Stopping,
        SessionStateName::Unavailable,
    ] {
        rooms.session_is(SessionNow { state, ..open(7) }).await;
        assert_eq!(rooms.next().await, None, "{state:?}");
    }
    // Behind a turn, and then behind the one the kernel makes of a steer that
    // was left over.
    rooms.session_is(running()).await;
    assert_eq!(rooms.next().await, None);
    let log = Log::new();
    rooms.learns(&log.step(vec![ended(5), started(6)])).await;
    assert_eq!(rooms.next().await, None);
    rooms.learns(&log.step(vec![ended(6)])).await;
    let (attempt, _) = rooms.sends().await;
    assert_eq!(attempt.row, rooms.row("k").await.id);
}

/// A turn that was withdrawn when it may have arrived is not repeated until
/// the session is at another revision. A change of mode is none. Then the
/// repeat says how it ended, and there is no other attempt.
pub(super) async fn a_withdrawn_turn_settles_when_the_session_moves(store: Store) {
    let rooms = Rooms::new(store).await;
    for arrived in [false, true] {
        let key = format!("k{arrived}");
        rooms.session_is(open(7)).await;
        rooms.hands_over(Rooms::given(&key)).await;
        let (attempt, sent) = rooms.sends().await;
        assert_eq!(rooms.cancels(&key).await, Withdrawn::Unknown);
        assert_eq!(rooms.recovers().await, None);
        // The session's state again, with nothing moved.
        rooms.session_is(open(7)).await;
        assert_eq!(rooms.recovers().await, None);
        assert_eq!(rooms.state(&key).await, State::Unanswered);

        let moved = SessionNow {
            revision: 2,
            ..open(7)
        };
        rooms.session_is(moved).await;
        // Also while the owner holds it: a repeat can start nothing now.
        assert_eq!(
            rooms.recovers_past(&[7]).await,
            Some((attempt.clone(), sent))
        );
        let (answer, state) = if arrived {
            (duplicate(&attempt), delivered(InputKind::Turn, None))
        } else {
            (Err(Code::Stale), State::Cancelled)
        };
        rooms.answered(&attempt, answer).await;
        assert_eq!(rooms.state(&key).await, state);
        assert_eq!(rooms.next().await, None);
        assert_eq!(rooms.recovers().await, None);
    }
}

/// A steer goes only into a turn that runs and has none pending. One that was
/// withdrawn when it may have arrived settles when its turn has ended or its
/// instance is gone, whatever the session's revision is.
pub(super) async fn a_withdrawn_steer_settles_when_its_turn_ends(store: Store) {
    let rooms = Rooms::new(store).await;
    rooms.hands_over(Rooms::given("turn-only")).await;
    for (n, end) in ["turn", "instance"].into_iter().enumerate() {
        let key = format!("k{n}");
        rooms.hands_over(steerable(&key)).await;
        let pending = SessionNow {
            steer_pending: true,
            ..running()
        };
        rooms.session_is(pending).await;
        assert_eq!(rooms.next().await, None);
        rooms.session_is(running()).await;
        let (attempt, sent) = rooms.sends().await;
        assert_eq!(
            sent.command,
            Command::SteerTurn {
                session: SESSION,
                turn: TurnId(5),
                instance: 1,
                text: format!("the text of {key}"),
                operation: None,
                expect_policy: None,
            }
        );
        assert_eq!(rooms.cancels(&key).await, Withdrawn::Unknown);
        let moved = SessionNow {
            revision: 3,
            ..running()
        };
        rooms.session_is(moved.clone()).await;
        assert_eq!(rooms.recovers().await, None);
        let now = if end == "turn" {
            SessionNow {
                turn: None,
                ..moved
            }
        } else {
            SessionNow {
                instance: 2,
                ..moved
            }
        };
        rooms.session_is(now).await;
        assert_eq!(rooms.recovers().await, Some((attempt.clone(), sent)));
        rooms.answered(&attempt, Err(Code::NoRunningTurn)).await;
        assert_eq!(rooms.state(&key).await, State::Cancelled);
    }
    assert_eq!(rooms.state("turn-only").await, State::Pending);
}

/// A steer that a turn does not take waits for the turn's end. One that was
/// admitted and then not written goes again, as a turn.
pub(super) async fn a_steer_that_was_not_taken_goes_as_a_turn(store: Store) {
    let rooms = Rooms::new(store).await;
    rooms.session_is(running()).await;
    for (key, code) in [("unsupported", Code::Unsupported), ("limit", Code::Limit)] {
        rooms.hands_over(steerable(key)).await;
        let (attempt, _) = rooms.sends().await;
        rooms.answered(&attempt, Err(code)).await;
        assert_eq!(rooms.state(key).await, State::Pending);
        assert_eq!(rooms.next().await, None);
        assert_eq!(rooms.cancels(key).await, Withdrawn::Prevented);
    }

    let log = Log::new();
    let not_delivered = |steer: u128| {
        Event::SteerNotDelivered(SteerRef {
            steer: SteerId::from_bits(steer),
            turn: EvTurnId::from_bits(5),
        })
    };
    for (key, n) in [("again", 20), ("withdrawn", 21)] {
        rooms.hands_over(steerable(key)).await;
        let (attempt, _) = rooms.sends().await;
        rooms.answered(&attempt, admitted(&attempt)).await;
        rooms.learns(&by(&attempt, log.step(vec![steer(n)]))).await;
        assert_eq!(rooms.state(key).await, delivered(InputKind::Steer, Some(n)));
        if key == "withdrawn" {
            assert_eq!(rooms.cancels(key).await, Withdrawn::Delivered);
        }
        // One of the owner's is nothing to the inbox.
        rooms.learns(&log.step(vec![not_delivered(99)])).await;
        assert_eq!(rooms.state(key).await, delivered(InputKind::Steer, Some(n)));
        rooms.learns(&log.step(vec![not_delivered(n)])).await;
        assert_eq!(rooms.attempts(key).await, [refused("not_delivered")]);
        // Not into this turn again, nor into another.
        assert_eq!(rooms.next().await, None);
    }
    assert_eq!(rooms.state("again").await, State::Pending);
    assert_eq!(rooms.state("withdrawn").await, State::Cancelled);
    rooms.learns(&log.step(vec![ended(5), started(6)])).await;
    assert_eq!(rooms.next().await, None);
    rooms.learns(&log.step(vec![ended(6)])).await;
    let (attempt, sent) = rooms.sends().await;
    assert_eq!(attempt.row, rooms.row("again").await.id);
    assert!(matches!(sent.command, Command::SubmitTurn { .. }));
}

/// A creator's rule that answers what the test says. It counts in the store
/// how often it answered, and takes a slot when it lets a new attempt go.
#[derive(Default)]
pub(super) struct Rule {
    says: Mutex<Option<Result<Verdict, String>>>,
    asked: Mutex<Vec<Case>>,
}

impl Rule {
    pub(super) fn says(&self, verdict: Result<Verdict, String>) {
        *self.says.lock().expect("says") = Some(verdict);
    }

    fn was_asked(&self) -> Vec<Case> {
        std::mem::take(&mut *self.asked.lock().expect("asked"))
    }
}

/// The group whose generation is the number of slots taken, and one.
const SLOTS: &str = "slots";
/// The same for how often the rule answered.
const ANSWERS: &str = "answers";

impl Check for Rule {
    fn ask<'a>(&'a self, tables: &'a mut Tables, row: &'a Row, case: Case) -> Asked<'a> {
        Box::pin(async move {
            assert_eq!(row.given.session, SESSION);
            self.asked.lock().expect("asked").push(case);
            let says = self.says.lock().expect("says").clone();
            let verdict = says.expect("the test has said")?;
            let goes = verdict == Verdict::Go && case == Case::New;
            for counted in [Some(ANSWERS), goes.then_some(SLOTS)].into_iter().flatten() {
                let (by, group) = (name("rooms"), id(counted));
                let n = tables.generation(&by, &group).await?.unwrap_or(1);
                tables.set_generation(&by, &group, n + 1).await?;
            }
            Ok(verdict)
        })
    }
}

/// A creator's rule is asked before every attempt, and told which case it is.
/// What it answers, what it writes and the attempt are one write, whatever it
/// answers. A rule that changes while a row waits stops the delivery, and a
/// creator without a rule is not stopped by another's.
pub(super) async fn a_rule_is_asked_before_every_attempt(store: Store) {
    let rule = Arc::new(Rule::default());
    let mut rooms = Rooms::new(store).await;
    rooms.checks = Checks::default().with(name("rooms"), rule.clone());
    let count = async |store: &Store, of: &str| {
        let made = store.inbox_group(&name("rooms"), &id(of)).await;
        made.expect("the store answers") - 1
    };
    rooms.hands_over(Rooms::given("k")).await;

    rule.says(Err("no answer".into()));
    let failed = rooms
        .store
        .attempt_next(SESSION, 1_000, &rooms.senders, &rooms.checks)
        .await;
    assert_eq!(failed, Err("the rule of rooms: no answer".into()));
    rule.says(Ok(Verdict::Wait));
    assert_eq!(rooms.next().await, None);
    assert_eq!(rule.was_asked(), [Case::New, Case::New]);
    assert!(rooms.attempts("k").await.is_empty());
    assert_eq!(count(&rooms.store, SLOTS).await, 0);
    assert_eq!(count(&rooms.store, ANSWERS).await, 1);

    // It changes between the two steps.
    rule.says(Ok(Verdict::Go));
    let first = rooms.next().await.expect("an attempt");
    assert_eq!(rooms.attempts("k").await, [AttemptState::Stored]);
    assert_eq!(count(&rooms.store, SLOTS).await, 1);
    rule.says(Ok(Verdict::Wait));
    assert_eq!(rooms.hand_over(&first).await, HandedOver::Stop);
    assert_eq!(rule.was_asked(), [Case::New, Case::HandOver]);
    assert_eq!(rooms.attempts("k").await, [AttemptState::Withdrawn]);
    assert_eq!(rooms.state("k").await, State::Pending);
    assert_eq!(count(&rooms.store, ANSWERS).await, 3);

    // A lost answer: a repeat only on a go, until the session has moved.
    rule.says(Ok(Verdict::Go));
    let (second, sent) = rooms.sends().await;
    rule.was_asked();
    for (verdict, answers) in [(Verdict::Wait, 6), (Verdict::Drop, 7)] {
        rule.says(Ok(verdict));
        assert_eq!(rooms.recovers().await, None);
        assert_eq!(rule.was_asked(), [Case::Recovery]);
        assert_eq!(count(&rooms.store, ANSWERS).await, answers);
        assert_eq!(rooms.state("k").await, State::Unanswered);
    }
    rule.says(Ok(Verdict::Go));
    assert_eq!(rooms.recovers().await, Some((second.clone(), sent.clone())));
    rule.says(Ok(Verdict::Drop));
    let moved = SessionNow {
        revision: 2,
        ..open(7)
    };
    rooms.session_is(moved).await;
    assert_eq!(rooms.recovers().await, Some((second.clone(), sent)));
    rooms.answered(&second, Err(Code::Stale)).await;
    assert_eq!(rooms.state("k").await, State::Pending);
    // It was not delivered, and is dropped before another attempt is made.
    assert_eq!(rooms.next().await, None);
    assert_eq!(rooms.state("k").await, State::Cancelled);
    assert_eq!(rooms.attempts("k").await.len(), 2);
    assert_eq!(count(&rooms.store, ANSWERS).await, 9);

    // Dropped between the two steps.
    rooms.hands_over(Rooms::given("dropped")).await;
    rule.says(Ok(Verdict::Go));
    let attempt = rooms.next().await.expect("an attempt");
    rule.says(Ok(Verdict::Drop));
    assert_eq!(rooms.hand_over(&attempt).await, HandedOver::Again);
    assert_eq!(rooms.state("dropped").await, State::Cancelled);

    // Another creator's row goes past one that waits.
    rooms.hands_over(Rooms::given("waits")).await;
    rule.says(Ok(Verdict::Wait));
    let flows = name("flows");
    let made = rooms.store.inbox_group(&flows, &id("group")).await;
    made.expect("the store answers");
    let theirs = rooms
        .store
        .hand_over(&Channel::new(), &flows, &Rooms::given("k"))
        .await;
    let theirs = theirs.expect("the store answers").expect("accepted");
    assert_eq!(rooms.sends().await.0.row, theirs.id);
}

/// A rule that takes a slot and then fails.
struct Fails;

impl Check for Fails {
    fn ask<'a>(&'a self, tables: &'a mut Tables, _: &'a Row, _: Case) -> Asked<'a> {
        Box::pin(async move {
            tables.set_generation(&name("rooms"), &id(SLOTS), 9).await?;
            Err("the store went away".into())
        })
    }
}

/// What a rule wrote before it failed is not there. A store in memory takes
/// nothing back, so this is for PostgreSQL alone.
pub(super) async fn a_rule_that_fails_leaves_nothing_of_what_it_wrote(store: Store) {
    let mut rooms = Rooms::new(store).await;
    rooms.checks = Checks::default().with(name("rooms"), Arc::new(Fails));
    rooms.hands_over(Rooms::given("k")).await;
    let failed = rooms
        .store
        .attempt_next(SESSION, 1_000, &rooms.senders, &rooms.checks)
        .await;
    assert_eq!(failed, Err("the rule of rooms: the store went away".into()));
    assert!(rooms.attempts("k").await.is_empty());
    let slots = rooms.store.inbox_group(&name("rooms"), &id(SLOTS)).await;
    assert_eq!(slots, Ok(1));
}

/// The kernel's log is rotated while rows wait, one is stored, one was handed
/// over and one delivered. A rotation needs every session closed, forgets
/// every receipt, and begins a new generation with none of the sessions in
/// it. So what waited is refused, and says why; what was delivered stays so;
/// and what had no answer keeps saying that nobody knows. Nothing goes again,
/// though the kernel would answer `stale` as if it had never had it.
pub(super) async fn a_rotation_loses_nothing_and_repeats_nothing(store: Store) {
    let mut rooms = Rooms::new(store).await;
    rooms.hands_over(Rooms::given("delivered")).await;
    let (attempt, _) = rooms.sends().await;
    rooms.answered(&attempt, admitted(&attempt)).await;
    rooms.hands_over(Rooms::given("unanswered")).await;
    rooms.sends().await;
    rooms.hands_over(Rooms::given("stored")).await;
    rooms.next().await.expect("an attempt");
    rooms.hands_over(Rooms::given("waits")).await;

    // The connection can be there before the gateway has sent the states, or
    // after.
    rooms.senders = senders(2);
    assert_eq!(rooms.recovers().await, None);
    let none = rooms.store.set_sessions(&[], cursor(90)).await;
    none.expect("the store answers");
    let closed = State::Refused("closed".into());
    let after = || async {
        assert_eq!(rooms.recovers().await, None);
        assert_eq!(rooms.next().await, None);
        for (key, state, attempts) in [
            (
                "delivered",
                delivered(InputKind::Turn, None),
                vec![AttemptState::Admitted],
            ),
            (
                "unanswered",
                State::Unanswered,
                vec![AttemptState::HandedOver],
            ),
            ("stored", closed.clone(), vec![AttemptState::Withdrawn]),
            ("waits", closed.clone(), vec![]),
        ] {
            assert_eq!(rooms.state(key).await, state, "{key}");
            assert_eq!(rooms.attempts(key).await, attempts, "{key}");
        }
    };
    after().await;
    // The new generation's log goes on, and says nothing of them.
    let log = Log::new();
    let step = log.step(vec![opening(1), opened(1)]);
    let set = rooms.store.set_sessions(&[], Cursor::Start).await;
    set.expect("the store answers");
    let mut other = step.clone();
    for e in &mut other {
        e.session = Some(EvSessionId::from_number(8));
    }
    rooms.learns(&other).await;
    after().await;
}

/// A row that waits for a session is refused in the write that learns that
/// the session closed. So is one whose lost answer turns out, after that, to
/// have been a refusal: no event of that session comes any more.
pub(super) async fn a_closed_session_refuses_what_waits(store: Store) {
    let rooms = Rooms::new(store).await;
    rooms.hands_over(Rooms::given("lost")).await;
    let (lost, sent) = rooms.sends().await;
    rooms.hands_over(Rooms::given("stored")).await;
    rooms.next().await.expect("an attempt");
    rooms.hands_over(Rooms::given("waits")).await;
    let closed = Event::SessionClosed(mitzo_client_events::event::Empty {});
    rooms.learns(&Log::new().step(vec![closed])).await;
    for key in ["stored", "waits"] {
        assert_eq!(rooms.state(key).await, State::Refused("closed".into()));
    }
    assert_eq!(rooms.attempts("stored").await, [AttemptState::Withdrawn]);
    assert_eq!(rooms.state("lost").await, State::Unanswered);
    assert_eq!(rooms.recovers().await, Some((lost.clone(), sent)));
    rooms.answered(&lost, Err(Code::Stale)).await;
    assert_eq!(rooms.state("lost").await, State::Refused("closed".into()));
    assert_eq!(rooms.attempts("lost").await, [refused("stale")]);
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
    an_attempt_has_three_moments
    a_refusal_ends_one_attempt
    a_lost_answer_repeats_the_same_command
    another_callers_command_settles_nothing
    a_stored_attempt_can_be_taken_back
    a_hand_over_looks_again
    a_row_waits_until_it_can_go
    a_withdrawn_turn_settles_when_the_session_moves
    a_withdrawn_steer_settles_when_its_turn_ends
    a_steer_that_was_not_taken_goes_as_a_turn
    a_rule_is_asked_before_every_attempt
    a_rotation_loses_nothing_and_repeats_nothing
    a_closed_session_refuses_what_waits
}
