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

#[test]
fn storage_and_content_steps_are_checked() {
    let mut adapter = ModelAdapter::new();
    for (input, why) in [
        ("leave = { widgets = 1 }", "is not records"),
        ("leave = { records = -1 }", "non-negative"),
        ("leave = 3", "must be a table"),
        ("leave = {}\nshort = 1", "more than"),
    ] {
        refused(step(&mut adapter, "storage.fill", input), why);
    }
    step(&mut adapter, "session.open", "").expect("the session opens");
    refused(
        step(&mut adapter, "harness.content", "size = 1"),
        "there is none",
    );
}

/// Labels of an earlier generation: what a scenario may not reuse, and that
/// nothing about a session left behind by a rotation panics.
#[test]
fn a_rotation_leaves_labels_behind() {
    let mut adapter = ModelAdapter::new();
    for (action, input) in [
        ("start", ""),
        (
            "harness.report",
            "call = \"c1\"\ntool = \"mitzo.search\"\nvia = \"inband\"",
        ),
        ("provider.result", "call = \"c1\""),
        ("harness.turn_result", ""),
        ("session.close", ""),
        ("containment.report", "result = \"quiesced\""),
        ("store.rotate", ""),
    ] {
        step(&mut adapter, action, input).expect(action);
    }
    for (action, input, why) in [
        ("start", "turn = \"t2\"", "'s1' is already in use"),
        ("session.open", "", "'s1' is already in use"),
        ("start", "session = \"s2\"", "'t1' is already in use"),
        ("session.close", "", "which this generation does not have"),
        ("observe.session_id", "", "has no session 's1'"),
        ("store.rotate", "caller = \"provider:mitzo\"", "client wire"),
        (
            "relay.ask",
            "old_generation = true",
            "only an owner's command",
        ),
        (
            "turn.submit",
            "caller = \"provider:mitzo\"\nold_generation = true",
            "only an owner's command",
        ),
        (
            "session.restart",
            "start = \"resume\"\nold_generation = true",
            "does not go with 'start'",
        ),
        (
            "harness.report",
            "call = \"c1\"\ntool = \"Read\"",
            "an earlier generation's operation",
        ),
    ] {
        refused(step(&mut adapter, action, input), why);
    }
    for (action, input) in [
        ("harness.exit", ""),
        ("harness.violation", ""),
        ("harness.turn_result", ""),
        ("harness.result", "call = \"c1\""),
        ("harness.withdraw", "call = \"c1\""),
        ("harness.input", "input = \"t1\"\nevent = \"queued\""),
        ("harness.announce", "input = \"t1\""),
        ("harness.reading", ""),
        ("launch.ready", ""),
        ("containment.report", "result = \"quiesced\""),
        ("relay.fail", ""),
        ("relay.ask", ""),
        ("approval.approve", "call = \"c1\""),
        ("op.acknowledge", "call = \"c1\""),
        ("provider.violation", "call = \"c1\""),
        ("provider.connect", ""),
        ("clock.advance", "ms = 1000000"),
        ("observe.turn", "turn = \"t1\""),
        ("observe.op", "call = \"c1\""),
        ("observe.hold", ""),
        ("kernel.restart", ""),
    ] {
        step(&mut adapter, action, input).expect(action);
    }
}

#[test]
fn a_message_says_only_what_its_command_can() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    for (action, input, why) in [
        ("harness.exit", r#"id = "k1""#, "only a command takes 'id'"),
        ("relay.ask", "malformed = true", "only a command takes"),
        (
            "start",
            r#"session = "s2", connection = "a""#,
            "only a command takes",
        ),
        (
            "turn.cancel",
            r#"turn = "t1", stale = true"#,
            "names a revision",
        ),
        ("grant.revoke", "stale = true", "names a revision"),
        (
            "session.mode",
            r#"mode = "auto", stale = true"#,
            "names a revision",
        ),
        (
            "session.restart",
            "instance = 1, stale = true",
            "names a revision",
        ),
        (
            "session.close",
            r#"policy = "current""#,
            "names a policy revision",
        ),
        (
            "turn.submit",
            r#"turn = "t2", policy = "old""#,
            "current or before",
        ),
        ("session.close", r#"for_owner = "me""#, "for_owner"),
        (
            "turn.submit",
            r#"turn = "t2", seed_size = 5"#,
            "goes with a seed",
        ),
        ("turn.submit", r#"turn = "t1", id = "k1""#, "already in use"),
    ] {
        let input = input.replace(", ", "\n");
        refused(step(&mut adapter, action, &input), why);
    }
}

/// An open sent again makes no session, so it cannot have a new label.
#[test]
fn the_same_open_keeps_its_label() {
    let mut adapter = ModelAdapter::new();
    let open = |label: &str| format!("session = \"{label}\"\nid = \"o1\"");
    step(&mut adapter, "session.open", &open("s1")).expect("the open");
    step(&mut adapter, "session.open", &open("s1")).expect("the same open");
    refused(step(&mut adapter, "session.open", &open("s2")), "the label");
}

#[test]
fn a_connection_is_made_before_it_is_used() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    let close = "connection = \"a\"";
    refused(step(&mut adapter, "session.close", close), "no connection");
    refused(
        step(&mut adapter, "client.disconnect", close),
        "no such connection",
    );
    let connect = "connection = \"a\"\ncredential = \"owner\"";
    step(&mut adapter, "client.connect", connect).expect("the first connection");
    refused(
        step(&mut adapter, "client.connect", connect),
        "already in use",
    );
    let both = "connection = \"a\"\ncaller = \"owner\"";
    refused(
        step(&mut adapter, "session.close", both),
        "says who the caller is",
    );
    refused(
        step(&mut adapter, "credential.add", "credential = \"owner\""),
        "already in use",
    );
    refused(
        step(&mut adapter, "credential.remove", "credential = \"other\""),
        "no such credential",
    );
}

/// When a late timer fires is the kernel's affair, so a scenario may not
/// look before the next step makes it fire.
#[test]
fn late_timers_are_not_observed() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    step(&mut adapter, "clock.advance", "ms = 1\ntimers_late = true").expect("the clock moves");
    refused(step(&mut adapter, "observe.log", ""), "timers are late");
    step(&mut adapter, "session.mode", "mode = \"auto\"").expect("the next step");
    step(&mut adapter, "observe.log", "").expect("nothing is late any more");
}
