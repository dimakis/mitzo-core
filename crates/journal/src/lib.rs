//! The Mitzo kernel's durable record log: an append-only journal with explicit
//! flush semantics and honest recovery.
//!
//! This crate is **table-agnostic**. It stores opaque, versioned
//! [`Envelope`]s and knows nothing of operations, turns, sessions or record
//! kinds. The kernel above it decides what each record means.
//!
//! # Writing
//!
//! [`Journal::append`] writes one length-prefixed, checksummed record and
//! returns its sequence number. That is **not durable**. [`Journal::flush`]
//! returns a [`FlushReceipt`] only after the device acknowledged durability of
//! every earlier append. A kernel takes an external action only after the
//! receipt for the record that authorises it.
//!
//! # When a write or flush fails
//!
//! The first device error on a write or flush trips the [`FailStop`] latch.
//! From then on every append, flush and open for writing is refused, in this
//! process, without touching the device. Tripping writes nothing, so cleanup
//! never depends on a journal write. A kernel uses [`FailStop::process`].
//!
//! A failed write or flush does not mean the record is absent. There are four
//! cases, and the writer cannot tell them apart at the time:
//!
//! | Case | The caller sees | On the device | After restart, [`recover`] returns | The judge tells it by |
//! |---|---|---|---|---|
//! | Failed before write | [`AppendError::Write`] | Nothing | The record is absent | The device's write log |
//! | Torn | [`AppendError::Write`], or a crash | Part of the record | The prefix before it; [`Tail::Torn`] | Debris after the valid prefix |
//!
//! (A torn write that lost only the record's zero padding leaves a valid
//! record, because the preallocated space is already zero. It is then
//! recovered like the next two cases: a failed write is not an absent record.)
//!
//! | Case | The caller sees | On the device | After restart, [`recover`] returns | The judge tells it by |
//! |---|---|---|---|---|
//! | Persisted, flush reported an error | [`FlushError::Device`] (the pending range) | The whole record | The record, [`AckState::Unconfirmed`] | [`FlushOutcome::FailedAfterPersist`](sim::FlushOutcome), no stamp |
//! | Persisted, acknowledgement lost | An error, or a crash | The whole record | The record, [`AckState::Unconfirmed`] | A stamp the caller never received |
//!
//! Recovery follows only the valid surviving records. Each record carries the
//! writer's acknowledged count at the time it was appended, so a surviving
//! record proves which earlier records some process was told were durable.
//! Records that survived without such proof are [`AckState::Unconfirmed`]: the
//! writer may have acted on them, so a kernel maps an effect that depends on
//! one to `outcome_unknown`.
//!
//! A record that a later surviving record proves acknowledged, but which is
//! itself invalid, is corruption, not a torn tail: [`recover`] refuses with
//! [`RecoveryError::CorruptAcknowledged`] rather than silently drop it.
//!
//! # Capacity
//!
//! The device is preallocated: [`Journal::create`] and [`Journal::extend`]
//! write zeros over the whole capacity and flush, so another program filling
//! the disk cannot take space the kernel counted on. Each append names its
//! [`Funding`]. An admission must leave the caller's stated reserve free; a
//! reserve record may use any free byte. [`Capacity`] gives the numbers and
//! the formula, so a model can check every refusal.
//!
//! # The storage seam
//!
//! The journal sees storage only as a [`StorageDevice`]: byte-level write,
//! flush, read and length. [`FileDevice`] is the production device;
//! [`sim::SimDisk`] is a device for tests and the judge that can drop unflushed
//! bytes on a power cut, keep any prefix of unacknowledged writes, tear the
//! tail at any byte, corrupt a byte, fail a write before or part way, fail a
//! flush before or after persisting, and lose an acknowledgement. Every
//! acknowledged flush is stamped ([`FlushStamp`]) before it returns, so the
//! judge witnesses flushes independently of the caller.
//!
//! The byte format is in [`format`](mod@format).
//!
//! # Assumptions a later kernel note could change
//!
//! These are choices made below the transition table. Each is local to this
//! crate.
//!
//! 1. **One preallocated file per generation, capacity raised by extension.**
//!    Kernel note revision 18 says the log is extended to the configured bound
//!    at creation and when the bound is raised; this matches that.
//! 2. **The reserve is the caller's number.** The kernel computes its reserve
//!    formula (which record kinds are paid for when) and passes the result on
//!    each admission. The journal only enforces it.
//! 3. **The latch trips on any write or flush error,** not only a flush error,
//!    and on a failed create, scrub or extension. The latch is never reset
//!    within a process.
//! 4. **Acknowledgement is proven only by a later surviving record.** The last
//!    flushed batch of a crashed writer is always `Unconfirmed`.
//! 5. **No retention.** Nothing is deleted or compacted; records are at most
//!    [`MAX_PAYLOAD`] bytes.
//! 6. **Generations and rotation** (a read-only previous generation, carried
//!    records and the kernel's rotation policy hook) are a separate change.
//!
//! # Residuals
//!
//! - Corruption of the **last** acknowledged record cannot be told from a torn
//!   tail (see [`recovery`]).
//! - Preallocation by writing zeros holds on ordinary file systems. On a
//!   copy-on-write file system with snapshots, or one that compresses or
//!   deduplicates zeros, an overwrite can still need new blocks. Reserving
//!   space without that caveat (`F_PREALLOCATE`) needs unsafe code, which this
//!   workspace denies.
//! - A failing device can lose acknowledged bytes; then the corruption cases
//!   above apply.

pub mod crc;
pub mod device;
pub mod format;
mod journal;
pub mod latch;
pub mod recovery;
pub mod sim;

#[cfg(unix)]
pub use device::FileDevice;
pub use device::{FlushStamp, FlushWitness, StorageDevice};
pub use format::{Envelope, FileHeader, MAX_PAYLOAD, record_size};
pub use journal::{
    AppendError, Appended, Capacity, CreateOptions, FlushError, FlushReceipt, Funding, Journal,
    OpenError,
};
pub use latch::{FailStop, LatchCause, Stage};
pub use recovery::{AckState, RecoveredRecord, Recovery, RecoveryError, Tail, recover};
