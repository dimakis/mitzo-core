//! The attempts to deliver a row of the inbox, and the rules for them
//! (application spec, section 5.1). Nothing is sent from here: whoever sends
//! ([`super::deliver`]) asks this module what to send, and tells it what came
//! of it.
//!
//! An attempt is one whole command with an ID of its own
//! ([`AttemptId::command`]). It is stored before it can leave, so what is sent
//! again after its answer was lost is the same command, which the kernel
//! answers with the original receipt. Its moments are each a write:
//!
//! 1. **Stored** ([`Store::attempt_next`]), together with the "go" of the
//!    creator's [`Check`]. It has not left.
//! 2. **Handed over** ([`Store::attempt_hand_over`]), just before it is sent.
//!    That step looks at everything again, and needs a [`Pass`]. From here it
//!    may have arrived.
//! 3. **Answered** ([`Store::attempt_answered`]), or shown by the kernel's log
//!    to have been admitted, whichever comes first.
//!
//! - **After a refusal the next attempt is a new command** with a new ID. The
//!   refusal says whether there is one ([`waits`]). It is made on the
//!   session's next event: nothing here tries again by itself.
//! - **After a lost answer the same command goes again**
//!   ([`Store::attempt_recover`]) if the creator's check still says go, or once
//!   what the command names has passed ([`Fence`]), when a repeat can admit
//!   nothing any more.
//! - **A repeat is for the caller and the store generation it was made for.**
//!   The kernel forgets its receipts when its log is rotated, and refuses every
//!   command of the generation before as `stale`, also one it had admitted. So
//!   an attempt that has no answer by then is never sent again, and its row
//!   stays [`State::Unanswered`]: nobody can say any more. Its session is
//!   closed, or the log could not have been rotated.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::Arc;

use mitzo_client_events::event::Event;
use mitzo_client_events::ids::Origin;
use mitzo_client_events::{LoggedEvent, Name};
use mitzo_client_transport::ids::{GeneralId, SessionId, TurnId};
use mitzo_client_transport::state::{SessionStateName, TurnStateName};
use mitzo_client_transport::wire::{
    CallerName, Command, CommandParams, CommandRefusalCode as Code, CommandResult,
};

use super::tables::{Entry, Tables, stored, write};
use super::{Input, InputKind, Row, State};
use crate::channel::Pass;
use crate::channel::wire::SessionNow;
use crate::store::Store;

/// The prefix of every command ID the inbox makes.
const PREFIX: &str = "in.";

/// The refusal of a row whose session is closed or gone: the kernel's own
/// word for it.
pub(super) const CLOSED: &str = "closed";

/// What is kept of a steer that the kernel admitted and then, for certain, did
/// not write into its turn. It is no refusal of the kernel's, but it ends the
/// attempt as one does.
const NOT_DELIVERED: &str = "not_delivered";

/// Which attempt: a row, and the attempt's number among the row's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AttemptId {
    /// The row's ID.
    pub row: String,
    /// Counted from 1.
    pub number: u32,
}

impl AttemptId {
    /// The ID of its command at the kernel. The events that the command's step
    /// wrote carry it.
    pub fn command(&self) -> String {
        format!("{PREFIX}{}.{}", self.row, self.number)
    }

    fn of_command(id: &str) -> Option<Self> {
        let (row, number) = id.strip_prefix(PREFIX)?.rsplit_once('.')?;
        let named = AttemptId {
            row: row.to_owned(),
            number: number.parse().ok()?,
        };
        (named.command() == id).then_some(named)
    }
}

/// What an attempt's command names, so that it cannot be admitted after that
/// has passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fence {
    /// A turn names the session's revision.
    Turn {
        /// It.
        revision: u64,
    },
    /// A steer names the turn it goes into, and the instance. The session's
    /// revision says nothing of it.
    Steer {
        /// The turn.
        turn: TurnId,
        /// The instance.
        instance: u32,
    },
}

impl Fence {
    fn kind(self) -> InputKind {
        match self {
            Fence::Turn { .. } => InputKind::Turn,
            Fence::Steer { .. } => InputKind::Steer,
        }
    }

