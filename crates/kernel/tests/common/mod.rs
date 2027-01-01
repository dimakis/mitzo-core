//! A kernel on simulated storage with the fake backend.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use mitzo_journal::FailStop;
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{
    FakeBackend, FakeHandle, FakeRandom, FakeTransport, Recorder, TransportHandle,
};
use mitzo_kernel::ids::{
    Generation, InstanceNo, OwnerId, ProviderName, SessionId, SessionRevision, ToolName, TurnId,
};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::network::{
    AppId, CheckRecord, ConfiguredRepository, DEFAULT_PROTECTED_REF, InstallationId, NetworkConfig,
    NetworkProfile, Permission, Renewal, RepositoryId,
};
use mitzo_kernel::op::{ConnectionId, OpId, OpState, TurnState};
use mitzo_kernel::policy::{Mark, ToolSpec};
use mitzo_kernel::ports::{
    Account, AccountState, Capabilities, Dest, HarnessAction, HarnessEvent, Manifest, Outbound,
    ProviderAction, ProviderMsg,
};
use mitzo_kernel::record::{Digest, Mode, Receipt, SessionConfig};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Answer, Caller, Config, Kernel, Ports, Refusal, StartError, StartReport};
use serde_json::{Value, json};

pub const OWNER: &str = "owner";

/// The digest of the rest of the test manifest, which the kernel does not
/// read.
pub fn manifest() -> Digest {
    Digest::of(b"manifest")
}

/// What the fake custodian has enrolled, unless a test scripts otherwise
/// (section 4.3).
pub fn enrolled() -> BTreeMap<String, Account> {
    BTreeMap::from([
        (ACCOUNT.to_owned(), Account::usable(ACCOUNT_KIND)),
        (ACCOUNT_B.to_owned(), Account::usable(ACCOUNT_KIND)),
        (
            "old-key".to_owned(),
            Account {
                state: AccountState::Expired,
                ..Account::usable(ACCOUNT_KIND)
            },
        ),
        ("other-kind".to_owned(), Account::usable("chatgpt-oauth")),
    ])
}

/// Give a fresh fake its enrolled accounts, unless the test scripted some.
pub fn enrol_default(handle: &FakeHandle) {
    handle.script(|s| {
        if s.accounts.is_empty() {
            s.accounts = enrolled();
        }
    });
}

pub fn config(capacity: u64) -> Config {
    Config {
        owner: OwnerId::new(OWNER),
        capacity,
        reserve: ReserveConfig::default(),
        manifests: BTreeMap::from([(HARNESS.to_owned(), test_manifest(true))]),
        network: None,
        accounts: BTreeSet::from([
            ACCOUNT.to_owned(),
            ACCOUNT_B.to_owned(),
            "old-key".to_owned(),
            "other-kind".to_owned(),
        ]),
        services: BTreeMap::from([(ProviderName::new(SERVICE), BTreeSet::new())]),
        max_served_names: MAX_SERVED_NAMES,
        max_grant_all_ms: MAX_GRANT_ALL_MS,
        max_id_draws: 4,
        launch_deadline_ms: 10_000,
        providers: BTreeSet::from([ProviderName::new(PROVIDER)]),
        provider_deadline_ms: PROVIDER_DEADLINE,
        native_deadline_ms: NATIVE_DEADLINE,
        cancel_deadline_ms: CANCEL_DEADLINE,
        approval_expiry_ms: APPROVAL_EXPIRY,
        approval_expiry_by_tool: Default::default(),
        max_in_flight: 8,
        max_pending_approvals: 4,
        max_steers_per_turn: 3,
        steer_deadline_ms: 2_000,
        budget_interval: BUDGET_INTERVAL,
        utc_offset_minutes: 0,
        writes: Default::default(),
    }
}

