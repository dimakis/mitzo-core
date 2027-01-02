//! What the gateway's channel keeps, and the one way it is written: the
//! sessions' states with the cursor they are at, and the owner's changes with
//! their answers (`migrations/0004_gateway_channel.sql`).
//!
//! They are in the inbox's transactions ([`Tables`]), under its one lock. So
//! a hand-over sees a session's state as of one moment, and a change's effect
//! and its answer are one write. What the events say of the inbox's own rows
//! is written with the cursor too: which were delivered, and which wait for a
//! session that has closed.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_client_events::event::Event;
use mitzo_client_events::{Cursor, LoggedEvent};
use mitzo_client_transport::ids::{GeneralId, SessionId, TurnId};
use mitzo_client_transport::state::{SessionStateName, TurnStateName, TurnView};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::wire::{Answer, Change, SessionNow};
use crate::inbox::attempts::learn as learn_attempts;
use crate::inbox::tables::{Tables, stored, write};
use crate::inbox::{State, Withdrawn, withdraw};
use crate::store::Store;

/// Why forwarded events were not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotApplied {
    /// They do not follow what is stored. Nothing of the feed is stored any
    /// more, so the gateway sends every session's state next.
    Gap(String),
    /// The store did not answer. The gateway sends them again.
    Store(String),
}

impl From<String> for NotApplied {
    fn from(e: String) -> Self {
        NotApplied::Store(e)
    }
}

impl Store {
    /// Where the sessions' states are in the kernel's log, if there are any.
    pub async fn session_cursor(&self) -> Result<Option<Cursor>, String> {
        Tables::read(self).await?.feed().await
    }

    /// What is known of `session`.
    pub async fn session(&self, session: SessionId) -> Result<Option<SessionNow>, String> {
        let known = Tables::read(self).await?.sessions(&[session]).await?;
        Ok(known.into_values().next())
    }

    /// Replaces every session's state, as of `cursor`.
    pub async fn set_sessions(
        &self,
        sessions: &[SessionNow],
        cursor: Cursor,
    ) -> Result<(), String> {
        let mut t = Tables::begin(self).await?;
        t.replace_sessions(sessions).await?;
        t.refuse_closed().await?;
        t.set_feed(Some(cursor)).await?;
        t.commit().await
    }

    /// Applies the events that follow `after`, and stores what they changed
    /// together with `next`.
    pub async fn follow_sessions(
        &self,
        after: Cursor,
        events: &[LoggedEvent],
        next: Cursor,
    ) -> Result<(), NotApplied> {
        let mut t = Tables::begin(self).await?;
        let at = t.feed().await?;
        let learned = if at == Some(after) {
            let named: Vec<SessionId> = named_by(events).into_iter().collect();
            let before = t.sessions(&named).await?;
            fold(before, events)
        } else {
            Err(format!("events after {after:?} came at {at:?}"))
        };
        match learned {
            Ok(changed) => {
                for session in &changed {
                    t.put_session(session).await?;
                }
                learn_attempts(&mut t, events).await?;
                let ended = |s: &SessionNow| {
                    matches!(
                        s.state,
                        SessionStateName::Closed | SessionStateName::Abandoned
                    )
                };
                if changed.iter().any(ended) {
                    t.refuse_closed().await?;
                }
                t.set_feed(Some(next)).await?;
                t.commit().await?;
                Ok(())
            }
            Err(gap) => {
                t.set_feed(None).await?;
                t.commit().await?;
                Err(NotApplied::Gap(gap))
            }
        }
    }

    /// Applies a change of the owner's and stores its answer, or gives the
    /// answer that is stored.
    pub async fn apply_change(&self, id: &GeneralId, change: &Change) -> Result<Answer, String> {
        let mut t = Tables::begin(self).await?;
        if let Some((before, answer)) = t.change(id).await? {
            return Ok(if before == *change {
                answer
            } else {
                Answer::IdReused
            });
        }
        let answer = match change {
            Change::CancelRow { row } => match t.state(row).await? {
                Some(state) => cancelled(&mut t, row, &state).await?,
                None => Answer::UnknownRow,
            },
        };
        t.put_change(id, change, answer).await?;
        t.commit().await?;
        Ok(answer)
    }
}

async fn cancelled(t: &mut Tables, row: &str, state: &State) -> Result<Answer, String> {
    Ok(match withdraw(t, row, state).await? {
        Withdrawn::Prevented => Answer::Prevented,
        Withdrawn::Delivered => Answer::Delivered,
        Withdrawn::Unknown => Answer::Unknown,
    })
}

/// The session an event is about.
fn session_of(e: &LoggedEvent) -> Result<SessionId, String> {
    let named = e.session.as_ref().map(|s| s.as_str().parse());
    match named {
        Some(Ok(session)) => Ok(session),
        _ => Err(format!("{} names no session", e.event.type_name())),
    }
}

/// The sessions that `events` are about.
pub(super) fn named_by(events: &[LoggedEvent]) -> BTreeSet<SessionId> {
    events.iter().filter_map(|e| session_of(e).ok()).collect()
}

