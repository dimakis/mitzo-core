//! The deliverer against a scripted kernel (slice 10's gateway tests).
//!
//! The kernel here is a model of one session (number 7) with the rules the
//! deliverer depends on and nothing else: a submit needs the current
//! revision and no live turn; a steer needs the running turn and no pending
//! steer; a command ID is admitted once and answered with its original
//! receipt after that. It writes the events those commands cause, and the
//! test plays the harness's part (a steer read, discarded, not delivered; a
//! turn ending). It refuses a second pending steer, and records that it did,
//! so a test can show the deliverer never tried one.

use std::collections::HashMap;
use std::sync::Mutex;

use mitzo_client_events::event::{
    DiscardCause, Event, SteerBecameTurn, SteerDiscarded, SteerRef, TurnEndReason, TurnEnded,
    TurnStarted, TurnSteer,
};
use mitzo_client_events::{
    CommandId, Cursor, Digest, LoggedEvent, Position, SessionId as EvSessionId, SteerId,
    TurnId as EvTurnId,
};
use mitzo_client_transport::ids::{GeneralId, TurnId};
use mitzo_client_transport::state::{
    PendingView, SessionStateName, SessionStateResult, SessionView, TurnView,
};
use mitzo_client_transport::wire::{Admitted, CommandRefusal, Mode as WireMode, Receipt};

use super::*;
use crate::outbox::memory::MemoryOutbox;
use crate::services::{HoldsEnd, hold_link};

const S: u64 = 7;

#[derive(Default)]
struct Model {
    down: bool,
    revision: u64,
    turn: Option<(u128, TurnStateName)>,
    steer: Option<u128>,
    steerable: bool,
    next_id: u128,
    admitted: HashMap<String, (serde_json::Value, Receipt)>,
    received: Vec<CommandParams>,
    effects: u64,
    second_steer_refused: u32,
    lose_next_answer: bool,
    drop_next: bool,
    refuse_next: Option<CommandRefusalCode>,
    log: Vec<LoggedEvent>,
    fed: usize,
}

struct Fake(Mutex<Model>);

fn digest() -> Digest {
    Digest::new(format!("sha256:{}", "0".repeat(64))).unwrap()
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Model {
            revision: 1,
            steerable: true,
            next_id: 1,
            ..Model::default()
        })))
    }

    fn m(&self) -> std::sync::MutexGuard<'_, Model> {
        self.0.lock().unwrap()
    }

    fn emit(m: &mut Model, command: Option<&str>, event: Event) {
        m.revision += 1;
        let position = Position::new(m.log.len() as u64 + 1, 0);
        m.log.push(LoggedEvent {
            position,
            epoch: 1,
            at: 0,
            session: Some(EvSessionId::from_number(S)),
            session_revision: Some(m.revision),
            command_id: command.map(|c| CommandId::new(c).unwrap()),
            event,
        });
    }

    /// The events not yet given to the engine.
    fn new_events(&self) -> Vec<LoggedEvent> {
        let mut m = self.m();
        let out = m.log[m.fed..].to_vec();
        m.fed = m.log.len();
        out
    }

    fn turn_id(m: &Model) -> u128 {
        m.turn.expect("a turn").0
    }

    /// The harness reads the pending steer.
    fn take_steer(&self) {
        let mut m = self.m();
        let steer = m.steer.take().expect("a pending steer");
        let turn = Self::turn_id(&m);
        Self::emit(
            &mut m,
            None,
            Event::SteerTaken(SteerRef {
                steer: SteerId::from_bits(steer),
                turn: EvTurnId::from_bits(turn),
            }),
        );
    }

    /// The agent is restarted: the written steer is discarded.
    fn discard_steer(&self) {
        let mut m = self.m();
        let steer = m.steer.take().expect("a pending steer");
        let turn = Self::turn_id(&m);
        Self::emit(
            &mut m,
            None,
            Event::SteerDiscarded(SteerDiscarded {
                steer: SteerId::from_bits(steer),
                turn: EvTurnId::from_bits(turn),
                cause: DiscardCause::Stopped,
            }),
        );
    }

    /// The turn ends before the pending steer was written.
    fn end_turn_steer_not_delivered(&self) {
        let mut m = self.m();
        let steer = m.steer.take().expect("a pending steer");
        let turn = Self::turn_id(&m);
        Self::emit(
            &mut m,
            None,
            Event::SteerNotDelivered(SteerRef {
                steer: SteerId::from_bits(steer),
                turn: EvTurnId::from_bits(turn),
            }),
        );
        Self::end(&mut m, turn);
    }

    /// The turn ends and its unread steer becomes the next turn.
    fn end_turn_steer_became_turn(&self) {
        let mut m = self.m();
        let steer = m.steer.take().expect("a pending steer");
        let turn = Self::turn_id(&m);
        Self::end(&mut m, turn);
        let new_turn = m.next_id;
        m.next_id += 1;
        Self::emit(
            &mut m,
            None,
            Event::SteerBecameTurn(SteerBecameTurn {
                steer: SteerId::from_bits(steer),
                turn: EvTurnId::from_bits(turn),
                new_turn: EvTurnId::from_bits(new_turn),
            }),
        );
        m.turn = Some((new_turn, TurnStateName::Running));
    }

    fn end_turn(&self) {
        let mut m = self.m();
        let turn = Self::turn_id(&m);
        Self::end(&mut m, turn);
    }

    fn end(m: &mut Model, turn: u128) {
        m.turn = None;
        Self::emit(
            m,
            None,
            Event::TurnEnded(TurnEnded {
                turn: EvTurnId::from_bits(turn),
                reason: TurnEndReason::Completed,
            }),
        );
    }

    /// What the kernel admitted, in order: `turn:<text>`, `steer:<text>`
    /// or the method.
    fn texts(&self) -> Vec<String> {
        let m = self.m();
        let mut v: Vec<(u64, String)> = m
            .admitted
            .values()
            .map(|(_, r)| {
                let p = m.received.iter().find(|p| p.id == r.command).unwrap();
                let t = match &p.command {
                    Command::SubmitTurn { prompt, .. } => format!("turn:{prompt}"),
                    Command::SteerTurn { text, .. } => format!("steer:{text}"),
                    c => c.method().to_owned(),
                };
                (r.step, t)
            })
            .collect();
        v.sort();
        v.into_iter().map(|(_, t)| t).collect()
    }
}

