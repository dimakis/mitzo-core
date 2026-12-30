//! The driver with a toy protocol: lines `say <text>` to the harness and
//! `ok <text>` (or `say <text>`, as `cat` echoes them) back.

use std::collections::VecDeque;
use std::io::{self, BufReader, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::adapter::Containment;

#[derive(Debug)]
struct Toy;

#[derive(Clone, Debug, PartialEq)]
enum Out {
    /// Encoded `say <text>`.
    Say(String),
    /// Encoded as its text, whatever it is.
    Raw(String),
}

impl Codec for Toy {
    type Outgoing = Out;
    type Incoming = String;
    type DecodeError = String;

    fn encode(msg: &Out) -> String {
        match msg {
            Out::Say(t) => format!("say {t}"),
            Out::Raw(t) => t.clone(),
        }
    }

    /// Trims trailing spaces, so `Say("x ")` does not survive the round
    /// trip.
    fn decode_outgoing(line: &str) -> Result<Out, String> {
        line.strip_prefix("say ")
            .map(|t| Out::Say(t.trim_end().into()))
            .ok_or_else(|| format!("not a say line: {line:?}"))
    }

    fn decode_incoming(line: &str) -> Result<String, String> {
        line.strip_prefix("ok ")
            .or_else(|| line.strip_prefix("say "))
            .map(str::to_owned)
            .ok_or_else(|| format!("not an ok line: {line:?}"))
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Ev {
    Sent(String),
    Got(String),
    Violation(Violation<String>),
    OutputClosed,
    Exited(ProcessExit),
}

#[derive(Debug, PartialEq)]
enum ToyError {
    Closed,
    Violated,
    Send(SendFault),
}

impl From<SendFault> for ToyError {
    fn from(f: SendFault) -> Self {
        ToyError::Send(f)
    }
}

#[derive(Debug, Default)]
struct ToyProtocol {
    sent: usize,
    violated: bool,
    input_closed: bool,
    stopped: Option<Option<ProcessExit>>,
}

impl Protocol for ToyProtocol {
    type Codec = Toy;
    type Command = Out;
    type Event = Ev;
    type Receipt = usize;
    type Error = ToyError;

    fn prepare(&self, cmd: &Out) -> Result<Out, ToyError> {
        if self.violated {
            return Err(ToyError::Violated);
        }
        if self.input_closed {
            return Err(ToyError::Closed);
        }
        Ok(cmd.clone())
    }

    fn commit(&mut self, cmd: Out, events: &mut VecDeque<Ev>) -> usize {
        self.sent += 1;
        let (Out::Say(t) | Out::Raw(t)) = cmd;
        events.push_back(Ev::Sent(t));
        self.sent
    }

    fn on_output(&mut self, msg: String, events: &mut VecDeque<Ev>) {
        events.push_back(Ev::Got(msg));
    }

    fn on_violation(&mut self, v: Violation<String>, events: &mut VecDeque<Ev>) {
        self.violated = true;
        events.push_back(Ev::Violation(v));
    }

    fn input_closed(&mut self) {
        self.input_closed = true;
    }

    fn output_closed(&mut self, events: &mut VecDeque<Ev>) {
        events.push_back(Ev::OutputClosed);
    }

    fn exited(&mut self, exit: ProcessExit, events: &mut VecDeque<Ev>) {
        events.push_back(Ev::Exited(exit));
    }

    fn stopped(&mut self, exit: Option<ProcessExit>) {
        self.stopped = Some(exit);
        self.input_closed = true;
    }
}

/// A process the test ends by setting its exit.
#[derive(Clone, Debug, Default)]
struct Fake(Arc<Mutex<Option<ProcessExit>>>);

impl Fake {
    fn exit_with(&self, x: ProcessExit) {
        *self.0.lock().unwrap() = Some(x);
    }
}

impl Supervised for Fake {
    type Stopped = Option<ProcessExit>;

    fn pid(&self) -> Option<i32> {
        Some(1)
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        let x = *self.0.lock().unwrap();
        if x.is_none() {
            std::thread::sleep(limit.min(Duration::from_millis(5)));
        }
        x
    }

    fn stop(self) -> Option<ProcessExit> {
        *self.0.lock().unwrap()
    }

    fn stopped_exit(s: &Option<ProcessExit>) -> Option<ProcessExit> {
        *s
    }

    /// This fake reports only its exit.
    fn mark_was_running(_: &mut Option<ProcessExit>) {}
}

fn config() -> Config {
    Config {
        max_line: 1024,
        queue: 4,
        write_timeout: Duration::from_secs(5),
        exit_poll: Duration::from_millis(5),
        exit_grace: Duration::from_millis(200),
    }
}

fn line(t: &str) -> Line<Toy> {
    Line::encode(&Out::Say(t.into())).unwrap()
}

/// Output that yields one line per read, counting the reads.
struct Counted {
    lines: VecDeque<Vec<u8>>,
    reads: Arc<AtomicUsize>,
}

impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(l) = self.lines.pop_front() else {
            return Ok(0);
        };
        self.reads.fetch_add(1, Ordering::SeqCst);
        buf[..l.len()].copy_from_slice(&l);
        Ok(l.len())
    }
}

// ------------------------------------------------------------------ lines

#[test]
fn only_lines_that_decode_back_are_made() {
    assert_eq!(line("hi").as_str(), "say hi");
    for (msg, why) in [
        (Out::Say("a\nb".into()), "line break"),
        (Out::Say("c\rd".into()), "line break"),
        (Out::Say("x ".into()), "decodes to a different message"),
        (Out::Raw("oops".into()), "does not decode"),
    ] {
        let e = Line::<Toy>::encode(&msg).unwrap_err();
        assert!(e.contains(why), "{msg:?}: {e}");
    }
}

#[test]
fn a_refused_line_writes_nothing() {
    let (mut r, w) = io::pipe().unwrap();
    let (out_r, _out_w) = io::pipe().unwrap();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(w),
        Box::new(out_r),
        Fake::default(),
        config(),
    );
    for bad in [Out::Raw("oops".into()), Out::Say("x ".into())] {
        assert!(matches!(
            d.execute(bad),
            Err(ToyError::Send(SendFault::Unencodable(_)))
        ));
    }
    assert_eq!(d.execute(Out::Say("fine".into())), Ok(1));
    assert_eq!(d.protocol().sent, 1);
    d.close_input();
    let mut got = String::new();
    r.read_to_string(&mut got).unwrap();
    // Byte for byte: only the line that decoded back, and its newline.
    assert_eq!(got, "say fine\n");
    assert_eq!(d.next_event(Duration::ZERO), Some(Ev::Sent("fine".into())));
    assert_eq!(d.execute(Out::Say("late".into())), Err(ToyError::Closed));
}

