//! Framing: one JSON-RPC message per line. A line is UTF-8 JSON with no
//! newline inside it, ended by `\n`. A line longer than the bound ends the
//! connection: it cannot be answered, because its request ID cannot be
//! trusted to be read.

use std::io::{self, BufRead, Write};

use serde::Serialize;
use zeroize::Zeroizing;

use crate::wipe;

/// What reading a line gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// A complete line, without its `\n`. It is cleared when dropped: it may
    /// be the one that carries a key.
    Line(Zeroizing<Vec<u8>>),
    /// The peer closed the connection cleanly between lines.
    Closed,
    /// The line passed the bound. The rest of the connection cannot be
    /// framed, so it must be closed.
    TooLong,
}

/// Reads one line of at most `max` bytes, not counting the `\n`. A final
/// line with no `\n` before the close is an incomplete message and is
/// reported as an error.
pub fn read_line(r: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut out = Zeroizing::new(Vec::new());
    loop {
        let buf = match r.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buf.is_empty() {
            if out.is_empty() {
                return Ok(Line::Closed);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the connection closed inside a message",
            ));
        }
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            if out.len() + i > max {
                return Ok(Line::TooLong);
            }
            wipe::append(&mut out, &buf[..i]);
            r.consume(i + 1);
            return Ok(Line::Line(out));
        }
        let n = buf.len();
        if out.len() + n > max {
            return Ok(Line::TooLong);
        }
        wipe::append(&mut out, buf);
        r.consume(n);
    }
}

/// Writes one message as one line and flushes it.
pub fn write_line(w: &mut impl Write, value: &serde_json::Value) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    // serde_json never writes a raw newline: newlines in strings are escaped.
    bytes.push(b'\n');
    w.write_all(&bytes)?;
    w.flush()
}

/// As [`write_line`], for a message that holds a key: the one buffer it is
/// written from is cleared. It is measured first, so that the buffer never
/// grows and leaves a copy behind.
pub(crate) fn write_secret_line(w: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut len = Count(0);
    serde_json::to_writer(&mut len, message)?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(len.0 + 1));
    serde_json::to_writer(&mut *bytes, message)?;
    bytes.push(b'\n');
    w.write_all(&bytes)?;
    w.flush()
}

/// Counts what is written to it.
struct Count(usize);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 += b.len();
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn lines_and_bounds() {
        let mut r = Cursor::new(b"{}\n{\"a\":1}\n".to_vec());
        assert_eq!(
            read_line(&mut r, 16).unwrap(),
            Line::Line(b"{}".to_vec().into())
        );
        assert_eq!(
            read_line(&mut r, 16).unwrap(),
            Line::Line(b"{\"a\":1}".to_vec().into())
        );
        assert_eq!(read_line(&mut r, 16).unwrap(), Line::Closed);

        let mut r = Cursor::new(b"0123456789\n".to_vec());
        assert_eq!(
            read_line(&mut r, 10).unwrap(),
            Line::Line(b"0123456789".to_vec().into())
        );
        let mut r = Cursor::new(b"0123456789A\n".to_vec());
        assert_eq!(read_line(&mut r, 10).unwrap(), Line::TooLong);

        let mut r = Cursor::new(b"{\"a\"".to_vec());
        assert!(read_line(&mut r, 10).is_err());
    }

    #[test]
    fn a_written_line_has_one_newline() {
        let mut out = Vec::new();
        write_line(&mut out, &serde_json::json!({"t": "a\nb"})).unwrap();
        assert_eq!(out.iter().filter(|&&b| b == b'\n').count(), 1);
        assert_eq!(out.last(), Some(&b'\n'));
        // The one for a key writes the same bytes.
        let mut secret = Vec::new();
        write_secret_line(&mut secret, &serde_json::json!({"t": "a\nb"})).unwrap();
        assert_eq!(secret, out);
    }
}
