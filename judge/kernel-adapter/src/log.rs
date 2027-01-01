//! The judge's own reader of the kernel's log.
//!
//! It is written from the format the journal documents
//! (`crates/journal/src/format.rs`) and shares no code with it, so a kernel
//! that misreads its own log does not have the judge misread it too. A record
//! that does not read is an error, never the end of the log: the judge reads
//! only flushed bytes, and a flushed record is whole.

use serde_json::Value;

use crate::store::crc32c;

const FILE_HEADER: usize = 64;
const RECORD_HEADER: usize = 32;

/// One durable step.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The records written together, in the kernel's order.
    pub records: Vec<Value>,
}

/// How far the log of one generation has been read.
#[derive(Debug, Default)]
pub struct Log {
    header: Option<Header>,
    next: usize,
    seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    generation: u64,
    salt: u64,
}

impl Log {
    /// The store's generation, once its file has been read.
    pub fn generation(&self) -> Option<u64> {
        self.header.map(|h| h.generation)
    }

    /// The steps that have become durable since the last call. `bytes` are
    /// the durable bytes of the newest generation.
    pub fn read(&mut self, bytes: &[u8]) -> Result<Vec<Step>, String> {
        if bytes.len() < FILE_HEADER {
            return Ok(Vec::new());
        }
        if &bytes[0..8] != b"MZJOURNL" || u32_at(bytes, 60) != crc32c(&[&bytes[0..60]]) {
            return Err("the log's file header does not read".to_owned());
        }
        let header = Header {
            generation: u64_at(bytes, 16),
            salt: u64_at(bytes, 32),
        };
        match self.header {
            None => {
                self.header = Some(header);
                self.next = FILE_HEADER;
                self.seq = u64_at(bytes, 24);
            }
            Some(known) if known == header => {}
            Some(_) => return Err("the log was replaced by another".to_owned()),
        }
        let mut steps = Vec::new();
        while let Some(head) = bytes.get(self.next..self.next + RECORD_HEADER) {
            // The rest is the zeros the file was made with.
            if head.iter().all(|&b| b == 0) {
                break;
            }
            let (payload, size) = self.record(bytes, header)?;
            let step: Value = serde_json::from_slice(payload)
                .map_err(|e| format!("record {} of the log is not a step: {e}", self.seq))?;
            let records = step["records"].as_array().cloned();
            steps.push(Step {
                records: records
                    .ok_or_else(|| format!("record {} of the log has no records", self.seq))?,
            });
            self.next += size;
            self.seq += 1;
        }
        Ok(steps)
    }

    /// The payload of the record at the place reached, and its size.
    fn record<'a>(&self, bytes: &'a [u8], header: Header) -> Result<(&'a [u8], usize), String> {
        let rest = &bytes[self.next..];
        let len = u32_at(rest, 4) as usize;
        let size = RECORD_HEADER + len.next_multiple_of(8);
        let whole = rest.get(..size).filter(|whole| {
            let crc = crc32c(&[
                &header.salt.to_le_bytes(),
                &header.generation.to_le_bytes(),
                &whole[..28],
                &whole[RECORD_HEADER..],
            ]);
            whole[0..4] == *b"MZJR" && u64_at(whole, 8) == self.seq && u32_at(whole, 28) == crc
        });
        whole
            .map(|whole| (&whole[RECORD_HEADER..RECORD_HEADER + len], size))
            .ok_or_else(|| format!("record {} of the log does not read", self.seq))
    }
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(std::array::from_fn(|i| bytes[at + i]))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(std::array::from_fn(|i| bytes[at + i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: u64 = 7;

    fn file(payloads: &[&str]) -> Vec<u8> {
        let mut bytes = vec![0; FILE_HEADER];
        bytes[0..8].copy_from_slice(b"MZJOURNL");
        bytes[16..24].copy_from_slice(&3u64.to_le_bytes());
        bytes[24..32].copy_from_slice(&5u64.to_le_bytes());
        bytes[32..40].copy_from_slice(&SALT.to_le_bytes());
        let crc = crc32c(&[&bytes[0..60]]);
        bytes[60..64].copy_from_slice(&crc.to_le_bytes());
        for (seq, payload) in (5u64..).zip(payloads) {
            let mut record = vec![0; RECORD_HEADER];
            record[0..4].copy_from_slice(b"MZJR");
            record[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
            record[8..16].copy_from_slice(&seq.to_le_bytes());
            record.extend(payload.as_bytes());
            record.resize(record.len().next_multiple_of(8), 0);
            let crc = crc32c(&[
                &SALT.to_le_bytes(),
                &3u64.to_le_bytes(),
                &record[..28],
                &record[RECORD_HEADER..],
            ]);
            record[28..32].copy_from_slice(&crc.to_le_bytes());
            bytes.extend(record);
        }
        bytes.resize(bytes.len() + 100, 0);
        bytes
    }

    #[test]
    fn steps_are_read_once_and_in_order() {
        let (one, two) = (r#"{"records":[1]}"#, r#"{"records":[2,3]}"#);
        let mut log = Log::default();
        assert_eq!(log.read(&[]), Ok(Vec::new()));
        let records = |steps: Vec<Step>| -> Vec<Vec<Value>> {
            steps.into_iter().map(|s| s.records).collect()
        };
        let read = records(log.read(&file(&[one])).unwrap());
        assert_eq!(read, [[Value::from(1)]]);
        assert_eq!(log.generation(), Some(3));
        let read = records(log.read(&file(&[one, two])).unwrap());
        assert_eq!(read, [[Value::from(2), Value::from(3)]]);
    }

    #[test]
    fn a_damaged_record_is_an_error_and_not_the_end() {
        let good = file(&[r#"{"records":[1]}"#]);
        for at in [64, 64 + 9, 64 + 30, 64 + RECORD_HEADER] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(Log::default().read(&bad).is_err(), "byte {at}");
        }
        let mut bad = good;
        bad[33] ^= 1;
        assert!(Log::default().read(&bad).is_err(), "the salt");
    }
}
