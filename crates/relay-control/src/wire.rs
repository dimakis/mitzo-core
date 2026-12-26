//! The channel as lines of JSON, for a relay run as its own process.
//!
//! The host starts the relay with pipes on its standard input and output.
//! Standard input first carries the relay's enrolment frame (unchanged, and
//! not part of this module); after the enrolment's `end` line it carries
//! [`AnswerFrame`]s. Standard output carries [`RelayFrame`]s. One frame is
//! one JSON object on one line of at most [`MAX_LINE`] bytes, and every
//! frame carries `"v": 2`.
//!
//! ```text
//! relay -> host  {"v":2,"type":"ready","port":49152}
//! relay -> host  {"v":2,"type":"ask","id":1,"route":"messages","unit":"requests","amount":1}
//! host -> relay  {"v":2,"type":"answer","id":1,"answer":"yes"}
//! relay -> host  {"v":2,"type":"report","id":1,"unit":"requests","amount":1,"outcome":{"kind":"completed","upstream_status":200}}
//! relay -> host  {"v":2,"type":"ask","id":2,"route":"messages","unit":"requests","amount":1}
//! host -> relay  {"v":2,"type":"answer","id":2,"answer":"no","reason":"daily_cap"}
//! relay -> host  {"v":2,"type":"refused_locally","reason":"credential_expired"}
//! relay -> host  {"v":2,"type":"final","unit":"requests","asks":2,"yes":1,...}
//! ```
//!
//! Field order is not significant. A frame must be in its canonical form:
//! every field present (an absent value is `null`) and no other field.
//!
//! The host closing the relay's standard input stops the relay, which then
//! sends its final frame and exits. Unknown fields, unknown types, another
//! version and over-long lines are refused on both sides: each side is a
//! fixed program, so anything unexpected is a defect, not an extension.
//!
//! [`HostEnd`] is the host's driver: it reads the relay's frames, checks
//! their order, calls a [`RelayHost`] and writes the answers, so a host
//! implements the trait once for embedded and out-of-process relays.

use crate::{
    Answer, Ask, FinalReport, LocalReason, LocalRefusal, NoReason, RelayHost, Report, Unit,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::io::{self, BufRead, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};

/// The protocol version every frame carries. Version 2 added `reset_at` to
/// an `upstream_refused` outcome; a peer on version 1 is refused with
/// `control_version`, not misread.
pub const VERSION: u64 = 2;
/// Longest frame, in bytes, without its newline.
pub const MAX_LINE: usize = 4096;

/// A frame from the relay to its host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RelayFrame {
    /// The relay is listening on `127.0.0.1:port`. Always the first frame.
    Ready {
        port: u16,
    },
    Ask(Ask),
    Report(Report),
    RefusedLocally(LocalRefusal),
    /// The last frame.
    Final(FinalReport),
}

