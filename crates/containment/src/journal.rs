//! Durable launch records.
//!
//! The kernel implements [`LaunchJournal`] on its own event log. [`FileJournal`]
//! is a reference implementation (an fsynced append-only file) used by the
//! tests and the self-test; [`MemJournal`] keeps records in memory and is not
//! durable.
//!
//! The contract: `record` returns `Ok` only once the record is durable. The
//! gated launch never takes the next step until the previous record is durable,
//! and every boundary is written down in the crate documentation.

use std::cell::RefCell;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::markers::{FileId, MarkerPair};
use crate::session::SessionId;

/// Identity of a process instance recorded at registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessIdentity {
    /// PID.
    pub pid: i32,
    /// PID version from its audit token.
    pub pidversion: u32,
    /// Kernel-unique ID.
    pub uniqueid: u64,
}

/// How a session ended, as recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndRecord {
    /// A clean scan showed no member.
    Quiesced,
    /// Quiescence was not shown; the session stays unavailable. The text is a
    /// diagnostic.
    Unavailable(String),
}

/// One journal record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalRecord {
    /// Written after the markers exist and before anything is spawned.
    Intent {
        /// Session.
        session: SessionId,
        /// Allow marker path and identity.
        allow: (PathBuf, FileId),
        /// Deny marker path and identity.
        deny: (PathBuf, FileId),
    },
    /// The gate was confirmed a member; written before it is released.
    Registered {
        /// Session.
        session: SessionId,
        /// The gate (later the session root).
        root: ProcessIdentity,
    },
    /// The session's first program started.
    Released {
        /// Session.
        session: SessionId,
    },
    /// Termination finished.
    Ended {
        /// Session.
        session: SessionId,
        /// How.
        outcome: EndRecord,
    },
    /// The markers were removed after a recorded quiescence.
    MarkersRemoved {
        /// Session.
        session: SessionId,
    },
}

impl JournalRecord {
    /// The session the record belongs to.
    pub fn session(&self) -> &SessionId {
        match self {
            Self::Intent { session, .. }
            | Self::Registered { session, .. }
            | Self::Released { session }
            | Self::Ended { session, .. }
            | Self::MarkersRemoved { session } => session,
        }
    }

    /// The intent record for a freshly created marker pair.
    pub fn intent(session: &SessionId, pair: &MarkerPair) -> Self {
        Self::Intent {
            session: session.clone(),
            allow: (pair.allow().to_path_buf(), pair.allow_id()),
            deny: (pair.deny().to_path_buf(), pair.deny_id()),
        }
    }
}

/// A journal failure. The caller must treat the step as not taken.
#[derive(Debug)]
pub enum JournalError {
    /// I/O failed.
    Io(io::Error),
    /// A complete record could not be parsed: the journal cannot be trusted.
    Corrupt {
        /// 1-based line number.
        line: usize,
        /// What was wrong.
        why: &'static str,
    },
    /// A write failed and rolling it back also failed: the record may or may
    /// not be present. Recovery reconciles it on the next start.
    Unknown {
        /// The write failure.
        write: io::Error,
        /// The rollback failure.
        rollback: io::Error,
    },
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "journal I/O failed: {e}"),
            Self::Unknown { write, rollback } => {
                write!(
                    f,
                    "journal write failed ({write}) and its rollback failed ({rollback}): outcome unknown"
                )
            }
            Self::Corrupt { line, why } => write!(f, "journal line {line} is corrupt: {why}"),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<io::Error> for JournalError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Durable storage for launch records.
pub trait LaunchJournal {
    /// Append a record. `Ok` means durable.
    fn record(&self, rec: &JournalRecord) -> Result<(), JournalError>;
    /// Every durable record, in order.
    fn load(&self) -> Result<Vec<JournalRecord>, JournalError>;
}

/// An fsynced append-only file of line records.
#[derive(Debug)]
pub struct FileJournal {
    path: PathBuf,
}