// ----------------------------------------------------------------- reader

fn lines(input: &[u8], max: usize) -> Vec<Result<String, &'static str>> {
    let mut r = io::Cursor::new(input.to_vec());
    let mut out = vec![];
    let mut buf = vec![];
    loop {
        buf.clear();
        match read_line(&mut r, &mut buf, max).unwrap() {
            LineRead::Eof => return out,
            LineRead::Line => out.push(Ok(String::from_utf8(buf.clone()).unwrap())),
            LineRead::TooLong => out.push(Err("too long")),
        }
    }
}

#[test]
fn reading_is_bounded() {
    assert_eq!(
        lines(b"ab\ncd\nlast", 4),
        vec![Ok("ab".into()), Ok("cd".into()), Ok("last".into())]
    );
    assert_eq!(
        lines(b"abcdef\nok\n", 4),
        vec![Err("too long"), Ok("ok".into())]
    );
    assert_eq!(lines(b"abcd\n", 4), vec![Ok("abcd".into())]);
}

#[test]
fn the_reader_reports_violations_and_end_of_file() {
    let out = b"ok a\n\nnot ok\n\xff\nok b\n";
    let rx = spawn_reader::<Toy>(Box::new(io::Cursor::new(out.to_vec())), 1024, 4);
    let got: Vec<Inbound<Toy>> = rx.iter().collect();
    assert!(matches!(&got[0], Inbound::Message(m) if m == "a"));
    assert!(matches!(
        &got[1],
        Inbound::Violation(Violation::Undecodable(_))
    ));
    assert!(matches!(&got[2], Inbound::Violation(Violation::NotUtf8)));
    assert!(matches!(&got[3], Inbound::Message(m) if m == "b"));
    assert!(matches!(got[4], Inbound::Closed));
    assert_eq!(got.len(), 5);
}

