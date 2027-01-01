//! Fakes for tests and for the judge's kernel adapter: a backend that records
//! every call and answers as told, and an observer that keeps every step.
//!
//! No process is started and no network is used.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::ids::{InstanceNo, Position, ProviderName, SessionId};
use crate::network::GITHUB_APP_TOKEN;
use crate::op::ConnectionId;
use crate::ports::{
    Account, AccountState, Backend, BackendError, ContainOutcome, CredentialBlock,
    CredentialProfile, Custodian, Delivery, Dest, IssueError, IssueRequest, Outbound, RandomSource,
    RandomUnavailable, Secret, SelfTestReport, StatusError, StepObserver, Transport,
};
use crate::record::UpstreamReason;
use crate::record::{Digest, LaunchParams, Step};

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
    /// `reenrol`.
    Reenrol(SessionId, InstanceNo),
    /// The custodian's `credential.issue` (section 4.3).
    Issue(SessionId, InstanceNo, CredentialProfile),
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
    /// If set, `reserve` names it, followed by `/<session>`, as the
    /// session's working directory ([`LaunchParams::WORK_DIR`]).
    pub work_dir: Option<String>,
    /// What `recover` returns.
    pub recover: ContainOutcome,
    /// `cleanup` fails.
    pub cleanup_fails: bool,
    /// What the self-test reports as unbound.
    pub unbound: Vec<String>,
    /// The custodian's enrolled credentials, by label (section 4.3).
    pub accounts: BTreeMap<String, Account>,
    /// If set, every `credential.issue` fails with it.
    pub issue_fails: Option<IssueError>,
    /// If set, issued blocks carry this kind, whatever is enrolled.
    pub issue_kind: Option<String>,
    /// If set, issued blocks are for this profile, whatever was asked.
    pub issue_profile: Option<CredentialProfile>,
    /// If set, issued blocks carry this expiry, whatever is enrolled.
    pub issue_expiry: Option<u64>,
    /// When an issued installation token expires, unless `issue_expiry` says
    /// otherwise. The App it is minted for never does.
    pub token_expiry: Option<u64>,
    /// `account.status` cannot reach the custodian.
    pub status_fails: bool,
}

impl Default for FakeScript {
    fn default() -> Self {
        Self {
            self_test_passes: true,
            reserve_fails: false,
            work_dir: None,
            recover: ContainOutcome::Quiesced,
            cleanup_fails: false,
            unbound: Vec::new(),
            accounts: BTreeMap::new(),
            issue_fails: None,
            issue_kind: None,
            issue_profile: None,
            issue_expiry: None,
            token_expiry: Some(3_600_000),
            status_fails: false,
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    script: FakeScript,
    calls: Vec<BackendCall>,
    next_port: u32,
    handed: Vec<(SessionId, InstanceNo, Vec<CredentialBlock>)>,
    issues: Vec<IssueRequest>,
    reenrolled: Vec<(SessionId, InstanceNo, CredentialBlock)>,
    roots: Vec<(SessionId, InstanceNo, BTreeSet<String>)>,
    instructions: Vec<(SessionId, InstanceNo, Digest)>,
    before_issue: IssueHook,
}

/// A test's one-shot action, run as the next `credential.issue` is answered:
/// for example, arming a storage fault for the step that records it.
#[derive(Default)]
struct IssueHook(Option<Box<dyn FnOnce() + Send>>);

impl std::fmt::Debug for IssueHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "IssueHook(armed)"
        } else {
            "IssueHook(none)"
        })
    }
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

    /// Every `credential.issue` in full, in order.
    pub fn issues(&self) -> Vec<IssueRequest> {
        self.inner().issues.clone()
    }

    /// The blocks handed to running launches (`reenrol`), in order.
    pub fn reenrolled(&self) -> Vec<(SessionId, InstanceNo, CredentialBlock)> {
        self.inner().reenrolled.clone()
    }

    /// The credential blocks handed to each launch, in order.
    pub fn handed(&self) -> Vec<(SessionId, InstanceNo, Vec<CredentialBlock>)> {
        self.inner().handed.clone()
    }

    /// The grant write roots handed to each launch, in order.
    pub fn launch_roots(&self) -> Vec<(SessionId, InstanceNo, BTreeSet<String>)> {
        self.inner().roots.clone()
    }

    /// The instructions digest handed to each launch, in order.
    pub fn launch_instructions(&self) -> Vec<(SessionId, InstanceNo, Digest)> {
        self.inner().instructions.clone()
    }

    /// Run `f` once, as the next `credential.issue` is answered.
    pub fn before_next_issue(&self, f: impl FnOnce() + Send + 'static) {
        self.inner().before_issue = IssueHook(Some(Box::new(f)));
    }

    /// A custodian answering from this handle's script, logging its issues
    /// among the backend's calls.
    pub fn custodian(&self) -> FakeCustodian {
        FakeCustodian(self.clone())
    }
}