pub const PROVIDER: &str = "mitzo";
/// Section 4.3: N, the interval at which budget counts are written.
pub const BUDGET_INTERVAL: u64 = 4;
pub const SERVICE: &str = "seat";
/// Section 3.8 (revision 21): names one session's grants may hold.
pub const MAX_SERVED_NAMES: usize = 2;
/// Section 3.8 (revision 21): the longest an all-sessions grant may last.
pub const MAX_GRANT_ALL_MS: u64 = 3_600_000;
pub const HARNESS: &str = "claude-code";
pub const ACCOUNT: &str = "acct-a";
pub const ACCOUNT_B: &str = "acct-b";
pub const ACCOUNT_KIND: &str = "anthropic-api";
pub const MODEL: &str = "model-a";

/// The test manifest. Revision 20 has `interrupt_stops_tools` off for every
/// real harness until an admission shows otherwise; most tests here turn it
/// on to exercise the ordinary row T4, and the tests of the stopping cancel
/// turn it off.
pub fn test_manifest(interrupt_stops_tools: bool) -> Manifest {
    manifest_with(Capabilities {
        interrupt_stops_tools,
        steering: false,
        resume_across_accounts: false,
    })
}

/// The test manifest with these capabilities. Its digest covers them.
pub fn manifest_with(capabilities: Capabilities) -> Manifest {
    Manifest::new(
        manifest(),
        BTreeMap::from([(ACCOUNT_KIND.to_owned(), BTreeSet::from([MODEL.to_owned()]))]),
        capabilities,
        tools(),
        APPROVAL_EXPIRY,
    )
}

// ---- A session with a network grant (section 4.7) ------------------------

/// The label the test App is enrolled under.
pub const APP_LABEL: &str = "github-app";
pub const APP: AppId = AppId(11);
pub const INSTALLATION: InstallationId = InstallationId(22);
/// Write was asked for, and its check record counts: write is given.
pub const REPO_WRITE: RepositoryId = RepositoryId(101);
/// Read was asked for.
pub const REPO_READ: RepositoryId = RepositoryId(102);
/// Write was asked for with no check record: read is given.
pub const REPO_REDUCED: RepositoryId = RepositoryId(103);

/// The test network: one repository of each kind above.
pub fn network() -> NetworkConfig {
    let repository = |name: &str, id, permission, checked: bool| ConfiguredRepository {
        owner: "octo".to_owned(),
        name: name.to_owned(),
        id,
        permission,
        protected_refs: BTreeSet::from([DEFAULT_PROTECTED_REF.to_owned()]),
        check: checked.then_some(CheckRecord {
            repository: id,
            app: APP,
            installation: INSTALLATION,
            passed: true,
            checked_at: 1,
        }),
    };
    NetworkConfig {
        label: APP_LABEL.to_owned(),
        app: APP,
        installation: INSTALLATION,
        repositories: vec![
            repository("write", REPO_WRITE, Permission::Write, true),
            repository("read", REPO_READ, Permission::Read, false),
            repository("reduced", REPO_REDUCED, Permission::Write, false),
        ],
        renewal: Renewal::default(),
    }
}

/// Give a configuration the test network, and name the GitHub profile in
/// its manifest: sessions the owner opens get a grant.
pub fn with_network(c: &mut Config) {
    c.network = Some(network());
    c.manifests.insert(
        HARNESS.to_owned(),
        test_manifest(true).with_network(BTreeSet::from([NetworkProfile::Github])),
    );
}

/// A valid open's configuration, as JSON.
pub fn open_config() -> Value {
    json!({"harness": HARNESS, "account": ACCOUNT, "model": MODEL,
        "instructions": Digest::of(b"instructions"), "mode": "auto", "budget": 1000,
        "write_roots": [WORKSPACE]})
}
pub const PROVIDER_DEADLINE: u64 = 5_000;
pub const NATIVE_DEADLINE: u64 = 10_000;
pub const CANCEL_DEADLINE: u64 = 3_000;
pub const APPROVAL_EXPIRY: u64 = 60_000;

