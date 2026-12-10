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
//! # Generations
//!
//! A [`Store`] keeps one writable current generation and a read-only previous
//! one in a [`Storage`] directory ([`FileStorage`] in production,
//! [`sim::SimStorage`] for the judge). [`Store::rotate`] starts a new
//! generation without closing anything: the kernel's [`RotationPolicy`]
//! decides whether to rotate and which records to carry forward. See
//! [`store`].
//!
//! # Assumptions the kernel's design could change
//!
//! These are choices made below the kernel's transition table. Each is local
//! to this crate.
//!
//! 1. **One preallocated file per log, capacity raised by extension.** The
//!    whole bound is written when the log is created and when the bound is
//!    raised.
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
//! 6. **Rotation needs only a flushed current generation.** Whether rotation
//!    must also wait for every session to close or every operation to be
//!    terminal is the kernel's [`RotationPolicy`], not the journal's.
//!    Carried records are ordinary records in the kernel's own kinds; the
//!    journal reports how many there were ([`Rotated::carried`]) and does not
//!    mark them.
//! 7. **Generations live in one directory.** A kernel that wants a fresh
//!    data directory per generation can give each
//!    generation its own [`Storage`]; this store keeps them side by side so
//!    the commit is one rename.
//! 8. **A missing previous generation is refused,** because version 1
//!    deletes nothing. Older generations are listed and not opened.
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
pub mod storage;
pub mod store;

#[cfg(unix)]
pub use device::FileDevice;
pub use device::{FlushStamp, FlushWitness, StorageDevice};
pub use format::random_salt;
pub use format::{Envelope, FileHeader, MAX_PAYLOAD, record_size};
pub use journal::{
    AppendError, Appended, Capacity, CreateOptions, FlushError, FlushReceipt, Funding, Journal,
    OpenError,
};
pub use latch::{FailStop, LatchCause, Stage};
pub use recovery::{AckState, RecoveredRecord, Recovery, RecoveryError, Tail, recover};
#[cfg(unix)]
pub use storage::FileStorage;
pub use storage::Storage;
pub use store::{
    CleanupFailure, Rotated, RotationPolicy, RotationView, Store, StoreError, StoreRecovery,
    generation_name,
};
