//! The session inbox: the one queue of input for existing sessions that did
//! not come from the owner (application spec, section 5.1; slice 18).
//!
//! **Here is the queue and how a creator uses it**: hand a row over, read it,
//! list what is undelivered, cancel a key and remove a group. What may be sent
//! for a row, and when, is in [`attempts`], and [`deliver`] sends it,
//! over [`connections`]. Nothing in this process hands a row over yet.
//!
//! A *creator* is the module or the caller that hands rows over: rooms, the
//! pull-request watch, the orchestrator. The caller of these functions says
//! which one it is, so whoever takes a request from outside this process sets
//! it from the credential and never from the request. Keys and groups are
//! each creator's own.
//!
//! - **Once for each key.** The same hand-over made again gives the same row.
//!   The same key with anything else in it is refused, and never answered
//!   with a row that says something different.
//! - **A refusal stores nothing.** Its reason is one of [`Refusal`], which
//!   also says whether it is final ([`Refusal::is_final`]). After one that is
//!   not, the same hand-over may be made again and is judged anew.
//! - **A session that cannot take it is refused**: one that is closed, which
//!   is final, and one that services do not know, which is not. Services know
//!   the sessions that the gateway has forwarded ([`crate::channel`]), and
//!   that is always a little behind the kernel: a session that was opened a
//!   moment ago is refused as unknown until its first event arrives. Before
//!   the exchange with the gateway is complete nothing can be said of such a
//!   session, and the hand-over has no answer.
//! - **A group has a generation**, which every hand-over names. Removing the
//!   group ends it, so what is handed over late for a removed group is
//!   refused.
//! - **A withdrawal is answered once.** Cancelling a key and removing a group
//!   say what became of each row ([`Withdrawn`]), and say the same when
//!   repeated. A creator that was told "unknown" reads the row to learn how
//!   it ended.
//! - **One order.** Every write takes the same lock (`inbox/tables.rs`), so
//!   each sees every one before it: a cancel and a hand-over of one key
//!   cannot both succeed, and two hand-overs cannot both take the last place
//!   under a limit.
//!
//! An error says that the store did not answer. It says nothing of whether
//! the write was made: the caller makes the same request again.

pub mod attempts;
pub mod connections;
pub mod deliver;
pub(crate) mod tables;

pub(crate) use tables::MemoryInbox;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::{GeneralId, OpId, SessionId, TurnId};
use mitzo_client_transport::state::SessionStateName;

use crate::channel::Channel;
use crate::store::Store;
use tables::Tables;

/// The most bytes a row's text may have: the kernel's own limit on the
/// content of one input. The kernel counts more than the text, so it may
/// still refuse one that is accepted here.
pub const TEXT_MAX: usize = 1 << 20;

/// The most bytes a row's text may have as the JSON that it is sent in. The
/// kernel ends a connection on which a line has more than 4 MiB, and a control
/// character takes six bytes there. Without this, a row that it can never read
/// would end the connection each time.
const ESCAPED_MAX: usize = 3 << 20;

fn escaped_len(text: &str) -> usize {
    serde_json::Value::from(text).to_string().len()
}

/// What a creator asks to have delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOver {
    /// The creator's own key for it.
    pub key: GeneralId,
    /// The group it belongs to, as [`Store::inbox_group`] made it.
    pub group: GeneralId,
    /// The group's generation, as the creator learned it there.
    pub generation: u64,
    /// The session it is for.
    pub session: SessionId,
    /// The text, delivered unchanged.
    pub text: String,
    /// For input from an agent, the tool operation that made it: the kernel
    /// sets the input's origin from it. Without one the input comes from this
    /// process's service.
    pub operation: Option<OpId>,
    /// Whether it may go into a running turn.
    pub may_steer: bool,
    /// When it is due, in milliseconds since the Unix epoch. It is not to be
    /// delivered before that.
    pub not_before: Option<u64>,
    /// The most rows that may be undelivered for this group and session, this
    /// one included.
    pub limit: Option<u32>,
}

/// A row of the inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its ID, which the IDs of its commands are made from.
    pub id: String,
    /// What was handed over.
    pub given: HandOver,
    /// What became of it.
    pub state: State,
}

/// What became of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// It waits. No command for it can have reached the kernel.
    Pending,
    /// A command for it was handed over and has no answer, so it may have
    /// been delivered.
    Unanswered,
    /// It was delivered.
    Delivered(Input),
    /// The kernel refused it, for this reason.
    Refused(String),
    /// It was withdrawn, and never delivered.
    Cancelled,
}

impl State {
    /// Whether it counts against a limit. One that may have been delivered
    /// does, until that is settled.
    fn undelivered(&self) -> bool {
        matches!(self, State::Pending | State::Unanswered)
    }

    /// What a creator that withdraws the row now is told.
    fn withdrawn(&self) -> Withdrawn {
        match self {
            State::Pending | State::Refused(_) | State::Cancelled => Withdrawn::Prevented,
            State::Unanswered => Withdrawn::Unknown,
            State::Delivered(_) => Withdrawn::Delivered,
        }
    }
}

