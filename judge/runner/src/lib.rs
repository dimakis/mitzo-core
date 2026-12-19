//! The judge's scenario runner.
//!
//! It loads scenario files, each citing one row of the operation transition
//! table, drives a candidate through them with an [`Adapter`], and reports a
//! per-scenario result and a fail-closed [`Verdict`]: a skipped, failed or
//! unrun scenario is never a pass, and an empty suite is reported as
//! [`Verdict::NoScenarios`], never as conformance.
//!
//! The runner knows nothing about the table's contents. Row IDs come from a
//! list file ([`RowIds`]); what an action means is the adapter's business; and
//! a step passes only when its observation equals its expectation. The
//! reference model, the checker and the real scenarios build on this.
//!
//! [`planted`] holds the harness that proves a suite catches deliberately
//! broken candidates, and [`fake`] a toy candidate for testing all of this.

pub mod adapter;
pub mod coverage;
pub mod fake;
pub mod planted;
pub mod rows;
pub mod run;
pub mod scenario;

pub use adapter::{Adapter, AdapterError, NoCandidateAdapter, Observation};
pub use coverage::Coverage;
pub use planted::{PlantedBug, PlantedReport, check_planted};
pub use rows::RowIds;
pub use run::{Outcome, ScenarioResult, SuiteReport, Verdict, run_suite};
pub use scenario::{LoadErrors, Scenario, Step, load_dir};
