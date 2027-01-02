//! What a tool call does, once for each operation ID (application spec,
//! section 9, slice 15; kernel note, section 3.2, rows 12, 18 and 28).
//!
//! **One transaction.** A call's effect and its answer are written together,
//! under a row that only one writer can have: the operation's. A process
//! killed at any moment has done both or neither. Called again, or asked by
//! the kernel, it gives the recorded answer and does nothing.
//!
//! **An operation with no row was never applied.** [`Store::settle`] writes
//! that it was not, under the same row, and only then says so. The effect can
//! no longer happen: a call that arrives later, or a transaction still open on
//! a connection that was given up, finds the row taken.
//!
//! **A call that acts outside this store begins with a row of its own.** No
//! transaction here can hold its effect. So [`Store::run`] commits a row with
//! what is to be asked and no answer, and gives [`Outcome::Begun`]: only then
//! may the provider ask. While the row stands so, the call may have been
//! applied. It is never settled as not applied, and the same request is asked
//! again until there is an answer to record ([`Store::finish`]). The rule for
//! that is in [`crate::work_service`].
//!
//! **A failure was never applied.** In this store nothing is written before
//! the last check has passed, and outside it nothing is called a failure that
//! may have been applied. So an answer that is not `ok` is always reported as
//! `not_applied`.
//!
//! **An answer is kept until the kernel has it** ([`Store::forget`]). The
//! kernel sends an invoke once and asks about no operation it has the answer
//! of, so the row has nothing left to do. A row that says a call never
//! arrived is kept: the call may still be on its way.
//!
//! **These tables are about one kernel data directory.** Sessions and
//! operations are numbered from the start again in a new one, where session
//! 1 would read the old session 1's handover, and nothing on the wire says
//! which directory a call is from. The provider's credential does: the kernel
//! draws it at random and keeps its digest in that directory, so another
//! directory does not take it. The first credential the kernel takes is
//! recorded ([`Store::claim`]), and with any other the provider does not
//! connect ([`Store::is_for`]) until the owner says which case it is
//! (README, "When the kernel's data directory or the credential changes").
//!
//! **A read of the owner's knowledge is made before the transaction**, as it
//! may take long and is not this store's. Only its answer is recorded here.
//!
//! As a second guard, a call is the recorded one only if its session, tool
//! and deadline (an absolute time in milliseconds) are the same. Anything
//! else is refused, never answered with another call's result.

use std::collections::BTreeMap;
use std::sync::Arc;

use mitzo_client_transport::ids::{OpId, SessionId};
use mitzo_client_transport::provider::Invoke;

use crate::knowledge::Library;
use crate::sha256_hex;
use crate::store::Store;
use crate::tools::{self, Action, Reply, Tool};
use crate::work::Ask;

/// How an operation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// Whether the tool did what was asked. If not, nothing was applied.
    pub ok: bool,
    /// What the agent is told.
    pub content: String,
}

impl Answer {
    /// PostgreSQL's text cannot hold NUL, which `content` may repeat from a
    /// name the agent gave, or from another service.
    fn new(ok: bool, content: &str) -> Self {
        Answer {
            ok,
            content: content.replace('\0', "\u{fffd}"),
        }
    }

    /// Nothing was applied, and `why`.
    pub(crate) fn refused(why: impl AsRef<str>) -> Self {
        Self::new(false, why.as_ref())
    }

    /// It was done.
    pub(crate) fn done(content: impl AsRef<str>) -> Self {
        Self::new(true, content.as_ref())
    }

    /// What `tool` said, cut to its limit, or why it refused.
    pub(crate) fn of(tool: &Tool, said: Result<Reply, String>) -> Self {
        match said {
            Ok(reply) => Answer::done(tool.result(reply)),
            Err(why) => Answer::refused(why),
        }
    }
}

/// What is known of an operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It has ended.
    Answer(Answer),
    /// It acts outside this store, and is recorded as begun with no answer.
    Begun {
        /// What to ask, each time the same.
        ask: Ask,
        /// Whether it may have been asked before. False once only: for the
        /// call that has just been recorded.
        earlier: bool,
    },
}