impl Port for Fake {
    fn envelope(&self) -> Option<(GeneralId, u64)> {
        (!self.m().down).then(|| ("o".parse().unwrap(), 1))
    }

    fn session_state(&self, session: u64) -> Result<SessionStateResult, ReadError> {
        let m = self.m();
        if m.down {
            return Err(ReadError::Gateway(GatewayCode::KernelUnreachable));
        }
        assert_eq!(session, S);
        Ok(SessionStateResult {
            cursor: m
                .log
                .last()
                .map_or(Cursor::Start, |e| Cursor::At(e.position)),
            session: SessionView {
                session: SessionId(S),
                state: SessionStateName::Open,
                unavailable_reason: None,
                session_revision: m.revision,
                instance: 1,
                turn: m.turn.map(|(t, state)| TurnView {
                    turn: TurnId(t),
                    state,
                }),
                steer_pending: m.steer.is_some(),
                policy_revision: 1,
                mode: WireMode::Agent,
                budget: 100,
                spent: 0,
                powers: vec![],
                pending: PendingView::default(),
                outcome_unknown: false,
                awaiting_approval: false,
            },
        })
    }

    fn command(&self, params: &CommandParams) -> Result<CommandResult, CommandError> {
        let mut m = self.m();
        if m.down {
            return Err(CommandError::Gateway(GatewayCode::KernelUnreachable));
        }
        m.received.push(params.clone());
        if std::mem::take(&mut m.drop_next) {
            // Lost on the way: never admitted, and the answer is unknown.
            return Err(CommandError::Gateway(GatewayCode::OutcomeUnknown));
        }
        let canonical = serde_json::to_value(&params.command).unwrap();
        if let Some((payload, receipt)) = m.admitted.get(params.id.as_str()) {
            return if *payload == canonical {
                Ok(CommandResult::Duplicate {
                    receipt: receipt.clone(),
                })
            } else {
                Err(CommandError::Refused(CommandRefusal::new(
                    CommandRefusalCode::Mismatch,
                )))
            };
        }
        if let Some(code) = m.refuse_next.take() {
            return Err(CommandError::Refused(CommandRefusal::new(code)));
        }
        let refuse = |c| Err(CommandError::Refused(CommandRefusal::new(c)));
        let id = params.id.as_str().to_owned();
        match &params.command {
            Command::SubmitTurn { expect, .. } => {
                if *expect != m.revision {
                    return refuse(CommandRefusalCode::Stale);
                }
                if m.turn.is_some() {
                    return refuse(CommandRefusalCode::Busy);
                }
                let turn = m.next_id;
                m.next_id += 1;
                m.turn = Some((turn, TurnStateName::Running));
                Self::emit(
                    &mut m,
                    Some(&id),
                    Event::TurnStarted(TurnStarted {
                        turn: EvTurnId::from_bits(turn),
                        origin: Origin::Owner,
                        from_steer: None,
                        input_digest: digest(),
                        content: None,
                    }),
                );
            }
            Command::SteerTurn { turn, .. } => {
                if m.turn != Some((turn.0, TurnStateName::Running)) {
                    return refuse(CommandRefusalCode::NoRunningTurn);
                }
                if !m.steerable {
                    return refuse(CommandRefusalCode::Unsupported);
                }
                if m.steer.is_some() {
                    m.second_steer_refused += 1;
                    return refuse(CommandRefusalCode::SteerPending);
                }
                let steer = m.next_id;
                m.next_id += 1;
                m.steer = Some(steer);
                Self::emit(
                    &mut m,
                    Some(&id),
                    Event::TurnSteer(TurnSteer {
                        steer: SteerId::from_bits(steer),
                        turn: EvTurnId::from_bits(turn.0),
                        origin: Origin::Owner,
                        content_digest: digest(),
                        content: None,
                    }),
                );
            }
            Command::CancelTurn { turn, .. } => {
                if m.turn.map(|(t, _)| t) != Some(turn.0) {
                    return Ok(CommandResult::NoEffect);
                }
                // A steer still pending when the turn ends was not written.
                if let Some(steer) = m.steer.take() {
                    Self::emit(
                        &mut m,
                        None,
                        Event::SteerNotDelivered(SteerRef {
                            steer: SteerId::from_bits(steer),
                            turn: EvTurnId::from_bits(turn.0),
                        }),
                    );
                }
                Self::end(&mut m, turn.0);
            }
            _ => {}
        }
        m.effects += 1;
        let receipt = Receipt {
            command: params.id.clone(),
            step: m.effects,
            admitted: Admitted::Applied,
        };
        m.admitted.insert(id, (canonical, receipt.clone()));
        if std::mem::take(&mut m.lose_next_answer) {
            return Err(CommandError::Gateway(GatewayCode::OutcomeUnknown));
        }
        Ok(CommandResult::Admitted { receipt })
    }

