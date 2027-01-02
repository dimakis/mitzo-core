//! What sends the inbox's rows (application spec, section 9, slice 18),
//! against a kernel that keeps the real one's rules for a turn and a steer:
//! the revision, the turn and the instance a command names, one answer for one
//! command ID, and a log that runs ahead of what is forwarded. The gateway's
//! channel is the real one, and the test speaks for the gateway.
//!
//! Most of these run on a paused clock, which moves only when nothing is left
//! to do. So an hour of it shows that nothing more would have happened.

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc;

use mitzo_client_events::event::SteerBecameTurn;
use mitzo_client_events::ids::{CommandId, Origin, SteerId, TurnId as EvTurnId};
use mitzo_client_transport::ids::{GeneralId, TurnId};
use mitzo_client_transport::state::{TurnStateName, TurnView};
use mitzo_client_transport::wire::Command;
use tokio::sync::watch;
use tokio::task::JoinSet;

use super::attempts::{Rule, SESSION, from, id, name, receipt_of, senders, steer};
use super::channel::{
    Log, Rig, Wire, cursor, ended, holds, open, opened, opening, started, steered, stripped,
};
use super::*;
use crate::channel::Pass;
use crate::channel::wire::{SessionNow, ToGateway, ToServices};
use crate::inbox::attempts::{Attempt, AttemptState, Checks, HandedOver, Senders, Verdict};
use crate::inbox::deliver::{Deliverer, Port};
use crate::inbox::{HandOver, InputKind, State};
use crate::provider::now;
use CommandRefusalCode as Code;

/// What the kernel does with the next command, if not what its rules say.
enum Act {
    /// It refuses it, whatever its state is.
    Refuse(Code),
    /// The connection ends before it has the command.
    LoseTheCommand,
    /// The connection ends before the answer is there.
    LoseTheAnswer,
}

/// The kernel, with session 7 alone.
struct Kernel {
    senders: watch::Sender<Senders>,
    log: Log,
    state: Mutex<KernelState>,
}

struct KernelState {
    now: SessionNow,
    /// Every command that was handed to it, also the lost ones.
    got: Vec<CommandParams>,
    /// When the last of them came, by the time of day.
    got_at: u64,
    admitted: BTreeMap<GeneralId, CommandParams>,
    acts: VecDeque<Act>,
    /// The next command waits for this before anything else.
    until: Option<mpsc::Receiver<()>>,
    /// What the gateway has not forwarded.
    events: Vec<LoggedEvent>,
    /// The next ID for a turn or a steer.
    next: u128,
}

impl KernelState {
    /// One step of the kernel's.
    fn step(&mut self, log: &Log, command: Option<&GeneralId>, events: Vec<Event>) {
        let mut events = log.step(events);
        for e in &mut events {
            e.command_id = command.map(|c| CommandId::new(c.as_str()).expect("an ID"));
            self.now.revision = e.session_revision.expect("a revision");
        }
        self.events.extend(events);
    }

    fn rules(&mut self, log: &Log, params: &CommandParams) -> Result<CommandResult, Code> {
        let receipt = receipt_of(params.id.as_str());
        if let Some(before) = self.admitted.get(&params.id) {
            return if before == params {
                Ok(CommandResult::Duplicate { receipt })
            } else {
                Err(Code::Mismatch)
            };
        }
        let id = self.next;
        let ours = Origin::Service(name("mitzo"));
        let running = self.now.turn.as_ref().map(|t| t.turn);
        match &params.command {
            Command::SubmitTurn { expect, .. } if *expect != self.now.revision => {
                return Err(Code::Stale);
            }
            Command::SubmitTurn { .. } if running.is_some() => return Err(Code::Busy),
            Command::SubmitTurn { .. } => {
                self.now.turn = turn(id);
                let events = vec![from(ours, started(id))];
                self.step(log, Some(&params.id), events);
            }
            Command::SteerTurn { turn, .. } if running != Some(*turn) => {
                return Err(Code::NoRunningTurn);
            }
            Command::SteerTurn { .. } if self.now.steer_pending => return Err(Code::SteerPending),
            Command::SteerTurn { .. } => {
                self.now.steer_pending = true;
                self.step(log, Some(&params.id), vec![steer(id)]);
            }
            other => panic!("{other:?}"),
        }
        self.next += 1;
        self.admitted.insert(params.id.clone(), params.clone());
        Ok(CommandResult::Admitted { receipt })
    }
}