/// A frame from the host to the relay: the answer to one ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnswerFrame {
    pub id: u64,
    pub answer: Answer,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum YesNo {
    Yes,
    No,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum HostWire {
    Answer {
        id: u64,
        answer: YesNo,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<NoReason>,
    },
}

/// Why a frame or the channel was refused. Each has a fixed code and holds
/// no frame text, so it can be logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// Reading or writing the pipe failed.
    Io(io::ErrorKind),
    /// A line longer than [`MAX_LINE`].
    LineTooLong,
    /// The pipe ended in the middle of a line.
    Truncated,
    /// Not UTF-8, not JSON, or not a JSON object.
    NotJson,
    /// `v` missing or not [`VERSION`].
    Version,
    /// A JSON object that is not a frame of this protocol.
    Shape,
    /// A well-formed frame out of order: the named rule was broken.
    Protocol(&'static str),
    /// The relay's output ended before its final frame.
    EndedWithoutFinal,
}

impl WireError {
    pub fn code(&self) -> &'static str {
        match self {
            WireError::Io(_) => "control_io",
            WireError::LineTooLong => "control_line_too_long",
            WireError::Truncated => "control_truncated",
            WireError::NotJson => "control_not_json",
            WireError::Version => "control_version",
            WireError::Shape => "control_shape",
            WireError::Protocol(rule) => rule,
            WireError::EndedWithoutFinal => "control_ended_without_final",
        }
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for WireError {}

fn with_version(v: Value) -> String {
    let mut out = Map::new();
    out.insert("v".into(), Value::from(VERSION));
    if let Value::Object(m) = v {
        out.extend(m);
    }
    let mut line = Value::Object(out).to_string();
    line.push('\n');
    line
}

fn without_version(line: &str) -> Result<Value, WireError> {
    let Ok(Value::Object(mut m)) = serde_json::from_str::<Value>(line) else {
        return Err(WireError::NotJson);
    };
    match m.remove("v") {
        Some(v) if v.as_u64() == Some(VERSION) => Ok(Value::Object(m)),
        _ => Err(WireError::Version),
    }
}

/// One relay frame as a line, with its newline.
pub fn encode_relay(frame: &RelayFrame) -> String {
    // Every field is a number or a fixed string, so this cannot fail.
    with_version(serde_json::to_value(frame).unwrap_or(Value::Null))
}

/// Parse one relay frame line, without its newline. The frame must be in
/// its canonical form: encoding it again gives the same object, so no field
/// can be ignored on the way in (serde does not refuse extra fields on a
/// variant with no fields).
pub fn decode_relay(line: &str) -> Result<RelayFrame, WireError> {
    let value = without_version(line)?;
    let frame: RelayFrame = serde_json::from_value(value.clone()).map_err(|_| WireError::Shape)?;
    if serde_json::to_value(&frame).ok() != Some(value) {
        return Err(WireError::Shape);
    }
    if let RelayFrame::Report(report) = &frame
        && !report.outcome.is_consistent()
    {
        return Err(WireError::Shape);
    }
    Ok(frame)
}

/// One answer frame as a line, with its newline.
pub fn encode_answer(frame: &AnswerFrame) -> String {
    let (answer, reason) = match frame.answer {
        Answer::Yes => (YesNo::Yes, None),
        Answer::No(r) => (YesNo::No, Some(r)),
    };
    let wire = HostWire::Answer {
        id: frame.id,
        answer,
        reason,
    };
    with_version(serde_json::to_value(wire).unwrap_or(Value::Null))
}

/// Parse one answer frame line, without its newline. A yes carries no
/// reason and a no must carry one.
pub fn decode_answer(line: &str) -> Result<AnswerFrame, WireError> {
    let value = without_version(line)?;
    let HostWire::Answer { id, answer, reason } =
        serde_json::from_value(value.clone()).map_err(|_| WireError::Shape)?;
    let answer = match (answer, reason) {
        (YesNo::Yes, None) => Answer::Yes,
        (YesNo::No, Some(r)) => Answer::No(r),
        _ => return Err(WireError::Shape),
    };
    if id == 0 {
        return Err(WireError::Shape);
    }
    let frame = AnswerFrame { id, answer };
    // Canonical form, as for relay frames: `"reason": null` on a yes, for
    // one, would decode but is not what the encoder writes.
    if without_version(encode_answer(&frame).trim_end()).ok() != Some(value) {
        return Err(WireError::Shape);
    }
    Ok(frame)
}

/// Read one line of at most [`MAX_LINE`] bytes, without its newline.
/// `Ok(None)` at a clean end of input.
pub fn read_line<R: BufRead>(r: &mut R) -> Result<Option<String>, WireError> {
    let mut buf = Vec::new();
    let n = r
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)
        .map_err(|e| WireError::Io(e.kind()))?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() != Some(&b'\n') {
        return Err(if buf.len() > MAX_LINE {
            WireError::LineTooLong
        } else {
            WireError::Truncated
        });
    }
    buf.pop();
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| WireError::NotJson)
}

