//! Strict HTTP/1.1 request reading for the agent side of the relay.

use std::io::{self, BufRead, Read};
use std::net::TcpStream;
use std::time::Instant;

/// A parsed request head. Header names are lower-cased.
pub(crate) struct RequestHead {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub bytes: usize,
}

impl RequestHead {
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    /// Syntax the relay refuses (400).
    Malformed,
    /// Head or body larger than the configured limit (413 for the body; 400 for the head).
    TooLarge,
    /// The request was not received before its deadline (408).
    Timeout,
    /// The connection failed or closed early.
    Io,
}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ReadError::Timeout,
            _ => ReadError::Io,
        }
    }
}

/// A socket reader that refuses to read past an absolute deadline, so a
/// client cannot keep a request open by sending one byte at a time.
pub(crate) struct DeadlineReader {
    pub sock: TcpStream,
    pub deadline: Instant,
}

impl Read for DeadlineReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.sock.set_read_timeout(Some(remaining))?;
        self.sock.read(buf)
    }
}

fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// Read one CRLF-terminated line, counting it against `budget`.
fn read_line(r: &mut impl BufRead, budget: &mut usize) -> Result<Vec<u8>, ReadError> {
    let mut line = Vec::new();
    let n = r
        .by_ref()
        .take(*budget as u64 + 1)
        .read_until(b'\n', &mut line)?;
    if n == 0 {
        return Err(ReadError::Io);
    }
    if n > *budget {
        return Err(ReadError::TooLarge);
    }
    *budget -= n;
    if !line.ends_with(b"\r\n") {
        return Err(if line.ends_with(b"\n") {
            ReadError::Malformed
        } else {
            ReadError::Io
        });
    }
    line.truncate(line.len() - 2);
    Ok(line)
}

pub(crate) fn read_head(
    r: &mut impl BufRead,
    max_bytes: usize,
    max_headers: usize,
) -> Result<RequestHead, ReadError> {
    let mut budget = max_bytes;
    let line = read_line(r, &mut budget)?;
    let line = String::from_utf8(line).map_err(|_| ReadError::Malformed)?;
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(ReadError::Malformed);
    };
    if method.is_empty() || !method.bytes().all(is_tchar) || version != "HTTP/1.1" {
        return Err(ReadError::Malformed);
    }
    if target.is_empty() || !target.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err(ReadError::Malformed);
    }
    let mut headers = Vec::new();
    loop {
        let line = read_line(r, &mut budget)?;
        if line.is_empty() {
            break;
        }
        if headers.len() >= max_headers {
            return Err(ReadError::TooLarge);
        }
        // Obsolete line folding, and whitespace before the colon, are refused.
        let colon = line
            .iter()
            .position(|&b| b == b':')
            .ok_or(ReadError::Malformed)?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        if name.is_empty() || !name.iter().all(|&b| is_tchar(b)) {
            return Err(ReadError::Malformed);
        }
        if !value
            .iter()
            .all(|&b| b == b'\t' || (0x20..=0x7e).contains(&b))
        {
            return Err(ReadError::Malformed);
        }
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        let value = String::from_utf8_lossy(value)
            .trim_matches([' ', '\t'])
            .to_string();
        headers.push((name, value));
    }
    Ok(RequestHead {
        method: method.to_string(),
        target: target.to_string(),
        headers,
        bytes: max_bytes - budget,
    })
}

/// How the request body is framed, decided from the head alone.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Framing {
    None,
    Length(usize),
    Chunked,
}

pub(crate) fn framing(head: &RequestHead, max_body: usize) -> Result<Framing, ReadError> {
    let cl: Vec<&str> = head.all("content-length").collect();
    let te: Vec<&str> = head.all("transfer-encoding").collect();
    match (cl.as_slice(), te.as_slice()) {
        ([], []) => Ok(Framing::None),
        ([v], []) => {
            if v.is_empty() || v.len() > 12 || !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ReadError::Malformed);
            }
            let n: usize = v.parse().map_err(|_| ReadError::Malformed)?;
            if n > max_body {
                return Err(ReadError::TooLarge);
            }
            Ok(Framing::Length(n))
        }
        ([], [v]) if v.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
        _ => Err(ReadError::Malformed),
    }
}

