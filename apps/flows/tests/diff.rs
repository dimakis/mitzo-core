//! The change between two versions (docs/flows.md section 5): every
//! widening change is marked, and listed before the rest.

mod common;

use mitzo_flows::{Change, Widening, diff, validate};

fn v1_with(edits: &[(&str, &str)]) -> mitzo_flows::Definition {
    let mut text = common::version_1_text();
    for (old, new) in edits {
        let next = text.replacen(old, new, 1);
        assert_ne!(next, text, "edit {old:?} did not apply");
        text = next;
    }
    validate(&text, &common::capabilities()).unwrap_or_else(|r| panic!("refused: {r:#?}"))
}

fn changes(edits: &[(&str, &str)]) -> Vec<Change> {
    diff(&common::valid("version-1.toml"), &v1_with(edits))
}

fn only(edits: &[(&str, &str)], field: &str, widening: Option<Widening>) {
    let c = changes(edits);
    assert_eq!(c.len(), 1, "{edits:?}: {c:#?}");
    assert_eq!(c[0].field, field);
    assert_eq!(c[0].widening, widening, "{field}");
}

const REVIEWER_BUDGET: &str = "budget = { requests = 80, turns = 9, fresh_starts = 9 }";
const IMPL_GRANT: &str =
    "grant = { working_copy = \"write\", network = \"repository\", tools = [\"flow_report\"] }";
const REVIEWER_GRANT_AND_RECIPE: &str = "grant = { working_copy = \"read\", network = \"none\", tools = [\"flow_report\"] }\nrecipe = \"review\"";

#[test]
fn identical_versions_have_no_changes() {
    assert!(changes(&[]).is_empty());
}

#[test]
fn the_version_number_is_not_a_change() {
    assert!(changes(&[("version = 1", "version = 2")]).is_empty());
}

#[test]
fn a_new_account_or_model_widens() {
    only(
        &[("account = \"open-models\"", "account = \"personal-claude\"")],
        "roles.implementer.route.account",
        Some(Widening::Route),
    );
    only(
        &[("model = \"glm-5.3\"", "model = \"claude-opus-5-5\"")],
        "roles.implementer.route.model",
        Some(Widening::Route),
    );
}

#[test]
fn a_higher_budget_widens_and_a_lower_one_does_not() {
    only(
        &[(
            REVIEWER_BUDGET,
            "budget = { requests = 90, turns = 9, fresh_starts = 9 }",
        )],
        "roles.reviewer.budget.requests",
        Some(Widening::Budget),
    );
    only(
        &[(
            REVIEWER_BUDGET,
            "budget = { requests = 70, turns = 9, fresh_starts = 9 }",
        )],
        "roles.reviewer.budget.requests",
        None,
    );
    only(
        &[(
            REVIEWER_BUDGET,
            "budget = { requests = 80, fresh_starts = 9 }",
        )],
        "roles.reviewer.budget.turns",
        Some(Widening::Budget),
    );
    only(
        &[(
            REVIEWER_BUDGET,
            "budget = { requests = 80, turns = 9, fresh_starts = 10 }",
        )],
        "roles.reviewer.budget.fresh_starts",
        Some(Widening::Budget),
    );
    only(
        &[("max_rounds = 3", "max_rounds = 4")],
        "loops.review.max_rounds",
        Some(Widening::Budget),
    );
    only(
        &[("max_returns = 3", "max_returns = 5")],
        "steps.merge_gate.max_returns",
        Some(Widening::Budget),
    );
    only(
        &[("max_returns = 3", "max_returns = 1")],
        "steps.merge_gate.max_returns",
        None,
    );
    only(
        &[("max_wall_time = \"24h\"", "max_wall_time = \"2d\"")],
        "max_wall_time",
        Some(Widening::Budget),
    );
    only(
        &[("max_bytes = 128000", "max_bytes = 200000")],
        "recipes.review.max_bytes",
        Some(Widening::Budget),
    );
}

#[test]
fn the_same_wall_time_in_another_unit_is_a_change_but_not_a_widening() {
    // 24h and 1d are equal: the canonical form keeps the unit, so the field
    // differs, but the budget did not rise.
    let c = changes(&[("max_wall_time = \"24h\"", "max_wall_time = \"1d\"")]);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].widening, None);
}

#[test]
fn a_mode_change_widens() {
    only(
        &[("mode = \"ask\"", "mode = \"auto\"")],
        "roles.planner.mode",
        Some(Widening::Mode),
    );
    only(
        &[("mode = \"auto\"", "mode = \"agent\"")],
        "roles.implementer.mode",
        Some(Widening::Mode),
    );
}

#[test]
fn a_removed_gate_widens() {
    let c = changes(&[(
        "gate = [\"ci_green\", \"centaur_clean\", \"repository_gate\"]",
        "gate = [\"centaur_clean\", \"repository_gate\"]",
    )]);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].field, "steps.merge_gate.gate[ci_green]");
    assert_eq!(c[0].widening, Some(Widening::RemovedGate));

    let added = changes(&[(
        "gate = [\"ci_green\", \"centaur_clean\", \"repository_gate\"]",
        "gate = [\"ci_green\", \"centaur_clean\", \"repository_gate\", \"review_approved\"]",
    )]);
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].widening, None);
}