/// The session's workspace, its one write root in the tests.
pub const WORKSPACE: &str = "/work/s";

/// The test manifest's tool table: one tool of every class of section 3.11.
pub fn tools() -> BTreeMap<ToolName, ToolSpec> {
    let provider = || ProviderName::new(PROVIDER);
    BTreeMap::from([
        (ToolName::new("Bash"), ToolSpec::NativeShell),
        (ToolName::new("Read"), ToolSpec::NativeRead),
        (
            ToolName::new("Edit"),
            ToolSpec::NativeEdit {
                path: "file_path".to_owned(),
            },
        ),
        (ToolName::new("Task"), ToolSpec::NativeSubagentStart),
        (
            ToolName::new("search"),
            ToolSpec::MitzoReadOnly {
                provider: provider(),
            },
        ),
        (
            ToolName::new("post"),
            ToolSpec::MitzoEffectful {
                provider: provider(),
                mark: Mark::None,
            },
        ),
        (
            ToolName::new("publish"),
            ToolSpec::MitzoEffectful {
                provider: provider(),
                mark: Mark::AlwaysAsks,
            },
        ),
        (
            ToolName::new("mail"),
            ToolSpec::MitzoEffectful {
                provider: provider(),
                mark: Mark::AsksUntilAllowed,
            },
        ),
        (
            ToolName::new("open_session"),
            ToolSpec::MitzoEffectful {
                provider: provider(),
                mark: Mark::OpensSession,
            },
        ),
    ])
}

