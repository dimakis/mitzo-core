//! One source of truth: the schema files in `schemas/client/v1` and this
//! crate's event types agree on every event type, its group and scope,
//! every data member, every closed list of reasons and every identifier
//! form. A change to either that the other does not follow fails here.
//!
//! No JSON Schema validator is used: the test reads the schema files as
//! JSON and compares what they state with what the crate encodes and
//! refuses.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use mitzo_client_events::event::*;
use mitzo_client_events::{
    ApprovalId, CommandId, CredentialId, CredentialRef, Day, Digest, GitObject, LoggedEvent, Name,
    OperationId, Origin, Position, Principal, ReadRefusal, SessionId, SteerId, TurnId,
};
use serde_json::{Value, json};

fn schema(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/client/v1")
        .join(name);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

fn defs(s: &Value) -> &serde_json::Map<String, Value> {
    s["$defs"].as_object().unwrap()
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

/// Each event type's rule in `event.schema.json`'s `allOf`: the `then`.
fn type_rules(event: &Value) -> BTreeMap<String, Value> {
    event["allOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let t = r["if"]["properties"]["type"]["const"].as_str().unwrap();
            (t.to_owned(), r["then"].clone())
        })
        .collect()
}

// ----- Samples -----

fn digest(b: u8) -> Digest {
    Digest::new(format!("sha256:{}", format!("{b:02x}").repeat(32))).unwrap()
}

fn turn() -> TurnId {
    TurnId::from_bits(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef)
}

fn turn2() -> TurnId {
    TurnId::from_bits(0xfedc_ba98_7654_3210_fedc_ba98_7654_3210)
}

fn steer() -> SteerId {
    SteerId::from_bits(0x0f0f_0f0f_0f0f_0f0f_0f0f_0f0f_0f0f_0f0f)
}

fn op() -> OperationId {
    OperationId::from_parts(1, 42)
}

fn name() -> Name {
    Name::new("pipeline").unwrap()
}

fn result() -> ResultMeta {
    ResultMeta {
        digest: digest(5),
        length: 3,
        truncated: false,
    }
}

fn result_content() -> Option<ResultContent> {
    Some(ResultContent {
        result: json!({"stdout": "ok"}),
    })
}

fn object(c: char) -> GitObject {
    GitObject::new(String::from(c).repeat(40)).unwrap()
}

/// A write held by a session's relay, as the owner reads it.
fn write(class: WriteClass, request: WriteRequest) -> OpProposed {
    OpProposed {
        op: op(),
        turn: Some(turn()),
        instance: 1,
        tool_call_id: None,
        tool: class.as_str().into(),
        kind: OpKind::Relay,
        class: EffectClass::Effectful,
        policy_revision: 2,
        arguments_digest: digest(7),
        binding_digest: Some(digest(9)),
        content: Some(ArgumentsContent {
            arguments: json!({"body": null, "title": null}),
            write: Some(WriteContent {
                repository: WriteRepository {
                    id: 11,
                    owner: "octo".into(),
                    name: "app".into(),
                },
                body_bytes: 512,
                request,
            }),
        }),
    }
}

fn push() -> OpProposed {
    write(
        WriteClass::Push,
        WriteRequest::Push(PushRequest {
            commands: vec![PushCommand {
                name: "refs/heads/topic".into(),
                old: Some(object('1')),
                new: Some(object('2')),
            }],
        }),
    )
}

fn comment() -> OpProposed {
    write(
        WriteClass::PrWrite,
        WriteRequest::Api(ApiRequest {
            operation: "comment".into(),
            targets: vec![WriteTarget {
                kind: "pull_request".into(),
                number: 9,
                author: Some("agent".into()),
            }],
        }),
    )
}

/// Every event type, in the schema's order, with every optional member
/// present, so that together the samples show every member the crate can
/// send. A type whose members depend on one another (`op.proposed`,
/// `op.cancelled`, `op.dispatching`) has one sample per form.
fn samples() -> Vec<Event> {
    let steer_ref = || SteerRef {
        steer: steer(),
        turn: turn(),
    };
    let input = || {
        Some(InputContent {
            prompt: "p".into(),
            seed: Some("s".into()),
        })
    };
    vec![
        Event::SessionOpening(SessionOpening {
            instance: 1,
            backend: "macos-local".into(),
            manifest_digest: digest(1),
            launch_digest: digest(2),
            instructions_digest: Some(digest(3)),
            mode: Mode::Agent,
            overrides: vec!["t".into()],
            opened_by: Principal::Provider(name()),
            opened_for: Some(op()),
            start_kind: StartKind::Fresh,
        }),
        Event::SessionOpen(SessionOpen { instance: 1 }),
        Event::SessionStopping(SessionStopping {
            cause: StopCause::InterruptCannotStop,
        }),
        Event::SessionQuiesced(SessionQuiesced { reboot: true }),
        Event::SessionUnavailable(SessionUnavailable {
            reason: UnavailableReason::NotQuiesced,
            marker_dir: "/m".into(),
        }),
        Event::SessionClosed(Empty {}),
        Event::SessionAbandoned(SessionAbandoned {
            marker_dir: "/m".into(),
        }),
        Event::SessionCloseRequested(Empty {}),
        Event::SessionRestartRequested(SessionRestartRequested {
            start_kind: StartKind::Resume,
        }),
        Event::SessionModeChanged(SessionModeChanged {
            mode: Mode::Ask,
            policy_revision: 2,
        }),
        Event::SessionOverridesChanged(SessionOverridesChanged {
            tools: vec!["t".into()],
            policy_revision: 2,
        }),
        Event::GrantRevoked(GrantRevoked {
            cause: RevokeCause::Expiry,
        }),
        Event::SessionCleanedUp(Empty {}),
        Event::SessionServed(SessionServed {
            name: name(),
            deliver: true,
            restart: false,
        }),
        Event::TurnWaiting(TurnWaiting {
            turn: turn(),
            origin: Origin::Owner,
            input_digest: digest(4),
            content: input(),
        }),
        Event::TurnStarted(TurnStarted {
            turn: turn(),
            origin: Origin::Agent(SessionId::from_number(3)),
            from_steer: Some(steer()),
            input_digest: digest(4),
            content: input(),
        }),
        Event::TurnCancelling(TurnCancelling {
            turn: turn(),
            cause: CancelCause::Owner,
            deadline: 1_796_950_000_000,
        }),
        Event::TurnEnded(TurnEnded {
            turn: turn(),
            reason: TurnEndReason::Completed,
        }),
        Event::TurnSteer(TurnSteer {
            steer: steer(),
            turn: turn(),
            origin: Origin::Service(name()),
            content_digest: digest(6),
            content: Some(SteerContent { text: "x".into() }),
        }),
        Event::SteerWritten(steer_ref()),
        Event::SteerTaken(steer_ref()),
        Event::SteerBecameTurn(SteerBecameTurn {
            steer: steer(),
            turn: turn(),
            new_turn: turn2(),
        }),
        Event::SteerDiscarded(SteerDiscarded {
            steer: steer(),
            turn: turn(),
            cause: DiscardCause::LeftOver,
        }),
        Event::SteerNotDelivered(steer_ref()),
        Event::SteerDeliveryUnknown(steer_ref()),
        Event::OpProposed(OpProposed {
            op: op(),
            turn: Some(turn()),
            instance: 1,
            tool_call_id: Some("toolu_1".into()),
            tool: "Bash".into(),
            kind: OpKind::Native,
            class: EffectClass::Effectful,
            policy_revision: 2,
            arguments_digest: digest(7),
            binding_digest: None,
            content: Some(ArgumentsContent {
                arguments: json!({"command": "ls"}),
                write: None,
            }),
        }),
        Event::OpProposed(push()),
        Event::OpProposed(comment()),
        Event::OpAwaitingApproval(OpAwaitingApproval {
            op: op(),
            approval: ApprovalId::from_number(3),
            expires_at: 1_796_950_000_000,
            shown: vec![OperationId::from_parts(1, 7)],
        }),
        Event::OpDispatching(OpDispatching {
            op: op(),
            policy_revision: 2,
            target: DispatchTarget::Provider(name()),
            approval: Some(ApprovalId::from_number(3)),
            deadline: Some(1_796_950_000_000),
        }),
        Event::OpDispatching(OpDispatching {
            op: op(),
            policy_revision: 2,
            target: DispatchTarget::Instance(1),
            approval: None,
            deadline: None,
        }),
        Event::OpDispatching(OpDispatching {
            op: op(),
            policy_revision: 2,
            target: DispatchTarget::Relay(1),
            approval: None,
            deadline: Some(1_796_950_000_000),
        }),
        Event::OpCompleted(OpResult {
            op: op(),
            result: result(),
            content: result_content(),
        }),
        Event::OpFailed(OpFailed {
            op: op(),
            not_applied: true,
            result: result(),
            content: result_content(),
        }),
        Event::OpDenied(OpDenied {
            op: op(),
            reason: DenyReason::Policy,
            rule: Some("no-shell".into()),
        }),
        Event::OpCancelled(OpCancelled {
            op: op(),
            cancellation: Cancellation::BeforeDispatch(CancelledReason::TurnCancelled),
        }),
        Event::OpCancelled(OpCancelled {
            op: op(),
            cancellation: Cancellation::NotSent(NotSentCause::GateClosed),
        }),
        Event::OpInterrupted(OpRef { op: op() }),
        Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(),
            reason: UnknownReason::Timeout,
            locality: Locality::External,
        }),
        Event::OpUnknownAcknowledged(OpRef { op: op() }),
        Event::OpReconciled(OpReconciled {
            op: op(),
            outcome: Outcome::Failed,
            late: true,
            not_applied: true,
            result: result(),
            content: result_content(),
        }),
        Event::OpQueryAnswer(OpQueryAnswer {
            op: op(),
            answer: QueryAnswer::StillRunning,
        }),
        Event::BudgetCount(BudgetCount {
            day: Day::new("2026-12-14").unwrap(),
            unit: BudgetUnit::Requests,
            session_count: 1,
            day_count: 2,
        }),
        Event::BudgetRefused(BudgetRefused {
            reason: BudgetRefusal::DailyCap,
        }),
        Event::RelayUpstreamRefused(RelayUpstreamRefused {
            reason: UpstreamRefusal::LimitReached,
            resets_at: Some(1_796_950_000_000),
        }),
        Event::BudgetDay(BudgetDay {
            day: Day::new("2026-12-14").unwrap(),
            previous_count: 9,
        }),
        Event::BudgetCap(BudgetCap {
            value: Some(100),
            unit: BudgetUnit::Requests,
        }),
        Event::BudgetSession(BudgetSession {
            value: 10,
            unit: BudgetUnit::Requests,
        }),
        Event::RelayCredentialIssued(RelayCredentialIssued {
            label: "work".into(),
            kind: "github-app-token".into(),
            profile: CredentialProfile::Github,
            expiry: Some(1_796_950_000_000),
            reenrolment: true,
            credential: Some(CredentialRef::Id(CredentialId::from_bits(5))),
        }),
        Event::SessionRecoveryReleased(SessionRecoveryReleased {
            op: op(),
            up_to: Position::new(4, 0),
        }),
        Event::TurnContent(TurnContent {
            turn: turn(),
            kind: ContentKind::ToolUse,
            op: Some(op()),
            content: Some(DisplayContent {
                body: json!({"name": "Bash"}),
            }),
        }),
        Event::KernelStarted(KernelStarted { epoch: 3 }),
        Event::KernelSelfTest(KernelSelfTest {
            passed: false,
            failures: vec!["x".into()],
            unbound_ports: vec![8080],
        }),
        Event::StorageThreshold(StorageThreshold { percent: 80 }),
        Event::StoreRotated(StoreRotated {
            generation: 2,
            previous_digest: digest(8),
        }),
        Event::AdapterProtocolViolation(AdapterProtocolViolation { instance: 1 }),
        Event::ProviderProtocolViolation(ProviderProtocolViolation { provider: name() }),
        Event::ServiceGrantAllStarted(ServiceGrantAllStarted {
            name: name(),
            deliver: true,
            restart: false,
            expires_at: 1_796_950_000_000,
        }),
        Event::ServiceGrantAllEnded(ServiceGrantAllEnded {
            name: name(),
            cause: GrantAllEndCause::Replaced,
        }),
    ]
}

