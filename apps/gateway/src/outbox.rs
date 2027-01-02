//! The owner's messages waiting to be sent and the holds his stops place
//! (application spec, sections 3.4, 3.5 and 4.5): what the gateway owns
//! beyond the logins (`migrations/0002_owner_messages.sql`).
//!
//! - A **message** is the text of one owner's message for one session, under
//!   the ID the device gave it. The device's outbox resends it with the same
//!   ID until the gateway answers, so a message is stored once whatever the
//!   number of sends. The [`deliver`](crate::deliver) module decides when it
//!   goes, and whether as a turn or a steer.
//! - A **hold** is a stop's record for one session: the stop's request ID,
//!   the commands the device made for it and what each was answered. While
//!   it holds, nothing of the owner's waiting messages goes to that session.
//!
//! Both are stored in PostgreSQL. A hold that cannot be stored there (the
//! database is down) is written to a small file of the gateway's own,
//! [`HoldFile`], and kept in memory, so that it is in force across a restart
//! and is written into the store when the database returns (section 3.5,
//! "Stopping does not depend on the database").

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use mitzo_client_events::Cursor;
use mitzo_client_transport::wire::CommandParams;
use serde::{Deserialize, Serialize};
use tokio_postgres::NoTls;

use crate::logins::StoreError;
use crate::{Diagnostic, DiagnosticSink};

/// The migration of these tables, applied at start-up after the logins'.
/// Idempotent.
pub const MIGRATION: &str = include_str!("../migrations/0002_owner_messages.sql");

/// The longest message ID a device may give, in bytes. Its attempts' command
/// IDs add a suffix and must stay within the general identifier's 128.
pub const MESSAGE_ID_MAX: usize = 100;

/// How long a message that is finished (sent, or taken back) is kept, in
/// days, so that a device resending it late is answered and not sent twice.
pub const FINISHED_KEPT_DAYS: i32 = 7;

/// What became of a message, as far as the gateway knows. From `sent` on,
/// the kernel's events are the record; the gateway only follows a steer
/// until it has an outcome, because one not delivered goes again as a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MessageState {
    /// Held by the gateway, in order, and why.
    Waiting {
        /// What it waits behind.
        behind: Behind,
    },
    /// Handed to the kernel; its answer has not arrived. If it was lost, the
    /// same command is sent again, with the same ID, until the kernel
    /// answers: a command it admitted is answered with its original receipt.
    Sending {
        /// Why the last answer was lost (a gateway code), if it was.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lost: Option<String>,
    },
    /// Admitted as a steer; its outcome has not been recorded yet.
    Steered,
    /// Finished: admitted as a turn, or a steer with this outcome.
    Sent {
        /// How it ended.
        outcome: Outcome,
    },
    /// Kept back by a stop: listed, unsent, until the owner sends it or
    /// takes it back.
    Kept,
    /// Refused by the kernel for a reason only the owner can resolve. It is
    /// not sent again by itself.
    Refused {
        /// The kernel's refusal code.
        code: String,
    },
    /// Taken back into the composer before it was sent. Finished.
    TakenBack,
}

impl MessageState {
    /// Whether nothing more happens to it.
    pub fn finished(&self) -> bool {
        matches!(self, Self::Sent { .. } | Self::TakenBack)
    }

    /// Whether a message in this state was never handed over. A kept
    /// message may still have been (see [`Message::can_take_back`]).
    pub fn can_take_back(&self) -> bool {
        matches!(
            self,
            Self::Waiting { .. } | Self::Kept | Self::Refused { .. }
        )
    }
}

