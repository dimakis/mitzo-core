//! The step machine (docs/flows.md section 4.2; slice 4a of section 11): a
//! run's order, loops, skips, gate returns and stops, as a pure function of
//! its definition and the events recorded for it. It keeps no storage and
//! sends nothing; it says what the runner should do next ([`Action`]), and
//! replaying the same events gives the same actions and state.
//!
//! What it decides, and from what:
//! - A step starts by reading the current facts, then waits for events
//!   (section 4.2, "Waiting is on facts"). `until = "pull_request_open"`
//!   needs a pull request, however long ago it was opened; `for_head =
//!   "unreviewed"` reviews the current head at once unless a review of it
//!   has ended.
//! - A role turn ends when its execution has reported **and** its turn has
//!   ended (section 6.3). A turn that ends without a report fails the step
//!   with `no_report`.
//! - An implementer step in a loop (a step whose report is `done`) passes
//!   `no_change` only when its report and pull-request watch both show the
//!   head it was delivered for; any other head is waited for until the
//!   watch shows a head other than the delivered one.
//! - Loops, gate returns and skip rules follow section 4.2's transition
//!   table; `last_verdict` and `exit_when` read only the current loop
//!   entry.
//! - Every execution has an ID that is never reused:
//!   `<run>/<step>/e<entry>/r<round>/g<returns>/a<attempt>`.
//! - Each gate fact carries the identity of the reading it reports (a check
//!   run, a Centaur report, a gate evaluation), so a reading sent again (at
//!   recovery, say) is not taken for a new one. Only a red `ci_green`
//!   reading is spent by the return it causes, because only a check can be
//!   renewed without a push: after the return, `ci_green` waits for a new
//!   reading for that head, so a check re-run without a push passes if green
//!   and returns again if still red (section 4.2's fifth trace). Every other
//!   red gate (`centaur_clean`, `repository_gate`, `review_approved`) is
//!   read as it stands: still red at the next read is another return at
//!   once, bounded by `max_returns` (section 4.2, "a gate that is still red
//!   is another return"), never a wait for a reading that may not come. A
//!   `repository_gate` that is red only because of the check may therefore
//!   cost one more return when its new reading has not arrived by then.
//! - `owner_pick` holds when the owner answered the gate step's own
//!   question (section 4.4): each gate execution that needs it asks once,
//!   when no other gate of the step is red, and the answer counts for that
//!   execution only.
//! - Pull-request facts that this machine reads arrive as events; it never
//!   polls. A step past the last one, in a flow that does not end with a
//!   hand-off, fails the run with `no_next_step`.
//!
//! Budgets enforced here are the ones the runner owns: a role's `turns`,
//! loop rounds and gate returns, and the run's deadline. Requests are the
//! kernel's, and attempts after a lost delivery are the ledger's (slice 4b).

use std::collections::{BTreeMap, BTreeSet};

use crate::definition::*;
use crate::lists::{Gate, OnExhausted, ReportKind, StopRule, TaskClass, Verdict};

/// The diff of the pull request at a head, as pull-request watch serves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFacts {
    pub lines: u64,
    pub paths: Vec<String>,
}

/// What a gate's facts say for one head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateState {
    Holds,
    Fails,
    Pending,
}

/// The decision fields of a validated report (the rest is the runner's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportFacts {
    Plan,
    Verdict { head: String, verdict: Verdict },
    Done { head: String },
}

impl ReportFacts {
    fn kind(&self) -> ReportKind {
        match self {
            ReportFacts::Plan => ReportKind::Plan,
            ReportFacts::Verdict { .. } => ReportKind::ReviewVerdict,
            ReportFacts::Done { .. } => ReportKind::Done,
        }
    }

    fn head(&self) -> Option<&str> {
        match self {
            ReportFacts::Plan => None,
            ReportFacts::Verdict { head, .. } | ReportFacts::Done { head } => Some(head),
        }
    }
}

