//! A kernel on simulated storage with the fake backend.

#![allow(dead_code)]

use std::collections::BTreeSet;

use mitzo_journal::FailStop;
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::fake::{FakeBackend, FakeHandle, Recorder};
use mitzo_kernel::ids::{Generation, OwnerId, SessionId, SessionRevision};
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::record::{Digest, Mode, Receipt, SessionConfig};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Answer, Caller, Config, Kernel, Refusal, StartError, StartReport};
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
    }
}

#[derive(Debug)]
pub struct Rig {
    pub storage: SimStorage,
    pub backend: FakeHandle,
    pub events: Recorder,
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
        let (kernel, report) = Kernel::start(
            storage.clone(),
            DataDirLock::simulated(),
            FailStop::isolated(),
            config(capacity),
            Box::new(backend),
            Box::new(events.clone()),
            1_000,
        )?;
        Ok(Self {
            storage,
            backend: handle,
            events,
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
        drop(self);
        let (b, h) = FakeBackend::new();
        f(&h);
        let mut rig = Self::start_on(storage, (b, h), capacity)?;
        // Command IDs are never reused: the dedup table outlives the kernel.
        rig.next_id = next_id;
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
        self.kernel.command(caller, &raw, 2_000)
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
        self.kernel.launch_ready(s, i, 2_000).expect("ready");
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
