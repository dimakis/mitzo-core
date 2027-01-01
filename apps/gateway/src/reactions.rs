//! The owner's reactions to agents' messages
//! (`migrations/0011_message_reactions.sql`; application spec, section 3.4).
//!
//! | Request | What it does |
//! |---|---|
//! | `GET /api/reactions?session=ID` | `{"reactions": [{turn, at, level, tags, why}]}`: the reaction each message of session `ID` has now |
//! | `POST /api/reactions` `{id, session, turn, at, level, tags?, why?}` | Sets the message's reaction, or removes it if `level` is null: `{"reaction": …}`, the one it has now, or null. The same `id` again changes nothing |
//!
//! **A message's name** is its session, its turn's ID and its event's cursor
//! (`at`). The kernel never changes any of them: a restart and a rotation go
//! on with the same numbers, and a compaction adds an event and moves none.
//! Before its first reaction is kept, the log is read at that cursor: only an
//! agent's message takes one.
//!
//! Every change is kept as a row of its own, with what the gateway knows of
//! the message: when it was written, and the account and model that wrote it.
//!
//! **They go nowhere else.** An agent that could read what the owner likes
//! would write for it. So nothing here is sent to the kernel (the read above
//! names a session and a cursor, and no more), to services or to a session;
//! no module but the routes may use the store
//! (`src/tests/reactions.rs` checks both).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use mitzo_client_events::event::{ContentKind, Event};
use mitzo_client_events::{After, Cursor, Filter, Position, SessionId, TurnId};
use mitzo_client_transport::wire::{ReadParams, ReadRefusalCode};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use crate::http::{App, json_body, json_response, refusal, refused_read, same_origin, signed_in};
use crate::kernel::{GatewayCode, ReadError};
use crate::pg::Lazy;

/// The levels: very good, good, not liked, very bad.
pub const LEVELS: [i16; 4] = [2, 1, -1, -2];

/// The tags a reaction may carry. The list is closed.
pub const TAGS: [&str; 7] = [
    "concise",
    "caught_it",
    "decision_ready",
    "insight",
    "wrong",
    "lazy",
    "sycophantic",
];

/// The longest why, in characters (the table's bound).
pub const WHY_MAX: usize = 280;

/// The longest request ID, in characters (the table's bound).
const ID_MAX: usize = 100;

/// One change to a message's reaction, as a device asks for it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    /// The device's ID for this request.
    pub id: String,
    /// The message's session.
    pub session: SessionId,
    /// Its turn.
    pub turn: TurnId,
    /// Its event's cursor.
    pub at: Position,
    /// One of [`LEVELS`], or `null` to remove the reaction. Required, so a
    /// request that forgot it removes nothing.
    #[serde(deserialize_with = "nullable")]
    pub level: Option<i16>,
    /// Any of [`TAGS`], each once.
    #[serde(default)]
    pub tags: Vec<String>,
    /// One line, with a negative level only.
    #[serde(default)]
    pub why: Option<String>,
}

fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i16>, D::Error> {
    Option::deserialize(d)
}

impl Change {
    /// Whether it is a change this module takes.
    fn valid(&self) -> bool {
        let id = (1..=ID_MAX).contains(&self.id.chars().count())
            && !self.id.chars().any(char::is_control);
        let level = self.level.is_none_or(|l| LEVELS.contains(&l));
        let tags = self
            .tags
            .iter()
            .enumerate()
            .all(|(i, t)| TAGS.contains(&t.as_str()) && !self.tags[..i].contains(t));
        let bare = self.tags.is_empty() && self.why.is_none();
        let why = self.why.as_deref().is_none_or(|w| {
            self.level.is_some_and(|l| l < 0)
                && (1..=WHY_MAX).contains(&w.chars().count())
                && w.trim() == w
                && !w
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        });
        let session = number(&self.session).is_ok();
        id && session && level && tags && why && (self.level.is_some() || bare)
    }
}

/// The reaction a message has now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reaction {
    /// The message's turn.
    pub turn: String,
    /// Its event's cursor.
    pub at: String,
    /// One of [`LEVELS`].
    pub level: i16,
    /// Its tags.
    pub tags: Vec<String>,
    /// Why, if the owner said.
    pub why: Option<String>,
}

