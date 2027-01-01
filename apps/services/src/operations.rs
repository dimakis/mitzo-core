//! What a tool call does, once for each operation ID (application spec,
//! section 9, slice 15; kernel note, section 3.2, rows 12, 18 and 28).
//!
//! **One transaction.** A call's effect and its answer are written together,
//! under a row that only one writer can have: the operation's. A process
//! killed at any moment has done both or neither. Called again, or asked by
//! the kernel, it gives the recorded answer and does nothing.
//!
//! **An operation with no row was never applied**, so its outcome is never
//! unknown. [`Store::settle`] writes that it was not, under the same row, and
//! only then says so. The effect can no longer happen: a call that arrives
//! later, or a transaction still open on a connection that was given up,
//! finds the row taken. This holds only while every effect is in this store.
//! A tool that acts outside it must first commit a row that says it has
//! begun, and must not be settled as not applied while that row stands.
//!
//! **A failure was never applied**, because nothing is written before the
//! last check has passed. So an answer that is not `ok` is always reported
//! as `not_applied`.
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

/// How an operation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// Whether the tool did what was asked. If not, nothing was applied.
    pub ok: bool,
    /// What the agent is told.
    pub content: String,
}

impl Answer {
    /// `why` may repeat a name the agent gave, and PostgreSQL's text cannot
    /// hold NUL.
    fn refused(why: impl Into<String>) -> Self {
        Answer {
            ok: false,
            content: why.into().replace('\0', "\u{fffd}"),
        }
    }

    /// What `tool` said, cut to its limit, or why it refused.
    fn of(tool: &Tool, said: Result<Reply, String>) -> Self {
        match said {
            Ok(reply) => Answer {
                ok: true,
                content: tool.result(reply),
            },
            Err(why) => Answer::refused(why),
        }
    }
}

/// What the agent is told of a call that did not arrive, or was cancelled
/// before it ran.
const NEVER_RAN: &str = "This call never ran, and nothing was changed.";

/// The same, for a call that waited here past its deadline.
const TOO_LATE: &str = "The call's time ran out before it started. Nothing was changed.";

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
    answer: Answer,
}

impl Row {
    /// The answer to `call`, or `None` if the row is another call's.
    fn answer_to(&self, call: &Call) -> Option<Answer> {
        match &self.call {
            Some(mine) if mine != call => None,
            _ => Some(self.answer.clone()),
        }
    }
}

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
        .ok_or_else(|| format!("There is no tool named {:?}.", invoke.tool))?;
    if now >= invoke.deadline {
        return Err(TOO_LATE.into());
    }
    Ok((tool, (tool.action)(&invoke.args)?))
}

/// The reply to a handover that was saved as `revision`.
fn saved(revision: i64) -> Reply {
    Reply {
        head: String::new(),
        text: format!("Saved as revision {revision}. handover_read gives it back."),
        from: 0,
    }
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

    /// Runs the call `invoke`, or gives the answer recorded for it. An error
    /// says nothing of whether it ran: ask with [`Store::settle`].
    /// `knowledge` is what the tool for the owner's knowledge reads.
    pub async fn run(
        &self,
        invoke: &Invoke,
        now: u64,
        knowledge: &Arc<Library>,
    ) -> Result<Answer, String> {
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
                if let Some(row) = t.operations.get(&invoke.op)
                    && let Some(answer) = row.answer_to(&call)
                {
                    return Ok(answer);
                }
                let taken = t.operations.contains_key(&invoke.op);
                let answer = match asked(invoke, now) {
                    _ if taken => Answer::refused(ID_TAKEN),
                    Err(why) => Answer::refused(why),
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
                        };
                        Answer::of(tool, said)
                    }
                };
                let row = Row {
                    call: Some(call),
                    answer: answer.clone(),
                };
                t.operations.insert(invoke.op, row);
                Ok(answer)
            }
        }
    }

    /// The answer recorded for `op`. If there is none, it never ran, and from
    /// here on it never does: that is recorded before it is returned.
    pub async fn settle(&self, op: OpId) -> Result<Answer, String> {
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
                    let row = c
                        .query_one(
                            "SELECT ok, content FROM services.tool_operations WHERE op = $1",
                            &[&op],
                        )
                        .await?;
                    Ok(Answer {
                        ok: row.get(0),
                        content: row.get(1),
                    })
                };
                settled
                    .await
                    .map_err(|e: tokio_postgres::Error| format!("settle {op}: {e}"))
            }
            Store::Memory(m) => {
                let mut t = m.tools();
                let row = t.operations.entry(op).or_insert_with(|| Row {
                    call: None,
                    answer: Answer::refused(NEVER_RAN),
                });
                Ok(row.answer.clone())
            }
        }
    }

    /// Drops the answer for `op`, which the kernel has. A record that its
    /// call never arrived stays.
    pub async fn forget(&self, op: OpId) -> Result<(), String> {
        match self {
            Store::Postgres(pg) => {
                let c = pg.client().await?;
                c.execute(
                    "DELETE FROM services.tool_operations WHERE op = $1 AND session IS NOT NULL",
                    &[&op.to_string()],
                )
                .await
                .map_err(|e| format!("forget {op}: {e}"))?;
                Ok(())
            }
            Store::Memory(m) => {
                let mut t = m.tools();
                if t.operations.get(&op).is_some_and(|r| r.call.is_some()) {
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
) -> Result<Answer, tokio_postgres::Error> {
    let op = invoke.op.to_string();
    let Call {
        session,
        tool,
        deadline,
    } = call;
    c.batch_execute("BEGIN").await?;
    // Waits for any other transaction that has the row, and then sees it.
    let mine = c
        .execute(
            "INSERT INTO services.tool_operations (op, session, tool, deadline, ok, content) \
             VALUES ($1, $2, $3, $4, false, '') ON CONFLICT (op) DO NOTHING",
            &[&op, session, tool, deadline],
        )
        .await?
        == 1;
    let answer = if mine {
        match asked(invoke, now) {
            Err(why) => Answer::refused(why),
            Ok((tool, action)) => Answer::of(tool, act(c, session, action, read).await?),
        }
    } else {
        let row = c
            .query_one(
                "SELECT session, tool, deadline, ok, content \
                 FROM services.tool_operations WHERE op = $1",
                &[&op],
            )
            .await?;
        let recorded = Row {
            call: row.get::<_, Option<String>>(0).map(|session| Call {
                session,
                tool: row.get(1),
                deadline: row.get(2),
            }),
            answer: Answer {
                ok: row.get(3),
                content: row.get(4),
            },
        };
        match recorded.answer_to(call) {
            Some(answer) => {
                c.batch_execute("ROLLBACK").await?;
                return Ok(answer);
            }
            None => Answer::refused(ID_TAKEN),
        }
    };
    c.execute(
        "UPDATE services.tool_operations \
         SET session = $2, tool = $3, deadline = $4, ok = $5, content = $6 WHERE op = $1",
        &[&op, session, tool, deadline, &answer.ok, &answer.content],
    )
    .await?;
    c.batch_execute("COMMIT").await?;
    Ok(answer)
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
    }
}
