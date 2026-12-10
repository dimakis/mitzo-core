//! A simulated disk with injectable faults, for tests and the judge.
//!
//! [`SimDisk`] is a shared handle: the journal owns one clone as its
//! [`StorageDevice`], and the test or judge keeps another to inject faults,
//! cut the power and inspect what crossed the seam.
//!
//! The model:
//!
//! - **Durable bytes** survive a power cut. **Pending writes** (since the last
//!   acknowledged flush) are visible to reads, like an operating system's page
//!   cache, but a power cut keeps only what [`PowerCut`] says.
//! - A process crash without a power cut is just dropping the journal: the
//!   pending writes stay, and the next open flushes them.
//! - Each flush either persists everything pending or fails as armed with
//!   [`SimDisk::fail_next_flush`]. The outcome of every flush is logged, and an
//!   acknowledged flush is stamped before it returns.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::crc::Crc32c;
use crate::device::{DirtyRange, FlushStamp, StorageDevice};

/// How the next write fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteFault {
    /// Fail before any byte reaches the device.
    BeforeWrite,
    /// Write the first `n` bytes (at most the whole write), then fail.
    Partial(usize),
}

/// How the next flush fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushFault {
    /// Fail with nothing persisted. Pending writes stay pending.
    BeforePersist,
    /// Persist everything pending, then report an error. Not stamped: the
    /// device never acknowledged it.
    AfterPersist,
    /// Persist everything pending and stamp it (the device acknowledged), but
    /// the acknowledgement never reaches the caller, which sees an error. This
    /// is what a crash right after the device's acknowledgement looks like.
    LoseAck,
}

/// What a power cut keeps of the pending writes, in the order they were made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerCut {
    /// The first `keep_writes` pending writes survive whole.
    pub keep_writes: usize,
    /// Then the first `tear_bytes` bytes of the next pending write survive.
    pub tear_bytes: usize,
}

impl PowerCut {
    /// Drop every unflushed byte.
    pub const DROP_ALL: Self = Self {
        keep_writes: 0,
        tear_bytes: 0,
    };
}

/// The outcome of one flush call, as the device saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushOutcome {
    /// Persisted and acknowledged.
    Acknowledged(FlushStamp),
    /// Failed, nothing persisted.
    FailedBeforePersist,
    /// Persisted, reported as failed, not stamped.
    FailedAfterPersist,
    /// Persisted and stamped; the caller got an error.
    AckLost(FlushStamp),
}

#[derive(Debug, Default)]
struct State {
    durable: Vec<u8>,
    pending: Vec<(u64, Vec<u8>)>,
    dirty: DirtyRange,
    flush_seq: u64,
    flushes: Vec<FlushOutcome>,
    writes_attempted: u64,
    next_write: Option<WriteFault>,
    next_flush: Option<FlushFault>,
}

impl State {
    fn persist(&mut self) {
        for (off, bytes) in std::mem::take(&mut self.pending) {
            apply(&mut self.durable, off, &bytes);
        }
    }

    fn stamp(&mut self) -> FlushStamp {
        let dirty = self.dirty.get();
        let digest = dirty.map_or(0, |(s, e)| {
            let mut c = Crc32c::new();
            c.update(&self.durable[s as usize..e as usize]);
            c.finish()
        });
        self.flush_seq += 1;
        self.dirty.clear();
        FlushStamp {
            flush_seq: self.flush_seq,
            dirty,
            digest,
        }
    }

    fn visible_len(&self) -> u64 {
        self.pending
            .iter()
            .map(|(o, b)| o + b.len() as u64)
            .fold(self.durable.len() as u64, u64::max)
    }
}

fn apply(buf: &mut Vec<u8>, off: u64, bytes: &[u8]) {
    let off = off as usize;
    let end = off + bytes.len();
    if buf.len() < end {
        buf.resize(end, 0);
    }
    buf[off..end].copy_from_slice(bytes);
}

/// A simulated disk. Clones share one disk.
#[derive(Debug, Clone, Default)]
pub struct SimDisk(Arc<Mutex<State>>);

impl SimDisk {
    /// An empty disk.
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock is a test bug; recover the data so
        // the test's own assertion, not a poison error, reports it.
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Make the next write fail.
    pub fn fail_next_write(&self, fault: WriteFault) {
        self.state().next_write = Some(fault);
    }

    /// Make the next flush fail.
    pub fn fail_next_flush(&self, fault: FlushFault) {
        self.state().next_flush = Some(fault);
    }

