//! The kernel's steps as client events: a real kernel on simulated storage
//! with the kernel's fake ports, its steps captured by a recorder and fed
//! through the mapper.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_client_events::event::{DispatchTarget, StartKind};
use mitzo_client_events::{Event, LoggedEvent};
use mitzo_journal::FailStop;
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport, Recorder};
use mitzo_kernel::ids::{
    CommandId, Epoch, InstanceNo, OwnerId, Position, ProviderName, SessionId, ToolName, TurnId,
};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::op::ConnectionId;
use mitzo_kernel::policy::{Mark, ToolSpec};
use mitzo_kernel::ports::{
    Account, Capabilities, ContainOutcome, HarnessEvent, Manifest, ProviderMsg,
};
use mitzo_kernel::record::{
    Admitted, ContentKind, Digest, Mode, Receipt, Record, SessionConfig, Step, StopCause,
    UnavailableReason,
};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Answer, Caller, Config, Kernel, Ports, Refusal};
use mitzo_kerneld::events::{MapError, MapFailure, Mapper};
use serde_json::{Value, json};

const OWNER: &str = "owner";
const PROVIDER: &str = "mitzo";
const HARNESS: &str = "claude-code";
const ACCOUNT: &str = "acct-a";
const ACCOUNT_KIND: &str = "anthropic-api";
const MODEL: &str = "model-a";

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
        ),
    )])
}

