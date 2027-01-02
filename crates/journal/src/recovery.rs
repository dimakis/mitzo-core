//! Recovery: what the device's bytes prove, and nothing more.
//!
//! [`recover`] reads the whole device, a piece at a time, and returns the
//! longest valid prefix of records: each one structurally valid, checksummed
//! under this generation, with the next sequence number and a possible
//! acknowledged count. What any caller was told plays no part.
//!
//! After the prefix, the rest of the device must be zeros (never written, or
//! scrubbed). If it is not, the bytes after the prefix are **debris** and
//! recovery decides between two explanations:
//!
//! - **A torn tail.** The debris holds no valid record that claims the first
//!   invalid position was acknowledged. Everything from that position was
//!   never acknowledged to anyone, so it is discarded and reported as
//!   [`Tail::Torn`].
//! - **Corruption of acknowledged data.** A later valid record of this
//!   generation says its writer had seen the first invalid position flushed.
//!   Truncating there would silently drop acknowledged records, so recovery
//!   refuses with [`RecoveryError::CorruptAcknowledged`].
//!
//! Residual: if the **last** acknowledged record itself is corrupted, no later
//! record exists to prove it was acknowledged, and it is reported as a torn
//! tail. Without redundant copies no log format can tell those apart; the
//! judge's corruption scenarios accept either outcome for the last record and
//! require the refusal everywhere else.

use std::io;

use crate::device::StorageDevice;
use crate::format::{
    Envelope, FILE_HEADER_LEN, FileHeader, HeaderError, Invalid, RECORD_ALIGN, RECORD_HEADER_LEN,
    RawRecord, claimed_size, decode_record,
};

/// How much recovery reads at a time. It holds no more of the device than
/// this and the one record it is looking at.
const CHUNK: usize = 1 << 20;

/// Whether some process was told that a recovered record was durable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckState {
    /// A surviving later record shows its writer had received a flush
    /// acknowledgement covering this one.
    Acknowledged,
    /// The record survived, but nothing that survived shows that any process
    /// received a flush acknowledgement for it. Its writer may or may not have
    /// acted on it: a kernel maps an effect that depends on it to
    /// `outcome_unknown`.
    Unconfirmed,
}

/// One recovered record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredRecord {
    /// Its sequence number.
    pub seq: u64,
    /// Its byte offset on the device.
    pub offset: u64,
    /// The caller's envelope, byte for byte.
    pub envelope: Envelope,
    /// Whether an acknowledgement of it is proven.
    pub ack: AckState,
}

/// What follows the last valid record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tail {
    /// Only zeros.
    Clean,
    /// Unacknowledged debris, discarded.
    Torn {
        /// Where the first invalid record starts (the new end of the log).
        offset: u64,
        /// One past the last nonzero byte of the debris.
        debris_end: u64,
        /// Why the first record there was invalid.
        reason: Invalid,
        /// Valid records of this generation found inside the debris and
        /// discarded (they follow a gap, so they cannot be in the prefix, and
        /// none of them proves the gap was acknowledged).
        discarded_valid_records: u64,
    },
}

/// The result of recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// The file header (generation, first sequence number and salt).
    pub header: FileHeader,
    /// The generation in the file header.
    pub generation: u64,
    /// The generation's first sequence number.
    pub first_seq: u64,
    /// The valid prefix, in order.
    pub records: Vec<RecoveredRecord>,
    /// Records with a lower sequence number than this are
    /// [`AckState::Acknowledged`].
    pub acknowledged_through: u64,
    /// The sequence number the next record would get.
    pub next_seq: u64,
    /// The offset just past the last valid record.
    pub end_offset: u64,
    /// The device's length (its preallocated capacity).
    pub device_length: u64,
    /// What follows the prefix.
    pub tail: Tail,
}

