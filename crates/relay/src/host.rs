//! The relay's link to its host: ask before each forward, report after it.
//! See the crate policy, section 4, and `mitzo-relay-control`.

use mitzo_relay_control::wire::{self, RelayFrame, WireError};
use mitzo_relay_control::{
    Answer, Ask, FinalReport, LocalRefusal, NotForwarded, Outcome, RelayHost, Report, Route,
};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// What became of an ask, as the relay sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The host answered in time.
    Answer(Answer),
    /// The host did not answer in time.
    Unanswered,
    /// The host has gone, or the relay is stopping.
    Closed,
}

/// The relay's side of the channel.
pub(crate) trait Gate: Send + Sync {
    /// Ask for one request on `route`. The gate assigns the ask's ID, so
    /// that IDs reach the host in increasing order however many connections
    /// ask at once. Returns the ID (0 if nothing was asked) and the decision.
    fn ask(&self, route: Route) -> (u64, Decision);
    fn report(&self, report: &Report);
    fn refused_locally(&self, refusal: &LocalRefusal);
    fn finish(&self, last: &FinalReport);
}

/// Where a relay asks before it forwards. Every relay has exactly one.
#[derive(Clone)]
pub struct HostLink(pub(crate) Arc<dyn Gate>);

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostLink")
    }
}

impl HostLink {
    /// A host in the same process: the kernel with the relay embedded, or a
    /// test double. Its [`RelayHost::ask`] must return in bounded time.
    pub fn embedded(host: Arc<dyn RelayHost>) -> Self {
        HostLink(Arc::new(Embedded {
            host,
            last_id: Mutex::new(0),
        }))
    }

    /// A host at the other end of the relay's pipes (the `mitzo-relay`
    /// binary).
    pub fn pipe(host: Arc<PipeHost>) -> Self {
        HostLink(host)
    }
}

struct Embedded {
    host: Arc<dyn RelayHost>,
    /// Held across the host's answer, so the host takes asks one at a time
    /// in the order of their IDs, as the kernel does anyway.
    last_id: Mutex<u64>,
}

impl Gate for Embedded {
    fn ask(&self, route: Route) -> (u64, Decision) {
        let mut last = self.last_id.lock().unwrap_or_else(|p| p.into_inner());
        *last += 1;
        let id = *last;
        (
            id,
            Decision::Answer(self.host.ask(&Ask::request(id, route))),
        )
    }
    fn report(&self, report: &Report) {
        self.host.report(report)
    }
    fn refused_locally(&self, refusal: &LocalRefusal) {
        self.host.refused_locally(refusal)
    }
    fn finish(&self, last: &FinalReport) {
        self.host.finish(last)
    }
}

/// The relay's end of an out-of-process channel: frames go out as lines on
/// a writer (standard output), answers come back on a reader (standard
/// input) that [`PipeHost::read_answers`] consumes.
///
/// An ask waits at most the answer timeout. A yes that comes after it is
/// reported to the host as [`NotForwarded::AnswerLate`]. An answer to an ask
/// that was never sent, or answered twice, is a protocol violation: the
/// channel closes and every later ask is refused.
pub struct PipeHost {
    out: Mutex<Box<dyn Write + Send>>,
    state: Mutex<PipeState>,
    answer_timeout: Duration,
}

impl std::fmt::Debug for PipeHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipeHost")
            .field("answer_timeout", &self.answer_timeout)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct PipeState {
    last_id: u64,
    waiting: HashMap<u64, SyncSender<Answer>>,
    timed_out: HashSet<u64>,
    late_yes: u64,
    closed: bool,
    finished: bool,
}

/// The longest a relay waits for its host's answer, unless told otherwise.
pub const DEFAULT_ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

impl PipeHost {
    pub fn new(out: Box<dyn Write + Send>, answer_timeout: Duration) -> Arc<Self> {
        Arc::new(PipeHost {
            out: Mutex::new(out),
            state: Mutex::new(PipeState::default()),
            answer_timeout,
        })
    }

    fn state(&self) -> MutexGuard<'_, PipeState> {
        // Every update leaves the state consistent, so a poisoned lock is usable.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Write one frame. Locks only the output, so it may be called with the
    /// state locked (the lock order is state, then output).
    fn write(&self, frame: &RelayFrame) -> bool {
        let line = wire::encode_relay(frame);
        let mut out = self.out.lock().unwrap_or_else(|p| p.into_inner());
        out.write_all(line.as_bytes())
            .and_then(|_| out.flush())
            .is_ok()
    }