/// What a waiting message waits behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Behind {
    /// Not looked at yet.
    Queued,
    /// The owner's earlier message to the same session, which has no
    /// outcome yet.
    EarlierMessage,
    /// A steer of the running turn is pending (the kernel takes one at a
    /// time).
    PendingSteer,
    /// The session's current turn, which cannot take a steer now (it is
    /// waiting to start, being cancelled, or its harness does not steer).
    Turn,
    /// The kernel's refusal of the last attempt, which the next event of the
    /// session may change (`busy`, `stale`, `steer_pending`,
    /// `no_running_turn`).
    Kernel {
        /// The refusal code.
        code: String,
    },
    /// The gateway cannot reach the kernel, or its store.
    Gateway {
        /// The gateway's code.
        code: String,
    },
}

/// How a sent message ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Admitted as a turn.
    Turn,
    /// A steer, read during its turn.
    Taken,
    /// A steer, which became the next turn.
    BecameTurn,
    /// A steer, discarded (the agent was restarted). The owner decides.
    Discarded,
    /// A steer whose delivery the kernel does not know. The owner decides.
    DeliveryUnknown,
    /// A steer whose record the gateway could no longer read (the log was
    /// rotated past it). The kernel's events still say what became of it.
    NotFollowed,
}

/// Whether an attempt is a turn or a steer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptKind {
    /// `turn.submit`.
    Turn,
    /// `turn.steer`.
    Steer,
}

/// The latest command made for a message. It is stored before it is handed
/// over, so that an answer that is lost is asked for again with exactly the
/// same command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    /// Turn or steer.
    pub kind: AttemptKind,
    /// The command, as sent. Its ID is the message's ID for the first
    /// attempt and `<id>.<n>` for the n-th.
    pub params: CommandParams,
    /// The kernel cursor its decision was read at: what became of it is in
    /// the log after this.
    pub from: Cursor,
    /// For a steer, the turn it names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
}

/// One owner's message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// The device's ID for it.
    pub id: String,
    /// The session it is for, in decimal as on the kernel's wire.
    #[serde(with = "decimal")]
    pub session: u64,
    /// Its text, unchanged.
    pub text: String,
    /// Its place in the order of waiting messages.
    pub seq: i64,
    /// Bumped at every change; a device keeps the highest it has seen.
    pub rev: i64,
    /// What became of it.
    #[serde(flatten)]
    pub state: MessageState,
    /// It goes as a turn: an earlier steer of it was not delivered.
    #[serde(default)]
    pub as_turn: bool,
    /// How many commands have been made for it.
    #[serde(default)]
    pub attempts: u32,
    /// The latest of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<Attempt>,
    /// The kernel's ID of its steer, once the log has shown it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer: Option<String>,
    /// A turn whose harness refused a steer: it waits for that turn to end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_steer_turn: Option<String>,
    /// Kept back by a stop while its latest command's answer was unknown:
    /// the kernel may have admitted it. It is not sent again by itself.
    /// When the owner sends it, that same command goes first, so a command
    /// already admitted is answered with its receipt and is not sent twice.
    #[serde(default)]
    pub unsettled: bool,
}

impl Message {
    /// Whether the owner may take it back: it was certainly never admitted.
    /// An `unsettled` message may have been, so it cannot be taken back; the
    /// owner sends it, which repeats its command and settles it.
    pub fn can_take_back(&self) -> bool {
        self.state.can_take_back() && !self.unsettled
    }
}

/// What a stop's command was answered, as recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum StopAnswer {
    /// Not forwarded yet.
    None,
    /// The kernel's result (admitted, duplicate or no effect), in its shape.
    Result {
        /// The result.
        result: serde_json::Value,
    },
    /// The kernel's refusal, in its shape.
    Refused {
        /// The refusal.
        refused: serde_json::Value,
    },
    /// The gateway could not forward it or lost its answer. The device
    /// completes the stop by sending it again.
    Gateway {
        /// The gateway's code.
        code: String,
    },
}

/// One command of a stop and its answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StopCommand {
    /// The command, as the device made it.
    pub params: CommandParams,
    /// Its answer.
    pub answer: StopAnswer,
}

