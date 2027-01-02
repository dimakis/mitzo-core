//! The writer: create, open (with recovery), append, flush, extend.

use std::io;
use std::ops::Range;

use crate::device::{FlushStamp, StorageDevice};
use crate::format::{
    Envelope, FILE_HEADER_LEN, FileHeader, MAX_PAYLOAD, RECORD_HEADER_LEN, encode_record,
    record_size,
};
use crate::latch::{FailStop, LatchCause, Stage};
use crate::recovery::{Recovery, RecoveryError, Tail, recover};

const ZERO_CHUNK: usize = 1 << 20;

/// How an append is paid for. See [`Capacity`] for the arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Funding {
    /// A record that creates work. It is refused unless, after it, at least
    /// `reserve_after` bytes remain free. The kernel passes the reserve it
    /// must still hold once this work is admitted, so admissions stop before
    /// the reserve is touched.
    Admission {
        /// Bytes that must remain free after this record.
        reserve_after: u64,
    },
    /// A record the reserve was kept for (stopping, cancelling, closing,
    /// recovering). It may use any free byte.
    Reserve,
}

/// What an append did. **Not durable** until a later [`Journal::flush`]
/// returns a receipt whose `durable_through` exceeds `seq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appended {
    /// The record's sequence number.
    pub seq: u64,
    /// Where it starts.
    pub offset: u64,
    /// Bytes it occupies ([`record_size`] of its payload).
    pub size: u64,
}

/// A flush acknowledged by the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlushReceipt {
    /// Every record with a lower sequence number is durable.
    pub durable_through: u64,
    /// The device's stamp for this flush.
    pub stamp: FlushStamp,
}

/// The capacity arithmetic, all in bytes. A model can check every refusal:
///
/// - a record with a payload of `n` bytes needs `size = record_size(n) =
///   32 + ceil(n / 8) * 8`;
/// - `Funding::Admission { reserve_after }` is accepted iff
///   `end + size + reserve_after <= capacity`;
/// - `Funding::Reserve` is accepted iff `end + size <= capacity`.
///
/// `capacity` is the device's length, all of it written (preallocated) when
/// the log was created or extended, so the space exists on disk and is not
/// only counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    /// The device's preallocated length.
    pub capacity: u64,
    /// Offset just past the last record: the bytes in use, header included.
    pub end: u64,
    /// `capacity - end`.
    pub free: u64,
    /// The file header's length.
    pub header: u64,
    /// A record's fixed overhead before its payload.
    pub record_header: u64,
    /// The largest payload any record may carry.
    pub max_payload: u64,
}

impl Capacity {
    /// Whether an append of a payload of `payload_len` bytes would be
    /// accepted with `funding`.
    pub fn fits(&self, payload_len: u64, funding: Funding) -> bool {
        if payload_len > self.max_payload {
            return false;
        }
        let reserve = match funding {
            Funding::Admission { reserve_after } => reserve_after,
            Funding::Reserve => 0,
        };
        record_size(payload_len)
            .checked_add(reserve)
            .is_some_and(|need| need <= self.free)
    }
}

/// Why an append was refused.
#[derive(Debug)]
pub enum AppendError {
    /// The fail-stop latch is tripped; nothing was written.
    Latched(LatchCause),
    /// The payload exceeds [`MAX_PAYLOAD`]; nothing was written.
    TooLarge {
        /// The payload's length.
        len: u64,
    },
    /// Not enough free space for this funding; nothing was written. Not a
    /// failure of the device: the latch is not tripped.
    Capacity {
        /// `record_size` plus the reserve that had to remain.
        needed: u64,
        /// Free bytes.
        free: u64,
        /// The funding asked for.
        funding: Funding,
    },
    /// The device refused the write. Some prefix of the record may be on the
    /// device; recovery will treat it as a torn tail. The latch is tripped.
    Write {
        /// The sequence number the record would have had.
        seq: u64,
        /// The device's error.
        source: io::Error,
    },
}

