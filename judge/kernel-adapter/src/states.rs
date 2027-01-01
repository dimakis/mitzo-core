//! What is known of the scenarios the kernel does not pass: `states.toml`.
//!
//! The list exists so that a scenario for something not built yet does not
//! hide a real failure. It works the other way round from a list of what
//! passes: a scenario that is not listed must pass, and one that is listed
//! must still get exactly as far as the list says and stop there with the
//! answer the list gives.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

use mitzo_judge_runner::{Outcome, Scenario, SuiteReport};
use serde::Deserialize;

/// Why a scenario does not pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The kernel does not have it yet.
    NotBuilt,
    /// The kernel and the scenario say different things, and `section` is
    /// where the contract decides which is right.
    Disagrees,
    /// The adapter cannot take the step yet. It says nothing of the kernel.
    NotDriven,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotBuilt => "not built yet",
            Self::Disagrees => "disagrees",
            Self::NotDriven => "not driven yet",
        })
    }
}

/// A group of scenarios, by the first word of their IDs.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Family {
    /// The first words, up to the first `-`.
    pub prefixes: Vec<String>,
    /// What the family is about.
    pub title: String,
    /// Absent for a family that runs; otherwise why none of it does.
    pub not_run: Option<NotRun>,
}

/// Why a whole family does not run.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotRun {
    /// Not built, or not driven.
    pub state: State,
    /// Why.
    pub why: String,
}

/// A scenario of a family that runs, which does not pass.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    /// The scenario.
    pub id: String,
    /// Why it does not pass.
    pub state: State,
    /// The step it stops at, counted from 1.
    pub step: usize,
    /// What the kernel does there, as the report writes it. Absent if the
    /// adapter cannot take the step.
    pub observed: Option<String>,
    /// For a disagreement: where the contract decides it.
    pub section: Option<String>,
    /// Why.
    pub why: String,
}

/// The whole list.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct States {
    #[serde(rename = "family")]
    families: Vec<Family>,
    #[serde(rename = "scenario", default)]
    listed: Vec<Listed>,
}

/// What a scenario's result means, given the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// It passes, and the list does not name it.
    Passes,
    /// It stops where and how the list says.
    AsListed(State),
    /// It passes, and the list still names it: its entry is to be removed. That
    /// is no failure, because the pull request that builds a part of the kernel
    /// cannot also change the judge.
    PassesNow,
    /// It gets further than the list says and still does not pass: its entry is
    /// to be moved on. No failure either, for the same reason, and no pass.
    Further(String),
    /// A real failure.
    Fails(String),
}

impl States {
    /// Read and check the list against the scenarios it is about.
    pub fn parse(text: &str, scenarios: &[Scenario]) -> Result<Self, String> {
        let states: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut wrong = Vec::new();
        let mut known = BTreeSet::new();
        for prefix in states.families.iter().flat_map(|f| &f.prefixes) {
            if !known.insert(prefix.as_str()) {
                wrong.push(format!("'{prefix}' is in two families"));
            }
            if !scenarios.iter().any(|s| prefix_of(&s.id) == prefix) {
                wrong.push(format!("no scenario begins with '{prefix}'"));
            }
        }
        for family in &states.families {
            if family
                .not_run
                .as_ref()
                .is_some_and(|n| n.state == State::Disagrees)
            {
                wrong.push(format!(
                    "'{}' cannot disagree without having run",
                    family.title
                ));
            }
        }
        for scenario in scenarios {
            if !known.contains(prefix_of(&scenario.id)) {
                wrong.push(format!("'{}' is in no family", scenario.id));
            }
        }
        let mut ids = BTreeSet::new();
        for entry in &states.listed {
            let id = entry.id.as_str();
            if !ids.insert(id) {
                wrong.push(format!("'{id}' is listed twice"));
            }
            match scenarios.iter().find(|s| s.id == id) {
                None => wrong.push(format!("there is no scenario '{id}'")),
                Some(s) if !(1..=s.steps.len()).contains(&entry.step) => {
                    wrong.push(format!("'{id}' has no step {}", entry.step));
                }
                Some(_) => {}
            }
            if !states.runs(id) {
                wrong.push(format!("'{id}' is listed, and its family does not run"));
            }
            if entry.why.trim().is_empty() {
                wrong.push(format!("'{id}' does not say why"));
            }
            if (entry.state == State::Disagrees) != entry.section.is_some() {
                wrong.push(format!(
                    "'{id}': a disagreement, and only that, names its section"
                ));
            }
            if entry.state == State::Disagrees && entry.observed.is_none() {
                wrong.push(format!("'{id}' does not say what the kernel does"));
            }
        }
        if wrong.is_empty() {
            Ok(states)
        } else {
            Err(wrong.join("\n"))
        }
    }