/// What the agent is told of a call that did not arrive, or was cancelled
/// before it ran.
pub(crate) const NEVER_RAN: &str = "This call never ran, and nothing was changed.";

/// The same, for a call that waited here past its deadline.
pub(crate) const TOO_LATE: &str = "The call's time ran out before it started. Nothing was changed.";

/// The same, for a call whose operation ID another call has.
const ID_TAKEN: &str = "Nothing was changed. Another call is recorded under this call's operation \
                        ID, which happens after the kernel's log was replaced. The owner has to \
                        empty the services' tool tables (apps/services/README.md).";

/// What a read of the owner's knowledge gives for a call that is none. No
/// agent is told this.
const NOT_READ: &str = "The owner's knowledge was not read.";

/// A provider credential as [`Store::claim`] keeps it. The credential is 32
/// random bytes, so its digest gives nothing away.
fn digest(credential: &str) -> String {
    sha256_hex(credential.as_bytes())
}

/// The identity of a call, as its row has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Call {
    session: String,
    tool: String,
    deadline: String,
}

impl Call {
    fn of(invoke: &Invoke) -> Self {
        Call {
            session: invoke.session.to_string(),
            tool: invoke.tool.clone(),
            deadline: invoke.deadline.to_string(),
        }
    }
}

/// An operation's row.
#[derive(Debug, Clone)]
struct Row {
    /// `None`: the call never arrived, and may not.
    call: Option<Call>,
    /// What it asks outside this store, if it does.
    ask: Option<Ask>,
    /// `None` while it is begun.
    answer: Option<Answer>,
}

impl Row {
    fn outcome(&self) -> Result<Outcome, String> {
        match (&self.answer, &self.ask) {
            (Some(answer), _) => Ok(Outcome::Answer(answer.clone())),
            (None, Some(ask)) => Ok(Outcome::Begun {
                ask: ask.clone(),
                earlier: true,
            }),
            (None, None) => Err("a row with no answer and no request".into()),
        }
    }

    /// Whether it is another call's than `call`.
    fn is_anothers(&self, call: &Call) -> bool {
        self.call.as_ref().is_some_and(|mine| mine != call)
    }

    /// Reads it from `ok, content, request, session, tool, deadline`.
    fn decode(row: &tokio_postgres::Row) -> Result<Self, String> {
        let request: Option<String> = row.get(2);
        let ask = request
            .map(|r| {
                // What serde says can quote the request, and this is logged.
                serde_json::from_str(&r)
                    .map_err(|e| format!("a stored request, at column {}", e.column()))
            })
            .transpose()?;
        Ok(Row {
            call: row.get::<_, Option<String>>(3).map(|session| Call {
                session,
                tool: row.get(4),
                deadline: row.get(5),
            }),
            ask,
            answer: row.get::<_, Option<bool>>(0).map(|ok| Answer {
                ok,
                content: row.get(1),
            }),
        })
    }
}

/// Reads an operation's row, as [`Row::decode`] takes it.
const READ_ROW: &str = "SELECT ok, content, request, session, tool, deadline \
                        FROM services.tool_operations WHERE op = $1";

/// The in-memory tables, for tests.
#[derive(Debug, Default)]
pub struct MemoryTables {
    /// The digest of the credential the rest belongs to.
    kernel: Option<String>,
    operations: BTreeMap<OpId, Row>,
    /// Each session's handover and its revision.
    handovers: BTreeMap<SessionId, (i64, String)>,
}

/// What `invoke` asks for at `now`, or why it is refused.
fn asked(invoke: &Invoke, now: u64) -> Result<(&'static Tool, Action), String> {
    let tool = tools::find(&invoke.tool)
        .filter(|t| t.provider == tools::PROVIDER)
        .ok_or_else(|| format!("There is no tool named {:?}.", invoke.tool))?;
    if now >= invoke.deadline {
        return Err(TOO_LATE.into());
    }
    Ok((tool, (tool.action)(&invoke.args)?))
}

