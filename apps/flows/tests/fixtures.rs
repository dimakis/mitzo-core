//! Every fixture in `schemas/flows/v1/examples` is judged as its manifest
//! says: valid definitions and reports are accepted; each invalid
//! definition is refused by the layer, with the code and at the field,
//! that `definitions.json` gives; each invalid report is refused.

mod common;

use std::collections::BTreeSet;

use mitzo_flows::{RefusalCode, parse, parse_report, validate};
use serde_json::Value;

#[test]
fn every_valid_definition_is_accepted() {
    let m = common::json("examples/definitions.json");
    let valid = m["valid"].as_array().unwrap();
    assert!(valid.len() >= 3);
    for f in valid {
        let f = f.as_str().unwrap();
        let text = common::read(&format!("examples/{f}"));
        if let Err(r) = validate(&text, &common::capabilities()) {
            panic!("{f} refused: {r:#?}");
        }
    }
}

#[test]
fn the_valid_directory_matches_the_manifest() {
    let m = common::json("examples/definitions.json");
    for (dir, key) in [("valid", "valid"), ("invalid", "invalid")] {
        let listed: BTreeSet<String> = m[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                v.as_str()
                    .map_or_else(|| v["file"].as_str().unwrap().to_owned(), str::to_owned)
            })
            .collect();
        let on_disk: BTreeSet<String> =
            std::fs::read_dir(common::schemas().join("examples/definitions").join(dir))
                .unwrap()
                .map(|e| {
                    format!(
                        "definitions/{dir}/{}",
                        e.unwrap().file_name().to_string_lossy()
                    )
                })
                .collect();
        assert_eq!(
            listed, on_disk,
            "definitions/{dir} and definitions.json disagree"
        );
    }
}

#[test]
fn every_invalid_definition_is_refused_with_its_code_and_field() {
    let m = common::json("examples/definitions.json");
    let cases = m["invalid"].as_array().unwrap();
    let mut codes_seen = BTreeSet::new();
    for c in cases {
        let file = c["file"].as_str().unwrap();
        let layer = c["layer"].as_str().unwrap();
        let code = RefusalCode::parse(c["code"].as_str().unwrap())
            .unwrap_or_else(|| panic!("{file}: unknown code {}", c["code"]));
        let field = c["field"].as_str().unwrap();
        let text = common::read(&format!("examples/{file}"));

        // The layer: a schema refusal comes from parse alone; a validator
        // refusal is for a document that fits the schema.
        match layer {
            "schema" => assert!(
                parse(&text).is_err(),
                "{file}: the schema layer accepted it"
            ),
            "validator" => {
                if let Err(r) = parse(&text) {
                    panic!("{file}: should fit the schema, but: {r:#?}");
                }
            }
            other => panic!("{file}: unknown layer {other}"),
        }

        let refusals = match validate(&text, &common::capabilities()) {
            Ok(_) => panic!("{file}: accepted"),
            Err(r) => r,
        };
        assert!(
            refusals.iter().any(|r| r.code == code && r.field == field),
            "{file}: expected {code} at {field}, got {refusals:#?}"
        );
        for r in &refusals {
            assert!(!r.message.is_empty(), "{file}: a refusal without a message");
        }
        codes_seen.insert(code);
    }
    // Every refusal code has a fixture.
    let all: BTreeSet<RefusalCode> = RefusalCode::ALL.iter().copied().collect();
    assert_eq!(codes_seen, all, "a refusal code has no fixture");
}

#[test]
fn a_wall_time_ending_in_any_character_is_refused_not_a_panic() {
    let v1 = common::version_1_text();
    for bad in ["24é", "日", "é", "", "h", "0h", "24", "1234567h", "24 h"] {
        let text = v1.replacen(
            "max_wall_time = \"24h\"",
            &format!("max_wall_time = \"{bad}\""),
            1,
        );
        let r = parse(&text).expect_err(bad);
        assert!(
            r.iter()
                .any(|x| x.code == RefusalCode::DefinitionInvalid && x.field == "max_wall_time"),
            "{bad:?}: {r:#?}"
        );
    }
}

#[test]
fn a_normalized_definition_lists_its_sets_as_the_canonical_form_does() {
    let d = common::valid("version-1.toml");
    let gates: Vec<&str> = d
        .steps
        .iter()
        .flat_map(|s| s.gates().iter().map(|g| g.as_str()))
        .collect();
    assert_eq!(gates, ["centaur_clean", "ci_green", "repository_gate"]);
    match d.steps[0].skip_if() {
        Some(mitzo_flows::Predicate::TaskClass(l)) => {
            let names: Vec<&str> = l.iter().map(|t| t.as_str()).collect();
            assert_eq!(names, ["fix", "landing"]);
        }
        other => panic!("{other:?}"),
    }
    assert!(
        mitzo_flows::canonical(&d)
            .contains("gate = [\"centaur_clean\", \"ci_green\", \"repository_gate\"]")
    );
}

#[test]
fn a_document_that_is_not_toml_is_refused_at_the_document() {
    let r = parse("flow_id = \"x\"\nroute = { harness = \"a\",\n  model = \"b\" }\n").unwrap_err();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].code, RefusalCode::DefinitionInvalid);
    assert_eq!(r[0].field, "");
}

fn fill(v: &Value) -> Value {
    let s = serde_json::to_string(v)
        .unwrap()
        .replace("$HEAD_A", &"a".repeat(40))
        .replace("$HEAD_B", &"b".repeat(64));
    serde_json::from_str(&s).unwrap()
}

#[test]
fn reports_are_judged_as_their_samples_say() {
    let m = common::json("examples/reports.json");
    for v in m["valid"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        if let Err(e) = parse_report(&fill(&v["report"])) {
            panic!("report {name:?} refused: {e:?}");
        }
    }
    for v in m["invalid"].as_array().unwrap() {
        let name = v["name"].as_str().unwrap();
        assert!(
            parse_report(&fill(&v["report"])).is_err(),
            "report {name:?} accepted"
        );
    }
}