impl FileJournal {
    /// Open (creating if needed) a journal file. Its directory must sit outside
    /// every session's read and write roots.
    ///
    /// A torn final record (a crash during `record`, which therefore never
    /// returned `Ok`) is truncated away, so the next record starts on its own line.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, JournalError> {
        let path = path.into();
        if !path.exists() {
            File::create(&path)?.sync_all()?;
            if let Some(dir) = path.parent() {
                File::open(dir)?.sync_all()?;
            }
        }
        let bytes = fs::read(&path)?;
        let keep = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        if keep != bytes.len() {
            let f = OpenOptions::new().write(true).open(&path)?;
            f.set_len(keep as u64)?;
            f.sync_all()?;
        }
        Ok(Self { path })
    }

    /// The journal file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn hex(b: &[u8]) -> String {
    if b.is_empty() {
        return "-".into();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s == "-" {
        return Some(Vec::new());
    }
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn encode(rec: &JournalRecord) -> String {
    match rec {
        JournalRecord::Intent {
            session,
            allow,
            deny,
        } => format!(
            "v1 intent {session} {} {} {} {} {} {}",
            hex(allow.0.as_os_str().as_bytes()),
            allow.1.dev,
            allow.1.ino,
            hex(deny.0.as_os_str().as_bytes()),
            deny.1.dev,
            deny.1.ino
        ),
        JournalRecord::Registered { session, root } => {
            format!(
                "v1 registered {session} {} {} {}",
                root.pid, root.pidversion, root.uniqueid
            )
        }
        JournalRecord::Released { session } => format!("v1 released {session}"),
        JournalRecord::Ended {
            session,
            outcome: EndRecord::Quiesced,
        } => format!("v1 ended {session} quiesced -"),
        JournalRecord::Ended {
            session,
            outcome: EndRecord::Unavailable(why),
        } => {
            format!("v1 ended {session} unavailable {}", hex(why.as_bytes()))
        }
        JournalRecord::MarkersRemoved { session } => format!("v1 markers_removed {session}"),
    }
}

fn decode(line: &str) -> Result<JournalRecord, &'static str> {
    let f: Vec<&str> = line.split(' ').collect();
    if f.first() != Some(&"v1") || f.len() < 3 {
        return Err("unknown version or short record");
    }
    let session = SessionId::new(f[2]).map_err(|_| "bad session id")?;
    let num = |i: usize| -> Result<u64, &'static str> {
        f.get(i)
            .ok_or("missing field")?
            .parse()
            .map_err(|_| "bad number")
    };
    let path = |i: usize| -> Result<PathBuf, &'static str> {
        let b = unhex(f.get(i).ok_or("missing field")?).ok_or("bad hex")?;
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&b)))
    };
    let expect = |n: usize| {
        if f.len() == n {
            Ok(())
        } else {
            Err("wrong field count")
        }
    };
    match f[1] {
        "intent" => {
            expect(9)?;
            Ok(JournalRecord::Intent {
                session,
                allow: (
                    path(3)?,
                    FileId {
                        dev: num(4)?,
                        ino: num(5)?,
                    },
                ),
                deny: (
                    path(6)?,
                    FileId {
                        dev: num(7)?,
                        ino: num(8)?,
                    },
                ),
            })
        }
        "registered" => {
            expect(6)?;
            let pid = i32::try_from(num(3)?).map_err(|_| "bad pid")?;
            let pidversion = u32::try_from(num(4)?).map_err(|_| "bad pidversion")?;
            Ok(JournalRecord::Registered {
                session,
                root: ProcessIdentity {
                    pid,
                    pidversion,
                    uniqueid: num(5)?,
                },
            })
        }
        "released" => expect(3).map(|()| JournalRecord::Released { session }),
        "ended" => {
            expect(5)?;
            let outcome = match f[3] {
                "quiesced" => EndRecord::Quiesced,
                "unavailable" => {
                    let b = unhex(f[4]).ok_or("bad hex")?;
                    EndRecord::Unavailable(String::from_utf8(b).map_err(|_| "bad text")?)
                }
                _ => return Err("bad outcome"),
            };
            Ok(JournalRecord::Ended { session, outcome })
        }
        "markers_removed" => expect(3).map(|()| JournalRecord::MarkersRemoved { session }),
        _ => Err("unknown record kind"),
    }
}

/// Append through `write`, and on any failure truncate the file back to its
/// length before the append, so a failed record leaves neither a torn line
/// (onto which the next record would be appended) nor a complete but
/// unconfirmed line. If the rollback itself fails, the outcome is unknown and
/// is reported as such.
fn append_or_roll_back(
    f: &mut File,
    line: &[u8],
    write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
) -> Result<(), JournalError> {
    let before = f.metadata()?.len();
    match write(f, line) {
        Ok(()) => Ok(()),
        Err(e) => match f.set_len(before).and_then(|()| f.sync_all()) {
            Ok(()) => Err(JournalError::Io(e)),
            Err(rollback) => Err(JournalError::Unknown { write: e, rollback }),
        },
    }
}

impl LaunchJournal for FileJournal {
    fn record(&self, rec: &JournalRecord) -> Result<(), JournalError> {
        let mut f = OpenOptions::new().append(true).open(&self.path)?;
        let line = format!("{}\n", encode(rec));
        append_or_roll_back(&mut f, line.as_bytes(), |f, b| {
            f.write_all(b)?;
            f.sync_all()
        })
    }