#[test]
fn more_reach_widens() {
    // A consultant has read access only, so the grant changes are made on
    // the reviewer as a session role.
    const AS_SESSION: (&str, &str) = (
        "kind = \"consultant\"\nroute = { harness = \"claude-code\", account = \"personal-claude\", model = \"claude-opus-5-5\", effort = \"medium\" }\nmode = \"ask\"\nprofile = { id = \"reviewer\"",
        "kind = \"session\"\nroute = { harness = \"claude-code\", account = \"personal-claude\", model = \"claude-opus-5-5\", effort = \"medium\" }\nmode = \"ask\"\nprofile = { id = \"reviewer\"",
    );
    for (new_grant, field) in [
        (
            "grant = { working_copy = \"write\", network = \"none\", tools = [\"flow_report\"] }\nrecipe = \"review\"",
            "roles.reviewer.grant.working_copy",
        ),
        (
            "grant = { working_copy = \"read\", network = \"repository\", tools = [\"flow_report\"] }\nrecipe = \"review\"",
            "roles.reviewer.grant.network",
        ),
    ] {
        let base = v1_with(&[AS_SESSION]);
        let new = v1_with(&[AS_SESSION, (REVIEWER_GRANT_AND_RECIPE, new_grant)]);
        let c = diff(&base, &new);
        assert_eq!(c.len(), 1, "{c:#?}");
        assert_eq!(c[0].field, field);
        assert_eq!(c[0].widening, Some(Widening::Reach));
    }
    only(
        &[(
            IMPL_GRANT,
            "grant = { working_copy = \"write\", network = \"repository\", tools = [\"flow_report\", \"memory_search\"] }",
        )],
        "roles.implementer.grant.tools[memory_search]",
        Some(Widening::Reach),
    );
    only(
        &[(
            "kind = \"consultant\"\nroute = { harness = \"claude-code\", account = \"personal-claude\", model = \"claude-opus-5-5\", effort = \"medium\" }\nmode = \"ask\"\nprofile = { id = \"reviewer\"",
            "kind = \"session\"\nroute = { harness = \"claude-code\", account = \"personal-claude\", model = \"claude-opus-5-5\", effort = \"medium\" }\nmode = \"ask\"\nprofile = { id = \"reviewer\"",
        )],
        "roles.reviewer.kind",
        Some(Widening::Reach),
    );
}

#[test]
fn changes_that_widen_nothing_are_unmarked() {
    only(
        &[("effort = \"default\"", "effort = \"high\"")],
        "roles.implementer.route.effort",
        None,
    );
    only(
        &[("max_bytes = 128000", "max_bytes = 100000")],
        "recipes.review.max_bytes",
        None,
    );
    only(
        &[(
            "profile = { id = \"reviewer\", revision = 2 }",
            "profile = { id = \"reviewer\", revision = 3 }",
        )],
        "roles.reviewer.profile.revision",
        None,
    );
    only(
        &[(
            "on_exhausted = \"continue_to_gate\"",
            "on_exhausted = \"stop\"",
        )],
        "loops.review.on_exhausted",
        None,
    );
}

#[test]
fn a_new_role_is_marked_and_widening_changes_come_first() {
    // A tester consultant on a new account, given a step after implement.
    let c = changes(&[
        (
            "[roles.lander]",
            "[roles.tester]\nkind = \"consultant\"\nroute = { harness = \"codex\", account = \"acct-b\", model = \"model-text\", effort = \"default\" }\nmode = \"ask\"\nprofile = { id = \"tester\", revision = 1 }\nbudget = { requests = 30 }\ngrant = { working_copy = \"read\", network = \"none\", tools = [\"flow_report\"] }\nrecipe = \"review\"\n\n[roles.lander]",
        ),
        (
            "[[loops]]",
            "[[steps]]\nid = \"test\"\nrole = \"tester\"\n\n[[loops]]",
        ),
    ]);
    let marked: Vec<(&str, Widening)> = c
        .iter()
        .filter_map(|x| x.widening.map(|w| (x.field.as_str(), w)))
        .collect();
    for (field, w) in [
        ("roles.tester.route.account", Widening::Route),
        ("roles.tester.route.model", Widening::Route),
        ("roles.tester.budget.requests", Widening::Budget),
        ("roles.tester.mode", Widening::Mode),
        ("roles.tester.kind", Widening::Reach),
        ("roles.tester.grant.tools[flow_report]", Widening::Reach),
    ] {
        assert!(
            marked.contains(&(field, w)),
            "{field} not marked {w:?}: {c:#?}"
        );
    }
    assert!(
        c.iter()
            .any(|x| x.field == "steps.order" && x.widening.is_none())
    );
    assert!(
        c.iter()
            .any(|x| x.field == "steps.test.role" && x.before.is_none())
    );
    // Widening first.
    let first_unmarked = c.iter().position(|x| x.widening.is_none()).unwrap();
    assert!(c[first_unmarked..].iter().all(|x| x.widening.is_none()));
    assert!(first_unmarked > 0);
}