#[test]
fn an_overlong_line_drains_the_rest() {
    let mut out = vec![b'x'; 100];
    out.extend_from_slice(b"\nok a\n");
    let rx = spawn_reader::<Toy>(Box::new(io::Cursor::new(out)), 10, 4);
    let got: Vec<Inbound<Toy>> = rx.iter().collect();
    assert!(matches!(
        got[0],
        Inbound::Violation(Violation::LineTooLong { limit: 10 })
    ));
    assert!(matches!(got[1], Inbound::Closed));
    assert_eq!(got.len(), 2);
}

#[test]
fn a_full_queue_stops_the_reader() {
    let total = 20;
    let reads = Arc::new(AtomicUsize::new(0));
    let out = Counted {
        lines: (0..total)
            .map(|i| format!("ok {i}\n").into_bytes())
            .collect(),
        reads: reads.clone(),
    };
    let (_in_r, in_w) = io::pipe().unwrap();
    let cfg = Config {
        queue: 2,
        ..config()
    };
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(in_w),
        Box::new(out),
        Fake::default(),
        cfg,
    );
    std::thread::sleep(Duration::from_millis(200));
    // The queue's two, and the one the reader holds while it waits.
    let held = reads.load(Ordering::SeqCst);
    assert!(
        held <= cfg.queue + 1,
        "read {held} lines with nobody asking"
    );
    // Nothing becomes an event until it is asked for.
    assert_eq!(d.pending_events(), 0);
    for i in 0..total {
        assert_eq!(
            d.next_event(Duration::from_secs(5)),
            Some(Ev::Got(i.to_string()))
        );
    }
    assert_eq!(d.next_event(Duration::from_secs(5)), Some(Ev::OutputClosed));
    assert_eq!(reads.load(Ordering::SeqCst), total);
}

#[test]
fn next_event_waits_no_longer_than_its_limit() {
    let (_in_r, in_w) = io::pipe().unwrap();
    let (out_r, _out_w) = io::pipe().unwrap();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(in_w),
        Box::new(out_r),
        Fake::default(),
        config(),
    );
    let t = Instant::now();
    assert_eq!(d.next_event(Duration::from_millis(100)), None);
    let took = t.elapsed();
    assert!(took >= Duration::from_millis(100) && took < Duration::from_secs(2));
}

// ----------------------------------------------------------------- writer

#[test]
fn the_writer_writes_lines_and_closes() {
    let (r, w) = io::pipe().unwrap();
    let mut writer = Writer::spawn(Box::new(w));
    writer.write(line("hi"), Duration::from_secs(5)).unwrap();
    writer.close();
    let mut got = String::new();
    BufReader::new(r).read_to_string(&mut got).unwrap();
    assert_eq!(got, "say hi\n");
}

#[test]
fn a_blocked_write_times_out_and_the_next_is_refused() {
    // Nobody reads the pipe, so a large write blocks.
    let (_r, w) = io::pipe().unwrap();
    let writer = Writer::spawn(Box::new(w));
    assert!(matches!(
        writer.write(line(&"x".repeat(1 << 20)), Duration::from_millis(200)),
        Err(WriteError::TimedOut)
    ));
    // The writer is still busy, so the next write is refused at once and
    // never queued.
    let t = Instant::now();
    assert!(matches!(
        writer.write(line("y"), Duration::from_secs(5)),
        Err(WriteError::Busy)
    ));
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn back_to_back_writes_are_never_refused_as_busy() {
    let (r, w) = io::pipe().unwrap();
    let mut writer = Writer::spawn(Box::new(w));
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        BufReader::new(r).read_to_string(&mut s).map(|_| s)
    });
    for i in 0..500 {
        writer
            .write(line(&i.to_string()), Duration::from_secs(5))
            .unwrap();
    }
    writer.close();
    assert_eq!(reader.join().unwrap().unwrap().lines().count(), 500);
}

