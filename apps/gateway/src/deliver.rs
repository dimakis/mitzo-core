//! The owner's waiting messages, sent one at a time (application spec,
//! section 4.5, "One rule for the owner's messages"; slice 10).
//!
//! A device hands the gateway the text of a message, under an ID of its own
//! ([`Deliverer::post`]). The gateway stores it and sends it as soon as the
//! session can take it:
//!
//! - as a **turn** if no turn is live;
//! - as a **steer** if a turn is running and no steer of it is pending;
//! - otherwise it **waits**, in order, and says what it waits behind.
//!
//! So the owner's first message during a turn is a steer, and a second waits
//! until the first has an outcome (read, became the next turn, discarded,
//! not delivered or unknown) or the turn has ended. At no point are two of
//! his steers pending in one turn. That is the only choice the gateway makes
//! about a message: the text goes unchanged (rule 5).
//!
//! - **Once only.** The device's outbox sends a message again with the same
//!   ID until the gateway answers; a second send changes nothing. Each command
//!   made for a message is stored before it is handed over, and one whose
//!   answer is lost is sent again exactly, with the same command ID, so the
//!   kernel answers it with its original receipt. The n-th command for a
//!   message has the ID `gw.<id>.<n>`; a device's own commands may not use
//!   that prefix ([`ATTEMPT_PREFIX`]), so the two never share an ID.
//! - **Tried again only when the kernel is certain.** A steer the kernel
//!   records as not delivered goes again as the next turn. One recorded as
//!   discarded or delivery unknown is finished: the owner decides.
//! - **Taken back.** A message that has not been handed over can be taken
//!   back ([`Deliverer::take_back`]).
//! - **Stop.** [`Deliverer::stop`] records the stop's hold, keeps back the
//!   owner's waiting messages for that session, then forwards the stop's
//!   commands as the device made them and records each answer. The hold is
//!   in the store, or, while the database is down, in the gateway's local
//!   file ([`HoldFile`]); either way it is in force across a restart. If the
//!   gateway has services, the stop then waits a short time for them to
//!   confirm the hold ([`HoldLink`]) and goes ahead without them if they do
//!   not, and the hold says so until they have. It
//!   lifts when the owner next writes, sends a kept message or lifts it.
//!   A message whose command's answer was unknown when the stop came is
//!   kept too, marked `unsettled`: the log settles it if the kernel had
//!   admitted it, and otherwise only the owner sends it, which repeats that
//!   same command first. Every store call is bounded
//!   ([`crate::outbox::STORE_DEADLINE`]), so a stalled database delays a
//!   stop by that much at most.
//!
//! One task owns this state ([`Engine`], started by [`spawn`]); requests reach it over a
//! channel, and every change is published to the devices' event streams as
//! an [`Update`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use mitzo_client_events::event::Event;
use mitzo_client_events::ids::Origin;
use mitzo_client_events::{After, Filter, Group, LoggedEvent, SessionId as EvSessionId};
use mitzo_client_transport::ids::{GeneralId, SessionId};
use mitzo_client_transport::state::{
    SessionStateParams, SessionStateResult, TurnStateName, method,
};
use mitzo_client_transport::wire::{
    Command, CommandParams, CommandRefusalCode, CommandResult, ReadParams, ReadRefusalCode,
    ReadResult,
};
use serde::Serialize;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::kernel::{CommandError, GatewayCode, Kernel, Live, ReadError, Status, code_str};
use crate::outbox::{
    Attempt, AttemptKind, Behind, FINISHED_KEPT_DAYS, Hold, HoldFile, MESSAGE_ID_MAX, Message,
    MessageState, Outbox, Outcome, StopAnswer, StopCommand,
};
use crate::services::HoldLink;
use crate::{Diagnostic, DiagnosticSink};

/// How many events one catch-up read asks for.
const READ_PAGE: u64 = 500;

/// How often the store is rid of finished messages and stops' records that
/// are older than [`FINISHED_KEPT_DAYS`].
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// The most commands one stop carries: a cancel and a restart.
const STOP_COMMANDS_MAX: usize = 2;

/// The kernel, as the deliverer uses it. Every call blocks.
pub trait Port: Send + Sync + 'static {
    /// The owner and store generation for a command's envelope, while the
    /// kernel is connected.
    fn envelope(&self) -> Option<(GeneralId, u64)>;
    /// `session.state`.
    fn session_state(&self, session: u64) -> Result<SessionStateResult, ReadError>;
    /// Forwards one command.
    fn command(&self, params: &CommandParams) -> Result<CommandResult, CommandError>;
    /// One page of a session's events after `after`.
    fn read_session(&self, session: u64, after: After) -> Result<ReadResult, ReadError>;
}

impl Port for Kernel {
    fn envelope(&self) -> Option<(GeneralId, u64)> {
        match &*self.status().borrow() {
            Status::Connected { owner, generation } => owner.parse().ok().map(|o| (o, *generation)),
            _ => None,
        }
    }

    fn session_state(&self, session: u64) -> Result<SessionStateResult, ReadError> {
        self.state(
            method::SESSION_STATE,
            &SessionStateParams {
                session: SessionId(session),
            },
        )
    }

    fn command(&self, params: &CommandParams) -> Result<CommandResult, CommandError> {
        Kernel::command(self, params)
    }

    fn read_session(&self, session: u64, after: After) -> Result<ReadResult, ReadError> {
        self.read(&ReadParams {
            after,
            filter: Some(Filter {
                session: Some(EvSessionId::from_number(session)),
                groups: None,
            }),
            limit: Some(READ_PAGE),
        })
    }
}

/// A change, for the devices' event streams.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Update {
    /// A message's new state. A device keeps the highest `rev` it has seen.
    Message(Box<Message>),
    /// A session's hold: placed, changed, or lifted (`null`).
    Hold {
        /// The session.
        #[serde(with = "crate::outbox::decimal")]
        session: u64,
        /// The hold, or `None` once lifted.
        hold: Option<Hold>,
    },
}

/// What a device reads: the messages that are not finished, and the holds.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    /// Every message that is not finished, in order.
    pub messages: Vec<Message>,
    /// Every hold.
    pub holds: Vec<Hold>,
}

type Reply<T> = oneshot::Sender<Result<T, GatewayCode>>;

