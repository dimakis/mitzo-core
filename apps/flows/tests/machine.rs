//! The step machine against docs/flows.md section 4.2: its seven traces for
//! version 1, and the rules slice 4a's acceptance tests name.

mod common;

use std::collections::BTreeSet;

use mitzo_flows::Definition;
use mitzo_flows::lists::{Gate, StopRule, TaskClass, Verdict};
use mitzo_flows::machine::*;

/// A full commit ID made of one repeated hex digit.
fn h(c: char) -> String {
    c.to_string().repeat(40)
}

struct Run {
    m: Machine<'static>,
    actions: Vec<Action>,
    /// Gate readings sent so far: each new reading gets its own identity.
    readings: u64,
}

fn v1() -> &'static Definition {
    Box::leak(Box::new(common::valid("version-1.toml")))
}

fn v1_with(edits: &[(&str, &str)]) -> &'static Definition {
    let mut text = common::version_1_text();
    for (old, new) in edits {
        let next = text.replacen(old, new, 1);
        assert_ne!(next, text, "edit {old:?} did not apply");
        text = next;
    }
    Box::leak(Box::new(
        mitzo_flows::validate(&text, &common::capabilities()).unwrap(),
    ))
}

impl Run {
    fn new(def: &'static Definition, class: TaskClass) -> Self {
        let (m, actions) = Machine::start(def, "run-1", class);
        Run {
            m,
            actions,
            readings: 0,
        }
    }

    fn ev(&mut self, e: Event) -> &mut Self {
        let a = self.m.apply(e).unwrap_or_else(|r| panic!("refused: {r:?}"));
        self.actions.extend(a);
        self
    }

    /// The last delivery, which must be for `step`.
    fn delivered(&self, step: &str) -> (String, Option<String>) {
        match self
            .actions
            .iter()
            .rev()
            .find(|a| matches!(a, Action::Deliver { .. }))
        {
            Some(Action::Deliver {
                execution,
                step: s,
                head,
                ..
            }) => {
                assert_eq!(s, step, "last delivery: {:#?}", self.actions);
                (execution.clone(), head.clone())
            }
            _ => panic!("no delivery for {step}: {:#?}", self.actions),
        }
    }

    fn deliveries_of(&self, step: &str) -> usize {
        self.actions
            .iter()
            .filter(|a| matches!(a, Action::Deliver { step: s, .. } if s == step))
            .count()
    }

    /// The active step reports and its turn ends.
    fn turn(&mut self, step: &str, report: ReportFacts) -> &mut Self {
        let (execution, _) = self.delivered(step);
        self.ev(Event::RoleReported {
            execution: execution.clone(),
            report,
        });
        self.ev(Event::TurnEnded { execution })
    }

    fn plan(&mut self) -> &mut Self {
        self.turn("design", ReportFacts::Plan)
    }

    fn done(&mut self, step: &str, head: &str) -> &mut Self {
        self.turn(step, ReportFacts::Done { head: head.into() })
    }

    fn review(&mut self, verdict: Verdict) -> &mut Self {
        let (_, head) = self.delivered("review");
        let head = head.expect("a review is for a head");
        self.turn("review", ReportFacts::Verdict { head, verdict })
    }

    fn open(&mut self, head: &str) -> &mut Self {
        self.ev(Event::PullRequestOpen {
            head: head.into(),
            diff: None,
        })
    }

    fn push(&mut self, head: &str) -> &mut Self {
        self.ev(Event::PullRequestHeadChanged {
            head: head.into(),
            diff: None,
        })
    }

    /// A new reading of `gate` for `head`.
    fn gate(&mut self, gate: Gate, head: &str, state: GateState) -> &mut Self {
        self.readings += 1;
        let fact = format!("reading-{}", self.readings);
        self.gate_fact(gate, head, state, &fact)
    }

    /// A reading with a given identity (the same one twice is a re-send).
    fn gate_fact(&mut self, gate: Gate, head: &str, state: GateState, fact: &str) -> &mut Self {
        self.ev(Event::Gate {
            gate,
            head: head.into(),
            state,
            fact: fact.into(),
        })
    }

