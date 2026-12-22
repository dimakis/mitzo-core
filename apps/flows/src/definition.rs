//! A flow definition as typed data (docs/flows.md section 4). Values are
//! held as their effective values: a field the document left out has its
//! default here, so two documents that mean the same have equal values.

use std::collections::BTreeMap;

use crate::lists::{Gate, Mode, Network, OnExhausted, ReportKind, TaskClass, Verdict, WorkingCopy};

/// One flow definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub flow_id: String,
    pub version: u64,
    pub scorecard_schema: u64,
    pub max_wall_time: Duration,
    pub roles: BTreeMap<String, Role>,
    pub recipes: BTreeMap<String, Recipe>,
    pub steps: Vec<Step>,
    pub loops: Vec<Loop>,
}

impl Definition {
    /// Puts the lists that are sets in order, and the loops by ID, as the
    /// canonical form writes them, so that two definitions that mean the
    /// same are equal. [`crate::validate`] returns a normalized definition;
    /// refusals name fields in the document's own order, before this.
    pub fn normalize(&mut self) {
        for role in self.roles.values_mut() {
            if let Role::Opened(r) = role {
                r.grant.tools.sort();
            }
        }
        for step in &mut self.steps {
            match &mut step.kind {
                StepKind::Gate { gates, .. } => gates.sort_by_key(|g| g.as_str()),
                StepKind::RoleTurn {
                    skip_if: Some(p), ..
                }
                | StepKind::OwnerChoice {
                    skip_if: Some(p), ..
                } => p.normalize(),
                _ => {}
            }
        }
        self.loops.sort_by(|a, b| a.id.cmp(&b.id));
    }
}

impl Predicate {
    fn normalize(&mut self) {
        match self {
            Predicate::TaskClass(l) => l.sort_by_key(|t| t.as_str()),
            Predicate::PathsOnly(l) => l.sort(),
            Predicate::All(ps) | Predicate::Any(ps) => ps.iter_mut().for_each(Predicate::normalize),
            Predicate::DiffLinesAtMost(_) | Predicate::LastVerdict(_) => {}
        }
    }
}

/// A whole number of minutes, hours or days, kept in the unit it was
/// written in so that the canonical form keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Duration {
    pub amount: u64,
    pub unit: DurationUnit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurationUnit {
    Minutes,
    Hours,
    Days,
}

impl Duration {
    /// The duration in minutes, for comparing two.
    pub fn minutes(self) -> u64 {
        self.amount
            * match self.unit {
                DurationUnit::Minutes => 1,
                DurationUnit::Hours => 60,
                DurationUnit::Days => 24 * 60,
            }
    }
}

impl std::fmt::Display for Duration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let unit = match self.unit {
            DurationUnit::Minutes => "m",
            DurationUnit::Hours => "h",
            DurationUnit::Days => "d",
        };
        write!(f, "{}{unit}", self.amount)
    }
}

/// A role: one the run opens a session for, or an external one.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    External { filled_by: String },
    Opened(Box<OpenedRole>),
}

impl Role {
    pub fn opened(&self) -> Option<&OpenedRole> {
        match self {
            Role::Opened(r) => Some(r.as_ref()),
            Role::External { .. } => None,
        }
    }
}

/// Whether an opened role has a session of its own for the run or is asked
/// as a consultant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenedKind {
    Session,
    Consultant,
}

impl OpenedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OpenedKind::Session => "session",
            OpenedKind::Consultant => "consultant",
        }
    }
}

/// A role the run opens a session for (section 4.1).
#[derive(Clone, Debug, PartialEq)]
pub struct OpenedRole {
    pub kind: OpenedKind,
    pub route: Route,
    pub mode: Mode,
    pub profile: Profile,
    /// Absent in the document means false.
    pub images: bool,
    pub budget: Budget,
    pub grant: Grant,
    pub recipe: String,
    pub retire_at_context: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub harness: String,
    pub account: String,
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget {
    pub requests: u64,
    /// None: no bound but the loops' and gates'.
    pub turns: Option<u64>,
    /// Absent in the document means 0.
    pub fresh_starts: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub working_copy: WorkingCopy,
    pub network: Network,
    /// As written; the canonical form sorts them.
    pub tools: Vec<String>,
}

/// A context recipe (section 4.3).
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub sources: Vec<Source>,
    pub max_bytes: u64,
    /// Absent means false.
    pub head_must_match: bool,
    /// Absent means done.
    pub output: ReportKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub spec: SourceSpec,
    /// Absent means false.
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SourceSpec {
    Brief,
    Plan,
    GateReport,
    Handover,
    /// The diff to the head the step started for.
    Diff,
    Excerpts {
        lines: u64,
    },
    Files(FilePaths),
    /// Findings of the named step's previous rounds.
    Findings {
        from: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum FilePaths {
    FromBrief,
    List(Vec<String>),
}

/// One step (section 4.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub id: String,
    pub kind: StepKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    RoleTurn {
        role: String,
        skip_if: Option<Predicate>,
        until_pull_request_open: bool,
        for_unreviewed_head: bool,
    },
    Gate {
        gates: Vec<Gate>,
        on_fail: Option<OnFail>,
    },
    OwnerChoice {
        options_from: String,
        skip_if: Option<Predicate>,
    },
    HandOff {
        role: String,
    },
}

impl Step {
    pub fn gates(&self) -> &[Gate] {
        match &self.kind {
            StepKind::Gate { gates, .. } => gates,
            _ => &[],
        }
    }

    pub fn skip_if(&self) -> Option<&Predicate> {
        match &self.kind {
            StepKind::RoleTurn { skip_if, .. } | StepKind::OwnerChoice { skip_if, .. } => {
                skip_if.as_ref()
            }
            _ => None,
        }
    }
}

/// Where a failed gate returns to, and how often.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnFail {
    pub enter: String,
    pub at: String,
    pub max_returns: u64,
}

/// A loop over consecutive steps (section 4.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loop {
    pub id: String,
    pub steps: Vec<String>,
    pub max_rounds: u64,
    pub exit_when: ExitWhen,
    pub on_exhausted: OnExhausted,
}

/// `<step>.<field> == '<value>'`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitWhen {
    pub step: String,
    pub field: String,
    pub value: String,
}

impl std::fmt::Display for ExitWhen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{} == '{}'", self.step, self.field, self.value)
    }
}

/// A skip rule (section 4.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Predicate {
    TaskClass(Vec<TaskClass>),
    DiffLinesAtMost(u64),
    PathsOnly(Vec<String>),
    LastVerdict(Verdict),
    All(Vec<Predicate>),
    Any(Vec<Predicate>),
}
