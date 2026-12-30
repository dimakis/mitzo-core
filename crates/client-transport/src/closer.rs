//! Closing a connection from a thread that is not the one reading it.
//!
//! On macOS a read that is already waiting on a Unix socket can sleep on
//! when another thread shuts down the read half of that same socket. Its read
//! timeout does not end it then, and neither does a second shutdown: only the
//! peer's close does. So the read half is never shut down while a read may be
//! waiting. [`Closer::close`] shuts down the write half, which the peer sees,
//! and says that the connection is closing. The reading side reads in steps
//! ([`Steps`]) and looks for that between them.

use std::io::{self, Read};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Closes one connection. Shared by everything that may close it.
#[derive(Debug)]
pub(crate) struct Closer {
    closing: AtomicBool,
    /// Gone once the connection has ended, so that nothing which outlives it
    /// holds its socket open.
    control: Mutex<Option<UnixStream>>,
}

impl Closer {
    pub(crate) fn new(control: UnixStream) -> Self {
        Self {
            closing: AtomicBool::new(false),
            control: Mutex::new(Some(control)),
        }
    }

    /// Closes the connection, from any thread and without blocking. Its
    /// reader stops within one step.
    pub(crate) fn close(&self) -> io::Result<()> {
        self.closing.store(true, Ordering::SeqCst);
        let control = self.control.lock().unwrap_or_else(PoisonError::into_inner);
        control
            .as_ref()
            .map_or(Ok(()), |s| shut(s, Shutdown::Write))
    }

    /// Ends the connection and lets go of its socket. Only once nothing
    /// reads it any more.
    pub(crate) fn finish(&self) -> io::Result<()> {
        self.closing.store(true, Ordering::SeqCst);
        let control = self
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        control.map_or(Ok(()), |s| shut(&s, Shutdown::Both))
    }

    fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }
}

fn shut(s: &UnixStream, how: Shutdown) -> io::Result<()> {
    match s.shutdown(how) {
        // The peer closed it first.
        Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
        r => r,
    }
}

/// The reading side of a connection. A read ends, as at the peer's close,
/// within one step of [`Closer::close`].
pub(crate) struct Steps {
    stream: UnixStream,
    closer: Arc<Closer>,
}

impl Steps {
    /// Reads `stream` in steps of `step`, and of a millisecond at least.
    pub(crate) fn new(stream: UnixStream, closer: Arc<Closer>, step: Duration) -> io::Result<Self> {
        stream.set_read_timeout(Some(step.max(Duration::from_millis(1))))?;
        Ok(Self { stream, closer })
    }
}

impl Read for Steps {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.closer.is_closing() {
                return Ok(0);
            }
            match self.stream.read(buf) {
                // A step passed with nothing to read.
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                r => return r,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Write};
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::frame::{Line, read_line};

    const STEP: Duration = Duration::from_millis(10);
    const WAIT: Duration = Duration::from_secs(5);

    fn pair() -> (UnixStream, Arc<Closer>, Steps) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let closer = Arc::new(Closer::new(ours.try_clone().unwrap()));
        let steps = Steps::new(ours, Arc::clone(&closer), STEP).unwrap();
        (theirs, closer, steps)
    }

    /// The wake-up that macOS can lose is left out here: only the flag says
    /// that the connection closes, and the peer holds its end open.
    #[test]
    fn a_waiting_read_ends_when_the_shutdown_does_not_wake_it() {
        let (_theirs, closer, mut steps) = pair();
        let (tx, rx) = mpsc::channel();
        let reader = thread::spawn(move || tx.send(steps.read(&mut [0; 8]).unwrap()).unwrap());
        assert!(rx.recv_timeout(STEP * 5).is_err(), "nothing to read yet");
        closer.closing.store(true, Ordering::SeqCst);
        assert_eq!(rx.recv_timeout(WAIT), Ok(0));
        reader.join().unwrap();
    }

    /// The write half is shut down for the peer, and the read half is not:
    /// shutting that down is what can leave the read waiting.
    #[test]
    fn a_close_reaches_the_peer_and_leaves_the_read_half() {
        let (mut theirs, closer, steps) = pair();
        theirs.set_read_timeout(Some(WAIT)).unwrap();
        closer.close().unwrap();
        assert_eq!(theirs.read(&mut [0; 8]).unwrap(), 0);
        theirs.write_all(b"late").unwrap();
        let mut stream = steps.stream;
        assert_eq!(stream.read(&mut [0; 8]).unwrap(), 4);
    }

    /// A line that arrives over several steps is read whole.
    #[test]
    fn a_step_does_not_break_a_line() {
        let (mut theirs, _closer, steps) = pair();
        let peer = thread::spawn(move || {
            for part in ["{\"a\"", ":1", "}\n"] {
                theirs.write_all(part.as_bytes()).unwrap();
                thread::sleep(STEP * 3);
            }
            theirs
        });
        let line = read_line(&mut BufReader::new(steps), 64).unwrap();
        assert_eq!(line, Line::Line(b"{\"a\":1}".to_vec().into()));
        drop(peer.join().unwrap());
    }

    /// A write that waits for a peer that does not read ends at the close.
    #[test]
    fn a_close_ends_a_waiting_write() {
        let (_theirs, closer, steps) = pair();
        let mut stream = steps.stream;
        let (tx, rx) = mpsc::channel();
        let writer = thread::spawn(move || {
            // More than a socket holds.
            let wrote = stream.write_all(&vec![b'x'; 4 << 20]);
            tx.send(wrote.is_err()).unwrap();
        });
        assert!(rx.recv_timeout(STEP * 5).is_err(), "the socket took it all");
        closer.close().unwrap();
        assert_eq!(rx.recv_timeout(WAIT), Ok(true));
        writer.join().unwrap();
    }

    /// What outlives the connection does not hold its socket open.
    #[test]
    fn a_finished_connection_holds_no_socket() {
        let (_theirs, closer, steps) = pair();
        drop(steps);
        closer.finish().unwrap();
        assert!(closer.control.lock().unwrap().is_none());
        closer.close().unwrap();
        closer.finish().unwrap();
    }
}
