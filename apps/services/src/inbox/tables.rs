//! The inbox's tables, on PostgreSQL and in memory: single reads and writes,
//! and no rule. The rules are in the parent module, once for both stores.
//! What the gateway's channel keeps is read and written in the same
//! transactions (`channel/store.rs`).
//!
//! **One lock for every write.** A transaction that writes takes the lock on
//! `inbox_rows` before it reads anything, so transactions that write run one
//! after another and each sees what those before it wrote. The inbox is
//! written far more rarely than one write takes, so finer locks would gain
//! nothing. The lock does not hold up a read, the gateway's included.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mitzo_client_events::{Cursor, Name};
use mitzo_client_transport::ids::{GeneralId, OpId, SessionId, TurnId};
use mitzo_client_transport::state::SessionStateName;
use tokio::sync::OwnedMutexGuard;
use tokio_postgres::types::ToSql;

use super::attempts::{Attempt, CLOSED};
use super::{HandOver, Input, InputKind, Row, State, Withdrawn};
use crate::channel::wire::{Answer, Change, SessionNow};
use crate::store::Store;

/// Begins a transaction that writes. The server gives up before the caller
/// waits for ever, and a transaction whose process has gone is rolled back.
const BEGIN: &str = "BEGIN; \
     SET LOCAL lock_timeout = '5s'; \
     SET LOCAL statement_timeout = '10s'; \
     LOCK TABLE services.inbox_rows IN SHARE ROW EXCLUSIVE MODE;";

/// The columns [`decode`] reads.
const COLUMNS: &str = "id, key, group_name, generation, session, text, operation, may_steer, \
     not_before, undelivered_limit, state, refusal, input_kind, input";

/// What [`State::undelivered`] says, as a condition on a row.
const UNDELIVERED: &str = "state IN ('pending', 'unanswered')";

/// The tables in memory, for tests.
#[derive(Debug, Default)]
pub struct MemoryInbox {
    /// Each creator's groups and their generations.
    groups: BTreeMap<(String, String), u64>,
    /// The rows, in the order they came.
    pub(super) rows: Vec<Entry>,
    /// The attempts to deliver them, oldest first.
    pub(super) attempts: Vec<Attempt>,
    /// The cancelled keys and what was answered.
    cancels: BTreeMap<(String, String), Withdrawn>,
    /// What the gateway forwarded of each session (`channel/store.rs`).
    pub(crate) sessions: BTreeMap<SessionId, SessionNow>,
    /// How far into the kernel's log that is.
    pub(crate) feed: Option<Cursor>,
    /// The owner's changes that were answered.
    pub(crate) changes: BTreeMap<GeneralId, (Change, Answer)>,
}

/// A row with what its creator is not told.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// Who handed it over.
    pub(crate) creator: Name,
    pub(crate) row: Row,
    /// What was answered of it when its group was removed, if it was.
    removed: Option<Withdrawn>,
    /// Whether it was withdrawn when it may have been delivered already.
    pub(crate) withdrawn: bool,
}

/// The tables, for one transaction. What was written is there for others once
/// [`Tables::commit`] has returned.
///
/// In memory a write cannot fail, and the rules write nothing before their
/// last check, so nothing there has to be taken back.
pub enum Tables {
    /// A connection of its own. Dropping it rolls back what is open on it.
    Postgres(Arc<tokio_postgres::Client>),
    /// The tables themselves, held.
    Memory(OwnedMutexGuard<MemoryInbox>),
}

/// A row as the removal of its group needs it. Its text may be long, and is
/// not read while the lock is held.
pub(crate) struct Member {
    pub(crate) id: String,
    pub(crate) key: GeneralId,
    pub(crate) state: State,
    /// What was answered of it when its group was removed, if it was.
    pub(crate) removed: Option<Withdrawn>,
}

/// An answer as its column has it.
fn withdrawn_word(answer: Withdrawn) -> &'static str {
    match answer {
        Withdrawn::Prevented => "prevented",
        Withdrawn::Delivered => "delivered",
        Withdrawn::Unknown => "unknown",
    }
}

