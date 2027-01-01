//! How a write ends that the relay has begun to send (section 4.7.1): by the
//! provider's own answer (rows W5 and W6a), or with its outcome unknown (row
//! W6). A second answer for a settled write is row W6b.
//!
//! The model builds these rows without a stop: what a stop makes of a write
//! that was released and has no outcome is reserved (README).

use super::{Effect, Kind, Model, OpState, SessionState, TurnState};
use crate::fault::Fault;

/// The parse and validation codes that show that the provider never began to
/// execute a GraphQL request (`W5-not-applied`, case (b)). They are recorded
/// from captures, and none has been captured yet.
const NEVER_EXECUTED: &[&str] = &[];

/// What an error in a GraphQL answer can say, in the judge's words: the types
/// section 4.7.1 names, and a code that no profile lists.
const ERRORS: &[&str] = &[
    "NOT_FOUND",
    "FORBIDDEN",
    "UNPROCESSABLE",
    "INTERNAL",
    "TIMEOUT",
    "unlisted_code",
];

/// What the `data` entry of a GraphQL answer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Data {
    /// A result for the mutation.
    Result,
    /// Null, where the mutation's result would be.
    NullResult,
    /// Null, as a whole.
    Null,
    /// There is no such entry.
    Absent,
}

impl Data {
    /// Parse a scenario's word for it.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "result" => Some(Self::Result),
            "null_result" => Some(Self::NullResult),
            "null" => Some(Self::Null),
            "absent" => Some(Self::Absent),
            _ => None,
        }
    }
}

/// The provider's own answer to a write, as the relay reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Git's report on a push: each ref in the push's order, and whether it
    /// was updated.
    Report(Vec<(String, bool)>),
    /// A GraphQL answer, with the types or codes of its errors.
    Graphql(Data, Vec<&'static str>),
    /// Any other: its HTTP status.
    Status(u16),
}

impl Answer {
    /// The word for an error of a GraphQL answer, if there is such a one.
    pub fn error(text: &str) -> Option<&'static str> {
        ERRORS.iter().find(|known| **known == text).copied()
    }

    /// The status, and each ref's result, as the operation's result has them.
    fn render(&self, with_refs: bool) -> String {
        match self {
            Self::Report(refs) if with_refs => {
                let list: Vec<String> = refs
                    .iter()
                    .map(|(name, ok)| format!("{}:{name}", if *ok { "ok" } else { "ng" }))
                    .collect();
                format!(" status=200 refs={}", list.join(","))
            }
            Self::Report(_) | Self::Graphql(..) => " status=200".to_owned(),
            Self::Status(status) => format!(" status={status}"),
        }
    }
}

impl Model {
    // ----- what the adapter may let the relay say --------------------------

    /// Whether the relay has begun to send the write, and it has no outcome.
    pub fn is_begun(&self, call: &str) -> bool {
        self.find_op(call).is_some_and(|op| {
            self.ops[op].state == OpState::Dispatching && self.begun_at(op).is_some()
        })
    }

    /// Whether the relay can report an answer to the write: it has begun to
    /// send it, and it is still the relay of an open session. Once it has
    /// ended nothing can arrive.
    pub fn is_answerable(&self, call: &str) -> bool {
        self.find_op(call).is_some_and(|op| {
            let o = &self.ops[op];
            let running = self
                .session(&o.session)
                .is_some_and(|x| x.state == SessionState::Open && x.instance == o.instance);
            running && self.begun_at(op).is_some()
        })
    }

    fn begun_at(&self, op: usize) -> Option<u64> {
        self.ops[op].held_write.as_ref()?.begun_at
    }

    // ----- the relay's reports ---------------------------------------------

    /// `relay.sent`: the relay has begun to write the request upstream. It
    /// is no outcome and nothing is recorded; from now on the write can not
    /// end as not sent.
    pub fn write_begun(&mut self, call: &str) -> Effect {
        self.call(|m| {
            if !m.is_released(call) {
                // What was due came first, and ended it (README, reserved).
                return None;
            }
            let op = m.find_op(call).expect("it is released");
            let now = m.now;
            m.held(op).begun_at = Some(now);
            if m.has(Fault::BegunWriteIsCompleted) {
                let pos = m.commit(vec![format!("op.completed {call} status=200")]);
                m.set_state(op, OpState::Completed, pos);
            }
            None
        })
    }