/// The reply to a handover that was saved as `revision`.
fn saved(revision: i64) -> Reply {
    Reply::whole(format!(
        "Saved as revision {revision}. handover_read gives it back."
    ))
}

/// The reply to a read of `handover` from byte `from`.
fn read_from(handover: Option<&str>, from: usize) -> Reply {
    let none = ("This session has saved no handover.", 0);
    let (whole, from) = handover.map_or(none, |whole| (whole, from));
    Reply::part(String::new(), "handover", whole, from)
}

impl Store {
    /// Whether what is kept here is about the kernel that takes `credential`,
    /// as far as is known: nothing is recorded, or that credential is.
    pub async fn is_for(&self, credential: &str) -> Result<bool, String> {
        let recorded: Option<String> = match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                c.query_opt("SELECT credential_digest FROM services.kernel_store", &[])
                    .await
                    .map_err(|e| format!("read which kernel the tables are for: {e}"))?
                    .map(|row| row.get(0))
            }
            Store::Memory(m) => m.tools().kernel.clone(),
        };
        Ok(recorded.is_none_or(|d| d == digest(credential)))
    }

    /// Records that what is kept here is about the kernel that has just taken
    /// `credential`, unless another is recorded. False if one is.
    pub async fn claim(&self, credential: &str) -> Result<bool, String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                c.execute(
                    "INSERT INTO services.kernel_store (credential_digest) VALUES ($1) \
                     ON CONFLICT DO NOTHING",
                    &[&digest(credential)],
                )
                .await
                .map_err(|e| format!("record which kernel the tables are for: {e}"))?;
            }
            Store::Memory(m) => {
                m.tools().kernel.get_or_insert_with(|| digest(credential));
            }
        }
        self.is_for(credential).await
    }

    /// Runs the call `invoke`, or records that it is begun if it acts outside
    /// this store, or gives what is recorded of it. An error says nothing of
    /// whether it ran: ask with [`Store::settle`]. `knowledge` is what the
    /// tool for the owner's knowledge reads.
    pub async fn run(
        &self,
        invoke: &Invoke,
        now: u64,
        knowledge: &Arc<Library>,
    ) -> Result<Outcome, String> {
        let call = Call::of(invoke);
        let read = match asked(invoke, now) {
            Ok((_, Action::ReadKnowledge(ask))) => knowledge.answer_in_time(ask).await,
            _ => Err(NOT_READ.into()),
        };
        match self {
            Store::Postgres(pg) => {
                // A transaction that is not committed is rolled back when
                // its connection goes, which is when `c` does.
                let c = pg.client().await?;
                run_in(&c, invoke, &call, now, read)
                    .await
                    .map_err(|e| format!("run {}: {e}", invoke.op))
            }
            Store::Memory(m) => {
                let mut t = m.tools();
                if let Some(row) = t.operations.get(&invoke.op) {
                    if !row.is_anothers(&call) {
                        return row.outcome();
                    }
                    if row.answer.is_none() {
                        return Ok(Outcome::Answer(Answer::refused(ID_TAKEN)));
                    }
                }
                let taken = t.operations.contains_key(&invoke.op);
                let answer = match asked(invoke, now) {
                    _ if taken => Answer::refused(ID_TAKEN),
                    Err(why) => Answer::refused(why),
                    Ok((_, Action::Work(ask))) => {
                        let ask = ask.of_call(invoke);
                        let row = Row {
                            call: Some(call),
                            ask: Some(ask.clone()),
                            answer: None,
                        };
                        t.operations.insert(invoke.op, row);
                        return Ok(Outcome::Begun {
                            ask,
                            earlier: false,
                        });
                    }
                    Ok((tool, action)) => {
                        let said = match action {
                            Action::WriteHandover { text } => {
                                let kept = t.handovers.entry(invoke.session).or_default();
                                *kept = (kept.0 + 1, text);
                                Ok(saved(kept.0))
                            }
                            Action::ReadHandover { from } => {
                                let kept = t.handovers.get(&invoke.session);
                                Ok(read_from(kept.map(|(_, text)| text.as_str()), from))
                            }
                            Action::ReadKnowledge(_) => read,
                            Action::Work(_) => unreachable!("begun above"),
                            Action::ReadWeb(_)
                            | Action::SearchWeb(_)
                            | Action::RunGws(_)
                            | Action::ReadGws(_) => {
                                unreachable!("another provider's")
                            }
                        };
                        Answer::of(tool, said)
                    }
                };
                let row = Row {
                    call: Some(call),
                    ask: None,
                    answer: Some(answer.clone()),
                };
                t.operations.insert(invoke.op, row);
                Ok(Outcome::Answer(answer))
            }
        }
    }

    /// What is recorded of `op`. If nothing is, it never ran, and from here
    /// on it never does: that is recorded before it is returned.
    pub async fn settle(&self, op: OpId) -> Result<Outcome, String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                let settled = async {
                    let op = op.to_string();
                    c.execute(
                        "INSERT INTO services.tool_operations (op, ok, content) \
                         VALUES ($1, false, $2) ON CONFLICT (op) DO NOTHING",
                        &[&op, &NEVER_RAN],
                    )
                    .await?;
                    c.query_one(READ_ROW, &[&op]).await
                };
                let row = settled
                    .await
                    .map_err(|e: tokio_postgres::Error| format!("settle {op}: {e}"))?;
                Row::decode(&row)?.outcome()
            }
            Store::Memory(m) => {
                let mut t = m.tools();
                let row = t.operations.entry(op).or_insert_with(|| Row {
                    call: None,
                    ask: None,
                    answer: Some(Answer::refused(NEVER_RAN)),
                });
                row.outcome()
            }
        }
    }

    /// Records the answer of `op`, which was begun.
    pub async fn finish(&self, op: OpId, answer: &Answer) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                c.execute(
                    "UPDATE services.tool_operations SET ok = $2, content = $3 \
                     WHERE op = $1 AND ok IS NULL",
                    &[&op.to_string(), &answer.ok, &answer.content],
                )
                .await
                .map_err(|e| format!("finish {op}: {e}"))?;
            }
            Store::Memory(m) => {
                if let Some(row) = m.tools().operations.get_mut(&op) {
                    row.answer.get_or_insert_with(|| answer.clone());
                }
            }
        }
        Ok(())
    }

    /// Every operation that acts outside this store and that the kernel does
    /// not have the answer of, as far as is known here: each one that is
    /// begun, and each that ended and was not dropped.
    pub async fn outside(&self) -> Result<Vec<OpId>, String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                let rows = c
                    .query(
                        "SELECT op FROM services.tool_operations \
                         WHERE request IS NOT NULL ORDER BY recorded_at, op",
                        &[],
                    )
                    .await
                    .map_err(|e| format!("list the calls that are begun: {e}"))?;
                rows.iter()
                    .map(|r| {
                        let op: String = r.get(0);
                        op.parse::<OpId>()
                            .map_err(|e| format!("a stored operation: {e}"))
                    })
                    .collect()
            }
            Store::Memory(m) => Ok(m
                .tools()
                .operations
                .iter()
                .filter(|(_, row)| row.ask.is_some())
                .map(|(op, _)| *op)
                .collect()),
        }
    }

    /// Drops the answer for `op`, which the kernel has. A record that its
    /// call never arrived stays, and so does one that is begun: it has no
    /// answer yet, whatever another call under its ID was told.
    pub async fn forget(&self, op: OpId) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                c.execute(
                    "DELETE FROM services.tool_operations WHERE op = $1 AND session IS NOT NULL \
                     AND ok IS NOT NULL",
                    &[&op.to_string()],
                )
                .await
                .map_err(|e| format!("forget {op}: {e}"))?;
                Ok(())
            }
            Store::Memory(m) => {
                let mut t = m.tools();
                let ended = |r: &Row| r.call.is_some() && r.answer.is_some();
                if t.operations.get(&op).is_some_and(ended) {
                    t.operations.remove(&op);
                }
                Ok(())
            }
        }
    }
}

