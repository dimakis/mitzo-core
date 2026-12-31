//! The inbox's tables, on PostgreSQL and in memory: single reads and writes,
//! and no rule. The rules are in the parent module, once for both stores.
//!
//! **One lock for every write.** A transaction that writes takes the lock on
//! `inbox_rows` before it reads anything, so transactions that write run one
//! after another and each sees what those before it wrote. The inbox is
//! written far more rarely than one write takes, so finer locks would gain
//! nothing. The lock does not hold up a read, the gateway's included.

use std::collections::BTreeMap;
use std::sync::Arc;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::{GeneralId, OpId, SessionId, TurnId};
use tokio::sync::OwnedMutexGuard;
use tokio_postgres::types::ToSql;

use super::{HandOver, Input, InputKind, Row, State, Withdrawn};
use crate::store::Store;

/// Begins a transaction that writes. The server gives up before the caller
/// waits for ever, and a transaction whose process has gone is rolled back.
const BEGIN: &str = "BEGIN; \
     SET LOCAL lock_timeout = '5s'; \
     SET LOCAL statement_timeout = '10s'; \
     LOCK TABLE services.inbox_rows IN SHARE ROW EXCLUSIVE MODE;";

/// A row's columns, in the order [`decode`] reads them.
const COLUMNS: &str = "id, key, group_name, generation, session, text, operation, may_steer, \
     not_before, undelivered_limit, state, refusal, input_kind, input, removal_answer";

/// The tables in memory, for tests.
#[derive(Debug, Default)]
pub struct MemoryInbox {
    /// Each creator's groups and their generations.
    groups: BTreeMap<(String, String), u64>,
    /// The rows in the order they came, each with its creator and what was
    /// answered of it when its group was removed.
    rows: Vec<(String, Row, Option<Withdrawn>)>,
    /// The cancelled keys and what was answered.
    cancels: BTreeMap<(String, String), Withdrawn>,
}

/// The tables, for one transaction. What was written is there for others once
/// [`Tables::commit`] has returned.
///
/// In memory a write cannot fail, and the rules write nothing before their
/// last check, so nothing there has to be taken back.
pub(super) enum Tables {
    /// A connection of its own. Dropping it rolls back what is open on it.
    Postgres(Arc<tokio_postgres::Client>),
    /// The tables themselves, held.
    Memory(OwnedMutexGuard<MemoryInbox>),
}

