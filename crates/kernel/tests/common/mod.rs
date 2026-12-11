//! A kernel on simulated storage with the fake backend.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use mitzo_journal::FailStop;
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{
    FakeBackend, FakeHandle, FakePolicy, FakeTransport, Recorder, TransportHandle,
};
use mitzo_kernel::ids::{
    Generation, InstanceNo, OwnerId, ProviderName, SessionId, SessionRevision, ToolName, TurnId,
};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::op::{ConnectionId, EffectClass, OpId, OpKind, OpState, TurnState};
use mitzo_kernel::ports::{
    Dest, HarnessAction, HarnessEvent, Outbound, ProviderAction, ProviderMsg, ToolSpec,
};
use mitzo_kernel::record::{Digest, Mode, Receipt, SessionConfig};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Answer, Caller, Config, Kernel, Ports, Refusal, StartError, StartReport};
use serde_json::{Value, json};

pub const OWNER: &str = "owner";

pub fn manifest() -> Digest {
    Digest::of(b"manifest")
}

pub fn config(capacity: u64) -> Config {
    Config {
        owner: OwnerId::new(OWNER),
        capacity,
        reserve: ReserveConfig::default(),
        admitted_manifests: BTreeSet::from([manifest()]),
        launch_deadline_ms: 10_000,
        tools: tools(),
        providers: BTreeSet::from([ProviderName::new(PROVIDER)]),
        provider_deadline_ms: PROVIDER_DEADLINE,
        native_deadline_ms: NATIVE_DEADLINE,
        cancel_deadline_ms: CANCEL_DEADLINE,
        approval_expiry_ms: APPROVAL_EXPIRY,
        query_interval_ms: 1_000,
        max_in_flight: 8,
        max_pending_approvals: 4,
    }
}

pub const PROVIDER: &str = "mitzo";
pub const PROVIDER_DEADLINE: u64 = 5_000;
pub const NATIVE_DEADLINE: u64 = 10_000;
pub const CANCEL_DEADLINE: u64 = 3_000;
pub const APPROVAL_EXPIRY: u64 = 60_000;

fn spec(kind: OpKind, class: EffectClass, provider: bool, subagent: bool) -> ToolSpec {
    ToolSpec {
        kind,
        class,
        provider: provider.then(|| ProviderName::new(PROVIDER)),
        subagent_start: subagent,
        always_asks: false,
    }
}

pub fn tools() -> BTreeMap<ToolName, ToolSpec> {
    BTreeMap::from([
        (
            ToolName::new("Bash"),
            spec(OpKind::N, EffectClass::Effectful, false, false),
        ),
        (
            ToolName::new("Read"),
            spec(OpKind::N, EffectClass::ReadOnly, false, false),
        ),
        (
            ToolName::new("Task"),
            spec(OpKind::N, EffectClass::Effectful, false, true),
        ),
        (
            ToolName::new("search"),
            spec(OpKind::K, EffectClass::ReadOnly, true, false),
        ),
        (
            ToolName::new("post"),
            spec(OpKind::K, EffectClass::Effectful, true, false),
        ),
    ])
}

#[derive(Debug)]
pub struct Rig {
    pub storage: SimStorage,
    pub backend: FakeHandle,
    pub events: Recorder,
    pub transport: TransportHandle,
    pub policy: FakePolicy,
    pub now: u64,
    pub kernel: Kernel<SimStorage>,
    pub report: StartReport,
    pub capacity: u64,
    next_id: u64,
}

pub const ROOMY: u64 = 4 << 20;

impl Rig {
    pub fn new() -> Self {
        Self::with_capacity(ROOMY)
    }

    pub fn with_capacity(capacity: u64) -> Self {
        let storage = SimStorage::new();
        Self::start_on(storage, FakeBackend::new(), capacity).expect("starts")
    }

    pub fn start_on(
        storage: SimStorage,
        (backend, handle): (FakeBackend, FakeHandle),
        capacity: u64,
    ) -> Result<Self, StartError> {
        let events = Recorder::default();
        let (transport, transport_handle) = FakeTransport::new();
        let policy = FakePolicy::default();
        let (kernel, report) = Kernel::start(
            storage.clone(),
            DataDirLock::simulated(),
            FailStop::isolated(),
            config(capacity),
            Ports {
                backend: Box::new(backend),
                observer: Box::new(events.clone()),
                transport: Box::new(transport),
                policy: Box::new(policy.clone()),
            },
            1_000,
        )?;
        Ok(Self {
            storage,
            backend: handle,
            events,
            transport: transport_handle,
            policy,
            now: 2_000,
            kernel,
            report,
            capacity,
            next_id: 0,
        })
    }

