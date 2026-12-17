//! The client's own durable record: which attempt of which request was sent
//! with which command ID, and what became of it.
//!
//! It is what makes a step once-only across restarts of this client, of the
//! kernel and of the machine:
//!
//! - An attempt is recorded as `sending`, with its command ID and the
//!   revision it names, **before** the command is sent. A client that dies
//!   after sending resends exactly that command, and the kernel's duplicate
//!   rule (keyed by caller and command ID, durable across kernel restarts)
//!   returns the original receipt rather than a second turn.
//! - Once the kernel's receipt is in hand the attempt is `admitted`, with the
//!   receipt's step, which locates the turn in the session's events.
//! - `answered` and `failed` are final for that attempt. A later step for
//!   the same request either finds its reply already written, or makes the
//!   next attempt with a new command ID.
//!
//! The file is replaced atomically (scratch, sync, rename, sync the folder),
//! and an exclusive lock on a separate file means one step at a time.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use mitzo_client_events::Cursor;
use serde::{Deserialize, Serialize};

use crate::exchange::RequestKey;

/// How long a final entry is kept, in milliseconds.
pub const KEEP_FINAL_MS: u64 = 30 * 24 * 60 * 60 * 1000;

const VERSION: u32 = 1;

/// What became of an attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum State {
    /// Recorded, and perhaps sent; no receipt seen.
    Sending,
    /// The kernel's receipt was seen.
    Admitted {
        /// The receipt's step: the journal sequence number of the step that
        /// admitted it.
        step: u64,
    },
    /// Its reply was returned.
    Answered,
    /// It ended without a usable reply.
    Failed {
        /// Why, as a stable code.
        code: String,
    },
}

impl State {
    /// Whether nothing more will happen to this attempt.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Answered | Self::Failed { .. })
    }
}

/// One request's latest attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The attempt's number, from 1.
    pub attempt: u32,
    /// The command ID it was sent with.
    pub command: String,
    /// The session revision it names. A resend must name the same one, or
    /// the kernel sees a different command under the same ID.
    pub expect: u64,
    /// A cursor before any event the attempt's command could have written.
    pub from: Cursor,
    /// When it was first recorded, in milliseconds since the Unix epoch.
    pub since: u64,
    /// When its state last changed.
    pub at: u64,
    /// What became of it.
    pub state: State,
}

/// The last session revision seen, and the cursor it was seen at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seen {
    /// Read on after this.
    pub cursor: Cursor,
    /// The session's revision there, if an event of the session was seen.
    pub revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    version: u32,
    /// The session this journal is for. A journal is never reused for
    /// another session.
    session: String,
    seen: Seen,
    entries: BTreeMap<String, Entry>,
}

/// Why the journal cannot be used.
#[derive(Debug)]
pub enum JournalError {
    /// Another step holds the lock.
    Busy,
    /// The file is not a journal of this version.
    Unreadable(String),
    /// The file is for another session.
    OtherSession,
    /// Reading or writing failed.
    Io(io::Error),
}

impl From<io::Error> for JournalError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The journal, held under its lock while it is alive.
#[derive(Debug)]
pub struct Journal {
    dir: PathBuf,
    data: Data,
    _lock: File,
}

impl Journal {
    /// Opens the journal in `dir` for `session`, taking its lock. A missing
    /// journal starts empty.
    pub fn open(dir: &Path, session: &str) -> Result<Self, JournalError> {
        fs::create_dir_all(dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("journal.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(JournalError::Busy),
            Err(TryLockError::Error(e)) => return Err(JournalError::Io(e)),
        }
        let data = match fs::read(dir.join("journal.json")) {
            Ok(bytes) => {
                let data: Data = serde_json::from_slice(&bytes)
                    .map_err(|e| JournalError::Unreadable(e.to_string()))?;
                if data.version != VERSION {
                    return Err(JournalError::Unreadable(format!(
                        "version {} is not {VERSION}",
                        data.version
                    )));
                }
                if data.session != session {
                    return Err(JournalError::OtherSession);
                }
                data
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Data {
                version: VERSION,
                session: session.to_owned(),
                seen: Seen {
                    cursor: Cursor::Start,
                    revision: None,
                },
                entries: BTreeMap::new(),
            },
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            dir: dir.to_owned(),
            data,
            _lock: lock,
        })
    }

    /// The request's latest attempt.
    pub fn get(&self, key: &RequestKey) -> Option<&Entry> {
        self.data.entries.get(key.as_str())
    }

    /// Every request's latest attempt.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.data.entries.iter().map(|(k, e)| (k.as_str(), e))
    }

    /// The last revision seen.
    pub fn seen(&self) -> Seen {
        self.data.seen
    }

    /// Records the request's attempt, durably, before returning.
    pub fn put(&mut self, key: &RequestKey, entry: Entry) -> io::Result<()> {
        self.data.entries.insert(key.as_str().to_owned(), entry);
        self.save()
    }

    /// Records the last revision seen, durably.
    pub fn set_seen(&mut self, seen: Seen) -> io::Result<()> {
        if self.data.seen == seen {
            return Ok(());
        }
        self.data.seen = seen;
        self.save()
    }

    /// Forgets final entries older than [`KEEP_FINAL_MS`].
    pub fn prune(&mut self, now: u64) -> io::Result<()> {
        let before = self.data.entries.len();
        self.data
            .entries
            .retain(|_, e| !e.state.is_final() || now.saturating_sub(e.at) < KEEP_FINAL_MS);
        if self.data.entries.len() == before {
            return Ok(());
        }
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        let path = self.dir.join("journal.json");
        let scratch = self.dir.join("journal.json.partial");
        let bytes = serde_json::to_vec_pretty(&self.data).map_err(io::Error::other)?;
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&scratch)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
        }
        fs::rename(&scratch, &path)?;
        File::open(&self.dir)?.sync_all()
    }
}
