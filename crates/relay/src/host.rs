//! The relay's link to its host: ask before each forward, report after it.
//! See the crate policy, section 4, and `mitzo-relay-control`.

pub(crate) use mitzo_relay_control::Decision;
use mitzo_relay_control::wire::{self, RelayFrame, WireError};
use mitzo_relay_control::{
    Answer, Ask, FinalReport, LocalRefusal, NotForwarded, Outcome, RelayHost, Report, Route,
};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

/// The relay's side of the channel.
pub(crate) trait Gate: Send + Sync {
    /// Ask for one request on `route`. The gate assigns the ask's ID, so
    /// that IDs reach the host in increasing order however many connections
    /// ask at once. Returns the ID (0 if nothing was asked) and the decision.
    fn ask(&self, route: Route) -> (u64, Decision);
    fn report(&self, report: &Report);
    fn refused_locally(&self, refusal: &LocalRefusal);
    /// The relay is stopping: see [`RelayHost::closing`]. A pipe's asks end
    /// with the pipe or at the answer timeout, so it needs nothing here.
    fn closing(&self) {}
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
    /// test double. Its answers must come in bounded time.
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
    /// Held while the host takes an ask, so it takes them in the order of
    /// their IDs, and never while it answers: a slow answer holds up no
    /// other ask.
    last_id: Mutex<u64>,
}

impl Gate for Embedded {
    fn ask(&self, route: Route) -> (u64, Decision) {
        let (id, waiting) = {
            let mut last = self.last_id.lock().unwrap_or_else(|p| p.into_inner());
            *last += 1;
            (*last, self.host.begin(&Ask::request(*last, route)))
        };
        (id, waiting())
    }
    fn report(&self, report: &Report) {
        self.host.report(report)
    }
    fn refused_locally(&self, refusal: &LocalRefusal) {
        self.host.refused_locally(refusal)
    }
    fn closing(&self) {
        self.host.closing()
    }
    fn finish(&self, last: &FinalReport) {
        self.host.finish(last)
    }
}

/// Frames waiting for the writer. A host that lets this many pile up has
/// stopped reading: the channel closes and every later ask is refused.
pub const FRAME_QUEUE: usize = 1024;

/// How long stopping waits for the final frame to be written.
pub const FINAL_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

/// The relay's end of an out-of-process channel: frames go out as lines on
/// a writer (standard output), answers come back on a reader (standard
/// input) that [`PipeHost::read_answers`] consumes.
///
/// Frames are queued, in order, and written by one writer thread, so no
/// caller ever blocks on the pipe. An ask therefore waits at most the answer
/// timeout even if the host has stopped reading. A queue of
/// [`FRAME_QUEUE`] unwritten frames, or a failed write, closes the channel.
///
/// A yes that comes after the timeout is reported to the host as
/// [`NotForwarded::AnswerLate`]. An answer to an ask that was never sent, or
/// answered twice, is a protocol violation: the channel closes and every
/// later ask is refused.
pub struct PipeHost {
    state: Mutex<PipeState>,
    /// The output, until [`PipeHost::ready`] hands it to the writer thread.
    out: Mutex<Option<Box<dyn Write + Send>>>,
    /// Ends when the writer thread has stopped.
    writer_done: Mutex<Option<Receiver<()>>>,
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
    /// The writer thread's queue; `None` before `ready` and once closed.
    queue: Option<SyncSender<RelayFrame>>,
    closed: bool,
    finished: bool,
}

impl PipeState {
    /// Refuse every waiting ask and every later one. The output stays open
    /// for reports and the final frame: the host may have stopped answering
    /// (closed its end of our input) and still be reading.
    fn close(&mut self) {
        self.closed = true;
        // Dropping the senders wakes each waiting ask.
        self.waiting.clear();
    }

    /// The output has failed or is finished: write nothing more.
    fn close_output(&mut self) {
        self.queue = None;
        self.close();
    }

    /// Queue one frame for the writer. Never blocks. Nothing is queued once
    /// the final frame has been; a full or broken queue closes the channel.
    fn send(&mut self, frame: RelayFrame) -> bool {
        if self.finished {
            return false;
        }
        let sent = match &self.queue {
            Some(q) => match q.try_send(frame) {
                Ok(()) => true,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            },
            None => false,
        };
        if !sent {
            self.close_output();
        }
        sent
    }
}

/// The longest a relay waits for its host's answer, unless told otherwise.
pub const DEFAULT_ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