    fn asked(&self, step: &str) -> Vec<String> {
        self.actions
            .iter()
            .filter_map(|a| match a {
                Action::AskOwner { execution, step: s } if s == step => Some(execution.clone()),
                _ => None,
            })
            .collect()
    }

    fn green(&mut self, head: &str) -> &mut Self {
        self.gate(Gate::CiGreen, head, GateState::Holds)
            .gate(Gate::CentaurClean, head, GateState::Holds)
            .gate(Gate::RepositoryGate, head, GateState::Holds)
    }

    fn ci_red(&mut self, head: &str) -> &mut Self {
        self.gate(Gate::CiGreen, head, GateState::Fails)
    }

    fn waiting(&self) -> (String, Waiting) {
        let (s, w) = self.m.waiting().expect("the run has ended");
        (s.to_owned(), w)
    }

    fn outcomes(&self, step: &str) -> Vec<Outcome> {
        self.m
            .trace()
            .iter()
            .filter(|t| t.step == step)
            .map(|t| t.outcome.clone())
            .collect()
    }

    fn assert_unique_executions(&self) {
        let ids: Vec<&str> = self
            .m
            .trace()
            .iter()
            .map(|t| t.execution.as_str())
            .collect();
        let set: BTreeSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), set.len(), "an execution ID was reused: {ids:#?}");
        let delivered: Vec<&str> = self
            .actions
            .iter()
            .filter_map(|a| match a {
                Action::Deliver { execution, .. } | Action::AskOwner { execution, .. } => {
                    Some(execution.as_str())
                }
                _ => None,
            })
            .collect();
        let dset: BTreeSet<&str> = delivered.iter().copied().collect();
        assert_eq!(
            delivered.len(),
            dset.len(),
            "an inbox key was reused: {delivered:#?}"
        );
        for id in ids.iter().chain(&delivered) {
            assert!(
                mitzo_flows::is_execution_id(id),
                "{id} is not an execution ID"
            );
        }
    }
}

/// Design and implement for a `server` run, up to the pull request opened
/// at head A.
fn to_open_pr(def: &'static Definition) -> Run {
    let mut r = Run::new(def, TaskClass::Server);
    r.plan();
    r.open(&h('a'));
    r.done("implement", &h('a'));
    r
}

// ----- The seven traces (section 4.2) -----

#[test]
fn trace_1_a_pull_request_never_pushed_to_again_is_reviewed() {
    let mut r = Run::new(v1(), TaskClass::Server);
    r.plan();
    // The PR is opened during implement, long before review.
    r.open(&h('a'));
    r.done("implement", &h('a'));
    // Review runs at once for the current head, with no new event.
    let (_, head) = r.delivered("review");
    assert_eq!(head, Some(h('a')));
    r.review(Verdict::Approve);
    // Address is skipped by last_verdict; the loop exits; the gate.
    assert!(matches!(r.outcomes("address")[0], Outcome::Skipped { .. }));
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    r.green(&h('a'));
    assert_eq!(r.m.terminal(), Some(&Terminal::ReadyToLand));
    assert!(
        r.actions
            .iter()
            .any(|a| matches!(a, Action::HandOff { role, .. } if role == "lander"))
    );
    r.assert_unique_executions();
}

#[test]
fn implement_waits_for_a_pull_request_after_its_report() {
    let mut r = Run::new(v1(), TaskClass::Server);
    r.plan();
    r.done("implement", &h('a'));
    assert_eq!(r.waiting(), ("implement".into(), Waiting::PullRequest));
    r.open(&h('a'));
    assert_eq!(r.delivered("review").1, Some(h('a')));
}