fn withdrawn(word: &str) -> Result<Withdrawn, String> {
    match word {
        "prevented" => Ok(Withdrawn::Prevented),
        "delivered" => Ok(Withdrawn::Delivered),
        "unknown" => Ok(Withdrawn::Unknown),
        _ => Err(format!("an unknown answer {word:?} is stored")),
    }
}

/// A state as its four columns: `state`, `refusal`, `input_kind`, `input`.
type StateColumns = (
    &'static str,
    Option<String>,
    Option<&'static str>,
    Option<String>,
);

fn encode(state: &State) -> StateColumns {
    match state {
        State::Pending => ("pending", None, None, None),
        State::Unanswered => ("unanswered", None, None, None),
        State::Refused(why) => ("refused", Some(why.clone()), None, None),
        State::Cancelled => ("cancelled", None, None, None),
        State::Delivered(Input { kind, id }) => {
            let kind = match kind {
                InputKind::Turn => "turn",
                InputKind::Steer => "steer",
            };
            ("delivered", None, Some(kind), id.map(|id| id.to_string()))
        }
    }
}

/// A number the store keeps.
fn number(n: u64) -> Result<i64, String> {
    i64::try_from(n).map_err(|_| format!("{n} is out of range"))
}

fn unsigned(n: i64) -> Result<u64, String> {
    u64::try_from(n).map_err(|e| format!("a stored number: {e}"))
}

pub(crate) fn stored<T: std::str::FromStr<Err: std::fmt::Display>>(
    text: &str,
) -> Result<T, String> {
    text.parse().map_err(|e| format!("a stored value: {e}"))
}

/// The state that a row's four columns for it hold.
fn decode_state(r: &tokio_postgres::Row) -> Result<State, String> {
    Ok(match r.get::<_, &str>("state") {
        "pending" => State::Pending,
        "unanswered" => State::Unanswered,
        "refused" => State::Refused(r.get("refusal")),
        "cancelled" => State::Cancelled,
        "delivered" => State::Delivered(Input {
            kind: match r.get::<_, &str>("input_kind") {
                "turn" => InputKind::Turn,
                "steer" => InputKind::Steer,
                other => return Err(format!("an unknown kind of input {other:?} is stored")),
            },
            id: r
                .get::<_, Option<&str>>("input")
                .map(stored::<TurnId>)
                .transpose()?,
        }),
        other => return Err(format!("an unknown state {other:?} is stored")),
    })
}

/// A row, from [`COLUMNS`].
fn decode(r: &tokio_postgres::Row) -> Result<Row, String> {
    Ok(Row {
        id: r.get("id"),
        given: HandOver {
            key: stored(r.get("key"))?,
            group: stored(r.get("group_name"))?,
            generation: unsigned(r.get("generation"))?,
            session: stored::<SessionId>(r.get("session"))?,
            text: r.get("text"),
            operation: r
                .get::<_, Option<&str>>("operation")
                .map(stored::<OpId>)
                .transpose()?,
            may_steer: r.get("may_steer"),
            not_before: r
                .get::<_, Option<i64>>("not_before")
                .map(unsigned)
                .transpose()?,
            limit: r
                .get::<_, Option<i64>>("undelivered_limit")
                .map(|n| u32::try_from(n).map_err(|e| format!("a stored limit: {e}")))
                .transpose()?,
        },
        state: decode_state(r)?,
    })
}

/// Runs one statement that writes.
pub(crate) async fn write(
    c: &tokio_postgres::Client,
    what: &str,
    sql: &str,
    values: &[&(dyn ToSql + Sync)],
) -> Result<(), String> {
    match c.execute(sql, values).await {
        Ok(1) => Ok(()),
        Ok(n) => Err(format!("{what}: {n} rows were written")),
        Err(e) => Err(format!("{what}: {e}")),
    }
}