    /// Cut the power: keep what `cut` says of the pending writes, drop the
    /// rest. The device stays usable afterwards (the machine restarted).
    pub fn power_cut(&self, cut: PowerCut) {
        let mut s = self.state();
        let pending = std::mem::take(&mut s.pending);
        for (i, (off, bytes)) in pending.into_iter().enumerate() {
            if i < cut.keep_writes {
                apply(&mut s.durable, off, &bytes);
            } else {
                let n = cut.tear_bytes.min(bytes.len());
                apply(&mut s.durable, off, &bytes[..n]);
                break;
            }
        }
        s.dirty.clear();
        s.next_write = None;
        s.next_flush = None;
    }

    /// Cut the power on a disk that reorders unflushed writes: the pending
    /// writes whose index is in `keep` survive whole, every other one is lost.
    /// This is a fault beyond [`power_cut`](Self::power_cut)'s prefixes, and
    /// it is what leaves valid records after a gap.
    pub fn power_cut_reordered(&self, keep: &[usize]) {
        let mut s = self.state();
        let pending = std::mem::take(&mut s.pending);
        for (i, (off, bytes)) in pending.into_iter().enumerate() {
            if keep.contains(&i) {
                apply(&mut s.durable, off, &bytes);
            }
        }
        s.dirty.clear();
        s.next_write = None;
        s.next_flush = None;
    }

    /// Flip bits in durable bytes (`xor` at `offset`), as a media fault would.
    /// Pending writes are untouched.
    pub fn corrupt(&self, offset: u64, xor: u8) {
        let mut s = self.state();
        if let Some(b) = s.durable.get_mut(offset as usize) {
            *b ^= xor;
        }
    }

    /// The bytes that would survive a power cut now.
    pub fn durable_bytes(&self) -> Vec<u8> {
        self.state().durable.clone()
    }

    /// How many writes are pending (unflushed).
    pub fn pending_writes(&self) -> usize {
        self.state().pending.len()
    }

    /// Every flush outcome, in order.
    pub fn flushes(&self) -> Vec<FlushOutcome> {
        self.state().flushes.clone()
    }

    /// Every stamp the device produced, acknowledged or with the
    /// acknowledgement lost, in order.
    pub fn stamps(&self) -> Vec<FlushStamp> {
        self.state()
            .flushes
            .iter()
            .filter_map(|f| match f {
                FlushOutcome::Acknowledged(s) | FlushOutcome::AckLost(s) => Some(*s),
                _ => None,
            })
            .collect()
    }

    /// Writes attempted, including failed ones.
    pub fn writes_attempted(&self) -> u64 {
        self.state().writes_attempted
    }
}

impl StorageDevice for SimDisk {
    fn write(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let mut s = self.state();
        s.writes_attempted += 1;
        match s.next_write.take() {
            None => {
                s.dirty.add(offset, bytes.len());
                s.pending.push((offset, bytes.to_vec()));
                Ok(())
            }
            Some(WriteFault::BeforeWrite) => Err(io::Error::other("injected: write failed")),
            Some(WriteFault::Partial(n)) => {
                let n = n.min(bytes.len());
                s.dirty.add(offset, n);
                s.pending.push((offset, bytes[..n].to_vec()));
                Err(io::Error::other("injected: write failed part way"))
            }
        }
    }

    fn flush(&mut self) -> io::Result<FlushStamp> {
        let mut s = self.state();
        match s.next_flush.take() {
            None => {
                s.persist();
                let stamp = s.stamp();
                s.flushes.push(FlushOutcome::Acknowledged(stamp));
                Ok(stamp)
            }
            Some(FlushFault::BeforePersist) => {
                s.flushes.push(FlushOutcome::FailedBeforePersist);
                Err(io::Error::other("injected: flush failed"))
            }
            Some(FlushFault::AfterPersist) => {
                s.persist();
                s.flushes.push(FlushOutcome::FailedAfterPersist);
                Err(io::Error::other("injected: flush failed after persisting"))
            }
            Some(FlushFault::LoseAck) => {
                s.persist();
                let stamp = s.stamp();
                s.flushes.push(FlushOutcome::AckLost(stamp));
                Err(io::Error::other("injected: acknowledgement lost"))
            }
        }
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let s = self.state();
        let len = s.visible_len();
        if offset >= len {
            return Ok(0);
        }
        let n = buf.len().min((len - offset) as usize);
        let out = &mut buf[..n];
        out.fill(0);
        let lo = offset as usize;
        let hi = lo + n;
        let copy = |out: &mut [u8], src_off: usize, src: &[u8]| {
            let s_end = src_off + src.len();
            let from = lo.max(src_off);
            let to = hi.min(s_end);
            if from < to {
                out[from - lo..to - lo].copy_from_slice(&src[from - src_off..to - src_off]);
            }
        };
        copy(out, 0, &s.durable);
        for (off, bytes) in &s.pending {
            copy(out, *off as usize, bytes);
        }
        Ok(n)
    }

    fn length(&mut self) -> io::Result<u64> {
        Ok(self.state().visible_len())
    }
}
