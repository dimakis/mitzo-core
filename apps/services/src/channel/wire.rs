//! What goes over the local channel between the gateway and services
//! (application spec, section 3.4): one JSON object to a line, each way.
//!
//! This file is the one source of these types. The gateway builds it too, by
//! its path (`apps/gateway/src/services.rs`), so the two processes cannot
//! disagree about a name. It holds no rule: what each side does with a
//! message is in that side's own module.
//!
//! The gateway connects and speaks first:
//!
//! 1. [`ToServices::Hello`], answered [`ToGateway::Welcome`] with the cursor
//!    services last applied, or [`ToGateway::Refused`] and the end of the
//!    connection.
//! 2. The **exchange**, in any order: every hold
//!    ([`ToServices::Holds`]), every change that has no answer yet
//!    ([`ToServices::Change`]), and the sessions' states up to where the
//!    kernel's log was when the channel came up ([`ToServices::Events`] from
//!    that cursor, or [`ToServices::States`]).
//! 3. [`ToServices::Exchanged`], once all of that has been answered.
//! 4. The same messages again whenever something changes.
//!
//! The sessions' working copies ([`ToServices::Copies`]) are no part of the
//! exchange: they come whenever the gateway has them, and nothing that is
//! delivered waits for them.
//!
//! **No content crosses it.** An event is sent with its content removed, and
//! a session's state is the few facts a delivery has to name
//! ([`SessionNow`]).

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use mitzo_client_events::{Cursor, LoggedEvent};
use mitzo_client_transport::ids::{GeneralId, SessionId};
use mitzo_client_transport::state::{SessionStateName, SessionView, TurnView};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The version of this wire. Services refuse another.
pub const VERSION: u32 = 2;

/// The one caller the channel has.
pub const CALLER: &str = "gateway";

/// The longest line, in bytes. The longest there is lists every session.
pub const LINE_MAX: usize = 16 << 20;

/// The longest first line. Nothing longer is read from a caller that has not
/// shown who it is.
pub const HELLO_MAX: usize = 8 << 10;

/// What the gateway says.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToServices {
    /// Who is calling. Always first.
    Hello {
        /// [`VERSION`].
        version: u32,
        /// [`CALLER`].
        caller: String,
        /// Its credential.
        credential: String,
    },
    /// Every session that the owner holds now. It replaces what was held.
    Holds {
        /// The number of this set. A later set has a higher one.
        n: u64,
        /// The sessions.
        sessions: BTreeSet<SessionId>,
    },
    /// The working copy of every session that was opened with one of a
    /// repository on GitHub, whatever became of the session. It replaces what
    /// services knew, so it is never a part of them.
    Copies {
        /// The number of this set. A later set has a higher one.
        n: u64,
        /// The copies.
        copies: BTreeSet<CopyOf>,
    },
    /// A change of the owner's. It is sent again until it is answered.
    Change {
        /// The ID of the device's request that made it.
        id: GeneralId,
        /// The change.
        change: Change,
    },
    /// Every session's state. It replaces what services knew.
    States {
        /// Where the kernel's log was.
        cursor: Cursor,
        /// Every session there is.
        sessions: Vec<SessionNow>,
    },
    /// What came next in the kernel's log, without content: every event of a
    /// session's lifecycle, turns and operations.
    Events {
        /// The cursor this follows: the last one services were sent.
        after: Cursor,
        /// The events, in log order.
        events: Vec<LoggedEvent>,
        /// The cursor to go on from.
        next: Cursor,
    },
    /// The exchange is complete.
    Exchanged {},
}

impl ToServices {
    /// Its name on the wire.
    pub fn kind(&self) -> &'static str {
        match self {
            ToServices::Hello { .. } => "hello",
            ToServices::Holds { .. } => "holds",
            ToServices::Copies { .. } => "copies",
            ToServices::Change { .. } => "change",
            ToServices::States { .. } => "states",
            ToServices::Events { .. } => "events",
            ToServices::Exchanged {} => "exchanged",
        }
    }
}

impl std::fmt::Debug for ToServices {
    /// Its kind alone: a hello has the credential in it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ToServices").field(&self.kind()).finish()
    }
}