    fn read_session(&self, session: u64, after: After) -> Result<ReadResult, ReadError> {
        let m = self.m();
        assert_eq!(session, S);
        let events: Vec<LoggedEvent> = m
            .log
            .iter()
            .filter(|e| match after {
                After::Start => true,
                After::Cursor(c) => e.position > c,
                After::Head => false,
            })
            .cloned()
            .collect();
        let head = m
            .log
            .last()
            .map_or(Cursor::Start, |e| Cursor::At(e.position));
        Ok(ReadResult {
            events,
            next: head,
            head,
        })
    }
}

struct Rig {
    fake: Arc<Fake>,
    store: Arc<MemoryOutbox>,
    dir: tempfile::TempDir,
    engine: Engine,
    handle: Deliverer,
}

fn engine(
    fake: &Arc<Fake>,
    store: &Arc<MemoryOutbox>,
    dir: &std::path::Path,
    services: Option<HoldLink>,
) -> (Engine, Deliverer) {
    let diag: DiagnosticSink = Arc::new(|_| {});
    let (e, h, _rx) = Engine::new(
        Outbox::Memory(store.clone()),
        fake.clone(),
        HoldFile::new(Some(dir)),
        services,
        diag,
    );
    (e, h)
}

impl Rig {
    async fn new() -> Self {
        let fake = Fake::new();
        let store = Arc::new(MemoryOutbox::default());
        let dir = tempfile::tempdir().unwrap();
        let (mut engine, handle) = engine(&fake, &store, dir.path(), None);
        engine.start(engine.file.read().unwrap()).await;
        Self {
            fake,
            store,
            dir,
            engine,
            handle,
        }
    }

    /// The gateway restarts over the same store and file.
    async fn restart(&mut self) {
        self.restart_with(None).await;
    }

    /// The same, with this end of a channel to services, or none.
    async fn restart_with(&mut self, services: Option<HoldLink>) {
        let (mut engine, handle) = engine(&self.fake, &self.store, self.dir.path(), services);
        engine.start(engine.file.read().unwrap()).await;
        self.engine = engine;
        self.handle = handle;
    }