/// The events of section 4.5, as the runner records them. Pull-request
/// watch's `ci_result`, `centaur_report`, `threads_changed` and
/// `gate_changed` arrive as [`Event::Gate`] for the gate each one decides,
/// with `fact` naming the reading (for example a check suite's run, or a
/// Centaur report), so the same reading sent twice is one fact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    RoleReported {
        execution: String,
        report: ReportFacts,
    },
    TurnEnded {
        execution: String,
    },
    PullRequestOpen {
        head: String,
        diff: Option<DiffFacts>,
    },
    PullRequestHeadChanged {
        head: String,
        diff: Option<DiffFacts>,
    },
    Gate {
        gate: Gate,
        head: String,
        state: GateState,
        fact: String,
    },
    OwnerAnswered {
        execution: String,
    },
    OwnerStopped,
    Deadline,
}

/// What the runner should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Hand one message to the role's session, keyed by the execution.
    Deliver {
        execution: String,
        step: String,
        role: String,
        head: Option<String>,
    },
    /// Ask the owner the step's question.
    AskOwner { execution: String, step: String },
    /// Record the hand-off to an external role: the run is ready to land.
    HandOff { execution: String, role: String },
    /// The run reached a terminal state.
    Ended(Terminal),
}

/// A run's terminal state (section 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Terminal {
    ReadyToLand,
    Stopped { rule: StopRule },
    Failed { step: String, code: String },
}

/// What a running step is waiting for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// The role's report and the end of its turn.
    Turn { report: bool, turn_ended: bool },
    /// A pull request for the run.
    PullRequest,
    /// A head no review has read.
    UnreviewedHead,
    /// Pull-request watch to show a head other than the delivered one.
    Push,
    /// The gate's facts for the current head.
    Gate,
    /// The owner's answer.
    Owner,
}

/// One step execution's outcome, in the order they happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceEntry {
    pub execution: String,
    pub step: String,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed {
        no_change: bool,
    },
    /// The rule as the canonical form writes it, and the facts it read.
    Skipped {
        rule: String,
        facts: Vec<(String, String)>,
    },
    Failed {
        code: String,
    },
}

/// Why the machine refused an event. The run is unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A report for an execution that is not the active one.
    ReportStale,
    /// A second report for the active execution.
    ReportConflict,
    /// A report of a kind the step's recipe does not take.
    ReportWrongKind,
    /// The run has ended; nothing reaches it.
    RunEnded,
}

#[derive(Clone, Debug)]
struct Active {
    step: usize,
    execution: String,
    delivered_head: Option<String>,
    report: Option<ReportFacts>,
    turn_ended: bool,
    /// For an implementer step in a loop: its turn ended with a push to
    /// wait for.
    awaiting_push: bool,
}

/// The step machine for one run.
#[derive(Debug)]
pub struct Machine<'d> {
    def: &'d Definition,
    run: String,
    task_class: TaskClass,
    // Position.
    step: usize,
    active: Option<Active>,
    terminal: Option<Terminal>,
    // Loops: per loop, its entry count; the loop and round being run.
    loop_of: BTreeMap<usize, usize>,
    loop_first: Vec<usize>,
    loop_last: Vec<usize>,
    entries: Vec<u64>,
    round: u64,
    /// The current entry's verdicts, in order: (step, head, verdict).
    entry_verdicts: Vec<(String, String, Verdict)>,
    /// The current entry's reported heads by step, latest last.
    entry_heads: Vec<(String, String)>,
    /// Set when a loop was left by `no_change`: the loop's index.
    left_by_no_change: Option<usize>,
    // Gate returns, over the run.
    returns: u64,
    returns_by_gate: BTreeMap<usize, u64>,
    // Facts.
    pr_open: bool,
    head: Option<String>,
    diff: Option<DiffFacts>,
    /// The latest reading for each gate and head, with its identity.
    gate_facts: BTreeMap<(Gate, String), (GateState, String)>,
    /// Red `ci_green` readings that caused a return: (gate, head, fact).
    spent_failures: BTreeSet<(Gate, String, String)>,
    reviewed_heads: BTreeSet<String>,
    verdict_by_head: BTreeMap<String, Verdict>,
    /// The current gate execution's `owner_pick` question, once asked, and
    /// whether the owner has answered it.
    gate_ask: Option<String>,
    gate_answered: bool,
    // Budgets and records.
    deliveries: BTreeMap<String, u64>,
    executions: BTreeSet<String>,
    trace: Vec<TraceEntry>,
}