/// A device's request, for the engine.
#[derive(Debug)]
pub(crate) enum Request {
    Post {
        id: String,
        session: u64,
        text: String,
        reply: Reply<Message>,
    },
    TakeBack {
        id: String,
        reply: Reply<Message>,
    },
    Send {
        id: String,
        reply: Reply<Message>,
    },
    Stop {
        id: String,
        session: u64,
        commands: Vec<CommandParams>,
        reply: Reply<Hold>,
    },
    Lift {
        session: u64,
        reply: Reply<()>,
    },
    List {
        session: Option<u64>,
        reply: Reply<Listing>,
    },
}

/// The handle the HTTP routes use. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Deliverer {
    tx: mpsc::Sender<Request>,
    updates: broadcast::Sender<Update>,
}

impl Deliverer {
    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, GatewayCode> {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(make(reply)).await.is_err() {
            return Err(GatewayCode::StoreUnavailable);
        }
        answer.await.unwrap_or(Err(GatewayCode::StoreUnavailable))
    }

    /// Stores a message and sends it when its session can take it. The same
    /// ID with the same session and text returns the message as it is now.
    pub async fn post(
        &self,
        id: String,
        session: u64,
        text: String,
    ) -> Result<Message, GatewayCode> {
        self.ask(|reply| Request::Post {
            id,
            session,
            text,
            reply,
        })
        .await
    }

    /// Takes back a message that has not been handed over.
    pub async fn take_back(&self, id: String) -> Result<Message, GatewayCode> {
        self.ask(|reply| Request::TakeBack { id, reply }).await
    }

    /// Sends a message kept back by a stop or refused by the kernel, as the
    /// latest of the session's waiting messages.
    pub async fn send(&self, id: String) -> Result<Message, GatewayCode> {
        self.ask(|reply| Request::Send { id, reply }).await
    }

    /// Records a stop's hold on `session`, keeps back the owner's waiting
    /// messages for it, and forwards `commands` as the device made them. The
    /// same stop ID again, while its hold is in force, sends only the
    /// commands without an answer; after its hold has lifted or been
    /// replaced, it is answered from the stop's record and sends nothing.
    pub async fn stop(
        &self,
        id: String,
        session: u64,
        commands: Vec<CommandParams>,
    ) -> Result<Hold, GatewayCode> {
        self.ask(|reply| Request::Stop {
            id,
            session,
            commands,
            reply,
        })
        .await
    }

    /// Lifts a session's hold.
    pub async fn lift(&self, session: u64) -> Result<(), GatewayCode> {
        self.ask(|reply| Request::Lift { session, reply }).await
    }

    /// The messages that are not finished and the holds, for one session or
    /// all.
    pub async fn list(&self, session: Option<u64>) -> Result<Listing, GatewayCode> {
        self.ask(|reply| Request::List { session, reply }).await
    }

    /// Every change from now on.
    pub fn updates(&self) -> broadcast::Receiver<Update> {
        self.updates.subscribe()
    }
}

/// Whether a device's ID can name a message or a stop.
fn valid_id(id: &str) -> bool {
    id.len() <= MESSAGE_ID_MAX && id.parse::<GeneralId>().is_ok()
}

/// The prefix of every command ID the gateway makes for a message. It is
/// reserved: a device's own command (`POST /api/command`, a stop's command)
/// may not use it, so the two never collide in the kernel's command IDs.
pub const ATTEMPT_PREFIX: &str = "gw.";

/// The prefix of every command ID the gateway makes for an answer given on
/// a phone's notification ([`crate::phone_answers`]). Reserved likewise.
pub const PHONE_PREFIX: &str = "phone.";

/// Whether a device-made command uses one of the gateway's reserved
/// prefixes.
pub fn reserved_command_id(id: &GeneralId) -> bool {
    [ATTEMPT_PREFIX, PHONE_PREFIX]
        .iter()
        .any(|p| id.as_str().starts_with(p))
}

/// The command ID of message `id`'s `n`-th command: `gw.<id>.<n>`. The
/// last segment is the number, so two messages' IDs never meet.
fn attempt_id(id: &str, n: u32) -> String {
    format!("{ATTEMPT_PREFIX}{id}.{n}")
}

/// The wall clock, in milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn event_session(e: &LoggedEvent) -> Option<u64> {
    e.session.as_ref().and_then(|s| s.as_str().parse().ok())
}

/// What to do after an answer.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// The head moved on: look at the session's next message.
    Next,
    /// Wait for the next event, request or tick.
    Wait,
}

/// The deliverer's state, owned by one task.
pub struct Engine {
    store: Outbox,
    port: Arc<dyn Port>,
    file: HoldFile,
    diag: DiagnosticSink,
    messages: BTreeMap<String, Message>,
    holds: BTreeMap<u64, Hold>,
    /// Every stop this process placed, by its ID: a retry is answered from
    /// its record, also while the store is down and after its hold lifted.
    stops: BTreeMap<String, Hold>,
    /// The hold file still holds holds that are no longer only there (its
    /// last rewrite failed): rewritten on the next tick, and before a lift.
    file_stale: bool,
    /// Messages changed in memory whose store write failed; written on the
    /// next tick.
    dirty: BTreeSet<String>,
    /// Retried stages now failing: each is reported once until it succeeds.
    failing: BTreeSet<&'static str>,
    loaded: bool,
    /// When the store was last pruned, or that was last tried.
    pruned: Option<tokio::time::Instant>,
    next_seq: i64,
    updates: broadcast::Sender<Update>,
    /// How services learn of the holds, if the gateway has any.
    services: Option<HoldLink>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("messages", &self.messages.len())
            .field("holds", &self.holds.len())
            .field("loaded", &self.loaded)
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// An engine over `store` and `port`, with the hold file `file`, and the
    /// handle that reaches it. Nothing is read until [`Engine::run`] (or
    /// [`Engine::start`]).
    pub(crate) fn new(
        store: Outbox,
        port: Arc<dyn Port>,
        file: HoldFile,
        services: Option<HoldLink>,
        diag: DiagnosticSink,
    ) -> (Self, Deliverer, mpsc::Receiver<Request>) {
        let (tx, rx) = mpsc::channel(64);
        let (updates, _) = broadcast::channel(256);
        let engine = Self {
            store,
            port,
            file,
            diag,
            messages: BTreeMap::new(),
            holds: BTreeMap::new(),
            stops: BTreeMap::new(),
            file_stale: false,
            dirty: BTreeSet::new(),
            failing: BTreeSet::new(),
            loaded: false,
            pruned: None,
            next_seq: 1,
            updates: updates.clone(),
            services,
        };
        (engine, Deliverer { tx, updates }, rx)
    }

