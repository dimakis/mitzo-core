//! Generations: a writable current log and a read-only previous one.
//!
//! A store is a [`Storage`] directory of generation files named
//! `gen-NNNNNNNNNNNNNNNNNNNN.log` (the generation number, 20 digits). The
//! highest is the **current** generation and the only one ever written. The
//! one below it is the **previous** generation, opened read-only. Older ones
//! stay on disk untouched: nothing is deleted, because retention is deferred.
//!
//! Sequence numbers continue across generations: a new generation's first
//! sequence number is the previous one's next.
//!
//! # Rotation
//!
//! [`Store::rotate`] starts a new generation without closing anything:
//!
//! 1. Flush the current generation. A failure latches, as for any flush.
//! 2. Ask the kernel's [`RotationPolicy`]. It sees the store's numbers and
//!    either refuses (nothing changes) or returns the records to **carry**
//!    into the new generation: a snapshot of whatever is still open, in the
//!    kernel's own record kinds. This is where a kernel decides whether
//!    rotation needs every session closed or every operation terminal; the
//!    journal requires only that the current generation is flushed.
//! 3. Check everything that can be refused (the capacity, each carried
//!    record's size, their total) and draw a fresh salt. A refusal here
//!    creates no file and changes nothing.
//! 4. Create `gen-N.tmp`, preallocate it, write the header (which records
//!    how many carried records follow: [`FileHeader::committed`]) and the
//!    carried records, and flush.
//! 5. Rename it to `gen-N.log` and sync the directory. The rename is the
//!    commit point.
//!
//! Any failure once the file exists (steps 4 and 5) trips the latch, because
//! the store's state is then uncertain. Recovery settles it from what is on
//! disk: a `.tmp` is never a generation and is removed; a committed
//! `gen-N.log` is current.
//!
//! # Recovery checks across generations
//!
//! [`Store::open`] checks read-only before it writes anything: the current
//! generation's header, then the previous generation. Only then is the
//! current generation opened for appending (which may scrub a torn tail).
//!
//! Every record of the previous generation was flushed before the current
//! one existed, so recovery marks them all [`AckState::Acknowledged`], in
//! [`Store::open`] and [`Store::read_previous`] alike. The previous
//! generation's recovered next sequence number must equal the current one's
//! first; otherwise an acknowledged record is missing (this also catches
//! corruption of the previous generation's last record). A missing previous
//! generation is refused too.
//!
//! The current generation's carried records were flushed before its commit
//! rename, and its header says how many there are. Recovery marks them
//! acknowledged even with nothing appended after them, and refuses a
//! generation in which any of them is missing or damaged
//! ([`RecoveryError::CommittedMissing`]), rather than read that as a torn
//! tail.
//!
//! [`FileHeader::committed`]: crate::FileHeader::committed
//! [`RecoveryError::CommittedMissing`]: crate::RecoveryError::CommittedMissing

use std::io;

use crate::format::{
    Envelope, FILE_HEADER_LEN, MAX_PAYLOAD, RECORD_HEADER_LEN, random_salt, record_size,
};
use crate::journal::{
    AppendError, Capacity, CreateOptions, FlushError, Funding, Journal, OpenError,
};
use crate::latch::{FailStop, LatchCause, Stage};
use crate::recovery::{AckState, Recovery, RecoveryError, recover};
use crate::storage::Storage;

const PREFIX: &str = "gen-";
const LOG: &str = ".log";
const TMP: &str = ".tmp";

/// The file name of committed generation `g`.
pub fn generation_name(g: u64) -> String {
    format!("{PREFIX}{g:020}{LOG}")
}

fn tmp_name(g: u64) -> String {
    format!("{PREFIX}{g:020}{TMP}")
}

/// A name this store recognises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    Committed(u64),
    Uncommitted(u64),
}

fn parse_name(name: &str) -> Option<Name> {
    let rest = name.strip_prefix(PREFIX)?;
    let (digits, kind) = if let Some(d) = rest.strip_suffix(LOG) {
        (d, true)
    } else {
        (rest.strip_suffix(TMP)?, false)
    };
    if digits.len() != 20 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let g = digits.parse().ok()?;
    Some(if kind {
        Name::Committed(g)
    } else {
        Name::Uncommitted(g)
    })
}