#[test]
fn trace_2_review_exhausted_then_ci_red() {
    let mut r = to_open_pr(v1());
    let heads = ['b', 'c', 'd'];
    for c in heads {
        r.review(Verdict::Changes);
        r.done("address", &h(c)).push(&h(c));
    }
    // Three changes verdicts: continue_to_gate.
    assert_eq!(r.deliveries_of("review"), 3);
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    // CI red: return 1 enters the loop at address, round 1, a new execution.
    r.ci_red(&h('d'));
    let (exec, _) = r.delivered("address");
    assert!(exec.contains("/e2/r1/g1/"), "{exec}");
    r.done("address", &h('e')).push(&h('e'));
    // Review runs for the new head.
    let (exec, head) = r.delivered("review");
    assert_eq!(head, Some(h('e')));
    assert!(exec.contains("/e2/r2/g1/"), "{exec}");
    r.assert_unique_executions();
}

#[test]
fn trace_3_approved_then_ci_red() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    r.ci_red(&h('a'));
    // A new loop entry with no verdict: address runs (not skipped by the
    // approval from before the return), with the gate report.
    let (exec, _) = r.delivered("address");
    assert!(exec.contains("/e2/r1/g1/"), "{exec}");
    r.done("address", &h('b')).push(&h('b'));
    // The old approval did not exit the loop: round 2 reviews the new head.
    let (exec, head) = r.delivered("review");
    assert_eq!(head, Some(h('b')));
    assert!(exec.contains("/e2/r2/"), "{exec}");
    r.review(Verdict::Approve).green(&h('b'));
    assert_eq!(r.m.terminal(), Some(&Terminal::ReadyToLand));
    r.assert_unique_executions();
}

#[test]
fn trace_4_repeated_gate_returns_stop_on_the_fourth_failure() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    let mut head = 'a';
    for next in ['b', 'c', 'd'] {
        r.ci_red(&h(head));
        r.done("address", &h(next)).push(&h(next));
        r.review(Verdict::Approve);
        head = next;
    }
    assert!(r.m.terminal().is_none());
    r.ci_red(&h(head));
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::GateReturns
        })
    );
    // Every red gate was a new execution.
    let gate_failures = r.outcomes("merge_gate").len();
    assert_eq!(gate_failures, 4);
    r.assert_unique_executions();
}

#[test]
fn trace_5a_an_address_turn_that_pushes_nothing_goes_to_the_gate() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Changes);
    // Address declines the findings: reports the delivered head, no push.
    r.done("address", &h('a'));
    assert_eq!(
        r.outcomes("address"),
        vec![Outcome::Passed { no_change: true }]
    );
    // continue_to_gate: the gate judges the same head.
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    assert_eq!(r.deliveries_of("review"), 1);
    r.green(&h('a'));
    assert_eq!(r.m.terminal(), Some(&Terminal::ReadyToLand));
}

#[test]
fn trace_5b_a_declined_verdict_stops_a_stop_flow() {
    let def = v1_with(&[
        (
            "on_exhausted = \"continue_to_gate\"",
            "on_exhausted = \"stop\"",
        ),
        (
            "gate = [\"ci_green\", \"centaur_clean\", \"repository_gate\"]",
            "gate = [\"ci_green\", \"repository_gate\"]",
        ),
    ]);
    let mut r = to_open_pr(def);
    r.review(Verdict::Changes);
    r.done("address", &h('a'));
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::ReviewDeclined
        })
    );
}

#[test]
fn trace_5c_a_flaky_check_rerun_without_a_push() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    r.ci_red(&h('a'));
    // Return 1 enters at address with no verdict; the implementer re-runs
    // the check and pushes nothing.
    r.done("address", &h('a'));
    assert_eq!(
        r.outcomes("address").last(),
        Some(&Outcome::Passed { no_change: true })
    );
    // Back to the gate on the same head, with no new review. The red result
    // that caused the return is spent: the gate waits for the re-run.
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    assert_eq!(r.deliveries_of("review"), 1);
    r.green(&h('a'));
    assert_eq!(r.m.terminal(), Some(&Terminal::ReadyToLand));
    r.assert_unique_executions();
}