    fn report(&self, stage: &'static str, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage,
            code,
            detail,
        });
    }

    /// Reports a failure of a stage the tick retries, once until it
    /// succeeds again.
    fn report_failing(&mut self, stage: &'static str, code: &'static str, detail: String) {
        if self.failing.insert(stage) {
            self.report(stage, code, detail);
        }
    }

    /// A retried stage succeeded: says so if it had failed.
    fn recovered(&mut self, stage: &'static str) {
        if self.failing.remove(stage) {
            self.report(stage, "recovered", "it succeeded again".into());
        }
    }

    fn publish(&self, u: Update) {
        // No device listening is not a failure.
        let _ = self.updates.send(u);
    }

    /// Runs the engine until the handle and every clone of it are dropped
    /// or the kernel's live feed closes. `tick` paces retries after a
    /// gateway failure (the kernel or the store unreachable).
    pub(crate) async fn run(
        mut self,
        file_holds: Vec<Hold>,
        mut requests: mpsc::Receiver<Request>,
        mut live: broadcast::Receiver<Live>,
        tick: Duration,
    ) {
        self.start(file_holds).await;
        let mut t = tokio::time::interval(tick);
        t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                req = requests.recv() => match req {
                    Some(r) => self.handle(r).await,
                    None => return,
                },
                msg = live.recv() => match msg {
                    Ok(Live::Events(events)) => self.on_events(&events).await,
                    Ok(Live::Resubscribed) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        self.on_resubscribed().await;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
                () = confirmation(&mut self.services) => self.on_confirmed().await,
                _ = t.tick() => self.on_tick().await,
            }
            self.pass_on_holds();
        }
    }

    /// Tells services of the holds, if they have changed.
    fn pass_on_holds(&self) {
        if let Some(services) = &self.services {
            let complete = self.loaded && self.holds.values().all(|h| h.recorded);
            services.pass_on(self.holds.keys().copied(), complete);
        }
    }

    /// Whether services have not confirmed the holds as they are now. Never
    /// so without services.
    fn unconfirmed(&self) -> bool {
        self.services.as_ref().is_some_and(|s| !s.confirmed())
    }

    /// Services have confirmed the holds: a stop that went ahead without
    /// them is no longer incomplete for that.
    async fn on_confirmed(&mut self) {
        if self.unconfirmed() {
            return;
        }
        let late: Vec<u64> = self
            .holds
            .values()
            .filter(|h| h.unconfirmed)
            .map(|h| h.session)
            .collect();
        for session in late {
            if let Some(h) = self.holds.get_mut(&session) {
                h.unconfirmed = false;
            }
            self.record_hold(session).await;
        }
    }

    /// Takes the hold file's holds, read by the caller (a file that cannot
    /// be read stops the gateway from starting: see [`spawn`]), then reads
    /// the store. The file's holds are in force first, whatever the store
    /// says.
    pub(crate) async fn start(&mut self, file_holds: Vec<Hold>) {
        for mut h in file_holds {
            h.unconfirmed &= self.services.is_some();
            self.stops.insert(h.stop.clone(), h.clone());
            self.holds.insert(h.session, h);
        }
        if !self.file.exists() {
            self.report(
                "hold_file",
                "hold_file_not_configured",
                "no state_dir: a stop's hold that the store cannot take is kept in memory only"
                    .into(),
            );
        }
        self.try_load().await;
        self.pass_on_holds();
    }

    async fn try_load(&mut self) {
        if self.loaded {
            return;
        }
        let (messages, holds) = match self.store.load().await {
            Ok(x) => x,
            Err(e) => {
                self.report_failing("outbox_load", "store_unavailable", e.to_string());
                return;
            }
        };
        self.recovered("outbox_load");
        for mut h in holds {
            // Nobody is left to confirm it if services were taken away.
            h.unconfirmed &= self.services.is_some();
            // A hold only in the file is newer than the store's.
            self.holds.entry(h.session).or_insert(h);
        }
        for m in messages {
            self.next_seq = self.next_seq.max(m.seq + 1);
            self.messages.insert(m.id.clone(), m);
        }
        self.loaded = true;
        self.flush_unrecorded().await;
        let steered: Vec<String> = self
            .messages
            .values()
            .filter(|m| m.state == MessageState::Steered)
            .map(|m| m.id.clone())
            .collect();
        for id in steered {
            self.follow(&id).await;
        }
        self.settle_all().await;
    }

    /// Writes holds that are only in the file into the store, then rewrites
    /// the file with those left.
    async fn flush_unrecorded(&mut self) {
        let pending: Vec<u64> = self
            .holds
            .values()
            .filter(|h| !h.recorded)
            .map(|h| h.session)
            .collect();
        if pending.is_empty() {
            return;
        }
        let mut changed = false;
        for s in pending {
            let Some(h) = self.holds.get(&s).cloned() else {
                continue;
            };
            match self.store.put_hold(&h).await {
                Ok(()) => {
                    self.recovered("hold_flush");
                    if let Some(h) = self.holds.get_mut(&s) {
                        h.recorded = true;
                        changed = true;
                        let h = h.clone();
                        self.publish(Update::Hold {
                            session: s,
                            hold: Some(h),
                        });
                    }
                }
                Err(e) => {
                    self.report_failing("hold_flush", "store_unavailable", e.to_string());
                    break;
                }
            }
        }
        if changed {
            self.write_file();
        }
    }

    /// Rewrites the hold file with the holds not in the store, leaving out
    /// `without`'s. A failure is reported and leaves the file stale, so it
    /// is rewritten on the next tick.
    fn write_file_without(&mut self, without: Option<u64>) -> bool {
        if !self.file.exists() {
            return false;
        }
        let left: Vec<&Hold> = self
            .holds
            .values()
            .filter(|h| !h.recorded && Some(h.session) != without)
            .collect();
        match self.file.write(&left) {
            Ok(()) => {
                self.file_stale = false;
                self.recovered("hold_file");
                true
            }
            Err(e) => {
                self.file_stale = true;
                self.report_failing("hold_file", "hold_file_unwritable", e);
                false
            }
        }
    }

    fn write_file(&mut self) -> bool {
        self.write_file_without(None)
    }

    async fn on_tick(&mut self) {
        if self.file_stale {
            self.write_file();
        }
        self.try_load().await;
        if !self.loaded {
            return;
        }
        self.flush_unrecorded().await;
        // Stop records are kept as long as finished messages, and while
        // their hold is in force.
        let cutoff = now_ms() - i64::from(FINISHED_KEPT_DAYS) * 86_400_000;
        let held: BTreeSet<String> = self.holds.values().map(|h| h.stop.clone()).collect();
        self.stops
            .retain(|id, h| h.placed_at_ms >= cutoff || held.contains(id));
        let dirty: Vec<String> = std::mem::take(&mut self.dirty).into_iter().collect();
        for id in dirty {
            self.save(&id).await;
        }
        let retry: BTreeSet<u64> = self
            .messages
            .values()
            .filter(|m| {
                matches!(
                    m.state,
                    MessageState::Sending { .. }
                        | MessageState::Waiting {
                            behind: Behind::Gateway { .. } | Behind::Queued
                        }
                )
            })
            .map(|m| m.session)
            .collect();
        for s in retry {
            self.settle(s).await;
        }
        self.prune().await;
    }

    /// Prunes the store if that is due, which it is on the first tick after
    /// the store was read. One that fails is next tried when the next is
    /// due, so a stalled store does not hold up every tick, and a stop
    /// behind it.
    async fn prune(&mut self) {
        if self.pruned.is_some_and(|at| at.elapsed() < PRUNE_EVERY) {
            return;
        }
        self.pruned = Some(tokio::time::Instant::now());
        if let Err(e) = self.store.prune().await {
            self.report("outbox_prune", "store_unavailable", e.to_string());
        }
    }

    async fn on_resubscribed(&mut self) {
        if !self.loaded {
            return;
        }
        let steered: Vec<String> = self
            .messages
            .values()
            .filter(|m| m.state == MessageState::Steered)
            .map(|m| m.id.clone())
            .collect();
        for id in steered {
            self.follow(&id).await;
        }
        self.settle_all().await;
    }

    /// Takes in the kernel's live events.
    pub async fn on_events(&mut self, events: &[LoggedEvent]) {
        if !self.loaded {
            return;
        }
        let mut touched = BTreeSet::new();
        for e in events {
            let Some(s) = event_session(e) else { continue };
            if !matches!(e.event.group(), Group::Session | Group::Turn) {
                continue;
            }
            if !self.messages.values().any(|m| m.session == s) {
                continue;
            }
            self.observe(s, e).await;
            touched.insert(s);
        }
        for s in touched {
            self.settle(s).await;
        }
    }

    async fn settle_all(&mut self) {
        let sessions: BTreeSet<u64> = self.messages.values().map(|m| m.session).collect();
        for s in sessions {
            self.settle(s).await;
        }
    }

    /// Writes message `id` as it is in memory. On failure it is written on
    /// the next tick.
    async fn save(&mut self, id: &str) -> bool {
        let Some(m) = self.messages.get(id).cloned() else {
            return true;
        };
        match self.store.put_message(&m).await {
            Ok(()) => {
                if m.state.finished() {
                    self.messages.remove(id);
                }
                true
            }
            Err(e) => {
                self.report("outbox_write", "store_unavailable", e.to_string());
                self.dirty.insert(id.to_owned());
                false
            }
        }
    }

    /// Sets message `id`'s state, writes it and publishes it.
    async fn set(&mut self, id: &str, change: impl FnOnce(&mut Message)) {
        let Some(m) = self.messages.get_mut(id) else {
            return;
        };
        let before = m.clone();
        change(m);
        if *m == before {
            return;
        }
        m.rev += 1;
        let m = m.clone();
        self.publish(Update::Message(Box::new(m)));
        self.save(id).await;
    }

    async fn set_state(&mut self, id: &str, state: MessageState) {
        self.set(id, |m| m.state = state).await;
    }

    /// One event of a session that has messages.
    async fn observe(&mut self, s: u64, e: &LoggedEvent) {
        let command = e.command_id.as_ref().map(|c| c.as_str().to_owned());
        // A command whose answer is unknown, or one a stop kept back while it
        // was (`unsettled`): the log says whether the kernel admitted it.
        let mine = |m: &Message, kind: AttemptKind| {
            m.session == s
                && (matches!(
                    m.state,
                    MessageState::Sending { .. } | MessageState::Steered
                ) || (m.state == MessageState::Kept && m.unsettled))
                && m.attempt.as_ref().is_some_and(|a| {
                    a.kind == kind && Some(a.params.id.as_str()) == command.as_deref()
                })
        };
        match &e.event {
            Event::TurnSteer(d) if d.origin == Origin::Owner => {
                let Some(id) = self
                    .messages
                    .values()
                    .find(|m| mine(m, AttemptKind::Steer))
                    .map(|m| m.id.clone())
                else {
                    return;
                };
                let steer = d.steer.as_str().to_owned();
                self.set(&id, |m| {
                    m.steer = Some(steer);
                    m.state = MessageState::Steered;
                    m.unsettled = false;
                })
                .await;
            }
            Event::TurnStarted(d) if d.origin == Origin::Owner && d.from_steer.is_none() => {
                if let Some(id) = self
                    .messages
                    .values()
                    .find(|m| mine(m, AttemptKind::Turn))
                    .map(|m| m.id.clone())
                {
                    self.admitted_turn(&id).await;
                }
            }
            Event::TurnWaiting(d) if d.origin == Origin::Owner => {
                if let Some(id) = self
                    .messages
                    .values()
                    .find(|m| mine(m, AttemptKind::Turn))
                    .map(|m| m.id.clone())
                {
                    self.admitted_turn(&id).await;
                }
            }
            Event::SteerTaken(r) => {
                self.steer_outcome(s, r.steer.as_str(), Outcome::Taken)
                    .await
            }
            Event::SteerBecameTurn(d) => {
                self.steer_outcome(s, d.steer.as_str(), Outcome::BecameTurn)
                    .await;
            }
            Event::SteerDiscarded(d) => {
                self.steer_outcome(s, d.steer.as_str(), Outcome::Discarded)
                    .await;
            }
            Event::SteerDeliveryUnknown(r) => {
                self.steer_outcome(s, r.steer.as_str(), Outcome::DeliveryUnknown)
                    .await;
            }
            Event::SteerNotDelivered(r) => {
                let Some(id) = self.steered(s, r.steer.as_str()) else {
                    return;
                };
                // Certain it was not written: the same text goes as the
                // next turn, in its place at the head.
                self.set(&id, |m| {
                    m.state = MessageState::Waiting {
                        behind: Behind::Queued,
                    };
                    m.as_turn = true;
                    m.steer = None;
                })
                .await;
            }
            _ => {}
        }
    }

    /// The log shows message `id`'s turn was admitted.
    async fn admitted_turn(&mut self, id: &str) {
        self.set(id, |m| {
            m.state = MessageState::Sent {
                outcome: Outcome::Turn,
            };
            m.unsettled = false;
        })
        .await;
    }

    fn steered(&self, s: u64, steer: &str) -> Option<String> {
        self.messages
            .values()
            .find(|m| {
                m.session == s
                    && m.state == MessageState::Steered
                    && m.steer.as_deref() == Some(steer)
            })
            .map(|m| m.id.clone())
    }

    async fn steer_outcome(&mut self, s: u64, steer: &str, outcome: Outcome) {
        if let Some(id) = self.steered(s, steer) {
            self.set_state(&id, MessageState::Sent { outcome }).await;
        }
    }

    /// Reads a steered message's session from the cursor its steer was
    /// decided at, so an outcome missed by the live feed (a restart, a lag)
    /// is taken in.
    async fn follow(&mut self, id: &str) {
        let Some(m) = self.messages.get(id) else {
            return;
        };
        let Some(from) = m.attempt.as_ref().map(|a| a.from) else {
            return;
        };
        let s = m.session;
        let mut after: After = from.into();
        loop {
            let port = self.port.clone();
            let read = blocking(move || port.read_session(s, after)).await;
            let page = match read {
                Some(Ok(page)) => page,
                Some(Err(ReadError::Refused(r))) if r.code == ReadRefusalCode::HistoryRotated => {
                    self.set_state(
                        id,
                        MessageState::Sent {
                            outcome: Outcome::NotFollowed,
                        },
                    )
                    .await;
                    return;
                }
                Some(Err(e)) => {
                    self.report("outbox_follow", "read_failed", format!("{e:?}"));
                    return;
                }
                None => {
                    self.report("outbox_follow", "read_task_failed", String::new());
                    return;
                }
            };
            for e in &page.events {
                self.observe(s, e).await;
            }
            let next: After = page.next.into();
            if page.next == page.head || next == after {
                return;
            }
            after = next;
        }
    }

    /// Sends the session's next message if it can go now.
    async fn settle(&mut self, s: u64) {
        // Each step either finishes the head or waits; the bound only keeps
        // a kernel that keeps answering from holding the task.
        for _ in 0..16 {
            if !self.loaded {
                return;
            }
            let mut queue: Vec<&Message> = self
                .messages
                .values()
                .filter(|m| {
                    m.session == s
                        && matches!(
                            m.state,
                            MessageState::Waiting { .. }
                                | MessageState::Sending { .. }
                                | MessageState::Steered
                        )
                })
                .collect();
            queue.sort_by_key(|m| m.seq);
            let queue: Vec<(String, MessageState)> = queue
                .iter()
                .map(|m| (m.id.clone(), m.state.clone()))
                .collect();
            let Some((head, head_state)) = queue.first().cloned() else {
                return;
            };
            if self.holds.contains_key(&s) {
                // Kept back by the stop, and not sent again by itself after
                // it: one waiting, and one whose command's answer was lost,
                // which the kernel may or may not have admitted. The log
                // still settles the latter if it was admitted (`observe`);
                // otherwise the owner decides, and sending it repeats that
                // same command first. One admitted as a steer is the
                // kernel's now.
                for (id, st) in &queue {
                    match st {
                        MessageState::Waiting { .. } => {
                            self.set_state(id, MessageState::Kept).await;
                        }
                        MessageState::Sending { .. } => {
                            self.set(id, |m| {
                                m.state = MessageState::Kept;
                                m.unsettled = true;
                            })
                            .await;
                        }
                        _ => {}
                    }
                }
                return;
            }
            for (id, st) in queue.iter().skip(1) {
                if matches!(st, MessageState::Waiting { .. }) {
                    self.set_state(
                        id,
                        MessageState::Waiting {
                            behind: Behind::EarlierMessage,
                        },
                    )
                    .await;
                }
            }
            let step = match head_state {
                MessageState::Waiting { .. } => self.attempt(&head).await,
                MessageState::Sending { .. } => self.resend(&head).await,
                _ => Step::Wait,
            };
            if step == Step::Wait {
                return;
            }
        }
    }

    async fn wait(&mut self, id: &str, behind: Behind) -> Step {
        self.set_state(id, MessageState::Waiting { behind }).await;
        Step::Wait
    }

    /// Decides and sends a new command for waiting message `id`.
    async fn attempt(&mut self, id: &str) -> Step {
        let Some(m) = self.messages.get(id).cloned() else {
            return Step::Next;
        };
        let Some((owner, generation)) = self.port.envelope() else {
            return self
                .wait(
                    id,
                    Behind::Gateway {
                        code: code_str(GatewayCode::KernelUnreachable).into(),
                    },
                )
                .await;
        };
        let port = self.port.clone();
        let s = m.session;
        let view = match blocking(move || port.session_state(s)).await {
            Some(Ok(v)) => v,
            Some(Err(ReadError::Refused(r))) if r.code == ReadRefusalCode::UnknownSession => {
                self.set_state(
                    id,
                    MessageState::Refused {
                        code: r.code.code().into(),
                    },
                )
                .await;
                return Step::Next;
            }
            Some(Err(ReadError::Refused(r))) => {
                self.report("outbox_state", "read_refused", r.code.code().into());
                return self
                    .wait(
                        id,
                        Behind::Gateway {
                            code: code_str(GatewayCode::KernelUnreachable).into(),
                        },
                    )
                    .await;
            }
            Some(Err(ReadError::Gateway(code))) => {
                return self
                    .wait(
                        id,
                        Behind::Gateway {
                            code: code_str(code).into(),
                        },
                    )
                    .await;
            }
            None => {
                self.report("outbox_state", "read_task_failed", String::new());
                return self
                    .wait(
                        id,
                        Behind::Gateway {
                            code: code_str(GatewayCode::KernelUnreachable).into(),
                        },
                    )
                    .await;
            }
        };
        let v = &view.session;
        let live = v.turn.as_ref().filter(|t| t.state != TurnStateName::Ended);
        let (kind, command, turn) = match live {
            Some(t)
                if t.state == TurnStateName::Running
                    && !m.as_turn
                    && m.no_steer_turn.as_deref() != Some(t.turn.to_string().as_str()) =>
            {
                if v.steer_pending {
                    return self.wait(id, Behind::PendingSteer).await;
                }
                (
                    AttemptKind::Steer,
                    Command::SteerTurn {
                        session: SessionId(s),
                        turn: t.turn,
                        instance: v.instance,
                        text: m.text.clone(),
                        operation: None,
                        expect_policy: None,
                    },
                    Some(t.turn.to_string()),
                )
            }
            Some(_) => return self.wait(id, Behind::Turn).await,
            None => (
                AttemptKind::Turn,
                Command::SubmitTurn {
                    session: SessionId(s),
                    expect: v.session_revision,
                    prompt: m.text.clone(),
                    start: None,
                    seed: None,
                    operation: None,
                    expect_policy: None,
                },
                None,
            ),
        };
        let n = m.attempts + 1;
        let cid = attempt_id(&m.id, n);
        let Ok(cid) = cid.parse::<GeneralId>() else {
            self.report("outbox_attempt", "bad_command_id", cid);
            self.set_state(
                id,
                MessageState::Refused {
                    code: code_str(GatewayCode::BadRequest).into(),
                },
            )
            .await;
            return Step::Next;
        };
        let params = CommandParams {
            id: cid,
            owner,
            generation,
            command,
        };
        let mut next = m.clone();
        next.attempts = n;
        next.attempt = Some(Attempt {
            kind,
            params: params.clone(),
            from: view.cursor,
            turn,
        });
        next.state = MessageState::Sending { lost: None };
        next.rev += 1;
        // Stored before it is handed over, so a lost answer is asked for
        // again with exactly this command.
        if let Err(e) = self.store.put_message(&next).await {
            self.report("outbox_attempt", "store_unavailable", e.to_string());
            return self
                .wait(
                    id,
                    Behind::Gateway {
                        code: code_str(GatewayCode::StoreUnavailable).into(),
                    },
                )
                .await;
        }
        self.messages.insert(id.to_owned(), next.clone());
        self.publish(Update::Message(Box::new(next)));
        let answer = self.forward(params).await;
        self.answered(id, answer).await
    }

    /// Sends message `id`'s stored command again, unchanged.
    async fn resend(&mut self, id: &str) -> Step {
        let Some(params) = self
            .messages
            .get(id)
            .and_then(|m| m.attempt.as_ref())
            .map(|a| a.params.clone())
        else {
            return self.wait(id, Behind::Queued).await;
        };
        let answer = self.forward(params).await;
        self.answered(id, answer).await
    }

    async fn forward(&self, params: CommandParams) -> Result<CommandResult, CommandError> {
        let port = self.port.clone();
        match blocking(move || port.command(&params)).await {
            Some(a) => a,
            None => {
                self.report(
                    "outbox_command",
                    "outcome_unknown",
                    "the command task failed".into(),
                );
                Err(CommandError::Gateway(GatewayCode::OutcomeUnknown))
            }
        }
    }

    async fn answered(&mut self, id: &str, answer: Result<CommandResult, CommandError>) -> Step {
        let Some(kind) = self
            .messages
            .get(id)
            .and_then(|m| m.attempt.as_ref())
            .map(|a| a.kind)
        else {
            return Step::Next;
        };
        match answer {
            Ok(CommandResult::Admitted { .. } | CommandResult::Duplicate { .. }) => {
                let duplicate = matches!(answer, Ok(CommandResult::Duplicate { .. }));
                match kind {
                    AttemptKind::Turn => {
                        self.set_state(
                            id,
                            MessageState::Sent {
                                outcome: Outcome::Turn,
                            },
                        )
                        .await;
                    }
                    AttemptKind::Steer => {
                        self.set_state(id, MessageState::Steered).await;
                        if duplicate {
                            // Admitted before its answer was lost: its
                            // outcome may already be in the log.
                            self.follow(id).await;
                        }
                    }
                }
                Step::Next
            }
            Ok(CommandResult::NoEffect) => {
                self.set_state(
                    id,
                    MessageState::Refused {
                        code: "no_effect".into(),
                    },
                )
                .await;
                Step::Next
            }
            Err(CommandError::Refused(r)) => match r.code {
                CommandRefusalCode::Busy
                | CommandRefusalCode::Stale
                | CommandRefusalCode::SteerPending
                | CommandRefusalCode::NoRunningTurn => {
                    // Settled: nothing was written. The next event of the
                    // session decides again, with a new command ID.
                    self.wait(
                        id,
                        Behind::Kernel {
                            code: r.code.code().into(),
                        },
                    )
                    .await
                }
                CommandRefusalCode::Unsupported if kind == AttemptKind::Steer => {
                    // Its harness takes no steer: it waits for the turn.
                    let turn = self
                        .messages
                        .get(id)
                        .and_then(|m| m.attempt.as_ref())
                        .and_then(|a| a.turn.clone());
                    self.set(id, |m| {
                        m.no_steer_turn = turn;
                        m.state = MessageState::Waiting {
                            behind: Behind::Turn,
                        };
                    })
                    .await;
                    Step::Wait
                }
                code => {
                    self.set_state(
                        id,
                        MessageState::Refused {
                            code: code.code().into(),
                        },
                    )
                    .await;
                    Step::Next
                }
            },
            Err(CommandError::Gateway(code)) => {
                // Not answered: the same command goes again, unchanged.
                self.set_state(
                    id,
                    MessageState::Sending {
                        lost: Some(code_str(code).into()),
                    },
                )
                .await;
                Step::Wait
            }
        }
    }

    async fn handle(&mut self, r: Request) {
        match r {
            Request::Post {
                id,
                session,
                text,
                reply,
            } => {
                let out = self.post(id, session, text).await;
                let ok = out.is_ok();
                let _ = reply.send(out);
                if ok {
                    self.settle(session).await;
                }
            }
            Request::TakeBack { id, reply } => {
                let out = self.take_back(&id).await;
                let session = out.as_ref().ok().map(|m| m.session);
                let _ = reply.send(out);
                if let Some(s) = session {
                    self.settle(s).await;
                }
            }
            Request::Send { id, reply } => {
                let out = self.send_again(&id).await;
                let session = out.as_ref().ok().map(|m| m.session);
                let _ = reply.send(out);
                if let Some(s) = session {
                    self.settle(s).await;
                }
            }
            Request::Stop {
                id,
                session,
                commands,
                reply,
            } => {
                let out = self.stop(id, session, commands).await;
                let _ = reply.send(out);
            }
            Request::Lift { session, reply } => {
                let out = self.lift(session).await;
                let ok = out.is_ok();
                let _ = reply.send(out);
                if ok {
                    self.settle(session).await;
                }
            }
            Request::List { session, reply } => {
                let out = self.list(session).await;
                let _ = reply.send(out);
            }
        }
    }

    async fn ready(&mut self) -> Result<(), GatewayCode> {
        self.try_load().await;
        if self.loaded {
            Ok(())
        } else {
            Err(GatewayCode::StoreUnavailable)
        }
    }

    /// A message the gateway knows by ID: waiting, or finished and kept.
    async fn known(&self, id: &str) -> Result<Option<Message>, GatewayCode> {
        if let Some(m) = self.messages.get(id) {
            return Ok(Some(m.clone()));
        }
        self.store.message(id).await.map_err(|e| {
            self.report("outbox_read", "store_unavailable", e.to_string());
            GatewayCode::StoreUnavailable
        })
    }

    async fn post(
        &mut self,
        id: String,
        session: u64,
        text: String,
    ) -> Result<Message, GatewayCode> {
        if !valid_id(&id) || text.is_empty() {
            return Err(GatewayCode::BadRequest);
        }
        self.ready().await?;
        if let Some(m) = self.known(&id).await? {
            return if m.session == session && m.text == text {
                Ok(m)
            } else {
                Err(GatewayCode::IdReused)
            };
        }
        let m = Message {
            id: id.clone(),
            session,
            text,
            seq: self.next_seq,
            rev: 1,
            state: MessageState::Waiting {
                behind: Behind::Queued,
            },
            as_turn: false,
            attempts: 0,
            attempt: None,
            steer: None,
            no_steer_turn: None,
            unsettled: false,
        };
        self.store.put_message(&m).await.map_err(|e| {
            self.report("outbox_post", "store_unavailable", e.to_string());
            GatewayCode::StoreUnavailable
        })?;
        self.next_seq += 1;
        self.messages.insert(id, m.clone());
        self.publish(Update::Message(Box::new(m.clone())));
        self.owner_wrote(session).await;
        Ok(m)
    }

    /// The owner wrote to `session`: its hold lifts. The message is stored
    /// first, so a lift that fails leaves it kept back behind the hold, the
    /// stricter side, and the hold in place.
    async fn owner_wrote(&mut self, session: u64) {
        if self.holds.contains_key(&session) {
            // `lift` reports its failure; the hold then stays in force and
            // the message waits behind it.
            let _ = self.lift(session).await;
        }
    }

    async fn take_back(&mut self, id: &str) -> Result<Message, GatewayCode> {
        self.ready().await?;
        let Some(m) = self.known(id).await? else {
            return Err(GatewayCode::UnknownMessage);
        };
        if matches!(m.state, MessageState::TakenBack) {
            // A take-back already carried out answers the same again: its
            // answer can be lost, and a retry must not read as a refusal,
            // which would look the same as a message being sent.
            return Ok(m);
        }
        if !m.can_take_back() {
            return Err(GatewayCode::NotWaiting);
        }
        let mut next = m;
        next.state = MessageState::TakenBack;
        next.rev += 1;
        self.store.put_message(&next).await.map_err(|e| {
            self.report("outbox_take_back", "store_unavailable", e.to_string());
            GatewayCode::StoreUnavailable
        })?;
        self.messages.remove(id);
        self.publish(Update::Message(Box::new(next.clone())));
        Ok(next)
    }

    async fn send_again(&mut self, id: &str) -> Result<Message, GatewayCode> {
        self.ready().await?;
        let Some(m) = self.known(id).await? else {
            return Err(GatewayCode::UnknownMessage);
        };
        if !matches!(m.state, MessageState::Kept | MessageState::Refused { .. }) {
            return Err(GatewayCode::NotWaiting);
        }
        let mut next = m;
        next.state = if next.unsettled && next.attempt.is_some() {
            // Its last command may have been admitted: that same command
            // goes first, and the kernel answers it once.
            MessageState::Sending { lost: None }
        } else {
            MessageState::Waiting {
                behind: Behind::Queued,
            }
        };
        next.unsettled = false;
        next.seq = self.next_seq;
        next.rev += 1;
        self.store.put_message(&next).await.map_err(|e| {
            self.report("outbox_send", "store_unavailable", e.to_string());
            GatewayCode::StoreUnavailable
        })?;
        self.next_seq += 1;
        self.messages.insert(id.to_owned(), next.clone());
        self.publish(Update::Message(Box::new(next.clone())));
        // Sending it is the owner writing.
        self.owner_wrote(next.session).await;
        Ok(next)
    }

    async fn lift(&mut self, session: u64) -> Result<(), GatewayCode> {
        let Some(h) = self.holds.get(&session) else {
            return Ok(());
        };
        // The file first: a hold left in it would come back at the next
        // start. If the file cannot be rewritten, the hold stays.
        let in_file = self.file.exists() && (!h.recorded || self.file_stale);
        if in_file && !self.write_file_without(Some(session)) {
            return Err(GatewayCode::StoreUnavailable);
        }
        // What widens waits for the store (section 3.5).
        if let Err(e) = self.store.remove_hold(session).await {
            self.report("hold_lift", "store_unavailable", e.to_string());
            if in_file {
                // Put the hold back in the file: it is still in force.
                self.write_file();
            }
            return Err(GatewayCode::StoreUnavailable);
        }
        self.holds.remove(&session);
        self.publish(Update::Hold {
            session,
            hold: None,
        });
        Ok(())
    }

    async fn list(&mut self, session: Option<u64>) -> Result<Listing, GatewayCode> {
        self.ready().await?;
        let mut messages: Vec<Message> = self
            .messages
            .values()
            .filter(|m| session.is_none_or(|s| m.session == s))
            .cloned()
            .collect();
        messages.sort_by_key(|m| m.seq);
        let holds = self
            .holds
            .values()
            .filter(|h| session.is_none_or(|s| h.session == s))
            .cloned()
            .collect();
        Ok(Listing { messages, holds })
    }

    /// Records the hold, keeps back the session's waiting messages, then
    /// forwards the stop's commands and records each answer. This needs no
    /// store: a hold the store cannot take goes to the local file.
    async fn stop(
        &mut self,
        id: String,
        session: u64,
        commands: Vec<CommandParams>,
    ) -> Result<Hold, GatewayCode> {
        let for_session = |c: &CommandParams| match &c.command {
            Command::CancelTurn { session: s, .. } | Command::Restart { session: s, .. } => {
                s.0 == session
            }
            _ => false,
        };
        if !valid_id(&id)
            || commands.len() > STOP_COMMANDS_MAX
            || !commands
                .iter()
                .all(|c| for_session(c) && c.check().is_ok() && !reserved_command_id(&c.id))
        {
            return Err(GatewayCode::BadRequest);
        }
        let same = |h: &Hold| {
            h.session == session
                && h.commands.len() == commands.len()
                && h.commands
                    .iter()
                    .zip(&commands)
                    .all(|(a, b)| a.params == *b)
        };
        let mut placed = false;
        match self.holds.get(&session) {
            Some(h) if h.stop == id => {
                if !same(h) {
                    return Err(GatewayCode::IdReused);
                }
            }
            _ => {
                // A stop already made, whose hold has lifted or been
                // replaced: answered from its record. No hold is placed
                // again and nothing is forwarded.
                if let Some(record) = self.stop_record(&id).await {
                    return if same(&record) {
                        Ok(record)
                    } else {
                        Err(GatewayCode::IdReused)
                    };
                }
                let hold = Hold {
                    session,
                    stop: id,
                    placed_at_ms: now_ms(),
                    commands: commands
                        .into_iter()
                        .map(|params| StopCommand {
                            params,
                            answer: StopAnswer::None,
                        })
                        .collect(),
                    recorded: false,
                    unconfirmed: self.services.is_some(),
                };
                // In force from here: nothing of the owner's is sent to a
                // held session. One bounded store call records it (or the
                // file does) before any command is forwarded. It is
                // published once it is known whether services confirm it.
                self.holds.insert(session, hold);
                self.write_hold(session).await;
                placed = true;
            }
        }
        let pending: Vec<usize> = self.holds[&session]
            .commands
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c.answer, StopAnswer::None | StopAnswer::Gateway { .. }))
            .map(|(i, _)| i)
            .collect();
        // Services confirm the hold before a command goes, or they do not
        // within the time they have, and the stop goes ahead without them.
        let mut confirmed = false;
        if self.holds[&session].unconfirmed && (placed || !pending.is_empty()) {
            self.pass_on_holds();
            if let Some(services) = &mut self.services {
                confirmed = services.confirms().await;
            }
            if confirmed && let Some(h) = self.holds.get_mut(&session) {
                h.unconfirmed = false;
            }
        }
        if confirmed && pending.is_empty() {
            self.write_hold(session).await;
        }
        if placed || confirmed {
            self.publish_hold(session);
        }
        for i in pending {
            let params = self.holds[&session].commands[i].params.clone();
            let answer = match self.forward(params).await {
                Ok(result) => StopAnswer::Result {
                    result: serde_json::to_value(&result).unwrap_or_default(),
                },
                Err(CommandError::Refused(r)) => StopAnswer::Refused {
                    refused: serde_json::to_value(&r).unwrap_or_default(),
                },
                Err(CommandError::Gateway(code)) => StopAnswer::Gateway {
                    code: code_str(code).into(),
                },
            };
            if let Some(h) = self.holds.get_mut(&session) {
                h.commands[i].answer = answer;
            }
            self.record_hold(session).await;
        }
        let hold = self.holds[&session].clone();
        // The waiting messages are marked kept after the commands went: the
        // hold already keeps them back, and marking them takes the store.
        if self.loaded {
            self.settle(session).await;
        }
        Ok(hold)
    }

    /// The record of stop `id`, from this process or the store. A store that
    /// cannot be read answers "none": a new hold is then placed, the
    /// stricter side.
    async fn stop_record(&mut self, id: &str) -> Option<Hold> {
        if let Some(h) = self.stops.get(id) {
            return Some(h.clone());
        }
        match self.store.stop(id).await {
            Ok(found) => found,
            Err(e) => {
                self.report("stop_record", "store_unavailable", e.to_string());
                None
            }
        }
    }

    /// Writes the session's hold and publishes it.
    async fn record_hold(&mut self, session: u64) {
        self.write_hold(session).await;
        self.publish_hold(session);
    }

    fn publish_hold(&self, session: u64) {
        let hold = self.holds.get(&session).cloned();
        self.publish(Update::Hold { session, hold });
    }

    /// Writes the session's hold to the store, or else to the file.
    async fn write_hold(&mut self, session: u64) {
        let Some(h) = self.holds.get(&session).cloned() else {
            return;
        };
        let was_in_file = !h.recorded;
        match self.store.put_hold(&h).await {
            Ok(()) => {
                if let Some(h) = self.holds.get_mut(&session) {
                    h.recorded = true;
                }
                if was_in_file {
                    self.write_file();
                }
            }
            Err(e) => {
                self.report("hold_record", "store_unavailable", e.to_string());
                if let Some(h) = self.holds.get_mut(&session) {
                    h.recorded = false;
                }
                if !self.write_file() {
                    self.report(
                        "hold_record",
                        "hold_not_recorded",
                        format!("the hold on session {session} is in memory only"),
                    );
                }
            }
        }
        if let Some(h) = self.holds.get(&session) {
            self.stops.insert(h.stop.clone(), h.clone());
        }
    }
}

/// Waits until services confirm more holds; for ever without services.
async fn confirmation(services: &mut Option<HoldLink>) {
    match services {
        Some(services) => services.changed().await,
        None => std::future::pending().await,
    }
}

/// Runs a blocking kernel call; `None` if its task failed.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

/// Starts the engine on its own task over the kernel, and returns its
/// handle. The live feed is subscribed before the engine reads anything.
///
/// The hold file is read first. A file that exists and cannot be read or
/// parsed is an error, and the gateway does not start: running without its
/// holds would send what a stop kept back, and the next rewrite would
/// destroy them. The operator repairs or removes the file.
pub fn spawn(
    store: Outbox,
    kernel: Kernel,
    file: HoldFile,
    services: Option<HoldLink>,
    diag: DiagnosticSink,
    tick: Duration,
) -> Result<Deliverer, String> {
    let file_holds = file.read().map_err(|e| format!("the hold file: {e}"))?;
    let live = kernel.live();
    let (engine, handle, rx) = Engine::new(store, Arc::new(kernel), file, services, diag);
    tokio::spawn(engine.run(file_holds, rx, live, tick));
    Ok(handle)
}

#[cfg(test)]
#[path = "tests/deliver.rs"]
mod tests;