    async fn ask<T>(&mut self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, GatewayCode> {
        let (reply, rx) = oneshot::channel();
        self.engine.handle(make(reply)).await;
        rx.await.unwrap()
    }

    async fn post(&mut self, id: &str, text: &str) -> Result<Message, GatewayCode> {
        let (id, text) = (id.to_owned(), text.to_owned());
        self.ask(|reply| Request::Post {
            id,
            session: S,
            text,
            reply,
        })
        .await
    }

    async fn take_back(&mut self, id: &str) -> Result<Message, GatewayCode> {
        let id = id.to_owned();
        self.ask(|reply| Request::TakeBack { id, reply }).await
    }

    async fn send(&mut self, id: &str) -> Result<Message, GatewayCode> {
        let id = id.to_owned();
        self.ask(|reply| Request::Send { id, reply }).await
    }

    async fn stop(&mut self, id: &str, commands: Vec<CommandParams>) -> Result<Hold, GatewayCode> {
        let id = id.to_owned();
        self.ask(|reply| Request::Stop {
            id,
            session: S,
            commands,
            reply,
        })
        .await
    }

    /// The kernel's new events reach the deliverer.
    async fn events(&mut self) {
        let events = self.fake.new_events();
        self.engine.on_events(&events).await;
    }

    fn state(&self, id: &str) -> MessageState {
        self.engine
            .messages
            .get(id)
            .map(|m| m.state.clone())
            .or_else(|| self.store.message(id).unwrap().map(|m| m.state))
            .expect("a known message")
    }

    fn cancel(&self, id: &str) -> CommandParams {
        let turn = self.fake.m().turn.expect("a turn").0;
        CommandParams {
            id: id.parse().unwrap(),
            owner: "o".parse().unwrap(),
            generation: 1,
            command: Command::CancelTurn {
                session: SessionId(S),
                turn: TurnId(turn),
            },
        }
    }
}

fn sent(outcome: Outcome) -> MessageState {
    MessageState::Sent { outcome }
}

fn waiting(behind: Behind) -> MessageState {
    MessageState::Waiting { behind }
}

/// A turn is running: the owner's first message made it.
async fn running() -> Rig {
    let mut r = Rig::new().await;
    r.post("m1", "start").await.unwrap();
    r.events().await;
    assert_eq!(r.state("m1"), sent(Outcome::Turn));
    r
}

#[tokio::test]
async fn a_message_sent_again_with_its_id_is_delivered_once() {
    let mut r = Rig::new().await;
    let first = r.post("m1", "hello").await.unwrap();
    let again = r.post("m1", "hello").await.unwrap();
    assert_eq!(first.id, again.id);
    assert_eq!(r.fake.texts(), ["turn:hello"]);
    assert_eq!(
        r.fake.m().received.len(),
        1,
        "the second send reached nothing"
    );
    assert_eq!(
        r.post("m1", "other text").await.unwrap_err(),
        GatewayCode::IdReused
    );
}

#[tokio::test]
async fn a_message_written_while_the_kernel_is_away_goes_once_when_it_returns() {
    let mut r = Rig::new().await;
    r.fake.m().down = true;
    let m = r.post("m1", "hello").await.unwrap();
    assert_eq!(m.id, "m1");
    assert_eq!(
        r.state("m1"),
        waiting(Behind::Gateway {
            code: "kernel_unreachable".into()
        })
    );
    // The device's outbox sends it again; the gateway already has it.
    r.post("m1", "hello").await.unwrap();
    r.engine.on_tick().await;
    assert!(r.fake.m().received.is_empty());
    r.fake.m().down = false;
    r.engine.on_tick().await;
    r.engine.on_tick().await;
    assert_eq!(r.state("m1"), sent(Outcome::Turn));
    assert_eq!(r.fake.texts(), ["turn:hello"]);
}

#[tokio::test]
async fn a_lost_answer_is_asked_for_again_with_the_same_command() {
    let mut r = Rig::new().await;
    r.fake.m().lose_next_answer = true;
    r.post("m1", "hello").await.unwrap();
    assert_eq!(
        r.state("m1"),
        MessageState::Sending {
            lost: Some("outcome_unknown".into())
        }
    );
    r.engine.on_tick().await;
    assert_eq!(r.state("m1"), sent(Outcome::Turn));
    let received = r.fake.m().received.clone();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0], received[1], "the same command, the same ID");
    assert_eq!(r.fake.m().effects, 1, "one effect");
}

#[tokio::test]
async fn a_second_message_waits_for_the_first_steer_and_goes_when_it_is_read() {
    let mut r = running().await;
    r.post("m2", "steer one").await.unwrap();
    r.events().await;
    assert_eq!(r.state("m2"), MessageState::Steered);
    r.post("m3", "steer two").await.unwrap();
    assert_eq!(r.state("m3"), waiting(Behind::EarlierMessage));
    assert_eq!(r.fake.texts(), ["turn:start", "steer:steer one"]);
    r.fake.take_steer();
    r.events().await;
    assert_eq!(r.state("m2"), sent(Outcome::Taken));
    assert_eq!(r.state("m3"), MessageState::Steered);
    assert_eq!(
        r.fake.texts(),
        ["turn:start", "steer:steer one", "steer:steer two"]
    );
    assert_eq!(
        r.fake.m().second_steer_refused,
        0,
        "never two steers pending"
    );
}

#[tokio::test]
async fn a_steer_discarded_is_not_sent_again_and_the_next_message_goes() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    r.fake.discard_steer();
    r.events().await;
    assert_eq!(r.state("m2"), sent(Outcome::Discarded));
    assert_eq!(r.fake.texts(), ["turn:start", "steer:one", "steer:two"]);
}

#[tokio::test]
async fn a_steer_not_delivered_goes_as_the_next_turn_ahead_of_the_next_message() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    r.fake.end_turn_steer_not_delivered();
    r.events().await;
    // The same text, as the next turn; the second message then steers it.
    assert_eq!(r.state("m2"), sent(Outcome::Turn));
    r.events().await;
    assert_eq!(
        r.fake.texts(),
        ["turn:start", "steer:one", "turn:one", "steer:two"]
    );
    let attempt = r.store.message("m2").unwrap().unwrap().attempt.unwrap();
    assert_eq!(
        attempt.params.id.as_str(),
        "gw.m2.2",
        "a new command, a new ID"
    );
    assert_eq!(r.fake.m().second_steer_refused, 0);
}