#[test]
fn a_rerun_that_is_still_red_is_another_return() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    r.ci_red(&h('a'));
    r.done("address", &h('a'));
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    // The re-run is red again on the same head: return 2.
    r.ci_red(&h('a'));
    let (exec, _) = r.delivered("address");
    assert!(exec.contains("/e3/r1/g2/"), "{exec}");
}

#[test]
fn trace_6_a_push_the_watch_has_not_yet_seen() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Changes);
    // Address reports head B; the watch still shows A.
    r.done("address", &h('b'));
    assert_ne!(
        r.outcomes("address").last(),
        Some(&Outcome::Passed { no_change: true })
    );
    assert_eq!(r.waiting(), ("address".into(), Waiting::Push));
    // The watch shows C (not the reported B): any other head will do.
    r.push(&h('c'));
    assert_eq!(
        r.outcomes("address"),
        vec![Outcome::Passed { no_change: false }]
    );
    // The next review is for the watch's current head.
    assert_eq!(r.delivered("review").1, Some(h('c')));
}

#[test]
fn trace_7a_a_push_after_the_report_seen_by_the_turns_end() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Changes);
    let (exec, _) = r.delivered("address");
    r.ev(Event::RoleReported {
        execution: exec.clone(),
        report: ReportFacts::Done { head: h('a') },
    });
    r.push(&h('b'));
    r.ev(Event::TurnEnded { execution: exec });
    assert_eq!(
        r.outcomes("address"),
        vec![Outcome::Passed { no_change: false }]
    );
    assert_eq!(r.delivered("review").1, Some(h('b')));
}

#[test]
fn trace_7b_a_push_after_the_report_seen_after_the_turns_end() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Changes);
    r.done("address", &h('a'));
    assert_eq!(
        r.outcomes("address"),
        vec![Outcome::Passed { no_change: true }]
    );
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    // The watch shows the push now: the loop runs again for it, as a gate
    // return.
    r.push(&h('b'));
    let (exec, head) = r.delivered("review");
    assert_eq!(head, Some(h('b')));
    assert!(exec.contains("/e2/r1/g1/"), "{exec}");
    r.assert_unique_executions();
}

#[test]
fn trace_7c_with_no_returns_left_the_unseen_push_stops_the_run() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    // Two returns, each fixed and approved.
    let mut head = 'a';
    for next in ['b', 'c'] {
        r.ci_red(&h(head));
        r.done("address", &h(next)).push(&h(next));
        r.review(Verdict::Approve);
        head = next;
    }
    // The third return: address re-runs a check and pushes nothing, so the
    // entry has no verdict and goes to the gate.
    r.ci_red(&h(head));
    r.done("address", &h(head));
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    // A push it had not seen would be a fourth return: none is left.
    r.push(&h('e'));
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::GateReturns
        })
    );
}

// ----- Slice 4a's other acceptance tests -----

#[test]
fn three_red_reviews_stop_or_continue_by_on_exhausted() {
    let stop = v1_with(&[
        (
            "on_exhausted = \"continue_to_gate\"",
            "on_exhausted = \"stop\"",
        ),
        (
            "gate = [\"ci_green\", \"centaur_clean\", \"repository_gate\"]",
            "gate = [\"ci_green\", \"repository_gate\"]",
        ),
    ]);
    for (def, expect_stop) in [(v1(), false), (stop, true)] {
        let mut r = to_open_pr(def);
        for c in ['b', 'c', 'd'] {
            r.review(Verdict::Changes);
            r.done("address", &h(c)).push(&h(c));
        }
        if expect_stop {
            assert_eq!(
                r.m.terminal(),
                Some(&Terminal::Stopped {
                    rule: StopRule::ReviewRounds
                })
            );
        } else {
            assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
        }
    }
}

#[test]
fn a_skipped_step_records_its_rule_and_facts() {
    let mut r = Run::new(v1(), TaskClass::Fix);
    match &r.outcomes("design")[0] {
        Outcome::Skipped { rule, facts } => {
            assert_eq!(rule, "{ task_class = [\"fix\", \"landing\"] }");
            assert_eq!(facts, &vec![("task_class".to_owned(), "fix".to_owned())]);
        }
        other => panic!("{other:?}"),
    }
    // Implement is delivered first.
    r.open(&h('a'));
    r.done("implement", &h('a'));
    let (_, head) = r.delivered("review");
    assert_eq!(head, Some(h('a')));
}