    /// Whether `now` shows that it has passed.
    fn passed(self, now: Option<&SessionNow>) -> bool {
        let Some(now) = now else { return true };
        match self {
            Fence::Turn { revision } => now.revision != revision,
            Fence::Steer { turn, instance } => {
                now.instance != instance || now.turn.as_ref().map(|t| t.turn) != Some(turn)
            }
        }
    }
}

/// How far an attempt has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptState {
    /// Its command is stored, and has not left.
    Stored,
    /// It may have reached the kernel, and there is no answer.
    HandedOver,
    /// The kernel admitted it.
    Admitted,
    /// The kernel refused it, for this reason.
    Refused(String),
    /// It was taken back before it left, and never goes.
    Withdrawn,
}

/// One attempt, as the creator of its row may read it. What the input became
/// is on the row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// Which it is.
    pub id: AttemptId,
    /// Who sends it.
    pub caller: CallerName,
    /// The generation of the kernel's store it is for.
    pub generation: u64,
    /// What it names.
    pub fence: Fence,
    /// How far it has come.
    pub state: AttemptState,
}

/// A connection to the kernel, as an attempt names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    /// Who it is authenticated as.
    pub caller: CallerName,
    /// The installation's owner.
    pub owner: GeneralId,
    /// The generation of the kernel's store.
    pub generation: u64,
}

/// The connections there are now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Senders {
    /// A service's, for input that no agent made.
    pub service: Option<Sender>,
    /// The tool provider's, for input that comes from a tool call of an
    /// agent's: only the provider that served the call may name it.
    pub provider: Option<Sender>,
}

impl Senders {
    /// The one that sends `row`, if it is there.
    fn of(&self, row: &Row) -> Option<&Sender> {
        match row.given.operation {
            Some(_) => self.provider.as_ref(),
            None => self.service.as_ref(),
        }
    }
}

/// Why a [`Check`] is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    /// A new attempt is about to be stored.
    New,
    /// An attempt that is stored is about to be handed over.
    HandOver,
    /// An attempt that was handed over has no answer, and is about to be sent
    /// again. If it arrived the first time, that changes nothing.
    Recovery,
}

/// What a [`Check`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// It may go.
    Go,
    /// Not now. The creator has the row looked at again when that changes.
    Wait,
    /// It is not to be delivered any more. A row that may have been delivered
    /// stays so until that is settled.
    Drop,
}

/// What a [`Check`] answers, later.
pub type Asked<'a> = Pin<Box<dyn Future<Output = Result<Verdict, String>> + Send + 'a>>;

/// The rule of a creator for its own rows, asked before every attempt.
///
/// It runs inside the write that its answer decides, so what it reads is
/// current then. What it writes is one write with its answer, and **is kept
/// whatever it answers**: a rule can note why a row does not go. So it is to
/// take what an attempt uses up only when it answers [`Verdict::Go`]. An
/// attempt is stored, handed over or repeated if and only if it does.
pub trait Check: Send + Sync {
    /// Whether `row` may go now. An error says that the store did not answer;
    /// nothing is written then, by the check or by the inbox.
    fn ask<'a>(&'a self, tables: &'a mut Tables, row: &'a Row, case: Case) -> Asked<'a>;
}

/// The checks there are, by creator. A creator without one has no rule: its
/// rows may always go.
#[derive(Clone, Default)]
pub struct Checks(BTreeMap<Name, Arc<dyn Check>>);

impl std::fmt::Debug for Checks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Checks {
    /// Adds the check of `creator`'s rows.
    pub fn with(mut self, creator: Name, check: Arc<dyn Check>) -> Self {
        self.0.insert(creator, check);
        self
    }

    async fn ask(&self, t: &mut Tables, entry: &Entry, case: Case) -> Result<Verdict, String> {
        match self.0.get(&entry.creator) {
            Some(check) => check
                .ask(t, &entry.row, case)
                .await
                .map_err(|e| format!("the rule of {}: {e}", entry.creator)),
            None => Ok(Verdict::Go),
        }
    }
}

/// What to do with a stored attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandedOver {
    /// It is recorded as handed over: send this now, while the pass is held.
    Send(Box<CommandParams>),
    /// It was taken back, and does not go. Something else may.
    Again,
    /// Nothing goes to this session now.
    Stop,
}

