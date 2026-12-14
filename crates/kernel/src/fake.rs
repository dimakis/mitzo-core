//! Fakes for tests and for the judge's kernel adapter: a backend that records
//! every call and answers as told, and an observer that keeps every step.
//!
//! No process is started and no network is used.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::ids::{InstanceNo, Position, ProviderName, SessionId, ToolName};
use crate::op::ConnectionId;
use crate::ports::{
    Backend, BackendError, ContainOutcome, Decision, Delivery, Dest, Outbound, Policy, PolicyView,
    RandomSource, RandomUnavailable, SelfTestReport, StepObserver, Transport,
};
use crate::record::{LaunchParams, Step};

/// A call the kernel made on the backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendCall {
    /// `self_test`, with the quarantined reservations it was given.
    SelfTest(Vec<String>),
    /// `reserve`; the reservation handed out, if any.
    Reserve(SessionId, InstanceNo, Option<String>),
    /// `unreserve`.
    Unreserve(Option<String>),
    /// `launch`.
    Launch(SessionId, InstanceNo),
    /// `stop`.
    Stop(SessionId, InstanceNo),
    /// `recover`.
    Recover(SessionId, InstanceNo),
    /// `cleanup`.
    Cleanup(SessionId, InstanceNo),
    /// `release`.
    Release(Option<String>),
    /// `kill_all`.
    KillAll,
}

/// How the fake answers.
#[derive(Debug, Clone)]
pub struct FakeScript {
    /// The self-test passes.
    pub self_test_passes: bool,
    /// `reserve` fails.
    pub reserve_fails: bool,
    /// What `recover` returns.
    pub recover: ContainOutcome,
    /// `cleanup` fails.
    pub cleanup_fails: bool,
    /// What the self-test reports as unbound.
    pub unbound: Vec<String>,
}

impl Default for FakeScript {
    fn default() -> Self {
        Self {
            self_test_passes: true,
            reserve_fails: false,
            recover: ContainOutcome::Quiesced,
            cleanup_fails: false,
            unbound: Vec::new(),
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    script: FakeScript,
    calls: Vec<BackendCall>,
    next_port: u32,
}

/// The test's handle on a [`FakeBackend`]: script it and read its calls.
#[derive(Debug, Clone, Default)]
pub struct FakeHandle(Arc<Mutex<Inner>>);

impl FakeHandle {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Change how the fake answers.
    pub fn script(&self, f: impl FnOnce(&mut FakeScript)) {
        f(&mut self.inner().script);
    }

    /// Every call so far.
    pub fn calls(&self) -> Vec<BackendCall> {
        self.inner().calls.clone()
    }

    /// Forget the calls so far.
    pub fn clear(&self) {
        self.inner().calls.clear();
    }
}

/// A backend that starts nothing.
#[derive(Debug, Clone, Default)]
pub struct FakeBackend(FakeHandle);

impl FakeBackend {
    /// A fake and its handle.
    pub fn new() -> (Self, FakeHandle) {
        let h = FakeHandle::default();
        h.inner().next_port = 40000;
        (Self(h.clone()), h)
    }

    fn log(&self, c: BackendCall) {
        self.0.inner().calls.push(c);
    }
}

impl Backend for FakeBackend {
    fn kind(&self) -> &str {
        "fake"
    }

    fn self_test(&mut self, quarantined: &[String]) -> SelfTestReport {
        self.log(BackendCall::SelfTest(quarantined.to_vec()));
        // One guard: the script's mutex is not reentrant.
        let inner = self.0.inner();
        SelfTestReport {
            passed: inner.script.self_test_passes,
            unbound: inner.script.unbound.clone(),
        }
    }

    fn reserve(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        quarantined: &[String],
    ) -> Result<LaunchParams, BackendError> {
        let mut i = self.0.inner();
        if i.script.reserve_fails {
            i.calls.push(BackendCall::Reserve(session, instance, None));
            return Err(BackendError("no reservation".into()));
        }
        let mut port = i.next_port;
        while quarantined.contains(&port.to_string()) {
            port += 1;
        }
        i.next_port = port + 1;
        let r = port.to_string();
        i.calls
            .push(BackendCall::Reserve(session, instance, Some(r.clone())));
        let mut p = LaunchParams::default();
        p.values
            .insert("profile".into(), format!("fake-{session}-{instance}"));
        p.reservation = Some(r);
        Ok(p)
    }

    fn unreserve(&mut self, params: &LaunchParams) {
        self.log(BackendCall::Unreserve(params.reservation.clone()));
    }

    fn launch(&mut self, session: SessionId, instance: InstanceNo, _: &LaunchParams) {
        self.log(BackendCall::Launch(session, instance));
    }

    fn stop(&mut self, session: SessionId, instance: InstanceNo) {
        self.log(BackendCall::Stop(session, instance));
    }

    fn recover(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        _: &LaunchParams,
    ) -> ContainOutcome {
        self.log(BackendCall::Recover(session, instance));
        self.0.inner().script.recover.clone()
    }

    fn cleanup(&mut self, session: SessionId, instance: InstanceNo) -> Result<(), BackendError> {
        self.log(BackendCall::Cleanup(session, instance));
        if self.0.inner().script.cleanup_fails {
            Err(BackendError("markers stayed".into()))
        } else {
            Ok(())
        }
    }

    fn release(&mut self, params: &LaunchParams) {
        self.log(BackendCall::Release(params.reservation.clone()));
    }

    fn kill_all(&mut self) {
        self.log(BackendCall::KillAll);
    }
}

type Recorded = (Vec<(Position, Step)>, Vec<Vec<SessionId>>);

/// An observer that keeps every durable step.
#[derive(Debug, Clone, Default)]
pub struct Recorder(Arc<Mutex<Recorded>>);

impl Recorder {
    /// Every durable step, in order.
    pub fn steps(&self) -> Vec<(Position, Step)> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).0.clone()
    }

