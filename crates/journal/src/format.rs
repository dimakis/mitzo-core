//! The on-disk format: one file header, then length-prefixed, checksummed
//! records, then preallocated zeros up to the device's length.
//!
//! All integers are little-endian.
//!
//! **File header** ([`FILE_HEADER_LEN`] bytes, at offset 0):
//!
//! | Offset | Size | Field |
//! |---|---|---|
//! | 0 | 8 | magic `MZJOURNL` |
//! | 8 | 2 | format version ([`FORMAT_VERSION`]) |
//! | 10 | 2 | flags, zero |
//! | 12 | 4 | header length, 64 |
//! | 16 | 8 | generation |
//! | 24 | 8 | first sequence number of this generation |
//! | 32 | 8 | salt: random, chosen when the log is created |
//! | 40 | 8 | committed: the first this-many records were flushed before the log was published (a rotation's carried records); 0 otherwise |
//! | 48 | 12 | zero |
//! | 60 | 4 | CRC-32C of bytes 0..60 |
//!
//! **Record** ([`record_size`] bytes, 8-byte aligned, starting right after the
//! header and each previous record):
//!
//! | Offset | Size | Field |
//! |---|---|---|
//! | 0 | 4 | magic `MZJR` |
//! | 4 | 4 | payload length `n` |
//! | 8 | 8 | sequence number |
//! | 16 | 8 | acknowledged count: every record with a lower sequence number had been acknowledged durable to the writer when this one was appended |
//! | 24 | 2 | envelope version, opaque to the journal |
//! | 26 | 2 | flags, zero |
//! | 28 | 4 | CRC-32C of: salt (8 bytes), generation (8 bytes), bytes 0..28, payload, padding |
//! | 32 | `n` | payload, opaque to the journal |
//! | 32+`n` | pad | zeros up to the next multiple of 8 |
//!
//! The salt and generation are in the checksum but not in the record. So a
//! record copied from another log never validates, and whoever controls
//! payload bytes (an agent's output, say) cannot embed a record that
//! validates without knowing the salt: recovery may examine bytes inside
//! payloads when it scans debris after a gap. The salt protects against
//! forgery only while it stays secret from payload authors, so the log file
//! must not be readable by the sessions whose content it records.
//! [`FileDevice`](crate::FileDevice) creates it owner-only (0600) against
//! other users; same-user sessions are kept out by their sandbox profile.

use crate::crc::Crc32c;

/// Version of this byte format. A reader refuses any other.
pub const FORMAT_VERSION: u16 = 1;
/// Length of the file header.
pub const FILE_HEADER_LEN: u64 = 64;
/// Length of a record's header, before the payload.
pub const RECORD_HEADER_LEN: u64 = 32;
/// Every record starts and ends on this boundary.
pub const RECORD_ALIGN: u64 = 8;
/// The largest payload a record can carry (16 MiB). A kernel's own record
/// bounds are expected to be far smaller.
pub const MAX_PAYLOAD: u32 = 16 << 20;

const FILE_MAGIC: [u8; 8] = *b"MZJOURNL";
const RECORD_MAGIC: [u8; 4] = *b"MZJR";

/// Bytes a record with a payload of `payload_len` bytes occupies:
/// `32 + payload_len` rounded up to a multiple of 8.
pub const fn record_size(payload_len: u64) -> u64 {
    RECORD_HEADER_LEN + payload_len.div_ceil(RECORD_ALIGN) * RECORD_ALIGN
}

/// The caller's record: an opaque payload and the caller's own schema version.
///
/// The journal never interprets either. Record kinds, their schemas and their
/// meaning belong to the kernel above it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// The caller's schema version for `payload`.
    pub version: u16,
    /// The record's bytes.
    pub payload: Vec<u8>,
}

impl Envelope {
    /// An envelope.
    pub fn new(version: u16, payload: impl Into<Vec<u8>>) -> Self {
        Self {
            version,
            payload: payload.into(),
        }
    }
}

/// The identity a file header carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHeader {
    /// The store generation this file holds.
    pub generation: u64,
    /// The sequence number of this generation's first record.
    pub first_seq: u64,
    /// A random value chosen at creation and mixed into every record's
    /// checksum, so that payload bytes cannot be forged into records. Use
    /// [`random_salt`].
    pub salt: u64,
    /// The first `committed` records were appended and flushed before this
    /// log became visible to recovery (a rotation's carried records, written
    /// before the commit rename). Recovery marks them acknowledged and
    /// refuses a log in which fewer survive. 0 for an ordinary log.
    pub committed: u64,
}

/// A salt from the operating system's random source (`/dev/urandom`).
#[cfg(unix)]
pub fn random_salt() -> std::io::Result<u64> {
    use std::io::Read;
    let mut b = [0u8; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

/// A salt from the operating system's random source: not available here.
#[cfg(not(unix))]
pub fn random_salt() -> std::io::Result<u64> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no random source wired up on this platform",
    ))
}