/// A custodian that answers from a [`FakeScript`]. A block's value is a
/// fixed test string, never a real credential.
#[derive(Debug, Clone)]
pub struct FakeCustodian(FakeHandle);

impl Custodian for FakeCustodian {
    fn labels(&mut self) -> Result<BTreeSet<String>, StatusError> {
        let i = self.0.inner();
        if i.script.status_fails {
            return Err(StatusError("helper did not answer".into()));
        }
        Ok(i.script.accounts.keys().cloned().collect())
    }

    fn status(&mut self, label: &str) -> Result<Account, StatusError> {
        let i = self.0.inner();
        if i.script.status_fails {
            return Err(StatusError("helper did not answer".into()));
        }
        Ok(i.script
            .accounts
            .get(label)
            .cloned()
            .unwrap_or_else(Account::not_enrolled))
    }

    fn issue(&mut self, request: &IssueRequest) -> Result<CredentialBlock, IssueError> {
        // Run outside the lock: the hook may touch anything but this fake.
        let hook = self.0.inner().before_issue.0.take();
        if let Some(f) = hook {
            f();
        }
        let mut i = self.0.inner();
        i.calls.push(BackendCall::Issue(
            request.session,
            request.instance,
            request.profile,
        ));
        i.issues.push(request.clone());
        if let Some(e) = &i.script.issue_fails {
            return Err(e.clone());
        }
        let Some(a) = i.script.accounts.get(&request.label) else {
            return Err(IssueError::Refused(UpstreamReason::CredentialRefused));
        };
        if a.state != AccountState::Usable {
            return Err(IssueError::Refused(UpstreamReason::CredentialExpired));
        }
        Ok(CredentialBlock {
            profile: i.script.issue_profile.unwrap_or(request.profile),
            kind: i
                .script
                .issue_kind
                .clone()
                .unwrap_or_else(|| match request.profile {
                    CredentialProfile::Model => a.kind.clone(),
                    CredentialProfile::Github => GITHUB_APP_TOKEN.to_owned(),
                }),
            expiry: i.script.issue_expiry.or(match request.profile {
                CredentialProfile::Model => a.expiry,
                CredentialProfile::Github => i.script.token_expiry,
            }),
            metadata: BTreeMap::new(),
            credential: a.credential,
            value: Secret::new(format!("fake-value-{}", request.label)),
        })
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
        if let Some(w) = &i.script.work_dir {
            p.values
                .insert(LaunchParams::WORK_DIR.into(), format!("{w}/{session}"));
        }
        p.reservation = Some(r);
        p.marker_dir = Some(format!("markers/{session}"));
        Ok(p)
    }

    fn largest_launch(&self) -> LaunchParams {
        let s = SessionId(u64::MAX);
        let mut p = LaunchParams::default();
        p.values
            .insert("profile".into(), format!("fake-{s}-{}", InstanceNo(1)));
        if let Some(w) = &self.0.inner().script.work_dir {
            p.values
                .insert(LaunchParams::WORK_DIR.into(), format!("{w}/{s}"));
        }
        p.reservation = Some(u16::MAX.to_string());
        p.marker_dir = Some(format!("markers/{s}"));
        p
    }

    fn unreserve(&mut self, params: &LaunchParams) {
        self.log(BackendCall::Unreserve(params.reservation.clone()));
    }

    fn launch(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        _: &LaunchParams,
        credentials: &[CredentialBlock],
        write_roots: &BTreeSet<String>,
        instructions: Digest,
    ) {
        let mut i = self.0.inner();
        i.calls.push(BackendCall::Launch(session, instance));
        i.handed.push((session, instance, credentials.to_vec()));
        i.roots.push((session, instance, write_roots.clone()));
        i.instructions.push((session, instance, instructions));
    }

    fn reenrol(&mut self, session: SessionId, instance: InstanceNo, block: &CredentialBlock) {
        let mut i = self.0.inner();
        i.calls.push(BackendCall::Reenrol(session, instance));
        i.reenrolled.push((session, instance, block.clone()));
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

type Recorded = (
    Vec<(Position, Step)>,
    Vec<Vec<SessionId>>,
    Vec<(Position, Step)>,
);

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

    /// Every step a start replayed, in order.
    pub fn replayed(&self) -> Vec<(Position, Step)> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).2.clone()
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

    fn replayed(&mut self, position: Position, step: &Step) {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .2
            .push((position, step.clone()));
    }
}

// ---- Transport ----------------------------------------------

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