#[test]
fn diff_predicates_read_the_head_s_diff() {
    let def = v1_with(&[(
        "skip_if = { last_verdict = \"approve\" }",
        "skip_if = { any = [{ last_verdict = \"approve\" }, { all = [{ diff_lines_at_most = 10 }, { paths_only = [\"docs/**\"] }] }] }",
    )]);
    let mut r = Run::new(def, TaskClass::Server);
    r.plan();
    r.ev(Event::PullRequestOpen {
        head: h('a'),
        diff: Some(DiffFacts {
            lines: 4,
            paths: vec!["docs/a/b.md".into()],
        }),
    });
    r.done("implement", &h('a'));
    r.review(Verdict::Changes);
    match &r.outcomes("address")[0] {
        Outcome::Skipped { facts, .. } => {
            assert!(
                facts.contains(&("diff_lines".to_owned(), "4".to_owned())),
                "{facts:?}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_approval_before_a_gate_return_neither_skips_address_nor_exits_the_loop() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    r.ci_red(&h('a'));
    assert!(matches!(
        r.outcomes("address").last(),
        Some(Outcome::Skipped { .. })
    ));
    // The last address outcome is the skip from entry 1; entry 2's address
    // was delivered.
    let (exec, _) = r.delivered("address");
    assert!(exec.contains("/e2/"));
    r.done("address", &h('b')).push(&h('b'));
    assert_eq!(r.delivered("review").1, Some(h('b')));
}

#[test]
fn the_review_bound_is_rounds_plus_returns_times_rounds_less_one() {
    // Version 1: 3 + 3 x 2 = 9 reviews, then the fourth gate failure stops.
    // Every review says changes, every address pushes, every gate is red.
    let mut r = to_open_pr(v1());
    let mut watch = h('a');
    let mut n = 0u64;
    while r.m.terminal().is_none() {
        match r.waiting() {
            (s, Waiting::Turn { .. }) if s == "review" => {
                r.review(Verdict::Changes);
            }
            (s, Waiting::Turn { .. }) if s == "address" => {
                n += 1;
                watch = format!("{:040x}", 0x1000 + n);
                r.done("address", &watch.clone()).push(&watch.clone());
            }
            (s, Waiting::Gate) if s == "merge_gate" => {
                r.ci_red(&watch.clone());
            }
            other => panic!("unexpected wait {other:?}"),
        }
    }
    assert_eq!(r.deliveries_of("review"), 9);
    assert_eq!(r.m.deliveries("reviewer"), 9);
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::GateReturns
        })
    );
    r.assert_unique_executions();
}

#[test]
fn the_reviewer_s_turns_bound_reviews_first_when_smaller() {
    let def = v1_with(&[(
        "budget = { requests = 80, turns = 9, fresh_starts = 9 }",
        "budget = { requests = 80, turns = 4, fresh_starts = 9 }",
    )]);
    let mut r = to_open_pr(def);
    for c in ['b', 'c', 'd'] {
        r.review(Verdict::Changes);
        r.done("address", &h(c)).push(&h(c));
    }
    r.ci_red(&h('d'));
    r.done("address", &h('e')).push(&h('e'));
    // The fourth review was the last the budget allows.
    r.review(Verdict::Changes);
    r.done("address", &h('f')).push(&h('f'));
    assert_eq!(r.m.deliveries("reviewer"), 4);
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::RoleBudget
        })
    );
}

