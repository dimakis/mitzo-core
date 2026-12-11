//! The kernel's one ordered log, on the journal crate.
//!
//! [`KernelLog::commit`] is the only way the kernel writes: it appends one
//! [`Step`] as one envelope and flushes it. It returns a position only once the
//! device has acknowledged the flush, so a row's external action can follow
//! (section 3.4: no row acts before its durable write).
//!
//! Any device error trips the journal's fail-stop latch and is returned as
//! [`CommitError::Storage`]. The kernel then follows section 3.10's rule "at
//! the time": it never treats the failed record as absent, and never tells the
//! caller it succeeded.

use std::fmt;
use std::fs::File;
use std::path::Path;

use mitzo_journal::{
    AppendError, Capacity, Envelope, FailStop, FlushError, Funding, RotationPolicy, RotationView,
    Storage, Store, StoreError, Tail,
};

use crate::ids::{Generation, Position};
use crate::record::{Digest, STEP_VERSION, Step};

/// Step R0's exclusive lock on the data directory. Held for the kernel's life.
#[derive(Debug)]
pub struct DataDirLock {
    _file: Option<File>,
}

/// Why the lock could not be taken.
#[derive(Debug)]
pub enum LockError {
    /// Another kernel holds it. Step R0: exit.
    Held,
    /// The lock file could not be opened or locked.
    Io(std::io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Held => f.write_str("another kernel holds the data directory's lock"),
            Self::Io(e) => write!(f, "data directory lock: {e}"),
        }
    }
}

impl std::error::Error for LockError {}

impl DataDirLock {
    /// Take the lock on `dir`, without waiting.
    pub fn acquire(dir: &Path) -> Result<Self, LockError> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("kernel.lock"))
            .map_err(LockError::Io)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: Some(file) }),
            Err(std::fs::TryLockError::WouldBlock) => Err(LockError::Held),
            Err(std::fs::TryLockError::Error(e)) => Err(LockError::Io(e)),
        }
    }

    /// A lock for simulated storage, where one process owns the directory by
    /// construction.
    pub fn simulated() -> Self {
        Self { _file: None }
    }
}

/// What the log held when it was opened.
#[derive(Debug)]
pub struct Replayed {
    /// Every valid step of the current generation, in order. Records that
    /// survived without a proven acknowledgement are included: recovery
    /// follows the valid records, never what a caller was told.
    pub steps: Vec<(Position, Step)>,
    /// An incomplete final record was discarded (step R0 counts it).
    pub torn_tail: bool,
    /// The current generation.
    pub generation: Generation,
    /// Uncommitted generation files found and removed at open.
    pub removed_uncommitted: Vec<u64>,
    /// Clean-ups at open that failed: the name and the error.
    pub cleanup_failures: Vec<(String, String)>,
}

/// Why the log could not be opened.
#[derive(Debug)]
pub enum OpenError {
    /// A record other than a torn tail could not be read: the log cannot be
    /// trusted, and the kernel admits nothing (step R0).
    Untrusted(String),
    /// The device failed. The latch is tripped.
    Storage(String),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted(why) => write!(f, "the log cannot be trusted: {why}"),
            Self::Storage(why) => write!(f, "storage failed: {why}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// Why a step was not committed.
#[derive(Debug)]
pub enum CommitError {
    /// Not enough free space for this funding. Nothing was written and the
    /// latch is not tripped.
    Capacity,
    /// The step is larger than a journal record can be. Nothing was written.
    /// A kernel bug: every record is bounded before it is built.
    TooLarge(u64),
    /// The device failed, or the latch was already tripped. The record may
    /// or may not be on disk (section 3.10).
    Storage(String),
}

impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity => f.write_str("capacity"),
            Self::TooLarge(n) => write!(f, "step of {n} bytes exceeds the record bound"),
            Self::Storage(why) => write!(f, "storage failed: {why}"),
        }
    }
}

impl std::error::Error for CommitError {}

/// Why a rotation did not happen.
#[derive(Debug)]
pub enum RotateError {
    /// The carried records do not fit the new generation's capacity, or
    /// one is too large. Nothing changed.
    Capacity(String),
    /// The device failed, or the latch was already tripped. The store's
    /// state is settled by recovery at the next start (section 3.10).
    Storage(String),
}

impl fmt::Display for RotateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capacity(why) => write!(f, "the carried records do not fit: {why}"),
            Self::Storage(why) => write!(f, "storage failed: {why}"),
        }
    }
}

impl std::error::Error for RotateError {}

/// Section 3.10: the kernel's rotation policy. The kernel decides whether a
/// rotation is allowed before it asks the store; the policy hands over the
/// carried list it built, one step to an envelope.
struct Carry<'a> {
    steps: &'a [Step],
}

impl RotationPolicy for Carry<'_> {
    fn carry(&mut self, _view: &RotationView) -> Result<Vec<Envelope>, String> {
        Ok(self
            .steps
            .iter()
            .map(|s| Envelope::new(STEP_VERSION, s.encode()))
            .collect())
    }
}

/// The kernel's log.
pub struct KernelLog<S: Storage> {
    store: Store<S>,
    /// The digest of the current generation's last record's payload, for
    /// `store.rotated` (section 3.10).
    last_digest: Option<Digest>,
}

impl<S: Storage> fmt::Debug for KernelLog<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KernelLog")
            .field("generation", &self.store.generation())
            .finish_non_exhaustive()
    }
}