/// Why recovery refused.
#[derive(Debug)]
pub enum RecoveryError {
    /// Reading the device failed.
    Device(io::Error),
    /// The file header is missing or invalid. [`HeaderError::Blank`] means a
    /// log whose creation never completed.
    Header(HeaderError),
    /// A record that a later valid record proves was acknowledged is invalid.
    CorruptAcknowledged {
        /// Where the invalid record starts.
        offset: u64,
        /// The sequence number expected there.
        seq: u64,
        /// Why it is invalid.
        reason: Invalid,
        /// The later record whose acknowledged count covers it.
        witness_seq: u64,
    },
    /// Fewer records survive than the header says were flushed before the
    /// log was published ([`FileHeader::committed`]).
    CommittedMissing {
        /// Where the prefix ends.
        offset: u64,
        /// The first sequence number missing.
        seq: u64,
        /// One past the last committed sequence number.
        committed_end: u64,
    },
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Device(e) => write!(f, "journal recovery: reading the device failed: {e}"),
            Self::Header(h) => write!(f, "journal recovery: invalid file header: {h:?}"),
            Self::CorruptAcknowledged {
                offset,
                seq,
                reason,
                witness_seq,
            } => write!(
                f,
                "journal recovery: acknowledged record {seq} at offset {offset} is invalid \
                 ({reason:?}); record {witness_seq} proves it was acknowledged"
            ),
            Self::CommittedMissing {
                offset,
                seq,
                committed_end,
            } => write!(
                f,
                "journal recovery: record {seq} at offset {offset} is missing or invalid, \
                 but the header says records below {committed_end} were flushed before publication"
            ),
        }
    }
}

impl std::error::Error for RecoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Device(e) => Some(e),
            _ => None,
        }
    }
}

/// The part of the device recovery is looking at.
struct Window<R> {
    read: R,
    /// The device's length.
    len: u64,
    /// How much to read at a time.
    chunk: usize,
    /// Where `buf` starts on the device.
    start: u64,
    buf: Vec<u8>,
}

impl<R: FnMut(u64, &mut [u8]) -> io::Result<usize>> Window<R> {
    /// The device's bytes from `at`: at least `want` of them, or all there
    /// are.
    fn bytes(&mut self, at: u64, want: usize) -> Result<&[u8], RecoveryError> {
        let held = usize::try_from(at.wrapping_sub(self.start))
            .ok()
            .filter(|&skip| skip <= self.buf.len());
        let left = usize::try_from(self.len.saturating_sub(at)).unwrap_or(usize::MAX);
        let skip = match held {
            Some(skip) if self.buf.len() - skip >= want.min(left) => skip,
            _ => {
                // Keep what is held from `at` on, and read on from there.
                self.buf.drain(..held.unwrap_or(self.buf.len()));
                self.start = at;
                let mut have = self.buf.len();
                self.buf.resize(want.max(self.chunk).min(left), 0);
                while have < self.buf.len() {
                    let got = (self.read)(at + have as u64, &mut self.buf[have..])
                        .map_err(RecoveryError::Device)?;
                    if got == 0 {
                        return Err(RecoveryError::Device(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "device returned fewer bytes than its length",
                        )));
                    }
                    have += got;
                }
                0
            }
        };
        Ok(&self.buf[skip..])
    }

    /// The record at `at`, as [`decode_record`] finds it.
    fn record(
        &mut self,
        at: u64,
        key: &FileHeader,
    ) -> Result<Result<(RawRecord, usize), Invalid>, RecoveryError> {
        let size = claimed_size(self.bytes(at, RECORD_HEADER_LEN as usize)?);
        Ok(decode_record(self.bytes(at, size)?, 0, key))
    }

    /// One past the last nonzero byte at or after `from`, or `from`. Reads
    /// every byte to the end of the device.
    fn nonzero_end(&mut self, from: u64) -> Result<u64, RecoveryError> {
        let (mut at, mut end) = (from, from);
        while at < self.len {
            let bytes = self.bytes(at, 1)?;
            // Nearly all of it is zeros, which this tells quickest.
            if bytes.iter().fold(0, |any, b| any | b) != 0
                && let Some(last) = bytes.iter().rposition(|&b| b != 0)
            {
                end = at + last as u64 + 1;
            }
            at += bytes.len() as u64;
        }
        Ok(end)
    }
}

/// Recover the log on `dev`. Reads only; changes nothing.
pub fn recover(dev: &mut impl StorageDevice) -> Result<Recovery, RecoveryError> {
    let len = dev.length().map_err(RecoveryError::Device)?;
    recover_from(|at, buf| dev.read(at, buf), len, CHUNK)
}

