//! The kernel's steps as client events: a real kernel on simulated storage
//! with the kernel's fake ports, its steps captured by a recorder and fed
//! through the mapper.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use mitzo_claude_driver::{Diagnostic, Driver, DriverConfig, InstanceIo, KernelGone, KernelSink};
use mitzo_client_events::event::{DispatchTarget, Locality, StartKind, WriteClass as WireClass};
use mitzo_client_events::ids::Day;
use mitzo_client_events::{Event, LoggedEvent};
use mitzo_harness::LaunchPlan;
use mitzo_journal::FailStop;
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport, Recorder};
use mitzo_kernel::ids::{
    CommandId, Epoch, InstanceNo, OwnerId, PolicyRevision, Position, ProviderName, SessionId,
    SessionRevision, ToolName, TurnId,
};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::network::{
    AppId, CheckRecord, ConfiguredRepository, DEFAULT_PROTECTED_REF, InstallationId, NetworkConfig,
    NetworkProfile, Permission, Renewal, RepositoryId,
};
use mitzo_kernel::op::{CancelCause, ConnectionId, EffectClass, OpId, OpKind, UnknownReason};
use mitzo_kernel::policy::{Mark, ToolSpec};
use mitzo_kernel::ports::{
    Account, Capabilities, ContainOutcome, HarnessEvent, Manifest, ProviderMsg,
};
use mitzo_kernel::record::{
    Admitted, ContentKind, Digest, LaunchParams, Mode, Receipt, Record, SessionConfig, Step,
    UnavailableReason, Unit,
};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Answer, Caller, Config, Kernel, Ports, Refusal};
use mitzo_kerneld::events::{MapError, MapFailure, Mapper, NOT_PUBLISHED};
use mitzo_relay_control::write::{
    BoundBody, BoundCommand, BoundTarget, Hold, HoldAnswer, NO_OBJECT, ShownText, WireBinding,
    WriteClass,
};
use serde_json::{Value, json};

const OWNER: &str = "owner";
const PROVIDER: &str = "mitzo";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "acct-a";
const ACCOUNT_KIND: &str = "anthropic-api";
const MODEL: &str = "model-a";
const APP_LABEL: &str = "github-app";

fn tools() -> BTreeMap<ToolName, ToolSpec> {
    BTreeMap::from([
        (ToolName::new("Bash"), ToolSpec::NativeShell),
        (ToolName::new("Read"), ToolSpec::NativeRead),
        (ToolName::new("Task"), ToolSpec::NativeSubagentStart),
        (
            ToolName::new("publish"),
            ToolSpec::MitzoEffectful {
                provider: ProviderName::new(PROVIDER),
                mark: Mark::AlwaysAsks,
            },
        ),
    ])
}

fn manifests(steering: bool) -> BTreeMap<String, Manifest> {
    BTreeMap::from([(
        HARNESS.to_owned(),
        Manifest::new(
            Digest::of(b"manifest"),
            BTreeMap::from([(ACCOUNT_KIND.to_owned(), BTreeSet::from([MODEL.to_owned()]))]),
            Capabilities {
                interrupt_stops_tools: true,
                steering,
                resume_across_accounts: false,
            },
            tools(),
            60_000,
        ),
    )])
}

fn config(steering: bool) -> Config {
    Config {
        owner: OwnerId::new(OWNER),
        capacity: 4 << 20,
        reserve: ReserveConfig::default(),
        network: None,
        manifests: manifests(steering),
        accounts: BTreeSet::from([ACCOUNT.to_owned()]),
        services: BTreeMap::new(),
        max_id_draws: 4,
        max_served_names: 4,
        max_grant_all_ms: 3_600_000,
        launch_deadline_ms: 10_000,
        providers: BTreeSet::from([ProviderName::new(PROVIDER)]),
        provider_deadline_ms: 5_000,
        native_deadline_ms: 10_000,
        cancel_deadline_ms: 3_000,
        approval_expiry_ms: 60_000,
        approval_expiry_by_tool: Default::default(),
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 2_000,
        budget_interval: 4,
        utc_offset_minutes: 0,
        writes: Default::default(),
    }
}

/// The reserve configuration as `Kernel::start` uses it.
fn reserve(cfg: &Config) -> ReserveConfig {
    let mut reserve = cfg.reserve;
    reserve.step_framing = Step::framing(&cfg.owner);
    reserve
}

/// A kernel, its recorded steps, and a mapper fed every one of them.
struct Rig {
    kernel: Kernel<SimStorage>,
    recorder: Recorder,
    mapper: Mapper,
    /// Steps already mapped.
    seen: usize,
    /// Every event so far.
    events: Vec<LoggedEvent>,
    now: u64,
    next_id: u64,
}

impl Rig {
    fn new(steering: bool) -> Self {
        Self::with(config(steering))
    }

    fn with(cfg: Config) -> Self {
        // No manifests: every value these tests map is one the kernel
        // records (an operation's class, its arguments' digest, an input's
        // digest). Only a restart that names no start kind reads them.
        let mapper = Mapper::new(cfg.owner.clone(), reserve(&cfg), BTreeMap::new());
        let recorder = Recorder::default();
        let (backend, handle) = FakeBackend::new();
        handle.script(|sc| {
            sc.accounts = BTreeMap::from([
                (ACCOUNT.to_owned(), Account::usable(ACCOUNT_KIND)),
                (APP_LABEL.to_owned(), Account::usable("github-app")),
            ]);
        });
        let (transport, _transport) = FakeTransport::new();
        let (kernel, _report) = Kernel::start(
            SimStorage::new(),
            DataDirLock::simulated(),
            FailStop::isolated(),
            cfg,
            Ports {
                backend: Box::new(backend),
                observer: Box::new(recorder.clone()),
                transport: Box::new(transport),
                random: Box::new(FakeRandom::default()),
                custodian: Box::new(handle.custodian()),
            },
            1_000,
        )
        .expect("starts");
        let mut rig = Self {
            kernel,
            recorder,
            mapper,
            seen: 0,
            events: Vec::new(),
            now: 2_000,
            next_id: 0,
        };
        rig.drain();
        rig
    }

    /// Map every step not yet mapped. Checks (d) after each kernel input:
    /// the mapper's revision of every session is the kernel's.
    fn drain(&mut self) -> Vec<LoggedEvent> {
        let steps = self.recorder.steps();
        let mut out = Vec::new();
        for (position, step) in &steps[self.seen..] {
            let events = self.mapper.map(*position, step).expect("maps");
            for e in &events {
                assert_eq!(e.position.seq, position.0, "{e:?}");
                assert_eq!(e.epoch, step.epoch.0);
                assert_eq!(e.at, step.at);
                e.check().expect("a valid envelope");
            }
            out.extend(events);
        }
        self.seen = steps.len();
        let kernel = &self.kernel.state().sessions;
        assert_eq!(
            kernel.keys().collect::<Vec<_>>(),
            self.mapper.state().sessions.keys().collect::<Vec<_>>()
        );
        for (id, s) in kernel {
            assert_eq!(
                self.mapper.state().sessions[id].revision,
                s.revision,
                "session {id}"
            );
        }
        self.events.extend(out.iter().cloned());
        out
    }