/// The sample as a logged event, with every envelope member its scope allows.
fn logged(e: Event, n: u64) -> LoggedEvent {
    let session = e.scope() == Scope::Session;
    LoggedEvent {
        position: Position::new(n, 0),
        epoch: 1,
        at: 1_796_950_000_000,
        session: session.then(|| SessionId::from_number(7)),
        session_revision: session.then_some(2),
        command_id: Some(CommandId::new("x1").unwrap()),
        event: e,
    }
}

// ----- Types, groups and scopes -----

#[test]
fn types_groups_and_scopes_agree() {
    let event = schema("event.schema.json");
    let listed = strings(&event["properties"]["type"]["enum"]);
    assert_eq!(
        listed,
        Event::TYPES,
        "the closed list, in the schema's order"
    );
    // Fifty in revision 20; revision 21 adds session.served,
    // relay.credential_issued, service.grant_all_started and
    // service.grant_all_ended.
    assert_eq!(listed.len(), 54);

    let table = event["x-mitzo-event-table"].as_object().unwrap();
    assert_eq!(
        table.keys().cloned().collect::<BTreeSet<_>>(),
        listed.iter().cloned().collect::<BTreeSet<_>>(),
        "x-mitzo-event-table names every type"
    );
    let rules = type_rules(&event);
    assert_eq!(rules.len(), listed.len(), "one rule per type");

    let samples = samples();
    let mut sampled: Vec<&str> = samples.iter().map(Event::type_name).collect();
    sampled.dedup();
    assert_eq!(sampled, Event::TYPES, "a sample of every type, in order");

    for e in &samples {
        let t = e.type_name();
        let row = &table[t];
        assert_eq!(
            serde_json::to_value(e.group()).unwrap(),
            row["group"],
            "{t}: group"
        );
        let scope = match e.scope() {
            Scope::Session => "session",
            Scope::Installation => "installation",
        };
        assert_eq!(row["scope"], json!(scope), "{t}: scope");
        // The schema's rule for the type says the same: a session-scoped
        // event requires `session` and `session_revision`; an installation
        // event has neither.
        let then = &rules[t];
        let required = strings(&then["required"]);
        let names_session =
            required.contains(&"session".into()) && required.contains(&"session_revision".into());
        assert_eq!(names_session, scope == "session", "{t}: required envelope");
        if scope == "installation" {
            assert_eq!(then["properties"]["session"], json!(false), "{t}");
            assert_eq!(then["properties"]["session_revision"], json!(false), "{t}");
        }
    }
}