    /// Whether the scenario's family runs.
    pub fn runs(&self, id: &str) -> bool {
        self.family(id).is_some_and(|f| f.not_run.is_none())
    }

    fn family(&self, id: &str) -> Option<&Family> {
        let prefix = prefix_of(id);
        self.families
            .iter()
            .find(|f| f.prefixes.iter().any(|p| p == prefix))
    }

    /// Whether the list names the scenario.
    pub fn lists(&self, id: &str) -> bool {
        self.listed.iter().any(|entry| entry.id == id)
    }

    /// What one outcome means.
    pub fn judge(&self, id: &str, outcome: &Outcome, cleanup_error: Option<&str>) -> Finding {
        if let Some(why) = cleanup_error {
            return Finding::Fails(format!("its clean-up failed: {why}"));
        }
        let entry = self.listed.iter().find(|entry| entry.id == id);
        let (step, stopped, observed) = match outcome {
            Outcome::Pass => {
                return match entry {
                    None => Finding::Passes,
                    Some(_) => Finding::PassesNow,
                };
            }
            Outcome::Fail {
                step,
                action,
                expected,
                observed,
            } => {
                let text =
                    format!("step {step} '{action}': expected {expected}, observed {observed}");
                (*step, text, Some(observed.to_string()))
            }
            Outcome::Skip {
                step: Some(step),
                reason,
            } => (*step, format!("step {step}: {reason}"), None),
            Outcome::Skip { step: None, reason } => return Finding::Fails(reason.clone()),
            Outcome::Error { step, message, .. } => {
                let at = step.map_or_else(String::new, |step| format!("step {step}: "));
                return Finding::Fails(format!("{at}{message}"));
            }
        };
        match entry {
            None => Finding::Fails(stopped),
            Some(entry) if step > entry.step => Finding::Further(format!("it stops at {stopped}")),
            Some(entry) if step < entry.step => Finding::Fails(stopped),
            Some(entry) if entry.observed == observed => Finding::AsListed(entry.state),
            Some(_) => Finding::Fails(format!("not as listed: {stopped}")),
        }
    }

    /// Every finding of a run, by scenario.
    pub fn judge_all(&self, report: &SuiteReport) -> BTreeMap<String, Finding> {
        report
            .results
            .iter()
            .map(|r| {
                let finding = self.judge(&r.id, &r.outcome, r.cleanup_error.as_deref());
                (r.id.clone(), finding)
            })
            .collect()
    }

    /// The list of families and their state, for a reader.
    pub fn render(&self, scenarios: &[Scenario], found: &BTreeMap<String, Finding>) -> String {
        let mut out = String::new();
        for family in &self.families {
            let of_family = |id: &str| family.prefixes.iter().any(|p| p == prefix_of(id));
            let total = scenarios.iter().filter(|s| of_family(&s.id)).count();
            if let Some(not_run) = &family.not_run {
                let _ = writeln!(
                    out,
                    "{}: {} ({total} scenarios): {}",
                    family.title, not_run.state, not_run.why
                );
                continue;
            }
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for (_, finding) in found.iter().filter(|(id, _)| of_family(id)) {
                let what = match finding {
                    Finding::Passes | Finding::PassesNow => "pass".to_owned(),
                    Finding::Further(_) => "further than listed, no pass yet".to_owned(),
                    Finding::AsListed(state) => state.to_string(),
                    Finding::Fails(_) => "FAIL".to_owned(),
                };
                *counts.entry(what).or_default() += 1;
            }
            let counts: Vec<String> = counts
                .iter()
                .map(|(what, n)| format!("{n} {what}"))
                .collect();
            let _ = writeln!(out, "{}: {} of {total}", family.title, counts.join(", "));
        }
        for entry in &self.listed {
            let section = entry
                .section
                .as_ref()
                .map_or_else(String::new, |s| format!(" (section {s})"));
            let _ = writeln!(
                out,
                "- {} {}{section}: {}",
                entry.id, entry.state, entry.why
            );
        }
        out
    }
}