#[tokio::test]
async fn the_turn_ending_lets_the_held_message_go() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    r.fake.end_turn_steer_became_turn();
    r.events().await;
    assert_eq!(r.state("m2"), sent(Outcome::BecameTurn));
    assert_eq!(r.state("m3"), MessageState::Steered);
    assert_eq!(r.fake.texts(), ["turn:start", "steer:one", "steer:two"]);
}

#[tokio::test]
async fn the_outcome_of_a_steer_is_found_after_a_restart() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    // Read while the gateway was down: the live feed never carried it.
    r.fake.take_steer();
    r.fake.new_events();
    r.restart().await;
    assert_eq!(r.state("m2"), sent(Outcome::Taken));
    assert_eq!(r.state("m3"), MessageState::Steered);
}

#[tokio::test]
async fn a_held_message_can_be_taken_back_and_one_handed_over_cannot() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    assert_eq!(
        r.take_back("m2").await.unwrap_err(),
        GatewayCode::NotWaiting
    );
    let back = r.take_back("m3").await.unwrap();
    assert_eq!(back.state, MessageState::TakenBack);
    assert_eq!(back.text, "two");
    r.fake.take_steer();
    r.events().await;
    assert_eq!(
        r.fake.texts(),
        ["turn:start", "steer:one"],
        "nothing more went"
    );
    assert_eq!(
        r.take_back("nope").await.unwrap_err(),
        GatewayCode::UnknownMessage
    );
}

#[tokio::test]
async fn a_take_back_already_carried_out_answers_the_same_again() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    let back = r.take_back("m3").await.unwrap();
    assert_eq!(back.state, MessageState::TakenBack);
    // Its answer was lost and the device asks again: the same message, not
    // a refusal, which would read as one being sent.
    let again = r.take_back("m3").await.unwrap();
    assert_eq!(again.state, MessageState::TakenBack);
    assert_eq!(again.rev, back.rev, "it was not taken back twice");
    // Over a restart, the store answers the same too.
    r.restart().await;
    assert_eq!(
        r.take_back("m3").await.unwrap().state,
        MessageState::TakenBack
    );
    r.fake.take_steer();
    r.events().await;
    assert_eq!(
        r.fake.texts(),
        ["turn:start", "steer:one"],
        "nothing more went"
    );
}

#[tokio::test]
async fn a_harness_that_takes_no_steer_gets_the_message_as_the_next_turn() {
    let mut r = running().await;
    r.fake.m().steerable = false;
    r.post("m2", "later").await.unwrap();
    assert_eq!(r.state("m2"), waiting(Behind::Turn));
    r.fake.end_turn();
    r.events().await;
    assert_eq!(r.state("m2"), sent(Outcome::Turn));
    assert_eq!(r.fake.texts(), ["turn:start", "turn:later"]);
}

#[tokio::test]
async fn a_refusal_only_the_owner_can_resolve_is_not_sent_again_by_itself() {
    let mut r = Rig::new().await;
    r.fake.m().refuse_next = Some(CommandRefusalCode::Budget);
    r.post("m1", "hello").await.unwrap();
    assert_eq!(
        r.state("m1"),
        MessageState::Refused {
            code: "budget".into()
        }
    );
    r.engine.on_tick().await;
    assert_eq!(r.fake.m().received.len(), 1);
    r.send("m1").await.unwrap();
    assert_eq!(r.state("m1"), sent(Outcome::Turn));
    assert_eq!(r.fake.texts(), ["turn:hello"]);
}

#[tokio::test]
async fn stop_keeps_back_waiting_messages_forwards_the_cancel_and_lifts_when_the_owner_writes() {
    let mut r = running().await;
    r.post("m2", "one").await.unwrap();
    r.events().await;
    r.post("m3", "two").await.unwrap();
    let cancel = r.cancel("stop-1");
    let hold = r.stop("stop-1", vec![cancel.clone()]).await.unwrap();
    assert!(hold.recorded);
    assert!(matches!(hold.commands[0].answer, StopAnswer::Result { .. }));
    assert_eq!(r.state("m3"), MessageState::Kept);
    assert_eq!(r.store.holds().len(), 1);
    // The cancel ended the turn before the steer was written: it would go
    // as the next turn, but the hold keeps it back.
    r.events().await;
    assert_eq!(r.state("m2"), MessageState::Kept);
    assert_eq!(r.fake.texts(), ["turn:start", "steer:one", "turn.cancel"]);
    // The same stop again sends nothing more.
    r.stop("stop-1", vec![cancel]).await.unwrap();
    assert_eq!(r.fake.m().received.len(), 3);
    // Writing lifts the hold; the kept message stays kept until sent.
    r.post("m4", "after").await.unwrap();
    assert!(r.store.holds().is_empty());
    assert_eq!(r.state("m4"), sent(Outcome::Turn));
    assert_eq!(r.state("m3"), MessageState::Kept);
    r.events().await;
    r.send("m3").await.unwrap();
    assert_eq!(r.state("m3"), MessageState::Steered);
}