/// What a rotation policy sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationView {
    /// The current generation, about to become the previous one.
    pub generation: u64,
    /// The first sequence number the new generation will use.
    pub next_seq: u64,
    /// The current generation's capacity numbers.
    pub capacity: Capacity,
}

/// The kernel's decision on a rotation.
pub trait RotationPolicy {
    /// Refuse with a reason, or return the records to carry into the new
    /// generation, in order.
    fn carry(&mut self, view: &RotationView) -> Result<Vec<Envelope>, String>;
}

impl<F> RotationPolicy for F
where
    F: FnMut(&RotationView) -> Result<Vec<Envelope>, String>,
{
    fn carry(&mut self, view: &RotationView) -> Result<Vec<Envelope>, String> {
        self(view)
    }
}

/// A completed rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotated {
    /// The new current generation.
    pub generation: u64,
    /// Its first sequence number.
    pub first_seq: u64,
    /// The carried records occupy `first_seq..first_seq + carried`.
    pub carried: u64,
}

/// A cleanup that failed during open. It does not stop the open; it is
/// reported so that it is not lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFailure {
    /// The name that could not be removed.
    pub name: String,
    /// The error's kind.
    pub kind: io::ErrorKind,
    /// The error's text.
    pub detail: String,
}

/// What [`Store::open`] found.
#[derive(Debug)]
pub struct StoreRecovery {
    /// The current generation, recovered and open for appending.
    pub current: Recovery,
    /// The previous generation, read-only, every record acknowledged.
    pub previous: Option<Recovery>,
    /// Older committed generations, present and not opened.
    pub older: Vec<u64>,
    /// Uncommitted generations found and removed.
    pub removed_uncommitted: Vec<u64>,
    /// Cleanups that failed.
    pub cleanup_failures: Vec<CleanupFailure>,
}