/// The first word of a scenario's ID.
fn prefix_of(id: &str) -> &str {
    id.split_once('-').map_or(id, |(prefix, _)| prefix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_judge_runner::run::Stage;
    use mitzo_judge_runner::scenario::Step;

    const LIST: &str = r#"
        [[family]]
        prefixes = ["op"]
        title = "Operations"
        [[family]]
        prefixes = ["turn"]
        title = "Turns"
        not_run = { state = "not_driven", why = "later" }
        [[scenario]]
        id = "op-b"
        state = "disagrees"
        step = 2
        observed = "1"
        section = "3.2"
        why = "because"
    "#;

    fn scenario(id: &str) -> Scenario {
        let step = Step {
            action: "x".to_owned(),
            input: toml::Table::new(),
            expect: None,
        };
        Scenario {
            id: id.to_owned(),
            row: "1".to_owned(),
            title: String::new(),
            steps: vec![step; 3],
            path: Default::default(),
        }
    }

    fn scenarios() -> Vec<Scenario> {
        ["op-a", "op-b", "turn-a"].map(scenario).to_vec()
    }

    fn stops(step: usize, observed: i64) -> Outcome {
        Outcome::Fail {
            step,
            action: "x".to_owned(),
            expected: toml::Value::Integer(0),
            observed: toml::Value::Integer(observed),
        }
    }

    #[test]
    fn a_scenario_that_is_not_listed_must_pass() {
        let states = States::parse(LIST, &scenarios()).unwrap();
        assert_eq!(states.judge("op-a", &Outcome::Pass, None), Finding::Passes);
        let skipped = Outcome::Skip {
            step: Some(1),
            reason: "no".to_owned(),
        };
        for outcome in [stops(1, 1), skipped] {
            let finding = states.judge("op-a", &outcome, None);
            assert!(matches!(finding, Finding::Fails(_)), "{finding:?}");
        }
        let finding = states.judge("op-a", &Outcome::Pass, Some("a send broke a rule"));
        assert!(matches!(finding, Finding::Fails(_)), "{finding:?}");
    }

    #[test]
    fn a_listed_scenario_must_stop_where_and_how_the_list_says() {
        let states = States::parse(LIST, &scenarios()).unwrap();
        let judge = |outcome: Outcome| states.judge("op-b", &outcome, None);
        assert_eq!(judge(stops(2, 1)), Finding::AsListed(State::Disagrees));
        // Another answer at that step, an earlier step or an error fails.
        let error = Outcome::Error {
            stage: Stage::Step,
            step: Some(2),
            message: "gone".to_owned(),
        };
        for outcome in [stops(2, 7), stops(1, 1), error] {
            let finding = judge(outcome);
            assert!(matches!(finding, Finding::Fails(_)), "{finding:?}");
        }
        // Further on, or to the end, is the list's mistake and no failure.
        let finding = judge(stops(3, 1));
        assert!(matches!(finding, Finding::Further(_)), "{finding:?}");
        assert_eq!(judge(Outcome::Pass), Finding::PassesNow);
    }

    #[test]
    fn only_a_pass_is_counted_as_one() {
        let states = States::parse(LIST, &scenarios()).unwrap();
        let line = |finding: Finding| {
            let found = [("op-a", Finding::Passes), ("op-b", finding)];
            let found = found.map(|(id, f)| (id.to_owned(), f)).into();
            let text = states.render(&scenarios(), &found);
            text.lines().next().unwrap().to_owned()
        };
        assert_eq!(line(Finding::PassesNow), "Operations: 2 pass of 2");
        let further = line(Finding::Further("it stops at step 3".to_owned()));
        assert_eq!(
            further,
            "Operations: 1 further than listed, no pass yet, 1 pass of 2"
        );
        let listed = line(Finding::AsListed(State::Disagrees));
        assert_eq!(listed, "Operations: 1 disagrees, 1 pass of 2");
    }

    #[test]
    fn a_list_that_does_not_fit_the_scenarios_is_refused() {
        for (from, to) in [
            ("op-b", "op-c"),
            ("step = 2", "step = 4"),
            ("section = \"3.2\"", ""),
            ("observed = \"1\"", ""),
            ("why = \"because\"", "why = \" \""),
            ("[\"turn\"]", "[\"op\"]"),
            ("[\"turn\"]", "[\"other\"]"),
            ("\"not_driven\"", "\"disagrees\""),
            ("id = \"op-b\"", "id = \"turn-a\""),
        ] {
            let list = LIST.replace(from, to);
            assert!(
                States::parse(&list, &scenarios()).is_err(),
                "{from} -> {to}"
            );
        }
    }
}
