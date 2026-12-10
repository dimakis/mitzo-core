//! The fail-stop latch.
//!
//! When a durable write or flush fails, the log's state is uncertain: the
//! failed bytes may or may not be on disk. The latch makes that irreversible
//! for the rest of the process. Once tripped, every journal sharing it refuses
//! every append, flush and open for writing, without touching the device.
//!
//! The latch is memory only. Tripping it writes nothing, so a kernel's
//! cleanup (containment, closing relays, telling clients) never depends on a
//! successful journal write.

use std::io;
use std::sync::{Arc, OnceLock};

/// The step of the journal that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Writing the header and preallocating a new log.
    Create,
    /// Reading the device during recovery.
    Read,
    /// Zeroing a torn tail during open.
    Scrub,
    /// Writing a record.
    Write,
    /// Flushing.
    Flush,
    /// Preallocating more space when the capacity is raised.
    Extend,
}

/// The first failure that tripped a latch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatchCause {
    /// Where it failed.
    pub stage: Stage,
    /// The device error's kind.
    pub kind: io::ErrorKind,
    /// The device error's text (no payload bytes).
    pub detail: String,
}

/// A fail-stop latch. Clones share one state.
#[derive(Debug, Clone)]
pub struct FailStop(Arc<OnceLock<LatchCause>>);

impl FailStop {
    /// The process-wide latch. A kernel uses this one, so that a failure in any
    /// journal stops every journal in the process.
    pub fn process() -> Self {
        static PROCESS: OnceLock<FailStop> = OnceLock::new();
        PROCESS.get_or_init(Self::isolated).clone()
    }

    /// A latch shared only by its clones, for tests and the judge, which run
    /// many independent journals in one process.
    pub fn isolated() -> Self {
        Self(Arc::new(OnceLock::new()))
    }

    /// Whether the latch has tripped.
    pub fn is_tripped(&self) -> bool {
        self.0.get().is_some()
    }

    /// The failure that tripped it.
    pub fn cause(&self) -> Option<&LatchCause> {
        self.0.get()
    }

    /// Trip the latch. Only the first cause is kept; a later trip is a no-op
    /// because the latch is already set and its first cause is the useful one.
    pub(crate) fn trip(&self, stage: Stage, err: &io::Error) {
        let cause = LatchCause {
            stage,
            kind: err.kind(),
            detail: err.to_string(),
        };
        if self.0.set(cause).is_err() {
            // Already tripped: the original cause is retained on purpose.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_cause_is_kept_and_clones_share() {
        let a = FailStop::isolated();
        let b = a.clone();
        let other = FailStop::isolated();
        assert!(!a.is_tripped());
        b.trip(Stage::Flush, &io::Error::other("disk"));
        a.trip(Stage::Write, &io::Error::other("later"));
        assert!(a.is_tripped());
        assert!(!other.is_tripped());
        let cause = a.cause().expect("tripped");
        assert_eq!(cause.stage, Stage::Flush);
        assert_eq!(cause.detail, "disk");
    }
}