fn config(steering: bool) -> Config {
    Config {
        owner: OwnerId::new(OWNER),
        capacity: 4 << 20,
        reserve: ReserveConfig::default(),
        manifests: manifests(steering),
        accounts: BTreeMap::from([(
            ACCOUNT.to_owned(),
            Account {
                kind: ACCOUNT_KIND.to_owned(),
                expired: false,
            },
        )]),
        services: BTreeMap::new(),
        max_id_draws: 4,
        launch_deadline_ms: 10_000,
        providers: BTreeSet::from([ProviderName::new(PROVIDER)]),
        provider_deadline_ms: 5_000,
        native_deadline_ms: 10_000,
        cancel_deadline_ms: 3_000,
        approval_expiry_ms: 60_000,
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 2_000,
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
        let cfg = config(steering);
        let mapper = Mapper::new(cfg.owner.clone(), reserve(&cfg), cfg.manifests.clone());
        let recorder = Recorder::default();
        let (backend, _handle) = FakeBackend::new();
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

fn wire_digest(text: &str) -> String {
    let d = Digest::of(text.as_bytes());
    let hex = serde_json::to_value(d).expect("encodes");
    format!("sha256:{}", hex.as_str().expect("hex"))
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
    // `Read` is native and not held: only the manifest says it is read-only.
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
            row("c1.3.0", "session.open", Some(2)),
            // c1.4.2 is the prompt's `content.input`, in turn.started.
            row("c1.4.1", "turn.started", Some(3)),
            row("c1.5.0", "turn.content", Some(3)),
            row("c1.6.0", "op.proposed", Some(3)),
            row("c1.7.0", "op.dispatching", Some(3)),
            row("c1.8.0", "op.completed", Some(3)),
            row("c1.9.0", "turn.ended", Some(4)),
            row("c1.10.1", "session.close_requested", Some(5)),
            row("c1.10.2", "session.stopping", Some(5)),
            row("c1.11.0", "session.quiesced", Some(6)),
            row("c1.12.0", "session.cleaned_up", Some(6)),
            row("c1.13.0", "session.closed", Some(7)),
        ]
    );
    let data = |i: usize| serde_json::to_value(&rig.events[i]).expect("encodes")["data"].clone();
    // The manifest's digest is the kernel's, prefixed; the launch digest is
    // that of the launch parameters the kernel recorded.
    let session = &rig.kernel.state().sessions[&s];
    let prefixed = |d: Digest| {
        let hex = serde_json::to_value(d).expect("encodes");
        format!("sha256:{}", hex.as_str().expect("hex"))
    };
    let launch = Digest::of(&serde_json::to_vec(&session.launch).expect("encodes"));
    assert_eq!(
        data(2),
        json!({
            "instance": 1, "backend": "fake",
            "manifest_digest": prefixed(session.manifest),
            "launch_digest": prefixed(launch),
            "instructions_digest": prefixed(Digest::of(b"instructions")),
            "mode": "auto", "overrides": [], "opened_by": "owner", "start_kind": "fresh",
        })
    );
    assert_eq!(
        data(4),
        json!({"turn": wire_turn(t), "origin": "owner", "input_digest": wire_digest("hello"),
               "content": {"prompt": "hello"}})
    );
    assert_eq!(
        data(5),
        json!({"turn": wire_turn(t), "kind": "assistant", "content": {"body": "hi"}})
    );
    assert_eq!(
        data(6),
        json!({"op": "g1.1", "turn": wire_turn(t), "instance": 1, "tool_call_id": "c1",
               "tool": "Read", "kind": "native", "class": "read_only", "policy_revision": 1,
               "arguments_digest": wire_digest(r#"{"file_path":"x"}"#),
               "content": {"arguments": {"file_path": "x"}}})
    );
    assert_eq!(
        data(7),
        json!({"op": "g1.1", "policy_revision": 1, "target": {"instance": 1}})
    );
    assert_eq!(data(8)["content"], json!({"result": "data"}));
    assert_eq!(data(8)["result"]["length"], 4);
    assert_eq!(
        data(9),
        json!({"turn": wire_turn(t), "reason": "completed"})
    );
    assert_eq!(data(11), json!({"cause": "close"}));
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

/// (c): the client events have no member for the command ID (rule
/// `EV-command-id`); a command's events are those of its receipt's step.
#[test]
fn a_commands_events_are_those_of_its_receipts_step() {
    let mut rig = Rig::new(false);
    let (s, receipt, id, events) = rig.open();
    assert_eq!(receipt.command, CommandId::new(id.clone()));
    assert_eq!(summary(&events)[0].1, "session.opening");
    for e in &events {
        assert_eq!(e.position.seq, receipt.at.0);
        // Nothing in the event carries the ID: it has no place for it.
        let wire = serde_json::to_string(e).expect("encodes");
        assert!(!wire.contains(&id), "{wire}");
    }
    let steps = rig.recorder.steps();
    let (_, step) = steps
        .iter()
        .find(|(p, _)| *p == receipt.at)
        .expect("the receipt's step");
    assert_eq!(step.command, Some(CommandId::new(id)));
    rig.harness(s, HarnessEvent::Ready);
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
    // c1.4.0 is the receipt, c1.4.1 the seed's `content.seed`.
    assert_eq!(
        summary(&ev),
        vec![
            row("c1.4.2", "session.restart_requested", Some(3)),
            row("c1.4.3", "session.stopping", Some(3)),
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
            row("c1.7.1", "session.opening", Some(6)),
            row("c1.7.2", "turn.waiting", Some(6)),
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
            row("c1.8.0", "session.open", Some(7)),
            row("c1.8.1", "turn.started", Some(7)),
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
            row("c1.9.1", "turn.steer", Some(7)),
            row("c1.10.0", "steer.written", Some(7)),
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
            row("c1.11.0", "turn.ended", Some(9)),
            row("c1.11.1", "turn.started", Some(9)),
            row("c1.11.2", "steer.became_turn", Some(9)),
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
            row("c1.12.0", "op.proposed", Some(9)),
            row("c1.13.0", "op.awaiting_approval", Some(9)),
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
        vec![row("c1.14.1", "op.dispatching", Some(9))]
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
    Mapper::new(cfg.owner.clone(), reserve(&cfg), cfg.manifests.clone())
}

/// A record the client events cannot show honestly is an error that names
/// its kind and why; nothing is dropped.
#[test]
fn a_record_the_client_cannot_show_is_an_error_naming_it() {
    let cases = [
        (
            Record::SessionUnavailable {
                session: SessionId(1),
                reason: UnavailableReason::NotQuiesced,
            },
            "session.unavailable",
            MapFailure::NotRecorded {
                field: "marker_dir",
            },
        ),
        (
            Record::SessionAbandoned {
                session: SessionId(1),
            },
            "session.abandoned",
            MapFailure::NotRecorded {
                field: "marker_dir",
            },
        ),
        (
            Record::SessionStopping {
                session: SessionId(1),
                cause: StopCause::InterruptCannotStop,
            },
            "session.stopping",
            MapFailure::NoClientValue {
                field: "cause",
                value: "interrupt_cannot_stop",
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