    fn send(&mut self, command: Value) -> (Result<Answer, Refusal>, String, Vec<LoggedEvent>) {
        self.next_id += 1;
        let id = format!("cmd-{}", self.next_id);
        let raw = serde_json::to_vec(&json!({
            "id": id,
            "owner": OWNER,
            "generation": self.kernel.generation(),
            "command": command,
        }))
        .expect("encodes");
        let answer = self.kernel.command(&Caller::Owner, &raw, self.now);
        let events = self.drain();
        (answer, id, events)
    }

    fn admitted(&mut self, command: Value) -> (Receipt, String, Vec<LoggedEvent>) {
        match self.send(command) {
            (Ok(Answer::Admitted(r)), id, events) => (r, id, events),
            (other, ..) => panic!("expected admitted, got {other:?}"),
        }
    }

    /// Every record the kernel has written, in order.
    fn records(&self) -> Vec<Record> {
        self.recorder
            .steps()
            .into_iter()
            .flat_map(|(_, st)| st.records)
            .collect()
    }

    fn rev(&self, s: SessionId) -> u64 {
        self.kernel.state().sessions[&s].revision.0
    }

    fn harness(&mut self, s: SessionId, e: HarnessEvent) -> Vec<LoggedEvent> {
        let i = self.kernel.state().sessions[&s].instance;
        self.kernel.harness(s, i, e, self.now).expect("harness");
        self.drain()
    }

    fn quiesced(&mut self, s: SessionId) -> Vec<LoggedEvent> {
        let i = self.kernel.state().sessions[&s].instance;
        self.kernel
            .containment_returned(s, i, ContainOutcome::Quiesced, self.now)
            .expect("contained");
        self.drain()
    }

    fn open(&mut self) -> (SessionId, Receipt, String, Vec<LoggedEvent>) {
        let cfg = SessionConfig {
            harness: HARNESS.to_owned(),
            account: ACCOUNT.to_owned(),
            model: MODEL.to_owned(),
            instructions: Digest::of(b"instructions"),
            mode: Mode::Auto,
            overrides: BTreeSet::new(),
            budget: 1000,
            grant_expiry: None,
            write_roots: BTreeSet::new(),
        };
        let (r, id, events) = self.admitted(json!({"method": "session.open", "config": cfg}));
        match r.admitted {
            Admitted::Opened { session } => (session, r, id, events),
            other => panic!("open: {other:?}"),
        }
    }
}

/// Each event as `(cursor, type, session, session_revision)`.
fn summary(events: &[LoggedEvent]) -> Vec<(String, &'static str, Option<String>, Option<u64>)> {
    events
        .iter()
        .map(|e| {
            (
                e.position.to_string(),
                e.event.type_name(),
                e.session.as_ref().map(|s| s.as_str().to_owned()),
                e.session_revision,
            )
        })
        .collect()
}

fn row(
    cursor: &str,
    ty: &'static str,
    rev: Option<u64>,
) -> (String, &'static str, Option<String>, Option<u64>) {
    (cursor.to_owned(), ty, rev.map(|_| "1".to_owned()), rev)
}

fn wire_turn(t: TurnId) -> String {
    format!("{:032x}", t.0)
}

/// A kernel digest in the client's form.
fn wire(d: Digest) -> String {
    let hex = serde_json::to_value(d).expect("encodes");
    format!("sha256:{}", hex.as_str().expect("hex"))
}

fn wire_digest(text: &str) -> String {
    wire(Digest::of(text.as_bytes()))
}