#[test]
fn reports_are_bound_to_the_active_execution() {
    let mut r = to_open_pr(v1());
    let (review_exec, head) = r.delivered("review");
    let head = head.unwrap();
    // An implementer's kind of report for the review step is refused.
    assert_eq!(
        r.m.apply(Event::RoleReported {
            execution: review_exec.clone(),
            report: ReportFacts::Done { head: head.clone() }
        }),
        Err(Refused::ReportWrongKind)
    );
    r.ev(Event::RoleReported {
        execution: review_exec.clone(),
        report: ReportFacts::Verdict {
            head: head.clone(),
            verdict: Verdict::Changes,
        },
    });
    // One report per execution.
    assert_eq!(
        r.m.apply(Event::RoleReported {
            execution: review_exec.clone(),
            report: ReportFacts::Verdict {
                head: head.clone(),
                verdict: Verdict::Approve
            },
        }),
        Err(Refused::ReportConflict)
    );
    r.ev(Event::TurnEnded {
        execution: review_exec.clone(),
    });
    // A delayed report from the old review turn is stale.
    assert_eq!(
        r.m.apply(Event::RoleReported {
            execution: review_exec,
            report: ReportFacts::Verdict {
                head,
                verdict: Verdict::Approve
            },
        }),
        Err(Refused::ReportStale)
    );
}

#[test]
fn a_turn_that_ends_without_a_report_fails_with_no_report() {
    let mut r = Run::new(v1(), TaskClass::Server);
    let (exec, _) = r.delivered("design");
    r.ev(Event::TurnEnded { execution: exec });
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Failed {
            step: "design".into(),
            code: "no_report".into()
        })
    );
    assert_eq!(r.m.apply(Event::OwnerStopped), Err(Refused::RunEnded));
}

#[test]
fn a_review_naming_another_head_fails_with_head_mismatch() {
    let mut r = to_open_pr(v1());
    r.turn(
        "review",
        ReportFacts::Verdict {
            head: h('9'),
            verdict: Verdict::Approve,
        },
    );
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Failed {
            step: "review".into(),
            code: "head_mismatch".into()
        })
    );
}

#[test]
fn a_step_advances_only_after_its_reported_turn_ends() {
    let mut r = Run::new(v1(), TaskClass::Server);
    let (exec, _) = r.delivered("design");
    r.ev(Event::RoleReported {
        execution: exec.clone(),
        report: ReportFacts::Plan,
    });
    assert_eq!(
        r.waiting(),
        (
            "design".into(),
            Waiting::Turn {
                report: true,
                turn_ended: false
            }
        )
    );
    r.ev(Event::TurnEnded { execution: exec });
    r.delivered("implement");
}

#[test]
fn stops_from_the_owner_and_the_deadline() {
    let mut r = to_open_pr(v1());
    r.ev(Event::OwnerStopped);
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::OwnerStop
        })
    );
    let mut r = to_open_pr(v1());
    r.ev(Event::Deadline);
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::Deadline
        })
    );
}

#[test]
fn replaying_the_same_events_gives_the_same_actions() {
    let def = v1();
    let events = vec![
        Event::RoleReported {
            execution: "run-1/design/e0/r0/g0/a1".into(),
            report: ReportFacts::Plan,
        },
        Event::TurnEnded {
            execution: "run-1/design/e0/r0/g0/a1".into(),
        },
        Event::PullRequestOpen {
            head: h('a'),
            diff: None,
        },
        Event::RoleReported {
            execution: "run-1/implement/e0/r0/g0/a1".into(),
            report: ReportFacts::Done { head: h('a') },
        },
        Event::TurnEnded {
            execution: "run-1/implement/e0/r0/g0/a1".into(),
        },
    ];
    let run = |events: &[Event]| {
        let (mut m, mut out) = Machine::start(def, "run-1", TaskClass::Server);
        for e in events {
            out.extend(m.apply(e.clone()).unwrap());
        }
        (out, m.trace().to_vec())
    };
    let (a, ta) = run(&events);
    let (b, tb) = run(&events);
    assert_eq!(a, b);
    assert_eq!(ta, tb);
    assert!(
        a.iter()
            .any(|x| matches!(x, Action::Deliver { step, .. } if step == "review"))
    );
}