/// Whether the kernel gets back, by what `event` tells, some of what it set
/// aside for work: space in its log, or a launch's port (kernel design note,
/// section 3.10).
pub(super) fn gives_back(event: &Event) -> bool {
    matches!(
        event,
        Event::TurnEnded(_)
            | Event::SessionQuiesced(_)
            | Event::SessionCleanedUp(_)
            | Event::SessionClosed(_)
            | Event::SessionAbandoned(_)
    )
}

/// The sessions that `events` changed, from what was known of those they
/// name. An event about a session that is not known is a gap in the feed.
fn fold(
    mut known: BTreeMap<SessionId, SessionNow>,
    events: &[LoggedEvent],
) -> Result<Vec<SessionNow>, String> {
    let before = known.clone();
    for e in events {
        let id = session_of(e)?;
        if let Event::SessionOpening(_) = e.event {
            known.entry(id).or_insert(SessionNow {
                session: id,
                state: SessionStateName::Opening,
                revision: 0,
                instance: 0,
                turn: None,
                steer_pending: false,
            });
        }
        let now = known
            .get_mut(&id)
            .ok_or_else(|| format!("{} came for a session not known", e.event.type_name()))?;
        learn(now, e)?;
    }
    known.retain(|id, now| before.get(id) != Some(now));
    Ok(known.into_values().collect())
}

/// Takes one event into what is known of its session. The kernel's own
/// rules are in `crates/kernel/src/state.rs`; the gateway's tests compare the
/// two (`apps/gateway/src/tests/services.rs`).
fn learn(now: &mut SessionNow, e: &LoggedEvent) -> Result<(), String> {
    // Each event carries the revision after its step.
    now.revision = e
        .session_revision
        .ok_or_else(|| format!("{} carries no revision", e.event.type_name()))?;
    let turn = |id: &str, state| -> Result<TurnView, String> {
        let turn: TurnId = id.parse().map_err(|e| format!("a turn's ID: {e}"))?;
        Ok(TurnView { turn, state })
    };
    match &e.event {
        Event::SessionOpening(d) => {
            now.state = SessionStateName::Opening;
            now.instance = d.instance;
        }
        Event::SessionOpen(_) => now.state = SessionStateName::Open,
        Event::SessionStopping(_) => now.state = SessionStateName::Stopping,
        Event::SessionQuiesced(_) => now.state = SessionStateName::Quiesced,
        Event::SessionUnavailable(_) => now.state = SessionStateName::Unavailable,
        Event::SessionClosed(_) => now.state = SessionStateName::Closed,
        Event::SessionAbandoned(_) => now.state = SessionStateName::Abandoned,
        Event::TurnWaiting(d) => {
            now.turn = Some(turn(d.turn.as_str(), TurnStateName::Waiting)?);
            now.steer_pending = false;
        }
        Event::TurnStarted(d) => {
            now.turn = Some(turn(d.turn.as_str(), TurnStateName::Running)?);
            now.steer_pending = false;
        }
        Event::TurnCancelling(d) => {
            let cancelling = turn(d.turn.as_str(), TurnStateName::Cancelling)?;
            if now.turn.as_ref().map(|t| t.turn) == Some(cancelling.turn) {
                now.turn = Some(cancelling);
            }
        }
        Event::TurnEnded(d) => {
            let ended = turn(d.turn.as_str(), TurnStateName::Ended)?;
            if now.turn.as_ref().map(|t| t.turn) == Some(ended.turn) {
                now.turn = None;
                now.steer_pending = false;
            }
        }
        Event::TurnSteer(_) => now.steer_pending = true,
        // The kernel takes one steer at a time, so its outcome is that of the
        // one that is pending.
        Event::SteerTaken(_)
        | Event::SteerBecameTurn(_)
        | Event::SteerDiscarded(_)
        | Event::SteerNotDelivered(_)
        | Event::SteerDeliveryUnknown(_) => now.steer_pending = false,
        // Operations, and what else a session's events say, change nothing a
        // delivery names. Rooms will learn from them here.
        _ => {}
    }
    Ok(())
}

/// A state's name as the wire has it.
fn word(name: impl Serialize) -> Result<String, String> {
    match serde_json::to_value(name) {
        Ok(serde_json::Value::String(word)) => Ok(word),
        other => Err(format!("a state is not a word: {other:?}")),
    }
}

fn named<T: DeserializeOwned>(word: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::from(word))
        .map_err(|e| format!("a stored state: {e}"))
}

fn decode(r: &tokio_postgres::Row) -> Result<SessionNow, String> {
    let turn: (Option<&str>, Option<&str>) = (r.get("turn"), r.get("turn_state"));
    Ok(SessionNow {
        session: stored(r.get("session"))?,
        state: named(r.get("state"))?,
        revision: stored(r.get("revision"))?,
        instance: u32::try_from(r.get::<_, i64>("instance"))
            .map_err(|e| format!("a stored instance: {e}"))?,
        turn: match turn {
            (Some(turn), Some(state)) => Some(TurnView {
                turn: stored(turn)?,
                state: named(state)?,
            }),
            _ => None,
        },
        steer_pending: r.get("steer_pending"),
    })
}