/// Why a file header was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// Shorter than a header.
    Short,
    /// All zeros: the file was created but its header never reached the disk.
    Blank,
    /// Wrong magic.
    Magic,
    /// A format version this reader does not know.
    Version(u16),
    /// Nonzero flags, a wrong header length or nonzero reserved bytes.
    Layout,
    /// The checksum does not match.
    Checksum,
}

impl FileHeader {
    /// The header's bytes.
    pub fn encode(&self) -> [u8; FILE_HEADER_LEN as usize] {
        let mut b = [0u8; FILE_HEADER_LEN as usize];
        b[0..8].copy_from_slice(&FILE_MAGIC);
        b[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        b[12..16].copy_from_slice(&(FILE_HEADER_LEN as u32).to_le_bytes());
        b[16..24].copy_from_slice(&self.generation.to_le_bytes());
        b[24..32].copy_from_slice(&self.first_seq.to_le_bytes());
        b[32..40].copy_from_slice(&self.salt.to_le_bytes());
        b[40..48].copy_from_slice(&self.committed.to_le_bytes());
        let mut c = Crc32c::new();
        c.update(&b[0..60]);
        b[60..64].copy_from_slice(&c.finish().to_le_bytes());
        b
    }

    /// Parse and verify a header.
    pub fn decode(bytes: &[u8]) -> Result<Self, HeaderError> {
        let Some(b) = bytes.get(..FILE_HEADER_LEN as usize) else {
            return Err(HeaderError::Short);
        };
        if b.iter().all(|&x| x == 0) {
            return Err(HeaderError::Blank);
        }
        if b[0..8] != FILE_MAGIC {
            return Err(HeaderError::Magic);
        }
        let mut c = Crc32c::new();
        c.update(&b[0..60]);
        if c.finish() != le_u32(&b[60..64]) {
            return Err(HeaderError::Checksum);
        }
        let version = le_u16(&b[8..10]);
        if version != FORMAT_VERSION {
            return Err(HeaderError::Version(version));
        }
        if le_u16(&b[10..12]) != 0
            || u64::from(le_u32(&b[12..16])) != FILE_HEADER_LEN
            || b[48..60].iter().any(|&x| x != 0)
        {
            return Err(HeaderError::Layout);
        }
        Ok(Self {
            generation: le_u64(&b[16..24]),
            first_seq: le_u64(&b[24..32]),
            salt: le_u64(&b[32..40]),
            committed: le_u64(&b[40..48]),
        })
    }
}

/// A record as stored, before recovery checks its place in the sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawRecord {
    pub seq: u64,
    pub acked: u64,
    pub envelope: Envelope,
}

/// Why the bytes at an offset are not a valid record. Recovery reports the
/// reason for the first invalid record it met.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// Fewer bytes than a record header remain on the device.
    Short,
    /// Wrong magic (this includes the zeros of unused space).
    Magic,
    /// The payload length exceeds [`MAX_PAYLOAD`] or runs past the device.
    Length,
    /// Nonzero flags.
    Flags,
    /// The checksum does not match.
    Checksum,
    /// A structurally valid record whose sequence number is not the next one.
    Sequence,
    /// A structurally valid record whose acknowledged count is impossible:
    /// above its own sequence number, below the previous record's, or below
    /// the generation's first sequence number.
    Acknowledgement,
}

pub(crate) fn encode_record(key: &FileHeader, seq: u64, acked: u64, env: &Envelope) -> Vec<u8> {
    let n = env.payload.len() as u64;
    let size = record_size(n) as usize;
    let mut b = vec![0u8; size];
    b[0..4].copy_from_slice(&RECORD_MAGIC);
    b[4..8].copy_from_slice(&(n as u32).to_le_bytes());
    b[8..16].copy_from_slice(&seq.to_le_bytes());
    b[16..24].copy_from_slice(&acked.to_le_bytes());
    b[24..26].copy_from_slice(&env.version.to_le_bytes());
    b[32..32 + env.payload.len()].copy_from_slice(&env.payload);
    let crc = record_crc(key, &b);
    b[28..32].copy_from_slice(&crc.to_le_bytes());
    b
}

fn record_crc(key: &FileHeader, record: &[u8]) -> u32 {
    let mut c = Crc32c::new();
    c.update(&key.salt.to_le_bytes());
    c.update(&key.generation.to_le_bytes());
    c.update(&record[0..28]);
    c.update(&record[32..]);
    c.finish()
}