/// Why a flush was refused or failed.
#[derive(Debug)]
pub enum FlushError {
    /// The fail-stop latch is tripped; the device was not asked.
    Latched(LatchCause),
    /// The device's flush failed. Every record in `pending` may or may not be
    /// durable: a later recovery decides, from the bytes. The latch is
    /// tripped.
    Device {
        /// Sequence numbers appended but not acknowledged.
        pending: Range<u64>,
        /// The device's error.
        source: io::Error,
    },
}

/// Why a log could not be created, opened or extended.
#[derive(Debug)]
pub enum OpenError {
    /// The fail-stop latch is tripped; nothing was done.
    Latched(LatchCause),
    /// Recovery refused the device's contents.
    Recovery(RecoveryError),
    /// A create on a device that is not empty, or a capacity too small for
    /// the header and one empty record, or an extension that shrinks.
    Invalid(&'static str),
    /// The device failed at `stage`. For a write or flush the latch is tripped.
    Device {
        /// The failing step.
        stage: Stage,
        /// The device's error.
        source: io::Error,
    },
}

macro_rules! impl_error {
    ($t:ty, $($pat:pat => $fmt:expr),+ $(,)?) => {
        impl std::fmt::Display for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                #[allow(unused_variables)]
                match self { $($pat => write!(f, "{}", $fmt)),+ }
            }
        }
        impl std::error::Error for $t {}
    };
}

impl_error!(AppendError,
    AppendError::Latched(c) => format!("journal append refused: latched after {:?} failed: {}", c.stage, c.detail),
    AppendError::TooLarge { len } => format!("journal append refused: payload of {len} bytes exceeds {MAX_PAYLOAD}"),
    AppendError::Capacity { needed, free, funding } => format!("journal append refused for capacity: needs {needed} bytes, {free} free ({funding:?})"),
    AppendError::Write { seq, source } => format!("journal write of record {seq} failed: {source}; latched"),
);

impl_error!(FlushError,
    FlushError::Latched(c) => format!("journal flush refused: latched after {:?} failed: {}", c.stage, c.detail),
    FlushError::Device { pending, source } => format!("journal flush failed with records {pending:?} pending (durability unknown): {source}; latched"),
);

impl_error!(OpenError,
    OpenError::Latched(c) => format!("journal open refused: latched after {:?} failed: {}", c.stage, c.detail),
    OpenError::Recovery(e) => e.to_string(),
    OpenError::Invalid(why) => format!("journal open refused: {why}"),
    OpenError::Device { stage, source } => format!("journal {stage:?} failed: {source}"),
);

/// Parameters for a new log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateOptions {
    /// The store generation.
    pub generation: u64,
    /// The first record's sequence number.
    pub first_seq: u64,
    /// Bytes to preallocate, header included.
    pub capacity: u64,
    /// The log's salt. Production uses [`random_salt`](crate::format::random_salt);
    /// a test or the judge may fix it.
    pub salt: u64,
    /// How many records the caller will append and flush before the log
    /// becomes visible to recovery (see [`FileHeader::committed`]). 0 for an
    /// ordinary log; a store's carried records otherwise. The caller keeps
    /// the promise: recovery refuses a log in which fewer survive.
    pub committed: u64,
}

/// An open, writable log.
#[derive(Debug)]
pub struct Journal<D: StorageDevice> {
    device: D,
    latch: FailStop,
    key: FileHeader,
    next_seq: u64,
    acked: u64,
    end: u64,
    capacity: u64,
}