impl<'d> Machine<'d> {
    /// Starts a run of a validated definition and returns its first
    /// actions.
    pub fn start(def: &'d Definition, run: &str, task_class: TaskClass) -> (Self, Vec<Action>) {
        let index: BTreeMap<&str, usize> = def
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.as_str(), i))
            .collect();
        let mut loop_of = BTreeMap::new();
        let mut loop_first = Vec::new();
        let mut loop_last = Vec::new();
        for (j, l) in def.loops.iter().enumerate() {
            let idx: Vec<usize> = l
                .steps
                .iter()
                .filter_map(|s| index.get(s.as_str()).copied())
                .collect();
            for &i in &idx {
                loop_of.insert(i, j);
            }
            loop_first.push(idx.iter().copied().min().unwrap_or(0));
            loop_last.push(idx.iter().copied().max().unwrap_or(0));
        }
        let mut m = Machine {
            def,
            run: run.to_owned(),
            task_class,
            step: 0,
            active: None,
            terminal: None,
            entries: vec![0; def.loops.len()],
            loop_of,
            loop_first,
            loop_last,
            round: 0,
            entry_verdicts: Vec::new(),
            entry_heads: Vec::new(),
            left_by_no_change: None,
            returns: 0,
            returns_by_gate: BTreeMap::new(),
            pr_open: false,
            head: None,
            diff: None,
            gate_facts: BTreeMap::new(),
            spent_failures: BTreeSet::new(),
            reviewed_heads: BTreeSet::new(),
            verdict_by_head: BTreeMap::new(),
            gate_ask: None,
            gate_answered: false,
            deliveries: BTreeMap::new(),
            executions: BTreeSet::new(),
            trace: Vec::new(),
        };
        let mut out = Vec::new();
        // A flow whose first step begins a loop enters that loop here: its
        // first entry and round count from 1, as every other entry's do.
        if let Some(&j) = m.loop_of.get(&0)
            && m.loop_first[j] == 0
        {
            m.new_entry(j);
        }
        m.enter(0, &mut out);
        (m, out)
    }

    /// Applies one recorded event and returns what to do next.
    pub fn apply(&mut self, event: Event) -> Result<Vec<Action>, Refused> {
        if self.terminal.is_some() {
            return Err(Refused::RunEnded);
        }
        let mut out = Vec::new();
        match event {
            Event::OwnerStopped => self.stop(StopRule::OwnerStop, &mut out),
            Event::Deadline => self.stop(StopRule::Deadline, &mut out),
            Event::RoleReported { execution, report } => {
                let a = self.active.as_ref().ok_or(Refused::ReportStale)?;
                if a.execution != execution {
                    return Err(Refused::ReportStale);
                }
                if a.report.is_some() {
                    return Err(Refused::ReportConflict);
                }
                if self.expected_report(a.step) != Some(report.kind()) {
                    return Err(Refused::ReportWrongKind);
                }
                if let Some(a) = self.active.as_mut() {
                    a.report = Some(report);
                }
                self.progress(&mut out);
            }
            Event::TurnEnded { execution } => {
                let Some(a) = self.active.as_mut() else {
                    return Ok(out);
                };
                if a.execution != execution {
                    // The end of an older turn: nothing waits on it.
                    return Ok(out);
                }
                a.turn_ended = true;
                self.progress(&mut out);
            }
            Event::PullRequestOpen { head, diff }
            | Event::PullRequestHeadChanged { head, diff } => {
                self.pr_open = true;
                let changed = self.head.as_deref() != Some(head.as_str());
                self.head = Some(head);
                self.diff = diff;
                if changed {
                    self.head_changed(&mut out);
                } else {
                    self.progress(&mut out);
                }
            }
            Event::Gate {
                gate,
                head,
                state,
                fact,
            } => {
                let key = (gate, head);
                // The same reading sent again changes nothing; a spent one
                // stays spent. A new reading replaces the old one.
                if self
                    .gate_facts
                    .get(&key)
                    .is_some_and(|(s, f)| *s == state && *f == fact)
                {
                    return Ok(out);
                }
                self.gate_facts.insert(key, (state, fact));
                self.progress(&mut out);
            }
            Event::OwnerAnswered { execution } => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|a| a.execution == execution)
                {
                    let a = self.active.take().expect("checked above");
                    self.pass(a.step, a.execution, false, &mut out);
                } else if self.gate_ask.as_deref() == Some(execution.as_str()) {
                    self.gate_answered = true;
                    self.progress(&mut out);
                }
            }
        }
        Ok(out)
    }

    /// The terminal state, once reached.
    pub fn terminal(&self) -> Option<&Terminal> {
        self.terminal.as_ref()
    }

    /// The step being run and what it waits for, while the run goes on.
    pub fn waiting(&self) -> Option<(&str, Waiting)> {
        if self.terminal.is_some() {
            return None;
        }
        let id = self.def.steps[self.step].id.as_str();
        let w = match (&self.active, &self.def.steps[self.step].kind) {
            (Some(a), _) if a.awaiting_push => Waiting::Push,
            (Some(_), StepKind::OwnerChoice { .. }) => Waiting::Owner,
            (
                Some(a),
                StepKind::RoleTurn {
                    until_pull_request_open: true,
                    ..
                },
            ) if a.report.is_some() && a.turn_ended && !self.pr_open => Waiting::PullRequest,
            (Some(a), _) => Waiting::Turn {
                report: a.report.is_some(),
                turn_ended: a.turn_ended,
            },
            (None, StepKind::Gate { .. }) => Waiting::Gate,
            (
                None,
                StepKind::RoleTurn {
                    for_unreviewed_head: true,
                    ..
                },
            ) if self.pr_open => Waiting::UnreviewedHead,
            (None, _) => Waiting::PullRequest,
        };
        Some((id, w))
    }

    /// Every step execution so far, with its outcome.
    pub fn trace(&self) -> &[TraceEntry] {
        &self.trace
    }

    /// How many deliveries each role has had.
    pub fn deliveries(&self, role: &str) -> u64 {
        self.deliveries.get(role).copied().unwrap_or(0)
    }

    // ----- Internals -----

    fn expected_report(&self, step: usize) -> Option<ReportKind> {
        match &self.def.steps[step].kind {
            StepKind::RoleTurn { role, .. } => {
                let r = self.def.roles.get(role)?.opened()?;
                Some(self.def.recipes.get(&r.recipe)?.output)
            }
            _ => None,
        }
    }

    fn head_must_match(&self, step: usize) -> bool {
        match &self.def.steps[step].kind {
            StepKind::RoleTurn { role, .. } => self
                .def
                .roles
                .get(role)
                .and_then(Role::opened)
                .and_then(|r| self.def.recipes.get(&r.recipe))
                .is_some_and(|rc| rc.head_must_match),
            _ => false,
        }
    }

    /// An implementer step in a loop: a role turn whose report is `done`.
    fn is_address(&self, step: usize) -> bool {
        self.loop_of.contains_key(&step) && self.expected_report(step) == Some(ReportKind::Done)
    }

    fn execution_id(&mut self, step: usize) -> String {
        let (entry, round) = match self.loop_of.get(&step) {
            Some(&j) => (self.entries[j], self.round),
            None => (0, 0),
        };
        let mut attempt = 1;
        loop {
            let id = format!(
                "{}/{}/e{entry}/r{round}/g{}/a{attempt}",
                self.run, self.def.steps[step].id, self.returns
            );
            if self.executions.insert(id.clone()) {
                return id;
            }
            // The same step again with nothing else changed (a review that
            // waited for a new head): a new attempt keeps the key unique.
            attempt += 1;
        }
    }

    fn end(&mut self, t: Terminal, out: &mut Vec<Action>) {
        self.active = None;
        self.terminal = Some(t.clone());
        out.push(Action::Ended(t));
    }

    fn stop(&mut self, rule: StopRule, out: &mut Vec<Action>) {
        self.end(Terminal::Stopped { rule }, out);
    }

    fn fail(&mut self, step: usize, execution: String, code: &str, out: &mut Vec<Action>) {
        self.trace.push(TraceEntry {
            execution,
            step: self.def.steps[step].id.clone(),
            outcome: Outcome::Failed {
                code: code.to_owned(),
            },
        });
        let step = self.def.steps[step].id.clone();
        self.end(
            Terminal::Failed {
                step,
                code: code.to_owned(),
            },
            out,
        );
    }

    /// Starts the step at `i`, reading the current facts first.
    fn enter(&mut self, i: usize, out: &mut Vec<Action>) {
        self.step = i;
        self.active = None;
        // A new step execution: an earlier gate's question is not this one's.
        self.gate_ask = None;
        self.gate_answered = false;
        if self
            .left_by_no_change
            .is_some_and(|j| i != self.loop_last[j] + 1)
        {
            self.left_by_no_change = None;
        }
        let step = &self.def.steps[i];
        if let Some(p) = step.skip_if()
            && let Some(facts) = self.predicate_holds(p)
        {
            let execution = self.execution_id(i);
            self.trace.push(TraceEntry {
                execution,
                step: step.id.clone(),
                outcome: Outcome::Skipped {
                    rule: crate::canonical::predicate(p),
                    facts,
                },
            });
            self.after(i, out);
            return;
        }
        match &step.kind {
            StepKind::HandOff { role } => {
                let execution = self.execution_id(i);
                self.trace.push(TraceEntry {
                    execution: execution.clone(),
                    step: step.id.clone(),
                    outcome: Outcome::Passed { no_change: false },
                });
                out.push(Action::HandOff {
                    execution,
                    role: role.clone(),
                });
                self.end(Terminal::ReadyToLand, out);
            }
            StepKind::OwnerChoice { .. } => {
                let execution = self.execution_id(i);
                out.push(Action::AskOwner {
                    execution: execution.clone(),
                    step: step.id.clone(),
                });
                self.active = Some(Active {
                    step: i,
                    execution,
                    delivered_head: None,
                    report: None,
                    turn_ended: false,
                    awaiting_push: false,
                });
            }
            StepKind::Gate { .. } | StepKind::RoleTurn { .. } => self.progress(out),
        }
    }

    /// Re-reads the facts for the current step and advances if it can.
    fn progress(&mut self, out: &mut Vec<Action>) {
        if self.terminal.is_some() {
            return;
        }
        let i = self.step;
        match &self.def.steps[i].kind {
            StepKind::Gate { gates, on_fail } => {
                let gates = gates.clone();
                let on_fail = on_fail.clone();
                self.read_gate(i, &gates, on_fail.as_ref(), out);
            }
            StepKind::RoleTurn {
                role,
                until_pull_request_open,
                for_unreviewed_head,
                ..
            } => {
                let role = role.clone();
                let (until, for_head) = (*until_pull_request_open, *for_unreviewed_head);
                match self.active.clone() {
                    None => self.maybe_deliver(i, &role, for_head, out),
                    Some(a) => self.turn_progress(i, a, until, out),
                }
            }
            StepKind::OwnerChoice { .. } | StepKind::HandOff { .. } => {}
        }
    }

    fn maybe_deliver(&mut self, i: usize, role: &str, for_head: bool, out: &mut Vec<Action>) {
        if for_head {
            match &self.head {
                None => return,
                Some(h) if self.reviewed_heads.contains(h) => return,
                Some(_) => {}
            }
        }
        let limit = self
            .def
            .roles
            .get(role)
            .and_then(Role::opened)
            .and_then(|r| r.budget.turns);
        if limit.is_some_and(|t| self.deliveries(role) >= t) {
            self.stop(StopRule::RoleBudget, out);
            return;
        }
        *self.deliveries.entry(role.to_owned()).or_default() += 1;
        let execution = self.execution_id(i);
        out.push(Action::Deliver {
            execution: execution.clone(),
            step: self.def.steps[i].id.clone(),
            role: role.to_owned(),
            head: self.head.clone(),
        });
        self.active = Some(Active {
            step: i,
            execution,
            delivered_head: self.head.clone(),
            report: None,
            turn_ended: false,
            awaiting_push: false,
        });
    }

    fn turn_progress(&mut self, i: usize, a: Active, until: bool, out: &mut Vec<Action>) {
        if a.awaiting_push {
            if self.head.is_some() && self.head != a.delivered_head {
                self.active = None;
                self.pass(i, a.execution, false, out);
            }
            return;
        }
        if !a.turn_ended {
            return;
        }
        let Some(report) = a.report.clone() else {
            self.active = None;
            self.fail(i, a.execution, "no_report", out);
            return;
        };
        if self.head_must_match(i) && report.head() != a.delivered_head.as_deref() {
            self.active = None;
            self.fail(i, a.execution, "head_mismatch", out);
            return;
        }
        if until && !self.pr_open {
            return;
        }
        let id = self.def.steps[i].id.clone();
        match &report {
            ReportFacts::Verdict { head, verdict } => {
                self.reviewed_heads.insert(head.clone());
                self.verdict_by_head.insert(head.clone(), *verdict);
                self.entry_verdicts
                    .push((id.clone(), head.clone(), *verdict));
                self.entry_heads.push((id, head.clone()));
            }
            ReportFacts::Done { head } => self.entry_heads.push((id, head.clone())),
            ReportFacts::Plan => {}
        }
        if self.is_address(i) {
            let delivered = a.delivered_head.clone();
            let reported = report.head().map(str::to_owned);
            if reported == delivered && self.head == delivered {
                self.active = None;
                self.no_change(i, a.execution, out);
            } else if self.head.is_some() && self.head != delivered {
                self.active = None;
                self.pass(i, a.execution, false, out);
            } else {
                // A push the watch has not shown yet: wait for any head
                // other than the delivered one.
                if let Some(act) = self.active.as_mut() {
                    act.awaiting_push = true;
                }
            }
            return;
        }
        self.active = None;
        self.pass(i, a.execution, false, out);
    }

    fn no_change(&mut self, i: usize, execution: String, out: &mut Vec<Action>) {
        let j = self.loop_of[&i];
        self.trace.push(TraceEntry {
            execution,
            step: self.def.steps[i].id.clone(),
            outcome: Outcome::Passed { no_change: true },
        });
        match self.entry_verdicts.last().map(|v| v.2) {
            Some(Verdict::Approve) => self.after(i, out),
            Some(Verdict::Changes) if self.def.loops[j].on_exhausted == OnExhausted::Stop => {
                self.stop(StopRule::ReviewDeclined, out)
            }
            // No verdict in this entry (entered from a gate return), or a
            // declined verdict in a flow that continues to the gate.
            _ => {
                self.left_by_no_change = Some(j);
                let next = self.loop_last[j] + 1;
                self.goto(next, out);
            }
        }
    }

    fn pass(&mut self, i: usize, execution: String, no_change: bool, out: &mut Vec<Action>) {
        self.trace.push(TraceEntry {
            execution,
            step: self.def.steps[i].id.clone(),
            outcome: Outcome::Passed { no_change },
        });
        self.after(i, out);
    }

    /// The transition after step `i` passed or was skipped.
    fn after(&mut self, i: usize, out: &mut Vec<Action>) {
        let Some(&j) = self.loop_of.get(&i) else {
            self.goto(i + 1, out);
            return;
        };
        if i != self.loop_last[j] {
            self.goto(i + 1, out);
            return;
        }
        let l = &self.def.loops[j];
        if self.exit_holds(l) {
            self.goto(i + 1, out);
        } else if self.round < l.max_rounds {
            self.round += 1;
            let first = self.loop_first[j];
            self.goto(first, out);
        } else {
            match l.on_exhausted {
                OnExhausted::Stop => self.stop(StopRule::ReviewRounds, out),
                OnExhausted::ContinueToGate => self.goto(i + 1, out),
            }
        }
    }

    fn goto(&mut self, i: usize, out: &mut Vec<Action>) {
        if i >= self.def.steps.len() {
            // A flow whose last step is not a hand-off ends without landing.
            self.end(
                Terminal::Failed {
                    step: self.def.steps[self.def.steps.len() - 1].id.clone(),
                    code: "no_next_step".into(),
                },
                out,
            );
            return;
        }
        // Entering a loop from outside it starts a new entry at round 1.
        if let Some(&j) = self.loop_of.get(&i)
            && i == self.loop_first[j]
            && self.loop_of.get(&self.step) != Some(&j)
        {
            self.new_entry(j);
        }
        self.enter(i, out);
    }

    fn new_entry(&mut self, j: usize) {
        self.entries[j] += 1;
        self.round = 1;
        self.entry_verdicts.clear();
        self.entry_heads.clear();
        self.left_by_no_change = None;
    }

    fn exit_holds(&self, l: &Loop) -> bool {
        let ew = &l.exit_when;
        match ew.field.as_str() {
            "verdict" => self
                .entry_verdicts
                .iter()
                .rev()
                .find(|v| v.0 == ew.step)
                .is_some_and(|v| v.2.as_str() == ew.value),
            "head" => self
                .entry_heads
                .iter()
                .rev()
                .find(|h| h.0 == ew.step)
                .is_some_and(|h| h.1 == ew.value),
            _ => false,
        }
    }

    /// Whether a skip rule holds, with the facts it read.
    fn predicate_holds(&self, p: &Predicate) -> Option<Vec<(String, String)>> {
        let mut facts = Vec::new();
        self.eval(p, &mut facts).then_some(facts)
    }

    fn eval(&self, p: &Predicate, facts: &mut Vec<(String, String)>) -> bool {
        match p {
            Predicate::TaskClass(l) => {
                facts.push(("task_class".into(), self.task_class.as_str().into()));
                l.contains(&self.task_class)
            }
            Predicate::DiffLinesAtMost(n) => match &self.diff {
                Some(d) => {
                    facts.push(("diff_lines".into(), d.lines.to_string()));
                    d.lines <= *n
                }
                None => {
                    facts.push(("diff_lines".into(), "unknown".into()));
                    false
                }
            },
            Predicate::PathsOnly(globs) => match &self.diff {
                Some(d) => {
                    facts.push(("paths".into(), d.paths.join(", ")));
                    d.paths
                        .iter()
                        .all(|path| globs.iter().any(|g| glob_match(g, path)))
                }
                None => {
                    facts.push(("paths".into(), "unknown".into()));
                    false
                }
            },
            Predicate::LastVerdict(v) => {
                let last = self.entry_verdicts.last().map(|x| x.2);
                facts.push((
                    "last_verdict".into(),
                    last.map_or("none".into(), |x| x.as_str().into()),
                ));
                last == Some(*v)
            }
            Predicate::All(ps) => ps.iter().all(|q| self.eval(q, facts)),
            Predicate::Any(ps) => ps.iter().any(|q| self.eval(q, facts)),
        }
    }

    fn gate_state(&self, g: Gate) -> GateState {
        match g {
            Gate::OwnerPick => {
                if self.gate_answered {
                    GateState::Holds
                } else {
                    GateState::Pending
                }
            }
            Gate::ReviewApproved => {
                match self.head.as_ref().and_then(|h| self.verdict_by_head.get(h)) {
                    Some(Verdict::Approve) => GateState::Holds,
                    Some(Verdict::Changes) => GateState::Fails,
                    None => GateState::Pending,
                }
            }
            g => match &self.head {
                Some(h) => match self.gate_facts.get(&(g, h.clone())) {
                    // A red check that already caused a return is spent: the
                    // gate waits for a new reading for this head, such as a
                    // re-run's result.
                    Some((GateState::Fails, fact))
                        if self.spent_failures.contains(&(g, h.clone(), fact.clone())) =>
                    {
                        GateState::Pending
                    }
                    Some((s, _)) => *s,
                    None => GateState::Pending,
                },
                None => GateState::Pending,
            },
        }
    }

    fn read_gate(
        &mut self,
        i: usize,
        gates: &[Gate],
        on_fail: Option<&OnFail>,
        out: &mut Vec<Action>,
    ) {
        let states: Vec<(Gate, GateState)> =
            gates.iter().map(|&g| (g, self.gate_state(g))).collect();
        if let Some(&(failed, _)) = states.iter().find(|s| s.1 == GateState::Fails) {
            // Only a red check can be renewed without a push, so only it is
            // spent; every red check reading of this head is, whichever gate
            // failed first.
            if let Some(h) = self.head.clone()
                && states
                    .iter()
                    .any(|s| s.0 == Gate::CiGreen && s.1 == GateState::Fails)
                && let Some((_, fact)) = self.gate_facts.get(&(Gate::CiGreen, h.clone()))
            {
                let fact = fact.clone();
                self.spent_failures.insert((Gate::CiGreen, h, fact));
            }
            let execution = self.gate_execution(i);
            self.trace.push(TraceEntry {
                execution,
                step: self.def.steps[i].id.clone(),
                outcome: Outcome::Failed {
                    code: failed.as_str().to_owned(),
                },
            });
            self.gate_return(i, on_fail, None, out);
            return;
        }
        // Nothing is red: ask the owner this execution's question, once.
        if gates.contains(&Gate::OwnerPick) && self.gate_ask.is_none() {
            let execution = self.execution_id(i);
            out.push(Action::AskOwner {
                execution: execution.clone(),
                step: self.def.steps[i].id.clone(),
            });
            self.gate_ask = Some(execution);
        }
        if states.iter().all(|s| s.1 == GateState::Holds) {
            let execution = self.gate_execution(i);
            self.left_by_no_change = None;
            self.pass(i, execution, false, out);
        }
    }

    /// The gate execution's ID: the one its owner question was asked under,
    /// or a new one.
    fn gate_execution(&mut self, i: usize) -> String {
        self.gate_answered = false;
        match self.gate_ask.take() {
            Some(execution) => execution,
            None => self.execution_id(i),
        }
    }

    /// A failed gate, or an unreviewed head after a `no_change` exit: return
    /// into the loop as a new entry, or stop when the returns are spent.
    fn gate_return(
        &mut self,
        i: usize,
        on_fail: Option<&OnFail>,
        at_first: Option<usize>,
        out: &mut Vec<Action>,
    ) {
        let used = self.returns_by_gate.get(&i).copied().unwrap_or(0);
        let Some(of) = on_fail.filter(|of| used < of.max_returns) else {
            self.stop(StopRule::GateReturns, out);
            return;
        };
        let Some(j) = self.def.loops.iter().position(|l| l.id == of.enter) else {
            self.stop(StopRule::GateReturns, out);
            return;
        };
        self.returns_by_gate.insert(i, used + 1);
        self.returns += 1;
        self.new_entry(j);
        let target = match at_first {
            Some(first) => first,
            None => self
                .def
                .steps
                .iter()
                .position(|s| s.id == of.at)
                .unwrap_or(self.loop_first[j]),
        };
        self.enter(target, out);
    }

    fn head_changed(&mut self, out: &mut Vec<Action>) {
        let i = self.step;
        // After a no_change exit, a head no review in this entry has read
        // brings the loop back, as a gate return.
        if let Some(j) = self.left_by_no_change
            && i == self.loop_last[j] + 1
            && self.active.is_none()
            && let Some(h) = &self.head
            && !self.entry_verdicts.iter().any(|v| &v.1 == h)
            && let StepKind::Gate { on_fail, .. } = &self.def.steps[i].kind
        {
            let on_fail = on_fail.clone();
            let first = self.loop_first[j];
            self.gate_return(i, on_fail.as_ref(), Some(first), out);
            return;
        }
        self.progress(out);
    }
}