/// (a) and (d): a session opened, launched on the fake backend, given a
/// turn with output and a native tool call, and closed.
#[test]
fn a_session_opened_launched_and_closed() {
    let mut rig = Rig::new(false);
    let (s, _, _, _) = rig.open();
    rig.harness(s, HarnessEvent::Ready);
    let rev = rig.rev(s);
    rig.admitted(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "hello"}));
    let t = rig.kernel.state().sessions[&s].turn.expect("a turn");
    rig.harness(
        s,
        HarnessEvent::Content {
            kind: ContentKind::Output,
            text: "hi".into(),
        },
    );
    // `Read` is native and not held. The kernel records its class, by the
    // manifest in force; the mapper has no manifest to read it from.
    rig.harness(
        s,
        HarnessEvent::Hook {
            tool_call: "c1".into(),
            tool: ToolName::new("Read"),
            args: json!({"file_path": "x"}),
        },
    );
    rig.harness(
        s,
        HarnessEvent::ToolResult {
            tool_call: "c1".into(),
            is_error: false,
            content: "data".into(),
        },
    );
    rig.harness(
        s,
        HarnessEvent::TurnResult {
            input: t,
            is_error: false,
        },
    );
    let rev = rig.rev(s);
    rig.admitted(json!({"method": "session.close", "session": s, "expect": rev}));
    rig.quiesced(s);
    assert_eq!(
        summary(&rig.events),
        vec![
            row("c1.0.0", "kernel.started", None),
            row("c1.1.0", "kernel.self_test", None),
            // c1.2.0 is the open's `command.admitted`.
            row("c1.2.1", "session.opening", Some(1)),
            // The launch's credential, durable before the block is passed
            // (revision 21, section 4.3). It does not move the revision.
            row("c1.3.0", "relay.credential_issued", Some(1)),
            row("c1.4.0", "session.open", Some(2)),
            // c1.5.2 is the prompt's `content.input`, in turn.started.
            row("c1.5.1", "turn.started", Some(3)),
            row("c1.6.0", "turn.content", Some(3)),
            row("c1.7.0", "op.proposed", Some(3)),
            row("c1.8.0", "op.dispatching", Some(3)),
            row("c1.9.0", "op.completed", Some(3)),
            row("c1.10.0", "turn.ended", Some(4)),
            row("c1.11.1", "session.close_requested", Some(5)),
            row("c1.11.2", "session.stopping", Some(5)),
            row("c1.12.0", "session.quiesced", Some(6)),
            row("c1.13.0", "session.cleaned_up", Some(6)),
            row("c1.14.0", "session.closed", Some(7)),
        ]
    );
    let data = |i: usize| serde_json::to_value(&rig.events[i]).expect("encodes")["data"].clone();
    // The manifest's digest is the kernel's, prefixed; the launch digest is
    // the one the kernel recorded on `session.opening`, never the
    // parameters themselves.
    let session = &rig.kernel.state().sessions[&s];
    let launch = session.launch.digest();
    assert_eq!(
        data(2),
        json!({
            "instance": 1, "backend": "fake",
            "manifest_digest": wire(session.manifest),
            "launch_digest": wire(launch),
            "instructions_digest": wire(Digest::of(b"instructions")),
            "mode": "auto", "overrides": [], "opened_by": "owner", "start_kind": "fresh",
        })
    );
    // The credential is named by its label and kind, never its value.
    assert_eq!(
        data(3),
        json!({"label": ACCOUNT, "kind": ACCOUNT_KIND, "profile": "model", "reenrolment": false,
            "credential": "none"})
    );
    // The digests and the class are the ones the kernel recorded.
    let records = rig.records();
    let input = records
        .iter()
        .find_map(|r| match r {
            Record::TurnStarted { digest, .. } => Some(*digest),
            _ => None,
        })
        .expect("turn.started");
    assert_eq!(wire(input), wire_digest("hello"));
    let (args_digest, class) = records
        .iter()
        .find_map(|r| match r {
            Record::OpProposed {
                args_digest, class, ..
            } => Some((*args_digest, *class)),
            _ => None,
        })
        .expect("op.proposed");
    assert_eq!(class, EffectClass::ReadOnly);
    assert_eq!(wire(args_digest), wire_digest(r#"{"file_path":"x"}"#));
    assert_eq!(
        data(5),
        json!({"turn": wire_turn(t), "origin": "owner", "input_digest": wire(input),
               "content": {"prompt": "hello"}})
    );
    assert_eq!(
        data(6),
        json!({"turn": wire_turn(t), "kind": "assistant", "content": {"body": "hi"}})
    );
    assert_eq!(
        data(7),
        json!({"op": "g1.1", "turn": wire_turn(t), "instance": 1, "tool_call_id": "c1",
               "tool": "Read", "kind": "native", "class": "read_only", "policy_revision": 1,
               "arguments_digest": wire(args_digest),
               "content": {"arguments": {"file_path": "x"}}})
    );
    assert_eq!(
        data(8),
        json!({"op": "g1.1", "policy_revision": 1, "target": {"instance": 1}})
    );
    assert_eq!(data(9)["content"], json!({"result": "data"}));
    assert_eq!(data(9)["result"]["length"], 4);
    assert_eq!(
        data(10),
        json!({"turn": wire_turn(t), "reason": "completed"})
    );
    assert_eq!(data(12), json!({"cause": "close"}));
}

/// (b): every event serializes, its `session` is the session's number in
/// decimal, and it reads back as the same event.
#[test]
fn every_event_serializes_with_a_decimal_session() {
    let mut rig = Rig::new(true);
    let (a, _, _, _) = rig.open();
    let (b, _, _, _) = rig.open();
    assert_eq!((a, b), (SessionId(1), SessionId(2)));
    rig.harness(b, HarnessEvent::Ready);
    let rev = rig.rev(b);
    rig.admitted(json!({"method": "turn.submit", "session": b, "expect": rev, "prompt": "x"}));
    assert!(!rig.events.is_empty());
    for e in &rig.events {
        let v = serde_json::to_value(e).expect("encodes");
        match e.event.scope() {
            mitzo_client_events::Scope::Session => {
                let s = v["session"].as_str().expect("a string");
                let n: u64 = s.parse().expect("decimal");
                assert_eq!(n.to_string(), s, "canonical decimal");
                assert!(rig.kernel.state().sessions.contains_key(&SessionId(n)));
                assert!(v["session_revision"].is_u64());
            }
            mitzo_client_events::Scope::Installation => {
                assert!(v.get("session").is_none() && v.get("session_revision").is_none());
            }
        }
        let back: LoggedEvent = serde_json::from_value(v).expect("decodes");
        assert_eq!(&back, e);
    }
    let sessions: BTreeSet<String> = rig
        .events
        .iter()
        .filter_map(|e| e.session.as_ref().map(|s| s.as_str().to_owned()))
        .collect();
    assert_eq!(sessions, BTreeSet::from(["1".to_owned(), "2".to_owned()]));
}

/// Revision 21 (section 3.5): the owner's grants on `session.open` are
/// recorded in `session.opening` and reach clients as `session.served`, one
/// for each name, after the step's own events at indices past its last
/// record. `session.opening` itself is unchanged, so no other cursor moves.
#[test]
fn grants_on_an_open_are_session_served_after_the_opening() {
    let mut rig = Rig::new(false);
    let cfg = SessionConfig {
        harness: HARNESS.to_owned(),
        account: ACCOUNT.to_owned(),
        model: MODEL.to_owned(),
        instructions: Digest::of(b"instructions"),
        mode: Mode::Auto,
        overrides: BTreeSet::new(),
        budget: 1000,
        grant_expiry: None,
        write_roots: BTreeSet::new(),
    };
    let (r, _, ev) = rig.admitted(json!({"method": "session.open", "config": cfg,
        "serves": [{"name": PROVIDER, "deliver": true, "restart": false}]}));
    let Admitted::Opened { session } = r.admitted else {
        panic!("open: {r:?}")
    };
    let types: Vec<&str> = ev.iter().map(|e| e.event.type_name()).collect();
    assert_eq!(
        types.iter().filter(|t| **t == "session.served").count(),
        1,
        "{types:?}"
    );
    let opening = ev
        .iter()
        .find(|e| e.event.type_name() == "session.opening")
        .expect("an opening");
    assert!(
        serde_json::to_value(opening).unwrap()["data"]
            .get("serves")
            .is_none(),
        "session.opening carries no grants"
    );
    let served = ev
        .iter()
        .find(|e| e.event.type_name() == "session.served")
        .unwrap();
    // In the opening's step, after every event of its records.
    let seq = opening.position.seq;
    let records = rig
        .recorder
        .steps()
        .into_iter()
        .find(|(p, _)| p.0 == seq)
        .expect("the opening's step")
        .1
        .records
        .len();
    assert_eq!(served.position.seq, seq);
    assert!(
        served.position.index as usize >= records,
        "{} is past the step's {records} records",
        served.position
    );
    assert_eq!(
        served.session.as_ref().map(|s| s.as_str().to_owned()),
        Some(session.0.to_string())
    );
    served.check().expect("a valid envelope");
    assert_eq!(
        serde_json::to_value(served).unwrap()["data"],
        json!({"name": PROVIDER, "deliver": true, "restart": false})
    );
    // Cursors increase through the step.
    assert!(ev.windows(2).all(|w| w[0].position < w[1].position));
}

/// Revision 21 (section 3.5): the owner's `session.serve` is the client's
/// `session.served`, with the name and both grants as recorded.
#[test]
fn a_serve_grant_is_session_served() {
    let mut rig = Rig::new(false);
    let (s, _, _, _) = rig.open();
    let (_, _, ev) = rig.admitted(json!({"method": "session.serve", "session": s,
        "name": PROVIDER, "deliver": true, "restart": false}));
    assert_eq!(
        summary(&ev).iter().map(|r| r.1).collect::<Vec<_>>(),
        vec!["session.served"]
    );
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"],
        json!({"name": PROVIDER, "deliver": true, "restart": false})
    );
}