fn write_frame(out: &mut dyn Write, frame: &RelayFrame) -> std::io::Result<()> {
    out.write_all(wire::encode_relay(frame).as_bytes())?;
    out.flush()
}

impl PipeHost {
    pub fn new(out: Box<dyn Write + Send>, answer_timeout: Duration) -> Arc<Self> {
        Arc::new(PipeHost {
            state: Mutex::new(PipeState::default()),
            out: Mutex::new(Some(out)),
            writer_done: Mutex::new(None),
            answer_timeout,
        })
    }

    fn state(&self) -> MutexGuard<'_, PipeState> {
        // Every update leaves the state consistent, so a poisoned lock is usable.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Tell the host the relay is listening, then start the writer. The
    /// `ready` frame is written here, so a host that cannot be told stops
    /// the start. Until this is called every ask is refused.
    pub fn ready(self: &Arc<Self>, port: u16) -> std::io::Result<()> {
        let taken = self.out.lock().unwrap_or_else(|p| p.into_inner()).take();
        let Some(mut out) = taken else {
            return Err(std::io::Error::other("control_ready_repeated"));
        };
        // The queue is in place before `ready` is written, so an ask that a
        // client sends the moment it reads the port is queued, not refused.
        // The writer starts after `ready`, so `ready` is still first.
        let (tx, rx) = mpsc::sync_channel::<RelayFrame>(FRAME_QUEUE);
        {
            let mut s = self.state();
            if s.finished {
                return Err(std::io::Error::other("control_finished"));
            }
            s.queue = Some(tx);
        }
        if let Err(e) = write_frame(&mut *out, &RelayFrame::Ready { port }) {
            self.state().close_output();
            return Err(e);
        }
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let weak: Weak<PipeHost> = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("mitzo-relay-control-out".into())
            .spawn(move || {
                let _done = done_tx;
                for frame in rx {
                    if write_frame(&mut *out, &frame).is_err() {
                        // The host has gone: refuse what waits and what comes.
                        if let Some(host) = weak.upgrade() {
                            host.state().close_output();
                        }
                        return;
                    }
                }
            })
            .inspect_err(|_| self.state().close_output())?;
        *self.writer_done.lock().unwrap_or_else(|p| p.into_inner()) = Some(done_rx);
        Ok(())
    }

