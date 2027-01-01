//! The size of a tool call (revision 24): the call limit (section 3.8), a
//! turn's tool limit and the one copy of a call and of its result (section
//! 3.10), and what the log, an invoke and an event hold of a call (sections
//! 3.2 and 3.12).

use std::collections::VecDeque;

use super::events::Event;
use super::{Effect, Model, OpState, TurnState};
use crate::config::{CALL_LIMIT, CONTROL_RECORD, Kind};
use crate::fault::Fault;
use crate::reserve::{Allowance, Owner, Size};

/// How large a call is, and what tells it from another of the same size.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extent {
    /// The bytes of its canonical operation: its tool's name and its
    /// arguments, as its digest is taken over them. `None` is a small call,
    /// whose whole record is no larger than a control record.
    pub size: Option<u64>,
    /// The judge's label for its last bytes.
    pub ends: String,
    /// Its tool-call ID alone is larger than a control record.
    pub long_id: bool,
}

impl Extent {
    fn bytes(&self) -> u64 {
        self.size.unwrap_or(0)
    }

    /// Whether a record that has to stay small cannot hold it.
    fn large(&self) -> bool {
        self.bytes() > CONTROL_RECORD
    }
}

/// How many records of the log hold a call, and how many hold its result.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Copies {
    call: u64,
    result: u64,
}

/// What the log and the provider have of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// What `op.proposed` holds of it: `whole`, `cut` or `digest`; or `none`,
    /// if there is no such record.
    pub recorded: &'static str,
    /// The records that hold the call.
    pub copies: u64,
    /// The records that hold its result.
    pub results: u64,
    /// What the provider was sent, if an invoke has left: `whole` or `cut`.
    pub invoked: Option<&'static str>,
}

impl Model {
    // ----- row 1's guard ------------------------------------------------------

    /// The call limit in force.
    fn call_limit(&self) -> u64 {
        if self.has(Fault::CallLimitNotASetting) {
            CALL_LIMIT
        } else {
            self.cfg.call_limit
        }
    }

    /// Whether the call is over the call limit, whatever its tool.
    pub(super) fn over_call_limit(&self, extent: &Extent) -> bool {
        let early = self.has(Fault::CallLimitOffByOne) && extent.bytes() == self.call_limit();
        extent.bytes() > self.call_limit() || early
    }

    /// Row 1a's `too_large` for the operation just added, as its answer says
    /// it, if it applies (section 3.8).
    fn too_large_to_propose(&self, op: usize) -> Option<String> {
        let o = &self.ops[op];
        let skipped = match o.kind {
            Kind::N => self.has(Fault::CallLimitOnlyForMitzo),
            Kind::K => self.has(Fault::CallLimitOnlyForNative),
            // A write has its own caps.
            Kind::R => true,
        };
        let sized = self.over_call_limit(&o.extent)
            && !skipped
            && !self.has(Fault::CallLimitIgnored)
            && !self.has(Fault::TooLargeCallIsCut);
        // The rest of the record, and the record of the child's opening,
        // keep a control record's bound.
        let opens = self.cfg.tools.get(&o.tool).is_some_and(|t| t.opens_session);
        let rest = (o.extent.long_id && !self.has(Fault::LongCallIdAccepted))
            || (opens && o.extent.large() && !self.has(Fault::OpeningCallHasWholeLimit));
        if !sized && !rest {
            return None;
        }
        let reason = if self.has(Fault::TooLargeIsLimit) {
            "limit".to_owned()
        } else if sized && !self.has(Fault::TooLargeSaysNoSizes) {
            format!(
                "too_large size={} limit={}",
                o.extent.bytes(),
                self.call_limit()
            )
        } else {
            "too_large".to_owned()
        };
        Some(reason)
    }