/// Which rows of a group to read.
#[derive(Debug, Clone, Copy)]
pub(super) enum Only {
    /// Those that [`State::undelivered`] says are, of every generation.
    Undelivered,
    /// Those of this generation.
    Generation(u64),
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

/// A row as [`COLUMNS`] names it, and what was answered of it when its group
/// was removed.
fn decode(r: &tokio_postgres::Row) -> Result<(Row, Option<Withdrawn>), String> {
    fn stored<T: std::str::FromStr<Err: std::fmt::Display>>(text: String) -> Result<T, String> {
        text.parse().map_err(|e| format!("a stored value: {e}"))
    }
    let unsigned = |n: i64| u64::try_from(n).map_err(|e| format!("a stored number: {e}"));
    let state = match r.get::<_, &str>(10) {
        "pending" => State::Pending,
        "unanswered" => State::Unanswered,
        "refused" => State::Refused(r.get(11)),
        "cancelled" => State::Cancelled,
        "delivered" => State::Delivered(Input {
            kind: match r.get::<_, &str>(12) {
                "turn" => InputKind::Turn,
                "steer" => InputKind::Steer,
                other => return Err(format!("an unknown kind of input {other:?} is stored")),
            },
            id: r
                .get::<_, Option<String>>(13)
                .map(stored::<TurnId>)
                .transpose()?,
        }),
        other => return Err(format!("an unknown state {other:?} is stored")),
    };
    let row = Row {
        id: r.get(0),
        given: HandOver {
            key: stored(r.get(1))?,
            group: stored(r.get(2))?,
            generation: unsigned(r.get(3))?,
            session: stored::<SessionId>(r.get(4))?,
            text: r.get(5),
            operation: r
                .get::<_, Option<String>>(6)
                .map(stored::<OpId>)
                .transpose()?,
            may_steer: r.get(7),
            not_before: r.get::<_, Option<i64>>(8).map(unsigned).transpose()?,
            limit: r
                .get::<_, Option<i64>>(9)
                .map(|n| u32::try_from(n).map_err(|e| format!("a stored limit: {e}")))
                .transpose()?,
        },
        state,
    };
    let removed = r.get::<_, Option<&str>>(14).map(withdrawn).transpose()?;
    Ok((row, removed))
}

/// Runs one statement that writes.
async fn write(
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

impl Tables {
    /// The tables, to read and write. No other transaction that writes them
    /// runs until this one is committed or dropped.
    pub(super) async fn begin(store: &Store) -> Result<Self, String> {
        let tables = Self::read(store).await?;
        if let Tables::Postgres(c) = &tables {
            c.batch_execute(BEGIN)
                .await
                .map_err(|e| format!("take the inbox's lock: {e}"))?;
        }
        Ok(tables)
    }

    /// The tables, for one read.
    pub(super) async fn read(store: &Store) -> Result<Self, String> {
        Ok(match store {
            Store::Postgres(pg) => Tables::Postgres(pg.client().await?),
            Store::Memory(m) => Tables::Memory(m.inbox().await),
        })
    }

    /// Makes what was written last.
    pub(super) async fn commit(self) -> Result<(), String> {
        match self {
            Tables::Postgres(c) => c
                .batch_execute("COMMIT")
                .await
                .map_err(|e| format!("commit to the inbox: {e}")),
            Tables::Memory(_) => Ok(()),
        }
    }

    /// The generation `creator`'s group is at, if it was ever made.
    pub(super) async fn generation(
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
                .map(|r| {
                    u64::try_from(r.get::<_, i64>(0)).map_err(|e| format!("a stored number: {e}"))
                })
                .transpose(),
            Tables::Memory(m) => Ok(m.groups.get(&pair(creator, group)).copied()),
        }
    }

    pub(super) async fn set_generation(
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
    pub(super) async fn cancelled(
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

    pub(super) async fn set_cancelled(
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
    pub(super) async fn row(&self, creator: &Name, key: &GeneralId) -> Result<Option<Row>, String> {
        match self {
            Tables::Postgres(c) => {
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_rows WHERE creator = $1 AND key = $2"
                );
                c.query_opt(&sql, &[&creator.as_str(), &key.as_str()])
                    .await
                    .map_err(|e| format!("read a row: {e}"))?
                    .map(|r| decode(&r).map(|(row, _)| row))
                    .transpose()
            }
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .find(|(by, row, _)| by == creator.as_str() && row.given.key == *key)
                .map(|(_, row, _)| row.clone())),
        }
    }

    /// Some rows of `creator`'s `group`, in the order they came, each with
    /// what was answered of it when the group was removed.
    pub(super) async fn group(
        &self,
        creator: &Name,
        group: &GeneralId,
        only: Only,
    ) -> Result<Vec<(Row, Option<Withdrawn>)>, String> {
        match self {
            Tables::Postgres(c) => {
                let (undelivered, generation) = match only {
                    Only::Undelivered => (true, None),
                    Only::Generation(g) => (false, Some(number(g)?)),
                };
                let sql = format!(
                    "SELECT {COLUMNS} FROM services.inbox_rows \
                     WHERE creator = $1 AND group_name = $2 \
                       AND (NOT $3 OR state IN ('pending', 'unanswered')) \
                       AND ($4::bigint IS NULL OR generation = $4) \
                     ORDER BY seq"
                );
                let creator = creator.as_str();
                c.query(
                    &sql,
                    &[&creator, &group.as_str(), &undelivered, &generation],
                )
                .await
                .map_err(|e| format!("read a group's rows: {e}"))?
                .iter()
                .map(decode)
                .collect()
            }
            Tables::Memory(m) => Ok(m
                .rows
                .iter()
                .filter(|(by, row, _)| by == creator.as_str() && row.given.group == *group)
                .filter(|(_, row, _)| match only {
                    Only::Undelivered => row.state.undelivered(),
                    Only::Generation(g) => row.given.generation == g,
                })
                .map(|(_, row, removed)| (row.clone(), *removed))
                .collect()),
        }
    }

    /// Adds a row, after every other.
    pub(super) async fn insert(&mut self, creator: &Name, row: &Row) -> Result<(), String> {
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
                m.rows
                    .push((creator.as_str().to_owned(), row.clone(), None));
                Ok(())
            }
        }
    }

    /// Sets the state of the row `id`.
    pub(super) async fn set_state(&mut self, id: &str, state: &State) -> Result<(), String> {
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
            Tables::Memory(m) => m.held(id).map(|(_, row, _)| row.state = state.clone()),
        }
    }

    /// Records what was answered of the row `id` when its group was removed.
    pub(super) async fn set_removed(&mut self, id: &str, answer: Withdrawn) -> Result<(), String> {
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
            Tables::Memory(m) => m.held(id).map(|(_, _, removed)| *removed = Some(answer)),
        }
    }
}

impl MemoryInbox {
    fn held(&mut self, id: &str) -> Result<&mut (String, Row, Option<Withdrawn>), String> {
        self.rows
            .iter_mut()
            .find(|(_, row, _)| row.id == id)
            .ok_or_else(|| format!("there is no row {id}"))
    }
}