impl<S: Storage + Clone> KernelLog<S> {
    /// Open the store in `storage`, or create it with `capacity` bytes if it
    /// is empty, and grow it to `capacity` if the configured bound was
    /// raised (section 3.10: raising the bound needs no record).
    pub fn open(storage: S, latch: FailStop, capacity: u64) -> Result<(Self, Replayed), OpenError> {
        let (mut store, recovery) = match Store::open(storage.clone(), latch.clone()) {
            Ok((store, rec)) => (store, Some(rec)),
            Err(StoreError::Empty) => {
                let store = Store::create(storage, latch, capacity).map_err(store_error)?;
                (store, None)
            }
            Err(e) => return Err(store_error(e)),
        };
        let mut steps = Vec::new();
        let mut torn_tail = false;
        let mut removed_uncommitted = Vec::new();
        let mut cleanup_failures = Vec::new();
        let mut last_digest = None;
        if let Some(rec) = recovery {
            removed_uncommitted = rec.removed_uncommitted.clone();
            cleanup_failures = rec
                .cleanup_failures
                .iter()
                .map(|c| (c.name.clone(), format!("{:?}: {}", c.kind, c.detail)))
                .collect();
            torn_tail = matches!(rec.current.tail, Tail::Torn { .. });
            for r in rec.current.records {
                if r.envelope.version != STEP_VERSION {
                    return Err(OpenError::Untrusted(format!(
                        "record {} has step version {}",
                        r.seq, r.envelope.version
                    )));
                }
                let step = Step::decode(&r.envelope.payload).map_err(|e| {
                    OpenError::Untrusted(format!("record {} does not decode: {e}", r.seq))
                })?;
                last_digest = Some(Digest::of(&r.envelope.payload));
                steps.push((Position(r.seq), step));
            }
        }
        if store.journal().capacity().capacity < capacity {
            store
                .journal()
                .extend(capacity)
                .map_err(|e| OpenError::Storage(e.to_string()))?;
        }
        let generation = Generation(store.generation());
        Ok((
            Self { store, last_digest },
            Replayed {
                steps,
                torn_tail,
                generation,
                removed_uncommitted,
                cleanup_failures,
            },
        ))
    }
}

impl<S: Storage> KernelLog<S> {
    /// Append `step` as one envelope and flush. Returns its position once it
    /// is durable.
    pub fn commit(&mut self, step: &Step, funding: Funding) -> Result<Position, CommitError> {
        let envelope = Envelope::new(STEP_VERSION, step.encode());
        let digest = Digest::of(&envelope.payload);
        let journal = self.store.journal();
        let appended = match journal.append(&envelope, funding) {
            Ok(a) => a,
            Err(AppendError::Capacity { .. }) => return Err(CommitError::Capacity),
            Err(AppendError::TooLarge { len }) => return Err(CommitError::TooLarge(len)),
            Err(e) => return Err(CommitError::Storage(e.to_string())),
        };
        match journal.flush() {
            Ok(receipt) if receipt.durable_through > appended.seq => {
                self.last_digest = Some(digest);
                Ok(Position(appended.seq))
            }
            Ok(_) => Err(CommitError::Storage(
                "flush receipt does not cover the step".to_owned(),
            )),
            Err(e @ (FlushError::Latched(_) | FlushError::Device { .. })) => {
                Err(CommitError::Storage(e.to_string()))
            }
        }
    }

    /// The position the next step will have.
    pub fn next_position(&mut self) -> Position {
        Position(self.store.journal().next_seq())
    }

    /// The current generation's capacity numbers.
    pub fn capacity(&mut self) -> Capacity {
        self.store.journal().capacity()
    }

    /// The current generation.
    pub fn generation(&self) -> Generation {
        Generation(self.store.generation())
    }

    /// The digest of the current generation's last record, if it has one.
    pub fn last_digest(&self) -> Option<Digest> {
        self.last_digest
    }

    /// Section 3.10: the handoff is one rename. Start a new generation of
    /// `capacity` bytes whose first records are `carried`, one step to an
    /// envelope; the old generation is not written. Returns the new
    /// generation and the position of its first record.
    pub fn rotate(
        &mut self,
        carried: &[Step],
        capacity: u64,
    ) -> Result<(Generation, Position), RotateError> {
        let rotated = self
            .store
            .rotate(&mut Carry { steps: carried }, capacity)
            .map_err(|e| match e {
                StoreError::CarryTooLarge { .. }
                | StoreError::CarryRecordTooLarge { .. }
                | StoreError::CapacityTooSmall { .. }
                | StoreError::Refused(_) => RotateError::Capacity(e.to_string()),
                other => RotateError::Storage(other.to_string()),
            })?;
        self.last_digest = carried
            .last()
            .map(|s| Digest::of(&Envelope::new(STEP_VERSION, s.encode()).payload));
        Ok((Generation(rotated.generation), Position(rotated.first_seq)))
    }
}

fn store_error(e: StoreError) -> OpenError {
    match e {
        // Step R0: the log's structure cannot be trusted.
        StoreError::Recovery { .. }
        | StoreError::SequenceGap { .. }
        | StoreError::MissingGeneration(_)
        | StoreError::WrongGeneration { .. } => OpenError::Untrusted(e.to_string()),
        StoreError::Open {
            source: mitzo_journal::OpenError::Recovery(_),
            ..
        } => OpenError::Untrusted(e.to_string()),
        other => OpenError::Storage(other.to_string()),
    }
}