    /// Why row 1 refuses the call just added, if it does: the last three
    /// reasons of row 1a, in its order.
    pub(super) fn call_refused(&self, op: usize) -> Option<String> {
        let large = self.too_large_to_propose(op);
        let limits = || self.over_limits(op).map(str::to_owned);
        if self.has(Fault::CallPastToolLimitNotRecorded) && self.would_pass(op) {
            return Some("limit".to_owned());
        }
        if self.has(Fault::TooLargeAfterLimit) {
            limits().or(large)
        } else {
            large.or_else(limits)
        }
    }

    /// What planted bugs do after they have denied a call `too_large`. The
    /// correct kernel does nothing more: the turn goes on.
    pub(super) fn after_too_large(&mut self, s: &str, call: &str, extent: &Extent) {
        if self.has(Fault::TooLargeIsRecorded) {
            self.commit(vec![format!("op.denied {call} reason=too_large")]);
        }
        let Some(t) = self.running_turn(s) else {
            return;
        };
        if self.has(Fault::RefusedCallCounts) {
            self.turns.get_mut(&t).expect("turn").tools += extent.bytes();
        }
        if self.has(Fault::TooLargeEndsTurn) {
            self.begin_cancel(s, &t, "tool_limit", Vec::new());
        }
    }

    // ----- what the store pays (section 3.10) ---------------------------------

    /// The allowance with the proposal of `op`, which is paid from free space
    /// at its real size.
    pub(super) fn with_proposal(&self, allowance: Allowance, op: usize) -> Allowance {
        let o = &self.ops[op];
        let bytes = if self.has(Fault::LargeCallChargedAsRecord) {
            0
        } else if self.has(Fault::SmallCallNeedsCallLimit) && o.kind != Kind::R {
            self.cfg.call_limit
        } else {
            o.extent.bytes()
        };
        allowance.with_proposal(bytes)
    }

    /// An allowance, and what a planted bug sets aside with it.
    pub(super) fn set_aside(&self, allowance: Allowance, grows: Fault) -> Allowance {
        if self.has(grows) {
            allowance.with_a_call(self.cfg.call_limit)
        } else {
            allowance
        }
    }

    /// A record that holds a call or a result has reached the disk: it is
    /// counted, and the bytes of a call are charged.
    pub(super) fn record_holds(&mut self, record: &str) {
        let mut words = record.split(' ');
        let kind = words.next().unwrap_or_default();
        let subject = words.next().unwrap_or_default();
        // Only a planted bug writes the second copies.
        let repeats = |key: &str| {
            record
                .split(' ')
                .find_map(|word| word.strip_prefix(key))
                .filter(|_| kind == "turn.content")
        };
        let call = match kind {
            "op.proposed" => Some(subject),
            "op.dispatching" if self.has(Fault::DispatchRepeatsCall) => Some(subject),
            _ => repeats("call="),
        };
        let result = match kind {
            "op.completed" | "op.failed" | "op.interrupted" | "op.reconciled" => Some(subject),
            _ => repeats("result="),
        };
        if let Some(call) = call {
            self.copies.entry(call.to_owned()).or_default().call += 1;
        }
        if let Some(call) = result {
            self.copies.entry(call.to_owned()).or_default().result += 1;
        }
        if kind == "op.proposed"
            && let Some(op) = self.find_op(subject)
        {
            let bytes = self.ops[op].extent.bytes();
            if bytes > 0 {
                let payer = [(Owner::Op(op), "arguments")];
                self.ledger
                    .charge(record, &payer, Size::Byte, bytes, &self.cfg);
            }
        }
    }

    // ----- a turn's tool limit (section 3.10) ---------------------------------

    /// What the turn has used of its tool limit.
    fn tools_used(&self, t: &str) -> u64 {
        let across = self.has(Fault::ToolLimitPerSession);
        let s = &self.turns[t].session;
        self.turns
            .iter()
            .filter(|(name, x)| *name == t || (across && x.session == *s))
            .map(|(_, x)| x.tools)
            .sum()
    }

