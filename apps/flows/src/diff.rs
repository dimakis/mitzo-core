//! The change between two versions of a flow (docs/flows.md section 5):
//! every field that differs, with the changes that widen what runs may
//! spend or reach marked and listed first.
//!
//! Fields are named by meaning, not position: steps and loops by their
//! IDs (`steps.review.role`), so inserting a step shows as that step and a
//! change to `steps.order`, not as every later step changing. Set members
//! are fields of their own (`roles.reviewer.grant.tools[flow_report]`,
//! `steps.merge_gate.gate[ci_green]`), so adding or removing one is
//! visible. The version number itself is not compared.

use std::collections::{BTreeMap, BTreeSet};

use crate::canonical::{predicate, sources, string};
use crate::definition::*;

/// Why a change widens what a run may spend or reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Widening {
    /// A new harness, account or model on a role.
    Route,
    /// A higher budget: a role's requests, turns or fresh starts, a loop's
    /// rounds, a gate's returns, the wall time, or a recipe's byte cap.
    Budget,
    /// A role's mode changed, including a consultant given Agent or Auto.
    Mode,
    /// A role reaches more: a session instead of a consultant, a writable
    /// working copy, the repository's network, another tool, or images.
    Reach,
    /// A gate of the flow's own was removed.
    RemovedGate,
}

impl Widening {
    pub fn as_str(self) -> &'static str {
        match self {
            Widening::Route => "route",
            Widening::Budget => "budget",
            Widening::Mode => "mode",
            Widening::Reach => "reach",
            Widening::RemovedGate => "removed_gate",
        }
    }
}

/// One field that differs. `None` means the field is absent on that side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub widening: Option<Widening>,
}

