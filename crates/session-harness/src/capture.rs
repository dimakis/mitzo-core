//! Bounded collection of a session's output.
//!
//! A reader thread drains the pipe to end of file, keeping at most `limit`
//! bytes and discarding the rest, so a session that floods its output cannot
//! exhaust memory or block on a full pipe. The harness takes the result after
//! the session has ended, waiting at most a grace period: a writer that
//! survived the end (an unavailable session) cannot hang the harness.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Output collected from one descriptor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Captured {
    /// The first `limit` bytes.
    pub bytes: Vec<u8>,
    /// More than `limit` bytes were written; the rest was discarded.
    pub truncated: bool,
    /// End of file was reached: every writer closed the pipe.
    pub complete: bool,
}

impl Captured {
    /// The collected bytes as text, with invalid UTF-8 replaced.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

/// A reader thread draining one pipe.
/// Used by the macOS launch path; portable so its tests run everywhere.
#[derive(Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Collector {
    buf: Arc<Mutex<Captured>>,
    done: Arc<AtomicBool>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Collector {
    pub(crate) fn spawn(mut src: impl Read + Send + 'static, limit: usize) -> Collector {
        let buf = Arc::new(Mutex::new(Captured::default()));
        let done = Arc::new(AtomicBool::new(false));
        let (b2, d2) = (buf.clone(), done.clone());
        std::thread::spawn(move || {
            let mut tmp = [0u8; 8192];
            loop {
                match src.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => {
                        let Ok(mut c) = b2.lock() else { break };
                        let room = limit.saturating_sub(c.bytes.len());
                        c.bytes.extend_from_slice(&tmp[..n.min(room)]);
                        if n > room {
                            c.truncated = true;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            if let Ok(mut c) = b2.lock() {
                c.complete = true;
            }
            d2.store(true, Ordering::SeqCst);
        });
        Collector { buf, done }
    }

    /// Wait up to `grace` for end of file, then return what was collected.
    pub(crate) fn finish(self, grace: Duration) -> Captured {
        let start = Instant::now();
        while !self.done.load(Ordering::SeqCst) && start.elapsed() < grace {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.buf.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn collects_to_end_of_file() {
        let c = Collector::spawn(&b"hello"[..], 100).finish(Duration::from_secs(5));
        assert_eq!(c.text(), "hello");
        assert!(c.complete && !c.truncated);
    }

    #[test]
    fn keeps_at_most_the_limit_and_drains_the_rest() {
        let data = vec![b'x'; 100_000];
        let c = Collector::spawn(std::io::Cursor::new(data), 10).finish(Duration::from_secs(5));
        assert_eq!(c.bytes, b"xxxxxxxxxx");
        assert!(c.truncated && c.complete);
    }

    #[test]
    fn an_open_writer_does_not_hang_the_harness() {
        let (r, mut w) = std::io::pipe().unwrap();
        w.write_all(b"partial").unwrap();
        let c = Collector::spawn(r, 100);
        std::thread::sleep(Duration::from_millis(100));
        let got = c.finish(Duration::from_millis(100));
        assert_eq!(got.text(), "partial");
        assert!(!got.complete);
        drop(w);
    }
}