#[test]
fn a_write_past_its_deadline_is_a_violation() {
    // Nobody reads the harness's input.
    let (_in_r, in_w) = io::pipe().unwrap();
    let (out_r, _out_w) = io::pipe().unwrap();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(in_w),
        Box::new(out_r),
        Fake::default(),
        Config {
            write_timeout: Duration::from_millis(200),
            ..config()
        },
    );
    let t = Instant::now();
    let r = d.execute(Out::Say("x".repeat(1 << 20)));
    assert!(t.elapsed() < Duration::from_secs(2));
    assert!(
        matches!(r, Err(ToyError::Send(SendFault::WriteUncertain(_)))),
        "{r:?}"
    );
    // Not committed; reported as a violation, and nothing more is written.
    assert_eq!(d.protocol().sent, 0);
    assert!(matches!(
        d.next_event(Duration::ZERO),
        Some(Ev::Violation(Violation::WriteUncertain(_)))
    ));
    assert_eq!(d.execute(Out::Say("y".into())), Err(ToyError::Violated));
}

/// Input that refuses every write. Not a pipe with its reader dropped: a
/// child another test is starting can hold a copy of that reader for a moment,
/// and the write then succeeds.
struct Broken;

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_write_closes_the_input() {
    let (out_r, _out_w) = io::pipe().unwrap();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(Broken),
        Box::new(out_r),
        Fake::default(),
        config(),
    );
    assert!(matches!(
        d.execute(Out::Say("x".into())),
        Err(ToyError::Send(SendFault::WriteFailed(_)))
    ));
    assert_eq!(d.execute(Out::Say("y".into())), Err(ToyError::Closed));
}

// ------------------------------------------------------------------- exit

#[test]
fn an_exit_comes_after_the_output_written_before_it() {
    let (_in_r, in_w) = io::pipe().unwrap();
    let (out_r, mut out_w) = io::pipe().unwrap();
    let fake = Fake::default();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(in_w),
        Box::new(out_r),
        fake.clone(),
        Config {
            exit_grace: Duration::from_secs(5),
            ..config()
        },
    );
    out_w.write_all(b"ok one\nok two\n").unwrap();
    fake.exit_with(ProcessExit::Code(0));
    drop(out_w);
    let mut got = vec![];
    while let Some(e) = d.next_event(Duration::from_secs(5)) {
        got.push(e);
    }
    assert_eq!(
        got,
        vec![
            Ev::Got("one".into()),
            Ev::Got("two".into()),
            Ev::OutputClosed,
            Ev::Exited(ProcessExit::Code(0)),
        ]
    );
}

#[test]
fn an_exit_mid_read_is_reported_after_the_grace() {
    let (_in_r, in_w) = io::pipe().unwrap();
    let (out_r, mut out_w) = io::pipe().unwrap();
    let fake = Fake::default();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(in_w),
        Box::new(out_r),
        fake.clone(),
        config(),
    );
    // Half a line, then the process exits while something it started keeps
    // its output open.
    out_w.write_all(b"ok whole\nok par").unwrap();
    out_w.flush().unwrap();
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Got("whole".into()))
    );
    fake.exit_with(ProcessExit::Signal(9));
    let t = Instant::now();
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Exited(ProcessExit::Signal(9)))
    );
    let waited = t.elapsed();
    assert!(
        waited >= config().exit_grace && waited < Duration::from_secs(2),
        "{waited:?}"
    );
    // The rest still arrives, and then nothing more can.
    out_w.write_all(b"tial").unwrap();
    drop(out_w);
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Got("partial".into()))
    );
    assert_eq!(d.next_event(Duration::from_secs(5)), Some(Ev::OutputClosed));
    let t = Instant::now();
    assert_eq!(d.next_event(Duration::from_secs(5)), None);
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[test]
fn stop_ends_the_process_once() {
    let (_in_r, in_w) = io::pipe().unwrap();
    let (out_r, mut out_w) = io::pipe().unwrap();
    let fake = Fake::default();
    let mut d = Driver::new(
        ToyProtocol::default(),
        Box::new(in_w),
        Box::new(out_r),
        fake.clone(),
        config(),
    );
    out_w.write_all(b"ok a\n").unwrap();
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Got("a".into()))
    );
    fake.exit_with(ProcessExit::Code(3));
    assert_eq!(d.stop(), Some(Some(ProcessExit::Code(3))));
    assert_eq!(d.protocol().stopped, Some(Some(ProcessExit::Code(3))));
    assert_eq!(d.pid(), None);
    assert_eq!(d.stop(), None);
    assert_eq!(d.execute(Out::Say("x".into())), Err(ToyError::Closed));
    // Stopped: the exit is not reported again as an event.
    drop(out_w);
    assert_eq!(d.next_event(Duration::from_secs(5)), Some(Ev::OutputClosed));
    assert_eq!(d.next_event(Duration::from_millis(50)), None);
}