/// What the gateway knows of a message. It is looked up for the message's
/// first reaction, and each later change is kept with the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The kernel's clock when it was written, in milliseconds.
    pub at: i64,
    /// The model account that wrote it, by its label.
    pub account: Option<String>,
    /// The model its chat was opened with ([`Reactions::opened`]).
    pub model: Option<String>,
}

/// What the store has for a change before it is made.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// This very change, under its ID: made already.
    Made,
    /// Another change under its ID.
    IdReused,
    /// The message, from an earlier change.
    Message(Message),
    /// Nothing.
    Nothing,
}

/// The store could not be used.
#[derive(Debug)]
pub struct ReactionsError(pub String);

impl std::fmt::Display for ReactionsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "reactions: {}", self.0)
    }
}

impl std::error::Error for ReactionsError {}

/// Where the reactions are kept.
#[derive(Debug)]
pub enum Reactions {
    /// `gateway.message_reactions` and `gateway.chat_models`.
    Postgres(Arc<Lazy>),
    /// In memory, for tests; every call fails while the flag is set.
    Memory(Mutex<Kept>, AtomicBool),
}

/// What the memory store keeps.
#[derive(Debug, Default)]
pub struct Kept {
    rows: Vec<Row>,
    models: BTreeMap<i64, String>,
}

/// One change, kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The change.
    pub change: Change,
    /// What was known of its message.
    pub message: Message,
}

/// A session's number, as the table keeps it. One past its range is refused
/// with the request, before the store.
fn number(session: &SessionId) -> Result<i64, ReactionsError> {
    session
        .as_str()
        .parse::<i64>()
        .map_err(|e| ReactionsError(format!("session {session}: {e}")))
}

impl Reactions {
    /// An in-memory store, empty.
    pub fn memory() -> Self {
        Self::Memory(Mutex::default(), AtomicBool::new(false))
    }

    /// An in-memory store's calls fail from now on, or work again. For
    /// tests; a PostgreSQL store is unchanged.
    pub fn set_unavailable(&self, unavailable: bool) {
        if let Self::Memory(_, flag) = self {
            flag.store(unavailable, Ordering::SeqCst);
        }
    }