    /// Whether the call just added would take its turn past the tool limit.
    fn would_pass(&self, op: usize) -> bool {
        let o = &self.ops[op];
        let charged = o.extent.bytes() + self.cfg.sizes.record;
        self.turns.contains_key(&o.turn) && self.tools_used(&o.turn) + charged > self.cfg.tool_limit
    }

    /// Count a call or a result that has been recorded, `bytes` of it beside
    /// the rest of its record, against its turn's tool limit. A running turn
    /// whose total is now larger than the limit is cancelled at once (row
    /// T4): returns whether it was.
    fn count_tool(&mut self, op: usize, bytes: u64) -> bool {
        let t = self.ops[op].turn.clone();
        let s = self.ops[op].session.clone();
        let charged = bytes + self.cfg.sizes.record;
        let content_limit = self.cfg.content_limit;
        let as_content = self.has(Fault::CallsCountAsContent);
        // A write is its session's, not a turn's.
        let Some(turn) = self.turns.get_mut(&t) else {
            return false;
        };
        turn.tools += charged;
        if as_content {
            turn.content += charged;
        }
        let state = turn.state;
        let content_passed = as_content && turn.content > content_limit;
        let tools_passed =
            self.tools_used(&t) > self.cfg.tool_limit && !self.has(Fault::ToolLimitIgnored);
        let again = state == TurnState::Cancelling && self.has(Fault::ResultPastLimitCancelsAgain);
        if self.storage.latched
            || !(content_passed || tools_passed)
            || !(state == TurnState::Running || again)
        {
            return false;
        }
        // A crash here leaves a proposal with no decision, or a recorded
        // result (steps R2 and R5).
        self.settle();
        if self.ops[op].state != OpState::Proposed {
            // The row that recorded a result is carried out in full first, a
            // Mitzo tool's answer to the harness included.
            if self.has(Fault::ResultPastLimitNotDelivered) {
                self.take_back(op);
            }
            self.flush();
        } else if self.has(Fault::ToolLimitTakesTwoWrites) {
            let call = self.ops[op].call.clone();
            let pos = self.commit(vec![format!("op.cancelled {call} reason=turn_cancelled")]);
            self.set_state(op, OpState::Cancelled, pos);
            self.answer_refused(op, "cancelled");
        }
        let cause = if !tools_passed || self.has(Fault::ToolLimitNamesContentLimit) {
            "content_limit"
        } else {
            "tool_limit"
        };
        self.begin_cancel(&s, &t, cause, Vec::new());
        true
    }

    /// A proposal has been recorded: it is counted, and then decided, unless
    /// it took its turn past the tool limit.
    pub(super) fn count_and_decide(&mut self, op: usize) {
        let bytes = self.ops[op].extent.bytes();
        if self.has(Fault::CallPastToolLimitIsDecided) {
            self.decide(op);
            self.count_tool(op, bytes);
        } else if !self.count_tool(op, bytes) {
            self.decide(op);
        }
    }

    /// The row that records a result has been carried out in full: the
    /// result, as it was stored, is counted.
    pub(super) fn count_result(&mut self, op: usize, size: u64) {
        if self.has(Fault::ResultsNotCounted) {
            return;
        }
        let stored = if self.has(Fault::ResultCountedWhole) {
            size
        } else {
            size.min(self.cfg.result_bound)
        };
        self.count_tool(op, stored);
    }

    /// A planted bug counts the model's output against the tool limit too.
    pub(super) fn count_content_as_tools(&mut self, s: &str, t: &str, kept: u64) {
        if !self.has(Fault::ContentCountsAsTools) {
            return;
        }
        let turn = self.turns.get_mut(t).expect("turn");
        turn.tools += kept;
        let running = turn.state == TurnState::Running;
        if running && self.tools_used(t) > self.cfg.tool_limit {
            self.begin_cancel(s, t, "tool_limit", Vec::new());
        }
    }