/// What services say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToGateway {
    /// The caller is the gateway.
    Welcome {
        /// Where services are in the kernel's log. Without one, or with one
        /// the kernel can no longer read from, they need every session's
        /// state.
        cursor: Option<Cursor>,
    },
    /// The caller is refused, and the connection ends.
    Refused {
        /// Why.
        code: RefusalCode,
    },
    /// The holds of this number are in force. No row is handed over for a
    /// held session from here on.
    HoldsApplied {
        /// The set's number.
        n: u64,
    },
    /// The working copies of this number are known.
    CopiesApplied {
        /// The set's number.
        n: u64,
    },
    /// The change was applied, now or before, or refused.
    Answered {
        /// The change's ID.
        id: GeneralId,
        /// What came of it.
        answer: Answer,
    },
    /// The states or the events up to this cursor are stored.
    Applied {
        /// The cursor.
        cursor: Cursor,
    },
}

/// Why a caller is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalCode {
    /// It is not the gateway, or has not shown that it is.
    Forbidden,
    /// It speaks another [`VERSION`].
    Version,
    /// The gateway is connected already.
    Busy,
}

/// A change of the owner's to something services own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    /// Cancel a row of the session inbox.
    CancelRow {
        /// The row's ID.
        row: String,
    },
}

/// What came of a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// The row was not delivered, and never will be.
    Prevented,
    /// The row had been delivered.
    Delivered,
    /// The row may have been delivered.
    Unknown,
    /// There is no such row.
    UnknownRow,
    /// The ID was given to another change before. This one was not applied.
    IdReused,
}

/// A session as services know it: what a delivery to it must name, and
/// whether it can take one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNow {
    /// The session.
    pub session: SessionId,
    /// Its state.
    pub state: SessionStateName,
    /// The revision that a turn for it names.
    pub revision: u64,
    /// Its newest instance, which a steer names.
    pub instance: u32,
    /// Its current turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnView>,
    /// Whether a steer of that turn is pending.
    pub steer_pending: bool,
}

impl From<SessionView> for SessionNow {
    fn from(v: SessionView) -> Self {
        SessionNow {
            session: v.session,
            state: v.state,
            revision: v.session_revision,
            instance: v.instance,
            turn: v.turn,
            steer_pending: v.steer_pending,
        }
    }
}

/// A session's working copy. Where it is stays out of this: nothing outside a
/// sandbox reads one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyOf {
    /// The session.
    pub session: SessionId,
    /// What it is a copy of, by the owner's configuration and never by what
    /// the copy itself says.
    pub repository: Repository,
}

/// A repository on GitHub, as `owner/name`. GitHub ignores the case of both,
/// so they are kept in lower case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    /// The account it belongs to.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Its name there.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

impl FromStr for Repository {
    type Err = String;

    /// Only the characters GitHub gives a name, so one is safe in a path and
    /// in a query.
    fn from_str(s: &str) -> Result<Self, String> {
        let plain = |part: &str, more: &[u8]| {
            (1..=100).contains(&part.len())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
        };
        match s.split_once('/') {
            Some((owner, name))
                if plain(owner, b"-_") && plain(name, b"-_.") && !matches!(name, "." | "..") =>
            {
                Ok(Repository {
                    owner: owner.to_ascii_lowercase(),
                    name: name.to_ascii_lowercase(),
                })
            }
            _ => Err(format!("{s:?} is not a repository, as owner/name")),
        }
    }
}

impl TryFrom<String> for Repository {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Repository> for String {
    fn from(r: Repository) -> String {
        r.to_string()
    }
}

/// Reads one line of at most `max` bytes, or `None` if the other side has
/// closed. Not to be cancelled: what was read of a line would be lost.
pub async fn read<T: DeserializeOwned>(
    from: &mut (impl AsyncBufRead + Unpin),
    max: usize,
) -> Result<Option<T>, String> {
    let mut line = Vec::new();
    let limit = u64::try_from(max).unwrap_or(u64::MAX);
    from.take(limit)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|e| format!("read: {e}"))?;
    match line.last() {
        None => Ok(None),
        // The parser's own words can quote the line, and the line may hold a
        // credential.
        Some(b'\n') => serde_json::from_slice(&line)
            .map(Some)
            .map_err(|e| format!("a line is not a message (at column {})", e.column())),
        Some(_) if line.len() >= max => Err(format!("a line is longer than {max} bytes")),
        Some(_) => Err("the connection ended inside a line".into()),
    }
}

/// Writes one line.
pub async fn write(
    to: &mut (impl AsyncWrite + Unpin),
    message: &impl Serialize,
) -> Result<(), String> {
    let mut line = serde_json::to_vec(message).map_err(|e| format!("encode a message: {e}"))?;
    line.push(b'\n');
    if line.len() > LINE_MAX {
        return Err(format!("a message is longer than {LINE_MAX} bytes"));
    }
    to.write_all(&line).await.map_err(|e| format!("write: {e}"))
}