    fn kept<'a>(
        kept: &'a Mutex<Kept>,
        unavailable: &AtomicBool,
    ) -> Result<std::sync::MutexGuard<'a, Kept>, ReactionsError> {
        if unavailable.load(Ordering::SeqCst) {
            return Err(ReactionsError("unavailable (test)".into()));
        }
        Ok(kept.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Notes the model `session` was opened with. A later open of the same
    /// number is of another log, whose chat it then is.
    pub async fn opened(&self, session: &SessionId, model: &str) -> Result<(), ReactionsError> {
        let session = number(session)?;
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(ReactionsError)?;
                c.execute(
                    "INSERT INTO gateway.chat_models (session, model) VALUES ($1, $2) \
                     ON CONFLICT (session) DO UPDATE SET model = $2",
                    &[&session, &model],
                )
                .await
                .map_err(|e| ReactionsError(format!("model: {e}")))?;
            }
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                kept.models.insert(session, model.to_owned());
            }
        }
        Ok(())
    }

    /// The model `session` was opened with, if it was noted.
    pub async fn model(&self, session: &SessionId) -> Result<Option<String>, ReactionsError> {
        let session = number(session)?;
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(ReactionsError)?;
                let noted = c
                    .query_opt(
                        "SELECT model FROM gateway.chat_models WHERE session = $1",
                        &[&session],
                    )
                    .await
                    .map_err(|e| ReactionsError(format!("find the model: {e}")))?;
                Ok(noted.map(|r| r.get(0)))
            }
            Self::Memory(kept, unavailable) => {
                let kept = Self::kept(kept, unavailable)?;
                Ok(kept.models.get(&session).cloned())
            }
        }
    }

    /// What is kept already of `change` or of its message.
    pub async fn find(&self, change: &Change) -> Result<Found, ReactionsError> {
        let session = number(&change.session)?;
        let (turn, at) = (change.turn.as_str(), change.at.to_string());
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(ReactionsError)?;
                let made = c
                    .query_opt(
                        "SELECT session = $2 AND turn = $3 AND at = $4 \
                           AND level IS NOT DISTINCT FROM $5 AND tags = $6 \
                           AND why IS NOT DISTINCT FROM $7 \
                         FROM gateway.message_reactions WHERE id = $1",
                        &[
                            &change.id,
                            &session,
                            &turn,
                            &at,
                            &change.level,
                            &change.tags,
                            &change.why,
                        ],
                    )
                    .await
                    .map_err(|e| ReactionsError(format!("find the request: {e}")))?;
                if let Some(r) = made {
                    return Ok(if r.get(0) {
                        Found::Made
                    } else {
                        Found::IdReused
                    });
                }
                let message = c
                    .query_opt(
                        "SELECT message_at, account, model FROM gateway.message_reactions \
                         WHERE session = $1 AND turn = $2 AND at = $3 ORDER BY seq LIMIT 1",
                        &[&session, &turn, &at],
                    )
                    .await
                    .map_err(|e| ReactionsError(format!("find the message: {e}")))?;
                Ok(message.map_or(Found::Nothing, |r| {
                    Found::Message(Message {
                        at: r.get(0),
                        account: r.get(1),
                        model: r.get(2),
                    })
                }))
            }
            Self::Memory(kept, unavailable) => {
                let kept = Self::kept(kept, unavailable)?;
                if let Some(r) = kept.rows.iter().find(|r| r.change.id == change.id) {
                    return Ok(if r.change == *change {
                        Found::Made
                    } else {
                        Found::IdReused
                    });
                }
                Ok(kept
                    .rows
                    .iter()
                    .find(|r| r.of(change))
                    .map_or(Found::Nothing, |r| Found::Message(r.message.clone())))
            }
        }
    }

    /// Keeps `change`. `false` if its ID was taken meanwhile: the same
    /// request, sent twice at once. Nothing is written then.
    pub async fn keep(&self, change: &Change, message: &Message) -> Result<bool, ReactionsError> {
        let session = number(&change.session)?;
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(ReactionsError)?;
                let n = c
                    .execute(
                        "INSERT INTO gateway.message_reactions \
                           (id, session, turn, at, level, tags, why, message_at, account, model) \
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
                         ON CONFLICT (id) DO NOTHING",
                        &[
                            &change.id,
                            &session,
                            &change.turn.as_str(),
                            &change.at.to_string(),
                            &change.level,
                            &change.tags,
                            &change.why,
                            &message.at,
                            &message.account,
                            &message.model,
                        ],
                    )
                    .await
                    .map_err(|e| ReactionsError(format!("keep: {e}")))?;
                Ok(n == 1)
            }
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                if kept.rows.iter().any(|r| r.change.id == change.id) {
                    return Ok(false);
                }
                kept.rows.push(Row {
                    change: change.clone(),
                    message: message.clone(),
                });
                Ok(true)
            }
        }
    }

    /// The reaction each message of `session` has now, in the order they
    /// were given.
    pub async fn of(&self, session: &SessionId) -> Result<Vec<Reaction>, ReactionsError> {
        let number = number(session)?;
        match self {
            Self::Postgres(conn) => {
                let c = conn.client().await.map_err(ReactionsError)?;
                let rows = c
                    .query(
                        "SELECT turn, at, level, tags, why FROM \
                           (SELECT DISTINCT ON (turn, at) * FROM gateway.message_reactions \
                            WHERE session = $1 ORDER BY turn, at, seq DESC) newest \
                         WHERE level IS NOT NULL ORDER BY seq",
                        &[&number],
                    )
                    .await
                    .map_err(|e| ReactionsError(format!("list: {e}")))?;
                Ok(rows
                    .iter()
                    .map(|r| Reaction {
                        turn: r.get(0),
                        at: r.get(1),
                        level: r.get(2),
                        tags: r.get(3),
                        why: r.get(4),
                    })
                    .collect())
            }
            Self::Memory(kept, unavailable) => {
                let kept = Self::kept(kept, unavailable)?;
                Ok(kept
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| {
                        r.change.session == *session
                            && !kept.rows[i + 1..].iter().any(|later| later.of(&r.change))
                    })
                    .filter_map(|(_, r)| {
                        Some(Reaction {
                            turn: r.change.turn.as_str().to_owned(),
                            at: r.change.at.to_string(),
                            level: r.change.level?,
                            tags: r.change.tags.clone(),
                            why: r.change.why.clone(),
                        })
                    })
                    .collect())
            }
        }
    }

    /// Every change kept in memory, oldest first.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> Vec<Row> {
        match self {
            Self::Memory(kept, _) => kept
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .rows
                .clone(),
            Self::Postgres(_) => unreachable!("the rig's store is in memory"),
        }
    }
}