#[test]
fn the_envelope_agrees() {
    let event = schema("event.schema.json");
    assert_eq!(event["additionalProperties"], json!(false));
    assert_eq!(
        strings(&event["required"]),
        ["cursor", "epoch", "at", "type", "data"]
    );
    let e = logged(Event::SessionClosed(Empty {}), 1);
    let v = serde_json::to_value(&e).unwrap();
    assert_eq!(
        keys(&v),
        keys(&event["properties"]),
        "every envelope member"
    );
    assert_eq!(serde_json::from_value::<LoggedEvent>(v).unwrap(), e);
    // Each optional envelope member may be absent, and nothing else may.
    let full =
        serde_json::to_value(logged(Event::KernelStarted(KernelStarted { epoch: 1 }), 1)).unwrap();
    for m in keys(&full) {
        let mut v = full.clone();
        v.as_object_mut().unwrap().remove(&m);
        let required = strings(&event["required"]).contains(&m);
        assert_eq!(
            serde_json::from_value::<LoggedEvent>(v).is_err(),
            required,
            "envelope member {m}"
        );
    }
}

// ----- Data members -----

/// The members seen for each (type, path), next to the schema's.
type Seen = BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>;

/// Walks a sample's data against its schema: every member the crate sends is
/// in the schema, at every level, and is recorded so that the samples
/// together can be checked to show every member the schema names.
fn walk(at: &str, schema: &Value, value: &Value, seen: &mut Seen) {
    if let Some(alts) = schema.get("oneOf").and_then(Value::as_array) {
        let got = keys(value);
        let matching: Vec<&Value> = alts
            .iter()
            .filter(|a| keys(&a["properties"]) == got)
            .collect();
        assert_eq!(matching.len(), 1, "{at}: {value} is exactly one form");
        let all = alts.iter().flat_map(|a| keys(&a["properties"])).collect();
        let entry = seen
            .entry(at.to_owned())
            .or_insert_with(|| (all, BTreeSet::new()));
        entry.1.extend(got);
        let alt = matching[0];
        for (k, v) in value.as_object().unwrap() {
            walk(&format!("{at}.{k}"), &alt["properties"][k], v, seen);
        }
        return;
    }
    if let Some(items) = schema.get("items") {
        for v in value.as_array().unwrap() {
            walk(&format!("{at}[]"), items, v, seen);
        }
        return;
    }
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return;
    };
    assert_eq!(
        schema["additionalProperties"],
        json!(false),
        "{at}: a closed shape"
    );
    let obj = value
        .as_object()
        .unwrap_or_else(|| panic!("{at}: {value} is an object"));
    let entry = seen
        .entry(at.to_owned())
        .or_insert_with(|| (props.keys().cloned().collect(), BTreeSet::new()));
    entry.1.extend(obj.keys().cloned());
    for (k, v) in obj {
        let sub = props.get(k).unwrap_or_else(|| {
            panic!("{at}.{k}: the crate sends a member the schema does not name")
        });
        walk(&format!("{at}.{k}"), sub, v, seen);
    }
}