impl Tables {
    async fn feed(&self) -> Result<Option<Cursor>, String> {
        match self {
            Tables::Postgres(c) => c
                .query_opt("SELECT cursor FROM services.session_feed", &[])
                .await
                .map_err(|e| format!("read the sessions' cursor: {e}"))?
                .map(|r| {
                    Cursor::try_from(r.get::<_, String>(0)).map_err(|e| format!("a cursor: {e}"))
                })
                .transpose(),
            Tables::Memory(m) => Ok(m.feed),
        }
    }

    async fn set_feed(&mut self, cursor: Option<Cursor>) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let done = match cursor {
                    Some(cursor) => {
                        c.execute(
                            "INSERT INTO services.session_feed (cursor) VALUES ($1) \
                             ON CONFLICT (one) DO UPDATE \
                             SET cursor = excluded.cursor, applied_at = now()",
                            &[&cursor.to_string()],
                        )
                        .await
                    }
                    None => c.execute("DELETE FROM services.session_feed", &[]).await,
                };
                done.map(|_| ())
                    .map_err(|e| format!("write the sessions' cursor: {e}"))
            }
            Tables::Memory(m) => {
                m.feed = cursor;
                Ok(())
            }
        }
    }

    /// What is known of each of `ids`.
    pub(crate) async fn sessions(
        &self,
        ids: &[SessionId],
    ) -> Result<BTreeMap<SessionId, SessionNow>, String> {
        match self {
            Tables::Postgres(c) => {
                let ids: Vec<String> = ids.iter().map(SessionId::to_string).collect();
                c.query(
                    "SELECT session, state, revision, instance, turn, turn_state, steer_pending \
                     FROM services.sessions WHERE session = ANY($1)",
                    &[&ids],
                )
                .await
                .map_err(|e| format!("read the sessions: {e}"))?
                .iter()
                .map(|r| decode(r).map(|now| (now.session, now)))
                .collect()
            }
            Tables::Memory(m) => Ok(ids
                .iter()
                .filter_map(|id| Some((*id, m.sessions.get(id)?.clone())))
                .collect()),
        }
    }

    async fn put_session(&mut self, now: &SessionNow) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let turn = now.turn.as_ref();
                write(
                    c,
                    "write a session",
                    "INSERT INTO services.sessions \
                     (session, state, revision, instance, turn, turn_state, steer_pending) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (session) DO UPDATE \
                     SET state = excluded.state, revision = excluded.revision, \
                     instance = excluded.instance, turn = excluded.turn, \
                     turn_state = excluded.turn_state, steer_pending = excluded.steer_pending",
                    &[
                        &now.session.to_string(),
                        &word(now.state)?,
                        &now.revision.to_string(),
                        &i64::from(now.instance),
                        &turn.map(|t| t.turn.to_string()),
                        &turn.map(|t| word(t.state)).transpose()?,
                        &now.steer_pending,
                    ],
                )
                .await
            }
            Tables::Memory(m) => {
                m.sessions.insert(now.session, now.clone());
                Ok(())
            }
        }
    }

    async fn replace_sessions(&mut self, sessions: &[SessionNow]) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                c.execute("DELETE FROM services.sessions", &[])
                    .await
                    .map_err(|e| format!("clear the sessions: {e}"))?;
            }
            Tables::Memory(m) => m.sessions.clear(),
        }
        for now in sessions {
            self.put_session(now).await?;
        }
        Ok(())
    }

    /// The change `id` and what was answered, if it was.
    async fn change(&self, id: &GeneralId) -> Result<Option<(Change, Answer)>, String> {
        match self {
            Tables::Postgres(c) => c
                .query_opt(
                    "SELECT change, answer FROM services.owner_changes WHERE id = $1",
                    &[&id.as_str()],
                )
                .await
                .map_err(|e| format!("read a change: {e}"))?
                .map(|r| {
                    let change = serde_json::from_str(r.get("change"))
                        .map_err(|e| format!("a stored change: {e}"))?;
                    Ok((change, named(r.get("answer"))?))
                })
                .transpose(),
            Tables::Memory(m) => Ok(m.changes.get(id).cloned()),
        }
    }

    async fn put_change(
        &mut self,
        id: &GeneralId,
        change: &Change,
        answer: Answer,
    ) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let change =
                    serde_json::to_string(change).map_err(|e| format!("encode a change: {e}"))?;
                write(
                    c,
                    "write a change",
                    "INSERT INTO services.owner_changes (id, change, answer) VALUES ($1, $2, $3)",
                    &[&id.as_str(), &change, &word(answer)?],
                )
                .await
            }
            Tables::Memory(m) => {
                m.changes.insert(id.clone(), (change.clone(), answer));
                Ok(())
            }
        }
    }
}