/// Whether the kernel refused because of itself, and not of the session. It
/// has written nothing, and that says nothing against the row. No event of the
/// session's tells that it is over.
pub(super) fn of_the_kernel(code: Code) -> bool {
    matches!(
        code,
        Code::Capacity | Code::Reservation | Code::SelfTest | Code::IdentifierUnavailable
    )
}

/// Whether a row that was refused like this waits for something to change, or
/// is refused for good.
fn waits(code: Code, kind: InputKind) -> bool {
    match code {
        // The session, as the kernel has it, is not as it was known here; or
        // it cannot take an input until something in it changes.
        Code::Stale
        | Code::Busy
        | Code::NoRunningTurn
        | Code::SteerPending
        | Code::Unavailable
        | Code::OutcomeUnknown => true,
        // It goes as a turn instead (`may_steer`).
        Code::Unsupported | Code::Limit => kind == InputKind::Steer,
        _ => of_the_kernel(code),
    }
}

/// Whether `row` may go into the running turn `turn`, after `before`.
fn may_steer(row: &Row, before: &[Attempt], turn: TurnId) -> bool {
    let in_turn_only = [Code::Unsupported.code(), Code::Limit.code()];
    row.given.may_steer
        && !before.iter().any(|a| match (a.fence, &a.state) {
            (Fence::Steer { turn: t, .. }, AttemptState::Refused(why)) => {
                why == NOT_DELIVERED || (t == turn && in_turn_only.contains(&why.as_str()))
            }
            _ => false,
        })
}

/// How `row` can go to the session as it is now, if it can.
fn way(now: &SessionNow, row: &Row, before: &[Attempt]) -> Option<Fence> {
    if !matches!(
        now.state,
        SessionStateName::Open | SessionStateName::Quiesced
    ) {
        return None;
    }
    let turn = now.turn.as_ref();
    match turn.filter(|t| t.state != TurnStateName::Ended) {
        None => Some(Fence::Turn {
            revision: now.revision,
        }),
        Some(t)
            if t.state == TurnStateName::Running
                && !now.steer_pending
                && may_steer(row, before, t.turn) =>
        {
            Some(Fence::Steer {
                turn: t.turn,
                instance: now.instance,
            })
        }
        Some(_) => None,
    }
}

/// The command of an attempt: always the same for the same attempt.
fn command(attempt: &Attempt, row: &Row, owner: &GeneralId) -> Result<CommandParams, String> {
    let given = &row.given;
    let (session, operation) = (given.session, given.operation);
    let command = match attempt.fence {
        Fence::Turn { revision } => Command::SubmitTurn {
            session,
            expect: revision,
            prompt: given.text.clone(),
            start: None,
            seed: None,
            operation,
            expect_policy: None,
        },
        Fence::Steer { turn, instance } => Command::SteerTurn {
            session,
            turn,
            instance,
            text: given.text.clone(),
            operation,
            expect_policy: None,
        },
    };
    Ok(CommandParams {
        id: stored(&attempt.id.command())?,
        owner: owner.clone(),
        generation: attempt.generation,
        command,
    })
}

impl Store {
    /// The attempts of `creator`'s `key`, oldest first.
    pub async fn inbox_attempts(
        &self,
        creator: &Name,
        key: &GeneralId,
    ) -> Result<Vec<Attempt>, String> {
        let t = Tables::read(self).await?;
        match t.row(creator, key).await? {
            Some(row) => t.attempts(&row.id).await,
            None => Ok(Vec::new()),
        }
    }

