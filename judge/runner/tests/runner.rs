//! The runner's own behaviour: loading, fail-closed verdicts and the
//! planted-bug harness, against the toy store in `src/fake.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mitzo_judge_runner::fake::{FakeAdapter, Fault};
use mitzo_judge_runner::run::{Outcome, ScenarioResult, Stage};
use mitzo_judge_runner::scenario::LoadErrorKind;
use mitzo_judge_runner::{
    PlantedBug, RowIds, Scenario, SuiteReport, Verdict, check_planted, load_dir, run_suite,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn rows() -> RowIds {
    RowIds::load(&fixtures().join("rows.txt")).unwrap()
}

fn suite() -> Vec<Scenario> {
    load_dir(&fixtures().join("kv"), &rows()).unwrap()
}

const VALID: &str = r#"format = 1
id = "ID"
row = "K1"
title = "t"
[[step]]
action = "get"
input = { key = "a" }
expect = { found = false }
"#;

fn write_scenario(dir: &Path, id: &str, text: &str) {
    fs::write(dir.join(format!("{id}.toml")), text.replace("ID", id)).unwrap();
}

fn load_errors(dir: &Path) -> Vec<LoadErrorKind> {
    load_dir(dir, &rows())
        .unwrap_err()
        .0
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

// Loading.

#[test]
fn the_fixture_suite_loads_sorted_and_ignores_the_readme() {
    let ids: Vec<String> = suite().into_iter().map(|s| s.id).collect();
    assert_eq!(
        ids,
        ["delete-removes", "missing-key", "overwrite", "put-then-get"]
    );
}

#[test]
fn a_missing_scenario_directory_is_an_error_not_an_empty_suite() {
    let dir = tempfile::tempdir().unwrap();
    let errors = load_errors(&dir.path().join("scenarios"));
    assert!(
        matches!(errors.as_slice(), [LoadErrorKind::Io(_)]),
        "{errors:?}"
    );
}

#[test]
fn an_empty_directory_is_an_empty_suite() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("README.md"), "nothing yet").unwrap();
    assert!(load_dir(dir.path(), &rows()).unwrap().is_empty());
}

#[test]
fn a_scenario_without_a_row_citation_refuses_the_whole_suite() {
    let dir = tempfile::tempdir().unwrap();
    write_scenario(dir.path(), "good", VALID);
    write_scenario(dir.path(), "uncited", &VALID.replace("row = \"K1\"\n", ""));
    let err = load_dir(dir.path(), &rows()).unwrap_err();
    assert_eq!(err.0.len(), 1, "{err}");
    assert!(err.0[0].path.ends_with("uncited.toml"));
    assert_eq!(err.0[0].kind, LoadErrorKind::MissingRow);
    assert!(err.to_string().contains("cites no transition-table row"));
}

#[test]
fn a_citation_of_a_row_not_in_the_list_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write_scenario(dir.path(), "s", &VALID.replace("K1", "K9"));
    assert_eq!(
        load_errors(dir.path()),
        vec![LoadErrorKind::UnknownRow("K9".to_owned())]
    );
}

#[test]
fn with_an_empty_row_list_no_scenario_can_load() {
    let dir = tempfile::tempdir().unwrap();
    write_scenario(dir.path(), "s", VALID);
    let err = load_dir(dir.path(), &RowIds::default()).unwrap_err();
    assert_eq!(err.0[0].kind, LoadErrorKind::UnknownRow("K1".to_owned()));
}

#[test]
fn misplaced_or_misnamed_scenarios_are_errors() {
    let dir = tempfile::tempdir().unwrap();
    write_scenario(dir.path(), "good", VALID);
    fs::write(dir.path().join("typo.tml"), VALID).unwrap();
    fs::create_dir(dir.path().join("nested")).unwrap();
    write_scenario(&dir.path().join("nested"), "hidden", VALID);
    let errors = load_errors(dir.path());
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|e| matches!(e, LoadErrorKind::UnexpectedEntry(_)))
    );
}

#[test]
fn every_broken_file_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    write_scenario(dir.path(), "a", "not = = toml");
    write_scenario(dir.path(), "b", &VALID.replace("id = \"ID\"", "id = \"c\""));
    write_scenario(dir.path(), "d", &VALID.replace("format = 1", "format = 2"));
    let err = load_dir(dir.path(), &rows()).unwrap_err();
    assert_eq!(err.0.len(), 3, "{err}");
    assert!(matches!(err.0[0].kind, LoadErrorKind::Parse(_)));
    assert!(matches!(err.0[1].kind, LoadErrorKind::Id(_)));
    assert_eq!(err.0[2].kind, LoadErrorKind::Format(Some(2)));
}

// Running and the verdict.

