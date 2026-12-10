//! The storage seam: a byte-level device under the journal.
//!
//! The journal talks to storage only through [`StorageDevice`]: positional
//! writes, a flush, positional reads and a length. The production device is a
//! file ([`FileDevice`]). The judge substitutes its own device (for example
//! [`SimDisk`](crate::sim::SimDisk)), so torn tails, corrupt records, lost
//! unflushed bytes, failed flushes and lost acknowledgements are injected
//! below the journal's own code, and the judge parses the bytes that crossed
//! the seam with its own parser.
//!
//! Every successful flush returns a [`FlushStamp`]. A device must produce the
//! stamp, and hand it to its [`FlushWitness`] if it has one, **before** it
//! acknowledges the flush. A stamp therefore proves the device acknowledged
//! durability of that range, whatever the caller later received.

use std::io;

use crate::crc::Crc32c;

/// A byte-addressed storage device.
///
/// Contract:
///
/// - `write` may leave any prefix of `bytes` on the device when it returns an
///   error. Written bytes are visible to `read` at once, and durable only after
///   a later `flush` returns `Ok`.
/// - `flush` returning `Ok` means every byte written before it is durable. An
///   error means nothing is known: some, all or none of the unflushed bytes
///   may be durable.
/// - `read` returns how many bytes it placed in `buf`, zero only at the end.
/// - `length` is the device's current size in bytes, including preallocated
///   space.
pub trait StorageDevice {
    /// Write `bytes` at `offset`, extending the device if needed.
    fn write(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()>;
    /// Make every earlier write durable, stamp the flush, then acknowledge.
    fn flush(&mut self) -> io::Result<FlushStamp>;
    /// Read into `buf` from `offset`.
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
    /// The device's size in bytes.
    fn length(&mut self) -> io::Result<u64>;
    /// Whether this handle refuses writes and flushes. The journal refuses to
    /// create or open a log for appending on such a handle, before touching
    /// it, so a read-only handle can never trip the fail-stop latch.
    fn is_read_only(&self) -> bool {
        false
    }
}

/// A device's own record that it acknowledged a flush.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlushStamp {
    /// This device's count of acknowledged flushes, starting at 1.
    pub flush_seq: u64,
    /// The smallest byte range covering every write since the previous
    /// acknowledged flush, or `None` if there was none.
    pub dirty: Option<(u64, u64)>,
    /// CRC-32C of the device's bytes in `dirty` once durable (0 when `dirty`
    /// is `None`).
    pub digest: u32,
}

/// Receives each flush stamp before the flush is acknowledged.
///
/// A witness that fails makes the flush fail: the bytes are durable but
/// unacknowledged, which is one of the cases recovery already handles.
pub trait FlushWitness {
    /// Record one stamp durably enough for the observer's purpose.
    fn witness(&mut self, stamp: &FlushStamp) -> io::Result<()>;
}

/// Tracks the range written since the last acknowledged flush.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct DirtyRange(Option<(u64, u64)>);

impl DirtyRange {
    pub(crate) fn add(&mut self, offset: u64, len: usize) {
        if len == 0 {
            return;
        }
        let end = offset.saturating_add(len as u64);
        self.0 = Some(match self.0 {
            None => (offset, end),
            Some((s, e)) => (s.min(offset), e.max(end)),
        });
    }

    pub(crate) fn get(self) -> Option<(u64, u64)> {
        self.0
    }

    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }
}

/// CRC-32C of the bytes in `range`, read through `dev`; a short read fails.
pub(crate) fn digest_range(
    dev: &mut impl FnMut(u64, &mut [u8]) -> io::Result<usize>,
    range: Option<(u64, u64)>,
) -> io::Result<u32> {
    let Some((start, end)) = range else {
        return Ok(0);
    };
    let mut c = Crc32c::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut at = start;
    while at < end {
        let want = usize::try_from((end - at).min(buf.len() as u64)).unwrap_or(buf.len());
        let got = dev(at, &mut buf[..want])?;
        if got == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "device shorter than the range it just flushed",
            ));
        }
        c.update(&buf[..got]);
        at += got as u64;
    }
    Ok(c.finish())
}

#[cfg(unix)]
pub use file::FileDevice;