impl<D: StorageDevice> Journal<D> {
    /// Create a log on an empty device: write the header, write zeros up to
    /// `capacity` (real preallocation: the blocks are written, not only
    /// counted), and flush. Any device error trips the latch.
    pub fn create(mut device: D, latch: FailStop, opts: CreateOptions) -> Result<Self, OpenError> {
        if let Some(c) = latch.cause() {
            return Err(OpenError::Latched(c.clone()));
        }
        if device.is_read_only() {
            return Err(OpenError::Invalid("the device is read-only"));
        }
        if opts.capacity < FILE_HEADER_LEN + RECORD_HEADER_LEN {
            return Err(OpenError::Invalid("capacity below header plus one record"));
        }
        let len = device.length().map_err(|source| OpenError::Device {
            stage: Stage::Read,
            source,
        })?;
        if len != 0 {
            return Err(OpenError::Invalid("create needs an empty device"));
        }
        let header = FileHeader {
            generation: opts.generation,
            first_seq: opts.first_seq,
            salt: opts.salt,
            committed: opts.committed,
        };
        let fail = |latch: &FailStop, stage, source: io::Error| {
            latch.trip(stage, &source);
            OpenError::Device { stage, source }
        };
        device
            .write(0, &header.encode())
            .map_err(|e| fail(&latch, Stage::Create, e))?;
        write_zeros(&mut device, FILE_HEADER_LEN, opts.capacity)
            .map_err(|e| fail(&latch, Stage::Create, e))?;
        device.flush().map_err(|e| fail(&latch, Stage::Flush, e))?;
        Ok(Self {
            device,
            latch,
            key: header,
            next_seq: opts.first_seq,
            acked: opts.first_seq,
            end: FILE_HEADER_LEN,
            capacity: opts.capacity,
        })
    }

    /// Recover the log on `device` and open it for appending.
    ///
    /// Recovery follows the bytes ([`recover`]). A torn tail is then zeroed,
    /// so no debris can ever sit after a new record, and the device is
    /// flushed, so every recovered record is durable before anything new is
    /// appended. Returns the recovery for the caller to replay.
    pub fn open(mut device: D, latch: FailStop) -> Result<(Self, Recovery), OpenError> {
        Self::appendable(&device, &latch)?;
        let rec = recover(&mut device).map_err(OpenError::Recovery)?;
        let journal = Self::resume(device, latch, &rec)?;
        Ok((journal, rec))
    }

    fn appendable(device: &D, latch: &FailStop) -> Result<(), OpenError> {
        if let Some(c) = latch.cause() {
            return Err(OpenError::Latched(c.clone()));
        }
        if device.is_read_only() {
            // Use `recover` to read a log without appending.
            return Err(OpenError::Invalid("the device is read-only"));
        }
        Ok(())
    }

    /// Open `device` for appending after `rec`, which [`recover`] found on
    /// this same device. The first thing that writes to it.
    pub(crate) fn resume(
        mut device: D,
        latch: FailStop,
        rec: &Recovery,
    ) -> Result<Self, OpenError> {
        Self::appendable(&device, &latch)?;
        let fail = |latch: &FailStop, stage, source: io::Error| {
            latch.trip(stage, &source);
            OpenError::Device { stage, source }
        };
        if let Tail::Torn {
            offset, debris_end, ..
        } = rec.tail
        {
            write_zeros(&mut device, offset, debris_end)
                .map_err(|e| fail(&latch, Stage::Scrub, e))?;
        }
        device.flush().map_err(|e| fail(&latch, Stage::Flush, e))?;
        Ok(Self {
            device,
            latch,
            key: rec.header,
            next_seq: rec.next_seq,
            acked: rec.next_seq,
            end: rec.end_offset,
            capacity: rec.device_length,
        })
    }

