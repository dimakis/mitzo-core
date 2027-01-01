//! The storage the kernel writes to, held by the judge.
//!
//! A device keeps what was written apart from what was flushed. Only flushed
//! bytes count as durable: the judge reads the log from them, and so a send
//! whose record was written and not yet flushed is a send nothing authorised.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// More than any kernel under test has a use for.
const MOST_BYTES: u64 = 1 << 28;

/// A directory of devices.
#[derive(Debug, Default)]
pub struct Store {
    names: BTreeMap<String, u64>,
    devices: BTreeMap<u64, Device>,
}

#[derive(Debug, Default)]
struct Device {
    written: Vec<u8>,
    durable: Vec<u8>,
    dirty: Option<(u64, u64)>,
    flushes: u64,
}

impl Store {
    /// The durable bytes of the newest generation's file, if there is one.
    /// Names sort by their generation (`gen-<20 digits>.log`).
    pub fn current(&self) -> Option<&[u8]> {
        let (_, device) = self
            .names
            .iter()
            .rfind(|(name, _)| name.ends_with(".log"))?;
        Some(&self.devices[device].durable)
    }

    /// Answer a storage ask, or `None` if the ask is for another port.
    pub fn answer(&mut self, port: &str, ask: &Value) -> Option<Result<Value, String>> {
        let answer = match port {
            "storage_list" => Ok(json!(self.names.keys().collect::<Vec<_>>())),
            "storage_create" => text(ask, "name").and_then(|name| self.create(name)),
            "storage_open" | "storage_open_read_only" => {
                text(ask, "name").and_then(|name| self.find(name))
            }
            "storage_rename" => text(ask, "from")
                .and_then(|from| Ok((from, text(ask, "to")?)))
                .and_then(|(from, to)| self.rename(from, to)),
            "storage_remove" => text(ask, "name").and_then(|name| {
                self.find(name)?;
                self.names.remove(name);
                Ok(Value::Null)
            }),
            "storage_sync" => Ok(Value::Null),
            "device_write" | "device_flush" | "device_read" | "device_length" => {
                number(ask, "device")
                    .and_then(|n| {
                        let device = self.devices.get_mut(&n);
                        device.ok_or_else(|| format!("there is no device {n}"))
                    })
                    .and_then(|device| device.answer(port, ask))
            }
            _ => return None,
        };
        // To the kernel a mistake of its own is a failed operation, as it
        // would be on a real disk.
        Some(Ok(match answer {
            Ok(value) => json!({ "ok": value }),
            Err(why) => json!({ "error": why }),
        }))
    }

    fn find(&self, name: &str) -> Result<Value, String> {
        self.names
            .get(name)
            .map(|device| json!(device))
            .ok_or_else(|| format!("there is no '{name}'"))
    }

    fn create(&mut self, name: &str) -> Result<Value, String> {
        if self.names.contains_key(name) {
            return Err(format!("'{name}' exists"));
        }
        let device = self.devices.len() as u64 + 1;
        self.devices.insert(device, Device::default());
        self.names.insert(name.to_owned(), device);
        Ok(json!(device))
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<Value, String> {
        if self.names.contains_key(to) {
            return Err(format!("'{to}' exists"));
        }
        let device = self
            .names
            .remove(from)
            .ok_or_else(|| format!("there is no '{from}'"))?;
        self.names.insert(to.to_owned(), device);
        Ok(Value::Null)
    }
}

impl Device {
    fn answer(&mut self, port: &str, ask: &Value) -> Result<Value, String> {
        match port {
            "device_write" => {
                let bytes = decode(&ask["bytes"])?;
                self.write(number(ask, "offset")?, &bytes)?;
                Ok(Value::Null)
            }
            "device_flush" => Ok(self.flush()),
            "device_read" => {
                let offset = number(ask, "offset")?.min(self.written.len() as u64) as usize;
                let len = number(ask, "len")?.min(self.written.len() as u64) as usize;
                let end = (offset + len).min(self.written.len());
                Ok(encode(&self.written[offset..end]))
            }
            _ => Ok(json!(self.written.len())),
        }
    }

    fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<(), String> {
        let end = offset
            .checked_add(bytes.len() as u64)
            .filter(|&end| end <= MOST_BYTES)
            .ok_or("the device is full")?;
        if bytes.is_empty() {
            return Ok(());
        }
        if self.written.len() < end as usize {
            self.written.resize(end as usize, 0);
        }
        self.written[offset as usize..end as usize].copy_from_slice(bytes);
        self.dirty = Some(
            self.dirty
                .map_or((offset, end), |(a, b)| (a.min(offset), b.max(end))),
        );
        Ok(())
    }

