//! The planted-bug harness: proof that a suite can tell right from wrong.
//!
//! A suite that passes a correct candidate says little unless it also refuses
//! broken ones. The harness runs the suite against a correct baseline and then
//! against each planted bug, a candidate that is wrong in one known way, and
//! requires that:
//!
//! - the baseline is conformant, since a suite that refuses everything would
//!   "catch" every bug while telling nothing;
//! - every planted bug is caught, meaning at least one scenario observed
//!   something other than what it expected. A bug that only made the adapter
//!   skip or error is refused by the judge, but not caught by any
//!   expectation, so it does not count;
//! - a bug that names the scenarios meant to catch it is caught by each one;
//! - there is at least one planted bug.

use std::fmt::{self, Write as _};

use crate::adapter::Adapter;
use crate::run::{SuiteReport, Verdict, run_suite};
use crate::scenario::Scenario;

/// A deliberately broken candidate the suite must catch.
pub struct PlantedBug<'a> {
    /// A short ID for reports.
    pub id: String,
    /// The broken candidate.
    pub adapter: Box<dyn Adapter + 'a>,
    /// Scenarios that must each catch this bug. When empty, any one will do.
    pub caught_by: Vec<String>,
}

impl fmt::Debug for PlantedBug<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlantedBug")
            .field("id", &self.id)
            .field("adapter", &self.adapter.name())
            .field("caught_by", &self.caught_by)
            .finish()
    }
}

/// How the suite did against one planted bug.
#[derive(Debug, Clone, PartialEq)]
pub struct BugResult {
    /// The bug's ID.
    pub id: String,
    /// Scenarios whose expectations it broke.
    pub caught_by: Vec<String>,
    /// Required catchers that did not catch it.
    pub missed_by: Vec<String>,
    /// The full suite report against this bug.
    pub report: SuiteReport,
}

impl BugResult {
    /// Whether the bug was caught as required.
    pub fn caught(&self) -> bool {
        !self.caught_by.is_empty() && self.missed_by.is_empty()
    }
}

/// The harness result.
#[derive(Debug, Clone, PartialEq)]
pub struct PlantedReport {
    /// The suite against the correct baseline.
    pub baseline: SuiteReport,
    /// One result per planted bug.
    pub bugs: Vec<BugResult>,
}

impl PlantedReport {
    /// Whether the baseline is conformant and every planted bug, of which
    /// there is at least one, was caught as required.
    pub fn ok(&self) -> bool {
        self.baseline.verdict() == Verdict::Conformant
            && !self.bugs.is_empty()
            && self.bugs.iter().all(BugResult::caught)
    }

    /// A human-readable summary.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "baseline: {:?}", self.baseline.verdict());
        if self.baseline.verdict() != Verdict::Conformant {
            let _ = write!(out, "{}", self.baseline.render());
        }
        if self.bugs.is_empty() {
            let _ = writeln!(out, "no planted bugs: the suite's sensitivity is unproven");
        }
        for bug in &self.bugs {
            let status = if bug.caught() { "caught" } else { "NOT CAUGHT" };
            let _ = write!(out, "{}: {status}", bug.id);
            if !bug.caught_by.is_empty() {
                let _ = write!(out, " by {}", bug.caught_by.join(", "));
            }
            if !bug.missed_by.is_empty() {
                let _ = write!(out, "; required but missed by {}", bug.missed_by.join(", "));
            }
            let _ = writeln!(out);
        }
        out
    }
}

/// Run `scenarios` against the baseline and every planted bug.
pub fn check_planted(
    scenarios: &[Scenario],
    baseline: &mut dyn Adapter,
    bugs: Vec<PlantedBug<'_>>,
) -> PlantedReport {
    let baseline = run_suite(scenarios, baseline);
    let bugs = bugs
        .into_iter()
        .map(|mut bug| {
            let report = run_suite(scenarios, bug.adapter.as_mut());
            let caught_by: Vec<String> = report.mismatched().map(str::to_owned).collect();
            let missed_by = bug
                .caught_by
                .iter()
                .filter(|required| !caught_by.contains(required))
                .cloned()
                .collect();
            BugResult {
                id: bug.id,
                caught_by,
                missed_by,
                report,
            }
        })
        .collect();
    PlantedReport { baseline, bugs }
}
