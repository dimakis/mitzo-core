//! Clearing the memory a request was read into (kernel note revision 24,
//! section 4.3, rule `ENROL-key`): an API key passes through this
//! connection, and the buffers that held it are cleared when the call is
//! answered or its connection is lost.
//!
//! The server cannot tell which bytes are a key's before it has read them,
//! so it reads every line this way. What is left out: the JSON reader's own
//! scratch space, which it uses for a string with an escape in it and for a
//! line that is not JSON. No API key is written with an escape by a client
//! that has no reason to add one.

use std::io::{self, BufRead, Read};
use std::ops::{Deref, DerefMut};

use serde_json::Value;
use zeroize::{Zeroize, Zeroizing};

/// A JSON value whose strings are cleared when it is dropped.
pub(crate) struct Wiped(Value);

impl Wiped {
    pub(crate) fn new(v: Value) -> Self {
        Self(v)
    }

    /// The value, to be cleared by whoever takes it.
    pub(crate) fn take(mut self) -> Value {
        std::mem::take(&mut self.0)
    }
}

impl Deref for Wiped {
    type Target = Value;

    fn deref(&self) -> &Value {
        &self.0
    }
}

impl DerefMut for Wiped {
    fn deref_mut(&mut self) -> &mut Value {
        &mut self.0
    }
}

impl Drop for Wiped {
    fn drop(&mut self) {
        clear(&mut self.0);
    }
}

fn clear(v: &mut Value) {
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(clear),
        Value::Object(o) => {
            for (mut k, mut v) in std::mem::take(o) {
                k.zeroize();
                clear(&mut v);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Appends to a buffer that is cleared when dropped. A buffer that has to
/// grow is copied to a new one and cleared, where `Vec` would leave the old
/// one's bytes behind.
pub(crate) fn append(out: &mut Zeroizing<Vec<u8>>, more: &[u8]) {
    let len = out.len() + more.len();
    if len > out.capacity() {
        let mut grown = Zeroizing::new(Vec::with_capacity(len.max(out.capacity() * 2)));
        grown.extend_from_slice(out);
        *out = grown;
    }
    out.extend_from_slice(more);
}

/// A buffered reader that clears what was taken from it, and the rest when
/// it is dropped.
pub(crate) struct WipingReader<R> {
    inner: R,
    buf: Zeroizing<Vec<u8>>,
    /// What was read and not yet taken: `buf[from..to]`.
    from: usize,
    to: usize,
}

impl<R: Read> WipingReader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Zeroizing::new(vec![0; 8 * 1024]),
            from: 0,
            to: 0,
        }
    }
}

impl<R: Read> Read for WipingReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let have = self.fill_buf()?;
        let n = have.len().min(out.len());
        out[..n].copy_from_slice(&have[..n]);
        self.consume(n);
        Ok(n)
    }
}

impl<R: Read> BufRead for WipingReader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.from == self.to {
            (self.from, self.to) = (0, 0);
            self.to = self.inner.read(&mut self.buf)?;
        }
        Ok(&self.buf[self.from..self.to])
    }

    fn consume(&mut self, n: usize) {
        let to = (self.from + n).min(self.to);
        self.buf[self.from..to].zeroize();
        self.from = to;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_reader_keeps_nothing_that_was_taken() {
        let mut r = WipingReader::new(&b"one key and more"[..]);
        assert_eq!(r.fill_buf().unwrap(), b"one key and more");
        r.consume(7);
        assert_eq!(&r.buf[..7], [0; 7]);
        assert_eq!(r.fill_buf().unwrap(), b" and more");
        r.consume(9);
        assert!(r.buf.iter().all(|&b| b == 0));
        assert_eq!(r.fill_buf().unwrap(), b"");
    }

    #[test]
    fn a_reader_reads_past_its_own_size() {
        let long: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        let mut out = Vec::new();
        WipingReader::new(&long[..]).read_to_end(&mut out).unwrap();
        assert_eq!(out, long);
    }

    #[test]
    fn a_buffer_grows_and_keeps_its_bytes() {
        let mut out = Zeroizing::new(Vec::new());
        let mut whole = Vec::new();
        for i in 0..200u8 {
            append(&mut out, &[i; 37]);
            whole.extend_from_slice(&[i; 37]);
        }
        assert_eq!(*out, whole);
    }

    #[test]
    fn a_value_is_cleared_at_any_depth() {
        let mut v = json!({"a": ["key", {"b": "key", "key": 1}], "c": "key"});
        clear(&mut v);
        assert_eq!(v, json!({}));
        let mut v = json!(["key", 1, null]);
        clear(&mut v);
        assert_eq!(v, json!(["", 1, null]));
    }
}
