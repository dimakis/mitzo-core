//! One source of truth: each closed list in `common.schema.json` and the
//! crate's enum for it hold the same members in the same order. No JSON
//! Schema validator is used; the schema is read as JSON.

mod common;

use mitzo_flows::lists::*;

fn schema_list(def: &str) -> Vec<String> {
    let s = common::json("common.schema.json");
    s["$defs"][def]["enum"]
        .as_array()
        .unwrap_or_else(|| panic!("common.schema.json has no enum {def}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

macro_rules! agree {
    ($test:ident, $def:literal, $ty:ty) => {
        #[test]
        fn $test() {
            let ours: Vec<String> = <$ty>::ALL.iter().map(|m| m.as_str().to_owned()).collect();
            assert_eq!(
                ours,
                schema_list($def),
                "{} and common.schema.json disagree",
                $def
            );
            for m in <$ty>::ALL {
                assert_eq!(<$ty>::parse(m.as_str()), Some(*m));
            }
            assert_eq!(<$ty>::parse("no_such_member"), None);
        }
    };
}

agree!(step_kinds, "step_kind", StepKindName);
agree!(role_kinds, "role_kind", RoleKind);
agree!(modes, "mode", Mode);
agree!(events, "event", Event);
agree!(skip_predicates, "skip_predicate", SkipPredicate);
agree!(gates, "gate", Gate);
agree!(stop_rules, "stop_rule", StopRule);
agree!(task_classes, "task_class", TaskClass);
agree!(verdicts, "verdict", Verdict);
agree!(report_schemas, "report_schema", ReportKind);
agree!(source_kinds, "source_kind", SourceKind);
agree!(refusal_codes, "definition_refusal", RefusalCode);

/// Lists the definition schema states inline, not in common.schema.json.
#[test]
fn inline_lists_agree() {
    let d = common::json("definition.schema.json");
    let list = |v: &serde_json::Value| -> Vec<String> {
        v["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_owned())
            .collect()
    };
    let grant = &d["$defs"]["opened_role"]["properties"]["grant"]["properties"];
    let names = |all: &[&str]| all.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        list(&grant["working_copy"]),
        names(
            &WorkingCopy::ALL
                .iter()
                .map(|m| m.as_str())
                .collect::<Vec<_>>()
        )
    );
    assert_eq!(
        list(&grant["network"]),
        names(&Network::ALL.iter().map(|m| m.as_str()).collect::<Vec<_>>())
    );
    assert_eq!(
        list(&d["$defs"]["loop"]["properties"]["on_exhausted"]),
        names(
            &OnExhausted::ALL
                .iter()
                .map(|m| m.as_str())
                .collect::<Vec<_>>()
        )
    );
    // The predicate table's members are the skip predicates.
    let mut members: Vec<String> = d["$defs"]["predicate"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    members.sort();
    let mut ours: Vec<String> = SkipPredicate::ALL
        .iter()
        .map(|m| m.as_str().to_owned())
        .collect();
    ours.sort();
    assert_eq!(members, ours);
}