#[test]
fn globs() {
    assert!(glob_match("docs/**", "docs/a/b.md"));
    assert!(glob_match("docs/*.md", "docs/a.md"));
    assert!(!glob_match("docs/*.md", "docs/a/b.md"));
    assert!(glob_match("**/*.rs", "src/x/y.rs"));
    assert!(!glob_match("src/**", "docs/a.md"));
    assert!(glob_match("src/**", "src"));
    assert!(glob_match("**", "a/b/c"));
    assert!(glob_match("src/**/test?.rs", "src/a/b/test1.rs"));
    assert!(!glob_match("src/**/test?.rs", "src/a/b/test12.rs"));
    assert!(glob_match("a*b*c", "aXXbYYc"));
    assert!(!glob_match("a*b*c", "aXXbYY"));
    assert!(glob_match("é?", "éü"));
}

#[test]
fn a_glob_with_many_stars_against_a_long_path_is_cheap() {
    // Exponential with naive backtracking; bounded here by the lengths.
    let long = "a".repeat(1024);
    let stars = format!("{}b", "a*".repeat(30));
    assert!(!glob_match(&stars, &long));
    let deep = vec!["a"; 512].join("/");
    let doubles = format!("{}z", "**/".repeat(30));
    assert!(!glob_match(&doubles, &deep));
    let mixed = format!("{}*z*", "**/*a*/".repeat(20));
    assert!(!glob_match(&mixed, &deep));
}

// ----- Gate returns, readings and the owner's pick -----

#[test]
fn a_flow_whose_first_step_is_in_a_loop_counts_from_entry_and_round_one() {
    let def = v1_with(&[(
        r#"steps = ["review", "address"]"#,
        r#"steps = ["design", "implement", "review", "address"]"#,
    )]);
    let r = Run::new(def, TaskClass::Server);
    let (exec, _) = r.delivered("design");
    assert!(exec.contains("/design/e1/r1/g0/"), "{exec}");
    r.assert_unique_executions();
}

#[test]
fn a_declined_centaur_fix_is_another_return_until_max_returns() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    // Centaur asks for a fix on head A; it is never re-reviewed, since the
    // head does not change.
    r.gate(Gate::CentaurClean, &h('a'), GateState::Fails);
    for g in 1..=3 {
        let (exec, _) = r.delivered("address");
        assert!(exec.contains(&format!("/g{g}/")), "{exec}");
        // The implementer declines the findings and pushes nothing: the gate
        // is still red at once, which is the next return (or the stop).
        r.done("address", &h('a'));
    }
    assert_eq!(
        r.m.terminal(),
        Some(&Terminal::Stopped {
            rule: StopRule::GateReturns
        })
    );
    assert_eq!(r.deliveries_of("address"), 3);
    r.assert_unique_executions();
}

#[test]
fn ci_and_centaur_both_red_the_check_is_spent_and_centaur_returns_again() {
    let mut r = to_open_pr(v1());
    // Both readings arrive while the review runs.
    r.ci_red(&h('a'));
    r.gate(Gate::CentaurClean, &h('a'), GateState::Fails);
    r.review(Verdict::Approve);
    // Return 1, on the first red gate the step reads (its gates are sorted).
    // The implementer re-runs the check and pushes nothing: Centaur is
    // still red, so that is return 2 at once.
    r.done("address", &h('a'));
    assert_eq!(r.deliveries_of("address"), 2);
    // A new Centaur reading is clean (its threads were resolved), and the
    // implementer pushes nothing again.
    r.gate(Gate::CentaurClean, &h('a'), GateState::Holds);
    r.done("address", &h('a'));
    // The red check was spent by return 1 although Centaur failed first: the
    // gate waits for the re-run's result instead of returning on it.
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    assert_eq!(r.deliveries_of("address"), 2);
    // The re-run is red: return 3.
    r.ci_red(&h('a'));
    let fail = |code: &str| Outcome::Failed { code: code.into() };
    assert_eq!(
        r.outcomes("merge_gate"),
        vec![
            fail("centaur_clean"),
            fail("centaur_clean"),
            fail("ci_green")
        ]
    );
    assert_eq!(r.deliveries_of("address"), 3);
    r.assert_unique_executions();
}