/// A stop's hold on one session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    /// The session, in decimal as on the kernel's wire.
    #[serde(with = "decimal")]
    pub session: u64,
    /// The stop's request ID, as the device made it.
    pub stop: String,
    /// When the stop was made, in milliseconds since the Unix epoch.
    pub placed_at_ms: i64,
    /// The stop's commands (a cancel, a restart, or none).
    pub commands: Vec<StopCommand>,
    /// Whether the hold is in the store. `false`: it is only in the
    /// gateway's local file, and the stop is incomplete until it is.
    #[serde(default)]
    pub recorded: bool,
    /// Services have not confirmed the hold, so an input that is not the
    /// owner's could still have been on its way when the stop was made. The
    /// stop is incomplete until they do. Never set without services.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unconfirmed: bool,
}

/// A session number as the kernel's wire writes it: a decimal string.
pub mod decimal {
    use serde::{Deserialize, Deserializer, Serializer};

    /// Writes `n` in decimal.
    pub fn serialize<S: Serializer>(n: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(n)
    }

    /// Reads a canonical decimal string.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let s = String::deserialize(d)?;
        parse(&s).ok_or_else(|| serde::de::Error::custom("a session is a canonical decimal"))
    }

    /// A canonical decimal (no sign, no leading zero), or `None`.
    pub fn parse(s: &str) -> Option<u64> {
        let canonical = !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s == "0" || !s.starts_with('0'));
        if canonical { s.parse().ok() } else { None }
    }
}

/// The gateway's store of messages and holds.
pub enum Outbox {
    /// PostgreSQL: the only store outside tests.
    Postgres(PgOutbox),
    /// In memory, with a switch that makes it unreachable.
    #[cfg(test)]
    Memory(Arc<memory::MemoryOutbox>),
}

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Postgres(_) => f.write_str("Outbox::Postgres"),
            #[cfg(test)]
            Self::Memory(_) => f.write_str("Outbox::Memory"),
        }
    }
}

/// The longest one store call may take, connecting included. Past it the
/// call fails as if the database were down: a database that is partitioned
/// or stalled must not hold up a stop, which the gateway forwards whatever
/// the store does (application spec, section 3.5).
#[cfg(not(test))]
pub const STORE_DEADLINE: Duration = Duration::from_secs(3);
/// The longest one store call may take, in tests.
#[cfg(test)]
pub const STORE_DEADLINE: Duration = Duration::from_millis(200);

/// Runs one store call within [`STORE_DEADLINE`].
pub(crate) async fn bounded<T>(
    what: &str,
    call: impl std::future::Future<Output = Result<T, StoreError>>,
) -> Result<T, StoreError> {
    match tokio::time::timeout(STORE_DEADLINE, call).await {
        Ok(out) => out,
        Err(_) => Err(StoreError(format!(
            "{what}: no answer within {STORE_DEADLINE:?}"
        ))),
    }
}

impl Outbox {
    /// Every message that is not finished, in order, and every hold.
    pub async fn load(&self) -> Result<(Vec<Message>, Vec<Hold>), StoreError> {
        bounded("load", async {
            match self {
                Self::Postgres(p) => p.load().await,
                #[cfg(test)]
                Self::Memory(m) => {
                    m.gate().await;
                    m.load()
                }
            }
        })
        .await
    }

    /// Drops the finished messages, and the records of stops whose hold is
    /// not in force, that have not changed for [`FINISHED_KEPT_DAYS`].
    pub async fn prune(&self) -> Result<(), StoreError> {
        bounded("prune", async {
            match self {
                Self::Postgres(p) => p.prune().await,
                #[cfg(test)]
                Self::Memory(m) => {
                    m.gate().await;
                    m.prune()
                }
            }
        })
        .await
    }

    /// One message by its ID, finished or not.
    pub async fn message(&self, id: &str) -> Result<Option<Message>, StoreError> {
        bounded("read message", async {
            match self {
                Self::Postgres(p) => p.message(id).await,
                #[cfg(test)]
                Self::Memory(m) => {
                    m.gate().await;
                    m.message(id)
                }
            }
        })
        .await
    }

