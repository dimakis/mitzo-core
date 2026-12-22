//! The canonical form and digest (docs/flows.md section 5), and the
//! pinned canonical copy of version 1 that the existing application tags
//! its advisory runs with (section 8; section 11, slice 3).

mod common;

use std::path::PathBuf;

use mitzo_flows::{canonical, digest, digest_of, validate};

fn pinned(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn digest_text(text: &str) -> String {
    digest(&validate(text, &common::capabilities()).unwrap_or_else(|r| panic!("refused: {r:#?}")))
}

#[test]
fn version_1_has_its_pinned_canonical_form_and_digest() {
    let v1 = common::valid("version-1.toml");
    let canon = pinned("version-1.canonical.toml");
    assert_eq!(canonical(&v1), canon, "version 1's canonical form changed");
    let pinned_digest = pinned("version-1.digest");
    let pinned_digest = pinned_digest.trim_end();
    assert_eq!(digest(&v1), pinned_digest);
    assert_eq!(digest_of(&canon), pinned_digest);
    assert!(pinned_digest.starts_with("sha256:") && pinned_digest.len() == 71);
}

#[test]
fn the_canonical_form_is_a_valid_definition_and_a_fixed_point() {
    for name in ["version-1.toml", "minimal.toml", "stop-on-exhausted.toml"] {
        let d = common::valid(name);
        let canon = canonical(&d);
        let again = validate(&canon, &common::capabilities())
            .unwrap_or_else(|r| panic!("{name}: canonical form refused: {r:#?}"));
        assert_eq!(again, d, "{name}: the canonical form means something else");
        assert_eq!(canonical(&again), canon, "{name}: not a fixed point");
        assert!(canon.ends_with('\n'));
    }
}

/// The same definition with every table's keys in another order, its
/// sections moved, and its sets in another order.
const REORDERED: &str = r#"
version = 1
scorecard_schema = 1
max_wall_time = "8h"
flow_id = "implement-only"

[[steps]]
role = "implementer"
until = "pull_request_open"
id = "implement"

[[steps]]
gate = ["repository_gate", "ci_green"]
id = "merge_gate"

[[steps]]
hand_off = "lander"
id = "land"

[recipes.implement]
max_bytes = 32000
sources = [{ source = "brief" }, { source = "gate_report", required = false }]

[roles.lander]
filled_by = "seat"
kind = "external"

[roles.implementer]
recipe = "implement"
grant = { tools = ["memory_search", "flow_report"], network = "repository", working_copy = "write" }
budget = { fresh_starts = 0, requests = 200 }
profile = { revision = 1, id = "implementer" }
mode = "auto"
route = { effort = "default", model = "model-text", account = "acct-a", harness = "claude-code" }
images = false
kind = "session"
"#;

const ORDERED: &str = r#"
flow_id = "implement-only"
version = 1
scorecard_schema = 1
max_wall_time = "8h"

[roles.implementer]
kind = "session"
route = { harness = "claude-code", account = "acct-a", model = "model-text", effort = "default" }
mode = "auto"
profile = { id = "implementer", revision = 1 }
budget = { requests = 200 }
grant = { working_copy = "write", network = "repository", tools = ["flow_report", "memory_search"] }
recipe = "implement"

[roles.lander]
kind = "external"
filled_by = "seat"

[recipes.implement]
sources = [{ source = "brief" }, { source = "gate_report" }]
max_bytes = 32000

[[steps]]
id = "implement"
role = "implementer"
until = "pull_request_open"

[[steps]]
id = "merge_gate"
gate = ["ci_green", "repository_gate"]

[[steps]]
id = "land"
hand_off = "lander"
"#;

#[test]
fn key_order_set_order_and_defaults_do_not_change_the_digest() {
    assert_eq!(digest_text(REORDERED), digest_text(ORDERED));
}

#[test]
fn a_profile_revision_changes_the_digest() {
    let v1 = common::version_1_text();
    let bumped = v1.replacen(
        "profile = { id = \"reviewer\", revision = 2 }",
        "profile = { id = \"reviewer\", revision = 3 }",
        1,
    );
    assert_ne!(bumped, v1);
    assert_ne!(digest_text(&bumped), digest_text(&v1));
}

#[test]
fn every_meaningful_change_changes_the_digest() {
    let v1 = common::version_1_text();
    let base = digest_text(&v1);
    let edits = [
        ("max_rounds = 3", "max_rounds = 2"),
        ("model = \"glm-5.3\"", "model = \"claude-opus-5-5\""),
        ("effort = \"default\"", "effort = \"high\""),
        ("max_bytes = 128000", "max_bytes = 120000"),
        ("retire_at_context = 0.6", "retire_at_context = 0.5"),
        (
            "skip_if = { task_class = [\"fix\", \"landing\"] }",
            "skip_if = { task_class = [\"fix\"] }",
        ),
        (
            "on_exhausted = \"continue_to_gate\"",
            "on_exhausted = \"stop\"",
        ),
        // Step order means something.
        (
            "[[steps]]\nid = \"design\"\nrole = \"planner\"\nskip_if = { task_class = [\"fix\", \"landing\"] }\n\n[[steps]]\nid = \"implement\"\nrole = \"implementer\"\nuntil = \"pull_request_open\"",
            "[[steps]]\nid = \"implement\"\nrole = \"implementer\"\nuntil = \"pull_request_open\"\n\n[[steps]]\nid = \"design\"\nrole = \"planner\"\nskip_if = { task_class = [\"fix\", \"landing\"] }",
        ),
    ];
    for (old, new) in edits {
        let edited = v1.replacen(old, new, 1);
        assert_ne!(edited, v1, "edit {old:?} did not apply");
        assert_ne!(digest_text(&edited), base, "edit {old:?} kept the digest");
    }
}

#[test]
fn strings_are_escaped_in_the_canonical_form() {
    let text = ORDERED.replace(
        "sources = [{ source = \"brief\" }, { source = \"gate_report\" }]",
        "sources = [{ source = \"files\", paths = [\"a \\\"b\\\"\\\\c\\td\"] }]",
    );
    let d = validate(&text, &common::capabilities()).unwrap();
    let canon = canonical(&d);
    assert!(canon.contains(r#"paths = ["a \"b\"\\c\td"]"#), "{canon}");
    assert_eq!(validate(&canon, &common::capabilities()).unwrap(), d);
}