impl Row {
    /// Whether it is of the message `change` names.
    fn of(&self, change: &Change) -> bool {
        let c = &self.change;
        c.session == change.session && c.turn == change.turn && c.at == change.at
    }
}

/// The read that begins at the event at `at`: after the last place there
/// can be before it.
fn just_before(at: Position) -> After {
    match (at.seq.checked_sub(1), at.index.checked_sub(1)) {
        (_, Some(index)) => After::Cursor(Position::new(at.seq, index)),
        (Some(seq), None) => After::Cursor(Position::new(seq, u32::MAX)),
        (None, None) => After::Start,
    }
}

/// The agent's message `change` names, from the kernel's log: what is known
/// of it, or the refusal to send. The kernel is asked for one event by its
/// session and cursor, and is told nothing of the reaction.
async fn message(app: &Arc<App>, change: &Change) -> Result<Message, Response> {
    let params = ReadParams {
        after: just_before(change.at),
        filter: Some(Filter {
            session: Some(change.session.clone()),
            groups: None,
        }),
        limit: Some(1),
    };
    let kernel = app.kernel.clone();
    let page = match tokio::task::spawn_blocking(move || kernel.read(&params)).await {
        Ok(Ok(page)) => page,
        Ok(Err(ReadError::Refused(r))) => {
            return Err(match r.code {
                // No such place in this log, or no longer: it cannot be
                // shown to be an agent's message.
                ReadRefusalCode::CursorAhead
                | ReadRefusalCode::HistoryRotated
                | ReadRefusalCode::UnknownSession => refusal(GatewayCode::UnknownMessage),
                _ => refused_read(&r),
            });
        }
        Ok(Err(ReadError::Gateway(code))) => return Err(refusal(code)),
        Err(e) => {
            app.report("reaction_message", "read_task_failed", e.to_string());
            return Err(refusal(GatewayCode::KernelUnreachable));
        }
    };
    let written = page.events.first().filter(|e| {
        e.position == change.at
            && matches!(&e.event, Event::TurnContent(c)
                if c.kind == ContentKind::Assistant && c.turn == change.turn)
    });
    let Some(written) = written else {
        return Err(refusal(GatewayCode::UnknownMessage));
    };
    // What is kept now stays with every later change, so the index is waited
    // for: one that is behind knows no account yet.
    let at = Cursor::At(change.at);
    let Some(chats) = app.needs_you.chats_after(at, app.index_wait).await else {
        app.report(
            "reaction_message",
            "index_behind",
            format!("the index has not reached {}", change.at),
        );
        return Err(refusal(GatewayCode::IndexBehind));
    };
    let model = app.reactions.model(&change.session).await;
    Ok(Message {
        at: i64::try_from(written.at).unwrap_or(i64::MAX),
        account: chats
            .account_at(&change.session, change.at)
            .map(str::to_owned),
        model: model.map_err(|e| unavailable(app, &e))?,
    })
}

/// The refusal for a store that could not be used, reported.
fn unavailable(app: &App, e: &ReactionsError) -> Response {
    app.report("reactions", "store_unavailable", e.to_string());
    refusal(GatewayCode::StoreUnavailable)
}

/// `GET /api/reactions`'s query.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Of {
    session: SessionId,
}

/// `GET /api/reactions?session=ID`.
pub async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    q: Result<Query<Of>, QueryRejection>,
) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Ok(Query(Of { session })) = q else {
        return refusal(GatewayCode::BadRequest);
    };
    if number(&session).is_err() {
        return refusal(GatewayCode::BadRequest);
    }
    match app.reactions.of(&session).await {
        Ok(reactions) => json_response(StatusCode::OK, json!({ "reactions": reactions })),
        Err(e) => unavailable(&app, &e),
    }
}

/// `POST /api/reactions`.
pub async fn react(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Some(change) = json_body::<Change>(&headers, &body).filter(Change::valid) else {
        return refusal(GatewayCode::BadRequest);
    };
    match changed(&app, &change).await {
        Ok(reaction) => json_response(StatusCode::OK, json!({ "reaction": reaction })),
        Err(r) => r,
    }
}

