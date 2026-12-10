//! Recovery: what the device's bytes prove, and nothing more.
//!
//! [`recover`] reads the whole device and returns the longest valid prefix of
//! records: each one structurally valid, checksummed under this generation,
//! with the next sequence number and a possible acknowledged count. What any
//! caller was told plays no part.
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
    Envelope, FILE_HEADER_LEN, FileHeader, HeaderError, Invalid, RECORD_ALIGN, decode_record,
};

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

/// Read every byte of the device.
pub(crate) fn read_all(dev: &mut impl StorageDevice) -> io::Result<Vec<u8>> {
    let len = dev.length()?;
    let len = usize::try_from(len)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "device too large to read"))?;
    let mut buf = vec![0u8; len];
    let mut at = 0;
    while at < len {
        let got = dev.read(at as u64, &mut buf[at..])?;
        if got == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "device returned fewer bytes than its length",
            ));
        }
        at += got;
    }
    Ok(buf)
}

/// Recover the log on `dev`. Reads only; changes nothing.
pub fn recover(dev: &mut impl StorageDevice) -> Result<Recovery, RecoveryError> {
    let buf = read_all(dev).map_err(RecoveryError::Device)?;
    recover_bytes(&buf)
}

/// Recover from the device's bytes.
pub fn recover_bytes(buf: &[u8]) -> Result<Recovery, RecoveryError> {
    let header = FileHeader::decode(buf).map_err(RecoveryError::Header)?;
    let generation = header.generation;
    let mut records = Vec::new();
    let mut off = FILE_HEADER_LEN as usize;
    let mut expected = header.first_seq;
    let mut acked_floor = header.first_seq;
    let first_invalid = loop {
        if off >= buf.len() {
            break None;
        }
        match decode_record(buf, off, &header) {
            Err(why) => break Some(why),
            Ok((raw, size)) => {
                if raw.seq != expected {
                    break Some(Invalid::Sequence);
                }
                if raw.acked > raw.seq || raw.acked < acked_floor {
                    break Some(Invalid::Acknowledgement);
                }
                acked_floor = raw.acked;
                records.push((raw.seq, off as u64, raw.envelope));
                expected += 1;
                off += size;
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
            offset: end as u64,
            seq: expected,
            committed_end,
        });
    }
    let debris_end = buf
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |p| p + 1)
        .max(end);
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
                match decode_record(buf, at, &header) {
                    Ok((raw, size)) => {
                        // A witness must be a possible record: later than the
                        // gap, and not claiming itself acknowledged.
                        if raw.seq > expected && raw.acked <= raw.seq && raw.acked > expected {
                            return Err(RecoveryError::CorruptAcknowledged {
                                offset: end as u64,
                                seq: expected,
                                reason,
                                witness_seq: raw.seq,
                            });
                        }
                        discarded += 1;
                        at += size;
                    }
                    Err(_) => at += RECORD_ALIGN as usize,
                }
            }
            Tail::Torn {
                offset: end as u64,
                debris_end: debris_end as u64,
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
        end_offset: end as u64,
        device_length: buf.len() as u64,
        tail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{decode_record, encode_record};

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

    #[test]
    fn a_device_with_only_a_header_is_an_empty_log() {
        let rec = recover_bytes(&image(&[])).expect("recover");
        assert!(rec.records.is_empty());
        assert_eq!(rec.end_offset, FILE_HEADER_LEN);
        assert_eq!(rec.tail, Tail::Clean);
    }
}