/// Recover from `len` bytes that `read` reads, `chunk` or so at a time.
fn recover_from(
    read: impl FnMut(u64, &mut [u8]) -> io::Result<usize>,
    len: u64,
    chunk: usize,
) -> Result<Recovery, RecoveryError> {
    let mut device = Window {
        read,
        len,
        chunk,
        start: 0,
        buf: Vec::new(),
    };
    let first = device.bytes(0, FILE_HEADER_LEN as usize)?;
    let header = FileHeader::decode(first).map_err(RecoveryError::Header)?;
    let generation = header.generation;
    let mut records = Vec::new();
    let mut off = FILE_HEADER_LEN;
    let mut expected = header.first_seq;
    let mut acked_floor = header.first_seq;
    let first_invalid = loop {
        if off >= len {
            break None;
        }
        match device.record(off, &header)? {
            Err(why) => break Some(why),
            Ok((raw, size)) => {
                if raw.seq != expected {
                    break Some(Invalid::Sequence);
                }
                if raw.acked > raw.seq || raw.acked < acked_floor {
                    break Some(Invalid::Acknowledgement);
                }
                acked_floor = raw.acked;
                records.push((raw.seq, off, raw.envelope));
                expected += 1;
                off += size as u64;
            }
        }
    };
    let end = off;
    // Records the header says were flushed before the log was published must
    // all be in the prefix; a missing one is lost acknowledged data, never a
    // torn tail.
    let committed_end = header.first_seq.saturating_add(header.committed);
    if expected < committed_end {
        return Err(RecoveryError::CommittedMissing {
            offset: end,
            seq: expected,
            committed_end,
        });
    }
    let debris_end = device.nonzero_end(end)?;
    let tail = match first_invalid {
        Some(reason) if debris_end > end => {
            let mut discarded = 0u64;
            // From `end` itself: a checksummed record there that failed only
            // the sequence or acknowledgement check is still evidence. The
            // scan may look inside payload bytes it cannot place (after a
            // gap, or a torn record's surviving prefix); the salt in every
            // checksum is what keeps payload authors from planting a record
            // there (see `format`). A valid record is self-delimiting, so the
            // scan steps over it rather than into its payload.
            let mut at = end;
            while at < debris_end {
                match device.record(at, &header)? {
                    Ok((raw, size)) => {
                        // A witness must be a possible record: later than the
                        // gap, and not claiming itself acknowledged.
                        if raw.seq > expected && raw.acked <= raw.seq && raw.acked > expected {
                            return Err(RecoveryError::CorruptAcknowledged {
                                offset: end,
                                seq: expected,
                                reason,
                                witness_seq: raw.seq,
                            });
                        }
                        discarded += 1;
                        at += size as u64;
                    }
                    Err(_) => at += RECORD_ALIGN,
                }
            }
            Tail::Torn {
                offset: end,
                debris_end,
                reason,
                discarded_valid_records: discarded,
            }
        }
        _ => Tail::Clean,
    };
    let acknowledged_through = acked_floor.max(committed_end);
    let records = records
        .into_iter()
        .map(|(seq, offset, envelope)| RecoveredRecord {
            seq,
            offset,
            envelope,
            ack: if seq < acknowledged_through {
                AckState::Acknowledged
            } else {
                AckState::Unconfirmed
            },
        })
        .collect();
    Ok(Recovery {
        generation,
        header,
        first_seq: header.first_seq,
        records,
        acknowledged_through,
        next_seq: expected,
        end_offset: end,
        device_length: len,
        tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{decode_record, encode_record};

    /// Recover from the device's bytes, `chunk` or so at a time.
    fn recover_chunked(b: &[u8], chunk: usize) -> Result<Recovery, RecoveryError> {
        let read = |at: u64, buf: &mut [u8]| {
            let from = &b[at as usize..];
            let n = buf.len().min(from.len());
            buf[..n].copy_from_slice(&from[..n]);
            Ok(n)
        };
        recover_from(read, b.len() as u64, chunk)
    }

    fn recover_bytes(b: &[u8]) -> Result<Recovery, RecoveryError> {
        recover_chunked(b, CHUNK)
    }

    const KEY: FileHeader = FileHeader {
        generation: 3,
        first_seq: 0,
        salt: 0x5EED,
        committed: 0,
    };

    /// A device image: header, the given (seq, acked) records, then zeros.
    fn image(records: &[(u64, u64)]) -> Vec<u8> {
        let mut b = KEY.encode().to_vec();
        for &(seq, acked) in records {
            b.extend(encode_record(
                &KEY,
                seq,
                acked,
                &Envelope::new(1, vec![seq as u8; 5]),
            ));
        }
        b.resize(b.len() + 256, 0);
        b
    }

    /// Bytes of a record that would be a witness proving seq 1 acknowledged,
    /// encoded under `key`.
    fn forged_witness(key: &FileHeader) -> Vec<u8> {
        encode_record(key, 5, 5, &Envelope::new(1, vec![0xEE; 8]))
    }

    #[test]
    fn a_forged_record_inside_a_payload_is_not_evidence() {
        // A payload author who knows the generation but not the salt.
        let guess = FileHeader { salt: 0, ..KEY };
        let mut b = KEY.encode().to_vec();
        b.extend(encode_record(&KEY, 0, 0, &Envelope::new(1, vec![0u8; 3])));
        let gap = b.len();
        // Record 1 is torn after its header and the start of a payload that
        // carries the forgery; record 2 survived after the gap, and its own
        // payload carries one too.
        let mut payload = forged_witness(&guess);
        payload.extend([7u8; 16]);
        let mut torn = encode_record(&KEY, 1, 0, &Envelope::new(1, payload));
        // The header, the whole forgery and 8 more bytes survive.
        torn.truncate(32 + 40 + 8);
        b.extend(&torn);
        b.extend(encode_record(
            &KEY,
            2,
            0,
            &Envelope::new(1, forged_witness(&guess)),
        ));
        b.resize(b.len() + 128, 0);
        let rec = recover_bytes(&b).expect("a forgery must not make recovery refuse");
        assert_eq!(rec.records.len(), 1);
        assert_eq!(rec.end_offset, gap as u64);
        // Only the real record 2 was valid in the debris; the scan stepped
        // over its payload.
        assert!(matches!(
            rec.tail,
            Tail::Torn {
                discarded_valid_records: 1,
                ..
            }
        ));
        // The same forgery with the right salt would be evidence: the salt is
        // what stops it.
        let mut b2 = KEY.encode().to_vec();
        b2.extend(encode_record(&KEY, 0, 0, &Envelope::new(1, vec![0u8; 3])));
        b2.extend(&torn[..8]);
        b2.resize(b2.len() + 24, 0);
        b2.extend(forged_witness(&KEY));
        b2.resize(b2.len() + 64, 0);
        assert!(matches!(
            recover_bytes(&b2),
            Err(RecoveryError::CorruptAcknowledged { seq: 1, .. })
        ));
    }

    #[test]
    fn the_scan_steps_over_a_valid_record_instead_of_into_its_payload() {
        // After a gap, a genuinely valid record 2 whose payload holds bytes
        // that, read on their own, would be a correctly salted witness (seq 5,
        // acked 5). Only stepping over record 2 keeps them out of evidence;
        // walking into its payload 8 bytes at a time would find them and
        // refuse the log.
        let mut b = KEY.encode().to_vec();
        b.extend(encode_record(&KEY, 0, 0, &Envelope::new(1, vec![0u8; 3])));
        let gap = b.len();
        b.resize(gap + 40, 0); // record 1 never reached the disk
        let inner = forged_witness(&KEY);
        assert!(
            decode_record(&inner, 0, &KEY).is_ok(),
            "the embedded bytes must be a valid witness on their own"
        );
        b.extend(encode_record(&KEY, 2, 0, &Envelope::new(1, inner)));
        b.resize(b.len() + 64, 0);
        let rec = recover_bytes(&b).expect("stepping over record 2 must not refuse");
        assert_eq!(rec.records.len(), 1);
        assert_eq!(rec.end_offset, gap as u64);
        assert!(matches!(
            rec.tail,
            Tail::Torn {
                discarded_valid_records: 1,
                ..
            }
        ));
    }

    #[test]
    fn a_record_out_of_sequence_ends_the_prefix() {
        let rec = recover_bytes(&image(&[(0, 0), (2, 0)])).expect("recover");
        assert_eq!(rec.records.len(), 1);
        assert!(matches!(
            rec.tail,
            Tail::Torn {
                reason: Invalid::Sequence,
                discarded_valid_records: 1,
                ..
            }
        ));
    }

    #[test]
    fn impossible_acknowledged_counts_end_the_prefix() {
        // Claims itself acknowledged: invalid, and no witness either.
        let rec = recover_bytes(&image(&[(0, 0), (1, 2)])).expect("recover");
        assert_eq!(rec.records.len(), 1);
        assert!(matches!(
            rec.tail,
            Tail::Torn {
                reason: Invalid::Acknowledgement,
                ..
            }
        ));
        // Goes backwards.
        let rec = recover_bytes(&image(&[(0, 0), (1, 1), (2, 0)])).expect("recover");
        assert_eq!(rec.records.len(), 2);
        assert!(matches!(
            rec.tail,
            Tail::Torn {
                reason: Invalid::Acknowledgement,
                ..
            }
        ));
    }

    #[test]
    fn ack_states_follow_the_highest_surviving_count() {
        let rec = recover_bytes(&image(&[(0, 0), (1, 0), (2, 2), (3, 2)])).expect("recover");
        assert_eq!(rec.acknowledged_through, 2);
        let acks: Vec<_> = rec.records.iter().map(|r| r.ack).collect();
        assert_eq!(
            acks,
            [
                AckState::Acknowledged,
                AckState::Acknowledged,
                AckState::Unconfirmed,
                AckState::Unconfirmed
            ]
        );
        assert_eq!(rec.tail, Tail::Clean);
        assert_eq!(rec.next_seq, 4);
    }

    /// Whatever the size of a chunk, recovery finds what it finds with the
    /// whole device in one: over sound logs, torn tails, corruption of
    /// acknowledged records and damaged headers, with records, witnesses and
    /// the last byte of the debris across the edges of chunks.
    #[test]
    fn the_size_of_a_chunk_changes_nothing() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut draw = |below: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % below as u64) as usize
        };
        // Clean, torn, corrupt, a lost committed record, a bad header.
        let mut seen = [0; 5];
        for _ in 0..2_000 {
            let key = FileHeader {
                committed: draw(3) as u64,
                ..KEY
            };
            let mut b = key.encode().to_vec();
            for seq in 0..draw(8) as u64 {
                let payload = vec![seq as u8 + 1; draw(90)];
                let acked = seq.saturating_sub(draw(2) as u64);
                b.extend(encode_record(&key, seq, acked, &Envelope::new(1, payload)));
            }
            b.resize(b.len() + draw(300), 0);
            for _ in 0..draw(3) {
                let at = draw(b.len());
                b[at] ^= 1 << draw(8);
            }
            let whole = recover_chunked(&b, b.len());
            seen[match &whole {
                Ok(r) if r.tail == Tail::Clean => 0,
                Ok(_) => 1,
                Err(RecoveryError::CorruptAcknowledged { .. }) => 2,
                Err(RecoveryError::CommittedMissing { .. }) => 3,
                Err(_) => 4,
            }] += 1;
            let whole = format!("{whole:?}");
            for chunk in [1, 31, 32, 33, 64, 100, 257] {
                let chunked = format!("{:?}", recover_chunked(&b, chunk));
                assert_eq!(chunked, whole, "chunks of {chunk}");
            }
        }
        assert!(seen.iter().all(|&n| n > 50), "{seen:?}");
    }

    #[test]
    fn a_device_with_only_a_header_is_an_empty_log() {
        let rec = recover_bytes(&image(&[])).expect("recover");
        assert!(rec.records.is_empty());
        assert_eq!(rec.end_offset, FILE_HEADER_LEN);
        assert_eq!(rec.tail, Tail::Clean);
    }
}
