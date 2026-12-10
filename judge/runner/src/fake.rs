//! A fake candidate for testing the runner and the planted-bug harness.
//!
//! It is a toy key-value store, not the kernel, and its actions mean nothing
//! to the transition table. It exists so the runner's own behaviour (loading,
//! matching, skips, errors, panics and planted bugs) can be tested without a
//! kernel. Faults make it deliberately wrong in one specific way each.
//!
//! Actions:
//!
//! | Action | Input | Observation |
//! |---|---|---|
//! | `put` | `key`, `value` (strings) | `{ ok = true }` |
//! | `get` | `key` | `{ found = true, value = "…" }` or `{ found = false }` |
//! | `delete` | `key` | `{ existed = true }` or `{ existed = false }` |
//! | `clear` | none | `{ removed = <count> }` |

use std::collections::{BTreeMap, BTreeSet};

use toml::{Table, Value};

use crate::adapter::{Adapter, AdapterError, Observation};
use crate::scenario::{Scenario, Step};

/// One deliberate defect in the fake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fault {
    /// `delete` reports success but removes nothing.
    DeleteKeepsKey,
    /// `put` on an existing key keeps the old value.
    PutKeepsFirstValue,
    /// `get` of a missing key reports it found with an empty value.
    GetInventsMissingKeys,
    /// `clear` reports the wrong count. Only a suite that uses `clear` sees it.
    ClearMiscounts,
}

/// The fake store, with optional faults and test switches.
#[derive(Debug, Default)]
pub struct FakeAdapter {
    name: String,
    faults: BTreeSet<Fault>,
    unsupported: BTreeSet<String>,
    failing: BTreeSet<String>,
    panicking: BTreeSet<String>,
    refuse_begin: Option<String>,
    fail_end: Option<String>,
    store: BTreeMap<String, String>,
    in_scenario: bool,
}

impl FakeAdapter {
    /// A correct fake.
    pub fn new() -> Self {
        Self {
            name: "fake".to_owned(),
            ..Self::default()
        }
    }

    /// A fake with one planted fault.
    pub fn with_fault(fault: Fault) -> Self {
        let mut fake = Self::new();
        fake.name = format!("fake with {fault:?}");
        fake.faults.insert(fault);
        fake
    }

    /// Refuse `action` as unsupported (the scenario is skipped).
    pub fn unsupported(mut self, action: &str) -> Self {
        self.unsupported.insert(action.to_owned());
        self
    }

    /// Fail on `action` with an adapter error.
    pub fn failing(mut self, action: &str) -> Self {
        self.failing.insert(action.to_owned());
        self
    }

    /// Panic on `action`.
    pub fn panicking(mut self, action: &str) -> Self {
        self.panicking.insert(action.to_owned());
        self
    }

    /// Refuse every scenario at `begin` as unsupported.
    pub fn refusing_begin(mut self, reason: &str) -> Self {
        self.refuse_begin = Some(reason.to_owned());
        self
    }

    /// Fail every `end`.
    pub fn failing_end(mut self, reason: &str) -> Self {
        self.fail_end = Some(reason.to_owned());
        self
    }

    fn has(&self, fault: Fault) -> bool {
        self.faults.contains(&fault)
    }
}

fn string_input(step: &Step, field: &str) -> Result<String, AdapterError> {
    step.input
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            AdapterError::Failed(format!(
                "action '{}' needs a string input '{field}'",
                step.action
            ))
        })
}

fn observation(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Observation {
    Value::Table(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect::<Table>(),
    )
}

impl Adapter for FakeAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn begin(&mut self, _scenario: &Scenario) -> Result<(), AdapterError> {
        if self.in_scenario {
            return Err(AdapterError::Failed(
                "begin called twice without end".to_owned(),
            ));
        }
        self.in_scenario = true;
        self.store.clear();
        match &self.refuse_begin {
            Some(reason) => Err(AdapterError::Unsupported(reason.clone())),
            None => Ok(()),
        }
    }

    fn step(&mut self, step: &Step) -> Result<Observation, AdapterError> {
        if !self.in_scenario {
            return Err(AdapterError::Failed(
                "step called outside a scenario".to_owned(),
            ));
        }
        let action = step.action.as_str();
        if self.unsupported.contains(action) {
            return Err(AdapterError::Unsupported(format!(
                "action '{action}' is switched off"
            )));
        }
        if self.failing.contains(action) {
            return Err(AdapterError::Failed(format!("action '{action}' failed")));
        }
        if self.panicking.contains(action) {
            panic!("action '{action}' panicked");
        }
        match action {
            "put" => {
                let key = string_input(step, "key")?;
                let value = string_input(step, "value")?;
                if !(self.has(Fault::PutKeepsFirstValue) && self.store.contains_key(&key)) {
                    self.store.insert(key, value);
                }
                Ok(observation([("ok", Value::Boolean(true))]))
            }
            "get" => {
                let key = string_input(step, "key")?;
                Ok(match self.store.get(&key) {
                    Some(value) => observation([
                        ("found", Value::Boolean(true)),
                        ("value", Value::String(value.clone())),
                    ]),
                    None if self.has(Fault::GetInventsMissingKeys) => observation([
                        ("found", Value::Boolean(true)),
                        ("value", Value::String(String::new())),
                    ]),
                    None => observation([("found", Value::Boolean(false))]),
                })
            }
            "delete" => {
                let key = string_input(step, "key")?;
                let existed = if self.has(Fault::DeleteKeepsKey) {
                    self.store.contains_key(&key)
                } else {
                    self.store.remove(&key).is_some()
                };
                Ok(observation([("existed", Value::Boolean(existed))]))
            }
            "clear" => {
                let mut removed = i64::try_from(self.store.len())
                    .map_err(|_| AdapterError::Failed("store too large".to_owned()))?;
                self.store.clear();
                if self.has(Fault::ClearMiscounts) {
                    removed += 1;
                }
                Ok(observation([("removed", Value::Integer(removed))]))
            }
            other => Err(AdapterError::Unsupported(format!(
                "the fake has no action '{other}'"
            ))),
        }
    }

    fn end(&mut self) -> Result<(), AdapterError> {
        self.in_scenario = false;
        self.store.clear();
        match &self.fail_end {
            Some(reason) => Err(AdapterError::Failed(reason.clone())),
            None => Ok(()),
        }
    }
}