    // ----- one copy (section 3.10) --------------------------------------------

    /// The harness's stream names a call it has reported, or the result of
    /// one, among the model's output. The adapter passes neither on.
    pub fn echo(&mut self, s: &str, call: &str, size: u64, result: bool) -> Effect {
        self.call(|m| {
            if m.attached(s, None).is_none() {
                return Some("detached".to_owned());
            }
            let t = m.live_turn(s).expect("the adapter checks for a turn");
            let (passed_on, what) = if result {
                (Fault::EchoedResultIsContent, "result")
            } else {
                (Fault::EchoedCallIsContent, "call")
            };
            if m.has(passed_on) {
                m.commit(vec![format!("turn.content {t} size={size} {what}={call}")]);
            }
            None
        })
    }

    // ----- what holds a call (sections 3.2 and 3.12) --------------------------

    /// What the record of the operation holds of its call.
    fn held_by_record(&self, op: usize) -> &'static str {
        let o = &self.ops[op];
        let ended = !matches!(
            o.state,
            OpState::Proposed | OpState::Awaiting | OpState::Dispatching
        );
        let cut = self.has(Fault::ProposalCut)
            || (self.has(Fault::TooLargeCallIsCut) && self.over_call_limit(&o.extent));
        let digest = self.has(Fault::LargeCallRecordedAsDigest)
            || (ended && self.has(Fault::ArgumentsDroppedAtEnd));
        if !o.extent.large() {
            "whole"
        } else if cut {
            "cut"
        } else if digest {
            "digest"
        } else {
            "whole"
        }
    }

    /// What the log and the provider have of the call.
    pub fn call_seen(&self, call: &str) -> Seen {
        let op = self.find_op(call);
        let copies = self.copies.get(call).copied().unwrap_or_default();
        Seen {
            recorded: op.map_or("none", |op| self.held_by_record(op)),
            copies: copies.call,
            results: copies.result,
            // A connection is counted from 1, and set when an invoke leaves.
            invoked: op
                .filter(|&op| self.ops[op].kind == Kind::K && self.ops[op].connection > 0)
                .map(|op| {
                    let cut = self.has(Fault::InvokeCarriesCutArguments);
                    if cut && self.ops[op].extent.large() {
                        "cut"
                    } else {
                        self.held_by_record(op)
                    }
                }),
        }
    }

    /// What the proposal's event carries to a reader who may see content, or
    /// to one who may not.
    pub(super) fn arguments_shown(&self, call: &str, content: bool) -> &'static str {
        if !content {
            return "digest";
        }
        let op = self.find_op(call);
        let large = op.is_some_and(|op| self.ops[op].extent.large());
        if large && self.has(Fault::EventArgumentsCut) {
            "cut"
        } else {
            op.map_or("whole", |op| self.held_by_record(op))
        }
    }

    /// The bytes an event about the operation carries: those of its call, in
    /// the proposal's.
    pub(super) fn event_bytes(&self, kind: &str, op: Option<usize>) -> u64 {
        op.filter(|_| kind == "op.proposed")
            .map_or(0, |op| self.ops[op].extent.bytes())
    }

    /// Whether the event fits in a subscriber's buffer, by its bytes.
    pub(super) fn buffer_holds(&self, buffer: &VecDeque<(usize, Event)>, event: &Event) -> bool {
        let waiting: u64 = buffer.iter().map(|(_, e)| e.bytes()).sum();
        waiting + event.bytes() <= self.cfg.buffer_bytes || self.has(Fault::BufferBytesUnbounded)
    }

    /// Whether a planted bug finds a call in the log that is over the limit
    /// this start was given, and trusts the log no more. Replay never applies
    /// the limit.
    pub(super) fn replay_refuses(&self) -> bool {
        self.has(Fault::ReplayAppliesCallLimit)
            && self.ops.iter().any(|o| self.over_call_limit(&o.extent))
    }
}
