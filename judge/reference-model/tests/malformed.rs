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

fn reply(observation: &Observation) -> &str {
    observation["reply"].as_str().expect("the reply is text")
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

/// The size of a call, and the limits that go with it.
#[test]
fn the_size_of_a_call_is_checked() {
    let mut adapter = ModelAdapter::new();
    for bounds in [
        "buffer_bytes = 200000",
        "delivery_bytes = 200000",
        "page_bytes = 200000",
        "call_limit = 16000000",
    ] {
        refused(
            step(&mut adapter, "config", bounds),
            "must each hold the largest event",
        );
        // A configuration is never half taken over.
        adapter = ModelAdapter::new();
    }
    step(&mut adapter, "start", "").expect("the preamble");
    let call = "call = \"c1\"\ntool = \"Edit\"\n";
    for (action, more, why) in [
        ("harness.report", "size = 255", "at least 256"),
        ("harness.report", "size = -1", "non-negative"),
        ("harness.report", "ends = \"a\"", "goes with a size"),
        ("harness.report", "long_id = 1", "true or false"),
        ("harness.calls_until_denied", "size = 255", "at least 256"),
        ("harness.calls_until_denied", "", "non-negative"),
        (
            "harness.calls_until_denied",
            "size = 512\nargs = {}",
            "no 'args'",
        ),
        // The preamble's records have not been read.
        (
            "harness.calls_until_denied",
            "size = 512",
            "read the log first",
        ),
        ("harness.echo", "", "non-negative"),
    ] {
        refused(step(&mut adapter, action, &format!("{call}{more}")), why);
    }
    refused(
        step(&mut adapter, "kernel.restart", "call_limit = \"large\""),
        "non-negative",
    );
    step(&mut adapter, "harness.turn_result", "").expect("the turn ends");
    refused(
        step(&mut adapter, "harness.echo", "call = \"c1\"\nsize = 512"),
        "there is none",
    );
}

/// Calls that are made until one is denied need labels of their own, and a log
/// that was read. A refusal leaves the log as it was.
#[test]
fn calls_until_denied_start_from_nothing() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the preamble");
    let calls = "call = \"c\"\ntool = \"Edit\"\nsize = 512";
    for _ in 0..2 {
        refused(
            step(&mut adapter, "harness.calls_until_denied", calls),
            "read the log first",
        );
    }
    let third = "call = \"c.3\"\ntool = \"Edit\"";
    step(&mut adapter, "harness.report", third).expect("a call");
    step(&mut adapter, "observe.log", "").expect("the log");
    refused(
        step(&mut adapter, "harness.calls_until_denied", calls),
        "'c.3' is already in use",
    );
}