    /// Stop taking answers: every waiting ask, and every later one, is
    /// refused.
    pub fn close(&self) {
        self.state().close();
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
                    s.send(RelayFrame::Report(Report::request(
                        frame.id,
                        Outcome::NotForwarded {
                            reason: NotForwarded::AnswerLate,
                        },
                    )));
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
            // The ID is taken and the ask queued in one step, so asks reach
            // the host in the order of their IDs. Queueing never blocks, and
            // waiting for the answer holds no lock.
            let mut s = self.state();
            if s.closed || s.finished || s.queue.is_none() {
                return (0, Decision::Closed);
            }
            s.last_id += 1;
            let id = s.last_id;
            s.waiting.insert(id, tx);
            if !s.send(RelayFrame::Ask(Ask::request(id, route))) {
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
        self.state().send(RelayFrame::Report(*report));
    }

    fn refused_locally(&self, refusal: &LocalRefusal) {
        self.state().send(RelayFrame::RefusedLocally(*refusal));
    }

    /// Queue the final frame, close the channel, and wait up to
    /// [`FINAL_FLUSH_TIMEOUT`] for the writer to write it.
    fn finish(&self, last: &FinalReport) {
        {
            let mut s = self.state();
            if s.finished {
                return;
            }
            let mut last = *last;
            last.late_yes = s.late_yes;
            s.send(RelayFrame::Final(last));
            s.finished = true;
            // Dropping the queue lets the writer end after the final frame.
            s.close_output();
        }
        let done = self
            .writer_done
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(done) = done {
            // Disconnected means the writer has stopped; a timeout means the
            // host is not reading, and the relay stops anyway.
            let _ = done.recv_timeout(FINAL_FLUSH_TIMEOUT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Takes every ask at once and answers none within `0`.
    struct Stalled(Duration, Mutex<Vec<u64>>);

    impl RelayHost for Stalled {
        fn ask(&self, _: &Ask) -> Answer {
            unreachable!("the relay begins every ask")
        }
        fn begin(&self, ask: &Ask) -> mitzo_relay_control::Waiting {
            self.1.lock().unwrap().push(ask.id);
            let bound = self.0;
            Box::new(move || {
                std::thread::sleep(bound);
                Decision::Unanswered
            })
        }
        fn report(&self, _: &Report) {}
        fn refused_locally(&self, _: &LocalRefusal) {}
        fn finish(&self, _: &FinalReport) {}
    }

    #[test]
    fn asks_an_embedded_host_does_not_answer_each_wait_their_own_bound() {
        let bound = Duration::from_millis(500);
        let host = Arc::new(Stalled(bound, Mutex::default()));
        let link = HostLink::embedded(host.clone());
        let t = Instant::now();
        std::thread::scope(|s| {
            let asks: Vec<_> = (0..6)
                .map(|_| s.spawn(|| link.0.ask(Route::Messages)))
                .collect();
            for a in asks {
                assert_eq!(a.join().unwrap().1, Decision::Unanswered);
            }
        });
        // One after another they would take six times the bound.
        assert!(t.elapsed() < bound * 3, "{:?}", t.elapsed());
        assert_eq!(*host.1.lock().unwrap(), [1, 2, 3, 4, 5, 6]);
    }

    /// Takes the first write (the `ready` frame), then blocks for ever, as a
    /// pipe whose reader has stopped reading.
    #[derive(Default)]
    struct Stuck {
        wrote_ready: bool,
    }

    impl Write for Stuck {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.wrote_ready {
                loop {
                    std::thread::park();
                }
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.wrote_ready = true;
            Ok(())
        }
    }

    #[test]
    fn a_host_that_stops_reading_cannot_hold_an_ask_past_its_timeout() {
        let host = PipeHost::new(Box::new(Stuck::default()), Duration::from_millis(200));
        host.ready(1).unwrap();
        for _ in 0..3 {
            let t = Instant::now();
            let (_, d) = host.ask(Route::Messages);
            assert_eq!(d, Decision::Unanswered);
            assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        }
    }

    #[test]
    fn a_full_queue_closes_the_channel_and_stopping_does_not_hang() {
        let host = PipeHost::new(Box::new(Stuck::default()), Duration::from_millis(100));
        host.ready(1).unwrap();
        let report = Report::request(
            1,
            Outcome::Completed {
                upstream_status: 200,
            },
        );
        for _ in 0..FRAME_QUEUE + 2 {
            host.report(&report);
        }
        assert_eq!(host.ask(Route::Messages), (0, Decision::Closed));
        let t = Instant::now();
        host.finish(&FinalReport::default());
        assert!(t.elapsed() <= FINAL_FLUSH_TIMEOUT + Duration::from_secs(1));
    }

    /// Holds the first write (the `ready` frame) until released.
    struct Gated(Option<Receiver<()>>);

    impl Write for Gated {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(release) = self.0.take() {
                let _ = release.recv();
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn an_ask_while_ready_is_being_written_is_queued_not_refused() {
        // A client that reads the port can ask before `ready` returns; on
        // Linux CI it did. The ask must wait for an answer, not be refused.
        let (release, gate) = mpsc::channel();
        let host = PipeHost::new(Box::new(Gated(Some(gate))), Duration::from_millis(300));
        let readying = {
            let host = host.clone();
            std::thread::spawn(move || host.ready(1))
        };
        while host.state().queue.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (id, d) = host.ask(Route::Messages);
        assert_eq!((id, d), (1, Decision::Unanswered));
        release.send(()).unwrap();
        readying.join().unwrap().unwrap();
    }

    #[test]
    fn nothing_is_asked_before_ready() {
        let host = PipeHost::new(Box::new(Vec::new()), Duration::from_millis(100));
        assert_eq!(host.ask(Route::Messages), (0, Decision::Closed));
    }

    /// Records every line written, shared with the test.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_final_frame_is_written_before_finish_returns_and_is_last() {
        let out = Shared::default();
        let host = PipeHost::new(Box::new(out.clone()), Duration::from_millis(100));
        host.ready(7).unwrap();
        host.refused_locally(&LocalRefusal {
            reason: mitzo_relay_control::LocalReason::CredentialExpired,
        });
        host.finish(&FinalReport::default());
        host.report(&Report::request(
            1,
            Outcome::Completed {
                upstream_status: 200,
            },
        ));
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        let kinds: Vec<String> = text
            .lines()
            .map(|l| match wire::decode_relay(l).unwrap() {
                RelayFrame::Ready { .. } => "ready".to_string(),
                RelayFrame::RefusedLocally(_) => "refused_locally".to_string(),
                RelayFrame::Final(_) => "final".to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["ready", "refused_locally", "final"]);
    }
}