/// The key of a map in memory.
fn pair(creator: &Name, id: &GeneralId) -> (String, String) {
    (creator.as_str().to_owned(), id.as_str().to_owned())
}

impl std::fmt::Debug for Tables {
    /// Which store they are in, and nothing of what they hold.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Tables::Postgres(_) => "Tables::Postgres",
            Tables::Memory(_) => "Tables::Memory",
        })
    }
}

impl Tables {
    /// The tables, to read and write. No other transaction that writes them
    /// runs until this one is committed or dropped.
    pub(crate) async fn begin(store: &Store) -> Result<Self, String> {
        let tables = Self::read(store).await?;
        if let Tables::Postgres(c) = &tables {
            c.batch_execute(BEGIN)
                .await
                .map_err(|e| format!("take the inbox's lock: {e}"))?;
        }
        Ok(tables)
    }

    /// The tables, for one read.
    pub(crate) async fn read(store: &Store) -> Result<Self, String> {
        Ok(match store {
            Store::Postgres(pg) => Tables::Postgres(pg.client().await?),
            Store::Memory(m) => Tables::Memory(m.inbox().await),
        })
    }

    /// Makes what was written last.
    pub(crate) async fn commit(self) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => c
                .batch_execute("COMMIT")
                .await
                .map_err(|e| format!("commit to the inbox: {e}")),
            Tables::Memory(_) => Ok(()),
        }
    }

    /// The generation `creator`'s group is at, if it was ever made.
    pub(crate) async fn generation(
        &self,
        creator: &Name,
        group: &GeneralId,
    ) -> Result<Option<u64>, String> {
        match self {
            Tables::Postgres(c) => c
                .query_opt(
                    "SELECT generation FROM services.inbox_groups \
                     WHERE creator = $1 AND name = $2",
                    &[&creator.as_str(), &group.as_str()],
                )
                .await
                .map_err(|e| format!("read a group: {e}"))?
                .map(|r| unsigned(r.get(0)))
                .transpose(),
            Tables::Memory(m) => Ok(m.groups.get(&pair(creator, group)).copied()),
        }
    }

    pub(crate) async fn set_generation(
        &mut self,
        creator: &Name,
        group: &GeneralId,
        generation: u64,
    ) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                write(
                    c,
                    "write a group",
                    "INSERT INTO services.inbox_groups (creator, name, generation) \
                     VALUES ($1, $2, $3) ON CONFLICT (creator, name) DO UPDATE \
                     SET generation = excluded.generation",
                    &[&creator.as_str(), &group.as_str(), &number(generation)?],
                )
                .await
            }
            Tables::Memory(m) => {
                m.groups.insert(pair(creator, group), generation);
                Ok(())
            }
        }
    }

    /// What was answered when `creator`'s `key` was cancelled, if it was.
    pub(crate) async fn cancelled(
        &self,
        creator: &Name,
        key: &GeneralId,
    ) -> Result<Option<Withdrawn>, String> {
        match self {
            Tables::Postgres(c) => c
                .query_opt(
                    "SELECT answer FROM services.inbox_cancels WHERE creator = $1 AND key = $2",
                    &[&creator.as_str(), &key.as_str()],
                )
                .await
                .map_err(|e| format!("read a cancel: {e}"))?
                .map(|r| withdrawn(r.get(0)))
                .transpose(),
            Tables::Memory(m) => Ok(m.cancels.get(&pair(creator, key)).copied()),
        }
    }

    pub(crate) async fn set_cancelled(
        &mut self,
        creator: &Name,
        key: &GeneralId,
        answer: Withdrawn,
    ) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                write(
                    c,
                    "write a cancel",
                    "INSERT INTO services.inbox_cancels (creator, key, answer) \
                     VALUES ($1, $2, $3)",
                    &[&creator.as_str(), &key.as_str(), &withdrawn_word(answer)],
                )
                .await
            }
            Tables::Memory(m) => {
                m.cancels.insert(pair(creator, key), answer);
                Ok(())
            }
        }
    }

    /// The row of `creator`'s `key`.
    pub(crate) async fn row(&self, creator: &Name, key: &GeneralId) -> Result<Option<Row>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_rows WHERE creator = $1 AND key = $2"
                );
                c.query_opt(&sql, &[&creator.as_str(), &key.as_str()])
                    .await
                    .map_err(|e| format!("read a row: {e}"))?
                    .map(|r| decode(&r))
                    .transpose()
            }
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .find(|e| e.creator == *creator && e.row.given.key == *key)
                .map(|e| e.row.clone())),
        }
    }

    /// The row `id`, whoever its creator is.
    pub(super) async fn entry(&self, id: &str) -> Result<Entry, String> {
        let found = match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS}, creator, withdrawn, removal_answer \
                     FROM services.inbox_rows WHERE id = $1"
                );
                c.query_opt(&sql, &[&id])
                    .await
                    .map_err(|e| format!("read a row: {e}"))?
                    .map(|r| {
                        let removed = r.get::<_, Option<&str>>("removal_answer");
                        Ok::<_, String>(Entry {
                            creator: Name::new(r.get::<_, &str>("creator"))
                                .map_err(|e| format!("a stored creator: {e}"))?,
                            row: decode(&r)?,
                            removed: removed.map(withdrawn).transpose()?,
                            withdrawn: r.get("withdrawn"),
                        })
                    })
                    .transpose()?
            }
            Tables::Memory(m) => m.rows.iter().find(|e| e.row.id == id).cloned(),
        };
        found.ok_or_else(|| format!("there is no row {id}"))
    }

    /// The sessions that have an undelivered row.
    pub(super) async fn sessions_of_undelivered(&self) -> Result<BTreeSet<SessionId>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql =
                    format!("SELECT DISTINCT session FROM services.inbox_rows WHERE {UNDELIVERED}");
                c.query(&sql, &[])
                    .await
                    .map_err(|e| format!("read the sessions with undelivered rows: {e}"))?
                    .iter()
                    .map(|r| stored(r.get(0)))
                    .collect()
            }
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .filter(|e| e.row.state.undelivered())
                .map(|e| e.row.given.session)
                .collect()),
        }
    }

    /// When rows that wait fall due after `after`, and for which sessions.
    pub(super) async fn due_after(&self, after: u64) -> Result<BTreeSet<(u64, SessionId)>, String> {
        match self {
            Tables::Postgres(c) => c
                .query(
                    "SELECT DISTINCT not_before, session FROM services.inbox_rows \
                     WHERE state = 'pending' AND not_before > $1",
                    &[&number(after)?],
                )
                .await
                .map_err(|e| format!("read when rows fall due: {e}"))?
                .iter()
                .map(|r| Ok((unsigned(r.get(0))?, stored(r.get(1))?)))
                .collect(),
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .filter(|e| e.row.state == State::Pending)
                .filter_map(|e| Some((e.row.given.not_before?, e.row.given.session)))
                .filter(|(due, _)| *due > after)
                .collect()),
        }
    }

    /// The IDs of the rows that wait for `session`, in the order they came.
    pub(super) async fn waiting(&self, session: SessionId) -> Result<Vec<String>, String> {
        match self {
            Tables::Postgres(c) => Ok(c
                .query(
                    "SELECT id FROM services.inbox_rows \
                     WHERE session = $1 AND state = 'pending' ORDER BY seq",
                    &[&session.to_string()],
                )
                .await
                .map_err(|e| format!("read what waits for a session: {e}"))?
                .iter()
                .map(|r| r.get(0))
                .collect()),
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .filter(|e| e.row.given.session == session && e.row.state == State::Pending)
                .map(|e| e.row.id.clone())
                .collect()),
        }
    }

    /// Records that the row `id` was withdrawn when it may have been delivered
    /// already.
    pub(super) async fn set_withdrawn(&mut self, id: &str) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                write(
                    c,
                    "write a withdrawal",
                    "UPDATE services.inbox_rows SET withdrawn = true WHERE id = $1",
                    &[&id],
                )
                .await
            }
            Tables::Memory(m) => m.held(id).map(|e| e.withdrawn = true),
        }
    }

    /// Refuses every row that waits for a session that is closed, or that is
    /// not there any more: the log is rotated only once every session in it is
    /// closed, and leaves them out. Services hear of a session before any row
    /// for it is accepted, so one that is not known here is gone.
    pub(crate) async fn refuse_closed(&mut self) -> Result<(), String> {
        let ids: Vec<String> = match self {
            Tables::Postgres(c) => c
                .query(
                    "SELECT r.id FROM services.inbox_rows r \
                     LEFT JOIN services.sessions s ON s.session = r.session \
                     WHERE r.state = 'pending' \
                     AND (s.session IS NULL OR s.state IN ('closed', 'abandoned')) \
                     ORDER BY r.seq",
                    &[],
                )
                .await
                .map_err(|e| format!("read what waits for a closed session: {e}"))?
                .iter()
                .map(|r| r.get(0))
                .collect(),
            Tables::Memory(m) => {
                let gone = |session| {
                    m.sessions.get(session).is_none_or(|now| {
                        matches!(
                            now.state,
                            SessionStateName::Closed | SessionStateName::Abandoned
                        )
                    })
                };
                m.rows
                    .iter()
                    .filter(|e| e.row.state == State::Pending && gone(&e.row.given.session))
                    .map(|e| e.row.id.clone())
                    .collect()
            }
        };
        for id in ids {
            self.withdraw_stored(&id).await?;
            self.set_state(&id, &State::Refused(CLOSED.into())).await?;
        }
        Ok(())
    }

    /// The state of the row `id`, whoever its creator is.
    pub(crate) async fn state(&self, id: &str) -> Result<Option<State>, String> {
        match self {
            Tables::Postgres(c) => c
                .query_opt(
                    "SELECT state, refusal, input_kind, input FROM services.inbox_rows \
                     WHERE id = $1",
                    &[&id],
                )
                .await
                .map_err(|e| format!("read a row's state: {e}"))?
                .map(|r| decode_state(&r))
                .transpose(),
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .find(|e| e.row.id == id)
                .map(|e| e.row.state.clone())),
        }
    }

    /// The undelivered rows of `creator`'s `group`, of every generation, in
    /// the order they came.
    pub(crate) async fn undelivered(
        &self,
        creator: &Name,
        group: &GeneralId,
    ) -> Result<Vec<Row>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_rows \
                     WHERE creator = $1 AND group_name = $2 AND {UNDELIVERED} ORDER BY seq"
                );
                c.query(&sql, &[&creator.as_str(), &group.as_str()])
                    .await
                    .map_err(|e| format!("read a group's undelivered rows: {e}"))?
                    .iter()
                    .map(decode)
                    .collect()
            }
            Tables::Memory(m) => Ok(m
                .of_group(creator, group)
                .filter(|e| e.row.state.undelivered())
                .map(|e| e.row.clone())
                .collect()),
        }
    }

    /// How many of those are for `session`.
    pub(crate) async fn count_undelivered(
        &self,
        creator: &Name,
        group: &GeneralId,
        session: SessionId,
    ) -> Result<u64, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT count(*) FROM services.inbox_rows \
                     WHERE creator = $1 AND group_name = $2 AND session = $3 AND {UNDELIVERED}"
                );
                let session = session.to_string();
                let row = c
                    .query_one(&sql, &[&creator.as_str(), &group.as_str(), &session])
                    .await
                    .map_err(|e| format!("count a group's undelivered rows: {e}"))?;
                unsigned(row.get(0))
            }
            Tables::Memory(m) => Ok(m
                .of_group(creator, group)
                .filter(|e| e.row.given.session == session && e.row.state.undelivered())
                .count() as u64),
        }
    }

    /// The rows of one generation of `creator`'s `group`, in the order they
    /// came, without what was handed over.
    pub(crate) async fn members(
        &self,
        creator: &Name,
        group: &GeneralId,
        generation: u64,
    ) -> Result<Vec<Member>, String> {
        match self {
            Tables::Postgres(c) => c
                .query(
                    "SELECT id, key, state, refusal, input_kind, input, removal_answer \
                     FROM services.inbox_rows \
                     WHERE creator = $1 AND group_name = $2 AND generation = $3 ORDER BY seq",
                    &[&creator.as_str(), &group.as_str(), &number(generation)?],
                )
                .await
                .map_err(|e| format!("read a group's rows: {e}"))?
                .iter()
                .map(|r| {
                    let removed = r.get::<_, Option<&str>>("removal_answer");
                    Ok(Member {
                        id: r.get("id"),
                        key: stored(r.get("key"))?,
                        state: decode_state(r)?,
                        removed: removed.map(withdrawn).transpose()?,
                    })
                })
                .collect(),
            Tables::Memory(m) => Ok(m
                .of_group(creator, group)
                .filter(|e| e.row.given.generation == generation)
                .map(|e| Member {
                    id: e.row.id.clone(),
                    key: e.row.given.key.clone(),
                    state: e.row.state.clone(),
                    removed: e.removed,
                })
                .collect()),
        }
    }

    /// Adds a row, after every other.
    pub(crate) async fn insert(&mut self, creator: &Name, row: &Row) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let given = &row.given;
                let (state, refusal, kind, input) = encode(&row.state);
                write(
                    c,
                    "write a row",
                    "INSERT INTO services.inbox_rows \
                     (id, creator, key, group_name, generation, session, text, operation, \
                      may_steer, not_before, undelivered_limit, state, refusal, input_kind, input) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
                    &[
                        &row.id,
                        &creator.as_str(),
                        &given.key.as_str(),
                        &given.group.as_str(),
                        &number(given.generation)?,
                        &given.session.to_string(),
                        &given.text,
                        &given.operation.map(|op| op.to_string()),
                        &given.may_steer,
                        &given.not_before.map(number).transpose()?,
                        &given.limit.map(i64::from),
                        &state,
                        &refusal,
                        &kind,
                        &input,
                    ],
                )
                .await
            }
            Tables::Memory(m) => {
                m.rows.push(Entry {
                    creator: creator.clone(),
                    row: row.clone(),
                    removed: None,
                    withdrawn: false,
                });
                Ok(())
            }
        }
    }

    /// Sets the state of the row `id`.
    pub(crate) async fn set_state(&mut self, id: &str, state: &State) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                let (state, refusal, kind, input) = encode(state);
                write(
                    c,
                    "write a row's state",
                    "UPDATE services.inbox_rows \
                     SET state = $2, refusal = $3, input_kind = $4, input = $5 WHERE id = $1",
                    &[&id, &state, &refusal, &kind, &input],
                )
                .await
            }
            Tables::Memory(m) => m.held(id).map(|e| e.row.state = state.clone()),
        }
    }

    /// Records what was answered of the row `id` when its group was removed.
    pub(crate) async fn set_removed(&mut self, id: &str, answer: Withdrawn) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => {
                write(
                    c,
                    "write a removal's answer",
                    "UPDATE services.inbox_rows SET removal_answer = $2 WHERE id = $1",
                    &[&id, &withdrawn_word(answer)],
                )
                .await
            }
            Tables::Memory(m) => m.held(id).map(|e| e.removed = Some(answer)),
        }
    }
}

impl MemoryInbox {
    /// The rows of `creator`'s `group`, in the order they came.
    fn of_group(&self, creator: &Name, group: &GeneralId) -> impl Iterator<Item = &Entry> {
        self.rows
            .iter()
            .filter(move |e| e.creator == *creator && e.row.given.group == *group)
    }

    fn held(&mut self, id: &str) -> Result<&mut Entry, String> {
        self.rows
            .iter_mut()
            .find(|e| e.row.id == id)
            .ok_or_else(|| format!("there is no row {id}"))
    }
}