    fn flush(&mut self) -> Value {
        let dirty = self.dirty.take();
        let mut digest = 0;
        if let Some((from, to)) = dirty {
            let (from, to) = (from as usize, to as usize);
            self.durable.resize(self.written.len(), 0);
            self.durable[from..to].copy_from_slice(&self.written[from..to]);
            digest = crc32c(&[&self.durable[from..to]]);
        }
        self.flushes += 1;
        json!({ "flush_seq": self.flushes, "dirty": dirty, "digest": digest })
    }
}

fn text<'a>(ask: &'a Value, key: &str) -> Result<&'a str, String> {
    ask[key]
        .as_str()
        .ok_or_else(|| format!("the ask has no text '{key}'"))
}

fn number(ask: &Value, key: &str) -> Result<u64, String> {
    ask[key]
        .as_u64()
        .ok_or_else(|| format!("the ask has no number '{key}'"))
}

/// Bytes as the seam writes them: a length, and hex without the zeros the
/// bytes end in.
fn encode(bytes: &[u8]) -> Value {
    let used = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    let digit = |n: u8| char::from_digit(u32::from(n), 16).unwrap_or('?');
    let hex: String = bytes[..used]
        .iter()
        .flat_map(|b| [digit(b >> 4), digit(b & 15)])
        .collect();
    json!({ "len": bytes.len(), "hex": hex })
}

fn decode(bytes: &Value) -> Result<Vec<u8>, String> {
    let digit = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
            .ok_or("the bytes are not hex")
    };
    let len = number(bytes, "len")?;
    let (pairs, rest) = text(bytes, "hex")?.as_bytes().as_chunks::<2>();
    if len > MOST_BYTES || !rest.is_empty() || pairs.len() as u64 > len {
        return Err("the bytes do not fit their length".to_owned());
    }
    let mut out = pairs
        .iter()
        .map(|[high, low]| Ok(digit(*high)? << 4 | digit(*low)?))
        .collect::<Result<Vec<u8>, String>>()?;
    out.resize(len as usize, 0);
    Ok(out)
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0x82F6_3B78
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// CRC-32C of `parts`, one after the other.
pub(crate) fn crc32c(parts: &[&[u8]]) -> u32 {
    !parts
        .iter()
        .copied()
        .flatten()
        .fold(!0, |c, &b| CRC_TABLE[usize::from(c as u8 ^ b)] ^ (c >> 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(store: &mut Store, ask: Value) -> Value {
        let port = ask["port"].as_str().expect("a port").to_owned();
        let answer = store.answer(&port, &ask).expect("a storage ask");
        answer.expect("an answer")["ok"].clone()
    }

    #[test]
    fn the_checksum_is_crc32c() {
        // The check value of CRC-32C, in one part and in two.
        assert_eq!(crc32c(&[b"123456789"]), 0xE306_9283);
        assert_eq!(crc32c(&[b"1234", b"56789"]), 0xE306_9283);
    }

    #[test]
    fn what_is_written_is_durable_only_once_flushed() {
        let mut store = Store::default();
        let device = ok(
            &mut store,
            json!({ "port": "storage_create", "name": "gen-1.log" }),
        );
        ok(
            &mut store,
            json!({ "port": "device_write", "device": device, "offset": 1,
                "bytes": { "len": 3, "hex": "ab" } }),
        );
        assert_eq!(store.current(), Some(&[][..]));
        let read = ok(
            &mut store,
            json!({ "port": "device_read", "device": device, "offset": 0, "len": 99 }),
        );
        assert_eq!(read, json!({ "len": 4, "hex": "00ab" }));
        let stamp = ok(
            &mut store,
            json!({ "port": "device_flush", "device": device }),
        );
        assert_eq!(stamp["dirty"], json!([1, 4]));
        assert_eq!(stamp["digest"], json!(crc32c(&[&[0xab, 0, 0]])));
        assert_eq!(store.current(), Some(&[0, 0xab, 0, 0][..]));
    }

    #[test]
    fn a_rename_keeps_the_device_and_replaces_nothing() {
        let mut store = Store::default();
        let device = ok(
            &mut store,
            json!({ "port": "storage_create", "name": "gen-1.tmp" }),
        );
        assert_eq!(store.current(), None);
        ok(
            &mut store,
            json!({ "port": "storage_rename", "from": "gen-1.tmp", "to": "gen-1.log" }),
        );
        let opened = ok(
            &mut store,
            json!({ "port": "storage_open", "name": "gen-1.log" }),
        );
        assert_eq!(opened, device);
        ok(
            &mut store,
            json!({ "port": "storage_create", "name": "gen-2.tmp" }),
        );
        let refused = store.answer(
            "storage_rename",
            &json!({ "from": "gen-2.tmp", "to": "gen-1.log" }),
        );
        assert!(refused.unwrap().unwrap().get("error").is_some());
    }
}
