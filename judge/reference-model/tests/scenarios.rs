//! The reference model against its scenarios: every scenario passes on the
//! correct model, every planted bug is caught, and the coverage report says
//! which rows of the table the scenarios cite.
//!
//! Run with `--nocapture` to see the coverage report and the planted-bug
//! summary.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mitzo_judge_model::{Fault, ModelAdapter};
use mitzo_judge_runner::{
    Coverage, PlantedBug, RowIds, Scenario, Verdict, check_planted, load_dir, run_suite,
};

/// Rows no scenario covers yet. Each later pull request removes the rows it
/// covers. The test fails if a row listed here is covered (remove it) or a
/// row not listed here is uncovered (cover it, or list it with a reason).
const PENDING: &[&str] = &[
    // 3.3 Recovery.
    "R0",
    "R1",
    "R2",
    "R3",
    "R4",
    "R5",
    "R5a",
    "R6",
    // 3.5 Turns, sessions, commands and their rules.
    "T1",
    "T2",
    "T3",
    "T4",
    "T4a",
    "T5",
    "T6",
    "T7",
    "T8",
    "T9",
    "T9a",
    "T9b",
    "T10",
    "T10a",
    "S1",
    "S2",
    "S3",
    "S4",
    "S5",
    "S6",
    "S7",
    "S8",
    "S9",
    "S11",
    "CMD-submit",
    "CMD-cancel",
    "CMD-steer",
    "CMD-close",
    "CMD-revoke",
    "CMD-restart",
    "CMD-policy",
    "CMD-budget",
    "CMD-retry",
    "CMD-abandon",
    "CMD-approval",
    "CMD-acknowledge",
    "CMD-codes",
    "ROLE-send",
    "OPEN-config",
    "OPEN-always-asks",
    "OPEN-one-child",
    "OPEN-provider-only-for",
    "OPEN-grant",
    "ORIGIN",
    "INPUT-ID",
    "STEER-outcome",
    "STEER-one",
    "START-kind",
    // 3.6 Admission.
    "ADM-1-authenticate",
    "ADM-2-validate",
    "ADM-3-authorise",
    "ADM-4-duplicate",
    "ADM-5-mismatch",
    "ADM-6-stale",
    "ADM-7-state",
    "ADM-8-authority",
    "ADM-9-capacity",
    "ADM-10-admit",
    "ADM-grant-not-login",
    "ADM-scope",
    "ADM-credentials",
    // 3.7 Unknown messages.
    "UNK-display",
    "UNK-harness",
    "UNK-provider",
    "UNK-client",
    // 3.8 Limits.
    "LIM-approvals",
    "LIM-in-flight",
    "LIM-steers",
    "LIM-retries",
    "LIM-queries",
    "LIM-content",
    "LIM-native-pause",
    // 3.9 The send gate and mode changes.
    "GATE-order",
    "GATE-per-destination",
    "GATE-handover",
    "GATE-close",
    "GATE-close-no-wait",
    "GATE-revoke-receipt",
    "MODE-change",
    "CLOCK-first",
    "GATE-query",
    // 3.10 Storage.
    "STO-bounded-records",
    "STO-reserve",
    "STO-release",
    "STO-finished",
    "STO-step-unit",
    "STO-fail-stop",
    "STO-receipt",
    "F1",
    "F2",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "ROT-allowed",
    "ROT-carried",
    "ROT-cap-history",
    "ROT-epoch-history",
    "ROT-not-carried",
    // 3.12 Events.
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
    // 4.3 Budget.
    "B1",
    "B2",
    "B3",
    "B4",
    "B5",
    "B-two-crashes",
    "B-two-asks",
    // 5 The recovery hold.
    "HOLD-at-risk",
    "HOLD-every-proposal",
    "HOLD-subagent",
    "HOLD-release",
    "HOLD-late-result",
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