/// Members the schema requires only together with another member's value
/// (its `if`/`then` rules), not in the type's `required`.
fn conditionally_required(data: &Value, t: &str, member: &str) -> bool {
    match (t, member) {
        ("op.cancelled", "reason" | "cause") => true,
        ("op.proposed", "turn" | "tool_call_id") => data["kind"] != json!("relay"),
        ("op.proposed", "binding_digest") => data["kind"] == json!("relay"),
        ("op.dispatching", "deadline") => data["target"].get("relay").is_some(),
        _ => false,
    }
}

#[test]
fn data_members_agree() {
    let event = schema("event.schema.json");
    let rules = type_rules(&event);
    let mut seen = Seen::new();
    for (n, e) in samples().into_iter().enumerate() {
        let t = e.type_name();
        let data_schema = &rules[t]["properties"]["data"];
        let v = serde_json::to_value(&e).unwrap();
        walk(t, data_schema, &v["data"], &mut seen);

        // It decodes back to itself, alone and logged, and passes the checks.
        e.check().unwrap_or_else(|err| panic!("{t}: {err}"));
        assert_eq!(
            serde_json::from_value::<Event>(v.clone()).unwrap(),
            e,
            "{t}"
        );
        let l = logged(e, n as u64);
        l.check().unwrap();
        let lv = serde_json::to_value(&l).unwrap();
        assert_eq!(serde_json::from_value::<LoggedEvent>(lv).unwrap(), l, "{t}");

        // A member the schema requires cannot be left out; any other can.
        let required = strings(&data_schema["required"]);
        for m in keys(&v["data"]) {
            let mut without = v.clone();
            without["data"].as_object_mut().unwrap().remove(&m);
            let must = required.contains(&m) || conditionally_required(&v["data"], t, &m);
            assert_eq!(
                serde_json::from_value::<Event>(without).is_err(),
                must,
                "{t}: leaving out {m}"
            );
        }
        for m in &required {
            assert!(v["data"].get(m).is_some(), "{t}: required {m} is sent");
        }
        // No member the schema does not name, and none may be null.
        let mut extra = v.clone();
        extra["data"]["zz_unknown"] = json!(1);
        assert!(
            serde_json::from_value::<Event>(extra).is_err(),
            "{t}: unknown member"
        );
        for m in keys(&v["data"]) {
            if required.contains(&m) {
                continue;
            }
            let mut null = v.clone();
            null["data"][&m] = Value::Null;
            assert!(
                serde_json::from_value::<Event>(null).is_err(),
                "{t}: {m} is null"
            );
        }
    }
    for (at, (schema_members, sent)) in &seen {
        assert_eq!(sent, schema_members, "{at}: the samples show every member");
    }
}

