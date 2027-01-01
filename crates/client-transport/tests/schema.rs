//! One source of truth: the schema files in `schemas/client/v1`, this
//! crate's wire types and the kernel's own command types agree on every
//! method, every member and every code. A change to any one of them that
//! the others do not follow fails here.

use std::collections::BTreeSet;
use std::path::PathBuf;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::{ApprovalId, Digest, OpId, SessionId, TurnId};
use mitzo_client_transport::wire::{
    CallerRefusalCode, Command, CommandRefusalCode, Mode, ReadRefusalCode, ServeEntry,
    SessionConfig, StartKind,
};
use mitzo_kernel::admission::{Command as K, Refusal};
use mitzo_kernel::ids::{
    InstanceNo, PolicyRevision, SessionId as KSession, SessionRevision, ToolName,
};
use mitzo_kernel::op::{ApprovalId as KApproval, OpId as KOp};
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

fn enum_of(v: &Value) -> Vec<String> {
    v["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

/// Every kernel command, with every optional member present, so that its
/// encoding shows every member it has.
fn kernel_commands() -> Vec<K> {
    let s = KSession(1);
    let r = SessionRevision(2);
    let op = KOp {
        generation: 1,
        n: 2,
    };
    let turn = mitzo_kernel::ids::TurnId(3);
    let config = mitzo_kernel::record::SessionConfig {
        harness: "h".into(),
        account: "a".into(),
        model: "m".into(),
        instructions: mitzo_kernel::record::Digest([0; 32]),
        mode: mitzo_kernel::record::Mode::Agent,
        overrides: [ToolName::new("t")].into(),
        budget: 1,
        grant_expiry: Some(1),
        write_roots: ["/w".to_owned()].into(),
    };
    let all = vec![
        K::SessionOpen {
            config,
            opened_for: Some(op),
            serves: vec![mitzo_kernel::serve::ServeEntry {
                name: mitzo_kernel::ids::ProviderName::new("x"),
                deliver: true,
                restart: false,
            }],
        },
        K::Serve {
            session: s,
            name: mitzo_kernel::ids::ProviderName::new("x"),
            deliver: true,
            restart: false,
        },
        K::SetMode {
            session: s,
            expect_policy: PolicyRevision(2),
            mode: mitzo_kernel::record::Mode::Ask,
        },
        K::SetOverrides {
            session: s,
            expect_policy: PolicyRevision(2),
            tools: [ToolName::new("t")].into(),
        },
        K::Close {
            session: s,
            expect: r,
        },
        K::Revoke { session: s },
        K::Restart {
            session: s,
            expect: Some(r),
            instance: Some(InstanceNo(1)),
            start: Some(mitzo_kernel::record::StartKind::Fresh),
            seed: Some("s".into()),
            account: Some("a".into()),
        },
        K::RetryContainment {
            session: s,
            expect: r,
        },
        K::Abandon {
            session: s,
            expect: r,
        },
        K::SetDailyCap { value: Some(1) },
        K::SetSessionBudget {
            session: s,
            expect: r,
            value: 1,
        },
        K::SubmitTurn {
            session: s,
            expect: r,
            prompt: "p".into(),
            start: Some(mitzo_kernel::record::StartKind::Fresh),
            seed: Some("s".into()),
            operation: Some(op),
            expect_policy: Some(mitzo_kernel::ids::PolicyRevision(3)),
        },
        K::SteerTurn {
            session: s,
            turn,
            instance: InstanceNo(1),
            text: "t".into(),
            operation: Some(op),
            expect_policy: Some(mitzo_kernel::ids::PolicyRevision(3)),
        },
        K::CancelTurn { session: s, turn },
        K::Approve {
            session: s,
            op,
            approval: KApproval(4),
        },
        K::Reject {
            session: s,
            op,
            approval: KApproval(4),
        },
        K::Acknowledge { session: s, op },
    ];
    for c in &all {
        assert!(on_the_wire(c), "{c:?}");
    }
    all
}

/// Whether a kernel command is on the client wire. Exhaustive, with no
/// wildcard: a new kernel command fails to compile here until it is either
/// in the schema and the wire types or listed below as kernel-only, with
/// the reason.
fn on_the_wire(c: &K) -> bool {
    match c {
        K::SessionOpen { .. }
        | K::Serve { .. }
        | K::SetMode { .. }
        | K::SetOverrides { .. }
        | K::Close { .. }
        | K::Revoke { .. }
        | K::Restart { .. }
        | K::RetryContainment { .. }
        | K::Abandon { .. }
        | K::SetDailyCap { .. }
        | K::SetSessionBudget { .. }
        | K::SubmitTurn { .. }
        | K::SteerTurn { .. }
        | K::CancelTurn { .. }
        | K::Approve { .. }
        | K::Reject { .. }
        | K::Acknowledge { .. } => true,
        // The kernel's interim `store.rotate` (section 3.10): kernel note
        // r20 names no command for a rotation, and the kernel marks it a
        // question for r21, so the client wire does not carry it yet.
        K::Rotate {} => false,
        // Kernel note r21's all-sessions grant (section 3.5): kernel-only
        // until the client schema adds `service.grant_all` and
        // `service.revoke_all`.
        K::GrantAll { .. } | K::RevokeAll { .. } => false,
    }
}

#[test]
fn kernel_only_commands_are_not_on_the_wire() {
    let grant_all = K::GrantAll {
        name: mitzo_kernel::ids::ProviderName::new("x"),
        deliver: true,
        restart: false,
        expires_at: 1,
    };
    let revoke_all = K::RevokeAll {
        name: mitzo_kernel::ids::ProviderName::new("x"),
    };
    for c in [K::Rotate {}, grant_all, revoke_all] {
        let k = serde_json::to_value(&c).unwrap();
        let method = k["method"].as_str().unwrap();
        assert!(!on_the_wire(&c));
        assert!(!Command::METHODS.contains(&method));
        let cmd = schema("command.schema.json");
        assert!(
            defs(&cmd).get(method).is_none(),
            "{method} is in the schema now: move it to on_the_wire's true arm"
        );
    }
}

/// The same commands in this crate's wire types.
fn wire_commands() -> Vec<Command> {
    let s = SessionId(1);
    let op = OpId {
        generation: 1,
        n: 2,
    };
    let turn = TurnId(3);
    vec![
        Command::SessionOpen {
            config: SessionConfig {
                harness: "h".into(),
                account: "a".into(),
                model: "m".into(),
                instructions: Digest([0; 32]),
                mode: Mode::Agent,
                overrides: Some(vec!["t".into()]),
                budget: 1,
                grant_expiry: Some(1),
                write_roots: Some(vec!["/w".into()]),
            },
            opened_for: Some(op),
            serves: vec![ServeEntry {
                name: Name::new("x").unwrap(),
                deliver: true,
                restart: false,
            }],
        },
        Command::Serve {
            session: s,
            name: Name::new("x").unwrap(),
            deliver: true,
            restart: false,
        },
        Command::SetMode {
            session: s,
            expect_policy: 2,
            mode: Mode::Ask,
        },
        Command::SetOverrides {
            session: s,
            expect_policy: 2,
            tools: vec!["t".into()],
        },
        Command::Close {
            session: s,
            expect: 2,
        },
        Command::Revoke { session: s },
        Command::Restart {
            session: s,
            expect: Some(2),
            instance: Some(1),
            start: Some(StartKind::Fresh),
            seed: Some("s".into()),
            account: Some("a".into()),
        },
        Command::RetryContainment {
            session: s,
            expect: 2,
        },
        Command::Abandon {
            session: s,
            expect: 2,
        },
        Command::SetDailyCap { value: Some(1) },
        Command::SetSessionBudget {
            session: s,
            expect: 2,
            value: 1,
        },
        Command::SubmitTurn {
            session: s,
            expect: 2,
            prompt: "p".into(),
            start: Some(StartKind::Fresh),
            seed: Some("s".into()),
            operation: Some(op),
            expect_policy: Some(3),
        },
        Command::SteerTurn {
            session: s,
            turn,
            instance: 1,
            text: "t".into(),
            operation: Some(op),
            expect_policy: Some(3),
        },
        Command::CancelTurn { session: s, turn },
        Command::Approve {
            session: s,
            op,
            approval: ApprovalId(4),
        },
        Command::Reject {
            session: s,
            op,
            approval: ApprovalId(4),
        },
        Command::Acknowledge { session: s, op },
    ]
}

#[test]
fn methods_and_members_agree() {
    let cmd = schema("command.schema.json");
    let d = defs(&cmd);
    let listed: Vec<String> = d["command"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            r["$ref"]
                .as_str()
                .unwrap()
                .rsplit('/')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(listed, Command::METHODS, "schema order is the wire's");

    let kernel = kernel_commands();
    let wire = wire_commands();
    assert_eq!(kernel.len(), listed.len());
    assert_eq!(wire.len(), listed.len());
    for ((m, k), w) in listed.iter().zip(&kernel).zip(&wire) {
        let kv = serde_json::to_value(k).unwrap();
        let wv = serde_json::to_value(w).unwrap();
        assert_eq!(kv["method"], Value::from(m.as_str()), "kernel order");
        assert_eq!(wv["method"], Value::from(m.as_str()), "wire order");
        let schema_members = keys(&d[m]["properties"]);
        assert_eq!(keys(&kv), schema_members, "{m}: kernel members");
        assert_eq!(keys(&wv), schema_members, "{m}: wire members");
        // The wire form decodes back to itself. (The restart sample names
        // both fences to show every member, so it would fail `check`.)
        let back: Command = serde_json::from_value(wv).unwrap();
        assert_eq!(&back, w);
    }

    let kc = serde_json::to_value(&kernel[0]).unwrap();
    let wc = serde_json::to_value(&wire[0]).unwrap();
    let config_members = keys(&d["session.open"]["properties"]["config"]["properties"]);
    assert_eq!(keys(&kc["config"]), config_members, "kernel SessionConfig");
    assert_eq!(keys(&wc["config"]), config_members, "wire SessionConfig");
}

fn kernel_refusal_code(r: Refusal) -> Option<&'static str> {
    // Exhaustive, with no wildcard: a new kernel refusal fails to compile
    // here until the schema and the wire types have it.
    Some(match r {
        // Step 1 is the caller refusal, not a command refusal.
        Refusal::Unauthenticated => return None,
        Refusal::Invalid => "invalid",
        Refusal::Forbidden => "forbidden",
        Refusal::Mismatch => "mismatch",
        Refusal::Stale => "stale",
        Refusal::Busy => "busy",
        Refusal::Unavailable => "unavailable",
        Refusal::Closed => "closed",
        Refusal::NoRunningTurn => "no_running_turn",
        Refusal::SteerPending => "steer_pending",
        Refusal::NotUnavailable => "not_unavailable",
        Refusal::OutcomeUnknown => "outcome_unknown",
        Refusal::Unsupported => "unsupported",
        Refusal::SelfTest => "self_test",
        Refusal::HarnessNotAdmitted => "harness_not_admitted",
        Refusal::AccountMissing => "account_missing",
        Refusal::AccountExpired => "account_expired",
        Refusal::AccountKindNotAllowed => "account_kind_not_allowed",
        Refusal::ModelNotAllowed => "model_not_allowed",
        Refusal::Markers => "markers",
        Refusal::NotApproved => "not_approved",
        Refusal::Revoked => "revoked",
        Refusal::Limit => "limit",
        Refusal::Budget => "budget",
        Refusal::Reservation => "reservation",
        Refusal::Capacity => "capacity",
        Refusal::IdentifierUnavailable => "identifier_unavailable",
        Refusal::StorageFailed => "storage_failed",
    })
}

#[test]
fn refusal_codes_agree() {
    use Refusal::*;
    let kernel_all = [
        Unauthenticated,
        Invalid,
        Forbidden,
        Mismatch,
        Stale,
        Busy,
        Unavailable,
        Closed,
        NoRunningTurn,
        SteerPending,
        NotUnavailable,
        OutcomeUnknown,
        Unsupported,
        SelfTest,
        HarnessNotAdmitted,
        AccountMissing,
        AccountExpired,
        AccountKindNotAllowed,
        ModelNotAllowed,
        Markers,
        NotApproved,
        Revoked,
        Limit,
        Budget,
        Reservation,
        Capacity,
        IdentifierUnavailable,
        StorageFailed,
    ];
    let mut kernel_codes = Vec::new();
    for r in kernel_all {
        // The kernel's own encoding is the code.
        let enc = serde_json::to_value(r).unwrap();
        match kernel_refusal_code(r) {
            Some(code) => {
                assert_eq!(enc, Value::from(code));
                kernel_codes.push(code.to_owned());
            }
            None => assert_eq!(enc, Value::from("unauthenticated")),
        }
    }
    let cmd = schema("command.schema.json");
    let schema_codes = enum_of(&defs(&cmd)["refusal"]["properties"]["code"]);
    assert_eq!(schema_codes, kernel_codes, "section 3.5's order");
    assert_eq!(schema_codes, CommandRefusalCode::CODES);

    let caller = schema("caller.schema.json");
    let caller_codes = enum_of(&defs(&caller)["refusal"]["properties"]["code"]);
    let wire_caller: Vec<String> = [
        CallerRefusalCode::Unauthenticated,
        CallerRefusalCode::AlreadyAuthenticated,
    ]
    .iter()
    .map(|c| {
        serde_json::to_value(c)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    })
    .collect();
    assert_eq!(caller_codes, wire_caller);

    let methods = schema("event-methods.schema.json");
    let read_codes = enum_of(&defs(&methods)["refusal"]["properties"]["code"]);
    assert_eq!(read_codes, ReadRefusalCode::CODES);
    assert_eq!(read_codes, mitzo_client_events::ReadRefusal::CODES);
}

#[test]
fn identifier_forms_are_the_schemas() {
    let common = schema("common.schema.json");
    let d = defs(&common);
    let pattern = |k: &str| d[k]["pattern"].as_str().unwrap().to_owned();
    assert_eq!(pattern("session_id"), "^(0|[1-9][0-9]{0,19})$");
    assert_eq!(pattern("approval_id"), "^(0|[1-9][0-9]{0,19})$");
    assert_eq!(
        pattern("op_id"),
        "^g(0|[1-9][0-9]{0,19})\\.(0|[1-9][0-9]{0,19})$"
    );
    assert_eq!(pattern("turn_id"), "^[0-9a-f]{32}$");
    assert_eq!(pattern("digest"), "^sha256:[0-9a-f]{64}$");
    // The forms the kernel's values take on the wire.
    assert_eq!(SessionId(KSession(7).0).to_string(), "7");
    let op = KOp {
        generation: 1,
        n: 42,
    };
    assert_eq!(
        OpId {
            generation: op.generation,
            n: op.n
        }
        .to_string(),
        op.to_string()
    );
    let t = mitzo_kernel::ids::TurnId(0xabc);
    assert_eq!(TurnId(t.0).to_string(), t.hex());
}

/// The schemas' own samples (`schemas/client/v1/examples`): the wire types
/// accept every accepted sample, unchanged, and refuse every refused one.
#[test]
fn the_schema_samples_decode_as_the_schema_says() {
    use mitzo_client_transport::wire::{AuthenticateParams, CommandParams};

    // The samples write $TURN for a turn ID (see their "about"); one is made
    // here, at run time, so no literal 32-hex string is committed.
    let turn = TurnId(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef).to_string();
    let commands: Value = serde_json::from_str(
        &schema("examples/commands.json")
            .to_string()
            .replace("$TURN", &turn),
    )
    .unwrap();
    let valid = commands["valid"].as_array().unwrap();
    assert!(!valid.is_empty());
    for s in valid {
        let p: CommandParams = serde_json::from_value(s.clone())
            .unwrap_or_else(|e| panic!("accepted sample refused: {e}: {s}"));
        p.check()
            .unwrap_or_else(|e| panic!("accepted sample refused: {e}: {s}"));
        assert_eq!(&serde_json::to_value(&p).unwrap(), s, "round trip");
    }
    for s in commands["invalid"].as_array().unwrap() {
        let params = &s["params"];
        let refused = match serde_json::from_value::<CommandParams>(params.clone()) {
            Err(_) => true,
            Ok(p) => p.check().is_err(),
        };
        assert!(refused, "refused sample accepted ({}): {params}", s["why"]);
    }

    let caller = schema("examples/caller.json");
    for s in caller["valid"].as_array().unwrap() {
        let p: AuthenticateParams = serde_json::from_value(s.clone()).unwrap();
        assert!(p.check(), "{s}");
    }
    for s in caller["invalid"].as_array().unwrap() {
        let params = &s["params"];
        let refused = match serde_json::from_value::<AuthenticateParams>(params.clone()) {
            Err(_) => true,
            Ok(p) => !p.check(),
        };
        assert!(refused, "refused sample accepted ({}): {params}", s["why"]);
    }

    let refusals = schema("examples/read-refusals.json");
    let valid = refusals["valid"].as_array().unwrap();
    let mut codes = BTreeSet::new();
    let mut members = BTreeSet::new();
    for s in valid {
        members.extend(keys(s));
        let r: mitzo_client_transport::wire::ReadRefusal = serde_json::from_value(s.clone())
            .unwrap_or_else(|e| panic!("accepted sample refused: {e}: {s}"));
        r.check()
            .unwrap_or_else(|e| panic!("accepted sample refused: {e}: {s}"));
        assert_eq!(&serde_json::to_value(&r).unwrap(), s, "round trip");
        codes.insert(s["code"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        codes,
        ReadRefusalCode::CODES
            .iter()
            .map(|c| (*c).to_owned())
            .collect(),
        "a sample of every read refusal code"
    );
    let methods = schema("event-methods.schema.json");
    assert_eq!(
        members,
        keys(&defs(&methods)["refusal"]["properties"]),
        "the samples use every member the schema names"
    );
    for s in refusals["invalid"].as_array().unwrap() {
        let params = &s["params"];
        let refused = match serde_json::from_value::<mitzo_client_transport::wire::ReadRefusal>(
            params.clone(),
        ) {
            Err(_) => true,
            Ok(r) => r.check().is_err(),
        };
        assert!(refused, "refused sample accepted ({}): {params}", s["why"]);
    }
}

/// The provider's side (`provider-methods.schema.json`): the methods are the
/// ones the schema defines, and each definition's samples decode as the
/// schema says, unchanged.
#[test]
fn the_provider_methods_and_samples_agree() {
    use mitzo_client_transport::provider::{ProviderAck, ProviderMessage, ProviderRequest};
    use mitzo_client_transport::wire::method;

    let s = schema("provider-methods.schema.json");
    let defined: BTreeSet<&str> = defs(&s).keys().map(String::as_str).collect();
    let result = format!("{}.params", method::PROVIDER_RESULT);
    let query_answer = format!("{}.params", method::PROVIDER_QUERY_ANSWER);
    assert_eq!(
        defined,
        BTreeSet::from([
            method::PROVIDER_INVOKE,
            method::PROVIDER_CANCEL,
            method::PROVIDER_QUERY,
            result.as_str(),
            query_answer.as_str(),
            "result",
        ])
    );

    // The params as the wire reads them and writes them again, or why they
    // are refused.
    let read = |def: &str, params: Value| -> Result<Value, String> {
        if def == "result" {
            let ack: ProviderAck = serde_json::from_value(params).map_err(|e| e.to_string())?;
            return Ok(json!(ack));
        }
        if let Some(m) = def.strip_suffix(".params") {
            return match ProviderMessage::decode(m, params).expect("a provider's request") {
                ProviderMessage::Result(r) => Ok(json!(r)),
                ProviderMessage::QueryAnswer(a) => Ok(json!(a)),
                ProviderMessage::Invalid { detail, .. } => Err(detail.to_owned()),
            };
        }
        let r = ProviderRequest::decode(def, params).expect("a kernel's notification")?;
        let line = r.notification();
        assert_eq!(line["method"], json!(def));
        Ok(line["params"].clone())
    };
    let samples = schema("examples/provider.json");
    let mut seen = BTreeSet::new();
    for x in samples["valid"].as_array().unwrap() {
        let def = x["def"].as_str().unwrap();
        let got = read(def, x["params"].clone())
            .unwrap_or_else(|e| panic!("accepted sample refused: {e}: {x}"));
        assert_eq!(got, x["params"], "round trip");
        seen.insert(def);
    }
    assert_eq!(seen, defined, "a sample of every definition");
    let invalid = samples["invalid"].as_array().unwrap();
    assert!(!invalid.is_empty());
    for x in invalid {
        let r = read(x["def"].as_str().unwrap(), x["params"].clone());
        assert!(r.is_err(), "refused sample accepted: {x}");
    }
}

/// The current-state reads (`state-methods.schema.json`, revision 21
/// section 3.12): the methods, every view's members and every closed list
/// agree with the wire's types.
#[test]
fn state_methods_and_views_agree() {
    use mitzo_client_events::{CredentialRef, Cursor, Name, Position};
    use mitzo_client_transport::state::{
        AccountFileReason, AccountStateName, AccountView, AccountsListResult, AddedBy,
        CapabilitiesView, GrantAllView, InstallationStateResult, InstallationView, ManifestView,
        ManifestsListResult, PendingStart, PendingView, PowerSource, PowerView, SessionStateName,
        SessionStateResult, SessionView, SessionsListResult, TurnStateName, TurnView, method,
    };
    let s = schema("state-methods.schema.json");
    let d = defs(&s);
    let defined: BTreeSet<String> = d.keys().cloned().collect();
    for m in method::ALL {
        assert!(defined.contains(&format!("{m}.result")), "{m} result");
    }
    for m in ["session.state", "sessions.list"] {
        assert!(defined.contains(&format!("{m}.params")), "{m} params");
    }

    let name = Name::new("seat").unwrap();
    let view = SessionView {
        session: SessionId(3),
        state: SessionStateName::Unavailable,
        unavailable_reason: Some(serde_json::from_value(json!("not_quiesced")).unwrap()),
        session_revision: 4,
        instance: 2,
        turn: Some(TurnView {
            turn: TurnId(3),
            state: TurnStateName::Running,
        }),
        steer_pending: true,
        policy_revision: 5,
        mode: Mode::Agent,
        budget: 100,
        spent: 7,
        powers: vec![PowerView {
            name: name.clone(),
            deliver: Some(PowerSource::GrantAll),
            restart: Some(PowerSource::Owner),
        }],
        pending: PendingView {
            start: Some(PendingStart {
                kind: StartKind::Fresh,
                set_by: "service:seat".parse().unwrap(),
            }),
            seed_set_by: Some("owner".parse().unwrap()),
            seed: Some("s".into()),
            account: Some("work".into()),
        },
        outcome_unknown: true,
        awaiting_approval: true,
    };
    let v = serde_json::to_value(&view).unwrap();
    let sv = &d["session_view"];
    assert_eq!(keys(&v), keys(&sv["properties"]), "session_view");
    assert_eq!(
        keys(&v["turn"]),
        keys(&sv["properties"]["turn"]["properties"])
    );
    assert_eq!(
        keys(&v["powers"][0]),
        keys(&sv["properties"]["powers"]["items"]["properties"])
    );
    let pending = &sv["properties"]["pending"]["properties"];
    assert_eq!(keys(&v["pending"]), keys(pending));
    assert_eq!(
        keys(&v["pending"]["start"]),
        keys(&pending["start"]["properties"])
    );

    let inst = InstallationView {
        generation: 1,
        epoch: 2,
        self_test_passed: true,
        daily_cap: Some(9),
        day_count: 3,
        reserve_free: 4,
        grants_all: vec![GrantAllView {
            name: name.clone(),
            deliver: true,
            restart: false,
            expires_at: 5,
        }],
    };
    let v = serde_json::to_value(&inst).unwrap();
    let iv = &d["installation_view"];
    assert_eq!(keys(&v), keys(&iv["properties"]), "installation_view");
    assert_eq!(
        keys(&v["grants_all"][0]),
        keys(&iv["properties"]["grants_all"]["items"]["properties"])
    );

    let account = AccountView {
        label: "work".into(),
        kind: Some("anthropic-api-key".into()),
        state: AccountStateName::Expired,
        reason: Some(serde_json::from_value(json!("credential_expired")).unwrap()),
        expiry: Some(6),
        renews: false,
        added_at: Some(5),
        added_by: Some(AddedBy::Mac),
        credential: Some(CredentialRef::None.into()),
    };
    let v = serde_json::to_value(&account).unwrap();
    assert_eq!(
        keys(&v),
        keys(&d["account_view"]["properties"]),
        "account_view"
    );
    // A kernel before revision 26 leaves the credential out; `null` is not
    // the same.
    let mut old = v.clone();
    old.as_object_mut().unwrap().remove("credential");
    let read: AccountView = serde_json::from_value(old).unwrap();
    assert_eq!(read.credential, None);
    let mut null = v.clone();
    null["credential"] = Value::Null;
    assert!(serde_json::from_value::<AccountView>(null).is_err());

    let manifest = ManifestView {
        harness: "claude-code".into(),
        capabilities: CapabilitiesView {
            interrupt_stops_tools: true,
            steering: true,
            resume_across_accounts: false,
        },
        accounts: [(
            "anthropic-api-key".to_owned(),
            ["claude-haiku-5-5".to_owned()].into(),
        )]
        .into(),
    };
    let v = serde_json::to_value(&manifest).unwrap();
    let mv = &d["manifest_view"]["properties"];
    assert_eq!(keys(&v), keys(mv), "manifest_view");
    assert_eq!(
        keys(&v["capabilities"]),
        keys(&mv["capabilities"]["properties"])
    );

    // Closed lists, in schema order.
    let names = |all: Vec<Value>| -> Vec<String> {
        all.iter().map(|x| x.as_str().unwrap().to_owned()).collect()
    };
    use SessionStateName as S;
    let states = [
        S::Opening,
        S::Open,
        S::Stopping,
        S::Quiesced,
        S::Unavailable,
        S::Closed,
        S::Abandoned,
    ];
    assert_eq!(
        names(states.iter().map(|x| json!(x)).collect()),
        enum_of(&sv["properties"]["state"])
    );
    use TurnStateName as T;
    let turns = [T::Waiting, T::Running, T::Cancelling, T::Ended];
    assert_eq!(
        names(turns.iter().map(|x| json!(x)).collect()),
        enum_of(&sv["properties"]["turn"]["properties"]["state"])
    );
    let sources = [
        PowerSource::Opened,
        PowerSource::Owner,
        PowerSource::GrantAll,
    ];
    assert_eq!(
        names(sources.iter().map(|x| json!(x)).collect()),
        enum_of(&d["power_source"])
    );
    use AccountStateName as A;
    let accounts = [
        A::Usable,
        A::Expired,
        A::Refused,
        A::NotEnrolled,
        A::Unreadable,
        A::Unknown,
    ];
    assert_eq!(
        names(accounts.iter().map(|x| json!(x)).collect()),
        enum_of(&d["account_view"]["properties"]["state"])
    );
    use AccountFileReason as F;
    let reasons = [F::ReadFailed, F::Exposed, F::Newer, F::Damaged];
    assert_eq!(
        names(reasons.iter().map(|x| json!(x)).collect()),
        enum_of(&d["account_file_reason"])
    );
    assert_eq!(
        names([AddedBy::Mac, AddedBy::Client].map(|x| json!(x)).to_vec()),
        enum_of(&d["account_view"]["properties"]["added_by"])
    );

    // Each result's members, and a round trip through its typed form.
    let cursor = Cursor::At(Position::new(4, 0));
    let results = [
        (
            "session.state.result",
            serde_json::to_value(SessionStateResult {
                cursor,
                session: view.clone(),
            }),
        ),
        (
            "sessions.list.result",
            serde_json::to_value(SessionsListResult {
                cursor,
                sessions: vec![view],
            }),
        ),
        (
            "installation.state.result",
            serde_json::to_value(InstallationStateResult {
                cursor,
                installation: inst,
            }),
        ),
        (
            "accounts.list.result",
            serde_json::to_value(AccountsListResult {
                cursor,
                accounts: vec![account],
                refreshed: true,
            }),
        ),
        (
            "manifests.list.result",
            serde_json::to_value(ManifestsListResult {
                cursor,
                manifests: vec![manifest],
            }),
        ),
    ];
    for (def, v) in results {
        let v = v.unwrap();
        assert_eq!(keys(&v), keys(&d[def]["properties"]), "{def}");
        assert_eq!(v["cursor"], json!("c1.4.0"), "{def}");
    }
}

/// What `accounts.list` shows of an account (`account_view`; revision 27,
/// `ENROL-unreadable`): its samples are read as the schema says, unchanged,
/// and an answer with a refused one is not read.
#[test]
fn the_account_views_and_samples_agree() {
    use mitzo_client_events::CredentialId;
    use mitzo_client_transport::state::{AccountStateName, AccountsListResult};

    let read = |account: &Value| -> Option<Value> {
        let answer = json!({"cursor": "c1.4.0", "accounts": [account], "refreshed": true});
        let r: AccountsListResult = serde_json::from_value(answer).ok()?;
        Some(json!(r.accounts[0]))
    };
    let id = CredentialId::from_bits(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef).to_string();
    let samples: Value = serde_json::from_str(
        &schema("examples/account-views.json")
            .to_string()
            .replace("$CREDENTIAL", &id),
    )
    .unwrap();
    let state_methods = schema("state-methods.schema.json");
    let view = &defs(&state_methods)["account_view"];
    let mut members = BTreeSet::new();
    let mut states = BTreeSet::new();
    for x in samples["valid"].as_array().unwrap() {
        let account = &x["account"];
        assert_eq!(read(account).as_ref(), Some(account));
        members.extend(keys(account));
        states.insert(account["state"].as_str().unwrap().to_owned());
    }
    assert_eq!(
        members,
        keys(&view["properties"]),
        "samples use every member"
    );
    let all = enum_of(&view["properties"]["state"]);
    assert_eq!(states, all.into_iter().collect(), "and every state");
    for x in samples["invalid"].as_array().unwrap() {
        assert_eq!(read(&x["account"]), None, "refused sample accepted: {x}");
    }
    // A provider's reason and a file's share no word, so each is read as what
    // it is.
    let common = schema("common.schema.json");
    let upstream = enum_of(&defs(&common)["upstream_refusal"]);
    let file = enum_of(&defs(&state_methods)["account_file_reason"]);
    assert!(file.iter().all(|r| !upstream.contains(r)));
    for r in file {
        let reason: mitzo_client_transport::state::AccountFileReason =
            serde_json::from_value(json!(r)).unwrap();
        assert!(matches!(
            reason.state(),
            AccountStateName::Unreadable | AccountStateName::Unknown
        ));
    }
}

/// The account methods (`account-methods.schema.json`, revisions 24, 26 and 27):
/// every closed list and bound is the wire's, and each definition's samples
/// decode as the schema says, unchanged.
#[test]
fn the_account_methods_and_samples_agree() {
    use mitzo_client_events::CredentialId;
    use mitzo_client_transport::account::{
        ACCOUNT_LABEL_MAX, ADD_KEY, AddKeyParams, AddKeyRefusal, AddKeyRefusalCode as C,
        AddKeyResult, ApiKeyKind, ChangeKeyRefusal, ChangeKeyRefusalCode as H, ChangeMember,
        MODELS_MAX, Member, REMOVE_KEY, REPLACE_KEY, RemoveKeyParams, RemoveKeyResult,
        ReplaceKeyParams, ReplaceKeyResult, VALUE_MAX,
    };

    let s = schema("account-methods.schema.json");
    let d = defs(&s);
    let params = format!("{ADD_KEY}.params");
    let result = format!("{ADD_KEY}.result");
    let replace = format!("{REPLACE_KEY}.params");
    let replaced = format!("{REPLACE_KEY}.result");
    let remove = format!("{REMOVE_KEY}.params");
    let removed = format!("{REMOVE_KEY}.result");
    assert_eq!(
        d.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "account_label",
            "api_key_kind",
            params.as_str(),
            result.as_str(),
            replace.as_str(),
            replaced.as_str(),
            remove.as_str(),
            removed.as_str(),
            "refusal",
            "change_refusal",
        ])
    );
    let names = |all: Vec<Value>| -> Vec<String> {
        all.iter().map(|x| x.as_str().unwrap().to_owned()).collect()
    };
    let kinds: Vec<String> = ApiKeyKind::ALL.iter().map(|k| k.as_str().into()).collect();
    assert_eq!(kinds, enum_of(&d["api_key_kind"]));
    assert_eq!(kinds, names(ApiKeyKind::ALL.map(|k| json!(k)).to_vec()));
    let refusal = &d["refusal"]["properties"];
    assert_eq!(
        names(
            [
                C::Invalid,
                C::Forbidden,
                C::LabelInUse,
                C::StoreFailed,
                C::StoreUnknown
            ]
            .map(|x| json!(x))
            .to_vec()
        ),
        enum_of(&refusal["code"])
    );
    assert_eq!(
        names(
            [Member::Label, Member::Kind, Member::Models, Member::Value]
                .map(|x| json!(x))
                .to_vec()
        ),
        enum_of(&refusal["member"])
    );
    let refusal = &d["change_refusal"]["properties"];
    assert_eq!(
        names(
            [
                H::Invalid,
                H::Forbidden,
                H::AccountMissing,
                H::KindNotChangeable,
                H::Stale,
                H::StoreFailed,
                H::StoreUnknown
            ]
            .map(|x| json!(x))
            .to_vec()
        ),
        enum_of(&refusal["code"])
    );
    assert_eq!(
        names(
            [
                ChangeMember::Label,
                ChangeMember::Credential,
                ChangeMember::Models,
                ChangeMember::Value
            ]
            .map(|x| json!(x))
            .to_vec()
        ),
        enum_of(&refusal["member"])
    );
    for m in [&params, &replace] {
        let p = &d[m]["properties"];
        assert_eq!(p["value"]["maxLength"], json!(VALUE_MAX), "{m}");
        assert_eq!(p["models"]["maxItems"], json!(MODELS_MAX), "{m}");
    }
    let decode = |label: usize, models: usize, value: usize| {
        let models: Vec<String> = (0..models).map(|n| format!("m{n}")).collect();
        let added = AddKeyParams::decode(json!({
            "label": "x".repeat(label), "kind": "openai-api-key",
            "models": models, "value": "x".repeat(value),
        }))
        .is_ok();
        let replaced = ReplaceKeyParams::decode(json!({
            "label": "x".repeat(label), "credential": "none",
            "models": models, "value": "x".repeat(value),
        }))
        .is_ok();
        assert_eq!(added, replaced, "the same bounds");
        added
    };
    assert!(decode(ACCOUNT_LABEL_MAX, MODELS_MAX, VALUE_MAX));
    assert!(!decode(ACCOUNT_LABEL_MAX + 1, 1, 1));
    assert!(!decode(1, MODELS_MAX + 1, 1));
    assert!(!decode(1, 1, VALUE_MAX + 1));

    // The params as the wire reads and writes them again, or `None`.
    let read = |def: &str, v: Value| -> Option<Value> {
        if def == params {
            AddKeyParams::decode(v).ok().map(|p| json!(p))
        } else if def == result {
            serde_json::from_value::<AddKeyResult>(v)
                .ok()
                .map(|r| json!(r))
        } else if def == replace {
            ReplaceKeyParams::decode(v).ok().map(|p| json!(p))
        } else if def == replaced {
            serde_json::from_value::<ReplaceKeyResult>(v)
                .ok()
                .map(|r| json!(r))
        } else if def == remove {
            RemoveKeyParams::decode(v).ok().map(|p| json!(p))
        } else if def == removed {
            serde_json::from_value::<RemoveKeyResult>(v)
                .ok()
                .map(|r| json!(r))
        } else if def == "change_refusal" {
            serde_json::from_value::<ChangeKeyRefusal>(v)
                .ok()
                .filter(ChangeKeyRefusal::check)
                .map(|r| json!(r))
        } else {
            serde_json::from_value::<AddKeyRefusal>(v)
                .ok()
                .filter(AddKeyRefusal::check)
                .map(|r| json!(r))
        }
    };
    // The samples write $CREDENTIAL for an identifier (see their "about").
    let id = CredentialId::from_bits(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef).to_string();
    let samples: Value = serde_json::from_str(
        &schema("examples/accounts.json")
            .to_string()
            .replace("$CREDENTIAL", &id),
    )
    .unwrap();
    let mut seen = BTreeSet::new();
    let mut members = BTreeSet::new();
    for x in samples["valid"].as_array().unwrap() {
        let def = x["def"].as_str().unwrap();
        assert_eq!(read(def, x["params"].clone()).as_ref(), Some(&x["params"]));
        seen.insert(def);
        members.extend(keys(&x["params"]).into_iter().map(|k| (def, k)));
    }
    assert_eq!(
        seen,
        BTreeSet::from([
            params.as_str(),
            &result,
            &replace,
            &replaced,
            &remove,
            &removed,
            "refusal",
            "change_refusal"
        ])
    );
    for def in seen {
        let shown: BTreeSet<String> = members
            .iter()
            .filter(|(d, _)| *d == def)
            .map(|(_, k)| k.clone())
            .collect();
        assert_eq!(
            shown,
            keys(&d[def]["properties"]),
            "samples use all of {def}"
        );
    }
    let invalid = samples["invalid"].as_array().unwrap();
    assert!(!invalid.is_empty());
    for x in invalid {
        let r = read(x["def"].as_str().unwrap(), x["params"].clone());
        assert!(r.is_none(), "refused sample accepted: {x}");
    }
}