/// Revision 21 (section 3.5): an all-sessions grant is
/// `service.grant_all_started`, an installation event with no session, and
/// its end is `service.grant_all_ended` with the cause.
#[test]
fn an_all_sessions_grant_is_two_installation_events() {
    let mut rig = Rig::new(false);
    let exp = rig.now + 60_000;
    let (_, _, ev) = rig.admitted(json!({"method": "service.grant_all", "name": PROVIDER,
        "deliver": true, "restart": false, "expires_at": exp}));
    assert_eq!(
        summary(&ev)
            .iter()
            .map(|r| (r.1, r.2.clone()))
            .collect::<Vec<_>>(),
        vec![("service.grant_all_started", None)]
    );
    ev[0].check().expect("a valid envelope");
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"],
        json!({"name": PROVIDER, "deliver": true, "restart": false, "expires_at": exp})
    );
    // A new grant for the name replaces it in one step: ended, then started.
    let (_, _, ev) = rig.admitted(json!({"method": "service.grant_all", "name": PROVIDER,
        "deliver": true, "restart": true, "expires_at": exp}));
    assert_eq!(
        summary(&ev).iter().map(|r| r.1).collect::<Vec<_>>(),
        vec!["service.grant_all_ended", "service.grant_all_started"]
    );
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"],
        json!({"name": PROVIDER, "cause": "replaced"})
    );
    let (_, _, ev) = rig.admitted(json!({"method": "service.revoke_all", "name": PROVIDER}));
    assert_eq!(
        summary(&ev).iter().map(|r| r.1).collect::<Vec<_>>(),
        vec!["service.grant_all_ended"]
    );
    ev[0].check().expect("a valid envelope");
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"],
        json!({"name": PROVIDER, "cause": "revoked"})
    );
}

/// (c): rule `EV-command-id`: every event of a command's step carries the
/// command's ID, and a command's events are those of its receipt's step.
/// A step no command caused (a harness report) carries none.
#[test]
fn a_commands_events_are_those_of_its_receipts_step() {
    let mut rig = Rig::new(false);
    let (s, receipt, id, events) = rig.open();
    assert_eq!(receipt.command, CommandId::new(id.clone()));
    assert_eq!(summary(&events)[0].1, "session.opening");
    // The open also writes the launch's credential, as a step of its own
    // after the receipt's (revision 21, section 4.3).
    let (events, launch): (Vec<_>, Vec<_>) = events
        .into_iter()
        .partition(|e| e.position.seq == receipt.at.0);
    assert_eq!(summary(&launch)[0].1, "relay.credential_issued");
    assert!(launch.iter().all(|e| e.position.seq > receipt.at.0));
    for e in &events {
        assert_eq!(e.position.seq, receipt.at.0);
        assert_eq!(e.command_id.as_ref().map(|c| c.as_str()), Some(id.as_str()));
        let wire = serde_json::to_value(e).expect("encodes");
        assert_eq!(wire["command_id"], json!(id));
    }
    let steps = rig.recorder.steps();
    let (_, step) = steps
        .iter()
        .find(|(p, _)| *p == receipt.at)
        .expect("the receipt's step");
    assert_eq!(step.command, Some(CommandId::new(id)));
    let ready = rig.harness(s, HarnessEvent::Ready);
    assert!(!ready.is_empty());
    assert!(ready.iter().all(|e| e.command_id.is_none()), "{ready:?}");
    let rev = rig.rev(s);
    let (r, _, events) =
        rig.admitted(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "p"}));
    assert_eq!(
        events
            .iter()
            .map(|e| e.position.seq)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([r.at.0])
    );
}

/// A restart with a seed, a submit to the quiesced session, a steer that
/// becomes the next turn, and an approval: content is joined to the events
/// that carry it.
#[test]
fn seeds_prompts_steers_and_approvals_are_joined_to_their_events() {
    let mut rig = Rig::new(true);
    let (s, _, _, _) = rig.open();
    rig.harness(s, HarnessEvent::Ready);
    let rev = rig.rev(s);
    let (_, _, ev) = rig.admitted(json!({"method": "session.restart", "session": s,
        "expect": rev, "start": "fresh", "seed": "be brief"}));
    // c1.5.0 is the receipt, c1.5.1 the seed's `content.seed`.
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.5.2", "session.restart_requested", Some(3)),
            row("c1.5.3", "session.stopping", Some(3)),
        ]
    );
    assert!(matches!(
        &ev[0].event,
        Event::SessionRestartRequested(d) if d.start_kind == StartKind::Fresh
    ));
    rig.quiesced(s);
    let rev = rig.rev(s);
    let (_, _, ev) =
        rig.admitted(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "go"}));
    let t = rig.kernel.state().sessions[&s].turn.expect("a turn");
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.8.1", "session.opening", Some(6)),
            row("c1.8.2", "turn.waiting", Some(6)),
            // The new instance's credential, before its launch.
            row("c1.9.0", "relay.credential_issued", Some(6)),
        ]
    );
    let input = json!({"turn": wire_turn(t), "origin": "owner", "input_digest": wire_digest("go"),
                       "content": {"prompt": "go", "seed": "be brief"}});
    assert_eq!(serde_json::to_value(&ev[1]).unwrap()["data"], input);
    assert!(matches!(
        &ev[0].event,
        Event::SessionOpening(d) if d.instance == 2 && d.start_kind == StartKind::Fresh
    ));
    // Row S2: the waiting turn starts, with the prompt of an earlier step.
    let ev = rig.harness(s, HarnessEvent::Ready);
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.10.0", "session.open", Some(7)),
            row("c1.10.1", "turn.started", Some(7)),
        ]
    );
    assert_eq!(serde_json::to_value(&ev[1]).unwrap()["data"], input);
    // Row T9: a steer, its text in `turn.steer`.
    let i = rig.kernel.state().sessions[&s].instance;
    let (_, _, ev) = rig.admitted(json!({"method": "turn.steer", "session": s, "turn": t,
        "instance": i, "text": "also this"}));
    let st = *rig.kernel.state().steers.keys().next().expect("a steer");
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.11.1", "turn.steer", Some(7)),
            row("c1.12.0", "steer.written", Some(7)),
        ]
    );
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"],
        json!({"steer": wire_turn(st), "turn": wire_turn(t), "origin": "owner",
               "content_digest": wire_digest("also this"), "content": {"text": "also this"}})
    );
    assert_eq!(
        serde_json::to_value(&ev[1]).unwrap()["data"],
        json!({"steer": wire_turn(st), "turn": wire_turn(t)})
    );
    // Row T10: the queued steer becomes the next turn.
    rig.harness(s, HarnessEvent::InputQueued { input: st });
    let ev = rig.harness(
        s,
        HarnessEvent::TurnResult {
            input: t,
            is_error: false,
        },
    );
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.13.0", "turn.ended", Some(9)),
            row("c1.13.1", "turn.started", Some(9)),
            row("c1.13.2", "steer.became_turn", Some(9)),
        ]
    );
    assert_eq!(
        serde_json::to_value(&ev[1]).unwrap()["data"],
        json!({"turn": wire_turn(st), "origin": "owner", "from_steer": wire_turn(st),
               "input_digest": wire_digest("also this"), "content": {"prompt": "also this"}})
    );
    assert_eq!(
        serde_json::to_value(&ev[2]).unwrap()["data"],
        json!({"steer": wire_turn(st), "turn": wire_turn(t), "new_turn": wire_turn(st)})
    );
    // Rows 3 and 6: a Mitzo tool that always asks, approved.
    rig.kernel
        .provider(
            &ProviderName::new(PROVIDER),
            ConnectionId(1),
            ProviderMsg::Connected,
            rig.now,
        )
        .expect("connected");
    let ev = rig.harness(
        s,
        HarnessEvent::InBand {
            call: "p1".into(),
            tool: ToolName::new("publish"),
            args: json!({"x": 1}),
        },
    );
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.14.0", "op.proposed", Some(9)),
            row("c1.15.0", "op.awaiting_approval", Some(9)),
        ]
    );
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"]["class"],
        "effectful"
    );
    assert_eq!(
        serde_json::to_value(&ev[0]).unwrap()["data"]["kind"],
        "kernel"
    );
    assert_eq!(
        serde_json::to_value(&ev[1]).unwrap()["data"],
        json!({"op": "g1.1", "approval": "1", "expires_at": 62_000, "shown": []})
    );
    let (_, _, ev) = rig.admitted(
        json!({"method": "op.approve", "session": s, "op": {"generation": 1, "n": 1}, "approval": 1}),
    );
    assert_eq!(
        summary(&ev),
        vec![row("c1.16.1", "op.dispatching", Some(9))]
    );
    match &ev[0].event {
        Event::OpDispatching(d) => {
            assert_eq!(d.op.as_str(), "g1.1");
            assert_eq!(d.approval.as_ref().map(|a| a.as_str()), Some("1"));
            assert!(matches!(&d.target, DispatchTarget::Provider(n) if n.as_str() == PROVIDER));
            assert_eq!(d.deadline, Some(rig.now + 5_000));
        }
        other => panic!("{other:?}"),
    }
}