    /// Row W6: the relay lost its connection to the provider before an
    /// answer.
    pub fn upstream_lost(&mut self, call: &str) -> Effect {
        self.call(|m| {
            // What was due came first: its deadline has ended it.
            if m.is_begun(call) {
                let op = m.find_op(call).expect("it has begun");
                m.no_answer(op);
            }
            None
        })
    }

    /// The provider's own answer, as the relay reports it (rows W5, W6a and
    /// W6b).
    pub fn relay_answer(&mut self, call: &str, answer: &Answer) -> Effect {
        self.call(|m| {
            if !m.is_answerable(call) {
                return None;
            }
            let op = m.find_op(call).expect("it can be answered");
            match m.ops[op].state {
                OpState::Dispatching => {
                    let alone = m.held(op).client_gone && m.has(Fault::AnswerNeedsItsClient);
                    let s = m.ops[op].session.clone();
                    let idle =
                        m.running_turn(&s).is_none() && m.has(Fault::AnswerNeedsARunningTurn);
                    if !alone && !idle {
                        m.settle_write(op, answer);
                    }
                }
                OpState::Unknown if m.has(Fault::LateAnswerDropped) => m.count("late_result"),
                OpState::Unknown => m.settle_write(op, answer),
                OpState::Acknowledged if m.has(Fault::AnswerUndoesAcknowledgement) => {
                    m.settle_write(op, answer);
                }
                // Acknowledged, an outcome is final (as row 27).
                OpState::Acknowledged => m.count("late_result"),
                OpState::Completed | OpState::Failed => m.second_answer(op, answer),
                _ => {}
            }
            None
        })
    }

    /// Row W5, or row W6a for a write whose outcome was unknown.
    fn settle_write(&mut self, op: usize, answer: &Answer) {
        let call = self.ops[op].call.clone();
        let late = self.ops[op].state != OpState::Dispatching;
        if matches!(answer, Answer::Status(status) if !(200..300).contains(status))
            && self.has(Fault::RefusalIsNoAnswer)
        {
            self.no_answer(op);
            return;
        }
        let (ok, not_applied) = self.verdict(answer);
        let not_applied = not_applied && !(late && self.has(Fault::LateAnswerLosesNotApplied));
        let state = if ok {
            OpState::Completed
        } else {
            OpState::Failed
        };
        let said = answer.render(!self.has(Fault::RefResultsNotRecorded));
        let tag = if not_applied { " not_applied=true" } else { "" };
        let outcome = state.name();
        let record = if late && !self.has(Fault::LateAnswerIsAFirstResult) {
            format!("op.reconciled {call} outcome={outcome}{said}{tag}")
        } else {
            format!("op.{outcome} {call}{said}{tag}")
        };
        let pos = self.commit(vec![record]);
        self.set_state(op, state, pos);
        let held = self.held(op);
        held.answer = Some(answer.clone());
        held.not_applied = not_applied;
    }

    /// What an answer says: whether the write was applied, and, if it was
    /// not, whether that is shown (`W5-not-applied`).
    fn verdict(&self, answer: &Answer) -> (bool, bool) {
        match answer {
            Answer::Report(refs) => {
                let updated = refs.iter().filter(|(_, ok)| *ok).count();
                let ok = if self.has(Fault::PartialPushFails) {
                    updated == refs.len()
                } else {
                    updated > 0
                };
                (
                    ok,
                    updated == 0 && !self.has(Fault::RefusedPushMayHaveApplied),
                )
            }
            Answer::Graphql(data, errors) => {
                let ok = match data {
                    Data::Result => errors.is_empty() || !self.has(Fault::PartialErrorFails),
                    _ => self.has(Fault::HttpStatusDecides),
                };
                let failed = !errors.is_empty();
                let listed = errors.iter().all(|e| NEVER_EXECUTED.contains(e));
                let shown = match data {
                    Data::Result => false,
                    Data::NullResult => failed && self.has(Fault::ExecutionErrorIsNotApplied),
                    Data::Null => failed && self.has(Fault::NullDataIsNotApplied),
                    Data::Absent => failed && (listed || self.has(Fault::UnlistedCodeIsNotApplied)),
                };
                (ok, !ok && shown)
            }
            Answer::Status(status) => {
                let end = if self.has(Fault::RedirectCompletes) {
                    400
                } else {
                    300
                };
                let ok = (200..end).contains(status);
                let refused = (400..500).contains(status);
                (ok, refused && self.has(Fault::RefusedStatusIsNotApplied))
            }
        }
    }