/// What a delivered row became in its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    /// A turn or a steer.
    pub kind: InputKind,
    /// Its ID. The kernel's receipt does not carry it, so it is known only
    /// once the session's events have shown it.
    pub id: Option<TurnId>,
}

/// How a row was delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// As a turn of its own.
    Turn,
    /// Into a running turn.
    Steer,
}

/// What a creator is told of a row that it withdraws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Withdrawn {
    /// It was not delivered, and never will be.
    Prevented,
    /// It had been delivered. The row says as what.
    Delivered,
    /// It may have been delivered. The row says how that ended, once it has.
    Unknown,
}

/// Why the inbox refused a request. Nothing was stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The creator has no such group, or it is not at that generation yet.
    UnknownGroup,
    /// The group was removed in the generation the hand-over names.
    GroupRemoved,
    /// The key was cancelled.
    KeyCancelled,
    /// The session is closed or abandoned, which is final.
    SessionClosed,
    /// There is no such session as far as the gateway has forwarded the
    /// kernel's log. Not final: a session that was just opened may not have
    /// been forwarded yet.
    UnknownSession,
    /// The key has a row that was handed over with something else in it.
    KeyReused,
    /// The group has as many undelivered rows for the session as the
    /// hand-over allows.
    OverLimit,
    /// The request breaks a rule of its form, which this names.
    Invalid(&'static str),
}

impl Refusal {
    /// The stable code.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::UnknownGroup => "unknown_group",
            Refusal::GroupRemoved => "group_removed",
            Refusal::KeyCancelled => "key_cancelled",
            Refusal::SessionClosed => "session_closed",
            Refusal::UnknownSession => "unknown_session",
            Refusal::KeyReused => "key_reused",
            Refusal::OverLimit => "over_limit",
            Refusal::Invalid(_) => "invalid",
        }
    }

    /// Whether the same hand-over will be refused for ever. If not, a creator
    /// may make it again, under the same key, and must not take the refusal
    /// to mean that it can never be accepted.
    pub fn is_final(self) -> bool {
        match self {
            Refusal::UnknownGroup | Refusal::UnknownSession | Refusal::OverLimit => false,
            Refusal::GroupRemoved
            | Refusal::KeyCancelled
            | Refusal::SessionClosed
            | Refusal::KeyReused
            | Refusal::Invalid(_) => true,
        }
    }
}

/// The largest number the store keeps.
const NUMBER_MAX: u64 = i64::MAX as u64;

impl HandOver {
    /// The rules of its form.
    fn check(&self) -> Result<(), Refusal> {
        let broken = if self.text.is_empty() {
            "the text is empty"
        } else if self.text.len() > TEXT_MAX {
            "the text is too long"
        } else if escaped_len(&self.text) > ESCAPED_MAX {
            "the text has too many characters that JSON escapes"
        } else if self.text.contains('\0') {
            // PostgreSQL keeps no such character in a text.
            "the text has a NUL character"
        } else if self.not_before.is_some_and(|at| at > NUMBER_MAX) {
            "the time is out of range"
        } else {
            return Ok(());
        };
        Err(Refusal::Invalid(broken))
    }
}

impl Store {
    /// The generation of `creator`'s group `name`, which is made if there is
    /// none. Every hand-over in the group names it.
    pub async fn inbox_group(&self, creator: &Name, name: &GeneralId) -> Result<u64, String> {
        let mut t = Tables::begin(self).await?;
        let generation = match t.generation(creator, name).await? {
            Some(generation) => generation,
            None => {
                t.set_generation(creator, name, 1).await?;
                1
            }
        };
        t.commit().await?;
        Ok(generation)
    }

    /// Stores a row, or gives the one that the same hand-over made before.
    /// The row is stored once this returns it, and its session is looked at.
    /// `channel` is the gateway's, which says whether the exchange that tells
    /// the sessions is complete.
    pub async fn hand_over(
        &self,
        channel: &Channel,
        creator: &Name,
        given: &HandOver,
    ) -> Result<Result<Row, Refusal>, String> {
        if let Err(refusal) = given.check() {
            return Ok(Err(refusal));
        }
        // Asked before the sessions are read, so that the exchange was
        // complete when they were.
        let exchanged = channel.exchanged();
        let mut t = Tables::begin(self).await?;
        let accepted = accept(&mut t, creator, given, exchanged).await?;
        // After a refusal there is nothing to commit.
        t.commit().await?;
        if accepted.is_ok() {
            channel.look_at(given.session);
        }
        Ok(accepted)
    }

    /// The row of `creator`'s `key`, or `None` if no hand-over with that key
    /// was accepted.
    pub async fn inbox_row(&self, creator: &Name, key: &GeneralId) -> Result<Option<Row>, String> {
        Tables::read(self).await?.row(creator, key).await
    }

    /// The undelivered rows of `creator`'s `group`, in the order they came.
    /// Those that may have been delivered are among them.
    pub async fn inbox_undelivered(
        &self,
        creator: &Name,
        group: &GeneralId,
    ) -> Result<Vec<Row>, String> {
        Tables::read(self).await?.undelivered(creator, group).await
    }