#[test]
fn the_rules_between_members_agree() {
    let event = schema("event.schema.json");
    let rules = type_rules(&event);
    let data = |t: &str| rules[t]["properties"]["data"].clone();

    // op.outcome_unknown: the reason by locality.
    let d = data("op.outcome_unknown");
    let by_locality = d["allOf"].as_array().unwrap();
    assert_eq!(by_locality.len(), Locality::ALL.len());
    for (rule, locality) in by_locality.iter().zip(Locality::ALL) {
        assert_eq!(
            rule["if"]["properties"]["locality"]["const"],
            json!(locality.as_str())
        );
        let listed = strings(&rule["then"]["properties"]["reason"]["enum"]);
        for reason in UnknownReason::ALL {
            let r = reason.as_str().to_owned();
            assert_eq!(reason.fits(*locality), listed.contains(&r), "{r}");
        }
    }

    // op.proposed: what a tool call has and a write has. The samples of
    // `examples/operations.json` show what each rule refuses.
    let d = data("op.proposed");
    let rule = &d["allOf"][0];
    assert_eq!(rule["if"]["properties"]["kind"]["const"], json!("relay"));
    let write = &rule["then"];
    assert_eq!(write["required"], json!(["binding_digest"]));
    assert_eq!(write["not"]["required"], json!(["tool_call_id"]));
    assert_eq!(
        write["properties"]["tool"]["$ref"],
        json!("common.schema.json#/$defs/write_class")
    );
    assert_eq!(
        write["properties"]["class"]["const"],
        json!(EffectClass::Effectful.as_str())
    );
    let pushes: Vec<&str> = WriteClass::ALL
        .iter()
        .filter(|c| c.is_push())
        .map(|c| c.as_str())
        .collect();
    assert_eq!(write["if"]["properties"]["tool"]["enum"], json!(pushes));
    assert_eq!(rule["else"]["required"], json!(["tool_call_id", "turn"]));
    assert_eq!(rule["else"]["not"]["required"], json!(["binding_digest"]));

    // op.dispatching: a write's has a deadline.
    let d = data("op.dispatching");
    let rule = &d["allOf"][0];
    assert_eq!(
        rule["if"]["properties"]["target"]["required"],
        json!(["relay"])
    );
    assert_eq!(rule["then"]["required"], json!(["deadline"]));
    for (target, needs_deadline) in [
        (DispatchTarget::Instance(1), false),
        (DispatchTarget::Relay(1), true),
    ] {
        let e = Event::OpDispatching(OpDispatching {
            op: op(),
            policy_revision: 1,
            target,
            approval: None,
            deadline: None,
        });
        assert_eq!(e.check().is_err(), needs_deadline);
    }

    // op.cancelled: reason without not_sent, cause with it.
    let d = data("op.cancelled");
    let rule = &d["allOf"][0];
    assert_eq!(rule["if"]["properties"]["not_sent"]["const"], json!(true));
    assert_eq!(rule["then"]["required"], json!(["cause"]));
    assert_eq!(rule["then"]["not"]["required"], json!(["reason"]));
    assert_eq!(rule["else"]["required"], json!(["reason"]));
    assert_eq!(rule["else"]["not"]["required"], json!(["cause"]));
    assert_eq!(
        d["properties"]["reason"]["$ref"],
        json!("common.schema.json#/$defs/cancelled_reason")
    );
    assert_eq!(
        d["properties"]["cause"]["$ref"],
        json!("common.schema.json#/$defs/not_sent_cause")
    );

    // op.reconciled: not_applied only with failed.
    let d = data("op.reconciled");
    let rule = &d["allOf"][0];
    assert_eq!(
        rule["if"]["properties"]["not_applied"]["const"],
        json!(true)
    );
    assert_eq!(
        rule["then"]["properties"]["outcome"]["const"],
        json!("failed")
    );
    for &outcome in Outcome::ALL {
        let e = Event::OpReconciled(OpReconciled {
            op: op(),
            outcome,
            late: false,
            not_applied: true,
            result: result(),
            content: None,
        });
        assert_eq!(e.check().is_ok(), outcome == Outcome::Failed);
    }

    // relay.upstream_refused: resets_at only with limit_reached.
    let d = data("relay.upstream_refused");
    let rule = &d["allOf"][0];
    assert_eq!(
        rule["if"]["properties"]["reason"]["not"]["const"],
        json!("limit_reached")
    );
    assert_eq!(rule["then"]["not"]["required"], json!(["resets_at"]));
    for &reason in UpstreamRefusal::ALL {
        let e = Event::RelayUpstreamRefused(RelayUpstreamRefused {
            reason,
            resets_at: Some(1),
        });
        assert_eq!(e.check().is_ok(), reason.as_str() == "limit_reached");
    }

    // No other type has a rule between its members.
    for (t, then) in &rules {
        let has_rule = then["properties"]["data"].get("allOf").is_some();
        let known = matches!(
            t.as_str(),
            "op.proposed"
                | "op.dispatching"
                | "op.outcome_unknown"
                | "op.cancelled"
                | "op.reconciled"
                | "relay.upstream_refused"
        );
        assert_eq!(has_rule, known, "{t}: a rule this test does not know");
    }

    // Bounds the Rust types do not carry.
    assert_eq!(
        data("storage.threshold")["properties"]["percent"]["maximum"],
        json!(100)
    );
    assert!(
        Event::StorageThreshold(StorageThreshold { percent: 101 })
            .check()
            .is_err()
    );
    let common = schema("common.schema.json");
    assert_eq!(defs(&common)["content_kind"]["minLength"], json!(1));
    let empty = Event::TurnContent(TurnContent {
        turn: turn(),
        kind: ContentKind::Other(String::new()),
        op: None,
        content: None,
    });
    assert!(empty.check().is_err());

    // relay.credential_issued: label is the command schema's label, and
    // kind has the same bounds; both are checked.
    let d = data("relay.credential_issued");
    assert_eq!(
        d["properties"]["label"]["$ref"],
        json!("command.schema.json#/$defs/label")
    );
    let command = schema("command.schema.json");
    let label = &defs(&command)["label"];
    let kind = &d["properties"]["kind"];
    for bounds in [label, kind] {
        assert_eq!(bounds["type"], json!("string"));
        assert_eq!(bounds["minLength"], json!(1));
        assert_eq!(bounds["maxLength"], json!(LABEL_MAX));
    }
    let issued = |label: &str, kind: &str| {
        Event::RelayCredentialIssued(RelayCredentialIssued {
            label: label.into(),
            kind: kind.into(),
            profile: CredentialProfile::Model,
            expiry: None,
            reenrolment: false,
            credential: None,
        })
    };
    let at_max = "é".repeat(LABEL_MAX);
    let over = "é".repeat(LABEL_MAX + 1);
    assert!(
        issued(&at_max, &at_max).check().is_ok(),
        "counted in characters"
    );
    for (label, kind) in [
        ("", "k"),
        ("l", ""),
        (over.as_str(), "k"),
        ("l", over.as_str()),
    ] {
        assert!(issued(label, kind).check().is_err(), "{label:?} {kind:?}");
    }
}

// ----- Closed lists of reasons -----