/// Every change from `base` to `new`: widening changes first, then the
/// rest, each group in field order.
pub fn diff(base: &Definition, new: &Definition) -> Vec<Change> {
    let a = flatten(base);
    let b = flatten(new);
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    let mut out: Vec<Change> = keys
        .into_iter()
        .filter_map(|k| {
            let (x, y) = (a.get(k), b.get(k));
            if x == y {
                return None;
            }
            Some(Change {
                field: k.clone(),
                before: x.map(|l| l.text.clone()),
                after: y.map(|l| l.text.clone()),
                widening: widening(k, x, y),
            })
        })
        .collect();
    out.sort_by(|p, q| (p.widening.is_none(), &p.field).cmp(&(q.widening.is_none(), &q.field)));
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Leaf {
    text: String,
    /// For budgets: the number, or None for unbounded.
    number: Option<u64>,
}

fn text(s: impl Into<String>) -> Leaf {
    Leaf {
        text: s.into(),
        number: None,
    }
}

fn number(n: u64) -> Leaf {
    Leaf {
        text: n.to_string(),
        number: Some(n),
    }
}

fn flatten(d: &Definition) -> BTreeMap<String, Leaf> {
    let mut m = BTreeMap::new();
    let mut put = |k: String, l: Leaf| {
        m.insert(k, l);
    };
    put("flow_id".into(), text(string(&d.flow_id)));
    put("scorecard_schema".into(), number(d.scorecard_schema));
    put(
        "max_wall_time".into(),
        Leaf {
            text: string(&d.max_wall_time.to_string()),
            number: Some(d.max_wall_time.minutes()),
        },
    );
    for (name, role) in &d.roles {
        let p = format!("roles.{name}");
        match role {
            Role::External { filled_by } => {
                put(format!("{p}.kind"), text(string("external")));
                put(format!("{p}.filled_by"), text(string(filled_by)));
            }
            Role::Opened(r) => {
                put(format!("{p}.kind"), text(string(r.kind.as_str())));
                put(format!("{p}.route.harness"), text(string(&r.route.harness)));
                put(format!("{p}.route.account"), text(string(&r.route.account)));
                put(format!("{p}.route.model"), text(string(&r.route.model)));
                put(format!("{p}.route.effort"), text(string(&r.route.effort)));
                put(format!("{p}.mode"), text(string(r.mode.as_str())));
                put(format!("{p}.profile.id"), text(string(&r.profile.id)));
                put(format!("{p}.profile.revision"), number(r.profile.revision));
                put(format!("{p}.images"), text(r.images.to_string()));
                put(format!("{p}.budget.requests"), number(r.budget.requests));
                put(
                    format!("{p}.budget.turns"),
                    match r.budget.turns {
                        Some(t) => number(t),
                        None => text("unbounded"),
                    },
                );
                put(
                    format!("{p}.budget.fresh_starts"),
                    number(r.budget.fresh_starts),
                );
                put(
                    format!("{p}.grant.working_copy"),
                    text(string(r.grant.working_copy.as_str())),
                );
                put(
                    format!("{p}.grant.network"),
                    text(string(r.grant.network.as_str())),
                );
                for t in &r.grant.tools {
                    put(format!("{p}.grant.tools[{t}]"), text("granted"));
                }
                put(format!("{p}.recipe"), text(string(&r.recipe)));
                if let Some(x) = r.retire_at_context {
                    put(format!("{p}.retire_at_context"), text(x.to_string()));
                }
            }
        }
    }
    for (name, r) in &d.recipes {
        let p = format!("recipes.{name}");
        put(format!("{p}.sources"), text(sources(r)));
        put(format!("{p}.max_bytes"), number(r.max_bytes));
        put(
            format!("{p}.head_must_match"),
            text(r.head_must_match.to_string()),
        );
        put(format!("{p}.output"), text(string(r.output.as_str())));
    }
    let order: Vec<String> = d.steps.iter().map(|s| string(&s.id)).collect();
    put(
        "steps.order".into(),
        text(format!("[{}]", order.join(", "))),
    );
    for s in &d.steps {
        let p = format!("steps.{}", s.id);
        match &s.kind {
            StepKind::RoleTurn {
                role,
                skip_if,
                until_pull_request_open,
                for_unreviewed_head,
            } => {
                put(format!("{p}.role"), text(string(role)));
                if let Some(q) = skip_if {
                    put(format!("{p}.skip_if"), text(predicate(q)));
                }
                if *until_pull_request_open {
                    put(format!("{p}.until"), text(string("pull_request_open")));
                }
                if *for_unreviewed_head {
                    put(format!("{p}.for_head"), text(string("unreviewed")));
                }
            }
            StepKind::Gate { gates, on_fail } => {
                for g in gates {
                    put(format!("{p}.gate[{g}]"), text("required"));
                }
                if let Some(of) = on_fail {
                    put(
                        format!("{p}.on_fail"),
                        text(format!("{} at {}", of.enter, of.at)),
                    );
                }
                put(
                    format!("{p}.max_returns"),
                    number(on_fail.as_ref().map_or(0, |o| o.max_returns)),
                );
            }
            StepKind::OwnerChoice {
                options_from,
                skip_if,
            } => {
                put(
                    format!("{p}.owner_choice.options_from"),
                    text(string(options_from)),
                );
                if let Some(q) = skip_if {
                    put(format!("{p}.skip_if"), text(predicate(q)));
                }
            }
            StepKind::HandOff { role } => put(format!("{p}.hand_off"), text(string(role))),
        }
    }
    for l in &d.loops {
        let p = format!("loops.{}", l.id);
        let steps: Vec<String> = l.steps.iter().map(|s| string(s)).collect();
        put(
            format!("{p}.steps"),
            text(format!("[{}]", steps.join(", "))),
        );
        put(format!("{p}.max_rounds"), number(l.max_rounds));
        put(
            format!("{p}.exit_when"),
            text(string(&l.exit_when.to_string())),
        );
        put(
            format!("{p}.on_exhausted"),
            text(string(match l.on_exhausted {
                crate::lists::OnExhausted::Stop => "stop",
                crate::lists::OnExhausted::ContinueToGate => "continue_to_gate",
            })),
        );
    }
    m
}

/// The last segment of a field after its owner: `roles.x.budget.turns`
/// gives ("roles", "budget.turns").
fn split(field: &str) -> (&str, &str) {
    let mut parts = field.splitn(3, '.');
    let top = parts.next().unwrap_or("");
    let _owner = parts.next();
    (top, parts.next().unwrap_or(""))
}

fn widening(field: &str, before: Option<&Leaf>, after: Option<&Leaf>) -> Option<Widening> {
    if field == "max_wall_time" {
        return higher(before, after).then_some(Widening::Budget);
    }
    let (top, rest) = split(field);
    let after_text = after.map(|l| l.text.as_str());
    let before_text = before.map(|l| l.text.as_str());
    match (top, rest) {
        ("roles", "route.harness" | "route.account" | "route.model") => {
            after.is_some().then_some(Widening::Route)
        }
        ("roles", "budget.requests" | "budget.turns" | "budget.fresh_starts")
        | ("loops", "max_rounds")
        | ("steps", "max_returns")
        | ("recipes", "max_bytes") => higher(before, after).then_some(Widening::Budget),
        ("roles", "mode") => after.is_some().then_some(Widening::Mode),
        ("roles", "kind") => (after_text == Some("\"session\"")
            || (before.is_none() && after.is_some()))
        .then_some(Widening::Reach),
        ("roles", "grant.working_copy") => {
            (after_text == Some("\"write\"")).then_some(Widening::Reach)
        }
        ("roles", "grant.network") => {
            (after_text == Some("\"repository\"")).then_some(Widening::Reach)
        }
        ("roles", "images") => (after_text == Some("true")).then_some(Widening::Reach),
        ("roles", r) if r.starts_with("grant.tools[") => after.is_some().then_some(Widening::Reach),
        ("steps", r) if r.starts_with("gate[") => {
            (before_text.is_some() && after.is_none()).then_some(Widening::RemovedGate)
        }
        _ => None,
    }
}

/// Whether a budget rose. Absent before counts as nothing; unbounded is
/// above every number; a budget that is removed did not rise.
fn higher(before: Option<&Leaf>, after: Option<&Leaf>) -> bool {
    let Some(after) = after else { return false };
    let Some(before) = before else {
        return after.number != Some(0);
    };
    match (before.number, after.number) {
        (Some(x), Some(y)) => y > x,
        (Some(_), None) => true,
        (None, _) => false,
    }
}