/// A start that refuses its configuration answers nothing, until one that
/// can carry every call.
#[test]
fn a_refused_configuration_stays_refused() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the preamble");
    for (action, input, answer) in [
        ("kernel.restart", "buffer_bytes = 200000", "config_refused"),
        ("turn.submit", "turn = \"t2\"", "config_refused"),
        ("kernel.restart", "", "config_refused"),
        ("kernel.restart", "buffer_bytes = 8000000", "ok"),
    ] {
        let observation = step(&mut adapter, action, input).expect(action);
        assert_eq!(reply(&observation), answer, "{action} {input}");
    }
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
            "containment.report",
            r#"result = "quiesced", connection = "a""#,
            "only a command takes 'connection'",
        ),
        (
            "clock.advance",
            r#"ms = 1, connection = "a""#,
            "only a command takes 'connection'",
        ),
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
        ("grant.revoke", r#"policy = "current""#, "a policy revision"),
        (
            "turn.submit",
            r#"turn = "t2", policy = "none""#,
            "or none for a policy change",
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

/// A label belongs to the message that made it, not to one that was refused
/// with it.
#[test]
fn a_refused_message_does_not_own_its_label() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    let first = "turn = \"t2\"\nid = \"k1\"";
    let busy = step(&mut adapter, "turn.submit", first).expect("a turn is running");
    assert_eq!(reply(&busy), "busy");
    step(&mut adapter, "harness.turn_result", "").expect("the turn ends");
    step(&mut adapter, "turn.submit", "turn = \"t2\"").expect("another message makes t2");
    refused(step(&mut adapter, "turn.submit", first), "'t2' is already");

    // The message that made a label may be sent again.
    let steer = "turn = \"t2\"\nsteer = \"g1\"\nid = \"k2\"";
    for _ in 0..2 {
        let steered = step(&mut adapter, "turn.steer", steer).expect("the same steer");
        assert_eq!(reply(&steered), "ok");
    }

    // `start` makes labels too, and an open is held to the same rule.
    step(
        &mut adapter,
        "session.open",
        "session = \"s3\"\nid = \"o1\"",
    )
    .expect("an open");
    let open = "session = \"s2\"\nid = \"o1\"\nmode = \"ask\"";
    let mismatch = step(&mut adapter, "session.open", open).expect("the ID with another payload");
    assert_eq!(reply(&mismatch), "mismatch");
    step(&mut adapter, "start", "session = \"s2\"\nturn = \"t3\"").expect("a start");
    refused(step(&mut adapter, "session.open", open), "'s2' is already");
}

/// A kernel that is down has no timers to be late, and no client can tell it
/// anything.
#[test]
fn nothing_happens_to_a_kernel_that_is_down() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    let connect = "connection = \"a\"\ncredential = \"owner\"";
    step(&mut adapter, "client.connect", connect).expect("the client connects");
    step(&mut adapter, "storage.fail_write", "kind = \"absent\"").expect("a fault");
    let failed = step(&mut adapter, "turn.cancel", "turn = \"t1\"").expect("the write fails");
    assert_eq!(reply(&failed), "storage_failed");
    for (action, input) in [
        ("clock.advance", "ms = 1000000\ntimers_late = true"),
        ("client.disconnect", "connection = \"a\""),
        ("turn.cancel", "turn = \"t1\"\nconnection = \"a\""),
    ] {
        let down = step(&mut adapter, action, input).expect(action);
        assert_eq!(reply(&down), "kernel_down", "{action}");
    }
    step(&mut adapter, "observe.turn", "turn = \"t1\"").expect("no timer is late");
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
    refused(
        step(
            &mut adapter,
            "credential.remove",
            "connection = \"a\"\ncredential = \"owner\"",
        ),
        "no connection",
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

#[test]
fn reads_name_what_exists() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    for (input, why) in [
        ("", "after"),
        ("after = \"a\"", "no answer was kept as 'a'"),
        (
            "after = \"start\"\ngroups = [\"steer\"]",
            "there is no group 'steer'",
        ),
        (
            "after = \"start\"\nshow = [\"cursor\"]",
            "an event has no member 'cursor'",
        ),
        (
            "after = \"start\"\nkeep = \"head\"",
            "is a place, not a name",
        ),
        (
            "after = \"start\"\nsession = \"s9\"\nkeep = \"a\"",
            "'unknown_session' carries no cursor",
        ),
        (
            "after = \"start\"\nid = \"m1\"",
            "only a command takes 'id'",
        ),
        ("after = \"start\"\nconnection = \"a\"", "no connection"),
    ] {
        refused(step(&mut adapter, "event.read", input), why);
    }
}

/// A mistake in a read is found where it is made, though the read itself
/// would be refused.
#[test]
fn refused_reads_are_checked_too() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    let connect = "connection = \"x\"\ncredential = \"stolen\"";
    let told = step(&mut adapter, "client.connect", connect).expect("an answer");
    assert_eq!(reply(&told), "unauthenticated");
    let connect = "connection = \"y\"\ncredential = \"owner\"";
    step(&mut adapter, "client.connect", connect).expect("the connection");
    step(&mut adapter, "client.disconnect", "connection = \"y\"").expect("it closes");
    for from in [
        "connection = \"x\"",
        "connection = \"y\"",
        "malformed = true",
    ] {
        for (input, why) in [
            ("after = \"a\"", "no answer was kept as 'a'"),
            ("after = \"head\"\ngroups = [\"steer\"]", "no group"),
            ("after = \"head\"\nshow = [\"cursor\"]", "no member"),
            ("after = \"head\"\nkeep = \"a\"", "no cursor to keep"),
        ] {
            let input = format!("{from}\n{input}");
            refused(step(&mut adapter, "event.read", &input), why);
            let input = format!("{input}\nsubscription = \"s\"");
            refused(step(&mut adapter, "event.subscribe", &input), why);
        }
        let input = format!("{from}\nafter = \"head\"");
        refused(
            step(&mut adapter, "event.subscribe", &input),
            "subscription",
        );
        step(&mut adapter, "event.read", &input).expect("a refusal");
    }
}