#[derive(Debug)]
pub struct Rig {
    pub storage: SimStorage,
    pub backend: FakeHandle,
    pub events: Recorder,
    pub transport: TransportHandle,
    pub random: FakeRandom,
    pub now: u64,
    pub kernel: Kernel<SimStorage>,
    pub report: StartReport,
    pub capacity: u64,
    /// The mode [`Rig::open`] opens sessions in. Auto by default, where every
    /// tool of the test table but `publish`, `mail`, `open_session` and an
    /// edit outside the workspace is allowed (section 3.11).
    pub open_mode: Mode,
    pub next_id: u64,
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
        backend: (FakeBackend, FakeHandle),
        capacity: u64,
    ) -> Result<Self, StartError> {
        Self::start_on_at(storage, backend, capacity, 1_000)
    }

    /// As [`start_on`](Self::start_on), with the start at time `at`.
    pub fn start_on_at(
        storage: SimStorage,
        (backend, handle): (FakeBackend, FakeHandle),
        capacity: u64,
        at: u64,
    ) -> Result<Self, StartError> {
        enrol_default(&handle);
        let events = Recorder::default();
        let (transport, transport_handle) = FakeTransport::new();
        let random = FakeRandom::default();
        let (kernel, report) = Kernel::start(
            storage.clone(),
            DataDirLock::simulated(),
            FailStop::isolated(),
            config(capacity),
            Ports {
                custodian: Box::new(handle.custodian()),
                backend: Box::new(backend),
                observer: Box::new(events.clone()),
                transport: Box::new(transport),
                random: Box::new(random.clone()),
            },
            at,
        )?;
        Ok(Self {
            storage,
            backend: handle,
            events,
            transport: transport_handle,
            random,
            now: 2_000,
            kernel,
            report,
            capacity,
            open_mode: Mode::Auto,
            next_id: 0,
        })
    }

    /// As [`restart`](Self::restart), with the new kernel started at `at`,
    /// as after time down.
    pub fn restart_at(self, at: u64) -> Result<Self, StartError> {
        let storage = self.storage.clone();
        let capacity = self.capacity;
        let next_id = self.next_id;
        drop(self);
        let mut rig = Self::start_on_at(storage, FakeBackend::new(), capacity, at)?;
        rig.next_id = next_id;
        rig.now = at;
        Ok(rig)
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
            harness: HARNESS.to_owned(),
            account: ACCOUNT.to_owned(),
            model: MODEL.to_owned(),
            instructions: Digest::of(b"instructions"),
            mode: self.open_mode,
            overrides: BTreeSet::new(),
            budget: 1000,
            grant_expiry: None,
            write_roots: BTreeSet::from([WORKSPACE.to_owned()]),
        };
        match self.send(json!({"method": "session.open", "config": cfg})) {
            Ok(Answer::Admitted(Receipt {
                admitted: mitzo_kernel::record::Admitted::Opened { session },
                ..
            })) => session,
            other => panic!("open: {other:?}"),
        }
    }

    /// Revision 21: `session.serve`, as the owner.
    pub fn serve(
        &mut self,
        s: SessionId,
        name: &str,
        deliver: bool,
        restart: bool,
    ) -> Result<Answer, Refusal> {
        self.send(
            json!({"method": "session.serve", "session": s, "name": name,
            "deliver": deliver, "restart": restart}),
        )
    }

    /// Revision 21: grant the test service `deliver` and `restart` in `s`,
    /// which must be admitted. What revision 20's configured list gave.
    pub fn serve_seat(&mut self, s: SessionId) {
        let r = self.serve(s, SERVICE, true, true);
        assert!(matches!(r, Ok(Answer::Admitted(_))), "serve: {r:?}");
    }

    /// A mode change (section 3.9), which must be admitted.
    pub fn set_mode(&mut self, s: SessionId, mode: Mode) {
        let policy = self.session(s).policy;
        let r = self.send(
            json!({"method": "session.set_mode", "session": s, "expect_policy": policy,
            "mode": mode}),
        );
        assert!(matches!(r, Ok(Answer::Admitted(_))), "set_mode: {r:?}");
    }

    pub fn open_ready(&mut self) -> SessionId {
        let s = self.open();
        let i = self.session(s).instance;
        self.ready(s, i);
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

impl Rig {
    /// Row S2: the adapter reports its whole launch handshake complete.
    pub fn ready(&mut self, s: SessionId, i: InstanceNo) {
        self.kernel
            .harness(s, i, HarnessEvent::Ready, self.now)
            .expect("ready");
    }

    /// A kernel whose manifest declares `interrupt_stops_tools` off.
    pub fn with_interrupt_off() -> Self {
        let storage = SimStorage::new();
        Self::start_with_config(storage, |c| {
            c.manifests.insert(HARNESS.to_owned(), test_manifest(false));
        })
    }

    /// A kernel whose sessions are given the test network's grant, with the
    /// test App enrolled.
    pub fn with_network() -> Self {
        let rig = Self::start_with_config(SimStorage::new(), with_network);
        rig.backend.script(|s| {
            s.accounts
                .insert(APP_LABEL.to_owned(), Account::usable("github-app"));
        });
        rig
    }

    pub fn start_with_config(storage: SimStorage, f: impl FnOnce(&mut Config)) -> Self {
        let events = Recorder::default();
        let (transport, transport_handle) = FakeTransport::new();
        let random = FakeRandom::default();
        let (backend, handle) = FakeBackend::new();
        enrol_default(&handle);
        let mut cfg = config(ROOMY);
        f(&mut cfg);
        let (kernel, report) = Kernel::start(
            storage.clone(),
            DataDirLock::simulated(),
            FailStop::isolated(),
            cfg,
            Ports {
                custodian: Box::new(handle.custodian()),
                backend: Box::new(backend),
                observer: Box::new(events.clone()),
                transport: Box::new(transport),
                random: Box::new(random.clone()),
            },
            1_000,
        )
        .expect("starts");
        Self {
            storage,
            backend: handle,
            events,
            transport: transport_handle,
            random,
            now: 2_000,
            kernel,
            report,
            capacity: ROOMY,
            open_mode: Mode::Auto,
            next_id: 0,
        }
    }
}