    /// The attempt to hand over next to `session`: one that is stored already,
    /// or a new one for the first waiting row that can go. `now` is in
    /// milliseconds since the Unix epoch.
    pub async fn attempt_next(
        &self,
        session: SessionId,
        now: u64,
        senders: &Senders,
        checks: &Checks,
    ) -> Result<Option<AttemptId>, String> {
        let mut t = Tables::begin(self).await?;
        let live = t.live(session).await?;
        if let Some(a) = live.iter().find(|a| a.state == AttemptState::Stored) {
            return Ok(Some(a.id.clone()));
        }
        let Some(known) = t.sessions(&[session]).await?.remove(&session) else {
            return Ok(None);
        };
        let mut next = None;
        for id in t.waiting(session).await? {
            let entry = t.entry(&id).await?;
            let row = &entry.row;
            let Some(sender) = senders.of(row) else {
                continue;
            };
            if row.given.not_before.is_some_and(|due| due > now) {
                continue;
            }
            let before = t.attempts(&id).await?;
            let Some(fence) = way(&known, row, &before) else {
                continue;
            };
            match checks.ask(&mut t, &entry, Case::New).await? {
                Verdict::Go => {}
                Verdict::Wait => continue,
                Verdict::Drop => {
                    t.set_state(&id, &State::Cancelled).await?;
                    continue;
                }
            }
            let last = before.last().map_or(0, |a| a.id.number);
            let attempt = Attempt {
                id: AttemptId {
                    row: id,
                    number: last.checked_add(1).ok_or("a row's attempts ran out")?,
                },
                caller: sender.caller.clone(),
                generation: sender.generation,
                fence,
                state: AttemptState::Stored,
            };
            t.add_attempt(&attempt).await?;
            next = Some(attempt.id);
            break;
        }
        t.commit().await?;
        Ok(next)
    }

    /// Records that the stored attempt `id` is handed over, if everything
    /// still lets it go. After an error nothing may be sent: whether the
    /// hand-over is recorded is not known.
    pub async fn attempt_hand_over(
        &self,
        id: &AttemptId,
        pass: &Pass,
        senders: &Senders,
        checks: &Checks,
    ) -> Result<HandedOver, String> {
        let mut t = Tables::begin(self).await?;
        let attempts = t.attempts(&id.row).await?;
        let Some(attempt) = attempts.iter().find(|a| a.id == *id) else {
            return Err(format!("there is no attempt {}", id.command()));
        };
        if attempt.state != AttemptState::Stored {
            return Ok(HandedOver::Again);
        }
        let entry = t.entry(&id.row).await?;
        let (row, session) = (&entry.row, entry.row.given.session);
        if pass.held(session) {
            return Ok(HandedOver::Stop);
        }
        let known = t.sessions(&[session]).await?.remove(&session);
        let as_stored = |s: &&Sender| (&s.caller, s.generation) == attempt.sender();
        let sender = senders.of(row).filter(as_stored);
        let way = known.and_then(|now| way(&now, row, &attempts));
        // A rule is asked only if everything else lets the attempt go.
        let verdict = if sender.is_some() && way == Some(attempt.fence) {
            Some(checks.ask(&mut t, &entry, Case::HandOver).await?)
        } else {
            None
        };
        let Some((sender, Verdict::Go)) = sender.zip(verdict) else {
            t.set_attempt(id, &AttemptState::Withdrawn).await?;
            if verdict == Some(Verdict::Drop) {
                t.set_state(&id.row, &State::Cancelled).await?;
            }
            t.commit().await?;
            return Ok(match verdict {
                Some(Verdict::Wait) => HandedOver::Stop,
                _ => HandedOver::Again,
            });
        };
        let params = command(attempt, row, &sender.owner)?;
        t.set_attempt(id, &AttemptState::HandedOver).await?;
        t.set_state(&id.row, &State::Unanswered).await?;
        t.commit().await?;
        Ok(HandedOver::Send(Box::new(params)))
    }

    /// An attempt for `session` that was handed over and has no answer, and
    /// may be sent again now, with its command.
    pub async fn attempt_recover(
        &self,
        session: SessionId,
        pass: &Pass,
        senders: &Senders,
        checks: &Checks,
    ) -> Result<Option<(AttemptId, CommandParams)>, String> {
        let mut t = Tables::begin(self).await?;
        let known = t.sessions(&[session]).await?.remove(&session);
        let mut again = None;
        for attempt in &t.live(session).await? {
            if attempt.state != AttemptState::HandedOver {
                continue;
            }
            let entry = t.entry(&attempt.id.row).await?;
            let Some(sender) = senders
                .of(&entry.row)
                .filter(|s| (&s.caller, s.generation) == attempt.sender())
            else {
                continue;
            };
            let goes = attempt.fence.passed(known.as_ref())
                || (!entry.withdrawn
                    && !pass.held(session)
                    && checks.ask(&mut t, &entry, Case::Recovery).await? == Verdict::Go);
            if goes {
                let params = command(attempt, &entry.row, &sender.owner)?;
                again = Some((attempt.id.clone(), params));
                break;
            }
        }
        // Also when nothing goes: a check may have written why.
        t.commit().await?;
        Ok(again)
    }