    /// Stop this kernel without any clean-up, as a crash would, and start
    /// another on the same storage.
    pub fn restart(self) -> Result<Self, StartError> {
        self.restart_with(|_| {})
    }

    pub fn restart_with(self, f: impl FnOnce(&FakeHandle)) -> Result<Self, StartError> {
        let storage = self.storage.clone();
        let capacity = self.capacity;
        let next_id = self.next_id;
        let (b, h) = FakeBackend::new();
        f(&h);
        let now = self.now;
        drop(self);
        let mut rig = Self::start_on(storage, (b, h), capacity)?;
        // Command IDs are never reused: the dedup table outlives the kernel.
        rig.next_id = next_id;
        rig.now = now;
        Ok(rig)
    }

    pub fn id(&mut self) -> String {
        self.next_id += 1;
        format!("cmd-{}", self.next_id)
    }

    pub fn raw(&mut self, id: &str, command: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "id": id,
            "owner": OWNER,
            "generation": self.kernel.generation(),
            "command": command,
        }))
        .unwrap()
    }

    pub fn send_as(&mut self, caller: &Caller, command: Value) -> Result<Answer, Refusal> {
        let id = self.id();
        let raw = self.raw(&id, command);
        self.kernel.command(caller, &raw, self.now)
    }

    pub fn send(&mut self, command: Value) -> Result<Answer, Refusal> {
        self.send_as(&Caller::Owner, command)
    }

    pub fn open(&mut self) -> SessionId {
        let cfg = SessionConfig {
            manifest: manifest(),
            instructions: Digest::of(b"instructions"),
            mode: Mode::Agent,
            overrides: BTreeSet::new(),
            budget: None,
            grant_expiry: None,
        };
        match self.send(json!({"method": "session.open", "config": cfg})) {
            Ok(Answer::Admitted(Receipt {
                admitted: mitzo_kernel::record::Admitted::Opened { session },
                ..
            })) => session,
            other => panic!("open: {other:?}"),
        }
    }

    pub fn open_ready(&mut self) -> SessionId {
        let s = self.open();
        let i = self.session(s).instance;
        self.kernel.launch_ready(s, i, self.now).expect("ready");
        s
    }

    pub fn session(&self, s: SessionId) -> mitzo_kernel::state::Session {
        self.kernel.state().sessions[&s].clone()
    }

    pub fn rev(&self, s: SessionId) -> SessionRevision {
        self.session(s).revision
    }

    pub fn generation(&self) -> Generation {
        self.kernel.generation()
    }

    pub fn kinds(&self) -> Vec<String> {
        self.events
            .steps()
            .iter()
            .flat_map(|(_, st)| st.records.iter())
            .map(|r| {
                serde_json::to_value(r).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    pub fn log_name(&self) -> String {
        let mut names: Vec<String> = self
            .storage
            .names()
            .into_iter()
            .filter(|n| n.ends_with(".log"))
            .collect();
        names.sort();
        names.pop().expect("a generation")
    }
}

pub fn receipt(a: Result<Answer, Refusal>) -> Receipt {
    match a {
        Ok(Answer::Admitted(r)) => r,
        other => panic!("expected admitted, got {other:?}"),
    }
}

// ---- Operations, turns and the gate ---------------------------------------

pub const CONN: ConnectionId = ConnectionId(1);

pub fn provider() -> ProviderName {
    ProviderName::new(PROVIDER)
}

impl Rig {
    /// Move the clock and tick.
    pub fn at(&mut self, now: u64) {
        self.now = now;
        self.kernel.tick(now).expect("tick");
    }

    pub fn connect(&mut self) {
        self.kernel
            .provider(&provider(), CONN, ProviderMsg::Connected, self.now)
            .expect("connected");
    }

    pub fn provider_msg(&mut self, msg: ProviderMsg) -> Result<(), Refusal> {
        self.kernel.provider(&provider(), CONN, msg, self.now)
    }

    /// Row T1: submit a turn and return its ID.
    pub fn turn(&mut self, s: SessionId, prompt: &str) -> TurnId {
        let rev = self.rev(s);
        receipt(
            self.send(
                json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": prompt}),
            ),
        );
        self.session(s).turn.expect("a turn")
    }

    pub fn cancel(&mut self, s: SessionId, t: TurnId) -> Result<Answer, Refusal> {
        self.send(json!({"method": "turn.cancel", "session": s, "turn": t}))
    }

    pub fn ev(&mut self, s: SessionId, e: HarnessEvent) {
        let i = self.session(s).instance;
        self.kernel
            .harness(s, i, e, self.now)
            .expect("harness event");
    }

    pub fn hook(&mut self, s: SessionId, call: &str, tool: &str) {
        self.ev(
            s,
            HarnessEvent::Hook {
                tool_call: call.into(),
                tool: ToolName::new(tool),
                args: json!({"cmd": call}),
            },
        );
    }

    pub fn permission(&mut self, s: SessionId, call: &str, tool: &str) {
        self.ev(
            s,
            HarnessEvent::Permission {
                tool_call: call.into(),
                tool: ToolName::new(tool),
                args: json!({"cmd": call}),
            },
        );
    }

    pub fn inband(&mut self, s: SessionId, call: &str, tool: &str) {
        self.ev(
            s,
            HarnessEvent::InBand {
                call: call.into(),
                tool: ToolName::new(tool),
                args: json!({"cmd": call}),
            },
        );
    }

    pub fn tool_result(&mut self, s: SessionId, call: &str, is_error: bool) {
        self.ev(
            s,
            HarnessEvent::ToolResult {
                tool_call: call.into(),
                is_error,
                content: format!("out of {call}"),
            },
        );
    }

    pub fn turn_result(&mut self, s: SessionId, t: TurnId, is_error: bool) {
        self.ev(s, HarnessEvent::TurnResult { input: t, is_error });
    }

    pub fn op(&self, s: SessionId, call: &str) -> OpId {
        let i = self.session(s).instance;
        self.kernel.state().proposals[&(s, i, call.to_owned())]
    }

    pub fn op_state(&self, op: OpId) -> OpState {
        self.kernel.state().ops[&op].state
    }

    pub fn turn_state(&self, t: TurnId) -> TurnState {
        self.kernel.state().turns[&t].state
    }

    pub fn harness_sent(&self) -> Vec<HarnessAction> {
        self.transport
            .sent()
            .into_iter()
            .filter_map(|a| match a.action {
                Outbound::Harness(h) => Some(h),
                _ => None,
            })
            .collect()
    }

    pub fn provider_sent(&self) -> Vec<ProviderAction> {
        self.transport
            .sent()
            .into_iter()
            .filter_map(|a| match a.action {
                Outbound::Provider(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    pub fn invokes(&self) -> usize {
        self.provider_sent()
            .iter()
            .filter(|a| matches!(a, ProviderAction::Invoke { .. }))
            .count()
    }

    pub fn allows(&self, call: &str) -> usize {
        self.harness_sent()
            .iter()
            .filter(|a| {
                matches!(a, HarnessAction::Answer { tool_call, allow: true, .. } if tool_call == call)
            })
            .count()
    }

    pub fn denies(&self, call: &str) -> usize {
        self.harness_sent()
            .iter()
            .filter(|a| {
                matches!(a, HarnessAction::Answer { tool_call, allow: false, .. } if tool_call == call)
                    || matches!(a, HarnessAction::InBandNotRun { call: c, .. } if c == call)
            })
            .count()
    }

    pub fn full(&self, dest: Dest, full: bool) {
        self.transport.set_full(dest, full);
    }

    pub fn instance(&self, s: SessionId) -> InstanceNo {
        self.session(s).instance
    }

    /// The approval ID of an operation awaiting approval.
    pub fn approval(&self, op: OpId) -> u64 {
        self.kernel.state().ops[&op]
            .approval
            .expect("an approval")
            .0
            .0
    }

    pub fn approve(&mut self, s: SessionId, op: OpId) -> Result<Answer, Refusal> {
        let a = self.approval(op);
        self.send(json!({"method": "op.approve", "session": s, "op": op, "approval": a}))
    }
}