#[test]
fn a_correct_fake_is_conformant() {
    let report = run_suite(&suite(), &mut FakeAdapter::new());
    assert_eq!(report.verdict(), Verdict::Conformant, "{}", report.render());
    assert_eq!(report.counts().passed, 4);
}

#[test]
fn an_empty_suite_is_not_conformance() {
    let report = run_suite(&[], &mut FakeAdapter::new());
    assert_eq!(report.verdict(), Verdict::NoScenarios);
}

#[test]
fn a_skipped_scenario_refuses_the_suite() {
    let report = run_suite(&suite(), &mut FakeAdapter::new().unsupported("delete"));
    assert_eq!(report.verdict(), Verdict::Refused);
    let counts = report.counts();
    assert_eq!((counts.passed, counts.skipped), (3, 1));
    let skipped = &report.results[0];
    assert_eq!(skipped.id, "delete-removes");
    assert!(matches!(
        skipped.outcome,
        Outcome::Skip { step: Some(2), .. }
    ));
    assert!(report.render().contains("a skipped scenario is not a pass"));
}

#[test]
fn a_suite_the_adapter_cannot_run_at_all_is_refused_not_empty() {
    let report = run_suite(
        &suite(),
        &mut FakeAdapter::new().refusing_begin("no candidate"),
    );
    assert_eq!(report.verdict(), Verdict::Refused);
    assert_eq!(report.counts().skipped, 4);
    let report = run_suite(&suite(), &mut mitzo_judge_runner::NoCandidateAdapter);
    assert_eq!(report.verdict(), Verdict::Refused);
    assert_eq!(report.counts().skipped, 4);
}

#[test]
fn a_mismatch_is_reported_with_both_values() {
    let report = run_suite(
        &suite(),
        &mut FakeAdapter::with_fault(Fault::PutKeepsFirstValue),
    );
    assert_eq!(report.verdict(), Verdict::Refused);
    let overwrite = report.results.iter().find(|r| r.id == "overwrite").unwrap();
    let Outcome::Fail {
        step,
        action,
        expected,
        observed,
    } = &overwrite.outcome
    else {
        panic!("expected a mismatch: {overwrite:?}");
    };
    assert_eq!((*step, action.as_str()), (3, "get"));
    assert_eq!(expected.get("value").and_then(|v| v.as_str()), Some("2"));
    assert_eq!(observed.get("value").and_then(|v| v.as_str()), Some("1"));
    let rendered = report.render();
    assert!(
        rendered.contains(
            "FAIL   overwrite (row K2): step 3 'get': expected { found = true, value = \"2\" }, \
             observed { found = true, value = \"1\" }"
        ),
        "{rendered}"
    );
}

#[test]
fn adapter_errors_and_panics_refuse_the_suite_and_later_scenarios_still_run() {
    for adapter in [
        FakeAdapter::new().failing("delete"),
        FakeAdapter::new().panicking("delete"),
    ] {
        let mut adapter = adapter;
        let report = run_suite(&suite(), &mut adapter);
        assert_eq!(report.verdict(), Verdict::Refused);
        assert_eq!(report.results.len(), 4);
        assert!(matches!(
            report.results[0].outcome,
            Outcome::Error {
                stage: Stage::Step,
                step: Some(2),
                ..
            }
        ));
        assert_eq!(report.counts().passed, 3);
    }
}

#[test]
fn a_failed_cleanup_refuses_a_pass_and_is_kept_beside_a_failure() {
    let report = run_suite(&suite(), &mut FakeAdapter::new().failing_end("leak"));
    assert_eq!(report.verdict(), Verdict::Refused);
    assert!(report.results.iter().all(|r| matches!(
        r.outcome,
        Outcome::Error {
            stage: Stage::End,
            ..
        }
    )));

    let mut adapter = FakeAdapter::with_fault(Fault::DeleteKeepsKey).failing_end("leak");
    let report = run_suite(&suite(), &mut adapter);
    let first = &report.results[0];
    assert!(matches!(first.outcome, Outcome::Fail { .. }), "{first:?}");
    assert_eq!(first.cleanup_error.as_deref(), Some("failed: leak"));
}

#[test]
fn a_defined_scenario_without_a_result_is_never_a_pass() {
    let pass = ScenarioResult {
        id: "a".to_owned(),
        row: "K1".to_owned(),
        outcome: Outcome::Pass,
        cleanup_error: None,
    };
    let report = SuiteReport {
        adapter: "test".to_owned(),
        defined: 2,
        results: vec![pass.clone()],
    };
    assert_eq!(report.verdict(), Verdict::Refused);
    assert!(report.render().contains("1 without a result"));
    let report = SuiteReport {
        adapter: "test".to_owned(),
        defined: 0,
        results: vec![pass],
    };
    assert_eq!(report.verdict(), Verdict::Refused);
}

// The planted-bug harness.