    /// Records what the kernel answered to the attempt `id`. Not to be called
    /// when there was no answer.
    ///
    /// Says whether something else may go to the session at once. If not, the
    /// kernel is ahead of what is known here, or cannot take an input now, and
    /// what changes that is still to come.
    pub async fn attempt_answered(
        &self,
        id: &AttemptId,
        answer: &Result<CommandResult, Code>,
    ) -> Result<bool, String> {
        let why = match answer {
            Ok(CommandResult::Admitted { .. } | CommandResult::Duplicate { .. }) => None,
            Ok(CommandResult::NoEffect) => Some(("no_effect", false)),
            // The kernel is stopping, and cannot tell whether its record is
            // there. The next start can: this stays without an answer.
            Err(Code::StorageFailed) => return Ok(false),
            Err(code) => Some((code.code(), true)),
        };
        let mut t = Tables::begin(self).await?;
        let Some(attempt) = t.attempt(id).await? else {
            return Err(format!("there is no attempt {}", id.command()));
        };
        let session = t.entry(&id.row).await?.row.given.session;
        let known = t.sessions(&[session]).await?.remove(&session);
        let passed = attempt.fence.passed(known.as_ref());
        // The log may have shown it before the answer came.
        if attempt.state != AttemptState::HandedOver {
            return Ok(passed);
        }
        let kind = attempt.fence.kind();
        let more = match why {
            None => {
                t.set_attempt(id, &AttemptState::Admitted).await?;
                let input = Input { kind, id: None };
                t.set_state(&id.row, &State::Delivered(input)).await?;
                passed
            }
            Some((why, refused)) => {
                let waits = refused && answer.as_ref().is_err_and(|code| waits(*code, kind));
                t.refused(id, why, waits).await?;
                // The session may have closed while there was no answer, and
                // then no event of its comes to wait for.
                t.refuse_closed().await?;
                passed || !waits
            }
        };
        t.commit().await?;
        Ok(more)
    }
}

/// Takes from the kernel's log what became of the inbox's attempts. An event
/// carries the ID of the command whose step wrote it.
pub(crate) async fn learn(t: &mut Tables, events: &[LoggedEvent]) -> Result<(), String> {
    for e in events {
        let (kind, input, origin) = match &e.event {
            Event::TurnWaiting(d) => (InputKind::Turn, d.turn.as_str(), &d.origin),
            Event::TurnStarted(d) if d.from_steer.is_none() => {
                (InputKind::Turn, d.turn.as_str(), &d.origin)
            }
            Event::TurnSteer(d) => (InputKind::Steer, d.steer.as_str(), &d.origin),
            Event::SteerNotDelivered(d) => {
                // It was never written, so it goes again, as a turn.
                if let Some(id) = t.steered(d.steer.as_str()).await? {
                    t.refused(&id, NOT_DELIVERED, true).await?;
                }
                continue;
            }
            _ => continue,
        };
        let command = e.command_id.as_ref().map(|c| c.as_str());
        let Some(id) = command.and_then(AttemptId::of_command) else {
            continue;
        };
        let Some(attempt) = t.attempt(&id).await? else {
            continue;
        };
        // A command's ID is its caller's own: another may have used the same.
        let ours = match (&attempt.caller, origin) {
            (CallerName::Service(by), Origin::Service(name)) => by == name,
            (CallerName::Provider(_), Origin::Agent(_)) => true,
            _ => false,
        };
        // The log is right also after a refusal: a command that had been
        // admitted is refused when it is repeated, if its caller may not
        // reach the session any more.
        let admitted = !matches!(
            attempt.state,
            AttemptState::Stored | AttemptState::Withdrawn
        );
        if ours && admitted && kind == attempt.fence.kind() {
            t.set_attempt(&id, &AttemptState::Admitted).await?;
            let id_of_input = Some(stored(input)?);
            let input = Input {
                kind,
                id: id_of_input,
            };
            t.set_state(&id.row, &State::Delivered(input)).await?;
        }
    }
    Ok(())
}