    /// Append one record. See [`Appended`]: this is not durable yet.
    pub fn append(
        &mut self,
        envelope: &Envelope,
        funding: Funding,
    ) -> Result<Appended, AppendError> {
        if let Some(c) = self.latch.cause() {
            return Err(AppendError::Latched(c.clone()));
        }
        let len = envelope.payload.len() as u64;
        if len > u64::from(MAX_PAYLOAD) {
            return Err(AppendError::TooLarge { len });
        }
        let cap = self.capacity();
        if !cap.fits(len, funding) {
            let reserve = match funding {
                Funding::Admission { reserve_after } => reserve_after,
                Funding::Reserve => 0,
            };
            return Err(AppendError::Capacity {
                needed: record_size(len).saturating_add(reserve),
                free: cap.free,
                funding,
            });
        }
        let seq = self.next_seq;
        let bytes = encode_record(&self.key, seq, self.acked, envelope);
        if let Err(source) = self.device.write(self.end, &bytes) {
            self.latch.trip(Stage::Write, &source);
            return Err(AppendError::Write { seq, source });
        }
        let appended = Appended {
            seq,
            offset: self.end,
            size: bytes.len() as u64,
        };
        self.end += appended.size;
        self.next_seq += 1;
        Ok(appended)
    }

    /// Flush: on success every record appended so far is durable.
    pub fn flush(&mut self) -> Result<FlushReceipt, FlushError> {
        if let Some(c) = self.latch.cause() {
            return Err(FlushError::Latched(c.clone()));
        }
        match self.device.flush() {
            Ok(stamp) => {
                self.acked = self.next_seq;
                Ok(FlushReceipt {
                    durable_through: self.next_seq,
                    stamp,
                })
            }
            Err(source) => {
                self.latch.trip(Stage::Flush, &source);
                Err(FlushError::Device {
                    pending: self.acked..self.next_seq,
                    source,
                })
            }
        }
    }

    /// Raise the capacity to `new_capacity`, writing zeros over the new space
    /// and flushing. Any device error trips the latch.
    pub fn extend(&mut self, new_capacity: u64) -> Result<Capacity, OpenError> {
        if let Some(c) = self.latch.cause() {
            return Err(OpenError::Latched(c.clone()));
        }
        if new_capacity < self.capacity {
            return Err(OpenError::Invalid("extend cannot shrink the log"));
        }
        let latch = &self.latch;
        let fail = |stage, source: io::Error| {
            latch.trip(stage, &source);
            OpenError::Device { stage, source }
        };
        write_zeros(&mut self.device, self.capacity, new_capacity)
            .map_err(|e| fail(Stage::Extend, e))?;
        self.device.flush().map_err(|e| fail(Stage::Flush, e))?;
        // The flush also made every earlier append durable.
        self.acked = self.next_seq;
        self.capacity = new_capacity;
        Ok(self.capacity())
    }

    /// The capacity numbers.
    pub fn capacity(&self) -> Capacity {
        Capacity {
            capacity: self.capacity,
            end: self.end,
            free: self.capacity.saturating_sub(self.end),
            header: FILE_HEADER_LEN,
            record_header: RECORD_HEADER_LEN,
            max_payload: u64::from(MAX_PAYLOAD),
        }
    }

    /// The sequence number the next record gets.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Records with a lower sequence number are acknowledged durable.
    pub fn durable_through(&self) -> u64 {
        self.acked
    }

    /// The generation this log holds.
    pub fn generation(&self) -> u64 {
        self.key.generation
    }

    /// The generation's first sequence number.
    pub fn first_seq(&self) -> u64 {
        self.key.first_seq
    }

    /// The latch this journal obeys.
    pub fn latch(&self) -> &FailStop {
        &self.latch
    }

    /// Give the device back (for example to recover from it again).
    pub fn into_device(self) -> D {
        self.device
    }
}

fn write_zeros(dev: &mut impl StorageDevice, from: u64, to: u64) -> io::Result<()> {
    let zeros = vec![0u8; ZERO_CHUNK];
    let mut at = from;
    while at < to {
        let n = usize::try_from((to - at).min(ZERO_CHUNK as u64)).unwrap_or(ZERO_CHUNK);
        dev.write(at, &zeros[..n])?;
        at += n as u64;
    }
    Ok(())
}