    /// Row W6: no answer will come, or none in time. The relay never sends
    /// the write again, and nobody is asked about it.
    pub(super) fn no_answer(&mut self, op: usize) {
        let call = self.ops[op].call.clone();
        let (record, state) = if self.has(Fault::NoAnswerIsAFailure) {
            (format!("op.failed {call} status=504"), OpState::Failed)
        } else {
            (
                format!("op.outcome_unknown {call} reason=relay_no_answer scope=remote"),
                OpState::Unknown,
            )
        };
        let pos = self.commit(vec![record]);
        self.set_state(op, state, pos);
        if self.has(Fault::UnansweredWriteIsReleasedAgain) {
            self.release_write(op);
        }
    }

    /// Row W6b: an answer for a write that has its result.
    fn second_answer(&mut self, op: usize, answer: &Answer) {
        let same = self.held(op).answer.as_ref() == Some(answer);
        if same && !self.has(Fault::RepeatedAnswerIsViolation) {
            self.count("repeat_result");
            return;
        }
        if !same && self.has(Fault::SecondAnswerReplacesTheFirst) {
            self.settle_write(op, answer);
            return;
        }
        if !same && self.has(Fault::OtherAnswerOnlyCounted) {
            self.count("repeat_result");
            return;
        }
        // The relay has contradicted itself: its protocol violation, and no
        // harness's.
        let s = self.ops[op].session.clone();
        self.step_with(&s, |m, step| {
            if m.has(Fault::RelayViolationIsTheHarness) {
                m.violation_records(&s, step);
                m.stop(&s, "protocol_violation", "session_stopped", step);
            } else {
                m.stop(&s, "relay_failed", "session_stopped", step);
            }
        });
    }

    // ----- what follows from how it ended ------------------------------------

    /// When a write that has begun has waited long enough for its answer
    /// (row W6; section 4.7.5, rule 9).
    pub(super) fn upstream_due(&self, op: usize) -> Option<u64> {
        let begun_at = self.begun_at(op)?;
        let push = self.ops[op].held_write.as_ref()?.is_push();
        let wait = if push && !self.has(Fault::PushHasApiDeadline)
            || !push && self.has(Fault::ApiWriteHasPushDeadline)
        {
            self.cfg.push_deadline
        } else {
            self.cfg.api_deadline
        };
        (!self.has(Fault::UpstreamDeadlineIgnored)).then_some(begun_at + wait)
    }

    /// Whether a failed write is at risk (section 5): whatever its turn did,
    /// since it is its session's, unless its answer shows that nothing was
    /// applied.
    pub(super) fn failed_write_at_risk(&self, op: usize) -> bool {
        let o = &self.ops[op];
        let held = o.held_write.as_ref().filter(|_| o.kind == Kind::R);
        held.is_some_and(|held| {
            let turn = held.turn.as_ref().and_then(|t| self.turns.get(t));
            let badly =
                turn.is_some_and(|t| t.state == TurnState::Ended && t.reason != "completed");
            (!held.not_applied || self.has(Fault::NotAppliedIsAtRisk))
                && !self.has(Fault::FailedWriteIsNoRisk)
                && (badly || !self.has(Fault::FailedWriteGoesByItsTurn))
        })
    }

    /// A planted bug: recovery loses what a recorded failure said.
    pub(super) fn forget_not_applied(&mut self) {
        for held in self.ops.iter_mut().filter_map(|o| o.held_write.as_mut()) {
            held.not_applied = false;
        }
    }
}