pub(crate) fn read_body(
    r: &mut impl BufRead,
    framing: Framing,
    max_body: usize,
) -> Result<Vec<u8>, ReadError> {
    match framing {
        Framing::None => Ok(Vec::new()),
        Framing::Length(n) => {
            let mut body = vec![0u8; n];
            r.read_exact(&mut body)?;
            Ok(body)
        }
        Framing::Chunked => {
            let mut body = Vec::new();
            let mut line_budget = 64 * 1024;
            loop {
                let line = read_line(r, &mut line_budget)?;
                let size = line.split(|&b| b == b';').next().unwrap_or(&[]);
                if size.is_empty() || size.len() > 8 || !size.iter().all(u8::is_ascii_hexdigit) {
                    return Err(ReadError::Malformed);
                }
                let n = usize::from_str_radix(
                    std::str::from_utf8(size).map_err(|_| ReadError::Malformed)?,
                    16,
                )
                .map_err(|_| ReadError::Malformed)?;
                if n == 0 {
                    // Trailers are read and discarded.
                    loop {
                        if read_line(r, &mut line_budget)?.is_empty() {
                            return Ok(body);
                        }
                    }
                }
                if body.len() + n > max_body {
                    return Err(ReadError::TooLarge);
                }
                let start = body.len();
                body.resize(start + n, 0);
                r.read_exact(&mut body[start..])?;
                let mut crlf = [0u8; 2];
                r.read_exact(&mut crlf)?;
                if &crlf != b"\r\n" {
                    return Err(ReadError::Malformed);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(raw: &str) -> Result<RequestHead, ReadError> {
        read_head(&mut raw.as_bytes(), 4096, 16)
    }

    #[test]
    fn parses_a_normal_head() {
        let h =
            head("POST /v1/messages?beta=true HTTP/1.1\r\nHost: x\r\nContent-Length:  5 \r\n\r\n")
                .unwrap();
        assert_eq!(h.method, "POST");
        assert_eq!(h.target, "/v1/messages?beta=true");
        assert_eq!(h.all("content-length").collect::<Vec<_>>(), ["5"]);
    }

    #[test]
    fn refuses_malformed_heads() {
        for raw in [
            "POST /v1/messages HTTP/1.0\r\n\r\n",
            "POST /v1/messages\r\n\r\n",
            "POST  /v1/messages HTTP/1.1\r\n\r\n",
            "POST /v1/messages HTTP/1.1\n\n",
            "POST /v1/messages HTTP/1.1\r\nHost : x\r\n\r\n",
            "POST /v1/messages HTTP/1.1\r\nX-A: 1\r\n continued\r\n\r\n",
            "POST /v1/messages HTTP/1.1\r\nNoColon\r\n\r\n",
            "POST /v1/messages HTTP/1.1\r\nX: a\x00b\r\n\r\n",
            "P(ST /v1/messages HTTP/1.1\r\n\r\n",
        ] {
            assert_eq!(head(raw).err(), Some(ReadError::Malformed), "{raw:?}");
        }
    }

    #[test]
    fn bounds_head_size_and_header_count() {
        let big = format!("GET /v1/models HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(5000));
        assert_eq!(head(&big).err(), Some(ReadError::TooLarge));
        let many = format!("GET /v1/models HTTP/1.1\r\n{}\r\n", "X: a\r\n".repeat(17));
        assert_eq!(head(&many).err(), Some(ReadError::TooLarge));
    }

    #[test]
    fn framing_rules() {
        let f = |raw: &str| framing(&head(raw).unwrap(), 100);
        assert_eq!(f("POST / HTTP/1.1\r\n\r\n"), Ok(Framing::None));
        assert_eq!(
            f("POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\n"),
            Ok(Framing::Length(10))
        );
        assert_eq!(
            f("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"),
            Ok(Framing::Chunked)
        );
        assert_eq!(
            f("POST / HTTP/1.1\r\nContent-Length: 101\r\n\r\n"),
            Err(ReadError::TooLarge)
        );
        assert_eq!(
            f("POST / HTTP/1.1\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n"),
            Err(ReadError::Malformed)
        );
        assert_eq!(
            f("POST / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n"),
            Err(ReadError::Malformed)
        );
        assert_eq!(
            f("POST / HTTP/1.1\r\nContent-Length: +1\r\n\r\n"),
            Err(ReadError::Malformed)
        );
        assert_eq!(
            f("POST / HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n"),
            Err(ReadError::Malformed)
        );
    }

    #[test]
    fn chunked_bodies() {
        let mut ok = "5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nTrailer: x\r\n\r\n".as_bytes();
        assert_eq!(
            read_body(&mut ok, Framing::Chunked, 100).unwrap(),
            b"hello world"
        );
        let mut big = "65\r\n".as_bytes();
        assert_eq!(
            read_body(&mut big, Framing::Chunked, 100).err(),
            Some(ReadError::TooLarge)
        );
        let mut bad = "5\r\nhelloXX0\r\n\r\n".as_bytes();
        assert_eq!(
            read_body(&mut bad, Framing::Chunked, 100).err(),
            Some(ReadError::Malformed)
        );
        let mut neg = "-5\r\n".as_bytes();
        assert_eq!(
            read_body(&mut neg, Framing::Chunked, 100).err(),
            Some(ReadError::Malformed)
        );
    }
}