fn turn(n: u128) -> Option<TurnView> {
    Some(TurnView {
        turn: TurnId(n),
        state: TurnStateName::Running,
    })
}

impl Kernel {
    fn new() -> Arc<Self> {
        let log = Log::new();
        let revision = log.step(vec![opening(1), opened(1)])[0].session_revision;
        Arc::new(Kernel {
            senders: watch::Sender::new(Senders::default()),
            log,
            state: Mutex::new(KernelState {
                now: SessionNow {
                    revision: revision.expect("a revision"),
                    ..open(7)
                },
                got: Vec::new(),
                got_at: 0,
                admitted: BTreeMap::new(),
                acts: VecDeque::new(),
                until: None,
                events: Vec::new(),
                next: 100,
            }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, KernelState> {
        self.state.lock().expect("the kernel")
    }

    /// Services are connected to it, or are again.
    fn connects(&self) {
        self.senders.send_replace(senders(1));
    }

    fn will(&self, act: Act) {
        self.state().acts.push_back(act);
    }

    fn got(&self) -> Vec<CommandParams> {
        self.state().got.clone()
    }

    /// The owner's turn starts.
    fn starts(&self, n: u128) {
        let mut state = self.state();
        state.now.turn = turn(n);
        state.step(&self.log, None, vec![started(n)]);
    }

    /// The turn that runs ends, and `next` starts in the same step if there is
    /// one: the kernel makes it of a steer that was not read.
    fn ends_with(&self, next: Option<u128>) {
        let mut state = self.state();
        let n = state.now.turn.take().expect("a turn").turn.0;
        let mut events = vec![ended(n)];
        if let Some(next) = next {
            let became = Event::SteerBecameTurn(SteerBecameTurn {
                steer: SteerId::from_bits(next),
                turn: EvTurnId::from_bits(n),
                new_turn: EvTurnId::from_bits(next),
            });
            events.splice(0..0, [became]);
            events.push(started(next));
            state.now.turn = turn(next);
        }
        state.now.steer_pending = false;
        state.step(&self.log, None, events);
    }

    /// The steer `n` was read by the turn it went into.
    fn steer_is_taken(&self, n: u128) {
        let mut state = self.state();
        state.now.steer_pending = false;
        let taken = Event::SteerTaken(steered(n, 5));
        state.step(&self.log, None, vec![taken]);
    }

    fn ends(&self) {
        self.ends_with(None);
    }

    /// Something happens in session 8.
    fn elsewhere(&self, events: Vec<Event>) {
        let events = self.log.step_of(8, events);
        self.state().events.extend(events);
    }
}

impl Port for Kernel {
    fn senders(&self) -> watch::Receiver<Senders> {
        self.senders.subscribe()
    }

    fn command(&self, params: &CommandParams) -> Result<Result<CommandResult, Code>, String> {
        let until = {
            let mut state = self.state();
            state.got.push(params.clone());
            state.got_at = now();
            state.until.take()
        };
        if let Some(until) = until {
            until.recv().expect("the test lets it go on");
        }
        let mut state = self.state();
        let act = state.acts.pop_front();
        if let Some(Act::Refuse(code)) = act {
            return Ok(Err(code));
        }
        let answer = match act {
            Some(Act::LoseTheCommand) => None,
            Some(Act::LoseTheAnswer) => {
                state
                    .rules(&self.log, params)
                    .expect("admitted, and not told");
                None
            }
            _ => Some(state.rules(&self.log, params)),
        };
        answer.ok_or_else(|| {
            self.senders.send_replace(Senders::default());
            "the connection ended".into()
        })
    }
}

/// Services, with the kernel and the gateway.
struct World {
    rig: Rig,
    kernel: Arc<Kernel>,
    gateway: Option<Wire>,
    /// Where the gateway's feed is.
    at: Cursor,
    checks: Checks,
    running: JoinSet<()>,
}

impl World {
    /// Nothing runs and nothing is connected, and session 7 is known.
    async fn new(store: Store) -> Self {
        let world = World {
            rig: Rig::over(store),
            kernel: Kernel::new(),
            gateway: None,
            at: cursor(1),
            checks: Checks::default(),
            running: JoinSet::new(),
        };
        let now = world.kernel.state().now.clone();
        let set = world.store().set_sessions(&[now], cursor(1)).await;
        set.expect("the store answers");
        let made = world
            .store()
            .inbox_group(&name("rooms"), &id("group"))
            .await;
        made.expect("the store answers");
        world
    }

    /// Everything runs and is connected.
    async fn up(store: Store) -> Self {
        let mut world = Self::new(store).await;
        world.kernel.connects();
        world.runs();
        world.gateway_connects(&[]).await;
        world
    }

    fn store(&self) -> &Store {
        &self.rig.store
    }

    /// Starts the deliverer.
    fn runs(&mut self) {
        let diags = Arc::clone(&self.rig.diags);
        let deliverer = Deliverer::new(
            self.store().clone(),
            self.rig.channel.clone(),
            Arc::clone(&self.kernel) as Arc<dyn Port>,
            self.checks.clone(),
            Timing::test(),
            Arc::new(move |d| diags.lock().expect("diagnostics").push(d)),
        );
        self.running.spawn(deliverer.run());
    }

    /// The services process is gone, wherever it was, and another is started.
    async fn dies_and_runs_again(&mut self) {
        self.running.shutdown().await;
        self.gateway_goes().await;
        self.kernel.connects();
        self.runs();
        self.gateway_connects(&[]).await;
    }

    /// The gateway sends every session's state as it is now, and the sessions
    /// the owner holds.
    async fn gateway_connects(&mut self, holds: &[u64]) {
        let now = {
            let mut state = self.kernel.state();
            state.events.clear();
            state.now.clone()
        };
        self.gateway = Some(self.rig.exchanged(vec![now], holds).await);
        self.at = cursor(1);
    }

    async fn gateway_goes(&mut self) {
        self.gateway = None;
        self.rig.until(|s| !s.connected).await;
    }

    fn gateway(&mut self) -> &mut Wire {
        self.gateway.as_mut().expect("the gateway")
    }

    /// The gateway forwards what the kernel has logged, in one batch.
    async fn forwards(&mut self) {
        let events = stripped(&std::mem::take(&mut self.kernel.state().events));
        let next = Cursor::At(events.last().expect("an event").position);
        let after = std::mem::replace(&mut self.at, next);
        let message = ToServices::Events {
            after,
            events,
            next,
        };
        let applied = self.gateway().ask(&message).await;
        assert_eq!(applied, Some(ToGateway::Applied { cursor: next }));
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

    fn steerable(key: &str) -> HandOver {
        HandOver {
            may_steer: true,
            ..Self::given(key)
        }
    }

    async fn hands_over(&self, given: HandOver) {
        let row = self
            .store()
            .hand_over(&self.rig.channel, &name("rooms"), &given)
            .await;
        row.expect("the store answers").expect("accepted");
    }

    async fn state(&self, key: &str) -> State {
        let row = self.store().inbox_row(&name("rooms"), &id(key)).await;
        row.expect("the store answers").expect("a row").state
    }

    async fn attempts(&self, key: &str) -> Vec<Attempt> {
        let attempts = self.store().inbox_attempts(&name("rooms"), &id(key)).await;
        attempts.expect("the store answers")
    }

    /// Waits until the row of `key` was delivered like this.
    async fn is_delivered(&self, key: &str, kind: InputKind) {
        for _ in 0..500 {
            if let State::Delivered(input) = self.state(key).await {
                assert_eq!(input.kind, kind, "{key}");
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{key} is {:?}", self.state(key).await);
    }

    /// Waits until the kernel was handed `n` commands.
    async fn sent(&self, n: usize) {
        for _ in 0..500 {
            if self.kernel.got().len() == n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{n} are not {:?}", self.kernel.got());
    }

    /// The owner holds the session while the kernel has a command, until
    /// `go_on`. He is told so once the kernel has answered, and not before.
    async fn a_hold_waits_for_the_answer(&mut self, go_on: mpsc::Sender<()>) {
        self.gateway().say(&holds(2, &[7])).await;
        let early = tokio::time::timeout(
            Duration::from_millis(100),
            self.gateway().read.get_mut().readable(),
        );
        assert!(early.await.is_err(), "confirmed while a command was going");
        go_on.send(()).expect("the kernel waits");
        let confirmed = self.gateway().hears().await;
        assert_eq!(confirmed, Some(ToGateway::HoldsApplied { n: 2 }));
    }

    /// Lets an hour pass, on a paused clock. The kernel was handed `n`
    /// commands by the end of it.
    async fn after_an_hour_was_sent(&self, n: usize) {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        let got = self.kernel.got();
        assert_eq!(got.len(), n, "{got:?}");
    }
}

/// A row goes when it is handed over, and one behind a turn goes when that has
/// ended. A turn that the kernel makes of a leftover steer is another to wait
/// for, though the one before it ended. While nothing changes, nothing is sent.
#[tokio::test(start_paused = true)]
async fn a_row_goes_as_soon_as_the_session_is_free() {
    let mut world = World::up(Store::memory()).await;
    world.hands_over(World::given("first")).await;
    world.is_delivered("first", InputKind::Turn).await;
    world.hands_over(World::given("second")).await;
    // Nothing of the first one's turn was forwarded yet, so this one is
    // refused, and waits for that.
    world.after_an_hour_was_sent(2).await;
    world.forwards().await;
    world.after_an_hour_was_sent(2).await;
    world.kernel.ends_with(Some(6));
    world.forwards().await;
    world.after_an_hour_was_sent(2).await;
    assert_eq!(world.state("second").await, State::Pending);
    world.kernel.ends();
    world.forwards().await;
    world.is_delivered("second", InputKind::Turn).await;
    world.after_an_hour_was_sent(3).await;
    // Each attempt was a command with an ID of its own.
    let ids: BTreeSet<GeneralId> = world.kernel.got().into_iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), 3);
    assert!(world.rig.codes().is_empty(), "{:?}", world.rig.codes());
}

/// Every refusal that leaves the row waiting: nothing goes again by itself,
/// and the session's next event brings a new command. So does the creator's
/// request.
#[tokio::test(start_paused = true)]
async fn a_refusal_that_waits_goes_again_when_something_happens() {
    for code in [
        Code::Stale,
        Code::Busy,
        Code::NoRunningTurn,
        Code::SteerPending,
        Code::Unavailable,
        Code::OutcomeUnknown,
        Code::Capacity,
        Code::Reservation,
        Code::SelfTest,
        Code::IdentifierUnavailable,
    ] {
        for asks in [false, true] {
            let mut world = World::up(Store::memory()).await;
            world.kernel.will(Act::Refuse(code));
            world.hands_over(World::given("k")).await;
            world.after_an_hour_was_sent(1).await;
            assert_eq!(world.state("k").await, State::Pending, "{code:?}");
            if asks {
                world.rig.channel.look_at(SESSION);
            } else {
                // The owner's turn came and went, in one batch.
                world.kernel.starts(5);
                world.kernel.ends();
                world.forwards().await;
            }
            world.is_delivered("k", InputKind::Turn).await;
            let got = world.kernel.got();
            assert_eq!(got.len(), 2);
            assert_ne!(got[0].id, got[1].id);
            let refused = AttemptState::Refused(code.code().into());
            assert_eq!(world.attempts("k").await[0].state, refused);
        }
    }
}

/// Every refusal that does not: the row says the kernel's reason, and what is
/// behind it goes at once, though nothing happens in the session.
#[tokio::test(start_paused = true)]
async fn a_final_refusal_does_not_hold_up_the_next_row() {
    for code in [
        Code::Budget,
        Code::Forbidden,
        Code::Closed,
        Code::Limit,
        Code::Unsupported,
        Code::Mismatch,
        Code::Invalid,
        Code::Revoked,
        Code::HarnessNotAdmitted,
        Code::AccountMissing,
        Code::AccountExpired,
        Code::AccountKindNotAllowed,
        Code::ModelNotAllowed,
        Code::Markers,
        Code::NotApproved,
        Code::NotUnavailable,
    ] {
        let mut world = World::new(Store::memory()).await;
        world.kernel.connects();
        world.hands_over(World::given("refused")).await;
        world.hands_over(World::given("next")).await;
        world.kernel.will(Act::Refuse(code));
        world.runs();
        world.gateway_connects(&[]).await;
        world.is_delivered("next", InputKind::Turn).await;
        world.after_an_hour_was_sent(2).await;
        let why = State::Refused(code.code().into());
        assert_eq!(world.state("refused").await, why);
    }
}

/// A steer goes into the running turn while none is pending there. One that
/// has its outcome in the same batch as its start leaves the session's state as
/// it was, and the next goes all the same.
#[tokio::test(start_paused = true)]
async fn a_steer_goes_into_the_turn_after_the_one_before_it() {
    let mut world = World::up(Store::memory()).await;
    world.kernel.starts(5);
    world.forwards().await;
    world.hands_over(World::steerable("first")).await;
    world.is_delivered("first", InputKind::Steer).await;
    world.hands_over(World::steerable("second")).await;
    // One more, for which the kernel said that the first is still pending.
    world.after_an_hour_was_sent(2).await;
    assert_eq!(world.state("second").await, State::Pending);
    world.kernel.steer_is_taken(100);
    world.forwards().await;
    world.is_delivered("second", InputKind::Steer).await;
    world.after_an_hour_was_sent(3).await;
}

/// A turn that cannot take a steer is not asked again, whatever happens in it.
/// The row goes as a turn once that one has ended.
#[tokio::test(start_paused = true)]
async fn a_steer_that_a_turn_does_not_take_waits_for_its_end() {
    for code in [Code::Unsupported, Code::Limit] {
        let mut world = World::up(Store::memory()).await;
        world.kernel.starts(5);
        world.forwards().await;
        world.kernel.will(Act::Refuse(code));
        world.hands_over(World::steerable("k")).await;
        world.after_an_hour_was_sent(1).await;
        world.kernel.steer_is_taken(99);
        world.forwards().await;
        world.after_an_hour_was_sent(1).await;
        world.kernel.ends();
        world.forwards().await;
        world.is_delivered("k", InputKind::Turn).await;
        world.after_an_hour_was_sent(2).await;
    }
}

/// A command whose answer was lost goes again when there is a connection, and
/// not before. It is the same one, and gets the receipt it had. What is behind
/// it goes at once if the session has moved on meanwhile.
#[tokio::test(start_paused = true)]
async fn a_lost_answer_is_asked_for_on_the_next_connection() {
    for lost in [Act::LoseTheCommand, Act::LoseTheAnswer] {
        let arrived = matches!(lost, Act::LoseTheAnswer);
        let mut world = World::up(Store::memory()).await;
        world.kernel.will(lost);
        world.hands_over(World::given("k")).await;
        world.hands_over(World::given("next")).await;
        world.after_an_hour_was_sent(1).await;
        assert_eq!(world.state("k").await, State::Unanswered);
        assert_eq!(world.rig.codes(), ["answer_lost"]);
        if arrived {
            // Its turn is over, and the gateway sends only the state now.
            world.kernel.ends();
            world.gateway_goes().await;
            world.gateway_connects(&[]).await;
            world.after_an_hour_was_sent(1).await;
        }
        world.kernel.connects();
        world.is_delivered("k", InputKind::Turn).await;
        if arrived {
            world.is_delivered("next", InputKind::Turn).await;
        }
        let got = world.kernel.got();
        assert_eq!(got[0], got[1]);
        assert_eq!(world.attempts("k").await.len(), 1);
        assert_eq!(
            world.kernel.state().admitted.len(),
            1 + usize::from(arrived)
        );
    }
}

/// A kernel that could not write cannot say what it wrote. Nobody asks it
/// again before it has been started again.
#[tokio::test(start_paused = true)]
async fn a_kernel_that_could_not_write_is_asked_after_its_next_start() {
    let world = World::up(Store::memory()).await;
    world.kernel.will(Act::Refuse(Code::StorageFailed));
    world.hands_over(World::given("k")).await;
    world.after_an_hour_was_sent(1).await;
    assert_eq!(world.state("k").await, State::Unanswered);
    world.kernel.connects();
    world.is_delivered("k", InputKind::Turn).await;
    let got = world.kernel.got();
    assert_eq!(got[0], got[1]);
}

/// Where the process dies.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Dies {
    /// The attempt is stored, and was not handed over.
    Stored,
    /// It is recorded as handed over, and did not leave.
    HandedOver,
    /// It has left. The kernel admits it after the process is gone.
    Sent,
    /// The kernel admitted it, and the answer was not recorded.
    Admitted,
    /// All of it is recorded.
    Answered,
}

/// The process dies at each step of a delivery. The kernel admits one command
/// for the row, once, and the row is delivered. What had left goes again
/// exactly as it was.
pub(super) async fn a_row_goes_once_wherever_the_process_dies(store: Store) {
    let mut world = World::new(store).await;
    world.kernel.connects();
    world.gateway_connects(&[]).await;
    let (senders, checks) = (senders(1), Checks::default());
    for dies in [
        Dies::Stored,
        Dies::HandedOver,
        Dies::Sent,
        Dies::Admitted,
        Dies::Answered,
    ] {
        let key = format!("{dies:?}");
        let before = world.kernel.got().len();
        match dies {
            Dies::Stored | Dies::HandedOver => {
                world.running.shutdown().await;
                world.hands_over(World::given(&key)).await;
                let next = world
                    .store()
                    .attempt_next(SESSION, 1, &senders, &checks)
                    .await;
                let next = next.expect("the store answers").expect("an attempt");
                if dies == Dies::HandedOver {
                    let pass = Pass::with_holds(&[]);
                    let handed = world
                        .store()
                        .attempt_hand_over(&next, &pass, &senders, &checks)
                        .await;
                    assert!(matches!(handed, Ok(HandedOver::Send(_))));
                }
            }
            Dies::Sent => {
                let (go_on, until) = mpsc::channel();
                world.kernel.state().until = Some(until);
                world.hands_over(World::given(&key)).await;
                world.sent(before + 1).await;
                world.running.shutdown().await;
                go_on.send(()).expect("the kernel waits");
                let kernel = Arc::clone(&world.kernel);
                wait_until("the kernel has it", || {
                    let state = kernel.state();
                    state.admitted.len() == state.got.len()
                });
            }
            Dies::Admitted => {
                world.kernel.will(Act::LoseTheAnswer);
                world.hands_over(World::given(&key)).await;
                world.sent(before + 1).await;
            }
            Dies::Answered => {
                world.hands_over(World::given(&key)).await;
                world.is_delivered(&key, InputKind::Turn).await;
            }
        }
        world.dies_and_runs_again().await;
        world.is_delivered(&key, InputKind::Turn).await;
        let sent = world.kernel.got().split_off(before);
        let of_row = match dies {
            Dies::Sent | Dies::Admitted => 2,
            _ => 1,
        };
        assert_eq!(sent.len(), of_row, "{dies:?}: {sent:?}");
        assert_eq!(sent[0], sent[of_row - 1], "{dies:?}");
        assert_eq!(world.attempts(&key).await.len(), 1, "{dies:?}");
        world.kernel.ends();
        world.forwards().await;
    }
    assert_eq!(world.kernel.state().admitted.len(), 5);
}

#[tokio::test]
async fn a_row_goes_once_wherever_the_process_dies_in_memory() {
    a_row_goes_once_wherever_the_process_dies(Store::memory()).await;
}

/// Nothing goes before the exchange with the gateway is complete, nor while it
/// is away. A stop made while services were down is in force first, and the
/// attempt that was stored before it does not leave until the hold is lifted.
#[tokio::test(start_paused = true)]
async fn a_stop_made_while_services_were_down_is_in_force_first() {
    let mut world = World::new(Store::memory()).await;
    world.kernel.connects();
    world.hands_over(World::given("k")).await;
    let next = world
        .store()
        .attempt_next(SESSION, 1, &senders(1), &Checks::default())
        .await;
    next.expect("the store answers").expect("an attempt");
    world.runs();
    world.after_an_hour_was_sent(0).await;
    world.gateway_connects(&[7]).await;
    world.after_an_hour_was_sent(0).await;
    // The owner goes on by himself, and the hold stays.
    world.kernel.starts(5);
    world.kernel.ends();
    world.forwards().await;
    world.after_an_hour_was_sent(0).await;
    assert_eq!(world.state("k").await, State::Pending);

    world.gateway_goes().await;
    world.after_an_hour_was_sent(0).await;
    world.gateway_connects(&[7]).await;
    world.after_an_hour_was_sent(0).await;
    world.gateway().holds(2, &[]).await;
    world.is_delivered("k", InputKind::Turn).await;
    world.after_an_hour_was_sent(1).await;
}

/// A hold that comes while a command is on its way is confirmed once the
/// kernel has answered that one, and nothing goes after it.
#[tokio::test]
async fn a_hold_waits_for_the_command_that_is_going_and_stops_the_next() {
    let mut world = World::up(Store::memory()).await;
    let (go_on, until) = mpsc::channel();
    world.kernel.state().until = Some(until);
    world.hands_over(World::given("going")).await;
    world.sent(1).await;
    world.hands_over(World::given("behind")).await;
    world.a_hold_waits_for_the_answer(go_on).await;
    world.is_delivered("going", InputKind::Turn).await;
    world.kernel.ends();
    world.forwards().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(world.kernel.got().len(), 1);
    world.gateway().holds(3, &[]).await;
    world.is_delivered("behind", InputKind::Turn).await;
}

/// The same when what sent the command is gone before the answer is there.
#[tokio::test]
async fn a_hold_waits_for_a_command_that_outlives_its_sender() {
    let mut world = World::up(Store::memory()).await;
    let (go_on, until) = mpsc::channel();
    world.kernel.state().until = Some(until);
    world.hands_over(World::given("k")).await;
    world.sent(1).await;
    world.running.shutdown().await;
    world.a_hold_waits_for_the_answer(go_on).await;
    assert_eq!(world.state("k").await, State::Unanswered);
}

/// A refusal because of the kernel itself waits until work has ended, in
/// whatever session that was. One because of the session does not go for that.
#[tokio::test(start_paused = true)]
async fn a_row_the_kernel_had_no_room_for_goes_when_work_ends_anywhere() {
    for (code, goes) in [
        (Code::Capacity, true),
        (Code::Reservation, true),
        (Code::SelfTest, true),
        (Code::IdentifierUnavailable, true),
        (Code::Stale, false),
        (Code::Unavailable, false),
    ] {
        let mut world = World::up(Store::memory()).await;
        world.kernel.will(Act::Refuse(code));
        world.hands_over(World::given("k")).await;
        world
            .kernel
            .elsewhere(vec![opening(1), opened(1), started(8)]);
        world.forwards().await;
        world.after_an_hour_was_sent(1).await;
        world.kernel.elsewhere(vec![ended(8)]);
        world.forwards().await;
        world.after_an_hour_was_sent(1 + usize::from(goes)).await;
        let delivered = matches!(world.state("k").await, State::Delivered(_));
        assert_eq!(delivered, goes, "{code:?}");
    }
}

/// A row with a time goes when that comes, though nothing else happens, and
/// not before. So does one whose time comes after the process was started
/// again.
pub(super) async fn a_row_with_a_time_goes_at_that_time(store: Store) {
    let mut world = World::up(store).await;
    let first = now() + 300;
    let second = first + 700;
    for (key, due) in [("second", second), ("first", first)] {
        world
            .hands_over(HandOver {
                not_before: Some(due),
                ..World::given(key)
            })
            .await;
    }
    world.is_delivered("first", InputKind::Turn).await;
    assert!(world.kernel.state().got_at >= first);
    world.kernel.ends();
    world.forwards().await;
    world.dies_and_runs_again().await;
    world.is_delivered("second", InputKind::Turn).await;
    assert!(world.kernel.state().got_at >= second);
    assert_eq!(world.kernel.got().len(), 2);
}

#[tokio::test]
async fn a_row_with_a_time_goes_at_that_time_in_memory() {
    a_row_with_a_time_goes_at_that_time(Store::memory()).await;
}

/// A creator's rule that changes while a row waits decides, when the creator
/// has the row looked at. One that fails is asked again after a while, is
/// reported once, and loses nothing.
#[tokio::test(start_paused = true)]
async fn a_rule_that_changes_lets_a_row_go_or_drops_it() {
    let rule = Arc::new(Rule::default());
    let mut world = World::new(Store::memory()).await;
    world.checks = Checks::default().with(name("rooms"), rule.clone());
    world.kernel.connects();
    world.runs();
    world.gateway_connects(&[]).await;
    rule.says(Ok(Verdict::Wait));
    for key in ["goes", "dropped"] {
        world.hands_over(World::given(key)).await;
    }
    world.after_an_hour_was_sent(0).await;
    rule.says(Ok(Verdict::Go));
    world.after_an_hour_was_sent(0).await;
    world.rig.channel.look_at(SESSION);
    world.is_delivered("goes", InputKind::Turn).await;
    world.forwards().await;
    rule.says(Ok(Verdict::Drop));
    world.kernel.ends();
    world.forwards().await;
    world.after_an_hour_was_sent(1).await;
    assert_eq!(world.state("dropped").await, State::Cancelled);
    assert!(world.rig.codes().is_empty());

    rule.says(Err("the store went away".into()));
    world.hands_over(World::given("later")).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(world.kernel.got().len(), 1);
    assert_eq!(world.rig.codes(), ["delivery_failed"]);
    rule.says(Ok(Verdict::Go));
    world.is_delivered("later", InputKind::Turn).await;
    world.after_an_hour_was_sent(2).await;
}