#[tokio::test]
async fn with_the_database_down_a_stop_still_cancels_and_its_hold_outlives_a_restart() {
    let mut r = running().await;
    // A message waits behind someone else's pending steer.
    r.fake.m().steer = Some(999);
    r.post("m2", "waiting").await.unwrap();
    assert_eq!(r.state("m2"), waiting(Behind::PendingSteer));
    r.store.set_down(true);
    let hold = r.stop("stop-1", vec![r.cancel("stop-1")]).await.unwrap();
    assert!(!hold.recorded, "the stop says the hold is not recorded yet");
    assert!(matches!(hold.commands[0].answer, StopAnswer::Result { .. }));
    assert!(r.store.holds().is_empty());
    assert_eq!(r.engine.file.read().unwrap().len(), 1, "in the local file");
    // The gateway restarts while the database is still down.
    r.restart().await;
    assert!(r.engine.holds.contains_key(&S), "the hold is in force");
    // The database returns: the hold reaches the store before anything is
    // sent, and the waiting message is kept back, not sent.
    r.store.set_down(false);
    r.events().await;
    r.engine.on_tick().await;
    assert_eq!(r.store.holds().len(), 1);
    assert!(r.engine.file.read().unwrap().is_empty());
    assert_eq!(r.state("m2"), MessageState::Kept);
    assert_eq!(r.fake.texts(), ["turn:start", "turn.cancel"]);
}

#[tokio::test]
async fn a_stop_names_only_its_own_session_and_a_cancel_or_a_restart() {
    let mut r = running().await;
    let mut other = r.cancel("x1");
    other.command = Command::CancelTurn {
        session: SessionId(8),
        turn: TurnId(1),
    };
    assert_eq!(
        r.stop("x1", vec![other]).await.unwrap_err(),
        GatewayCode::BadRequest
    );
    let mut submit = r.cancel("x2");
    submit.command = Command::SubmitTurn {
        session: SessionId(S),
        expect: 1,
        prompt: "no".into(),
        start: None,
        seed: None,
        operation: None,
        expect_policy: None,
    };
    assert_eq!(
        r.stop("x2", vec![submit]).await.unwrap_err(),
        GatewayCode::BadRequest
    );
    assert!(r.engine.holds.is_empty());
}

#[tokio::test]
async fn a_command_lost_before_a_stop_is_kept_and_sent_again_only_by_the_owner() {
    let mut r = Rig::new().await;
    // The submit never reaches the kernel, and its answer is unknown.
    r.fake.m().drop_next = true;
    r.post("m1", "before").await.unwrap();
    assert!(matches!(r.state("m1"), MessageState::Sending { .. }));
    r.stop("s1", vec![]).await.unwrap();
    assert_eq!(r.state("m1"), MessageState::Kept);
    assert!(r.engine.messages["m1"].unsettled);
    // The owner writes: the hold lifts, the new message goes, and the
    // stopped one is not sent again by itself.
    r.post("m2", "after").await.unwrap();
    r.events().await;
    r.engine.on_tick().await;
    assert_eq!(r.state("m1"), MessageState::Kept);
    assert_eq!(r.fake.texts(), ["turn:after"]);
    // It may have been admitted, so it cannot be taken back.
    assert_eq!(
        r.take_back("m1").await.unwrap_err(),
        GatewayCode::NotWaiting
    );
    assert_eq!(r.state("m1"), MessageState::Kept);
    // The owner sends it: the same command goes first.
    let before = r.fake.m().received.len();
    r.send("m1").await.unwrap();
    let again = r.fake.m().received[before].clone();
    assert_eq!(
        again.id.as_str(),
        "gw.m1.1",
        "the same command, the same ID"
    );
    assert_ne!(r.state("m1"), MessageState::Kept);
}

#[tokio::test]
async fn a_command_admitted_before_a_stop_is_settled_from_the_log() {
    let mut r = Rig::new().await;
    // Admitted, but its answer was lost.
    r.fake.m().lose_next_answer = true;
    r.post("m1", "before").await.unwrap();
    r.stop("s1", vec![]).await.unwrap();
    assert_eq!(r.state("m1"), MessageState::Kept);
    r.events().await;
    assert_eq!(r.state("m1"), sent(Outcome::Turn));
    assert_eq!(r.fake.texts(), ["turn:before"]);
}

#[tokio::test]
async fn a_stop_sent_again_after_its_hold_lifted_is_answered_from_its_record() {
    let mut r = running().await;
    let cancel = r.cancel("s1");
    r.stop("s1", vec![cancel.clone()]).await.unwrap();
    r.events().await;
    r.post("m2", "after").await.unwrap();
    assert!(r.engine.holds.is_empty(), "writing lifted the hold");
    let received = r.fake.m().received.len();
    let again = r.stop("s1", vec![cancel.clone()]).await.unwrap();
    assert_eq!(again.stop, "s1");
    assert!(r.engine.holds.is_empty(), "no hold is placed again");
    assert_eq!(r.fake.m().received.len(), received, "nothing is forwarded");
    // A newer stop's hold is not replaced by a resent older one.
    r.events().await;
    let newer = r.cancel("s2");
    r.stop("s2", vec![newer]).await.unwrap();
    r.stop("s1", vec![cancel]).await.unwrap();
    assert_eq!(r.engine.holds[&S].stop, "s2");
}