impl Attempt {
    fn sender(&self) -> (&CallerName, u64) {
        (&self.caller, self.generation)
    }
}

/// The columns [`decode`] reads.
const COLUMNS: &str = "a.row_id, a.number, a.caller, a.generation AS store_generation, a.kind, \
     a.revision, a.turn, a.instance, a.state AS attempt_state, a.refusal AS attempt_refusal";

fn decode(r: &tokio_postgres::Row) -> Result<Attempt, String> {
    let named = |column: &str| -> Result<&str, String> {
        r.get::<_, Option<&str>>(column)
            .ok_or_else(|| format!("an attempt is stored without its {column}"))
    };
    Ok(Attempt {
        id: AttemptId {
            row: r.get("row_id"),
            number: u32::try_from(r.get::<_, i64>("number"))
                .map_err(|e| format!("a stored attempt's number: {e}"))?,
        },
        caller: stored(r.get("caller"))?,
        generation: stored(r.get("store_generation"))?,
        fence: match r.get::<_, &str>("kind") {
            "turn" => Fence::Turn {
                revision: stored(named("revision")?)?,
            },
            "steer" => Fence::Steer {
                turn: stored(named("turn")?)?,
                instance: r
                    .get::<_, Option<i64>>("instance")
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("a steer is stored without its instance")?,
            },
            other => return Err(format!("an unknown kind of attempt {other:?} is stored")),
        },
        state: match r.get::<_, &str>("attempt_state") {
            "stored" => AttemptState::Stored,
            "handed_over" => AttemptState::HandedOver,
            "admitted" => AttemptState::Admitted,
            "refused" => AttemptState::Refused(named("attempt_refusal")?.to_owned()),
            "withdrawn" => AttemptState::Withdrawn,
            other => return Err(format!("an unknown state {other:?} is stored")),
        },
    })
}

/// A state as its two columns: `state`, `refusal`.
fn encode(state: &AttemptState) -> (&'static str, Option<&str>) {
    match state {
        AttemptState::Stored => ("stored", None),
        AttemptState::HandedOver => ("handed_over", None),
        AttemptState::Admitted => ("admitted", None),
        AttemptState::Refused(why) => ("refused", Some(why)),
        AttemptState::Withdrawn => ("withdrawn", None),
    }
}

impl Tables {
    /// Ends the attempt `id` without a delivery. Its row waits for another if
    /// `waits`, unless it was withdrawn.
    async fn refused(&mut self, id: &AttemptId, why: &str, waits: bool) -> Result<(), String> {
        let state = if self.entry(&id.row).await?.withdrawn {
            State::Cancelled
        } else if waits {
            State::Pending
        } else {
            State::Refused(why.to_owned())
        };
        self.set_attempt(id, &AttemptState::Refused(why.to_owned()))
            .await?;
        self.set_state(&id.row, &state).await
    }

    /// Takes back the attempt of `row` that is stored, if there is one.
    pub(super) async fn withdraw_stored(&mut self, row: &str) -> Result<(), String> {
        for a in self.attempts(row).await? {
            if a.state == AttemptState::Stored {
                self.set_attempt(&a.id, &AttemptState::Withdrawn).await?;
            }
        }
        Ok(())
    }