/// How many bytes [`decode_record`] looks at, given the bytes from the
/// record's start: the size the record claims, if they start with a header
/// that could be one, and a header's otherwise.
pub(crate) fn claimed_size(b: &[u8]) -> usize {
    let n = match b.get(..RECORD_HEADER_LEN as usize) {
        Some(h) if h[0..4] == RECORD_MAGIC => le_u32(&h[4..8]),
        _ => 0,
    };
    let n = if n > MAX_PAYLOAD { 0 } else { n };
    record_size(u64::from(n)) as usize
}

/// Decode the record at `off` in `buf`, which ends where the device does or
/// holds at least [`claimed_size`] bytes from `off`. Checks structure and
/// checksum only; the sequence is recovery's business.
pub(crate) fn decode_record(
    buf: &[u8],
    off: usize,
    key: &FileHeader,
) -> Result<(RawRecord, usize), Invalid> {
    let header_len = RECORD_HEADER_LEN as usize;
    let Some(h) = buf.get(off..off.saturating_add(header_len)) else {
        return Err(Invalid::Short);
    };
    if h[0..4] != RECORD_MAGIC {
        return Err(Invalid::Magic);
    }
    let n = le_u32(&h[4..8]);
    if n > MAX_PAYLOAD {
        return Err(Invalid::Length);
    }
    let size = record_size(u64::from(n)) as usize;
    let Some(rec) = buf.get(off..off.saturating_add(size)) else {
        return Err(Invalid::Length);
    };
    if le_u16(&h[26..28]) != 0 {
        return Err(Invalid::Flags);
    }
    if record_crc(key, rec) != le_u32(&h[28..32]) {
        return Err(Invalid::Checksum);
    }
    let payload = rec[header_len..header_len + n as usize].to_vec();
    Ok((
        RawRecord {
            seq: le_u64(&h[8..16]),
            acked: le_u64(&h[16..24]),
            envelope: Envelope {
                version: le_u16(&h[24..26]),
                payload,
            },
        },
        size,
    ))
}

fn le_u16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn le_u32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn le_u64(b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[0..8]);
    u64::from_le_bytes(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_sizes_are_aligned() {
        assert_eq!(record_size(0), 32);
        assert_eq!(record_size(1), 40);
        assert_eq!(record_size(8), 40);
        assert_eq!(record_size(9), 48);
    }

    fn key(generation: u64, salt: u64) -> FileHeader {
        FileHeader {
            generation,
            first_seq: 0,
            salt,
            committed: 0,
        }
    }

    #[test]
    fn header_round_trip_and_refusals() {
        let h = FileHeader {
            generation: 7,
            first_seq: 42,
            salt: 0xDEAD_BEEF_0123_4567,
            committed: 3,
        };
        let b = h.encode();
        assert_eq!(FileHeader::decode(&b), Ok(h));
        assert_eq!(FileHeader::decode(&b[..10]), Err(HeaderError::Short));
        assert_eq!(FileHeader::decode(&[0u8; 64]), Err(HeaderError::Blank));
        let mut bad = b;
        bad[20] ^= 1;
        assert_eq!(FileHeader::decode(&bad), Err(HeaderError::Checksum));
        let mut bad = b;
        bad[0] = b'X';
        assert_eq!(FileHeader::decode(&bad), Err(HeaderError::Magic));
    }

    #[test]
    fn record_round_trip_and_every_flipped_bit_is_refused() {
        let env = Envelope::new(3, b"hello".to_vec());
        let k = key(9, 77);
        let rec = encode_record(&k, 5, 4, &env);
        assert_eq!(rec.len() as u64, record_size(5));
        let (raw, size) = decode_record(&rec, 0, &k).expect("valid");
        assert_eq!(size, rec.len());
        assert_eq!(raw.seq, 5);
        assert_eq!(raw.acked, 4);
        assert_eq!(raw.envelope, env);
        // Another generation's or another salt's key never validates.
        assert_eq!(decode_record(&rec, 0, &key(8, 77)), Err(Invalid::Checksum));
        assert_eq!(decode_record(&rec, 0, &key(9, 78)), Err(Invalid::Checksum));
        for bit in 0..rec.len() * 8 {
            let mut c = rec.clone();
            c[bit / 8] ^= 1 << (bit % 8);
            assert!(
                decode_record(&c, 0, &k).is_err(),
                "flip of bit {bit} was accepted"
            );
        }
    }

    #[test]
    fn short_and_oversized_lengths_are_refused() {
        let k = key(1, 0);
        let rec = encode_record(&k, 0, 0, &Envelope::new(1, vec![1u8; 20]));
        assert_eq!(decode_record(&rec[..10], 0, &k), Err(Invalid::Short));
        assert_eq!(decode_record(&rec[..40], 0, &k), Err(Invalid::Length));
        let mut big = rec.clone();
        big[4..8].copy_from_slice(&(MAX_PAYLOAD + 1).to_le_bytes());
        assert_eq!(decode_record(&big, 0, &k), Err(Invalid::Length));
    }
}