    /// Writes a message, replacing the row with its ID.
    pub async fn put_message(&self, m: &Message) -> Result<(), StoreError> {
        bounded("write message", async {
            match self {
                Self::Postgres(p) => p.put_message(m).await,
                #[cfg(test)]
                Self::Memory(s) => {
                    s.gate().await;
                    s.put_message(m)
                }
            }
        })
        .await
    }

    /// Writes a hold, replacing the session's, and its stop's record, in
    /// one statement.
    pub async fn put_hold(&self, h: &Hold) -> Result<(), StoreError> {
        bounded("write hold", async {
            match self {
                Self::Postgres(p) => p.put_hold(h).await,
                #[cfg(test)]
                Self::Memory(m) => {
                    m.gate().await;
                    m.put_hold(h)
                }
            }
        })
        .await
    }

    /// Removes a session's hold. Its stop's record stays.
    pub async fn remove_hold(&self, session: u64) -> Result<(), StoreError> {
        bounded("lift hold", async {
            match self {
                Self::Postgres(p) => p.remove_hold(session).await,
                #[cfg(test)]
                Self::Memory(m) => {
                    m.gate().await;
                    m.remove_hold(session)
                }
            }
        })
        .await
    }

    /// A stop's record by its ID, whether or not its hold is still in force.
    pub async fn stop(&self, id: &str) -> Result<Option<Hold>, StoreError> {
        bounded("read stop", async {
            match self {
                Self::Postgres(p) => p.stop(id).await,
                #[cfg(test)]
                Self::Memory(m) => {
                    m.gate().await;
                    m.stop(id)
                }
            }
        })
        .await
    }
}

fn session_key(session: u64) -> Result<i64, StoreError> {
    i64::try_from(session).map_err(|_| StoreError("session number out of range".into()))
}

fn encode<T: Serialize>(what: &str, v: &T) -> Result<String, StoreError> {
    serde_json::to_string(v).map_err(|e| StoreError(format!("encode {what}: {e}")))
}

fn decode<T: for<'de> Deserialize<'de>>(what: &str, s: &str) -> Result<T, StoreError> {
    serde_json::from_str(s).map_err(|e| StoreError(format!("decode {what}: {e}")))
}

/// The PostgreSQL store, on its own connection.
pub struct PgOutbox {
    config: String,
    client: tokio::sync::Mutex<Option<Arc<tokio_postgres::Client>>>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for PgOutbox {
    /// The connection string is not shown: it may hold a password.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgOutbox").finish_non_exhaustive()
    }
}

impl PgOutbox {
    /// A store over `config` (a libpq-style connection string). Connects on
    /// first use, and again after the connection is lost.
    pub fn new(config: impl Into<String>, diag: DiagnosticSink) -> Self {
        Self {
            config: config.into(),
            client: tokio::sync::Mutex::new(None),
            diag,
        }
    }