/// A closed enum's wire values, every variant listed by hand: the `match`
/// has no wildcard, so a new variant fails to compile here until it is
/// added, and the list must equal the crate's own `ALL`.
macro_rules! closed {
    ($ty:ident { $($v:ident),+ $(,)? }) => {{
        fn listed(v: $ty) -> &'static str {
            match v {
                $($ty::$v => v.as_str()),+
            }
        }
        let all = [$($ty::$v),+];
        assert_eq!(all.as_slice(), $ty::ALL, "{}: every variant, in order", stringify!($ty));
        all.iter()
            .map(|v| {
                let wire = serde_json::to_value(v).unwrap();
                assert_eq!(wire, json!(listed(*v)));
                let back: $ty = serde_json::from_value(wire.clone()).unwrap();
                assert_eq!(back, *v);
                wire.as_str().unwrap().to_owned()
            })
            .collect::<Vec<String>>()
    }};
}

#[test]
fn every_closed_list_agrees() {
    let crate_lists: BTreeMap<&str, Vec<String>> = [
        ("mode", closed!(Mode { Ask, Agent, Auto })),
        ("start_kind", closed!(StartKind { Resume, Fresh })),
        (
            "stop_cause",
            closed!(StopCause {
                LaunchFailed,
                LaunchDeadline,
                Close,
                Restart,
                Revoked,
                GrantExpired,
                CancelDeadline,
                SteerUnresolved,
                InterruptCannotStop,
                ProtocolViolation,
                HarnessLost,
                RelayFailed,
                Retry,
                CredentialUnavailable,
            }),
        ),
        (
            "unavailable_reason",
            closed!(UnavailableReason {
                NotQuiesced,
                MembershipUnknown,
                SelfTest,
                Relay,
            }),
        ),
        ("revoke_cause", closed!(RevokeCause { Owner, Expiry })),
        (
            "grant_all_end_cause",
            closed!(GrantAllEndCause {
                Expired,
                Revoked,
                Replaced,
            }),
        ),
        (
            "cancel_cause",
            closed!(CancelCause {
                Owner,
                Close,
                Restart,
                OpDeadline,
                ContentLimit,
                ToolLimit,
            }),
        ),
        (
            "turn_end_reason",
            closed!(TurnEndReason {
                Completed,
                Cancelled,
                Failed,
                Limit,
                KernelRestart,
            }),
        ),
        (
            "op_kind",
            closed!(OpKind {
                Kernel,
                Native,
                Relay
            }),
        ),
        (
            "effect_class",
            closed!(EffectClass {
                ReadOnly,
                Effectful
            }),
        ),
        (
            "write_class",
            closed!(WriteClass {
                Push,
                PushDelete,
                PushTag,
                PrOpen,
                PrWrite,
                PrReview,
                PrOther,
            }),
        ),
        (
            "deny_reason",
            closed!(DenyReason {
                Policy,
                Approver,
                Expired,
                StaleAuthority,
                ProviderUnavailable,
                KernelRestart,
                CredentialExpired,
            }),
        ),
        (
            "cancelled_reason",
            closed!(CancelledReason {
                TurnCancelled,
                TurnEnded,
                SessionStopped,
                Withdrawn,
                ClientGone,
                AuthorityChanged,
            }),
        ),
        (
            "not_sent_cause",
            closed!(NotSentCause {
                TurnCancelled,
                TurnEnded,
                Withdrawn,
                InBandCancelled,
                Deadline,
                ProviderDisconnected,
                GateClosed,
                ResultBeforeSend,
                ClientGone,
                BindingMismatch,
                OutOfScope,
                CredentialExpired,
            }),
        ),
        (
            "discard_cause",
            closed!(DiscardCause {
                LeftOver,
                Stopped,
                KernelRestart,
                Refused,
            }),
        ),
        (
            "unknown_reason",
            closed!(UnknownReason {
                Timeout,
                ProviderProtocol,
                NoResult,
                HarnessLost,
                Revoked,
                ProtocolViolation,
                SessionStopped,
                KernelRestart,
                RelayNoAnswer,
            }),
        ),
        (
            "locality",
            closed!(Locality {
                Local,
                External,
                Remote
            }),
        ),
        ("outcome", closed!(Outcome { Completed, Failed })),
        (
            "query_answer",
            closed!(QueryAnswer {
                NotFound,
                StillRunning
            }),
        ),
        ("budget_unit", closed!(BudgetUnit { Requests })),
        (
            "budget_refusal",
            closed!(BudgetRefusal {
                SessionBudget,
                DailyCap,
                GateClosed,
                Capacity,
            }),
        ),
        (
            "upstream_refusal",
            closed!(UpstreamRefusal {
                CredentialRefused,
                PermissionRefused,
                CredentialExpired,
                LimitReached,
            }),
        ),
        (
            "credential_profile",
            closed!(CredentialProfile { Model, Github }),
        ),
        (
            "group",
            closed!(Group {
                Session,
                Turn,
                Operation,
                Budget,
                Recovery,
                Content,
                Installation,
            }),
        ),
    ]
    .into_iter()
    .collect();

    let common = schema("common.schema.json");
    let schema_lists: BTreeMap<&str, Vec<String>> = defs(&common)
        .iter()
        .filter_map(|(k, v)| v.get("enum").map(|e| (k.as_str(), strings(e))))
        .collect();
    assert_eq!(
        crate_lists.keys().collect::<Vec<_>>(),
        schema_lists.keys().collect::<Vec<_>>(),
        "every closed list in common.schema.json, and no other"
    );
    for (k, list) in &schema_lists {
        assert_eq!(&crate_lists[k], list, "{k}, in the schema's order");
    }
    // A value outside a list is refused.
    assert!(serde_json::from_value::<UpstreamRefusal>(json!("credential_rejected")).is_err());

    // The open list: turn.content's kind names these and keeps any other.
    let named = strings(&defs(&common)["content_kind"]["examples"]);
    assert_eq!(named, ContentKind::KNOWN);
    for k in &named {
        let kind: ContentKind = serde_json::from_value(json!(k)).unwrap();
        assert!(!matches!(kind, ContentKind::Other(_)), "{k} is named");
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(k));
    }

    // The read refusal codes of the event methods.
    let methods = schema("event-methods.schema.json");
    let codes = strings(&defs(&methods)["refusal"]["properties"]["code"]["enum"]);
    assert_eq!(codes, ReadRefusal::CODES);
}

