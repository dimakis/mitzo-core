//! The reference model against its scenarios: every scenario passes on the
//! correct model, every planted bug is caught, and the coverage report says
//! which rows of the table the scenarios cite.
//!
//! Run with `--nocapture` to see the coverage report and the planted-bug
//! summary.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mitzo_judge_model::{Fault, ModelAdapter, Sizes};
use mitzo_judge_runner::{
    Coverage, PlantedBug, RowIds, Scenario, Verdict, check_planted, load_dir, run_suite,
};

/// Rows no scenario covers yet. Each later pull request removes the rows it
/// covers. The test fails if a row listed here is covered (remove it) or a
/// row not listed here is uncovered (cover it, or list it with a reason).
const PENDING: &[&str] = &[
    // 3.5 Rules revision 21 added: per-session grants (`session.serve`, the
    // three-valued powers and their sources) and the time-boxed grant
    // across all sessions. The model has only the `serves` list on an open,
    // as setup for ROLE-send.
    "SERVE",
    "GRANT-ALL",
    // 3.8 Limits, revision 21 with its 2026-12-17 amendment: per-tool approval expiry.
    "LIM-approval-expiry",
    // 3.12 Events, and the current-state reads (revision 21).
    "EV-read",
    "EV-subscribe",
    "EV-slow-subscriber",
    "EV-durable-first",
    "EV-closed-lists",
    "EV-who-reads",
    "EV-server-restart",
    "EV-login-expiry",
    "EV-needs-owner",
    "EV-content",
    "EV-command-id",
    "READ-state",
    // 4.3 Budget, and the enrolment interface (revision 21).
    "B1",
    "B2",
    "B3",
    "B4",
    "B5",
    "B-two-crashes",
    "B-two-asks",
    "ENROL",
    // 5 The recovery hold.
    "HOLD-at-risk",
    "HOLD-every-proposal",
    "HOLD-subagent",
    "HOLD-release",
    "HOLD-late-result",
    // 4.7.1 The relay's write rows (revision 21): operations of kind R. The
    // model has no relay yet.
    "W1",
    "W1a",
    "W2",
    "W2a",
    "W3",
    "W4",
    "W5",
    "W6",
    "W6a",
    "W6b",
    "W7",
    "W8",
];

fn model_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn rows() -> RowIds {
    RowIds::load(&model_dir().join("table-rows.txt")).expect("the row list loads")
}

fn scenarios() -> Vec<Scenario> {
    load_dir(&model_dir().join("scenarios"), &rows()).unwrap_or_else(|errors| panic!("{errors}"))
}

#[test]
fn every_scenario_passes_on_the_reference_model() {
    let scenarios = scenarios();
    let report = run_suite(&scenarios, &mut ModelAdapter::new());
    assert_eq!(
        report.verdict(),
        Verdict::Conformant,
        "\n{}",
        report.render()
    );
}

/// A scenario states free space as so many records, receipts, results and
/// contents, so its answers hold whatever a record's and a receipt's maximum
/// sizes are. A kernel's are its own.
#[test]
fn no_scenario_depends_on_the_record_sizes() {
    let scenarios = scenarios();
    for (record, receipt) in [(1, 1), (3, 40), (4_096, 512)] {
        let mut adapter = ModelAdapter::with_sizes(Sizes { record, receipt });
        let report = run_suite(&scenarios, &mut adapter);
        assert_eq!(
            report.verdict(),
            Verdict::Conformant,
            "\n{}",
            report.render()
        );
    }
}

#[test]
fn every_planted_bug_is_caught() {
    let scenarios = scenarios();
    let bugs = Fault::ALL
        .iter()
        .map(|&fault| PlantedBug {
            id: format!("{fault:?}"),
            adapter: Box::new(ModelAdapter::with_fault(fault)),
            caught_by: Vec::new(),
        })
        .collect();
    let report = check_planted(&scenarios, &mut ModelAdapter::new(), bugs);
    println!("planted bugs:\n{}", report.render());
    assert!(report.ok(), "\n{}", report.render());
}

#[test]
fn coverage_matches_the_pending_list() {
    let rows = rows();
    let coverage = Coverage::of(&scenarios(), &rows);
    println!("coverage of the transition table:\n{}", coverage.render());
    let pending: BTreeSet<&str> = PENDING.iter().copied().collect();
    assert_eq!(pending.len(), PENDING.len(), "PENDING lists a row twice");
    let uncovered: BTreeSet<&str> = coverage.uncovered().collect();
    let covered_but_pending: Vec<&&str> = pending.difference(&uncovered).collect();
    let uncovered_not_pending: Vec<&&str> = uncovered.difference(&pending).collect();
    assert!(
        covered_but_pending.is_empty() && uncovered_not_pending.is_empty(),
        "remove covered rows from PENDING: {covered_but_pending:?}; \
         cover these rows or list them in PENDING: {uncovered_not_pending:?}\n{}",
        coverage.render()
    );
}