/// The events of one type, as `(session, data)`.
fn of_type(events: &[LoggedEvent], ty: &str) -> Vec<(Option<String>, Value)> {
    events
        .iter()
        .filter(|e| e.event.type_name() == ty)
        .map(|e| {
            (
                e.session.as_ref().map(|s| s.as_str().to_owned()),
                serde_json::to_value(e).expect("encodes")["data"].clone(),
            )
        })
        .collect()
}

/// What the driver reports for the kernel, passed to the test.
struct Reports(mpsc::Sender<HarnessEvent>);

impl KernelSink for Reports {
    fn harness(&self, _: SessionId, _: InstanceNo, e: HarnessEvent) -> Result<(), KernelGone> {
        self.0.send(e).map_err(|_| KernelGone)
    }

    fn transport_ready(&self, _: SessionId) -> Result<(), KernelGone> {
        Ok(())
    }

    fn diagnostic(&self, d: Diagnostic) {
        // The worker says that it ended; anything else shows in the output
        // of a failed test.
        eprintln!("{d:?}");
    }
}

/// The `assistant` lines of a capture of Claude Code.
fn assistant_lines(capture: &str) -> Vec<Value> {
    capture
        .lines()
        .map(|l| serde_json::from_str(l).expect("a line of JSON"))
        .filter(|v: &Value| v["type"] == "assistant")
        .collect()
}

/// What the owner reads is what the model wrote. Claude Code's own
/// `assistant` messages, as captured, go through the driver and the admitted
/// seam, the kernel and the mapper; each `turn.content` body is a message's
/// text, never the API message around it.
#[test]
fn a_claude_code_reply_reaches_the_client_as_its_text() {
    // A message with only a tool call, then a reply; then the message Claude
    // Code makes up itself for a failed model request.
    let mut said = assistant_lines(include_str!(
        "../../claude-protocol/fixtures/2.1.322/hook_allow/stdout.jsonl"
    ));
    assert_eq!(said[0]["message"]["content"][0]["type"], "tool_use");
    said.extend(assistant_lines(include_str!(
        "../../claude-protocol/fixtures/2.1.322/api_error/stdout.jsonl"
    )));
    assert_eq!(said.len(), 3);

    let mut rig = Rig::new(false);
    let (s, _, _, _) = rig.open();
    let (tx, reports) = mpsc::channel();
    let plan = LaunchPlan {
        argv: vec![],
        env: vec![],
        cwd: "/".into(),
        files: vec![],
        tools: vec![],
        in_band: vec![],
        instructions: None,
        resume: None,
    };
    let driver = Driver::new(DriverConfig::new(plan), Arc::new(Reports(tx)));
    let (stdin, to_harness) = std::io::pipe().expect("a pipe");
    let (from_harness, mut stdout) = std::io::pipe().expect("a pipe");
    driver.attach(
        s,
        InstanceNo(1),
        InstanceIo {
            stdin: Box::new(to_harness),
            stdout: Box::new(from_harness),
            pid: None,
        },
    );
    let mut stdin = BufReader::new(stdin);
    let mut line = String::new();
    stdin.read_line(&mut line).expect("initialize");
    let initialize: Value = serde_json::from_str(&line).expect("a line of JSON");
    let ready = json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": initialize["request_id"],
        "response": {"commands": [], "pid": 1, "hook_on_failure_supported": true}}});
    for line in std::iter::once(&ready).chain(&said) {
        writeln!(stdout, "{line}").expect("written");
    }
    drop(stdout);

    let next = || {
        reports
            .recv_timeout(Duration::from_secs(10))
            .expect("a report")
    };
    assert_eq!(next(), HarnessEvent::Ready);
    rig.harness(s, HarnessEvent::Ready);
    let rev = rig.rev(s);
    rig.admitted(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "hello"}));
    loop {
        match next() {
            HarnessEvent::Exited => break,
            e => drop(rig.harness(s, e)),
        }
    }

    let shown: Vec<Value> = of_type(&rig.events, "turn.content")
        .into_iter()
        .map(|(_, data)| json!([data["kind"], data["content"]["body"]]))
        .collect();
    assert_eq!(
        shown,
        [
            json!(["assistant", "stub-tool-done"]),
            json!([
                "assistant",
                "API Error: 400 stub: this request is refused on purpose"
            ]),
        ]
    );
}