    /// Cancels `creator`'s `key`, whether or not it has a row: from here on a
    /// hand-over with that key is refused.
    pub async fn inbox_cancel(&self, creator: &Name, key: &GeneralId) -> Result<Withdrawn, String> {
        let mut t = Tables::begin(self).await?;
        let answer = match t.cancelled(creator, key).await? {
            Some(answer) => answer,
            None => {
                let answer = match t.row(creator, key).await? {
                    Some(row) => withdraw(&mut t, &row.id, &row.state).await?,
                    None => Withdrawn::Prevented,
                };
                t.set_cancelled(creator, key, answer).await?;
                answer
            }
        };
        t.commit().await?;
        Ok(answer)
    }

    /// Ends `generation` of `creator`'s `group`, and says what became of each
    /// of its rows, in the order they came. From here on
    /// [`Store::inbox_group`] gives the group's next generation.
    pub async fn inbox_remove_group(
        &self,
        creator: &Name,
        group: &GeneralId,
        generation: u64,
    ) -> Result<Result<Vec<(GeneralId, Withdrawn)>, Refusal>, String> {
        let mut t = Tables::begin(self).await?;
        let current = match t.generation(creator, group).await? {
            Some(current) if (1..=current).contains(&generation) => current,
            _ => return Ok(Err(Refusal::UnknownGroup)),
        };
        let mut answers = Vec::new();
        for member in t.members(creator, group, generation).await? {
            let answer = match member.removed {
                Some(answer) => answer,
                None => {
                    let answer = withdraw(&mut t, &member.id, &member.state).await?;
                    t.set_removed(&member.id, answer).await?;
                    answer
                }
            };
            answers.push((member.key, answer));
        }
        if generation == current {
            t.set_generation(creator, group, current + 1).await?;
        }
        t.commit().await?;
        Ok(Ok(answers))
    }
}

/// Decides a hand-over, and stores its row if it is accepted.
async fn accept(
    t: &mut Tables,
    creator: &Name,
    given: &HandOver,
    exchanged: bool,
) -> Result<Result<Row, Refusal>, String> {
    if t.cancelled(creator, &given.key).await?.is_some() {
        return Ok(Err(Refusal::KeyCancelled));
    }
    match t.generation(creator, &given.group).await? {
        Some(current) if given.generation == current => {}
        Some(current) if (1..current).contains(&given.generation) => {
            return Ok(Err(Refusal::GroupRemoved));
        }
        _ => return Ok(Err(Refusal::UnknownGroup)),
    }
    if let Some(row) = t.row(creator, &given.key).await? {
        return Ok(if row.given == *given {
            Ok(row)
        } else {
            Err(Refusal::KeyReused)
        });
    }
    let known = t.sessions(&[given.session]).await?;
    match known.get(&given.session).map(|s| s.state) {
        Some(SessionStateName::Closed | SessionStateName::Abandoned) => {
            return Ok(Err(Refusal::SessionClosed));
        }
        Some(_) => {}
        None if exchanged => return Ok(Err(Refusal::UnknownSession)),
        None => {
            return Err(format!(
                "whether there is a session {} is not known: the gateway is not connected, or \
                 services have not caught up with it",
                given.session
            ));
        }
    }
    if let Some(limit) = given.limit {
        // Rows of a removed generation count too: one that may have been
        // delivered is not settled by the removal.
        let undelivered = t.count_undelivered(creator, &given.group, given.session);
        if undelivered.await? >= u64::from(limit) {
            return Ok(Err(Refusal::OverLimit));
        }
    }
    let id: [u8; 16] =
        mitzo_crypto_provider::rand::array().map_err(|e| format!("draw a row's ID: {e}"))?;
    let row = Row {
        id: format!("{:032x}", u128::from_be_bytes(id)),
        given: given.clone(),
        state: State::Pending,
    };
    t.insert(creator, &row).await?;
    Ok(Ok(row))
}

/// Withdraws the row `id`, which is in `state`. One that waits is cancelled,
/// together with an attempt that is stored for it. One that may have been
/// delivered stays as it is, and gets no other attempt if it was not.
pub(crate) async fn withdraw(t: &mut Tables, id: &str, state: &State) -> Result<Withdrawn, String> {
    match state {
        State::Pending => {
            t.withdraw_stored(id).await?;
            t.set_state(id, &State::Cancelled).await?;
        }
        State::Unanswered | State::Delivered(_) => t.set_withdrawn(id).await?,
        State::Refused(_) | State::Cancelled => {}
    }
    Ok(state.withdrawn())
}

#[cfg(test)]
impl Store {
    /// Puts the row of `creator`'s `key` in `state`, as a delivery will.
    pub(crate) async fn set_inbox_state(&self, creator: &Name, key: &GeneralId, state: State) {
        let mut t = Tables::begin(self).await.expect("begins");
        let row = t.row(creator, key).await.expect("reads").expect("a row");
        t.set_state(&row.id, &state).await.expect("writes");
        t.commit().await.expect("commits");
    }
}