/// Makes `change`, once: the reaction its message has now.
async fn changed(app: &Arc<App>, change: &Change) -> Result<Option<Reaction>, Response> {
    let failed = |e: ReactionsError| unavailable(app, &e);
    let known = match app.reactions.find(change).await.map_err(failed)? {
        Found::Made => None,
        Found::IdReused => return Err(refusal(GatewayCode::IdReused)),
        Found::Message(m) => Some(m),
        Found::Nothing => Some(message(app, change).await?),
    };
    if let Some(m) = known
        && !app.reactions.keep(change, &m).await.map_err(failed)?
        && app.reactions.find(change).await.map_err(failed)? != Found::Made
    {
        return Err(refusal(GatewayCode::IdReused));
    }
    let now = app.reactions.of(&change.session).await.map_err(failed)?;
    let at = change.at.to_string();
    Ok(now
        .into_iter()
        .find(|r| r.turn == change.turn.as_str() && r.at == at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(id: &str, turn: u128, at: u64, level: Option<i16>) -> Change {
        Change {
            id: id.into(),
            session: SessionId::new("7").unwrap(),
            turn: TurnId::from_bits(turn),
            at: Position::new(at, 0),
            level,
            tags: vec![],
            why: None,
        }
    }

    fn levels(of: &[Reaction]) -> Vec<(&str, i16)> {
        of.iter().map(|r| (r.at.as_str(), r.level)).collect()
    }

    /// Shared by the memory store's test and the PostgreSQL one: a message
    /// has one reaction, its newest; a request is kept once; and what was
    /// known of the message stays with each change.
    async fn a_message_has_its_newest_reaction(store: Reactions) {
        let seven = SessionId::new("7").unwrap();
        let known = Message {
            at: 1_700_000_000_123,
            account: Some("work".into()),
            model: Some("model-a".into()),
        };
        assert_eq!(store.model(&seven).await.unwrap(), None);
        store.opened(&seven, "model-before").await.unwrap();
        store.opened(&seven, "model-a").await.unwrap();
        assert_eq!(store.model(&seven).await.unwrap(), known.model);

        let first = change("r1", 1, 10, Some(2));
        assert_eq!(store.find(&first).await.unwrap(), Found::Nothing);
        assert!(store.keep(&first, &known).await.unwrap());
        assert!(!store.keep(&first, &known).await.unwrap(), "once");
        assert_eq!(store.find(&first).await.unwrap(), Found::Made);
        for other in [
            change("r1", 1, 10, Some(1)),
            change("r1", 1, 10, None),
            change("r1", 1, 11, Some(2)),
            change("r1", 2, 10, Some(2)),
            Change {
                tags: vec!["insight".into()],
                ..first.clone()
            },
        ] {
            assert_eq!(store.find(&other).await.unwrap(), Found::IdReused);
        }

        // Another message of the chat, then the first one's changes. The
        // number may be another log's chat by now: what was known stays.
        store.opened(&seven, "model-b").await.unwrap();
        let second = change("r2", 1, 12, Some(1));
        assert!(store.keep(&second, &known).await.unwrap());
        let worse = Change {
            tags: vec!["wrong".into(), "lazy".into()],
            why: Some("It didn't read the file".into()),
            ..change("r3", 1, 10, Some(-2))
        };
        assert_eq!(
            store.find(&worse).await.unwrap(),
            Found::Message(known.clone())
        );
        assert!(store.keep(&worse, &known).await.unwrap());
        assert_eq!(store.find(&worse).await.unwrap(), Found::Made);
        let silent = Change {
            why: None,
            ..worse.clone()
        };
        assert_eq!(store.find(&silent).await.unwrap(), Found::IdReused);
        let now = store.of(&seven).await.unwrap();
        assert_eq!(levels(&now), vec![("c1.12.0", 1), ("c1.10.0", -2)]);
        assert_eq!(
            now[1],
            Reaction {
                turn: TurnId::from_bits(1).as_str().into(),
                at: "c1.10.0".into(),
                level: -2,
                tags: worse.tags.clone(),
                why: worse.why.clone(),
            }
        );

        // Removed, then given again.
        let removal = change("r4", 1, 10, None);
        assert!(store.keep(&removal, &known).await.unwrap());
        let now = store.of(&seven).await.unwrap();
        assert_eq!(levels(&now), vec![("c1.12.0", 1)]);
        let again = change("r5", 1, 10, Some(1));
        assert!(store.keep(&again, &known).await.unwrap());
        assert_eq!(store.of(&seven).await.unwrap().len(), 2);
        // Another chat has none.
        let eight = SessionId::new("8").unwrap();
        assert!(store.of(&eight).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_message_has_its_newest_reaction_in_memory() {
        a_message_has_its_newest_reaction(Reactions::memory()).await;
    }

    #[test]
    fn only_a_whole_and_sensible_change_is_taken() {
        let good = Change {
            tags: vec!["wrong".into(), "lazy".into()],
            why: Some("x".repeat(WHY_MAX)),
            ..change("r", 1, 1, Some(-1))
        };
        assert!(good.valid());
        assert!(change(&"r".repeat(ID_MAX), 1, 1, None).valid());
        let bad = |f: &dyn Fn(&mut Change)| {
            let mut c = good.clone();
            f(&mut c);
            assert!(!c.valid(), "{c:?}");
        };
        bad(&|c| c.id = String::new());
        bad(&|c| c.id = "r".repeat(ID_MAX + 1));
        bad(&|c| c.id = "r\0".into());
        bad(&|c| c.level = Some(0));
        bad(&|c| c.level = Some(-3));
        bad(&|c| c.tags = vec!["nice".into()]);
        bad(&|c| c.tags = vec!["lazy".into(), "lazy".into()]);
        bad(&|c| c.why = Some("x".repeat(WHY_MAX + 1)));
        for why in ["", " ", "two\nlines", "two\u{2028}lines", " padded"] {
            bad(&|c| c.why = Some(why.into()));
        }
        // A why needs a negative level, and a removal carries nothing.
        bad(&|c| c.level = Some(1));
        bad(&|c| c.level = None);
        bad(&|c| {
            c.level = None;
            c.why = None;
        });
    }

    #[test]
    fn a_change_that_does_not_say_its_level_is_not_a_removal() {
        let body = |level: &str| {
            format!(
                r#"{{"id":"r","session":"7","turn":"{}","at":"c1.3.0"{level}}}"#,
                TurnId::from_bits(1)
            )
        };
        assert!(serde_json::from_str::<Change>(&body("")).is_err());
        let removal: Change = serde_json::from_str(&body(r#","level":null"#)).unwrap();
        assert_eq!(removal, change("r", 1, 3, None));
    }

    #[test]
    fn a_read_begins_exactly_at_the_event() {
        let p = Position::new;
        assert_eq!(just_before(p(0, 0)), After::Start);
        assert_eq!(just_before(p(5, 0)), After::Cursor(p(4, u32::MAX)));
        assert_eq!(just_before(p(5, 2)), After::Cursor(p(5, 1)));
    }

    mod pg {
        use super::*;
        use crate::logins::pg_tests::{SERIAL, store};

        #[tokio::test]
        #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
        async fn a_message_has_its_newest_reaction_in_postgresql() {
            let _one = SERIAL.lock().await;
            let pg = store().await;
            let conn = pg.connection();
            a_message_has_its_newest_reaction(Reactions::Postgres(conn.clone())).await;

            // Every change is still there, with what was known, and stays.
            let c = conn.client().await.unwrap();
            let rows = c
                .query(
                    "SELECT id, message_at, account, model FROM gateway.message_reactions \
                     ORDER BY seq",
                    &[],
                )
                .await
                .unwrap();
            let ids: Vec<&str> = rows.iter().map(|r| r.get(0)).collect();
            assert_eq!(ids, ["r1", "r2", "r3", "r4", "r5"]);
            for r in &rows {
                assert_eq!(r.get::<_, i64>(1), 1_700_000_000_123);
                assert_eq!(r.get::<_, Option<&str>>(2), Some("work"));
                assert_eq!(r.get::<_, Option<&str>>(3), Some("model-a"));
            }
            for sql in [
                "UPDATE gateway.message_reactions SET level = 1",
                "DELETE FROM gateway.message_reactions",
                "TRUNCATE gateway.message_reactions",
            ] {
                let e = c.batch_execute(sql).await.expect_err(sql);
                let e = e.as_db_error().expect("the database refuses").message();
                assert!(e.contains("only added to"), "{sql}: {e}");
            }
        }
    }
}
