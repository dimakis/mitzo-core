//! The validator's rules: what a definition that fits the schema may still
//! not do (the schemas' README, "The validator's rules"). Every refusal is
//! reported, each with its field.

use std::collections::BTreeMap;

use crate::definition::*;
use crate::lists::{Gate, OnExhausted, RefusalCode, ReportKind};
use crate::{Capabilities, Refusal, field_index, field_key};

/// The fields of each report schema `exit_when` may compare, and the values
/// each can take (`None`: any value).
fn report_field(kind: ReportKind, field: &str) -> Option<Option<&'static [&'static str]>> {
    match (kind, field) {
        (ReportKind::Plan, "base" | "plan") => Some(None),
        (ReportKind::ReviewVerdict, "verdict") => Some(Some(&["approve", "changes"])),
        (ReportKind::ReviewVerdict, "head") => Some(None),
        (ReportKind::Done, "head") => Some(None),
        _ => None,
    }
}

pub(crate) fn check(d: &Definition, caps: &Capabilities) -> Vec<Refusal> {
    let mut out = Vec::new();
    let mut bad = |code: RefusalCode, field: String, message: String| {
        out.push(Refusal {
            code,
            field,
            message,
        })
    };

    // Names.
    let mut step_index: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, s) in d.steps.iter().enumerate() {
        if step_index.contains_key(s.id.as_str()) {
            bad(
                RefusalCode::DuplicateName,
                field_key(&field_index("steps", i), "id"),
                format!("step `{}` is defined twice", s.id),
            );
        } else {
            step_index.insert(&s.id, i);
        }
    }
    let mut loop_index: BTreeMap<&str, usize> = BTreeMap::new();
    for (j, l) in d.loops.iter().enumerate() {
        if loop_index.contains_key(l.id.as_str()) {
            bad(
                RefusalCode::DuplicateName,
                field_key(&field_index("loops", j), "id"),
                format!("loop `{}` is defined twice", l.id),
            );
        } else {
            loop_index.insert(&l.id, j);
        }
    }

    // Roles.
    for (name, role) in &d.roles {
        let Some(r) = role.opened() else { continue };
        let path = field_key("roles", name);
        if !d.recipes.contains_key(&r.recipe) {
            bad(
                RefusalCode::UnknownRecipe,
                field_key(&path, "recipe"),
                format!("no recipe `{}`", r.recipe),
            );
        }
        if r.images && !caps.takes_images(&r.route) {
            bad(
                RefusalCode::ImagesOnTextOnlyRoute,
                field_key(&path, "images"),
                format!(
                    "the admitted manifest does not say model `{}` on account `{}` takes images",
                    r.route.model, r.route.account
                ),
            );
        }
        for (k, tool) in r.grant.tools.iter().enumerate() {
            if caps.opens_session(tool) {
                bad(
                    RefusalCode::GrantNamesOpeningTool,
                    field_index(&field_key(&field_key(&path, "grant"), "tools"), k),
                    format!("`{tool}` opens a session"),
                );
            }
        }
    }

    // Steps.
    let role_kind = |name: &str| d.roles.get(name);
    // The report schema a step's role makes, if it is a role turn of an
    // opened role with a known recipe.
    let output_of = |s: &Step| -> Option<ReportKind> {
        let StepKind::RoleTurn { role, .. } = &s.kind else {
            return None;
        };
        let r = d.roles.get(role)?.opened()?;
        Some(d.recipes.get(&r.recipe)?.output)
    };
    for (i, s) in d.steps.iter().enumerate() {
        let path = field_index("steps", i);
        match &s.kind {
            StepKind::RoleTurn { role, .. } => match role_kind(role) {
                None => bad(
                    RefusalCode::UnknownRole,
                    field_key(&path, "role"),
                    format!("no role `{role}`"),
                ),
                Some(Role::External { .. }) => bad(
                    RefusalCode::RoleTurnExternal,
                    field_key(&path, "role"),
                    format!("`{role}` is external: nothing is delivered to it"),
                ),
                Some(Role::Opened(_)) => {}
            },
            StepKind::HandOff { role } => {
                match role_kind(role) {
                    None => bad(
                        RefusalCode::UnknownRole,
                        field_key(&path, "hand_off"),
                        format!("no role `{role}`"),
                    ),
                    Some(Role::Opened(_)) => bad(
                        RefusalCode::HandOffNotExternal,
                        field_key(&path, "hand_off"),
                        format!("`{role}` is not an external role"),
                    ),
                    Some(Role::External { .. }) => {}
                }
                let gated = i
                    .checked_sub(1)
                    .is_some_and(|p| d.steps[p].gates().contains(&Gate::RepositoryGate));
                if !gated {
                    bad(
                        RefusalCode::LandWithoutRepositoryGate,
                        path.clone(),
                        "a hand-off must come directly after a gate step that includes repository_gate".into(),
                    );
                }
            }
            StepKind::OwnerChoice { options_from, .. } => {
                let field = field_key(&field_key(&path, "owner_choice"), "options_from");
                match step_index.get(options_from.as_str()) {
                    None => bad(
                        RefusalCode::UnknownStep,
                        field,
                        format!("no step `{options_from}`"),
                    ),
                    Some(&j) if output_of(&d.steps[j]) != Some(ReportKind::Plan) => bad(
                        RefusalCode::StepKindMismatch,
                        field,
                        format!("options come from a plan, and `{options_from}` reports none"),
                    ),
                    Some(_) => {}
                }
            }
            StepKind::Gate { .. } => {}
        }
    }

    // Loops.
    let mut loop_of: BTreeMap<&str, usize> = BTreeMap::new();
    let mut loop_span: Vec<Option<(usize, usize)>> = Vec::with_capacity(d.loops.len());
    for (j, l) in d.loops.iter().enumerate() {
        let path = field_index("loops", j);
        let mut idx = Vec::new();
        for (k, sid) in l.steps.iter().enumerate() {
            let sp = field_index(&field_key(&path, "steps"), k);
            let Some(&i) = step_index.get(sid.as_str()) else {
                bad(RefusalCode::UnknownStep, sp, format!("no step `{sid}`"));
                continue;
            };
            if loop_of.contains_key(sid.as_str()) {
                bad(
                    RefusalCode::StepInTwoLoops,
                    sp,
                    format!("step `{sid}` is already in a loop"),
                );
            } else {
                loop_of.insert(sid, j);
            }
            idx.push(i);
        }
        let contiguous = idx.windows(2).all(|w| w[1] == w[0] + 1);
        if !contiguous {
            bad(
                RefusalCode::LoopStepsNotContiguous,
                field_key(&path, "steps"),
                "a loop's steps must be consecutive in the step order, in the loop's order".into(),
            );
        }
        loop_span.push(match (idx.first(), idx.last()) {
            (Some(&a), Some(&b)) if contiguous => Some((a, b)),
            _ => None,
        });

        // exit_when reads a reported field of a step of its own loop.
        let ew = &l.exit_when;
        let ok = l.steps.contains(&ew.step)
            && step_index
                .get(ew.step.as_str())
                .and_then(|&i| match &d.steps[i].kind {
                    StepKind::RoleTurn { role, .. } => d.roles.get(role).and_then(Role::opened),
                    _ => None,
                })
                .and_then(|r| d.recipes.get(&r.recipe))
                .and_then(|rc| report_field(rc.output, &ew.field))
                .is_some_and(|values| values.is_none_or(|vs| vs.contains(&ew.value.as_str())));
        if !ok {
            bad(
                RefusalCode::ExitWhenInvalid,
                field_key(&path, "exit_when"),
                format!(
                    "`{ew}` must compare a field of the report of a role step in this loop with a value that field can take"
                ),
            );
        }
    }

    // continue_to_gate needs Centaur in the gate right after the loop.
    for (j, l) in d.loops.iter().enumerate() {
        if l.on_exhausted != OnExhausted::ContinueToGate {
            continue;
        }
        let Some((_, last)) = loop_span[j] else {
            continue;
        };
        let next = d.steps.get(last + 1);
        if !next.is_some_and(|s| s.gates().contains(&Gate::CentaurClean)) {
            bad(
                RefusalCode::ContinueToGateWithoutCentaur,
                field_key(&field_index("loops", j), "on_exhausted"),
                "continue_to_gate needs centaur_clean in the gate step directly after the loop"
                    .into(),
            );
        }
    }

    // on_fail enters a loop at one of its steps.
    for (i, s) in d.steps.iter().enumerate() {
        let StepKind::Gate {
            on_fail: Some(of), ..
        } = &s.kind
        else {
            continue;
        };
        let path = field_key(&field_index("steps", i), "on_fail");
        match loop_index.get(of.enter.as_str()) {
            None => bad(
                RefusalCode::UnknownLoop,
                field_key(&path, "enter"),
                format!("no loop `{}`", of.enter),
            ),
            Some(&j) if !d.loops[j].steps.contains(&of.at) => bad(
                RefusalCode::OnFailNotInLoop,
                field_key(&path, "at"),
                format!("step `{}` is not in loop `{}`", of.at, of.enter),
            ),
            Some(_) => {}
        }
    }

    // last_verdict needs a review loop.
    let review_loop = |sid: &str| -> bool {
        let Some(&j) = loop_of.get(sid) else {
            return false;
        };
        d.loops[j].steps.iter().any(|x| {
            step_index
                .get(x.as_str())
                .and_then(|&i| match &d.steps[i].kind {
                    StepKind::RoleTurn { role, .. } => d.roles.get(role).and_then(Role::opened),
                    _ => None,
                })
                .and_then(|r| d.recipes.get(&r.recipe))
                .is_some_and(|rc| rc.output == ReportKind::ReviewVerdict)
        })
    };
    for (i, s) in d.steps.iter().enumerate() {
        if let Some(p) = s.skip_if() {
            let in_review_loop = review_loop(&s.id);
            last_verdicts(
                p,
                &field_key(&field_index("steps", i), "skip_if"),
                &mut |field| {
                    if !in_review_loop {
                        bad(
                        RefusalCode::LastVerdictOutsideReviewLoop,
                        field,
                        "last_verdict reads the current loop entry's review verdict: the step must be in a loop with a review step".into(),
                    );
                    }
                },
            );
        }
    }

    // Recipes name steps that exist.
    for (name, rc) in &d.recipes {
        for (k, src) in rc.sources.iter().enumerate() {
            let SourceSpec::Findings { from } = &src.spec else {
                continue;
            };
            let field = field_key(
                &field_index(&field_key(&field_key("recipes", name), "sources"), k),
                "from",
            );
            match step_index.get(from.as_str()) {
                None => bad(RefusalCode::UnknownStep, field, format!("no step `{from}`")),
                Some(&i) if output_of(&d.steps[i]) != Some(ReportKind::ReviewVerdict) => bad(
                    RefusalCode::StepKindMismatch,
                    field,
                    format!("findings come from a review step, and `{from}` reports no verdict"),
                ),
                Some(_) => {}
            }
        }
    }

    out
}

/// Calls `found` with the field of every `last_verdict` in `p`.
fn last_verdicts(p: &Predicate, path: &str, found: &mut impl FnMut(String)) {
    match p {
        Predicate::LastVerdict(_) => found(field_key(path, "last_verdict")),
        Predicate::All(ps) | Predicate::Any(ps) => {
            let c = if matches!(p, Predicate::All(_)) {
                "all"
            } else {
                "any"
            };
            for (k, q) in ps.iter().enumerate() {
                last_verdicts(q, &field_index(&field_key(path, c), k), found);
            }
        }
        _ => {}
    }
}