/// Rows S6 and S11 with the marker directory the kernel recorded, rows B5,
/// and a rotation (section 3.10): `store.rotated` is an installation event,
/// the carried records are not events, and the mapper's state is the new
/// generation's: the same as that of a mapper that starts from it.
#[test]
fn markers_budgets_and_a_rotation() {
    let mut rig = Rig::new(false);
    let (a, _, _, _) = rig.open();
    let (b, _, _, _) = rig.open();
    rig.harness(a, HarnessEvent::Ready);
    rig.harness(b, HarnessEvent::Ready);
    // Row B5.
    let rev = rig.rev(a);
    let (_, _, ev) = rig
        .admitted(json!({"method": "budget.set_session", "session": a, "expect": rev, "value": 7}));
    assert_eq!(
        of_type(&ev, "budget.session"),
        vec![(Some("1".into()), json!({"value": 7, "unit": "requests"}))]
    );
    let (_, _, ev) = rig.admitted(json!({"method": "budget.set_cap", "value": 50}));
    assert_eq!(
        of_type(&ev, "budget.cap"),
        vec![(None, json!({"value": 50, "unit": "requests"}))]
    );
    // `b` closes cleanly.
    let rev = rig.rev(b);
    rig.admitted(json!({"method": "session.close", "session": b, "expect": rev}));
    rig.quiesced(b);
    // `a`'s containment cannot show it quiesced (row S6), and the owner
    // abandons it (row S11): both name the recorded marker directory.
    let rev = rig.rev(a);
    rig.admitted(json!({"method": "session.close", "session": a, "expect": rev}));
    let i = rig.kernel.state().sessions[&a].instance;
    rig.kernel
        .containment_returned(a, i, ContainOutcome::Unavailable("scan".into()), rig.now)
        .expect("contained");
    let ev = rig.drain();
    let marker_dir = rig
        .records()
        .iter()
        .find_map(|r| match r {
            Record::SessionUnavailable { marker_dir, .. } => marker_dir.clone(),
            _ => None,
        })
        .expect("a recorded marker directory");
    assert_eq!(marker_dir, "markers/1");
    assert_eq!(
        of_type(&ev, "session.unavailable"),
        vec![(
            Some("1".into()),
            json!({"reason": "not_quiesced", "marker_dir": marker_dir})
        )]
    );
    let rev = rig.rev(a);
    let (_, _, ev) =
        rig.admitted(json!({"method": "session.abandon", "session": a, "expect": rev}));
    assert_eq!(
        of_type(&ev, "session.abandoned"),
        vec![(Some("1".into()), json!({"marker_dir": marker_dir}))]
    );

    // The rotation.
    let before = rig.recorder.steps();
    let last = before.last().expect("a step").1.encode();
    let (r, _, ev) = rig.admitted(json!({"method": "store.rotate"}));
    assert_eq!(rig.kernel.generation().0, 2);
    assert_eq!(
        summary(&ev),
        vec![(format!("c1.{}.0", r.at.0), "store.rotated", None, None)]
    );
    assert_eq!(
        of_type(&ev, "store.rotated")[0].1,
        json!({"generation": 2, "previous_digest": wire(Digest::of(&last))})
    );
    let carried: Vec<Record> = rig.recorder.steps()[before.len()..]
        .iter()
        .flat_map(|(_, st)| st.records.clone())
        .collect();
    assert!(
        matches!(
            &carried[..],
            [
                Record::StoreRotated { .. },
                Record::CarriedEpoch { .. },
                Record::CarriedAbandoned { session, .. },
                Record::CarriedBudget { cap: Some(50), .. },
            ] if *session == a
        ),
        "{carried:?}"
    );
    // `drain` has checked the mapper's sessions are the kernel's: only the
    // abandoned one, at its revision.
    assert_eq!(
        rig.mapper.state().sessions.keys().collect::<Vec<_>>(),
        vec![&a]
    );
    // The new generation goes on: a new session, with a new ID.
    let (c, _, _, ev) = rig.open();
    assert_eq!(c, SessionId(3));
    assert_eq!(summary(&ev)[0].1, "session.opening");
    assert_eq!(summary(&ev)[0].2.as_deref(), Some("3"));

    // A mapper that starts from the new generation, as one does after a
    // restart, maps it the same.
    let mut fresh = Mapper::new(
        OwnerId::new(OWNER),
        reserve(&config(false)),
        BTreeMap::new(),
    );
    let mut again = Vec::new();
    for (position, step) in &rig.recorder.steps()[before.len()..] {
        again.extend(fresh.map(*position, step).expect("maps"));
    }
    let since: Vec<LoggedEvent> = rig
        .events
        .iter()
        .filter(|e| e.position.seq >= r.at.0)
        .cloned()
        .collect();
    assert_eq!(again, since);
    for (id, s) in &rig.kernel.state().sessions {
        assert_eq!(fresh.state().sessions[id].revision, s.revision);
    }
}

/// Rows B1 to B4: the relay's records. This crate cannot drive a relay (its
/// channel is not one of its dependencies), so they are built from their
/// recorded form, for a session the kernel opened, and mapped after the
/// kernel's own steps.
#[test]
fn budget_and_relay_records_are_budget_events() {
    let mut rig = Rig::new(false);
    let (s, _, _, _) = rig.open();
    rig.harness(s, HarnessEvent::Ready);
    let rev = rig.rev(s);
    rig.admitted(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "go"}));
    let t = rig.kernel.state().sessions[&s].turn.expect("a turn");
    let rev = rig.rev(s);
    let day = "2026-12-14";
    let mut cases = vec![
        (
            json!({"kind": "budget.day", "day": day, "previous_count": 3, "unit": "requests"}),
            "budget.day",
            None,
            json!({"day": day, "previous_count": 3}),
        ),
        (
            json!({"kind": "budget.count", "session": s, "day": day, "session_count": 4,
                   "day_count": 8, "unit": "requests"}),
            "budget.count",
            Some(rev),
            json!({"day": day, "unit": "requests", "session_count": 4, "day_count": 8}),
        ),
        (
            json!({"kind": "relay.upstream_refused", "session": s, "instance": 1, "turn": t,
                   "reason": "credential_refused"}),
            "relay.upstream_refused",
            Some(rev),
            json!({"reason": "credential_refused"}),
        ),
        (
            json!({"kind": "relay.upstream_refused", "session": s, "instance": 1,
                   "reason": "credential_expired"}),
            "relay.upstream_refused",
            Some(rev),
            json!({"reason": "credential_expired"}),
        ),
        (
            json!({"kind": "relay.upstream_refused", "session": s, "instance": 1, "turn": t,
                   "reason": "permission_refused"}),
            "relay.upstream_refused",
            Some(rev),
            json!({"reason": "permission_refused"}),
        ),
        // `resets_at` is carried, with `limit_reached` alone.
        (
            json!({"kind": "relay.upstream_refused", "session": s, "instance": 1, "turn": t,
                   "reason": "limit_reached", "resets_at": 5000}),
            "relay.upstream_refused",
            Some(rev),
            json!({"reason": "limit_reached", "resets_at": 5000}),
        ),
    ];
    for reason in ["session_budget", "daily_cap", "gate_closed", "capacity"] {
        cases.push((
            json!({"kind": "budget.refused", "session": s, "instance": 1, "turn": t,
                   "reason": reason, "unit": "requests"}),
            "budget.refused",
            Some(rev),
            json!({"reason": reason}),
        ));
    }
    let mut position = rig.recorder.steps().last().expect("a step").0.0;
    for (record, ty, revision, data) in cases {
        position += 1;
        let record: Record = serde_json::from_value(record).expect("a record");
        let ev = rig
            .mapper
            .map(Position(position), &step(vec![record]))
            .expect("maps");
        assert_eq!(
            summary(&ev),
            vec![row(&format!("c1.{position}.0"), ty, revision)]
        );
        ev[0].check().expect("a valid envelope");
        assert_eq!(serde_json::to_value(&ev[0]).unwrap()["data"], data, "{ty}");
    }
}