// ----- Identifier forms -----

#[test]
fn identifier_forms_agree() {
    let common = schema("common.schema.json");
    let d = defs(&common);
    let pattern = |k: &str| d[k]["pattern"].as_str().unwrap().to_owned();
    // The patterns the samples below were chosen for. A change to one fails
    // here, so the samples are looked at again.
    assert_eq!(pattern("id"), "^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$");
    assert_eq!(pattern("session_id"), "^(0|[1-9][0-9]{0,19})$");
    assert_eq!(pattern("approval_id"), "^(0|[1-9][0-9]{0,19})$");
    assert_eq!(
        pattern("op_id"),
        "^g(0|[1-9][0-9]{0,19})\\.(0|[1-9][0-9]{0,19})$"
    );
    assert_eq!(pattern("turn_id"), "^[0-9a-f]{32}$");
    assert_eq!(pattern("credential_id"), "^[0-9a-f]{32}$");
    assert_eq!(pattern("credential"), "^(none|[0-9a-f]{32})$");
    assert_eq!(pattern("name"), "^[a-z0-9][a-z0-9_-]{0,62}$");
    assert_eq!(pattern("digest"), "^sha256:[0-9a-f]{64}$");
    assert_eq!(pattern("git_object"), "^(?!0{40}$)[0-9a-f]{40}$");
    assert_eq!(pattern("day"), "^[0-9]{4}-[0-9]{2}-[0-9]{2}$");
    assert_eq!(
        pattern("cursor"),
        "^c1\\.(0|[1-9][0-9]{0,19})\\.(0|[1-9][0-9]{0,9})$"
    );
    assert_eq!(
        pattern("origin"),
        "^(owner|agent:[A-Za-z0-9][A-Za-z0-9._:-]{0,127}|service:[a-z0-9][a-z0-9_-]{0,62})$"
    );
    assert_eq!(
        pattern("principal"),
        "^(owner|provider:[a-z0-9][a-z0-9_-]{0,62})$"
    );

    // Which members use which form.
    let event = schema("event.schema.json");
    let rules = type_rules(&event);
    let r = |def: &str| json!(format!("common.schema.json#/$defs/{def}"));
    assert_eq!(event["properties"]["session"]["$ref"], r("session_id"));
    assert_eq!(event["properties"]["command_id"]["$ref"], r("id"));
    for (t, then) in &rules {
        for (m, s) in then["properties"]["data"]["properties"]
            .as_object()
            .unwrap()
        {
            let want = match m.as_str() {
                "op" | "opened_for" => Some("op_id"),
                "approval" => Some("approval_id"),
                "turn" | "steer" | "from_steer" | "new_turn" => Some("turn_id"),
                "day" => Some("day"),
                "up_to" => Some("cursor"),
                "origin" => Some("origin"),
                "opened_by" => Some("principal"),
                "provider" | "name" => Some("name"),
                "credential" => Some("credential"),
                _ => None,
            };
            if let Some(def) = want {
                assert_eq!(s["$ref"], r(def), "{t}.{m}");
            }
        }
    }
    let shown = &rules["op.awaiting_approval"]["properties"]["data"]["properties"]["shown"];
    assert_eq!(shown["items"]["$ref"], r("op_id"));

    let u64_max = u64::MAX.to_string();
    let over = "18446744073709551616";

    // session_id and approval_id.
    for ok in ["0", "7", u64_max.as_str()] {
        assert!(SessionId::new(ok).is_ok(), "{ok}");
        assert!(ApprovalId::new(ok).is_ok(), "{ok}");
    }
    for bad in [
        "", "01", "00", "-1", "+1", "1.0", "s-1", " 7", "7 ", "1e3", over,
    ] {
        assert!(SessionId::new(bad).is_err(), "{bad}");
        assert!(ApprovalId::new(bad).is_err(), "{bad}");
    }

    // op_id.
    let op_max = format!("g{u64_max}.{u64_max}");
    for ok in ["g0.0", "g1.42", op_max.as_str()] {
        assert!(OperationId::new(ok).is_ok(), "{ok}");
    }
    let op_over = format!("g1.{over}");
    for bad in [
        "",
        "op-1",
        "1.42",
        "g1",
        "g1.",
        "g.1",
        "g01.2",
        "g1.02",
        "G1.2",
        "g1.2.3",
        "g1_2",
        op_over.as_str(),
    ] {
        assert!(OperationId::new(bad).is_err(), "{bad}");
    }

    // turn_id, for turns and steers. Built at run time: no literal 32-hex.
    let t = turn().as_str().to_owned();
    for ok in [t.clone(), "0".repeat(32), "f".repeat(32)] {
        assert!(TurnId::new(ok.clone()).is_ok(), "{ok}");
        assert!(SteerId::new(ok.clone()).is_ok(), "{ok}");
        assert_eq!(CredentialId::new(&ok).unwrap().to_string(), ok);
        assert_eq!(CredentialRef::new(&ok).unwrap().to_string(), ok);
    }
    for bad in [
        String::new(),
        "t-1".to_owned(),
        t.to_uppercase(),
        t[..31].to_owned(),
        format!("{t}0"),
        format!("{}g", &t[..31]),
        format!("0x{}", &t[..30]),
        // Rust's own number parser takes a sign.
        format!("+{}", &t[..31]),
    ] {
        assert!(TurnId::new(bad.clone()).is_err(), "{bad}");
        assert!(SteerId::new(bad.clone()).is_err(), "{bad}");
        assert!(CredentialId::new(&bad).is_err(), "{bad}");
        assert!(CredentialRef::new(&bad).is_err(), "{bad}");
    }
    // `none` names a credential without an ID, and is not one.
    assert!(CredentialRef::new("none").is_ok());
    assert!(CredentialId::new("none").is_err());
    for bad in ["None", "NONE", "null", " none"] {
        assert!(CredentialRef::new(bad).is_err(), "{bad}");
    }

    // The general id form: command IDs.
    let long = "x".repeat(128);
    for ok in ["x1", "A", "0", "a.b_c:d-e", long.as_str()] {
        assert!(CommandId::new(ok).is_ok(), "{ok}");
    }
    let too_long = "x".repeat(129);
    for bad in ["", "-x", ".x", "a b", "a/b", "é", too_long.as_str()] {
        assert!(CommandId::new(bad).is_err(), "{bad}");
    }

    // name.
    let long = "a".repeat(63);
    for ok in ["pipeline", "0", "a-b_c", long.as_str()] {
        assert!(Name::new(ok).is_ok(), "{ok}");
    }
    let too_long = "a".repeat(64);
    for bad in ["", "A", "-a", "_a", "a.b", "a:b", too_long.as_str()] {
        assert!(Name::new(bad).is_err(), "{bad}");
    }

    // digest.
    assert!(Digest::new(format!("sha256:{}", "0a".repeat(32))).is_ok());
    for bad in [
        format!("sha256:{}", "0A".repeat(32)),
        format!("sha256:{}", "0a".repeat(31)),
        format!("sha512:{}", "0a".repeat(32)),
        "sha256:".to_owned(),
    ] {
        assert!(Digest::new(bad.clone()).is_err(), "{bad}");
    }

    // git_object.
    assert!(GitObject::new("0a".repeat(20)).is_ok());
    for bad in [
        "0".repeat(40),
        "0A".repeat(20),
        "0a".repeat(19),
        "0a".repeat(32),
        String::new(),
    ] {
        assert!(GitObject::new(bad.clone()).is_err(), "{bad}");
    }

    // day.
    assert!(Day::new("2026-12-14").is_ok());
    for bad in ["2026-12-1", "26-12-14", "2026/12/14", "2026-12-14T00", ""] {
        assert!(Day::new(bad).is_err(), "{bad}");
    }

    // cursor.
    let max = format!("c1.{u64_max}.{}", u32::MAX);
    for ok in ["c1.0.0", "c1.42.3", max.as_str()] {
        assert!(ok.parse::<Position>().is_ok(), "{ok}");
    }
    let index_over = format!("c1.1.{}", u64::from(u32::MAX) + 1);
    for bad in [
        "c1.01.0",
        "c1.0.00",
        "c2.1.0",
        "c1.1",
        "start",
        index_over.as_str(),
    ] {
        assert!(bad.parse::<Position>().is_err(), "{bad}");
    }

    // origin and principal.
    for ok in ["owner", "agent:7", "service:pipeline"] {
        assert!(serde_json::from_value::<Origin>(json!(ok)).is_ok(), "{ok}");
    }
    // The schema's origin pattern admits the general id form after
    // `agent:`; the crate takes the session ID's form there, since the
    // kernel sets it from a session (section 3.5). So `agent:s-1` is
    // refused here though the pattern would admit it.
    for bad in [
        "Owner",
        "agent:",
        "agent:-x",
        "agent:s-1",
        "service:A",
        "provider:x",
    ] {
        assert!(
            serde_json::from_value::<Origin>(json!(bad)).is_err(),
            "{bad}"
        );
    }
    for ok in ["owner", "provider:pipeline"] {
        assert!(
            serde_json::from_value::<Principal>(json!(ok)).is_ok(),
            "{ok}"
        );
    }
    for bad in ["service:pipeline", "provider:", "provider:A"] {
        assert!(
            serde_json::from_value::<Principal>(json!(bad)).is_err(),
            "{bad}"
        );
    }
}