/// Where a host writes its answers: the relay's standard input, after the
/// enrolment frame. Clones share it, so the host can close it (which stops
/// the relay) while a [`HostEnd`] is serving on another thread. Answers
/// after the close are dropped: the relay refuses those requests itself.
#[derive(Debug)]
pub struct AnswerSink<W>(Arc<Mutex<Option<W>>>);

impl<W> Clone for AnswerSink<W> {
    fn clone(&self) -> Self {
        AnswerSink(self.0.clone())
    }
}

impl<W: Write> AnswerSink<W> {
    pub fn new(writer: W) -> Self {
        AnswerSink(Arc::new(Mutex::new(Some(writer))))
    }

    fn lock(&self) -> MutexGuard<'_, Option<W>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Close the relay's input, which tells it to stop. Returns the writer,
    /// if it was still open, for the caller to drop.
    pub fn close(&self) -> Option<W> {
        self.lock().take()
    }

    fn send(&self, frame: &AnswerFrame) -> Result<(), WireError> {
        let mut w = self.lock();
        let Some(w) = w.as_mut() else {
            return Ok(());
        };
        w.write_all(encode_answer(frame).as_bytes())
            .and_then(|_| w.flush())
            .map_err(|e| WireError::Io(e.kind()))
    }
}

/// The host's end of one relay's channel.
///
/// It enforces the protocol's order, so the [`RelayHost`] it drives can
/// rely on it: `ready` first, and once ([`HostEnd::wait_ready`] reads it,
/// and [`HostEnd::serve`] refuses to start without it); ask IDs increasing;
/// each ask one request; one report for each yes and none otherwise; each
/// local refusal reason at most once; nothing after `final`, which must be
/// followed by the end of the relay's output. A relay that breaks a rule is
/// a defect, and the call returns [`WireError::Protocol`] naming the rule.
/// Asks are answered one at a time, in the order they arrive.
#[derive(Debug)]
pub struct HostEnd<R, W> {
    reader: R,
    sink: AnswerSink<W>,
    ready_seen: bool,
    last_ask: u64,
    outstanding: HashSet<u64>,
    local_seen: HashSet<LocalReason>,
}

impl<R: BufRead, W: Write> HostEnd<R, W> {
    /// `reader` is the relay's standard output.
    pub fn new(reader: R, sink: AnswerSink<W>) -> Self {
        HostEnd {
            reader,
            sink,
            ready_seen: false,
            last_ask: 0,
            outstanding: HashSet::new(),
            local_seen: HashSet::new(),
        }
    }

    fn next(&mut self) -> Result<Option<RelayFrame>, WireError> {
        match read_line(&mut self.reader)? {
            None => Ok(None),
            Some(line) => decode_relay(&line).map(Some),
        }
    }

    /// Wait for the relay's `ready` frame and return its port.
    pub fn wait_ready(&mut self) -> Result<u16, WireError> {
        if self.ready_seen {
            return Err(WireError::Protocol("control_ready_repeated"));
        }
        match self.next()? {
            Some(RelayFrame::Ready { port }) if port != 0 => {
                self.ready_seen = true;
                Ok(port)
            }
            Some(_) => Err(WireError::Protocol("control_ready_expected")),
            None => Err(WireError::EndedWithoutFinal),
        }
    }