#[test]
fn subscriptions_are_the_scenarios_own() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    for action in [
        "observe.delivered",
        "observe.deliveries",
        "observe.subscription",
        "subscriber.reading",
    ] {
        refused(
            step(&mut adapter, action, "subscription = \"a\""),
            "there is no subscription 'a'",
        );
    }
    let subscribe = "subscription = \"a\"\nafter = \"head\"";
    refused(
        step(
            &mut adapter,
            "event.subscribe",
            &format!("{subscribe}\npages = true"),
        ),
        "only a read's answer",
    );
    step(&mut adapter, "event.subscribe", subscribe).expect("the subscription");
    refused(
        step(&mut adapter, "event.subscribe", subscribe),
        "already in use",
    );
    // A client that does not read has not heard how it stands.
    let stops = "subscription = \"a\"\nreading = false";
    step(&mut adapter, "subscriber.reading", stops).expect("the client stops reading");
    refused(
        step(&mut adapter, "observe.subscription", "subscription = \"a\""),
        "not reading",
    );
}

#[test]
fn a_revision_seen_comes_from_a_read() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    let read = "after = \"start\"\nkeep = \"a\"";
    step(&mut adapter, "event.read", read).expect("a read");
    let read = "after = \"head\"\nkeep = \"empty\"";
    step(&mut adapter, "event.read", read).expect("a read with nothing in it");
    step(&mut adapter, "session.mode", "mode = \"auto\"").expect("a policy change");
    let read = "after = \"start\"\nkeep = \"changed\"";
    step(&mut adapter, "event.read", read).expect("a read that tells the policy revision");
    step(&mut adapter, "grant.revoke", "").expect("the revocation");
    let read = "after = \"start\"\nkeep = \"revoked\"";
    step(&mut adapter, "event.read", read).expect("a read that ends with the revocation");
    for (action, input, why) in [
        (
            "session.close",
            "seen = \"b\"",
            "names a read with an event of the session",
        ),
        (
            "session.close",
            "seen = \"empty\"",
            "names a read with an event of the session",
        ),
        (
            "session.close",
            "seen = \"a\"\nstale = true",
            "and says which",
        ),
        (
            "turn.cancel",
            "turn = \"t1\"\nseen = \"a\"",
            "is for a command that names a revision",
        ),
        // Nothing in that read tells the policy revision.
        (
            "session.mode",
            "mode = \"auto\"\nseen = \"a\"",
            "does not tell the session's policy revision",
        ),
        // The revocation moved the policy revision that read had told.
        (
            "session.mode",
            "mode = \"ask\"\nseen = \"revoked\"",
            "does not tell the session's policy revision",
        ),
        (
            "session.overrides",
            "tools = []\nseen = \"revoked\"",
            "does not tell the session's policy revision",
        ),
        // `seen` and `policy` both say which policy revision it names.
        (
            "session.mode",
            "mode = \"ask\"\nseen = \"changed\"\npolicy = \"current\"",
            "and says which",
        ),
        (
            "session.overrides",
            "tools = []\nseen = \"changed\"\npolicy = \"current\"",
            "and says which",
        ),
        (
            "harness.exit",
            "seen = \"a\"",
            "only a command takes 'seen'",
        ),
    ] {
        refused(step(&mut adapter, action, input), why);
    }
    // Without `policy`, the same message is well formed.
    let seen = "mode = \"ask\"\nseen = \"changed\"";
    let answer = step(&mut adapter, "session.mode", seen).expect("a well-formed change");
    assert_eq!(reply(&answer), "stale");
}