/// One call, in one transaction on the connection `c`. `read` is what a read of
/// the owner's knowledge gave, if the call is one.
async fn run_in(
    c: &tokio_postgres::Client,
    invoke: &Invoke,
    call: &Call,
    now: u64,
    read: Result<Reply, String>,
) -> Result<Outcome, String> {
    let sql = |e: tokio_postgres::Error| e.to_string();
    let op = invoke.op.to_string();
    let Call {
        session,
        tool,
        deadline,
    } = call;
    c.batch_execute("BEGIN").await.map_err(sql)?;
    // Waits for any other transaction that has the row, and then sees it.
    let mine = c
        .execute(
            "INSERT INTO services.tool_operations (op, session, tool, deadline, ok, content) \
             VALUES ($1, $2, $3, $4, false, '') ON CONFLICT (op) DO NOTHING",
            &[&op, session, tool, deadline],
        )
        .await
        .map_err(sql)?
        == 1;
    let answer = if mine {
        match asked(invoke, now) {
            Err(why) => Answer::refused(why),
            Ok((_, Action::Work(ask))) => {
                let ask = ask.of_call(invoke);
                let request = serde_json::to_string(&ask).map_err(|e| format!("encode: {e}"))?;
                c.execute(
                    "UPDATE services.tool_operations SET ok = NULL, request = $2 WHERE op = $1",
                    &[&op, &request],
                )
                .await
                .map_err(sql)?;
                // Only what is committed may be asked.
                c.batch_execute("COMMIT").await.map_err(sql)?;
                return Ok(Outcome::Begun {
                    ask,
                    earlier: false,
                });
            }
            Ok((tool, action)) => {
                let said = act(c, session, action, read).await.map_err(sql)?;
                Answer::of(tool, said)
            }
        }
    } else {
        let recorded = Row::decode(&c.query_one(READ_ROW, &[&op]).await.map_err(sql)?)?;
        let anothers = recorded.is_anothers(call);
        // Another call that is begun keeps its row: its outcome is not known.
        if !anothers || recorded.answer.is_none() {
            c.batch_execute("ROLLBACK").await.map_err(sql)?;
            return if anothers {
                Ok(Outcome::Answer(Answer::refused(ID_TAKEN)))
            } else {
                recorded.outcome()
            };
        }
        Answer::refused(ID_TAKEN)
    };
    c.execute(
        "UPDATE services.tool_operations \
         SET session = $2, tool = $3, deadline = $4, ok = $5, content = $6, request = NULL \
         WHERE op = $1",
        &[&op, session, tool, deadline, &answer.ok, &answer.content],
    )
    .await
    .map_err(sql)?;
    c.batch_execute("COMMIT").await.map_err(sql)?;
    Ok(Outcome::Answer(answer))
}