    /// Write one frame with the state locked, so it is ordered against the
    /// final frame. A failed write means the host has gone: the channel
    /// closes. Nothing is written once the final frame has been.
    fn send_locked(&self, s: &mut PipeState, frame: &RelayFrame) -> bool {
        if s.finished {
            return false;
        }
        let ok = self.write(frame);
        if !ok {
            s.closed = true;
            s.waiting.clear();
        }
        ok
    }

    /// Write one frame, closing the channel if that fails.
    fn send(&self, frame: &RelayFrame) -> bool {
        let mut s = self.state();
        self.send_locked(&mut s, frame)
    }

    /// Tell the host the relay is listening.
    pub fn ready(&self, port: u16) -> std::io::Result<()> {
        if self.send(&RelayFrame::Ready { port }) {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "control_ready_write_failed",
            ))
        }
    }

    /// Stop taking answers: every waiting ask, and every later one, is
    /// refused.
    pub fn close(&self) {
        let mut s = self.state();
        s.closed = true;
        // Dropping the senders wakes each waiting ask.
        s.waiting.clear();
    }

    /// Read answers until the input ends (`Ok`) or breaks the protocol
    /// (`Err`). Either way the channel is closed when this returns.
    pub fn read_answers(&self, input: &mut impl BufRead) -> Result<(), WireError> {
        let r = self.read_loop(input);
        self.close();
        r
    }

    fn read_loop(&self, input: &mut impl BufRead) -> Result<(), WireError> {
        while let Some(line) = wire::read_line(input)? {
            let frame = wire::decode_answer(&line)?;
            let mut s = self.state();
            if let Some(tx) = s.waiting.remove(&frame.id) {
                // A channel of one, used once: this never blocks. If the ask
                // has just timed out and dropped its receiver, it finds its
                // ID gone from `waiting` and takes the answer from here.
                let _ = tx.try_send(frame.answer);
            } else if s.timed_out.remove(&frame.id) {
                if frame.answer == Answer::Yes {
                    s.late_yes += 1;
                    let late = RelayFrame::Report(Report::request(
                        frame.id,
                        Outcome::NotForwarded {
                            reason: NotForwarded::AnswerLate,
                        },
                    ));
                    self.send_locked(&mut s, &late);
                }
            } else {
                return Err(WireError::Protocol("control_answer_unknown_id"));
            }
        }
        Ok(())
    }
}

impl Gate for PipeHost {
    fn ask(&self, route: Route) -> (u64, Decision) {
        let (tx, rx) = mpsc::sync_channel(1);
        let id = {
            // The ID is taken and the ask written in one step, so asks reach
            // the host in the order of their IDs. Waiting for the answer
            // holds no lock, so asks from several connections overlap.
            let mut s = self.state();
            if s.closed || s.finished {
                return (0, Decision::Closed);
            }
            s.last_id += 1;
            let id = s.last_id;
            s.waiting.insert(id, tx);
            if !self.send_locked(&mut s, &RelayFrame::Ask(Ask::request(id, route))) {
                return (id, Decision::Closed);
            }
            id
        };
        let d = match rx.recv_timeout(self.answer_timeout) {
            Ok(a) => Decision::Answer(a),
            Err(RecvTimeoutError::Disconnected) => Decision::Closed,
            Err(RecvTimeoutError::Timeout) => {
                let mut s = self.state();
                if s.waiting.remove(&id).is_some() {
                    s.timed_out.insert(id);
                    Decision::Unanswered
                } else {
                    // The answer arrived between the timeout and the lock.
                    match rx.try_recv() {
                        Ok(a) => Decision::Answer(a),
                        Err(_) => Decision::Closed,
                    }
                }
            }
        };
        (id, d)
    }

    fn report(&self, report: &Report) {
        self.send(&RelayFrame::Report(*report));
    }

    fn refused_locally(&self, refusal: &LocalRefusal) {
        self.send(&RelayFrame::RefusedLocally(*refusal));
    }

    fn finish(&self, last: &FinalReport) {
        let mut s = self.state();
        let mut last = *last;
        last.late_yes = s.late_yes;
        self.send_locked(&mut s, &RelayFrame::Final(last));
        s.finished = true;
        s.closed = true;
        s.waiting.clear();
    }
}