fn step(records: Vec<Record>) -> Step {
    Step {
        owner: OwnerId::new(OWNER),
        epoch: Epoch(1),
        at: 1_000,
        command: None,
        records,
    }
}

fn mapper() -> Mapper {
    let cfg = config(false);
    Mapper::new(cfg.owner.clone(), reserve(&cfg), BTreeMap::new())
}

/// The seat's decision D: the kernel-internal records are a closed list,
/// exactly `budget.day_count` and section 3.10's carried records, and they
/// are never published. Every other record still either maps or is an
/// error (the test below).
#[test]
fn the_kernel_internal_records_are_a_closed_list_never_published() {
    let internal = vec![
        Record::BudgetDayCount {
            day: "2026-12-14".into(),
            day_count: 8,
            unit: Unit::Requests,
        },
        Record::CarriedEpoch {
            epoch: Epoch(1),
            next_session: SessionId(4),
        },
        Record::CarriedAbandoned {
            session: SessionId(3),
            instance: InstanceNo(1),
            launch: LaunchParams {
                marker_dir: Some("/markers/3".into()),
                ..LaunchParams::default()
            },
            revision: SessionRevision(5),
            policy: PolicyRevision(1),
        },
        Record::CarriedBudget {
            cap: Some(50),
            day: Some("2026-12-14".into()),
            day_count: 8,
            unit: Unit::Requests,
        },
        Record::ServeListConverted {},
    ];
    let kinds: BTreeSet<String> = internal
        .iter()
        .map(|r| {
            serde_json::to_value(r).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let list: BTreeSet<String> = NOT_PUBLISHED.iter().map(|k| (*k).to_owned()).collect();
    assert_eq!(kinds, list, "the list is exactly these kinds");

    // Each alone in a step after a start: the start's event and nothing of
    // its own.
    for record in internal {
        let mut m = mapper();
        let kind = serde_json::to_value(&record).unwrap()["kind"].clone();
        let got = m
            .map(
                Position(3),
                &step(vec![Record::KernelStarted { epoch: Epoch(1) }, record]),
            )
            .unwrap_or_else(|e| panic!("{kind}: {e}"));
        let types: Vec<Value> = got
            .iter()
            .map(|e| serde_json::to_value(e).unwrap()["type"].clone())
            .collect();
        assert_eq!(types, vec![json!("kernel.started")], "{kind}");
    }
}

/// A record the client events cannot show honestly is an error that names
/// its kind and why; nothing is dropped.
#[test]
fn a_record_the_client_cannot_show_is_an_error_naming_it() {
    let cases = [
        // The backend named no marker directory.
        (
            Record::SessionUnavailable {
                session: SessionId(1),
                reason: UnavailableReason::NotQuiesced,
                marker_dir: None,
            },
            "session.unavailable",
            MapFailure::NotRecorded {
                field: "marker_dir",
            },
        ),
        (
            Record::SessionAbandoned {
                session: SessionId(1),
                marker_dir: None,
            },
            "session.abandoned",
            MapFailure::NotRecorded {
                field: "marker_dir",
            },
        ),
        // An accounting day not in the wire's `YYYY-MM-DD` form.
        (
            Record::BudgetDay {
                day: "14/12/2026".into(),
                previous_count: 3,
                unit: Unit::Requests,
            },
            "budget.day",
            MapFailure::Identifier(Day::new("14/12/2026").unwrap_err()),
        ),
        // Row W1: a write without what it does.
        (
            Record::OpProposed {
                op: OpId {
                    generation: 1,
                    n: 1,
                },
                session: SessionId(1),
                instance: InstanceNo(1),
                turn: None,
                op_kind: OpKind::R,
                tool: ToolName::new("R-push"),
                tool_call: String::new(),
                args: json!({"body": null, "title": null}),
                digest: Digest([1; 32]),
                args_digest: Digest([2; 32]),
                class: EffectClass::Effectful,
                policy: PolicyRevision(1),
                held: Some(true),
                write: None,
            },
            "op.proposed",
            MapFailure::NotRecorded { field: "write" },
        ),
        // A cancel cause outside its row's list: `session_stopped` is row
        // 10's alone, never a send gate's (row 29).
        (
            Record::OpCancelled {
                op: OpId {
                    generation: 1,
                    n: 1,
                },
                session: SessionId(1),
                reason: CancelCause::SessionStopped,
                not_sent: true,
            },
            "op.cancelled",
            MapFailure::NoClientValue {
                field: "cause",
                value: "session_stopped",
            },
        ),
        // And `gate_closed` is row 29's alone.
        (
            Record::OpCancelled {
                op: OpId {
                    generation: 1,
                    n: 1,
                },
                session: SessionId(1),
                reason: CancelCause::GateClosed,
                not_sent: false,
            },
            "op.cancelled",
            MapFailure::NoClientValue {
                field: "reason",
                value: "gate_closed",
            },
        ),
        (
            Record::ContentInput {
                session: SessionId(1),
                turn: TurnId(7),
                text: "orphan".into(),
            },
            "content.input",
            MapFailure::NoCarrier,
        ),
        (
            Record::SessionOpen {
                session: SessionId(1),
                instance: InstanceNo(1),
            },
            "session.open",
            MapFailure::Unknown {
                what: "session",
                id: "1".into(),
            },
        ),
    ];
    for (record, kind, why) in cases {
        let mut m = mapper();
        let got = m.map(
            Position(3),
            &step(vec![Record::KernelStarted { epoch: Epoch(1) }, record]),
        );
        assert_eq!(
            got,
            Err(MapError::Record {
                position: 3,
                index: 1,
                kind,
                why,
            })
        );
    }
    // Steps are mapped in order, each once.
    let mut m = mapper();
    let started = step(vec![Record::KernelStarted { epoch: Epoch(1) }]);
    let ev = m.map(Position(0), &started).expect("maps");
    assert_eq!(ev[0].position.to_string(), "c1.0.0");
    assert_eq!(
        m.map(Position(0), &started),
        Err(MapError::OutOfOrder {
            position: 0,
            last: 0
        })
    );
}

// ----- Writes (section 4.7.1) -----

/// A kernel whose sessions may write to one repository, 101, through the
/// App's installation 22.
fn config_with_network() -> Config {
    let mut cfg = config(false);
    let app = AppId(11);
    let installation = InstallationId(22);
    cfg.network = Some(NetworkConfig {
        label: APP_LABEL.to_owned(),
        app,
        installation,
        repositories: vec![ConfiguredRepository {
            owner: "octo".to_owned(),
            name: "app".to_owned(),
            id: RepositoryId(101),
            permission: Permission::Write,
            protected_refs: BTreeSet::from([DEFAULT_PROTECTED_REF.to_owned()]),
            check: Some(CheckRecord {
                repository: RepositoryId(101),
                app,
                installation,
                passed: true,
                checked_at: 1,
            }),
        }],
        renewal: Renewal::default(),
    });
    for m in cfg.manifests.values_mut() {
        *m = m
            .clone()
            .with_network(BTreeSet::from([NetworkProfile::Github]));
    }
    cfg
}

/// A request of the session's first launch: a push that updates one branch,
/// creates a second and deletes a third.
fn push_binding(request: u64) -> WireBinding {
    let command = |name: &str, old: &str, new: &str| BoundCommand {
        new: new.to_owned(),
        old: old.to_owned(),
        name: name.to_owned(),
    };
    let (one, two) = ("1".repeat(40), "2".repeat(40));
    WireBinding {
        body: BoundBody {
            length: 512,
            sha256: "0a".repeat(32),
        },
        commands: Some(vec![
            command("refs/heads/a", &one, &two),
            command("refs/heads/b", NO_OBJECT, &one),
            command("refs/heads/c", &two, NO_OBJECT),
        ]),
        document: None,
        headers: BTreeMap::new(),
        host: "github.com".to_owned(),
        installation: 22,
        launch: 1,
        method: "POST".to_owned(),
        operation: None,
        path: "/octo/app.git/git-receive-pack".to_owned(),
        repository: 101,
        request,
        targets: None,
    }
}

/// Holds a write, and returns its `op.proposed` as the owner reads it.
fn held(
    rig: &mut Rig,
    s: SessionId,
    class: WriteClass,
    b: &WireBinding,
    shown: ShownText,
) -> Value {
    let hold = Hold {
        id: b.request,
        class,
        binding: b.canonical(),
        shown,
    };
    let answer = rig.kernel.relay_hold(s, InstanceNo(1), &hold, rig.now);
    assert_eq!(answer, HoldAnswer::Held);
    let events = rig.drain();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event.type_name(), "op.proposed");
    serde_json::to_value(&events[0].event).unwrap()["data"].clone()
}

/// Row W1: a write is one operation of its session, and the owner reads all
/// of it before answering (section 4.7.3). A turn is named only if one runs.
#[test]
fn a_held_write_is_shown_whole() {
    let mut rig = Rig::with(config_with_network());
    let (s, ..) = rig.open();
    rig.harness(s, HarnessEvent::Ready);

    let push = push_binding(1);
    let data = held(
        &mut rig,
        s,
        WriteClass::PushDelete,
        &push,
        ShownText::default(),
    );
    let arguments = json!({"body": null, "title": null});
    assert_eq!(
        data,
        json!({
            "op": "g1.1",
            "instance": 1,
            "tool": "R-push-delete",
            "kind": "relay",
            "class": "effectful",
            "policy_revision": rig.kernel.state().sessions[&s].policy.0,
            "arguments_digest": wire_digest(&arguments.to_string()),
            "binding_digest": wire_digest(&push.canonical()),
            "content": {
                "arguments": arguments,
                "write": {
                    "repository": {"id": 101, "owner": "octo", "name": "app"},
                    "body_bytes": 512,
                    "request": {"push": {"commands": [
                        {"ref": "refs/heads/a", "old": "1".repeat(40), "new": "2".repeat(40)},
                        {"ref": "refs/heads/b", "new": "1".repeat(40)},
                        {"ref": "refs/heads/c", "old": "2".repeat(40)},
                    ]}},
                },
            },
        })
    );

    let rev = rig.rev(s);
    rig.admitted(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "hello"}));
    let turn = rig.kernel.state().sessions[&s].turn.expect("a turn");
    let comment = WireBinding {
        commands: None,
        document: Some("0b".repeat(32)),
        host: "api.github.com".to_owned(),
        operation: Some("comment".to_owned()),
        path: "/graphql".to_owned(),
        targets: Some(vec![BoundTarget {
            author: Some("agent".to_owned()),
            kind: "pull_request".to_owned(),
            number: 9,
            repository: 101,
        }]),
        ..push_binding(2)
    };
    let text = ShownText {
        body: Some("All of it.".to_owned()),
        title: None,
    };
    let data = held(&mut rig, s, WriteClass::PrWrite, &comment, text);
    assert_eq!(data["turn"], json!(wire_turn(turn)));
    assert_eq!(
        data["content"]["arguments"],
        json!({"body": "All of it.", "title": null})
    );
    assert_eq!(
        data["content"]["write"]["request"],
        json!({"api": {"operation": "comment", "targets": [
            {"kind": "pull_request", "number": 9, "author": "agent"},
        ]}})
    );
}

