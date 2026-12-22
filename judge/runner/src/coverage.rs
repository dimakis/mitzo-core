//! Row coverage: which rows of the table the scenarios cite.
//!
//! Like the rest of the runner, this knows nothing about the table's contents.
//! It counts citations: every scenario cites exactly one row, so a row is
//! covered when at least one scenario cites it. Reserved rows are reported
//! apart, as rows the table says must not be encoded yet.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::rows::RowIds;
use crate::scenario::Scenario;

/// The coverage of a row list by a set of scenarios.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Each citable row, with the IDs of the scenarios that cite it.
    pub rows: BTreeMap<String, Vec<String>>,
    /// Rows the table reserves.
    pub reserved: Vec<String>,
}

impl Coverage {
    /// Count which rows `scenarios` cite. Scenarios loaded against `rows`
    /// cite only citable rows, so every citation lands on a listed row.
    pub fn of(scenarios: &[Scenario], rows: &RowIds) -> Self {
        let mut map: BTreeMap<String, Vec<String>> =
            rows.ids().map(|id| (id.to_owned(), Vec::new())).collect();
        for scenario in scenarios {
            map.entry(scenario.row.clone())
                .or_default()
                .push(scenario.id.clone());
        }
        Self {
            rows: map,
            reserved: rows.reserved().map(str::to_owned).collect(),
        }
    }

    /// Rows cited by at least one scenario.
    pub fn covered(&self) -> impl Iterator<Item = &str> {
        self.rows
            .iter()
            .filter(|(_, by)| !by.is_empty())
            .map(|(row, _)| row.as_str())
    }

    /// Citable rows no scenario cites.
    pub fn uncovered(&self) -> impl Iterator<Item = &str> {
        self.rows
            .iter()
            .filter(|(_, by)| by.is_empty())
            .map(|(row, _)| row.as_str())
    }

    /// A human-readable report: one line per row, then a summary.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (row, by) in &self.rows {
            if by.is_empty() {
                let _ = writeln!(out, "UNCOVERED {row}");
            } else {
                let _ = writeln!(out, "covered   {row}: {}", by.join(", "));
            }
        }
        for row in &self.reserved {
            let _ = writeln!(out, "reserved  {row}: not to be encoded yet");
        }
        let covered = self.covered().count();
        let _ = writeln!(
            out,
            "{covered} of {} citable rows covered, {} uncovered, {} reserved",
            self.rows.len(),
            self.rows.len() - covered,
            self.reserved.len()
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn scenario(id: &str, row: &str) -> Scenario {
        Scenario {
            id: id.to_owned(),
            row: row.to_owned(),
            title: "t".to_owned(),
            steps: Vec::new(),
            path: Path::new("x.toml").to_path_buf(),
        }
    }

    #[test]
    fn counts_citations_and_lists_reserved_rows_apart() {
        let rows = RowIds::parse(Path::new("rows.txt"), "1\n2\n3\nS10 reserved\n").unwrap();
        let coverage = Coverage::of(
            &[scenario("a", "1"), scenario("b", "1"), scenario("c", "3")],
            &rows,
        );
        assert_eq!(coverage.covered().collect::<Vec<_>>(), ["1", "3"]);
        assert_eq!(coverage.uncovered().collect::<Vec<_>>(), ["2"]);
        assert_eq!(coverage.reserved, ["S10"]);
        let report = coverage.render();
        assert!(report.contains("covered   1: a, b"), "{report}");
        assert!(report.contains("UNCOVERED 2"), "{report}");
        assert!(report.contains("reserved  S10"), "{report}");
        assert!(
            report.contains("2 of 3 citable rows covered, 1 uncovered, 1 reserved"),
            "{report}"
        );
    }
}