    async fn client(&self) -> Result<Arc<tokio_postgres::Client>, StoreError> {
        let mut slot = self.client.lock().await;
        if let Some(c) = slot.as_ref()
            && !c.is_closed()
        {
            return Ok(c.clone());
        }
        *slot = None;
        let mut config: tokio_postgres::Config = self
            .config
            .parse()
            .map_err(|e| StoreError(format!("connection string: {e}")))?;
        // A dead peer is found by keepalives, not by the operating system's
        // TCP timeout; every call is bounded besides (`STORE_DEADLINE`).
        config.connect_timeout(STORE_DEADLINE);
        config.keepalives(true);
        config.keepalives_idle(Duration::from_secs(10));
        let (client, connection) = config
            .connect(NoTls)
            .await
            .map_err(|e| StoreError(format!("connect: {e}")))?;
        let diag = self.diag.clone();
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                diag(Diagnostic {
                    stage: "outbox_connection",
                    code: "store_connection_closed",
                    detail: e.to_string(),
                });
            }
        });
        let client = Arc::new(client);
        *slot = Some(client.clone());
        Ok(client)
    }

    async fn prune(&self) -> Result<(), StoreError> {
        let c = self.client().await?;
        c.execute(
            "DELETE FROM gateway.owner_messages \
             WHERE finished AND updated_at < now() - make_interval(days => $1)",
            &[&FINISHED_KEPT_DAYS],
        )
        .await
        .map_err(|e| StoreError(format!("prune messages: {e}")))?;
        c.execute(
            "DELETE FROM gateway.stops \
             WHERE updated_at < now() - make_interval(days => $1) \
               AND id NOT IN (SELECT stop FROM gateway.session_holds)",
            &[&FINISHED_KEPT_DAYS],
        )
        .await
        .map_err(|e| StoreError(format!("prune stops: {e}")))?;
        Ok(())
    }

    async fn load(&self) -> Result<(Vec<Message>, Vec<Hold>), StoreError> {
        let c = self.client().await?;
        let rows = c
            .query(
                "SELECT body FROM gateway.owner_messages WHERE NOT finished ORDER BY seq",
                &[],
            )
            .await
            .map_err(|e| StoreError(format!("load messages: {e}")))?;
        let messages = rows
            .iter()
            .map(|r| decode::<Message>("message", r.get(0)))
            .collect::<Result<Vec<_>, _>>()?;
        let rows = c
            .query(
                "SELECT body FROM gateway.session_holds ORDER BY session",
                &[],
            )
            .await
            .map_err(|e| StoreError(format!("load holds: {e}")))?;
        let holds = rows
            .iter()
            .map(|r| {
                decode::<Hold>("hold", r.get(0)).map(|mut h| {
                    h.recorded = true;
                    h
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((messages, holds))
    }

    async fn message(&self, id: &str) -> Result<Option<Message>, StoreError> {
        let c = self.client().await?;
        let row = c
            .query_opt(
                "SELECT body FROM gateway.owner_messages WHERE id = $1",
                &[&id],
            )
            .await
            .map_err(|e| StoreError(format!("read message: {e}")))?;
        row.map(|r| decode::<Message>("message", r.get(0)))
            .transpose()
    }

    async fn put_message(&self, m: &Message) -> Result<(), StoreError> {
        let body = encode("message", m)?;
        let session = session_key(m.session)?;
        let finished = m.state.finished();
        let c = self.client().await?;
        c.execute(
            "INSERT INTO gateway.owner_messages (id, session, seq, finished, body) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (id) DO UPDATE SET seq = EXCLUDED.seq, \
               finished = EXCLUDED.finished, body = EXCLUDED.body, updated_at = now()",
            &[&m.id, &session, &m.seq, &finished, &body],
        )
        .await
        .map_err(|e| StoreError(format!("write message: {e}")))?;
        Ok(())
    }

    async fn put_hold(&self, h: &Hold) -> Result<(), StoreError> {
        let mut stored = h.clone();
        stored.recorded = true;
        let body = encode("hold", &stored)?;
        let session = session_key(h.session)?;
        let c = self.client().await?;
        // One statement, so the hold and its stop's record agree.
        c.execute(
            "WITH stop AS ( \
               INSERT INTO gateway.stops (id, session, body) VALUES ($2, $1, $3) \
               ON CONFLICT (id) DO UPDATE SET body = EXCLUDED.body, updated_at = now()) \
             INSERT INTO gateway.session_holds (session, stop, body) VALUES ($1, $2, $3) \
             ON CONFLICT (session) DO UPDATE SET stop = EXCLUDED.stop, body = EXCLUDED.body, \
               placed_at = now()",
            &[&session, &h.stop, &body],
        )
        .await
        .map_err(|e| StoreError(format!("write hold: {e}")))?;
        Ok(())
    }

    async fn stop(&self, id: &str) -> Result<Option<Hold>, StoreError> {
        let c = self.client().await?;
        let row = c
            .query_opt("SELECT body FROM gateway.stops WHERE id = $1", &[&id])
            .await
            .map_err(|e| StoreError(format!("read stop: {e}")))?;
        row.map(|r| {
            decode::<Hold>("stop", r.get(0)).map(|mut h| {
                h.recorded = true;
                h
            })
        })
        .transpose()
    }

    async fn remove_hold(&self, session: u64) -> Result<(), StoreError> {
        let session = session_key(session)?;
        let c = self.client().await?;
        c.execute(
            "DELETE FROM gateway.session_holds WHERE session = $1",
            &[&session],
        )
        .await
        .map_err(|e| StoreError(format!("lift hold: {e}")))?;
        Ok(())
    }
}

/// The gateway's own small file of holds not yet in the store. It is
/// written whole, through a temporary file and a rename, and synced, so a
/// crash leaves the old set or the new one.
#[derive(Debug, Clone)]
pub struct HoldFile {
    path: Option<PathBuf>,
}

impl HoldFile {
    /// The file `holds.json` in `dir`, or no file at all (`None`): a hold
    /// the store cannot take is then kept in memory only, and reported.
    pub fn new(dir: Option<&Path>) -> Self {
        Self {
            path: dir.map(|d| d.join("holds.json")),
        }
    }

    /// Whether there is a file.
    pub fn exists(&self) -> bool {
        self.path.is_some()
    }

    /// The holds in the file; none if there is no file yet.
    pub fn read(&self) -> Result<Vec<Hold>, String> {
        let Some(path) = &self.path else {
            return Ok(Vec::new());
        };
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Vec<Hold>>(&bytes)
                .map(|hs| {
                    hs.into_iter()
                        .map(|mut h| {
                            h.recorded = false;
                            h
                        })
                        .collect()
                })
                .map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Replaces the file's holds with `holds`.
    pub fn write(&self, holds: &[&Hold]) -> Result<(), String> {
        use std::io::Write;
        let Some(path) = &self.path else {
            return Err("no state_dir is configured for the hold file".into());
        };
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec(holds).map_err(|e| e.to_string())?;
        let write = || -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)?;
            if let Some(dir) = path.parent() {
                std::fs::File::open(dir)?.sync_all()?;
            }
            Ok(())
        };
        write().map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
pub mod memory {
    //! The store in memory, for tests. [`MemoryOutbox::set_down`] makes every
    //! call fail as an unreachable database would; [`MemoryOutbox::set_hung`]
    //! makes every call wait forever, as a partitioned or stalled one would.

    use std::collections::BTreeMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{FINISHED_KEPT_DAYS, Hold, Message};
    use crate::logins::StoreError;

    /// The store in memory. Messages and stops' records are kept with when
    /// they last changed, by the runtime's clock, which a test can move.
    #[derive(Debug, Default)]
    pub struct MemoryOutbox {
        messages: Mutex<BTreeMap<String, (Instant, Message)>>,
        holds: Mutex<BTreeMap<u64, Hold>>,
        stops: Mutex<BTreeMap<String, (Instant, Hold)>>,
        down: AtomicBool,
        hung: AtomicBool,
    }

    impl MemoryOutbox {
        /// Makes the store unreachable, or reachable again.
        pub fn set_down(&self, down: bool) {
            self.down.store(down, Ordering::SeqCst);
        }

        /// Makes every call wait with no answer, or answer again.
        pub fn set_hung(&self, hung: bool) {
            self.hung.store(hung, Ordering::SeqCst);
        }

        /// Waits forever while the store is hung.
        pub(crate) async fn gate(&self) {
            if self.hung.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
        }

        pub(crate) fn stop(&self, id: &str) -> Result<Option<Hold>, StoreError> {
            self.up()?;
            Ok(self.stops.lock().unwrap().get(id).map(|(_, h)| h.clone()))
        }

        fn up(&self) -> Result<(), StoreError> {
            if self.down.load(Ordering::SeqCst) {
                Err(StoreError("connect: the test database is down".into()))
            } else {
                Ok(())
            }
        }

        /// The stored holds, as stored.
        pub fn holds(&self) -> Vec<Hold> {
            self.holds.lock().unwrap().values().cloned().collect()
        }

        pub(crate) fn prune(&self) -> Result<(), StoreError> {
            self.up()?;
            let kept = Duration::from_secs(u64::from(FINISHED_KEPT_DAYS.unsigned_abs()) * 86_400);
            let held = self.holds();
            self.messages
                .lock()
                .unwrap()
                .retain(|_, (at, m)| !m.state.finished() || at.elapsed() <= kept);
            self.stops
                .lock()
                .unwrap()
                .retain(|id, (at, _)| held.iter().any(|h| h.stop == *id) || at.elapsed() <= kept);
            Ok(())
        }

        pub(crate) fn load(&self) -> Result<(Vec<Message>, Vec<Hold>), StoreError> {
            self.up()?;
            let mut ms: Vec<Message> = self
                .messages
                .lock()
                .unwrap()
                .values()
                .map(|(_, m)| m.clone())
                .filter(|m| !m.state.finished())
                .collect();
            ms.sort_by_key(|m| m.seq);
            Ok((ms, self.holds()))
        }

        pub(crate) fn message(&self, id: &str) -> Result<Option<Message>, StoreError> {
            self.up()?;
            let messages = self.messages.lock().unwrap();
            Ok(messages.get(id).map(|(_, m)| m.clone()))
        }

        pub(crate) fn put_message(&self, m: &Message) -> Result<(), StoreError> {
            self.up()?;
            self.messages
                .lock()
                .unwrap()
                .insert(m.id.clone(), (Instant::now(), m.clone()));
            Ok(())
        }

        pub(crate) fn put_hold(&self, h: &Hold) -> Result<(), StoreError> {
            self.up()?;
            let mut h = h.clone();
            h.recorded = true;
            self.stops
                .lock()
                .unwrap()
                .insert(h.stop.clone(), (Instant::now(), h.clone()));
            self.holds.lock().unwrap().insert(h.session, h);
            Ok(())
        }

        pub(crate) fn remove_hold(&self, session: u64) -> Result<(), StoreError> {
            self.up()?;
            self.holds.lock().unwrap().remove(&session);
            Ok(())
        }
    }
}

#[cfg(test)]
mod pg_tests {
    //! The PostgreSQL store against a real server (`cargo test -p
    //! mitzo-gateway -- --ignored`, with `MITZO_GATEWAY_TEST_DATABASE`). They
    //! share the logins' tests' schema, so each holds their lock.

    use mitzo_client_events::Cursor;
    use mitzo_client_transport::wire::{Command, CommandParams};

    use super::*;
    use crate::logins::PgLogins;

    async fn store() -> (PgOutbox, tokio::sync::MutexGuard<'static, ()>) {
        let guard = crate::logins::pg_serial().lock().await;
        let url = std::env::var("MITZO_GATEWAY_TEST_DATABASE")
            .expect("MITZO_GATEWAY_TEST_DATABASE names the test database");
        let (c, conn) = tokio_postgres::connect(&url, NoTls)
            .await
            .expect("connects");
        tokio::spawn(conn);
        c.batch_execute("DROP SCHEMA IF EXISTS gateway CASCADE; CREATE SCHEMA gateway;")
            .await
            .expect("resets the schema");
        let diag: DiagnosticSink = Arc::new(|_| {});
        PgLogins::new(url.clone(), diag.clone())
            .migrate()
            .await
            .expect("migrates");
        (PgOutbox::new(url, diag), guard)
    }

    fn message(id: &str, seq: i64, state: MessageState) -> Message {
        Message {
            id: id.into(),
            session: 7,
            text: "hello".into(),
            seq,
            rev: 1,
            state,
            as_turn: false,
            attempts: 1,
            attempt: Some(Attempt {
                kind: AttemptKind::Turn,
                params: CommandParams {
                    id: id.parse().unwrap(),
                    owner: "o".parse().unwrap(),
                    generation: 1,
                    command: Command::CancelTurn {
                        session: mitzo_client_transport::ids::SessionId(7),
                        turn: mitzo_client_transport::ids::TurnId(1),
                    },
                },
                from: Cursor::Start,
                turn: None,
            }),
            steer: None,
            no_steer_turn: None,
            unsettled: false,
        }
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: MITZO_GATEWAY_TEST_DATABASE"]
    async fn messages_and_holds_round_trip_and_finished_ones_are_not_loaded() {
        let (s, _g) = store().await;
        let waiting = message(
            "m1",
            1,
            MessageState::Waiting {
                behind: Behind::PendingSteer,
            },
        );
        let sent = message(
            "m2",
            2,
            MessageState::Sent {
                outcome: Outcome::Turn,
            },
        );
        s.put_message(&waiting).await.unwrap();
        s.put_message(&sent).await.unwrap();
        s.put_message(&waiting)
            .await
            .expect("a rewrite replaces the row");
        let hold = Hold {
            session: 7,
            stop: "s1".into(),
            placed_at_ms: 1,
            commands: vec![],
            recorded: false,
            unconfirmed: true,
        };
        s.put_hold(&hold).await.unwrap();
        let (ms, hs) = s.load().await.unwrap();
        assert_eq!(ms, vec![waiting]);
        assert_eq!(hs.len(), 1);
        assert!(hs[0].recorded, "a hold read from the store is recorded");
        assert!(hs[0].unconfirmed);
        assert_eq!(s.message("m2").await.unwrap(), Some(sent));
        s.remove_hold(7).await.unwrap();
        assert!(s.load().await.unwrap().1.is_empty());
        let record = s
            .stop("s1")
            .await
            .unwrap()
            .expect("the stop's record stays");
        assert_eq!(record.session, 7);
        assert!(s.stop("never").await.unwrap().is_none());
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL: MITZO_GATEWAY_TEST_DATABASE"]
    async fn pruning_drops_only_what_is_finished_and_a_week_old() {
        let (s, _g) = store().await;
        let sent = MessageState::Sent {
            outcome: Outcome::Turn,
        };
        let waiting = MessageState::Waiting {
            behind: Behind::Queued,
        };
        let hold = |session, stop: &str| Hold {
            session,
            stop: stop.into(),
            placed_at_ms: 1,
            commands: vec![],
            recorded: false,
            unconfirmed: false,
        };
        let old = [
            message("old", 1, sent.clone()),
            message("waiting", 2, waiting),
        ];
        for m in &old {
            s.put_message(m).await.unwrap();
        }
        s.put_hold(&hold(7, "lifted")).await.unwrap();
        s.remove_hold(7).await.unwrap();
        s.put_hold(&hold(8, "in-force")).await.unwrap();
        // All of these last changed eight days ago, and what follows now.
        let c = s.client().await.unwrap();
        c.batch_execute(
            "UPDATE gateway.owner_messages SET updated_at = now() - interval '8 days'; \
             UPDATE gateway.stops SET updated_at = now() - interval '8 days';",
        )
        .await
        .unwrap();
        s.put_message(&message("new", 3, sent)).await.unwrap();
        s.put_hold(&hold(9, "new")).await.unwrap();
        s.remove_hold(9).await.unwrap();

        s.prune().await.unwrap();

        for (id, kept) in [("old", false), ("waiting", true), ("new", true)] {
            assert_eq!(s.message(id).await.unwrap().is_some(), kept, "{id}");
        }
        for (id, kept) in [("lifted", false), ("in-force", true), ("new", true)] {
            assert_eq!(s.stop(id).await.unwrap().is_some(), kept, "{id}");
        }
    }
}
