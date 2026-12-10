//! Running a suite and deciding the verdict.
//!
//! The verdict fails closed. A suite is conformant only when it defines at
//! least one scenario, every defined scenario produced a result, and every
//! result is a pass. A skipped scenario, an adapter error, a cleanup failure,
//! a panic in the adapter or a scenario that produced no result all refuse
//! the suite.

use std::any::Any;
use std::fmt::{self, Write as _};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::adapter::{Adapter, AdapterError, Observation};
use crate::scenario::Scenario;

/// Which adapter call an error came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// [`Adapter::begin`].
    Begin,
    /// [`Adapter::step`].
    Step,
    /// [`Adapter::end`].
    End,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Begin => "begin",
            Self::Step => "step",
            Self::End => "end",
        })
    }
}

/// What happened to one scenario.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Every step ran and every expectation matched.
    Pass,
    /// A step's observation differed from its expectation.
    Fail {
        /// 1-based step number.
        step: usize,
        /// The step's action.
        action: String,
        /// What the scenario expected.
        expected: Observation,
        /// What the adapter observed.
        observed: Observation,
    },
    /// The adapter failed or panicked.
    Error {
        /// Where it failed.
        stage: Stage,
        /// 1-based step number, for step errors.
        step: Option<usize>,
        /// The adapter's message.
        message: String,
    },
    /// The adapter could not run the scenario. Never a pass.
    Skip {
        /// 1-based step number, when a step was refused.
        step: Option<usize>,
        /// The adapter's reason.
        reason: String,
    },
}

/// The result for one scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioResult {
    /// Scenario ID.
    pub id: String,
    /// The row it cites.
    pub row: String,
    /// What happened.
    pub outcome: Outcome,
    /// [`Adapter::end`] failed after the scenario had already not passed.
    /// Kept beside the first failure rather than replacing it.
    pub cleanup_error: Option<String>,
}

impl ScenarioResult {
    /// Whether this scenario passed.
    pub fn passed(&self) -> bool {
        self.outcome == Outcome::Pass && self.cleanup_error.is_none()
    }
}

/// Counts by outcome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Passed.
    pub passed: usize,
    /// Expectation mismatches.
    pub failed: usize,
    /// Adapter errors.
    pub errors: usize,
    /// Skipped.
    pub skipped: usize,
}

/// The overall verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// At least one scenario, all ran and all passed.
    Conformant,
    /// No scenarios are defined. Nothing about the candidate was checked;
    /// this is not conformance.
    NoScenarios,
    /// Something did not pass, or did not run.
    Refused,
}

/// The result of running a suite against one adapter.
#[derive(Debug, Clone, PartialEq)]
pub struct SuiteReport {
    /// The adapter's name.
    pub adapter: String,
    /// How many scenarios were defined.
    pub defined: usize,
    /// One result per scenario that ran.
    pub results: Vec<ScenarioResult>,
}

impl SuiteReport {
    /// The verdict. A defined scenario without a result refuses the suite.
    pub fn verdict(&self) -> Verdict {
        if self.defined == 0 && self.results.is_empty() {
            Verdict::NoScenarios
        } else if self.results.len() == self.defined && self.results.iter().all(|r| r.passed()) {
            Verdict::Conformant
        } else {
            Verdict::Refused
        }
    }