#[test]
fn read_rules_name_configured_names() {
    let mut adapter = ModelAdapter::new();
    refused(
        step(&mut adapter, "config", "installation_events = [\"other\"]"),
        "'other' is not one of the providers",
    );
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "start", "").expect("the start");
    refused(
        step(
            &mut adapter,
            "rules.change",
            "installation_events = [\"other\"]",
        ),
        "the rules name a configured name",
    );
    refused(
        step(
            &mut adapter,
            "containment.report",
            "result = \"unavailable\"\nreason = \"relay\"",
        ),
        "not_quiesced or membership_unknown",
    );
}

/// A write says what the relay parsed, and one thing only.
#[test]
fn a_relays_write_is_checked() {
    let mut adapter = ModelAdapter::new();
    for (input, why) in [
        ("grant = \"app\"", "must be a table"),
        ("grant = { app = \"admin\" }", "read or write"),
        ("grant = { \"a b\" = \"read\" }", "not a repository's name"),
    ] {
        refused(step(&mut adapter, "start", input), why);
    }
    step(
        &mut adapter,
        "start",
        "mode = \"auto\"\ngrant = { app = \"write\" }",
    )
    .expect("the session starts");
    let push = "push = [\"create refs/heads/a\"]";
    for (input, why) in [
        (push.to_owned(), "needs input 'call'"),
        ("call = \"w1\"".to_owned(), "at least one ref"),
        (
            "call = \"w1\"\npush = [\"create a\"]".to_owned(),
            "a full ref",
        ),
        (
            "call = \"w1\"\npush = [\"force refs/heads/a\"]".to_owned(),
            "a full ref",
        ),
        (
            "call = \"w1\"\npush = [\"create refs/heads/a\", \"delete refs/heads/a\"]".to_owned(),
            "each once",
        ),
        (
            format!("call = \"w1\"\noperation = \"comment\"\n{push}"),
            "not both",
        ),
        (
            "call = \"w1\"\noperation = \"delete_everything\"".to_owned(),
            "no operation",
        ),
        (
            "call = \"w1\"\noperation = \"open\"\nauthor = \"another\"".to_owned(),
            "'author' goes with",
        ),
        (
            format!("call = \"w1\"\nauthor = \"agent\"\n{push}"),
            "'author' goes with",
        ),
        (
            "call = \"w1\"\noperation = \"comment\"\nauthor = \"nobody\"".to_owned(),
            "agent or another",
        ),
        (
            format!("call = \"w1\"\nrepository = \"\"\n{push}"),
            "not a repository's name",
        ),
        (
            format!("call = \"w1\"\nrepo = \"app\"\n{push}"),
            "no input 'repo'",
        ),
    ] {
        refused(step(&mut adapter, "relay.write", &input), why);
    }
    // Its label is the relay's request ID: used once, and no tool call's.
    let write = format!("call = \"w1\"\n{push}");
    let held = step(&mut adapter, "relay.write", &write).expect("the write is held");
    assert_eq!(reply(&held), "held");
    refused(
        step(&mut adapter, "relay.write", &write),
        "is already in use",
    );
    for (action, input) in [
        ("harness.report", "call = \"w1\"\ntool = \"Read\""),
        ("harness.result", "call = \"w1\""),
        ("harness.withdraw", "call = \"w1\""),
        ("provider.result", "call = \"w1\""),
        ("provider.violation", "call = \"w1\""),
        (
            "provider.query_answer",
            "call = \"w1\"\nanswer = \"not_found\"",
        ),
    ] {
        refused(step(&mut adapter, action, input), "a write of the relay's");
    }
}