/// Every class the kernel records is one the client knows, by the same name.
#[test]
fn the_classes_of_a_write_are_the_clients() {
    let kernel: Vec<&str> = WriteClass::ALL.iter().map(|c| c.code()).collect();
    let client: Vec<&str> = WireClass::ALL.iter().map(|c| c.as_str()).collect();
    assert_eq!(kernel, client);
    for (k, c) in WriteClass::ALL.iter().zip(WireClass::ALL) {
        assert_eq!(k.is_push(), c.is_push(), "{}", k.code());
    }
}

/// Rows W2 and W8: a write is released to its launch's relay, and an unknown
/// outcome of one is at GitHub. The kernel does not write these records yet,
/// so they are made here.
#[test]
fn a_writes_dispatch_and_unknown_outcome_are_about_the_relay() {
    let mut rig = Rig::with(config_with_network());
    let (s, ..) = rig.open();
    rig.harness(s, HarnessEvent::Ready);
    let push = push_binding(1);
    held(
        &mut rig,
        s,
        WriteClass::PushDelete,
        &push,
        ShownText::default(),
    );
    let op = OpId {
        generation: 1,
        n: 1,
    };
    let (last, _) = rig.recorder.steps().last().cloned().unwrap();
    let dispatching = Record::OpDispatching {
        op,
        session: s,
        epoch: Epoch(1),
        policy: PolicyRevision(1),
        provider: None,
        instance: InstanceNo(1),
        deadline: Some(9_000),
        approval: None,
    };
    let unknown = Record::OpOutcomeUnknown {
        op,
        session: s,
        reason: UnknownReason::KernelRestart,
        local: false,
    };
    let mut position = last.0;
    let mut map = |record| {
        position += 1;
        let events = rig.mapper.map(Position(position), &step(vec![record]));
        events.expect("maps").remove(0).event
    };
    let Event::OpDispatching(d) = map(dispatching) else {
        panic!("a dispatch");
    };
    assert_eq!(d.target, DispatchTarget::Relay(1));
    let Event::OpOutcomeUnknown(u) = map(unknown) else {
        panic!("an unknown outcome");
    };
    assert_eq!(u.locality, Locality::Remote);
}