fn bug(fault: Fault, caught_by: &[&str]) -> PlantedBug<'static> {
    PlantedBug {
        id: format!("{fault:?}"),
        adapter: Box::new(FakeAdapter::with_fault(fault)),
        caught_by: caught_by.iter().map(|s| (*s).to_owned()).collect(),
    }
}

#[test]
fn every_planted_bug_is_caught() {
    let report = check_planted(
        &suite(),
        &mut FakeAdapter::new(),
        vec![
            bug(Fault::DeleteKeepsKey, &["delete-removes"]),
            bug(Fault::PutKeepsFirstValue, &["overwrite"]),
            bug(
                Fault::GetInventsMissingKeys,
                &["missing-key", "delete-removes"],
            ),
        ],
    );
    assert!(report.ok(), "{}", report.render());
    assert_eq!(report.bugs[0].caught_by, ["delete-removes"]);
}

#[test]
fn a_planted_bug_the_suite_misses_fails_the_harness() {
    let report = check_planted(
        &suite(),
        &mut FakeAdapter::new(),
        vec![
            bug(Fault::DeleteKeepsKey, &[]),
            bug(Fault::ClearMiscounts, &[]),
        ],
    );
    assert!(!report.ok());
    assert!(report.bugs[0].caught());
    assert!(!report.bugs[1].caught());
    assert!(report.render().contains("ClearMiscounts: NOT CAUGHT"));
}

#[test]
fn a_required_catcher_that_misses_fails_the_harness() {
    let report = check_planted(
        &suite(),
        &mut FakeAdapter::new(),
        vec![bug(Fault::DeleteKeepsKey, &["delete-removes", "overwrite"])],
    );
    assert!(!report.ok());
    assert_eq!(report.bugs[0].missed_by, ["overwrite"]);
}

#[test]
fn a_bug_that_only_skips_or_errors_is_not_caught() {
    let bugs = vec![
        PlantedBug {
            id: "skips".to_owned(),
            adapter: Box::new(FakeAdapter::new().unsupported("get")),
            caught_by: vec![],
        },
        PlantedBug {
            id: "errors".to_owned(),
            adapter: Box::new(FakeAdapter::new().failing("get")),
            caught_by: vec![],
        },
    ];
    let report = check_planted(&suite(), &mut FakeAdapter::new(), bugs);
    assert!(!report.ok());
    for bug in &report.bugs {
        assert_eq!(bug.report.verdict(), Verdict::Refused);
        assert!(!bug.caught(), "{}", bug.id);
    }
}

#[test]
fn the_harness_needs_a_conformant_baseline_and_at_least_one_bug() {
    let broken_baseline = check_planted(
        &suite(),
        &mut FakeAdapter::with_fault(Fault::DeleteKeepsKey),
        vec![bug(Fault::PutKeepsFirstValue, &[])],
    );
    assert!(!broken_baseline.ok());
    let no_bugs = check_planted(&suite(), &mut FakeAdapter::new(), vec![]);
    assert!(!no_bugs.ok());
    assert!(no_bugs.render().contains("sensitivity is unproven"));
    let empty_suite = check_planted(
        &[],
        &mut FakeAdapter::new(),
        vec![bug(Fault::DeleteKeepsKey, &[])],
    );
    assert!(!empty_suite.ok());
}

// The binary.

fn judge(scenarios: &Path, extra: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_mitzo-judge"))
        .arg("run")
        .arg("--candidate")
        .arg(env!("CARGO_MANIFEST_DIR"))
        .arg("--scenarios")
        .arg(scenarios)
        .arg("--rows")
        .arg(fixtures().join("rows.txt"))
        .args(extra)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.code().unwrap_or(-1), text)
}

#[test]
fn the_binary_says_an_empty_suite_is_not_conformance() {
    let dir = tempfile::tempdir().unwrap();
    let (code, text) = judge(dir.path(), &["--allow-empty"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("NOT CONFORMANCE"), "{text}");
    let (code, text) = judge(dir.path(), &[]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("NOT CONFORMANCE"), "{text}");
}

#[test]
fn the_binary_refuses_defined_scenarios_it_cannot_drive() {
    let (code, text) = judge(&fixtures().join("kv"), &["--allow-empty"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("4 skipped"), "{text}");
    assert!(text.contains("verdict: REFUSED"), "{text}");
}

#[test]
fn the_binary_refuses_to_run_a_broken_suite() {
    let dir = tempfile::tempdir().unwrap();
    write_scenario(dir.path(), "s", &VALID.replace("row = \"K1\"\n", ""));
    let (code, text) = judge(dir.path(), &["--allow-empty"]);
    assert_eq!(code, 2, "{text}");
    assert!(text.contains("refusing to run"), "{text}");
    let (code, text) = judge(&dir.path().join("missing"), &["--allow-empty"]);
    assert_eq!(code, 2, "{text}");
}