#[test]
fn a_red_check_sent_again_is_not_a_new_reading() {
    let mut r = to_open_pr(v1());
    r.review(Verdict::Approve);
    r.gate_fact(Gate::CiGreen, &h('a'), GateState::Fails, "check-run-1");
    // Return 1; the implementer re-runs the check and pushes nothing.
    r.done("address", &h('a'));
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    // The watch sends the same red reading again (at recovery, say): it is
    // spent, and the gate keeps waiting for the re-run's result.
    r.gate_fact(Gate::CiGreen, &h('a'), GateState::Fails, "check-run-1");
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    assert_eq!(r.deliveries_of("address"), 1);
    // The re-run's own reading, still red: return 2.
    r.gate_fact(Gate::CiGreen, &h('a'), GateState::Fails, "check-run-2");
    let (exec, _) = r.delivered("address");
    assert!(exec.contains("/g2/"), "{exec}");
}

fn owner_pick_flow() -> &'static Definition {
    v1_with(&[(
        r#"gate = ["ci_green", "centaur_clean", "repository_gate"]"#,
        r#"gate = ["owner_pick", "ci_green", "centaur_clean", "repository_gate"]"#,
    )])
}

#[test]
fn an_owner_pick_gate_asks_its_own_question_and_holds_once_answered() {
    let mut r = to_open_pr(owner_pick_flow());
    r.review(Verdict::Approve);
    // The gate step asks the owner, once.
    let asked = r.asked("merge_gate");
    assert_eq!(asked.len(), 1, "{:#?}", r.actions);
    r.green(&h('a'));
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    assert_eq!(r.asked("merge_gate").len(), 1);
    // Another execution's answer is not this question's.
    r.ev(Event::OwnerAnswered {
        execution: "run-1/merge_gate/e0/r0/g9/a1".into(),
    });
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    r.ev(Event::OwnerAnswered {
        execution: asked[0].clone(),
    });
    assert_eq!(r.m.terminal(), Some(&Terminal::ReadyToLand));
    // The gate's execution is the one its question was asked under.
    let gate_exec =
        r.m.trace()
            .iter()
            .find(|t| t.step == "merge_gate")
            .map(|t| t.execution.clone());
    assert_eq!(gate_exec, Some(asked[0].clone()));
    r.assert_unique_executions();
}

#[test]
fn an_owner_s_answer_counts_for_its_gate_execution_only() {
    let mut r = to_open_pr(owner_pick_flow());
    r.review(Verdict::Approve);
    let first = r.asked("merge_gate");
    r.ev(Event::OwnerAnswered {
        execution: first[0].clone(),
    });
    // The check is red: a return, though the owner had answered.
    r.ci_red(&h('a'));
    r.done("address", &h('b')).push(&h('b'));
    r.review(Verdict::Approve);
    // Back at the gate: a new question, and the old answer does not hold it.
    let asked = r.asked("merge_gate");
    assert_eq!(asked.len(), 2);
    assert_ne!(asked[0], asked[1]);
    r.green(&h('b'));
    r.ev(Event::OwnerAnswered {
        execution: asked[0].clone(),
    });
    assert_eq!(r.waiting(), ("merge_gate".into(), Waiting::Gate));
    r.ev(Event::OwnerAnswered {
        execution: asked[1].clone(),
    });
    assert_eq!(r.m.terminal(), Some(&Terminal::ReadyToLand));
    r.assert_unique_executions();
}

#[test]
fn an_owner_pick_gate_does_not_ask_while_another_gate_is_red() {
    let mut r = to_open_pr(owner_pick_flow());
    // The check is red before the gate is reached: the gate returns at once
    // and asks nothing.
    r.ci_red(&h('a'));
    r.review(Verdict::Approve);
    assert!(r.asked("merge_gate").is_empty(), "{:#?}", r.actions);
    let (exec, _) = r.delivered("address");
    assert!(exec.contains("/g1/"), "{exec}");
}