/// The relay speaks of the writes it holds, and says that it did not send one
/// only when it was released.
#[test]
fn a_relays_report_is_about_a_write_it_holds() {
    let mut adapter = ModelAdapter::new();
    let start = "mode = \"auto\"\ngrant = { app = \"write\" }";
    step(&mut adapter, "start", start).expect("the session starts");
    step(
        &mut adapter,
        "harness.report",
        "call = \"c1\"\ntool = \"Read\"",
    )
    .expect("a tool call");
    refused(
        step(&mut adapter, "relay.reading", "session = \"s9\""),
        "no session 's9'",
    );
    for call in ["c1", "w9"] {
        let named = format!("call = \"{call}\"");
        refused(
            step(&mut adapter, "relay.client_gone", &named),
            "no write the relay holds",
        );
        let named = format!("{named}\ncause = \"client_gone\"");
        refused(
            step(&mut adapter, "relay.not_sent", &named),
            "no write the relay holds",
        );
    }
    let gone = "call = \"w1\"\ncause = \"client_gone\"";
    let push = "call = \"w1\"\npush = [\"create refs/heads/a\"]";
    step(&mut adapter, "relay.reading", "reading = false").expect("it stops reading");
    step(&mut adapter, "relay.write", push).expect("the write is held");
    // Its release has not left the gate.
    refused(
        step(&mut adapter, "relay.not_sent", gone),
        "not a released write",
    );
    step(&mut adapter, "relay.reading", "reading = true").expect("it reads");
    for (input, why) in [
        ("call = \"w1\"", "needs input 'cause'"),
        ("call = \"w1\"\ncause = \"withdrawn\"", "the cause is"),
        ("call = \"w1\"\ncause = \"gate_closed\"", "is reserved"),
    ] {
        refused(step(&mut adapter, "relay.not_sent", input), why);
    }
    step(&mut adapter, "relay.not_sent", gone).expect("the relay discarded it");
    // It has ended.
    refused(
        step(&mut adapter, "relay.not_sent", gone),
        "not a released write",
    );
}

/// The relay says that it sends a write once, and only then how it ended.
#[test]
fn a_write_is_answered_after_it_is_sent() {
    let mut adapter = ModelAdapter::new();
    let start = "mode = \"auto\"\ngrant = { app = \"write\" }";
    step(&mut adapter, "start", start).expect("the session starts");
    let sent = "call = \"w1\"";
    let updated = "call = \"w1\"\nrefs = { \"refs/heads/a\" = \"ok\" }";
    let reports = [
        ("relay.sent", sent),
        ("relay.answer", updated),
        ("relay.upstream_lost", sent),
    ];
    for (action, input) in reports {
        refused(
            step(&mut adapter, action, input),
            "no write the relay holds",
        );
    }
    step(&mut adapter, "relay.reading", "reading = false").expect("it stops reading");
    let push = "call = \"w1\"\npush = [\"create refs/heads/a\"]";
    step(&mut adapter, "relay.write", push).expect("the write is held");
    // Its release has not left the gate.
    refused(step(&mut adapter, "relay.sent", sent), "still to be sent");
    step(&mut adapter, "relay.reading", "reading = true").expect("it reads");
    refused(
        step(&mut adapter, "relay.answer", updated),
        "has not begun to send it",
    );
    refused(
        step(&mut adapter, "relay.upstream_lost", sent),
        "not a write that is being sent",
    );
    step(&mut adapter, "relay.sent", sent).expect("it begins to send");
    let gone = "call = \"w1\"\ncause = \"client_gone\"";
    for (action, input) in [("relay.sent", sent), ("relay.not_sent", gone)] {
        refused(step(&mut adapter, action, input), "still to be sent");
    }
    step(&mut adapter, "relay.answer", updated).expect("it is answered");
    refused(
        step(&mut adapter, "relay.upstream_lost", sent),
        "not a write that is being sent",
    );
    // Once its launch has ended nothing arrives from that relay.
    step(&mut adapter, "harness.exit", "").expect("the session stops");
    refused(step(&mut adapter, "relay.answer", updated), "runs no more");
}