// ------------------------------------------------------------ child process

#[test]
fn a_spawned_child_round_trips_and_exits() {
    let t = Transport::spawn(std::process::Command::new("cat")).unwrap();
    let mut d = Driver::open(ToyProtocol::default(), t, config());
    assert!(d.pid().is_some());
    assert_eq!(d.execute(Out::Say("hi".into())), Ok(1));
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Sent("hi".into()))
    );
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Got("hi".into()))
    );
    d.close_input();
    assert_eq!(d.next_event(Duration::from_secs(5)), Some(Ev::OutputClosed));
    assert_eq!(
        d.next_event(Duration::from_secs(5)),
        Some(Ev::Exited(ProcessExit::Code(0)))
    );
    let s = d.stop().unwrap();
    assert_eq!(s.exit, Some(ProcessExit::Code(0)));
    assert!(!s.was_running);
    assert_eq!(s.containment, Containment::NotContained);
}

/// Input whose process ends, with code 0, when it is closed.
struct EndsProcess(Fake);

impl Write for EndsProcess {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for EndsProcess {
    fn drop(&mut self) {
        self.0.exit_with(ProcessExit::Code(0));
    }
}

/// A process whose stop first waits for it to end by itself, so what it finds
/// does not depend on timing.
#[derive(Debug)]
struct StopsLate(Fake);

impl Process for StopsLate {
    fn pid(&self) -> Option<i32> {
        self.0.pid()
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        self.0.exit(limit)
    }

    fn stop(mut self: Box<Self>) -> Stopped {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut exit = None;
        while exit.is_none() && Instant::now() < deadline {
            exit = self.0.exit(Duration::from_millis(5));
        }
        Stopped {
            exit,
            was_running: exit.is_none(),
            containment: Containment::NotContained,
        }
    }
}

fn ending_on_close(fake: &Fake) -> Driver<ToyProtocol, Box<dyn Process>> {
    Driver::new(
        ToyProtocol::default(),
        Box::new(EndsProcess(fake.clone())),
        Box::new(io::empty()),
        Box::new(StopsLate(fake.clone())) as Box<dyn Process>,
        config(),
    )
}

#[test]
fn a_process_that_ends_as_stop_closes_its_input_was_running() {
    let s = ending_on_close(&Fake::default()).stop().unwrap();
    assert!(s.was_running);
    assert_eq!(s.exit, Some(ProcessExit::Code(0)));
}

#[test]
fn a_process_that_ended_before_stop_was_not_running() {
    // Noticed only by the stop.
    let fake = Fake::default();
    let mut d = ending_on_close(&fake);
    fake.exit_with(ProcessExit::Code(3));
    assert!(!d.stop().unwrap().was_running);
    // Noticed earlier and held, not yet reported.
    let fake = Fake::default();
    let mut d = ending_on_close(&fake);
    fake.exit_with(ProcessExit::Code(3));
    d.exit_seen = Some((ProcessExit::Code(3), Instant::now()));
    assert!(!d.stop().unwrap().was_running);
}

#[test]
fn a_hung_child_is_killed_on_stop() {
    let mut cmd = std::process::Command::new("sleep");
    cmd.arg("30");
    let t = Transport::spawn(cmd).unwrap();
    let mut d = Driver::open(ToyProtocol::default(), t, config());
    assert_eq!(d.next_event(Duration::from_millis(50)), None);
    let started = Instant::now();
    let s = d.stop().unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(s.was_running);
    assert_eq!(s.exit, Some(ProcessExit::Signal(9)));
    assert_eq!(s.containment, Containment::NotContained);
}