/// Does what was asked, in the transaction open on `c`, or says why it did
/// nothing. `read` is as in [`run_in`].
async fn act(
    c: &tokio_postgres::Client,
    session: &String,
    action: Action,
    read: Result<Reply, String>,
) -> Result<Result<Reply, String>, tokio_postgres::Error> {
    match action {
        Action::WriteHandover { text } => {
            let row = c
                .query_one(
                    "INSERT INTO services.handovers AS kept (session, revision, text) \
                     VALUES ($1, 1, $2) ON CONFLICT (session) DO UPDATE \
                     SET revision = kept.revision + 1, text = excluded.text, written_at = now() \
                     RETURNING revision",
                    &[session, &text],
                )
                .await?;
            Ok(Ok(saved(row.get(0))))
        }
        Action::ReadHandover { from } => {
            let row = c
                .query_opt(
                    "SELECT text FROM services.handovers WHERE session = $1",
                    &[session],
                )
                .await?;
            Ok(Ok(read_from(row.as_ref().map(|r| r.get(0)), from)))
        }
        Action::ReadKnowledge(_) => Ok(read),
        Action::Work(_) => unreachable!("begun before this"),
        Action::ReadWeb(_) | Action::SearchWeb(_) | Action::RunGws(_) | Action::ReadGws(_) => {
            unreachable!("another provider's")
        }
    }
}