/// An answer is of a kind that the provider can give to that write.
#[test]
fn an_answer_fits_its_write() {
    let mut adapter = ModelAdapter::new();
    let start = "mode = \"auto\"\ngrant = { app = \"write\" }";
    step(&mut adapter, "start", start).expect("the session starts");
    for (call, what) in [
        (
            "push",
            "push = [\"create refs/heads/a\", \"create refs/heads/b\"]",
        ),
        ("rest", "operation = \"reply\""),
        ("graphql", "operation = \"open\""),
        ("either", "operation = \"comment\""),
    ] {
        let input = format!("call = \"{call}\"\n{what}");
        step(&mut adapter, "relay.write", &input).expect("the write is released");
        let input = format!("call = \"{call}\"");
        step(&mut adapter, "relay.sent", &input).expect("it begins to send");
    }
    let one_of = "one of 'refs', 'data' or 'status'";
    let final_status = "a final HTTP status";
    let each_ref = "git reports on each ref";
    for (call, answer, why) in [
        ("push", "", one_of),
        ("rest", "status = 201\ndata = \"result\"", one_of),
        (
            "rest",
            "status = 201\nerrors = [\"INTERNAL\"]",
            "goes with 'data'",
        ),
        ("rest", "status = 201\nbody = \"x\"", "no input 'body'"),
        ("rest", "status = 100", final_status),
        ("rest", "status = 600", final_status),
        ("rest", "status = 70000", final_status),
        ("rest", "data = \"result\"", "by GraphQL only"),
        (
            "rest",
            "refs = { \"refs/heads/a\" = \"ok\" }",
            "answers a push",
        ),
        ("push", "refs = \"ok\"", "must be a table"),
        ("push", "refs = { \"refs/heads/a\" = \"ok\" }", each_ref),
        (
            "push",
            "refs = { \"refs/heads/a\" = \"ok\", \"refs/heads/c\" = \"ok\" }",
            "'refs/heads/b' needs a result",
        ),
        (
            "push",
            "refs = { \"refs/heads/a\" = \"ok\", \"refs/heads/b\" = \"no\" }",
            "'refs/heads/b' needs a result",
        ),
        ("push", "status = 200", "by REST only"),
        ("push", "data = \"result\"", "by GraphQL only"),
        ("graphql", "status = 200", "by REST only"),
        ("graphql", "data = \"none\"", "'data' is"),
        ("graphql", "data = \"null\"", "has an error"),
        ("graphql", "data = \"absent\"", "has an error"),
        (
            "graphql",
            "data = \"absent\"\nerrors = [\"listed\"]",
            "no error 'listed'",
        ),
        // GitHub has a route of each kind for these.
        ("either", "status = 200", "by REST only"),
        ("either", "data = \"result\"", "by GraphQL only"),
    ] {
        let input = format!("call = \"{call}\"\n{answer}");
        refused(step(&mut adapter, "relay.answer", &input), why);
    }
    let refusal = "call = \"either\"\nstatus = 403";
    step(&mut adapter, "relay.answer", refusal).expect("any API write can be refused");
}

/// The configuration names check records, and a grant is the owner's.
#[test]
fn a_network_grant_is_the_owners() {
    let mut adapter = ModelAdapter::new();
    for (input, why) in [
        ("repositories = [\"app\"]", "needs a table"),
        (
            "repositories = { app = \"ok\" }",
            "the check record of 'app'",
        ),
    ] {
        refused(step(&mut adapter, "config", input), why);
    }
    step(&mut adapter, "start", "mode = \"agent\"").expect("the session starts");
    refused(
        step(
            &mut adapter,
            "session.open",
            "session = \"s2\"\ncaller = \"provider:mitzo\"\nopened_for = \"c1\"\ngrant = { app = \"read\" }",
        ),
        "only the owner's open",
    );
}