/// The clock is paused, so it moves only when everything waits on a timer:
/// the limit counts the store's deadlines, not the machine's speed. A stop
/// that waits on the store past its deadline fails here and does not hang.
#[tokio::test(start_paused = true)]
async fn a_stalled_database_does_not_hold_up_a_stop() {
    let mut r = running().await;
    r.store.set_hung(true);
    let cancel = r.cancel("s1");
    let limit = crate::outbox::STORE_DEADLINE * 5;
    let hold = tokio::time::timeout(limit, r.stop("s1", vec![cancel]))
        .await
        .expect("the stop is bounded by the store's deadline")
        .unwrap();
    assert!(matches!(hold.commands[0].answer, StopAnswer::Result { .. }));
    assert!(!hold.recorded);
    assert_eq!(r.engine.file.read().unwrap().len(), 1, "in the local file");
    assert_eq!(r.fake.texts(), ["turn:start", "turn.cancel"]);
}

#[tokio::test]
async fn a_device_command_may_not_use_the_gateways_prefix() {
    let mut r = running().await;
    let cancel = r.cancel("gw.x.1");
    assert_eq!(
        r.stop("s1", vec![cancel]).await.unwrap_err(),
        GatewayCode::BadRequest
    );
    assert!(r.engine.holds.is_empty());
}

#[tokio::test]
async fn an_unreadable_hold_file_stops_the_gateway_from_starting() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("holds.json"), b"not json").unwrap();
    let diag: DiagnosticSink = Arc::new(|_| {});
    let kernel = Kernel::new(
        Arc::new(|| Err(std::io::Error::other("no kernel in this test"))),
        "credential".into(),
        diag.clone(),
    );
    let started = spawn(
        Outbox::Memory(Arc::default()),
        kernel,
        HoldFile::new(Some(dir.path())),
        None,
        diag,
        Duration::from_millis(50),
    );
    assert!(started.unwrap_err().contains("hold file"));
    assert_eq!(
        std::fs::read(dir.path().join("holds.json")).unwrap(),
        b"not json",
        "the file is left as it was"
    );
}

/// The clock is paused, so the days pass at once and the timer runs as it
/// does in a gateway that is never restarted.
#[tokio::test(start_paused = true)]
async fn what_is_finished_goes_a_week_later_while_the_gateway_runs() {
    let mut r = running().await;
    r.stop("s1", vec![]).await.unwrap();
    // Writing lifts that hold. This steer has no outcome in this test.
    r.post("m2", "not finished").await.unwrap();
    assert_eq!(r.state("m2"), MessageState::Steered);
    r.stop("s2", vec![]).await.unwrap();
    let Rig {
        store,
        engine,
        dir: _dir,
        ..
    } = r;
    let (_requests, requests) = mpsc::channel(1);
    let (_live, live) = broadcast::channel(1);
    tokio::spawn(engine.run(vec![], requests, live, PRUNE_EVERY / 4));
    let message = |id| store.message(id).unwrap().is_some();
    let stop = |id| store.stop(id).unwrap().is_some();

    let week = Duration::from_secs(7 * 86_400);
    tokio::time::sleep(week - PRUNE_EVERY / 2).await;
    assert!(message("m1") && stop("s1"), "not a week old yet");
    // The store is away when they are due to go: they go when it is back.
    store.set_down(true);
    tokio::time::sleep(PRUNE_EVERY * 2).await;
    store.set_down(false);
    assert!(message("m1") && stop("s1"));
    tokio::time::sleep(PRUNE_EVERY * 2).await;
    assert!(!message("m1") && !stop("s1"));
    assert!(message("m2"), "it is not finished");
    assert!(stop("s2"), "its hold is in force");
}

// ----- A stop and services (slice 18) -----

/// How long a stop waits for services in these tests, whose clock is paused:
/// it moves only when everything waits on a timer.
const CONFIRM: Duration = Duration::from_secs(2);

/// A session whose turn runs, and a gateway that has services.
async fn running_with_services() -> (Rig, HoldsEnd) {
    let mut r = running().await;
    let (link, services) = hold_link(CONFIRM);
    r.restart_with(Some(link)).await;
    (r, services)
}