#[cfg(unix)]
mod file {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::fs::{FileExt, OpenOptionsExt};
    use std::path::Path;

    use super::{DirtyRange, FlushStamp, FlushWitness, StorageDevice, digest_range};

    /// The production device: one file.
    ///
    /// `flush` is `File::sync_all`. On macOS the standard library implements
    /// it with `fcntl(F_FULLFSYNC)`, which asks the drive to empty its write
    /// cache; a plain `fsync` there does not. After a successful sync the
    /// device reads the dirty range back, stamps it, hands the stamp to its
    /// witness and only then acknowledges.
    pub struct FileDevice {
        file: File,
        dirty: DirtyRange,
        flush_seq: u64,
        witness: Option<Box<dyn FlushWitness + Send>>,
        read_only: bool,
    }

    impl std::fmt::Debug for FileDevice {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("FileDevice")
                .field("file", &self.file)
                .field("dirty", &self.dirty)
                .field("flush_seq", &self.flush_seq)
                .field("witness", &self.witness.is_some())
                .field("read_only", &self.read_only)
                .finish()
        }
    }

    impl FileDevice {
        /// Create a new, empty file (refusing an existing one), readable and
        /// writable by its owner only (mode 0600, whatever the umask), and
        /// make its directory entry durable by syncing the parent directory.
        ///
        /// The owner-only mode keeps other local users away from the log and
        /// its salt (see [`format`](crate::format)). Sessions run as the same
        /// user, so keeping them out is the job of their sandbox profile: the
        /// log must sit among the kernel's protected records.
        pub fn create_new(path: &Path) -> io::Result<Self> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)?;
            let parent = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            File::open(parent)?.sync_all()?;
            Ok(Self::from_file(file))
        }

        /// Open an existing file for reading and writing.
        pub fn open(path: &Path) -> io::Result<Self> {
            let file = OpenOptions::new().read(true).write(true).open(path)?;
            Ok(Self::from_file(file))
        }

        /// Open an existing file read-only, for recovery and playback of a
        /// log that is no longer written. `write` and `flush` are refused
        /// explicitly (a sync on a read-only descriptor would otherwise
        /// succeed), and [`Journal`](crate::Journal) refuses to open it for
        /// appending.
        pub fn open_read_only(path: &Path) -> io::Result<Self> {
            let file = OpenOptions::new().read(true).open(path)?;
            let mut dev = Self::from_file(file);
            dev.read_only = true;
            Ok(dev)
        }

        fn from_file(file: File) -> Self {
            Self {
                file,
                dirty: DirtyRange::default(),
                flush_seq: 0,
                witness: None,
                read_only: false,
            }
        }

        fn refuse_if_read_only(&self) -> io::Result<()> {
            if self.read_only {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "device opened read-only",
                ));
            }
            Ok(())
        }

        /// Give every later flush stamp to `witness` before acknowledging.
        #[must_use]
        pub fn with_witness(mut self, witness: Box<dyn FlushWitness + Send>) -> Self {
            self.witness = Some(witness);
            self
        }
    }

    impl StorageDevice for FileDevice {
        fn write(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
            self.refuse_if_read_only()?;
            // Mark first: a failed write may still have changed bytes.
            self.dirty.add(offset, bytes.len());
            self.file.write_all_at(bytes, offset)
        }

        fn flush(&mut self) -> io::Result<FlushStamp> {
            self.refuse_if_read_only()?;
            self.file.sync_all()?;
            let dirty = self.dirty.get();
            let file = &self.file;
            let digest = digest_range(&mut |off, buf| file.read_at(buf, off), dirty)?;
            let stamp = FlushStamp {
                flush_seq: self.flush_seq + 1,
                dirty,
                digest,
            };
            if let Some(w) = self.witness.as_mut() {
                w.witness(&stamp)?;
            }
            self.flush_seq = stamp.flush_seq;
            self.dirty.clear();
            Ok(stamp)
        }

        fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
            self.file.read_at(buf, offset)
        }

        fn length(&mut self) -> io::Result<u64> {
            Ok(self.file.metadata()?.len())
        }

        fn is_read_only(&self) -> bool {
            self.read_only
        }
    }
}