/// Why a store operation failed.
#[derive(Debug)]
pub enum StoreError {
    /// The fail-stop latch is tripped; nothing was done.
    Latched(LatchCause),
    /// `open` found no committed generation.
    Empty,
    /// `create` found generations already present.
    NotEmpty,
    /// A generation below the current one is missing.
    MissingGeneration(u64),
    /// A generation file's header names another generation.
    WrongGeneration {
        /// The file's generation by name.
        expected: u64,
        /// The generation in its header.
        found: u64,
    },
    /// The previous generation does not end where the current one starts.
    SequenceGap {
        /// The previous generation's recovered next sequence number.
        previous_next: u64,
        /// The current generation's first sequence number.
        current_first: u64,
    },
    /// Recovery of a generation refused.
    Recovery {
        /// Which generation.
        generation: u64,
        /// Why.
        source: RecoveryError,
    },
    /// Opening or creating a generation's log failed.
    Open {
        /// Which generation.
        generation: u64,
        /// Why.
        source: OpenError,
    },
    /// The rotation policy refused; nothing changed.
    Refused(String),
    /// The carried records do not fit the new generation; nothing changed.
    CarryTooLarge {
        /// Bytes the header and carried records need.
        needed: u64,
        /// The capacity asked for.
        capacity: u64,
    },
    /// A carried record's payload exceeds the format's maximum; nothing
    /// changed.
    CarryRecordTooLarge {
        /// The payload's length.
        len: u64,
    },
    /// The capacity asked for cannot hold a header and one record; nothing
    /// changed.
    CapacityTooSmall {
        /// The capacity asked for.
        capacity: u64,
        /// The smallest accepted.
        minimum: u64,
    },
    /// Flushing the current generation before rotating failed.
    Flush(FlushError),
    /// Appending a carried record failed.
    Append(AppendError),
    /// A storage operation failed. For `Write` and `Flush` stages (the
    /// rename and the directory sync) the latch is tripped.
    Storage {
        /// The step.
        stage: Stage,
        /// The name involved.
        name: String,
        /// The error.
        source: io::Error,
    },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Latched(c) => write!(
                f,
                "journal store refused: latched after {:?} failed: {}",
                c.stage, c.detail
            ),
            Self::Empty => write!(f, "journal store has no committed generation"),
            Self::NotEmpty => write!(f, "journal store already has generations"),
            Self::MissingGeneration(g) => write!(f, "journal generation {g} is missing"),
            Self::WrongGeneration { expected, found } => write!(
                f,
                "journal file for generation {expected} holds generation {found}"
            ),
            Self::SequenceGap {
                previous_next,
                current_first,
            } => write!(
                f,
                "journal previous generation ends at {previous_next}, current starts at {current_first}"
            ),
            Self::Recovery { generation, source } => {
                write!(f, "journal generation {generation}: {source}")
            }
            Self::Open { generation, source } => {
                write!(f, "journal generation {generation}: {source}")
            }
            Self::Refused(why) => write!(f, "journal rotation refused by policy: {why}"),
            Self::CarryTooLarge { needed, capacity } => write!(
                f,
                "journal rotation: carried records need {needed} bytes, capacity {capacity}"
            ),
            Self::CarryRecordTooLarge { len } => write!(
                f,
                "journal rotation: a carried record of {len} bytes exceeds the maximum payload"
            ),
            Self::CapacityTooSmall { capacity, minimum } => write!(
                f,
                "journal generation capacity {capacity} is below the minimum {minimum}"
            ),
            Self::Flush(e) => write!(f, "journal rotation: {e}"),
            Self::Append(e) => write!(f, "journal rotation: {e}"),
            Self::Storage {
                stage,
                name,
                source,
            } => write!(f, "journal storage {stage:?} of {name} failed: {source}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// A store of generations.
#[derive(Debug)]
pub struct Store<S: Storage> {
    storage: S,
    latch: FailStop,
    current: Journal<S::Device>,
    previous: Option<u64>,
}

impl<S: Storage> Store<S> {
    /// Create generation 1 in an empty store, with `capacity` bytes
    /// preallocated.
    pub fn create(mut storage: S, latch: FailStop, capacity: u64) -> Result<Self, StoreError> {
        latched(&latch)?;
        let names = list(&mut storage)?;
        if names.iter().any(|n| matches!(n, Name::Committed(_))) {
            return Err(StoreError::NotEmpty);
        }
        let current = commit_generation(&mut storage, &latch, 1, 0, capacity, &[])?;
        Ok(Self {
            storage,
            latch,
            current,
            previous: None,
        })
    }

    /// Recover the store: remove uncommitted generations, open the current
    /// generation for appending and the previous one read-only, and check
    /// that they join.
    pub fn open(mut storage: S, latch: FailStop) -> Result<(Self, StoreRecovery), StoreError> {
        latched(&latch)?;
        let names = list(&mut storage)?;
        let mut cleanup_failures = Vec::new();
        let mut removed_uncommitted = Vec::new();
        for n in &names {
            if let Name::Uncommitted(g) = *n {
                match storage.remove(&tmp_name(g)) {
                    Ok(()) => removed_uncommitted.push(g),
                    Err(e) => cleanup_failures.push(cleanup(&tmp_name(g), &e)),
                }
            }
        }
        // Always sync the directory, before anything here is relied on: a
        // crash may have left a committed rename that was never synced, and
        // a later power cut must not make the generation this open uses,
        // or its acknowledged records, disappear. A failure is uncertain, so
        // it latches.
        if let Err(source) = storage.sync() {
            latch.trip(Stage::Flush, &source);
            return Err(StoreError::Storage {
                stage: Stage::Flush,
                name: ".".into(),
                source,
            });
        }
        let mut committed: Vec<u64> = names
            .iter()
            .filter_map(|n| match n {
                Name::Committed(g) => Some(*g),
                Name::Uncommitted(_) => None,
            })
            .collect();
        committed.sort_unstable();
        let Some(&g) = committed.last() else {
            return Err(StoreError::Empty);
        };
        let previous_g = g.checked_sub(1).filter(|&p| p >= 1);
        if let Some(p) = previous_g
            && !committed.contains(&p)
        {
            return Err(StoreError::MissingGeneration(p));
        }
        // Check everything read-only first: nothing is written to a
        // generation this open then refuses.
        let current_first = {
            let mut dev = open_read_only(&mut storage, g)?;
            let rec = recover(&mut dev).map_err(|source| StoreError::Recovery {
                generation: g,
                source,
            })?;
            check_generation(g, rec.generation)?;
            rec.first_seq
        };
        let previous = match previous_g {
            None => None,
            Some(p) => Some(recover_previous(&mut storage, p, current_first)?),
        };
        let dev = storage
            .open(&generation_name(g))
            .map_err(|source| StoreError::Storage {
                stage: Stage::Read,
                name: generation_name(g),
                source,
            })?;
        let (current, rec) = Journal::open(dev, latch.clone()).map_err(|source| match source {
            OpenError::Recovery(source) => StoreError::Recovery {
                generation: g,
                source,
            },
            source => StoreError::Open {
                generation: g,
                source,
            },
        })?;
        // Re-checked: the read-only pass above saw the same bytes.
        check_generation(g, rec.generation)?;
        let older = committed
            .iter()
            .copied()
            .filter(|&x| Some(x) != previous_g && x != g)
            .collect();
        let store = Self {
            storage,
            latch,
            current,
            previous: previous_g,
        };
        Ok((
            store,
            StoreRecovery {
                current: rec,
                previous,
                older,
                removed_uncommitted,
                cleanup_failures,
            },
        ))
    }

    /// Start a new generation of `capacity` bytes, carrying the records the
    /// policy returns. See the module documentation for the steps.
    pub fn rotate(
        &mut self,
        policy: &mut impl RotationPolicy,
        capacity: u64,
    ) -> Result<Rotated, StoreError> {
        latched(&self.latch)?;
        self.current.flush().map_err(StoreError::Flush)?;
        let view = RotationView {
            generation: self.current.generation(),
            next_seq: self.current.next_seq(),
            capacity: self.current.capacity(),
        };
        let carry = policy.carry(&view).map_err(StoreError::Refused)?;
        let g = view.generation + 1;
        let journal = commit_generation(
            &mut self.storage,
            &self.latch,
            g,
            view.next_seq,
            capacity,
            &carry,
        )?;
        self.previous = Some(view.generation);
        self.current = journal;
        Ok(Rotated {
            generation: g,
            first_seq: view.next_seq,
            carried: carry.len() as u64,
        })
    }

    /// The current generation's journal, for appending and flushing.
    pub fn journal(&mut self) -> &mut Journal<S::Device> {
        &mut self.current
    }

    /// The current generation.
    pub fn generation(&self) -> u64 {
        self.current.generation()
    }

    /// The previous generation, if any.
    pub fn previous_generation(&self) -> Option<u64> {
        self.previous
    }

    /// Open the previous generation read-only and recover it, for playback,
    /// with the same checks and acknowledgement marking as [`Store::open`].
    pub fn read_previous(&mut self) -> Result<Option<Recovery>, StoreError> {
        let Some(p) = self.previous else {
            return Ok(None);
        };
        let next_first = self.current.first_seq();
        recover_previous(&mut self.storage, p, next_first).map(Some)
    }
}

fn open_read_only<S: Storage>(storage: &mut S, g: u64) -> Result<S::Device, StoreError> {
    storage
        .open_read_only(&generation_name(g))
        .map_err(|source| StoreError::Storage {
            stage: Stage::Read,
            name: generation_name(g),
            source,
        })
}

/// Recover generation `p` read-only as a previous generation: its header
/// must name `p`, it must end exactly where the next generation starts
/// (`next_first`), and every record is acknowledged, because rotation flushed
/// them all before the next generation existed. Shared by [`Store::open`] and
/// [`Store::read_previous`].
fn recover_previous<S: Storage>(
    storage: &mut S,
    p: u64,
    next_first: u64,
) -> Result<Recovery, StoreError> {
    let mut dev = open_read_only(storage, p)?;
    let mut rec = recover(&mut dev).map_err(|source| StoreError::Recovery {
        generation: p,
        source,
    })?;
    check_generation(p, rec.generation)?;
    if rec.next_seq != next_first {
        return Err(StoreError::SequenceGap {
            previous_next: rec.next_seq,
            current_first: next_first,
        });
    }
    for r in &mut rec.records {
        r.ack = AckState::Acknowledged;
    }
    rec.acknowledged_through = rec.next_seq;
    Ok(rec)
}

fn latched(latch: &FailStop) -> Result<(), StoreError> {
    match latch.cause() {
        Some(c) => Err(StoreError::Latched(c.clone())),
        None => Ok(()),
    }
}

fn list(storage: &mut impl Storage) -> Result<Vec<Name>, StoreError> {
    let names = storage.list().map_err(|source| StoreError::Storage {
        stage: Stage::Read,
        name: ".".into(),
        source,
    })?;
    Ok(names.iter().filter_map(|n| parse_name(n)).collect())
}

fn cleanup(name: &str, e: &io::Error) -> CleanupFailure {
    CleanupFailure {
        name: name.to_owned(),
        kind: e.kind(),
        detail: e.to_string(),
    }
}

fn check_generation(expected: u64, found: u64) -> Result<(), StoreError> {
    if expected == found {
        Ok(())
    } else {
        Err(StoreError::WrongGeneration { expected, found })
    }
}

/// Write generation `g` under its temporary name, then commit it by rename
/// and directory sync.
fn commit_generation<S: Storage>(
    storage: &mut S,
    latch: &FailStop,
    g: u64,
    first_seq: u64,
    capacity: u64,
    carry: &[Envelope],
) -> Result<Journal<S::Device>, StoreError> {
    let tmp = tmp_name(g);
    let fin = generation_name(g);
    // Everything that can be refused is refused here, before any file
    // exists: nothing changes and the latch is not tripped.
    let minimum = FILE_HEADER_LEN + RECORD_HEADER_LEN;
    if capacity < minimum {
        return Err(StoreError::CapacityTooSmall { capacity, minimum });
    }
    if let Some(e) = carry
        .iter()
        .find(|e| e.payload.len() as u64 > u64::from(MAX_PAYLOAD))
    {
        return Err(StoreError::CarryRecordTooLarge {
            len: e.payload.len() as u64,
        });
    }
    let needed = carry
        .iter()
        .map(|e| record_size(e.payload.len() as u64))
        .fold(FILE_HEADER_LEN, u64::saturating_add);
    if needed > capacity {
        return Err(StoreError::CarryTooLarge { needed, capacity });
    }
    // Each generation gets its own salt.
    let salt = random_salt().map_err(|source| StoreError::Storage {
        stage: Stage::Create,
        name: tmp.clone(),
        source,
    })?;
    // A leftover from an earlier failed attempt in this process is not a
    // generation; replace it.
    let dev = match storage.create(&tmp) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            storage.remove(&tmp).map_err(|source| StoreError::Storage {
                stage: Stage::Create,
                name: tmp.clone(),
                source,
            })?;
            storage.create(&tmp).map_err(|source| StoreError::Storage {
                stage: Stage::Create,
                name: tmp.clone(),
                source,
            })?
        }
        Err(source) => {
            return Err(StoreError::Storage {
                stage: Stage::Create,
                name: tmp,
                source,
            });
        }
    };
    // From here a file exists and may hold partial bytes: any failure leaves
    // the store's state uncertain, so it trips the latch (if the journal has
    // not already). Recovery removes the uncommitted file.
    let uncertain = |e: StoreError| {
        if !latch.is_tripped() {
            latch.trip(Stage::Create, &io::Error::other(e.to_string()));
        }
        e
    };
    // `Journal::create` refuses a device that is not empty.
    let mut journal = Journal::create(
        dev,
        latch.clone(),
        CreateOptions {
            generation: g,
            first_seq,
            capacity,
            salt,
            committed: carry.len() as u64,
        },
    )
    .map_err(|source| {
        uncertain(StoreError::Open {
            generation: g,
            source,
        })
    })?;
    for env in carry {
        journal
            .append(env, Funding::Reserve)
            .map_err(|e| uncertain(StoreError::Append(e)))?;
    }
    journal
        .flush()
        .map_err(|e| uncertain(StoreError::Flush(e)))?;
    let commit_failed = |stage, source: io::Error| {
        latch.trip(stage, &source);
        StoreError::Storage {
            stage,
            name: fin.clone(),
            source,
        }
    };
    storage
        .rename(&tmp, &fin)
        .map_err(|e| commit_failed(Stage::Write, e))?;
    storage.sync().map_err(|e| commit_failed(Stage::Flush, e))?;
    Ok(journal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_foreign_names_are_ignored() {
        assert_eq!(parse_name(&generation_name(7)), Some(Name::Committed(7)));
        assert_eq!(parse_name(&tmp_name(7)), Some(Name::Uncommitted(7)));
        for n in [
            "gen-7.log",
            "gen-0000000000000000000x.log",
            "gen-00000000000000000007.old",
            "notes.txt",
            "gen-00000000000000000007.log.bak",
        ] {
            assert_eq!(parse_name(n), None, "{n}");
        }
    }
}