/// The holds published since the last call, by session: whether each says
/// that services have not confirmed it.
fn published(updates: &mut broadcast::Receiver<Update>) -> Vec<(u64, bool)> {
    std::iter::from_fn(|| updates.try_recv().ok())
        .filter_map(|u| match u {
            Update::Hold { session, hold } => Some((session, hold?.unconfirmed)),
            Update::Message(_) => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_stops_commands_go_once_services_have_confirmed_its_hold() {
    let (mut r, mut services) = running_with_services().await;
    assert!(services.passed_on(&[]).await, "no hold, and that is all");
    services.connected(true);
    let mut updates = r.handle.updates();
    let fake = r.fake.clone();
    let confirms = tokio::spawn(async move {
        services.passed_on(&[S]).await;
        tokio::time::sleep(CONFIRM / 2).await;
        assert_eq!(fake.texts(), ["turn:start"], "nothing has gone yet");
        services.confirm();
    });
    let hold = r.stop("s1", vec![r.cancel("s1")]).await.unwrap();
    confirms.await.unwrap();
    assert!(hold.recorded && !hold.unconfirmed);
    assert!(matches!(hold.commands[0].answer, StopAnswer::Result { .. }));
    assert_eq!(r.fake.texts(), ["turn:start", "turn.cancel"]);
    // It never said that anything was missing.
    let told = published(&mut updates);
    assert!(
        !told.is_empty() && told.iter().all(|h| *h == (S, false)),
        "{told:?}"
    );
    assert!(!r.store.holds()[0].unconfirmed);
}

#[tokio::test(start_paused = true)]
async fn a_stop_goes_ahead_without_services_and_says_so_until_they_confirm() {
    let (mut r, services) = running_with_services().await;
    services.connected(true);
    let mut updates = r.handle.updates();
    let began = tokio::time::Instant::now();
    let hold = r.stop("s1", vec![r.cancel("s1")]).await.unwrap();
    let waited = began.elapsed();
    assert!(waited >= CONFIRM && waited < CONFIRM * 2, "{waited:?}");
    assert!(hold.recorded && hold.unconfirmed);
    assert_eq!(r.fake.texts(), ["turn:start", "turn.cancel"], "it went");
    // The next stop finds that they do not answer, and does not wait again:
    // stopping every agent does not take that long for each.
    let stop = |id: &str, session| {
        let (id, commands) = (id.to_owned(), vec![]);
        move |reply| Request::Stop {
            id,
            session,
            commands,
            reply,
        }
    };
    let began = tokio::time::Instant::now();
    assert!(r.ask(stop("s2", 8)).await.unwrap().unconfirmed);
    assert_eq!(began.elapsed(), Duration::ZERO);
    let told = published(&mut updates);
    assert!(
        told.contains(&(S, true)) && told.contains(&(8, true)),
        "{told:?}"
    );
    assert!(r.store.holds().iter().all(|h| h.unconfirmed));

    // Services confirm both later. Nothing else was missing.
    services.confirm();
    confirmation(&mut r.engine.services).await;
    r.engine.on_confirmed().await;
    assert_eq!(published(&mut updates), [(S, false), (8, false)]);
    assert!(r.store.holds().iter().all(|h| !h.unconfirmed));
    // They answer again, so the next stop waits for them.
    let began = tokio::time::Instant::now();
    assert!(r.ask(stop("s3", 9)).await.unwrap().unconfirmed);
    assert!(began.elapsed() >= CONFIRM);
}

#[tokio::test(start_paused = true)]
async fn a_stop_does_not_wait_for_services_that_are_not_connected() {
    let (mut r, _services) = running_with_services().await;
    let began = tokio::time::Instant::now();
    let hold = r.stop("s1", vec![r.cancel("s1")]).await.unwrap();
    assert!(hold.unconfirmed);
    assert_eq!(began.elapsed(), Duration::ZERO);
    assert_eq!(r.fake.texts(), ["turn:start", "turn.cancel"]);
    // The gateway starts again: it still says so, and passes the hold on.
    let (link, mut services) = hold_link(CONFIRM);
    r.restart_with(Some(link)).await;
    assert!(services.passed_on(&[S]).await);
    assert!(r.engine.holds[&S].unconfirmed);
    services.confirm();
    r.engine.on_confirmed().await;
    assert!(!r.engine.holds[&S].unconfirmed);
}

#[tokio::test]
async fn without_services_no_stop_waits_for_their_word() {
    let (mut r, _services) = running_with_services().await;
    r.stop("s1", vec![r.cancel("s1")]).await.unwrap();
    // Services are taken out of the gateway's configuration: nobody is left
    // to confirm the hold, and nothing is handed over that it must keep back.
    r.restart().await;
    assert!(!r.engine.holds[&S].unconfirmed);
    let again = r.stop("s2", vec![]).await.unwrap();
    assert!(!again.unconfirmed);
}

/// Services are told that they know every hold only once each is in the
/// store and the store has been read.
#[tokio::test]
async fn a_hold_the_database_has_not_taken_is_passed_on_as_not_yet_all() {
    let (mut r, mut services) = running_with_services().await;
    r.store.set_down(true);
    let hold = r.stop("s1", vec![r.cancel("s1")]).await.unwrap();
    assert!(!hold.recorded);
    assert!(!services.passed_on(&[S]).await);
    let (link, mut services) = hold_link(CONFIRM);
    r.restart_with(Some(link)).await;
    assert!(!services.passed_on(&[S]).await, "from the local file");
    r.store.set_down(false);
    r.engine.on_tick().await;
    r.engine.pass_on_holds();
    assert!(services.passed_on(&[S]).await);
}