    /// Every fail-stop notice.
    pub fn storage_failures(&self) -> Vec<Vec<SessionId>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).1.clone()
    }
}

impl StepObserver for Recorder {
    fn durable(&mut self, position: Position, step: &Step) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .0
            .push((position, step.clone()));
    }

    fn storage_failed(&mut self, sessions: &[SessionId]) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .1
            .push(sessions.to_vec());
    }
}

// ---- Transport and policy ----------------------------------------------

/// One action a [`FakeTransport`] took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentAction {
    /// The session.
    pub session: SessionId,
    /// Where it went.
    pub dest: Dest,
    /// What it was.
    pub action: Outbound,
}

#[derive(Debug, Default)]
struct TransportInner {
    sent: Vec<SentAction>,
    full: BTreeSet<Dest>,
    dropped: Vec<(ProviderName, ConnectionId)>,
}

/// The test's handle on a [`FakeTransport`].
#[derive(Debug, Clone, Default)]
pub struct TransportHandle(Arc<Mutex<TransportInner>>);

impl TransportHandle {
    fn inner(&self) -> MutexGuard<'_, TransportInner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Every action taken, in order.
    pub fn sent(&self) -> Vec<SentAction> {
        self.inner().sent.clone()
    }

    /// Make `dest` refuse everything (a peer that stopped reading), or take
    /// again.
    pub fn set_full(&self, dest: Dest, full: bool) {
        let mut i = self.inner();
        if full {
            i.full.insert(dest);
        } else {
            i.full.remove(&dest);
        }
    }

    /// Connections the kernel dropped.
    pub fn dropped(&self) -> Vec<(ProviderName, ConnectionId)> {
        self.inner().dropped.clone()
    }

    /// Forget what was sent so far.
    pub fn clear(&self) {
        self.inner().sent.clear();
    }
}

/// A transport that records everything and takes it unless told a
/// destination is full.
#[derive(Debug, Clone, Default)]
pub struct FakeTransport(TransportHandle);

impl FakeTransport {
    /// A fake and its handle.
    pub fn new() -> (Self, TransportHandle) {
        let h = TransportHandle::default();
        (Self(h.clone()), h)
    }
}

impl Transport for FakeTransport {
    fn try_send(&mut self, session: SessionId, dest: &Dest, action: &Outbound) -> Delivery {
        let mut i = self.0.inner();
        if i.full.contains(dest) {
            return Delivery::Full;
        }
        i.sent.push(SentAction {
            session,
            dest: dest.clone(),
            action: action.clone(),
        });
        Delivery::Sent
    }

    fn drop_connection(&mut self, provider: &ProviderName, connection: ConnectionId) {
        self.0.inner().dropped.push((provider.clone(), connection));
    }
}

/// A policy decided per tool by the test; tools it does not name are
/// allowed.
#[derive(Debug, Clone, Default)]
pub struct FakePolicy(Arc<Mutex<BTreeMap<ToolName, Decision>>>);

impl FakePolicy {
    /// Decide `tool` this way from now on.
    pub fn set(&self, tool: &str, decision: Decision) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(ToolName::new(tool), decision);
    }
}

impl Policy for FakePolicy {
    fn decide(&self, view: &PolicyView<'_>) -> Decision {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(view.tool)
            .cloned()
            .unwrap_or(Decision::Allow)
    }
}

/// A deterministic random source for tests (section 2, "Turn ID"): values
/// the test queues come first; then a fixed sequence, or a failure if the
/// test says the source is broken.
#[derive(Debug, Clone, Default)]
pub struct FakeRandom(Arc<Mutex<RandomInner>>);

#[derive(Debug, Default)]
struct RandomInner {
    queued: VecDeque<u128>,
    next: u128,
    broken: bool,
    draws: u64,
}

impl FakeRandom {
    fn inner(&self) -> MutexGuard<'_, RandomInner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Draw these values next, in order.
    pub fn queue(&self, values: &[u128]) {
        self.inner().queued.extend(values.iter().copied());
    }

    /// Make every draw fail, or succeed again.
    pub fn set_broken(&self, broken: bool) {
        self.inner().broken = broken;
    }

    /// How many draws were made.
    pub fn draws(&self) -> u64 {
        self.inner().draws
    }
}

impl RandomSource for FakeRandom {
    /// Queued values are given as the turn ID they become: `TurnId(v)` is
    /// the big-endian bytes of `v`, as the frame writes them.
    fn draw(&mut self) -> Result<[u8; 16], RandomUnavailable> {
        let mut i = self.inner();
        i.draws += 1;
        if i.broken {
            return Err(RandomUnavailable);
        }
        if let Some(v) = i.queued.pop_front() {
            return Ok(v.to_be_bytes());
        }
        // A fixed, spread-out sequence: distinct values, never a counter a
        // test could confuse with a sequence number.
        i.next = i
            .next
            .wrapping_add(0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c835);
        Ok(i.next.to_be_bytes())
    }
}