    fn load(&self) -> Result<Vec<JournalRecord>, JournalError> {
        let text = fs::read_to_string(&self.path)?;
        let mut out = Vec::new();
        let complete = match text.rfind('\n') {
            Some(i) => &text[..i],
            // No complete record yet. A torn first record was never durable.
            None => return Ok(out),
        };
        // A trailing fragment without a newline is a torn write whose `record`
        // never returned Ok, so no step depended on it: ignore it.
        for (i, line) in complete.split('\n').enumerate() {
            out.push(decode(line).map_err(|why| JournalError::Corrupt { line: i + 1, why })?);
        }
        Ok(out)
    }
}

/// In-memory journal (not durable): for tests and callers that keep their own.
#[derive(Debug, Default)]
pub struct MemJournal {
    records: RefCell<Vec<JournalRecord>>,
    fail_next: RefCell<u32>,
}

impl MemJournal {
    /// A new, empty journal.
    pub fn new() -> Self {
        Self::default()
    }

    /// Make the next `n` writes fail.
    pub fn fail_next(&self, n: u32) {
        *self.fail_next.borrow_mut() = n;
    }
}

impl LaunchJournal for MemJournal {
    fn record(&self, rec: &JournalRecord) -> Result<(), JournalError> {
        let mut f = self.fail_next.borrow_mut();
        if *f > 0 {
            *f -= 1;
            return Err(JournalError::Io(io::Error::other(
                "injected journal failure",
            )));
        }
        self.records.borrow_mut().push(rec.clone());
        Ok(())
    }

    fn load(&self) -> Result<Vec<JournalRecord>, JournalError> {
        Ok(self.records.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn sid(s: &str) -> SessionId {
        SessionId::new(s).unwrap()
    }

    fn all() -> Vec<JournalRecord> {
        vec![
            JournalRecord::Intent {
                session: sid("a"),
                allow: ("/m/a/x y".into(), FileId { dev: 1, ino: 2 }),
                deny: ("/m/a/z".into(), FileId { dev: 1, ino: 3 }),
            },
            JournalRecord::Registered {
                session: sid("a"),
                root: ProcessIdentity {
                    pid: 42,
                    pidversion: 7,
                    uniqueid: 99,
                },
            },
            JournalRecord::Released { session: sid("a") },
            JournalRecord::Ended {
                session: sid("a"),
                outcome: EndRecord::Unavailable("deadline: freeze".into()),
            },
            JournalRecord::Ended {
                session: sid("a"),
                outcome: EndRecord::Quiesced,
            },
            JournalRecord::MarkersRemoved { session: sid("a") },
        ]
    }

    #[test]
    fn file_journal_round_trips() {
        let t = TempDir::new("journal");
        let j = FileJournal::open(t.path().join("j")).unwrap();
        for r in all() {
            j.record(&r).unwrap();
        }
        assert_eq!(j.load().unwrap(), all());
    }

    #[test]
    fn a_failed_append_is_rolled_back_in_process() {
        let t = TempDir::new("journal");
        let p = t.path().join("j");
        let j = FileJournal::open(&p).unwrap();
        j.record(&JournalRecord::Released { session: sid("a") })
            .unwrap();
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        // A torn write: half the line, then an error (as on ENOSPC).
        let r = append_or_roll_back(&mut f, b"v1 released b\n", |f, b| {
            f.write_all(&b[..5])?;
            Err(io::Error::other("disk full"))
        });
        assert!(matches!(r, Err(JournalError::Io(_))));
        // A complete line whose sync failed.
        let r = append_or_roll_back(&mut f, b"v1 released c\n", |f, b| {
            f.write_all(b)?;
            Err(io::Error::other("sync failed"))
        });
        assert!(matches!(r, Err(JournalError::Io(_))));
        // Neither left anything behind, and the next record is intact.
        j.record(&JournalRecord::Released { session: sid("d") })
            .unwrap();
        assert_eq!(
            j.load().unwrap(),
            vec![
                JournalRecord::Released { session: sid("a") },
                JournalRecord::Released { session: sid("d") }
            ]
        );
    }

    #[test]
    fn torn_tail_is_ignored_and_corruption_is_refused() {
        let t = TempDir::new("journal");
        let p = t.path().join("j");
        let j = FileJournal::open(&p).unwrap();
        j.record(&JournalRecord::Released { session: sid("a") })
            .unwrap();
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"v1 registered a 4").unwrap();
        assert_eq!(
            j.load().unwrap(),
            vec![JournalRecord::Released { session: sid("a") }]
        );
        // Reopening (a new kernel) truncates the torn record; later records parse.
        let j = FileJournal::open(&p).unwrap();
        j.record(&JournalRecord::MarkersRemoved { session: sid("a") })
            .unwrap();
        assert_eq!(j.load().unwrap().len(), 2);
        let mut f = OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"v1 registered a x 1 1\n").unwrap();
        assert!(matches!(
            j.load(),
            Err(JournalError::Corrupt { line: 3, .. })
        ));
    }
}