    /// Serve the relay until its final frame and the end of its output.
    /// [`HostEnd::wait_ready`] must have returned first. The final report
    /// is returned after [`RelayHost::finish`] was called with it; a frame
    /// after it is a protocol violation.
    pub fn serve(&mut self, host: &dyn RelayHost) -> Result<FinalReport, WireError> {
        if !self.ready_seen {
            return Err(WireError::Protocol("control_ready_expected"));
        }
        loop {
            let Some(frame) = self.next()? else {
                return Err(WireError::EndedWithoutFinal);
            };
            match frame {
                RelayFrame::Ready { .. } => {
                    return Err(WireError::Protocol("control_ready_repeated"));
                }
                RelayFrame::Ask(ask) => {
                    if !ask.is_valid() {
                        return Err(WireError::Protocol("control_ask_invalid"));
                    }
                    if ask.id <= self.last_ask {
                        return Err(WireError::Protocol("control_ask_id_not_increasing"));
                    }
                    self.last_ask = ask.id;
                    let answer = host.ask(&ask);
                    if answer == Answer::Yes {
                        self.outstanding.insert(ask.id);
                    }
                    self.sink.send(&AnswerFrame { id: ask.id, answer })?;
                }
                RelayFrame::Report(report) => {
                    if report.unit != Unit::Requests || report.amount != 1 {
                        return Err(WireError::Protocol("control_report_invalid"));
                    }
                    if !self.outstanding.remove(&report.id) {
                        return Err(WireError::Protocol("control_report_without_yes"));
                    }
                    host.report(&report);
                }
                RelayFrame::RefusedLocally(refusal) => {
                    if !self.local_seen.insert(refusal.reason) {
                        return Err(WireError::Protocol("control_refused_locally_repeated"));
                    }
                    host.refused_locally(&refusal);
                }
                RelayFrame::Final(last) => {
                    host.finish(&last);
                    // The relay exits after its final frame; anything more
                    // is a defect.
                    return match read_line(&mut self.reader)? {
                        None => Ok(last),
                        Some(_) => Err(WireError::Protocol("control_frame_after_final")),
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalBudget, NotForwarded, Outcome, Route, UpstreamRefusal};

    fn roundtrip(f: RelayFrame) {
        let line = encode_relay(&f);
        assert!(line.ends_with('\n'));
        assert!(line.contains("\"v\":2"), "{line}");
        assert_eq!(decode_relay(line.trim_end()).unwrap(), f, "{line}");
    }

    #[test]
    fn every_relay_frame_round_trips() {
        roundtrip(RelayFrame::Ready { port: 40000 });
        roundtrip(RelayFrame::Ask(Ask::request(7, Route::CountTokens)));
        for outcome in [
            Outcome::Completed {
                upstream_status: 200,
            },
            Outcome::UpstreamRefused {
                reason: UpstreamRefusal::PermissionRefused,
                upstream_status: 403,
                reset_at: None,
            },
            Outcome::UpstreamRefused {
                reason: UpstreamRefusal::LimitReached,
                upstream_status: 429,
                reset_at: Some(1_800_000_000),
            },
            Outcome::UpstreamError {
                upstream_status: None,
            },
            Outcome::UpstreamError {
                upstream_status: Some(302),
            },
            Outcome::UpstreamTimeout,
            Outcome::ClientGone,
            Outcome::ResponseTooLarge,
            Outcome::NotForwarded {
                reason: NotForwarded::AnswerLate,
            },
        ] {
            roundtrip(RelayFrame::Report(Report::request(3, outcome)));
        }
        roundtrip(RelayFrame::RefusedLocally(LocalRefusal {
            reason: LocalReason::CredentialExpired,
        }));
        roundtrip(RelayFrame::Final(FinalReport {
            asks: 4,
            yes: 2,
            no: 1,
            unanswered: 1,
            late_yes: 1,
            reported: 1,
            in_flight: 1,
            ..FinalReport::default()
        }));
    }

    #[test]
    fn only_limit_reached_carries_a_reset_time() {
        for reason in ["credential_refused", "permission_refused"] {
            let line = format!(
                r#"{{"v":2,"type":"report","id":3,"unit":"requests","amount":1,"outcome":{{"kind":"upstream_refused","reason":"{reason}","upstream_status":401,"reset_at":1800000000}}}}"#
            );
            assert_eq!(decode_relay(&line), Err(WireError::Shape), "{line}");
        }
        let limit = r#"{"v":2,"type":"report","id":3,"unit":"requests","amount":1,"outcome":{"kind":"upstream_refused","reason":"limit_reached","upstream_status":429,"reset_at":1800000000}}"#;
        assert!(decode_relay(limit).is_ok());
    }

    #[test]
    fn the_wire_names_are_the_notes() {
        assert_eq!(
            encode_relay(&RelayFrame::Ask(Ask::request(1, Route::Messages))),
            "{\"amount\":1,\"id\":1,\"route\":\"messages\",\"type\":\"ask\",\"unit\":\"requests\",\"v\":2}\n"
        );
        // Every route's spelling, which the kernel's side depends on.
        for (route, name) in [
            (Route::Messages, "messages"),
            (Route::CountTokens, "count_tokens"),
            (Route::ModelsList, "models_list"),
            (Route::ModelGet, "model_get"),
            (Route::ChatCompletions, "chat_completions"),
            (Route::Responses, "responses"),
        ] {
            let line = encode_relay(&RelayFrame::Ask(Ask::request(2, route)));
            assert!(line.contains(&format!("\"route\":\"{name}\"")), "{line}");
            assert_eq!(
                decode_relay(line.trim_end()),
                Ok(RelayFrame::Ask(Ask::request(2, route)))
            );
        }
        assert_eq!(
            encode_answer(&AnswerFrame {
                id: 2,
                answer: Answer::No(NoReason::DailyCap)
            }),
            "{\"answer\":\"no\",\"id\":2,\"reason\":\"daily_cap\",\"type\":\"answer\",\"v\":2}\n"
        );
        // A missing optional field is not the canonical form.
        assert_eq!(
            decode_relay(
                r#"{"v":2,"type":"report","id":1,"unit":"requests","amount":1,"outcome":{"kind":"upstream_error"}}"#
            ),
            Err(WireError::Shape)
        );
    }

    #[test]
    fn answers_round_trip_and_odd_answers_are_refused() {
        for answer in [
            Answer::Yes,
            Answer::No(NoReason::SessionBudget),
            Answer::No(NoReason::DailyCap),
            Answer::No(NoReason::GateClosed),
            Answer::No(NoReason::Capacity),
        ] {
            let f = AnswerFrame { id: 9, answer };
            assert_eq!(decode_answer(encode_answer(&f).trim_end()).unwrap(), f);
        }
        for bad in [
            r#"{"v":2,"type":"answer","id":1,"answer":"yes","reason":"daily_cap"}"#,
            r#"{"v":2,"type":"answer","id":1,"answer":"no"}"#,
            r#"{"v":2,"type":"answer","id":1,"answer":"no","reason":"tired"}"#,
            r#"{"v":2,"type":"answer","id":0,"answer":"yes"}"#,
            r#"{"v":2,"type":"answer","id":1,"answer":"maybe"}"#,
            r#"{"v":2,"type":"answer","id":1,"answer":"yes","extra":1}"#,
            r#"{"v":2,"type":"ask","id":1,"route":"messages","unit":"requests","amount":1}"#,
        ] {
            assert_eq!(decode_answer(bad), Err(WireError::Shape), "{bad}");
        }
        assert_eq!(
            decode_answer(r#"{"type":"answer","id":1,"answer":"yes"}"#),
            Err(WireError::Version)
        );
        assert_eq!(
            decode_answer(r#"{"v":1,"type":"answer","id":1,"answer":"yes"}"#),
            Err(WireError::Version)
        );
        assert_eq!(decode_answer("[1]"), Err(WireError::NotJson));
        assert_eq!(decode_answer("yes"), Err(WireError::NotJson));
    }

    #[test]
    fn unknown_relay_frames_and_fields_are_refused() {
        for bad in [
            r#"{"v":2,"type":"hello"}"#,
            r#"{"v":2,"type":"ready","port":1,"extra":true}"#,
            r#"{"v":2,"type":"ask","id":1,"route":"messages","unit":"tokens","amount":1}"#,
            r#"{"v":2,"type":"ask","id":1,"route":"other","unit":"requests","amount":1}"#,
            r#"{"v":2,"type":"report","id":1,"unit":"requests","amount":1,"outcome":{"kind":"completed"}}"#,
            r#"{"v":2,"type":"report","id":1,"unit":"requests","amount":1,"outcome":{"kind":"client_gone","x":1}}"#,
            r#"{"v":2,"type":"refused_locally","reason":"tired"}"#,
        ] {
            assert_eq!(decode_relay(bad), Err(WireError::Shape), "{bad}");
        }
    }

    #[test]
    fn lines_are_bounded_and_must_end() {
        let long = format!("{}\n", "x".repeat(MAX_LINE + 1));
        assert_eq!(read_line(&mut long.as_bytes()), Err(WireError::LineTooLong));
        let exact = format!("{}\n", "x".repeat(MAX_LINE));
        assert_eq!(
            read_line(&mut exact.as_bytes()).unwrap().unwrap().len(),
            MAX_LINE
        );
        assert_eq!(read_line(&mut &b"abc"[..]), Err(WireError::Truncated));
        assert_eq!(read_line(&mut &b""[..]), Ok(None));
        assert_eq!(read_line(&mut &b"\xff\n"[..]), Err(WireError::NotJson));
    }

    fn frames(fs: &[RelayFrame]) -> Vec<u8> {
        fs.iter().map(encode_relay).collect::<String>().into_bytes()
    }

    fn serve(
        input: &[RelayFrame],
        cap: u64,
    ) -> (Result<FinalReport, WireError>, String, LocalBudget) {
        let bytes = frames(input);
        let host = LocalBudget::new(cap);
        let sink = AnswerSink::new(Vec::new());
        let mut end = HostEnd::new(&bytes[..], sink.clone());
        let r = end.wait_ready().and_then(|p| {
            assert_eq!(p, 41000);
            end.serve(&host)
        });
        let answers = sink.close().unwrap();
        (r, String::from_utf8(answers).unwrap(), host)
    }

    fn ask(id: u64) -> RelayFrame {
        RelayFrame::Ask(Ask::request(id, Route::Messages))
    }

    fn report(id: u64) -> RelayFrame {
        RelayFrame::Report(Report::request(
            id,
            Outcome::Completed {
                upstream_status: 200,
            },
        ))
    }

    const READY: RelayFrame = RelayFrame::Ready { port: 41000 };

    #[test]
    fn host_end_drives_a_host_through_a_launch() {
        let last = FinalReport {
            asks: 2,
            yes: 1,
            no: 1,
            reported: 1,
            ..FinalReport::default()
        };
        let expired = LocalRefusal {
            reason: LocalReason::CredentialExpired,
        };
        let (r, answers, host) = serve(
            &[
                READY,
                ask(1),
                report(1),
                RelayFrame::RefusedLocally(expired),
                ask(2),
                RelayFrame::Final(last),
            ],
            1,
        );
        assert_eq!(r, Ok(last));
        let lines: Vec<_> = answers.lines().map(|l| decode_answer(l).unwrap()).collect();
        assert_eq!(
            lines,
            vec![
                AnswerFrame {
                    id: 1,
                    answer: Answer::Yes
                },
                AnswerFrame {
                    id: 2,
                    answer: Answer::No(NoReason::SessionBudget)
                },
            ]
        );
        let s = host.state();
        assert_eq!(s.asks.len(), 2);
        assert_eq!(s.reports.len(), 1);
        assert_eq!(s.local_refusals, vec![expired]);
        assert_eq!(s.finals, vec![last]);
    }

    #[test]
    fn host_end_refuses_a_relay_that_breaks_the_order() {
        let fin = RelayFrame::Final(FinalReport::default());
        let expired = RelayFrame::RefusedLocally(LocalRefusal {
            reason: LocalReason::CredentialExpired,
        });
        let mut two = Ask::request(1, Route::Messages);
        two.amount = 2;
        let cases: Vec<(Vec<RelayFrame>, &str)> = vec![
            (vec![READY, READY], "control_ready_repeated"),
            (vec![READY, ask(2), ask(2)], "control_ask_id_not_increasing"),
            (vec![READY, ask(2), ask(1)], "control_ask_id_not_increasing"),
            (vec![READY, ask(0)], "control_ask_invalid"),
            (vec![READY, RelayFrame::Ask(two)], "control_ask_invalid"),
            (vec![READY, report(1)], "control_report_without_yes"),
            (
                vec![READY, ask(1), report(1), report(1)],
                "control_report_without_yes",
            ),
            (
                vec![READY, expired.clone(), expired],
                "control_refused_locally_repeated",
            ),
            (
                vec![READY, ask(1), ask(2), report(2), fin.clone()],
                "control_report_without_yes",
            ),
        ];
        for (input, rule) in cases {
            // Budget 1: the second ask is answered no, so its report has no yes.
            let (r, _, _) = serve(&input, 1);
            assert_eq!(r, Err(WireError::Protocol(rule)), "{input:?}");
        }
        let (r, _, host) = serve(&[READY, ask(1)], 1);
        assert_eq!(r, Err(WireError::EndedWithoutFinal));
        assert!(host.state().finals.is_empty());

        let bytes = frames(&[ask(1)]);
        let mut end = HostEnd::new(&bytes[..], AnswerSink::new(Vec::new()));
        assert_eq!(
            end.wait_ready(),
            Err(WireError::Protocol("control_ready_expected"))
        );
    }

    #[test]
    fn serve_needs_ready_first_and_the_end_of_output_after_final() {
        let host = LocalBudget::new(1);
        // Without wait_ready, serve refuses to start.
        let bytes = frames(&[READY, RelayFrame::Final(FinalReport::default())]);
        let mut end = HostEnd::new(&bytes[..], AnswerSink::new(Vec::new()));
        assert_eq!(
            end.serve(&host),
            Err(WireError::Protocol("control_ready_expected"))
        );
        // ready, then wait_ready again.
        let mut end = HostEnd::new(&bytes[..], AnswerSink::new(Vec::new()));
        end.wait_ready().unwrap();
        assert_eq!(
            end.wait_ready(),
            Err(WireError::Protocol("control_ready_repeated"))
        );
        // Anything after final.
        let fin = RelayFrame::Final(FinalReport::default());
        let (r, _, _) = serve(&[READY, fin.clone(), ask(1)], 1);
        assert_eq!(r, Err(WireError::Protocol("control_frame_after_final")));
        let (r, _, _) = serve(&[READY, fin.clone(), fin], 1);
        assert_eq!(r, Err(WireError::Protocol("control_frame_after_final")));
    }

    #[test]
    fn answers_must_be_canonical() {
        for bad in [
            r#"{"v":2,"type":"answer","id":1,"answer":"yes","reason":null}"#,
            r#"{"v":2,"type":"answer","id":1.0,"answer":"yes"}"#,
        ] {
            assert_eq!(decode_answer(bad), Err(WireError::Shape), "{bad}");
        }
    }

    #[test]
    fn answers_after_the_host_closed_the_input_are_dropped() {
        let bytes = frames(&[READY, ask(1), RelayFrame::Final(FinalReport::default())]);
        let sink = AnswerSink::new(Vec::new());
        assert!(sink.close().is_some());
        let mut end = HostEnd::new(&bytes[..], sink.clone());
        end.wait_ready().unwrap();
        assert!(end.serve(&LocalBudget::new(1)).is_ok());
        assert!(sink.close().is_none());
    }

    #[test]
    fn a_late_yes_is_reported_and_accepted() {
        let late = RelayFrame::Report(Report::request(
            1,
            Outcome::NotForwarded {
                reason: NotForwarded::AnswerLate,
            },
        ));
        let (r, _, host) = serve(
            &[
                READY,
                ask(1),
                late,
                RelayFrame::Final(FinalReport::default()),
            ],
            5,
        );
        assert!(r.is_ok());
        assert_eq!(host.state().reports.len(), 1);
    }
}