    /// Counts by outcome. A pass whose cleanup failed counts as an error.
    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for result in &self.results {
            match &result.outcome {
                Outcome::Pass if result.cleanup_error.is_none() => counts.passed += 1,
                Outcome::Pass | Outcome::Error { .. } => counts.errors += 1,
                Outcome::Fail { .. } => counts.failed += 1,
                Outcome::Skip { .. } => counts.skipped += 1,
            }
        }
        counts
    }

    /// IDs of scenarios whose expectations were not met (mismatches only).
    pub fn mismatched(&self) -> impl Iterator<Item = &str> {
        self.results
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::Fail { .. }))
            .map(|r| r.id.as_str())
    }

    /// A human-readable report: one line per scenario and a summary.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for result in &self.results {
            let head = format!("{} (row {})", result.id, result.row);
            let line = match &result.outcome {
                Outcome::Pass => format!("PASS   {head}"),
                Outcome::Fail {
                    step,
                    action,
                    expected,
                    observed,
                } => format!(
                    "FAIL   {head}: step {step} '{action}': expected {}, observed {}",
                    inline(expected),
                    inline(observed)
                ),
                Outcome::Error {
                    stage,
                    step: Some(step),
                    message,
                } => format!("ERROR  {head}: {stage} at step {step}: {message}"),
                Outcome::Error {
                    stage,
                    step: None,
                    message,
                } => format!("ERROR  {head}: {stage}: {message}"),
                Outcome::Skip { step, reason } => {
                    let at = step.map(|s| format!(" at step {s}")).unwrap_or_default();
                    format!("SKIP   {head}{at}: {reason} (a skipped scenario is not a pass)")
                }
            };
            let _ = writeln!(out, "{line}");
            if let Some(cleanup) = &result.cleanup_error {
                let _ = writeln!(out, "       {}: cleanup also failed: {cleanup}", result.id);
            }
        }
        let c = self.counts();
        let unrun = self.defined.saturating_sub(self.results.len());
        let _ = write!(
            out,
            "{} defined, {} passed, {} failed, {} errors, {} skipped",
            self.defined, c.passed, c.failed, c.errors, c.skipped
        );
        if unrun > 0 {
            let _ = write!(out, ", {unrun} without a result");
        }
        let _ = writeln!(out, " (adapter: {})", self.adapter);
        out
    }
}

/// A value on one line, for reports.
fn inline(value: &Observation) -> String {
    value.to_string().replace('\n', " ")
}

/// Run every scenario against `adapter`, in order.
pub fn run_suite(scenarios: &[Scenario], adapter: &mut dyn Adapter) -> SuiteReport {
    let results = scenarios
        .iter()
        .map(|scenario| run_scenario(scenario, adapter))
        .collect();
    SuiteReport {
        adapter: adapter.name().to_owned(),
        defined: scenarios.len(),
        results,
    }
}

/// Call into the adapter, turning a panic into an error.
fn guarded<T>(call: impl FnOnce() -> Result<T, AdapterError>) -> Result<T, AdapterError> {
    catch_unwind(AssertUnwindSafe(call))
        .unwrap_or_else(|payload| Err(AdapterError::Failed(panic_message(&*payload))))
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    let detail = payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string payload".to_owned());
    format!("adapter panicked: {detail}")
}

fn from_error(stage: Stage, step: Option<usize>, error: AdapterError) -> Outcome {
    match error {
        AdapterError::Unsupported(reason) => Outcome::Skip { step, reason },
        AdapterError::Failed(message) => Outcome::Error {
            stage,
            step,
            message,
        },
    }
}

fn run_scenario(scenario: &Scenario, adapter: &mut dyn Adapter) -> ScenarioResult {
    let outcome = match guarded(|| adapter.begin(scenario)) {
        Err(error) => from_error(Stage::Begin, None, error),
        Ok(()) => run_steps(scenario, adapter),
    };
    let (outcome, cleanup_error) = match guarded(|| adapter.end()) {
        Ok(()) => (outcome, None),
        Err(error) if outcome == Outcome::Pass => (
            Outcome::Error {
                stage: Stage::End,
                step: None,
                message: error.to_string(),
            },
            None,
        ),
        Err(error) => (outcome, Some(error.to_string())),
    };
    ScenarioResult {
        id: scenario.id.clone(),
        row: scenario.row.clone(),
        outcome,
        cleanup_error,
    }
}

fn run_steps(scenario: &Scenario, adapter: &mut dyn Adapter) -> Outcome {
    for (index, step) in scenario.steps.iter().enumerate() {
        let number = index + 1;
        let observed = match guarded(|| adapter.step(step)) {
            Ok(observed) => observed,
            Err(error) => return from_error(Stage::Step, Some(number), error),
        };
        if let Some(expected) = &step.expect
            && *expected != observed
        {
            return Outcome::Fail {
                step: number,
                action: step.action.clone(),
                expected: expected.clone(),
                observed,
            };
        }
    }
    Outcome::Pass
}