    /// Every attempt of `row`, oldest first.
    async fn attempts(&self, row: &str) -> Result<Vec<Attempt>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_attempts a \
                     WHERE a.row_id = $1 ORDER BY a.number"
                );
                c.query(&sql, &[&row])
                    .await
                    .map_err(|e| format!("read a row's attempts: {e}"))?
                    .iter()
                    .map(decode)
                    .collect()
            }
            Tables::Memory(m) => Ok(m
                .attempts
                .iter()
                .filter(|a| a.id.row == row)
                .cloned()
                .collect()),
        }
    }

    async fn attempt(&self, id: &AttemptId) -> Result<Option<Attempt>, String> {
        let all = self.attempts(&id.row).await?;
        Ok(all.into_iter().find(|a| a.id == *id))
    }

    /// The attempts for `session` that are stored or have no answer, in the
    /// order of their rows.
    async fn live(&self, session: SessionId) -> Result<Vec<Attempt>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_attempts a \
                     JOIN services.inbox_rows r ON r.id = a.row_id \
                     WHERE r.session = $1 AND r.state IN ('pending', 'unanswered') \
                     AND a.state IN ('stored', 'handed_over') ORDER BY r.seq"
                );
                c.query(&sql, &[&session.to_string()])
                    .await
                    .map_err(|e| format!("read a session's attempts: {e}"))?
                    .iter()
                    .map(decode)
                    .collect()
            }
            Tables::Memory(m) => {
                let of = |e: &Entry| {
                    let live = |a: &&Attempt| {
                        a.id.row == e.row.id
                            && matches!(a.state, AttemptState::Stored | AttemptState::HandedOver)
                    };
                    m.attempts.iter().find(live).cloned()
                };
                let rows = m.rows.iter().filter(|e| e.row.given.session == session);
                Ok(rows.filter_map(of).collect())
            }
        }
    }

    /// The attempt that was admitted as the steer `steer`, if it was one of
    /// the inbox's.
    async fn steered(&self, steer: &str) -> Result<Option<AttemptId>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_attempts a \
                     JOIN services.inbox_rows r ON r.id = a.row_id \
                     WHERE r.input_kind = 'steer' AND r.input = $1 AND a.state = 'admitted'"
                );
                let found = c
                    .query_opt(&sql, &[&steer])
                    .await
                    .map_err(|e| format!("look for a steer: {e}"))?;
                Ok(found.map(|r| decode(&r)).transpose()?.map(|a| a.id))
            }
            Tables::Memory(m) => {
                let input = State::Delivered(Input {
                    kind: InputKind::Steer,
                    id: Some(stored(steer)?),
                });
                let row = m.rows.iter().find(|e| e.row.state == input);
                let admitted = |a: &&Attempt| {
                    row.is_some_and(|e| e.row.id == a.id.row) && a.state == AttemptState::Admitted
                };
                Ok(m.attempts.iter().find(admitted).map(|a| a.id.clone()))
            }
        }
    }

    async fn add_attempt(&mut self, a: &Attempt) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let (kind, revision, turn, instance) = match a.fence {
                    Fence::Turn { revision } => ("turn", Some(revision.to_string()), None, None),
                    Fence::Steer { turn, instance } => (
                        "steer",
                        None,
                        Some(turn.to_string()),
                        Some(i64::from(instance)),
                    ),
                };
                let (state, refusal) = encode(&a.state);
                write(
                    c,
                    "write an attempt",
                    "INSERT INTO services.inbox_attempts \
                     (row_id, number, caller, generation, kind, revision, turn, instance, state, \
                      refusal) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                    &[
                        &a.id.row,
                        &i64::from(a.id.number),
                        &a.caller.to_string(),
                        &a.generation.to_string(),
                        &kind,
                        &revision,
                        &turn,
                        &instance,
                        &state,
                        &refusal,
                    ],
                )
                .await
            }
            Tables::Memory(m) => {
                m.attempts.push(a.clone());
                Ok(())
            }
        }
    }

    async fn set_attempt(&mut self, id: &AttemptId, state: &AttemptState) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let (state, refusal) = encode(state);
                write(
                    c,
                    "write an attempt's state",
                    "UPDATE services.inbox_attempts SET state = $3, refusal = $4 \
                     WHERE row_id = $1 AND number = $2",
                    &[&id.row, &i64::from(id.number), &state, &refusal],
                )
                .await
            }
            Tables::Memory(m) => {
                let held = m.attempts.iter_mut().find(|a| a.id == *id);
                held.ok_or_else(|| format!("there is no attempt {}", id.command()))?
                    .state = state.clone();
                Ok(())
            }
        }
    }
}