/// A step about the accounts says only what it can, names a credential that
/// was made, and gives each one it makes a label of its own.
#[test]
fn account_steps_are_checked() {
    let mut adapter = ModelAdapter::new();
    step(&mut adapter, "account.add_key", "makes = \"k1\"").expect("the key is added");
    for input in [
        "label = \"plan\"\nmakes = \"p1\"\nkind = \"anthropic-oauth\"\nexpires = 60000",
        "label = \"old\"\nmakes = \"o1\"\nwithout_id = true",
    ] {
        step(&mut adapter, "account.enrol", input).expect("the account is added");
    }
    let replace = "credential = \"k1\"\nmakes = \"k2\"";
    for (action, input, why) in [
        ("account.add_key", "", "makes"),
        ("account.add_key", "makes = \"none\"", "without an ID"),
        (
            "account.add_key",
            "label = \"other\"\nmakes = \"k1\"",
            "'k1' is already in use",
        ),
        (
            "account.add_key",
            "makes = \"k9\"\nkind = \"anthropic-oauth\"",
            "is not a kind for",
        ),
        (
            "account.add_key",
            "makes = \"k9\"\ncredential = \"k1\"",
            "no input 'credential'",
        ),
        ("account.add_key", "makes = \"k9\"\nid = \"m1\"", "'id'"),
        (
            "account.enrol",
            "makes = \"k9\"\nkind = \"anthropic-oauth\"",
            "a subscription has an expiry",
        ),
        (
            "account.replace",
            "label = \"plan\"\ncredential = \"p1\"\nmakes = \"k9\"",
            "a subscription has an expiry",
        ),
        (
            "account.replace",
            "credential = \"k1\"\nmakes = \"k9\"\nexpires = 60000",
            "a subscription has an expiry",
        ),
        (
            "account.replace",
            "label = \"old\"\ncredential = \"none\"\nmakes = \"k9\"\nexpires = 60000",
            "a subscription has an expiry",
        ),
        ("account.replace_key", "makes = \"k9\"", "credential"),
        (
            "account.remove_key",
            "credential = \"k7\"",
            "no credential was made as 'k7'",
        ),
        (
            "account.remove",
            "credential = \"k1\"\ncaller = \"service:mitzo\"",
            "no input 'caller'",
        ),
        (
            "account.remove_key",
            "credential = \"k1\"\nat_issue = true\nmalformed = true",
            "no answer to refuse with",
        ),
        ("accounts.list", "label = \"main\"", "no input 'label'"),
        (
            "custodian.fail_write",
            "says = \"maybe\"",
            "failed or nothing",
        ),
        (
            "custodian.fail_write",
            "says = \"failed\"\nwrote = true",
            "only if it wrote nothing",
        ),
        ("observe.relay", "label = \"main\"", "no input 'label'"),
        (
            "session.open",
            "caller = \"provider:mitzo\"\naccount = \"main\"",
            "only the owner's open takes an 'account'",
        ),
        (
            "start",
            "account = \"gone\"",
            "the open was not admitted: account_missing",
        ),
    ] {
        refused(step(&mut adapter, action, input), why);
    }
    step(&mut adapter, "session.open", "account = \"main\"").expect("the session opens");
    refused(
        step(
            &mut adapter,
            "turn.submit",
            "turn = \"t1\"\naccount = \"main\"",
        ),
        "only an open or a restart",
    );
    // None of them changed anything, or took a label.
    let answer = step(&mut adapter, "account.replace_key", replace).expect("it is replaced");
    assert_eq!(reply(&answer), "replaced");
    // The same step sent again is the same message.
    let answer = step(&mut adapter, "account.replace_key", replace).expect("it is a repeat");
    assert_eq!(reply(&answer), "stale");
    // A late replacement is still of the kind it names, whatever is there now.
    let gone = "label = \"plan\"\ncredential = \"p1\"";
    let answer = step(&mut adapter, "account.remove", gone).expect("it is removed");
    assert_eq!(reply(&answer), "removed");
    step(
        &mut adapter,
        "account.add_key",
        "label = \"plan\"\nmakes = \"k3\"",
    )
    .expect("a key is added");
    let late = format!("{gone}\nmakes = \"p2\"");
    refused(
        step(&mut adapter, "account.replace", &late),
        "a subscription has an expiry",
    );
    let late = format!("{late}\nexpires = 60000");
    let answer = step(&mut adapter, "account.replace", &late).expect("it is late");
    assert_eq!(reply(&answer), "stale");
    step(&mut adapter, "clock.advance", "ms = 1\ntimers_late = true").expect("time passes");
    refused(step(&mut adapter, "accounts.list", ""), "timers are late");
}
