//! A malformed scenario is an adapter error, never a panic and never a change
//! to the model's state.

use mitzo_judge_model::ModelAdapter;
use mitzo_judge_runner::{Adapter, AdapterError, Observation, Step};

fn step(
    adapter: &mut ModelAdapter,
    action: &str,
    input: &str,
) -> Result<Observation, AdapterError> {
    adapter.step(&Step {
        action: action.to_owned(),
        input: input.parse().expect("the test's input is TOML"),
        expect: None,
    })
}

/// The step must fail, and say why.
fn refused(result: Result<Observation, AdapterError>, why: &str) {
    match result {
        Err(AdapterError::Failed(message) | AdapterError::Unsupported(message)) => {
            assert!(message.contains(why), "expected '{why}' in: {message}");
        }
        Ok(_) => panic!("a malformed step was accepted; expected an error about '{why}'"),
    }
}

#[test]
fn start_reports_an_open_that_was_not_admitted() {
    for input in [r#"serves = ["nobody"]"#, r#"overrides = ["Bash"]"#] {
        let mut adapter = ModelAdapter::new();
        refused(step(&mut adapter, "start", input), "invalid");
    }
}

#[test]
fn start_does_not_reuse_a_turn_label() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the first start");
    refused(
        step(&mut adapter, "start", r#"session = "s2""#),
        "input label 't1' is already in use",
    );
    // The refused step opened nothing, so its session label is still free.
    step(&mut adapter, "start", "session = \"s2\"\nturn = \"t2\"")
        .expect("a start with new labels");
}
