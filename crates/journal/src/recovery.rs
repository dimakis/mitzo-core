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
        match decode_record(buf, off, generation) {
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
    let debris_end = buf
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |p| p + 1)
        .max(end);
    let tail = match first_invalid {
        Some(reason) if debris_end > end => {
            let mut discarded = 0u64;
            // From `end` itself: a checksummed record there that failed only
            // the sequence or acknowledgement check is still evidence.
            let mut at = end;
            while at < debris_end {
                if let Ok((raw, _)) = decode_record(buf, at, generation) {
                    if raw.acked > expected {
                        return Err(RecoveryError::CorruptAcknowledged {
                            offset: end as u64,
                            seq: expected,
                            reason,
                            witness_seq: raw.seq,
                        });
                    }
                    discarded += 1;
                }
                at += RECORD_ALIGN as usize;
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
    let acknowledged_through = acked_floor;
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
    use crate::format::encode_record;

    const GEN: u64 = 3;

    /// A device image: header, the given (seq, acked) records, then zeros.
    fn image(records: &[(u64, u64)]) -> Vec<u8> {
        let mut b = FileHeader {
            generation: GEN,
            first_seq: 0,
        }
        .encode()
        .to_vec();
        for &(seq, acked) in records {
            b.extend(encode_record(
                GEN,
                seq,
                acked,
                &Envelope::new(1, vec![seq as u8; 5]),
            ));
        }
        b.resize(b.len() + 256, 0);
        b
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
        // Claims itself acknowledged.
        let rec = recover_bytes(&image(&[(0, 0), (1, 2)]));
        assert!(matches!(
            rec,
            Err(RecoveryError::CorruptAcknowledged { seq: 1, .. })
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
