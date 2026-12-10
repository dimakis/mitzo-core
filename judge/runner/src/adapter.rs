//! The boundary between the runner and a candidate.
//!
//! An adapter turns scenario steps into actions on one candidate and reports
//! what it observed. The runner owns the verdict: an adapter never decides
//! whether a scenario passed, it only reports observations, refusals and
//! failures.

use std::fmt;

use crate::scenario::{Scenario, Step};

/// What the adapter observed after one step. Compared for exact equality with
/// the step's `expect`, when it has one.
pub type Observation = toml::Value;

/// Why an adapter could not do what was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    /// The adapter cannot run this scenario or action at all, for example an
    /// action it does not implement. The scenario is reported as skipped, and
    /// a skipped scenario is a failed one.
    Unsupported(String),
    /// The adapter or the candidate failed while running it.
    Failed(String),
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(reason) => write!(f, "unsupported: {reason}"),
            Self::Failed(reason) => write!(f, "failed: {reason}"),
        }
    }
}

impl std::error::Error for AdapterError {}

/// Drives one candidate through scenarios, one at a time.
///
/// For each scenario the runner calls [`begin`](Adapter::begin), then
/// [`step`](Adapter::step) for each step in order until one fails or does not
/// match, then always [`end`](Adapter::end). `begin` must give the scenario a
/// fresh candidate state: no scenario may depend on another having run.
pub trait Adapter {
    /// A short name for reports.
    fn name(&self) -> &str;

    /// Prepare a fresh candidate for `scenario`.
    fn begin(&mut self, scenario: &Scenario) -> Result<(), AdapterError>;

    /// Perform one step and report what was observed.
    fn step(&mut self, step: &Step) -> Result<Observation, AdapterError>;

    /// Release the candidate. Called after every `begin`, whatever happened,
    /// including when `begin` itself failed.
    fn end(&mut self) -> Result<(), AdapterError>;
}

/// The adapter for a candidate that nothing can drive yet.
///
/// Until a kernel adapter exists, this is what the judge uses for real
/// candidates. It refuses every scenario, so any defined scenario is reported
/// as skipped, and the suite is refused.
#[derive(Debug, Default)]
pub struct NoCandidateAdapter;

impl Adapter for NoCandidateAdapter {
    fn name(&self) -> &str {
        "none"
    }

    fn begin(&mut self, _scenario: &Scenario) -> Result<(), AdapterError> {
        Err(AdapterError::Unsupported(
            "no adapter can drive this candidate yet".to_owned(),
        ))
    }

    fn step(&mut self, _step: &Step) -> Result<Observation, AdapterError> {
        Err(AdapterError::Unsupported(
            "no adapter can drive this candidate yet".to_owned(),
        ))
    }

    fn end(&mut self) -> Result<(), AdapterError> {
        Ok(())
    }
}