// ----- The samples -----

/// Replaces each placeholder with a value of its form, as the file's own note
/// says. A literal one would trip the public-safety scan.
fn filled(v: &Value) -> Value {
    match v {
        Value::String(s) => match s.as_str() {
            "$TURN" => json!(turn()),
            "$DIGEST" => json!(digest(7)),
            "$OLD" => json!(object('1')),
            "$NEW" => json!(object('2')),
            "$NONE" => json!("0".repeat(40)),
            _ => v.clone(),
        },
        Value::Array(a) => a.iter().map(filled).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), filled(v))).collect(),
        _ => v.clone(),
    }
}

/// `examples/operations.json`: every accepted sample decodes and comes back as
/// it was, and every refused one is refused.
#[test]
fn the_operation_samples_agree() {
    let file = schema("examples/operations.json");
    let event = |sample: &Value| json!({"type": sample["type"], "data": filled(&sample["data"])});
    let valid = file["valid"].as_array().unwrap();
    let refused = file["refused"].as_array().unwrap();
    assert!(!valid.is_empty() && !refused.is_empty());
    for sample in valid {
        let v = event(sample);
        let e: Event = serde_json::from_value(v.clone())
            .unwrap_or_else(|err| panic!("{}: {err}", sample["about"]));
        assert_eq!(serde_json::to_value(&e).unwrap(), v, "{}", sample["about"]);
    }
    for sample in refused {
        assert!(
            serde_json::from_value::<Event>(event(sample)).is_err(),
            "{}",
            sample["why"]
        );
    }
}