/// A glob over `/`-separated paths: `*` matches within a segment, `**`
/// matches any number of segments, `?` one character.
///
/// Both levels use the iterative wildcard match that backtracks only to the
/// latest star, so the cost is bounded by the product of the lengths (paths
/// come from the pull request, globs from the owner's definition), never
/// exponential in the number of stars.
pub fn glob_match(glob: &str, path: &str) -> bool {
    let p: Vec<&str> = glob.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    wildcard(
        &p,
        &s,
        |x| *x == "**",
        |a, b| {
            let a: Vec<char> = a.chars().collect();
            let b: Vec<char> = b.chars().collect();
            wildcard(&a, &b, |c| *c == '*', |x, y| *x == '?' || x == y)
        },
    )
}

/// Whether `pattern` matches all of `text`, where an element for which
/// `is_star` holds matches any run of elements (none included) and any other
/// element matches one element by `matches`.
fn wildcard<P, T>(
    pattern: &[P],
    text: &[T],
    is_star: impl Fn(&P) -> bool,
    matches: impl Fn(&P, &T) -> bool,
) -> bool {
    let (mut p, mut t) = (0, 0);
    // The latest star's position, and the text position it was tried from.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && is_star(&pattern[p]) {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && matches(&pattern[p], &text[t]) {
            p += 1;
            t += 1;
        } else if let Some((sp, st)) = star {
            // Let the latest star take one more element, and try again.
            star = Some((sp, st + 1));
            p = sp + 1;
            t = st + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(is_star)
}
