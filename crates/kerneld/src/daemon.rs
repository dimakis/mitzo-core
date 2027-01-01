//! The daemon: the kernel on its own thread with its log on disk, the event
//! publisher, the transport, and the credential watch.
//!
//! - **One thread owns the kernel.** Every command, tick and backend report
//!   is a message to it, so the kernel's steps are serialized and its ports
//!   need not be shared.
//! - **The log is the only record** (brief section 6). The daemon keeps no
//!   state of its own beyond memory rebuilt from the log at each start: the
//!   events are mapped from the steps the kernel replays, then from each
//!   step as it becomes durable.
//! - **A receipt is returned only once its record is durable** and its
//!   events can be read: the kernel answers a command after its step's
//!   flush and after the publisher has the step.
//! - **Deadlines and expiries are applied every tick**, however many
//!   requests arrive meanwhile.
//! - **Nothing is re-run after a restart**: a start is the kernel's own
//!   steps R0 to R5a; the daemon sends nothing on anyone's behalf.
//! - **A disconnection changes no session**: the transport never composes a
//!   command.
//! - **Fail closed on a step that cannot be mapped** (the seat's decision):
//!   the publisher stops there, reads and subscriptions past it get
//!   `read_failed`, a structured diagnostic names the step, and commands
//!   keep running.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mitzo_client_events::{CredentialRef, Hub, HubConfig, ReadRules, SourceError};
use mitzo_client_transport::account::{
    AccountCredential, AddKeyParams, AddKeyRefusal, AddKeyRefusalCode, AddKeyResult,
    ChangeKeyRefusal, ChangeKeyRefusalCode, ChangeMember, Member, RemoveKeyParams, RemoveKeyResult,
    ReplaceKeyParams, ReplaceKeyResult,
};
use mitzo_client_transport::client::CLIENT_MAX_LINE;
use mitzo_client_transport::ids::GeneralId;
use mitzo_client_transport::provider::ProviderService;
use mitzo_client_transport::state::{StateRequest, StateResult};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandResult, ReadRefusal as WireReadRefusal,
    ReadRefusalCode,
};
use mitzo_client_transport::{Authenticated, Server, ServerConfig, Service};
use mitzo_journal::{FailStop, FileStorage};
use mitzo_kernel::admission::{Answer, Caller, Refusal};
use mitzo_kernel::ids::{CredentialRef as KernelCredential, Position, ProviderName, SessionId};
use mitzo_kernel::log::{DataDirLock, LockError};
use mitzo_kernel::ports::{
    AccountState, AddedBy, Backend, Custodian, RandomSource, StepObserver, Transport,
};
use mitzo_kernel::record::{Record, Step};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Config, Kernel, Ports, StartError, StartReport};

use crate::convert;
use crate::credentials;
use crate::custodian::{
    AccountError, AccountStore, AddError, ChangeError, Enrolment, Fingerprint, Named, Replacement,
};
use crate::events::Mapper;
use crate::providers::{Links, ProviderTransport, Providers};
use crate::source::EventStore;
use crate::state::{self, credential_ref, kernel_credential};

/// The socket's name in the data directory.
pub const SOCKET: &str = "kernel.sock";
/// The journal's directory in the data directory.
pub const JOURNAL: &str = "journal";

/// A daemon diagnostic: stage, stable code, and the session and step it is
/// about. Never content, never a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The failing stage.
    pub stage: &'static str,
    /// A stable code.
    pub code: &'static str,
    /// The session, in its wire form.
    pub session: Option<String>,
    /// The journal position of the step.
    pub step: Option<u64>,
    /// What went wrong.
    pub detail: String,
}

/// Where diagnostics go.
pub type DiagnosticSink = Arc<dyn Fn(Diagnostic) + Send + Sync>;

/// The kernel's effects other than its log and its observer.
pub struct Effects {
    /// Runs and contains sessions.
    pub backend: Box<dyn Backend + Send>,
    /// Carries actions out of the send gates to the harness. A provider's
    /// go to its connection, which the daemon holds itself.
    pub transport: Box<dyn Transport + Send>,
    /// Draws input identifiers.
    pub random: Box<dyn RandomSource + Send>,
    /// The enrolment interface: account status and credential issue.
    pub custodian: Box<dyn Custodian + Send>,
}

impl std::fmt::Debug for Effects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Effects").finish_non_exhaustive()
    }
}

/// Makes the effects on the kernel's own thread, given a handle to that
/// thread: the backend's and the harness driver's reports go back into the
/// kernel through it ([`KernelHandle::drive`]), from their own threads.
pub type EffectsFactory = Box<dyn FnOnce(KernelHandle) -> Effects + Send>;

/// The clock: milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The system clock.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        let since = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_else(|e| unreachable!("the clock is after 1970: {e}"));
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// How the daemon runs.
pub struct Options {
    /// The data directory: the journal, the credential store, the socket and
    /// the lock. It must be the owner's alone.
    pub data_dir: PathBuf,
    /// The kernel's configuration.
    pub kernel: Config,
    /// The hub's limits.
    pub hub: HubConfig,
    /// The transport's limits.
    pub server: ServerConfig,
    /// How often deadlines and expiries are applied when nothing else
    /// happens.
    pub tick: Duration,
    /// How often the credential store is read for removals.
    pub credential_poll: Duration,
    /// The fail-stop latch (the process's, except in tests).
    pub latch: FailStop,
    /// The clock.
    pub clock: Clock,
    /// Where diagnostics go.
    pub diagnostics: DiagnosticSink,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

/// Why the daemon did not start.
#[derive(Debug)]
pub enum DaemonError {
    /// The data directory could not be made or read.
    DataDir(io::Error),
    /// The data directory is readable or writable by others.
    NotPrivate(PathBuf),
    /// Another kernel holds the data directory (step R0: exit).
    Locked,
    /// The lock could not be taken.
    Lock(io::Error),
    /// The kernel's start admitted nothing.
    Start(StartError),
    /// A thread could not be started.
    Thread(io::Error),
    /// The socket could not be bound.
    Socket(io::Error),
    /// The kernel's thread ended before it reported its start.
    KernelLost,
    /// A channel to the clients cannot carry the largest event there can be
    /// (sections 3.8 and 3.12).
    Limits(String),
}

impl std::fmt::Display for DaemonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DataDir(e) => write!(f, "data directory: {e}"),
            Self::NotPrivate(p) => write!(
                f,
                "data directory {} is readable or writable by others; make it 0700",
                p.display()
            ),
            Self::Locked => f.write_str("another kernel holds the data directory"),
            Self::Lock(e) => write!(f, "data directory lock: {e}"),
            Self::Start(e) => write!(f, "kernel start: {e}"),
            Self::Thread(e) => write!(f, "thread: {e}"),
            Self::Socket(e) => write!(f, "socket: {e}"),
            Self::KernelLost => f.write_str("the kernel's thread ended during its start"),
            Self::Limits(e) => write!(f, "limits: {e}"),
        }
    }
}

impl std::error::Error for DaemonError {}

/// Something to do with the kernel, on its thread.
pub type Drive = Box<dyn FnOnce(&mut Kernel<FileStorage>, u64) + Send>;

enum Req {
    Command {
        caller: Caller,
        raw: Vec<u8>,
        reply: Sender<Result<Answer, Refusal>>,
    },
    Drive(Drive, Sender<()>),
    Stop,
}

/// The kernel's thread has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelGone;

/// A handle to the kernel's thread.
#[derive(Debug, Clone)]
pub struct KernelHandle {
    tx: Sender<Req>,
    generation: Arc<AtomicU64>,
}

impl std::fmt::Debug for Req {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Command { .. } => "Command",
            Self::Drive(..) => "Drive",
            Self::Stop => "Stop",
        })
    }
}

impl KernelHandle {
    /// A handle to no kernel thread: every call answers [`KernelGone`]. For
    /// effects made where nothing runs a kernel thread (`store rotate`),
    /// whose reports have nowhere to go.
    pub fn detached() -> Self {
        let (tx, _gone) = mpsc::channel();
        Self {
            tx,
            generation: Arc::default(),
        }
    }

    /// Admits a command (section 3.6). Returns once its step is durable, or
    /// with the refusal.
    pub fn command(
        &self,
        caller: Caller,
        raw: Vec<u8>,
    ) -> Result<Result<Answer, Refusal>, KernelGone> {
        let (reply, rx) = mpsc::channel();
        self.tx
            .send(Req::Command { caller, raw, reply })
            .map_err(|_| KernelGone)?;
        rx.recv().map_err(|_| KernelGone)
    }

    /// The current store generation, as of the kernel's last step. Read
    /// without the kernel's thread: authentication runs under the
    /// transport's connection lock, and the kernel's thread waits for the
    /// publisher, which takes that lock to tell clients of a fail-stop.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Runs `f` on the kernel's thread with the clock's time: a backend's
    /// report, a harness event. Returns once it has run and the events of
    /// the steps it wrote can be read, as a command's receipt does.
    pub fn drive(&self, f: Drive) -> Result<(), KernelGone> {
        let (done, rx) = mpsc::channel::<()>();
        self.tx.send(Req::Drive(f, done)).map_err(|_| KernelGone)?;
        rx.recv().map_err(|_| KernelGone)
    }

    /// As [`KernelHandle::drive`], without waiting for `f` to run. What one
    /// thread posts and drives runs in the order it was sent.
    pub fn post(&self, f: Drive) -> Result<(), KernelGone> {
        let (done, _unheard) = mpsc::channel::<()>();
        self.tx.send(Req::Drive(f, done)).map_err(|_| KernelGone)
    }
}

/// What the kernel's observer hands the publisher.
enum Note {
    Step(Position, Box<Step>, Origin),
    StorageFailed,
    Barrier(Sender<()>),
}

/// Whether a step was written now or replayed at a start.
#[derive(Debug, Clone, Copy)]
enum Origin {
    Live,
    Replayed,
}

/// The kernel's observer: hands every step to the publisher and never
/// blocks or calls back into the kernel.
struct ChannelObserver {
    tx: Sender<Note>,
    diag: DiagnosticSink,
}

impl ChannelObserver {
    fn send(&self, note: Note) {
        if self.tx.send(note).is_err() {
            (self.diag)(Diagnostic {
                stage: "observer",
                code: "publisher_gone",
                session: None,
                step: None,
                detail: "the event publisher has ended; this step reaches no client".into(),
            });
        }
    }
}

impl StepObserver for ChannelObserver {
    fn durable(&mut self, position: Position, step: &Step) {
        self.send(Note::Step(position, Box::new(step.clone()), Origin::Live));
    }

    fn replayed(&mut self, position: Position, step: &Step) {
        self.send(Note::Step(
            position,
            Box::new(step.clone()),
            Origin::Replayed,
        ));
    }

    fn storage_failed(&mut self, _sessions: &[SessionId]) {
        self.send(Note::StorageFailed);
    }
}

/// The transport's service: credentials and commands.
struct KernelService {
    kernel: KernelHandle,
    store: Arc<EventStore>,
    creds: credentials::Store,
    accounts: AccountStore,
    clock: Clock,
    owner: GeneralId,
    issued: Issued,
    /// The providers `kerneld.json` names.
    configured: BTreeSet<ProviderName>,
    providers: Providers,
    diag: DiagnosticSink,
}

/// The credentials connections have authenticated with: the watch closes
/// those no longer in the store.
type Issued = Arc<Mutex<BTreeSet<u64>>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sets its flag when dropped: when the kernel's thread ends, however it
/// ends.
struct Ended(Arc<AtomicBool>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Service for KernelService {
    fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated> {
        let key = match self.creds.check(caller, credential) {
            Ok(k) => k?,
            Err(e) => {
                (self.diag)(Diagnostic {
                    stage: "authenticate",
                    code: "credential_store",
                    session: None,
                    step: None,
                    detail: e.to_string(),
                });
                return None;
            }
        };
        if let CallerName::Provider(name) = caller
            && !self.configured.contains(&ProviderName::new(name.as_str()))
        {
            (self.diag)(Diagnostic {
                stage: "authenticate",
                code: "provider_not_configured",
                session: None,
                step: None,
                detail: format!("kerneld.json providers does not name {name}"),
            });
            return None;
        }
        let generation = self.kernel.generation();
        // Recorded before the transport records the connection's key, both
        // under the transport's connection lock: a removal the watch sees
        // after this closes the connection.
        lock(&self.issued).insert(key.0);
        Some(Authenticated {
            credential: key,
            owner: self.owner.clone(),
            generation,
        })
    }

    fn command(
        &self,
        caller: &CallerName,
        params: CommandParams,
    ) -> Result<CommandResult, CommandRefusal> {
        let raw = convert::envelope(params);
        match self.kernel.command(convert::caller(caller), raw) {
            Ok(answer) => convert::answer(answer),
            // The kernel stopped: it failed a durable write, or is shutting
            // down. Nothing was admitted on this call.
            Err(KernelGone) => Err(convert::refusal(Refusal::StorageFailed)),
        }
    }

    fn state(
        &self,
        caller: &CallerName,
        request: StateRequest,
    ) -> Result<StateResult, WireReadRefusal> {
        let kcaller = convert::caller(caller);
        let (tx, rx) = mpsc::channel();
        // On the kernel's thread, so the answer is the state at one step.
        // drive returns once the publisher has passed that step.
        let drive: Drive = Box::new(move |k, _now| {
            let _unheard = tx.send(state::answer(k, &kcaller, request));
        });
        let gone = || {
            (self.diag)(Diagnostic {
                stage: "state_read",
                code: "kernel_gone",
                session: None,
                step: None,
                detail: "the kernel's thread has ended; the read is refused read_failed".into(),
            });
            WireReadRefusal::bare(ReadRefusalCode::ReadFailed)
        };
        self.kernel.drive(drive).map_err(|KernelGone| gone())?;
        let (seq, answer) = rx.recv().map_err(|_| gone())??;
        Ok(StateResult {
            cursor: self.store.cursor_at(seq),
            answer,
        })
    }

    /// `account.add_key` (section 4.3, `ENROL-key`). The store is written
    /// here, on the connection's own thread, so the kernel never waits for
    /// the disk; then the kernel refreshes its view of the label. The write
    /// alone decides the answer. No diagnostic, here or in the kernel, holds
    /// the value. One about the write names none of the params; once the key
    /// is saved, the label names an account, and the kernel may say which
    /// account it could not look up.
    fn add_key(&self, params: AddKeyParams) -> Result<AddKeyResult, AddKeyRefusal> {
        let AddKeyParams {
            label,
            kind,
            models,
            value,
        } = params;
        let enrolment = Enrolment {
            kind: kind.as_str().to_owned(),
            models: models.unwrap_or_default().into_iter().collect(),
            expiry_ms: None,
            value,
        };
        let written = self.accounts.add(&label, &enrolment, (self.clock)());
        drop(enrolment);
        let failed = |code, name, detail: String| {
            (self.diag)(Diagnostic {
                stage: "add_key",
                code: name,
                session: None,
                step: None,
                detail,
            });
            Err(AddKeyRefusal::bare(code))
        };
        match written {
            Ok(credential) => Ok(self.added(label, credential)),
            Err(AddError::Label) => Err(AddKeyRefusal::invalid(Some(Member::Label))),
            Err(AddError::Kind) => Err(AddKeyRefusal::invalid(Some(Member::Kind))),
            Err(AddError::Value) => Err(AddKeyRefusal::invalid(Some(Member::Value))),
            Err(AddError::LabelInUse(None)) => {
                Err(AddKeyRefusal::bare(AddKeyRefusalCode::LabelInUse))
            }
            Err(AddError::LabelInUse(Some(e))) => failed(
                AddKeyRefusalCode::LabelInUse,
                "unfinished_file_left",
                e.to_string(),
            ),
            Err(AddError::NotSaved(e)) => failed(
                AddKeyRefusalCode::StoreFailed,
                "store_failed",
                e.to_string(),
            ),
            Err(AddError::Unknown(e)) => failed(
                AddKeyRefusalCode::StoreUnknown,
                "store_unknown",
                e.to_string(),
            ),
        }
    }

    /// `account.replace_key` (section 4.3, `ENROL-change`): like
    /// [`add_key`](Self::add_key), the store's write alone decides the
    /// answer, and no diagnostic holds the value or names a param.
    fn replace_key(&self, params: ReplaceKeyParams) -> Result<ReplaceKeyResult, ChangeKeyRefusal> {
        let ReplaceKeyParams {
            label,
            credential,
            models,
            value,
        } = params;
        let new = Replacement {
            models: models.map(|m| m.into_iter().collect()),
            expiry_ms: None,
            value,
        };
        let credential = self
            .accounts
            .replace(
                &label,
                kernel_credential(credential),
                new,
                (self.clock)(),
                AddedBy::Client,
            )
            .and_then(|c| match credential_ref(c) {
                CredentialRef::Id(id) => Ok(id),
                CredentialRef::None => Err(ChangeError::Unknown(AccountError::Random(
                    "the replaced key has none".into(),
                ))),
            })
            .map_err(|e| self.not_changed("replace_key", e))?;
        self.refresh(label);
        Ok(ReplaceKeyResult { credential })
    }

    /// `account.remove_key` (section 4.3, `ENROL-change`), of a credential or
    /// of an account whose file cannot be used (`ENROL-unreadable`).
    fn remove_key(&self, params: RemoveKeyParams) -> Result<RemoveKeyResult, ChangeKeyRefusal> {
        let RemoveKeyParams { label, credential } = params;
        let named = match credential {
            AccountCredential::Held(c) => Named::Credential(kernel_credential(c)),
            AccountCredential::Unreadable => Named::Unreadable,
        };
        self.accounts
            .remove(&label, named, AddedBy::Client)
            .map_err(|e| self.not_changed("remove_key", e))?;
        self.refresh(label);
        Ok(RemoveKeyResult {})
    }

    fn providers(&self) -> Option<&dyn ProviderService> {
        Some(&self.providers)
    }
}

impl KernelService {
    /// Refreshes the kernel's view of `label`, and says whether the account
    /// can be used now. The store has been written whatever happens here:
    /// without the kernel, or without the custodian's answer (which the
    /// kernel reports), the view is refreshed at the next accounts read or
    /// start.
    fn refresh(&self, label: String) -> bool {
        let (tx, rx) = mpsc::channel();
        let drive: Drive = Box::new(move |k, _now| {
            let usable = k.account_changed(&label)
                && k.accounts()
                    .get(&label)
                    .is_some_and(|a| a.state == AccountState::Usable);
            let _unheard = tx.send(usable);
        });
        self.kernel.drive(drive).is_ok() && rx.recv().unwrap_or(false)
    }

    /// The answer for a key that is saved. If it cannot be used yet, the
    /// answer says so.
    fn added(&self, label: String, credential: KernelCredential) -> AddKeyResult {
        AddKeyResult {
            ready: self.refresh(label),
            credential: match credential_ref(credential) {
                CredentialRef::Id(id) => Some(id),
                CredentialRef::None => None,
            },
        }
    }

    /// The refusal of a change, with a diagnostic where the store failed.
    fn not_changed(&self, stage: &'static str, e: ChangeError) -> ChangeKeyRefusal {
        use ChangeKeyRefusalCode as C;
        let (code, name, detail) = match e {
            ChangeError::Label => return ChangeKeyRefusal::invalid(Some(ChangeMember::Label)),
            ChangeError::Value => return ChangeKeyRefusal::invalid(Some(ChangeMember::Value)),
            ChangeError::Missing => return ChangeKeyRefusal::bare(C::AccountMissing),
            ChangeError::Kind => return ChangeKeyRefusal::bare(C::KindNotChangeable),
            ChangeError::Stale(_) => return ChangeKeyRefusal::bare(C::Stale),
            ChangeError::NotChanged(e) => (C::StoreFailed, "store_failed", e.to_string()),
            ChangeError::Unknown(e) => (C::StoreUnknown, "store_unknown", e.to_string()),
        };
        (self.diag)(Diagnostic {
            stage,
            code: name,
            session: None,
            step: None,
            detail,
        });
        ChangeKeyRefusal::bare(code)
    }
}

/// A running daemon.
pub struct Daemon {
    server: Server,
    hub: Hub,
    store: Arc<EventStore>,
    kernel: KernelHandle,
    report: StartReport,
    stop: Arc<AtomicBool>,
    failing: Arc<AtomicBool>,
    kernel_ended: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    socket: PathBuf,
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Daemon")
            .field("socket", &self.socket)
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

fn private_dir(dir: &Path) -> Result<(), DaemonError> {
    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(DaemonError::DataDir)?;
    }
    let mode = fs::metadata(dir)
        .map_err(DaemonError::DataDir)?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(DaemonError::NotPrivate(dir.to_owned()));
    }
    Ok(())
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<JoinHandle<()>, DaemonError> {
    thread::Builder::new()
        .name(name.into())
        .spawn(f)
        .map_err(DaemonError::Thread)
}

/// The largest event a client can be sent, in bytes: a call at the call
/// limit, a result at the result bound, or a turn's input at the content
/// limit, each with the rest of its record and the event's own members. An
/// event holds these as the log does, so they are the same size in both.
pub fn largest_event(cfg: &ReserveConfig) -> u64 {
    cfg.call_limit
        .max(cfg.result_bound)
        .max(cfg.content_limit)
        .saturating_add(2 * cfg.record_bound)
}

/// Sections 3.8 and 3.12 (revision 24): a page, a delivery and a
/// subscriber's buffer each hold the largest event, and a client reads a
/// line that holds a page.
fn channels_carry(cfg: &ReserveConfig, hub: &HubConfig) -> Result<(), String> {
    let largest = largest_event(cfg);
    hub.carries(largest)?;
    // An invoke to a provider is one call, and so smaller than a page.
    let line = (hub.max_page_bytes as u64).saturating_add(cfg.record_bound);
    if line > CLIENT_MAX_LINE as u64 {
        return Err(format!(
            "a page may be {} bytes, and a client reads lines of {CLIENT_MAX_LINE}",
            hub.max_page_bytes
        ));
    }
    Ok(())
}

impl Daemon {
    /// Starts the kernel (steps R0 to R5a), rebuilds its events from the
    /// log, then binds the socket. Nothing is admitted before the start is
    /// done, and no client can connect before its events are rebuilt.
    pub fn start(opts: Options, effects: EffectsFactory) -> Result<Self, DaemonError> {
        Self::prepare(&opts)?;
        let mut daemon = Self::start_unbound(opts, effects)?;
        if let Err(e) = daemon.server.listen(&daemon.socket) {
            daemon.shutdown();
            return Err(DaemonError::Socket(e));
        }
        Ok(daemon)
    }

    /// As [`Daemon::start`], without binding the socket: clients are
    /// attached with [`Server::attach`]. For tests where binding is not
    /// possible.
    pub fn start_unattached(opts: Options, effects: EffectsFactory) -> Result<Self, DaemonError> {
        Self::prepare(&opts)?;
        Self::start_unbound(opts, effects)
    }

    fn prepare(opts: &Options) -> Result<(), DaemonError> {
        channels_carry(&opts.kernel.reserve, &opts.hub).map_err(DaemonError::Limits)?;
        private_dir(&opts.data_dir)?;
        private_dir(&opts.data_dir.join(JOURNAL))
    }

    fn start_unbound(opts: Options, effects: EffectsFactory) -> Result<Self, DaemonError> {
        let lock = DataDirLock::acquire(&opts.data_dir).map_err(|e| match e {
            LockError::Held => DaemonError::Locked,
            LockError::Io(e) => DaemonError::Lock(e),
        })?;
        // The lock proves no other kernel serves this directory, so a socket
        // left by a kernel that died is stale.
        let socket = opts.data_dir.join(SOCKET);
        match fs::remove_file(&socket) {
            Ok(()) => (opts.diagnostics)(Diagnostic {
                stage: "start",
                code: "stale_socket_removed",
                session: None,
                step: None,
                detail: String::new(),
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(DaemonError::DataDir(e)),
        }

        let diag = Arc::clone(&opts.diagnostics);
        let store = Arc::new(EventStore::new());
        let hub = Hub::new(store.clone(), ReadRules::default(), opts.hub);
        let (req_tx, req_rx) = mpsc::channel::<Req>();
        let generation = Arc::new(AtomicU64::new(0));
        let kernel = KernelHandle {
            tx: req_tx,
            generation: Arc::clone(&generation),
        };
        let owner: GeneralId = opts.kernel.owner.0.parse().map_err(|_| {
            DaemonError::Start(StartError::Untrusted(
                "the configured owner is not a wire identifier".into(),
            ))
        })?;
        // A crash can have left a credential in an unfinished file. The
        // accounts work with it there, so a failure is only reported; the
        // next write or start tries again.
        let accounts = AccountStore::new(&opts.data_dir);
        if let Err(e) = accounts.clean() {
            diag(Diagnostic {
                stage: "accounts",
                code: "unfinished_file_kept",
                session: None,
                step: None,
                detail: e.to_string(),
            });
        }
        let issued: Issued = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let links = Links::default();
        let service = Arc::new(KernelService {
            kernel: kernel.clone(),
            store: Arc::clone(&store),
            creds: credentials::Store::new(&opts.data_dir),
            accounts: accounts.clone(),
            clock: opts.clock.clone(),
            owner,
            issued: Arc::clone(&issued),
            configured: opts.kernel.providers.clone(),
            providers: Providers {
                kernel: kernel.clone(),
                links: links.clone(),
                stopping: Arc::clone(&stop),
                diag: Arc::clone(&diag),
            },
            diag: Arc::clone(&diag),
        });
        let tdiag = Arc::clone(&diag);
        let server = Server::new(
            service,
            hub.clone(),
            opts.server,
            Arc::new(move |d: mitzo_client_transport::Diagnostic| {
                tdiag(Diagnostic {
                    stage: d.stage,
                    code: d.code,
                    session: None,
                    step: None,
                    detail: format!("connection {}: {}", d.connection, d.detail),
                });
            }),
        );

        let failing = Arc::new(AtomicBool::new(false));
        let kernel_ended = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();

        // The publisher.
        let (note_tx, note_rx) = mpsc::channel::<Note>();
        let mut reserve = opts.kernel.reserve;
        reserve.step_framing = Step::framing(&opts.kernel.owner);
        let mapper = Mapper::new(
            opts.kernel.owner.clone(),
            reserve,
            opts.kernel.manifests.clone(),
        );
        {
            let (store, hub, server) = (store.clone(), hub.clone(), server.clone());
            let (diag, failing) = (Arc::clone(&diag), Arc::clone(&failing));
            threads.push(spawn("kerneld-publisher", move || {
                publish(note_rx, mapper, &store, &hub, &server, &diag, &failing);
            })?);
        }

        // The kernel.
        let (started_tx, started_rx) = mpsc::channel::<Result<StartReport, StartError>>();
        {
            let observer = ChannelObserver {
                tx: note_tx.clone(),
                diag: Arc::clone(&diag),
            };
            let notes = note_tx.clone();
            let journal = FileStorage::new(opts.data_dir.join(JOURNAL));
            let (cfg, latch, clock) = (opts.kernel.clone(), opts.latch.clone(), opts.clock.clone());
            let (diag, failing) = (Arc::clone(&diag), Arc::clone(&failing));
            let ended = Arc::clone(&kernel_ended);
            let tick = opts.tick;
            let handle = kernel.clone();
            threads.push(spawn("kerneld-kernel", move || {
                // Set however the thread ends, a panic included.
                let _ended = Ended(ended);
                let effects = effects(handle);
                let ports = Ports {
                    backend: effects.backend,
                    observer: Box::new(observer),
                    transport: Box::new(ProviderTransport {
                        harness: effects.transport,
                        links,
                        diag: Arc::clone(&diag),
                    }),
                    random: effects.random,
                    custodian: effects.custodian,
                };
                let started = Kernel::start(journal, lock, latch, cfg, ports, clock());
                let mut k = match started {
                    Ok((k, report)) => {
                        generation.store(k.generation().0, Ordering::SeqCst);
                        if started_tx.send(Ok(report)).is_err() {
                            return;
                        }
                        k
                    }
                    Err(e) => {
                        // The daemon reports the start's failure itself.
                        let _unheard = started_tx.send(Err(e));
                        return;
                    }
                };
                run_kernel(&mut k, &req_rx, &notes, &generation, tick, &clock, &diag);
                if let Some(why) = k.failed() {
                    failing.store(true, Ordering::SeqCst);
                    diag(Diagnostic {
                        stage: "kernel",
                        code: "fail_stop",
                        session: None,
                        step: None,
                        detail: why.to_owned(),
                    });
                }
            })?);
        }
        let report = match started_rx.recv() {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                drop(note_tx);
                join_all(threads, &diag);
                return Err(DaemonError::Start(e));
            }
            Err(_) => {
                drop(note_tx);
                join_all(threads, &diag);
                return Err(DaemonError::KernelLost);
            }
        };
        // Every replayed step and the start's own were noted before the
        // start returned; wait until the publisher has them.
        let (btx, brx) = mpsc::channel();
        if note_tx.send(Note::Barrier(btx)).is_ok() {
            let _gone = brx.recv();
        }
        drop(note_tx);

        // The credential watch: a removed credential's connections close.
        {
            let (stop, server) = (Arc::clone(&stop), server.clone());
            let creds = credentials::Store::new(&opts.data_dir);
            let (poll, diag) = (opts.credential_poll, Arc::clone(&diag));
            threads.push(spawn("kerneld-credentials", move || {
                watch_credentials(&creds, &issued, &server, &stop, poll, &diag);
            })?);
        }

        // The account watch (R6, section 4.3): an enrolment or removal at
        // the Mac refreshes the kernel's view of that label.
        {
            let stop = Arc::clone(&stop);
            let (poll, diag, kernel) = (opts.credential_poll, Arc::clone(&diag), kernel.clone());
            threads.push(spawn("kerneld-accounts", move || {
                watch_accounts(&accounts, &kernel, &stop, poll, &diag);
            })?);
        }

        Ok(Self {
            server,
            hub,
            store,
            kernel,
            report,
            stop,
            failing,
            kernel_ended,
            threads,
            socket,
        })
    }

    /// The start's report.
    pub fn report(&self) -> &StartReport {
        &self.report
    }

    /// The socket's path.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The transport's server.
    pub fn server(&self) -> &Server {
        &self.server
    }

    /// The event hub.
    pub fn hub(&self) -> &Hub {
        &self.hub
    }

    /// How many events are held.
    pub fn events(&self) -> usize {
        self.store.len()
    }

    /// The kernel's thread.
    pub fn kernel(&self) -> &KernelHandle {
        &self.kernel
    }

    /// Whether the kernel latched fail-stop. The daemon must then exit.
    pub fn failing(&self) -> bool {
        self.failing.load(Ordering::SeqCst)
    }

    /// Whether the kernel's thread has ended, however it ended (a panic
    /// included). Unless the daemon is shutting down, it must then exit:
    /// nothing more can be admitted.
    pub fn kernel_ended(&self) -> bool {
        self.kernel_ended.load(Ordering::SeqCst)
    }

    /// Stops: subscriptions end with `event.end {shutdown}`, connections
    /// close, the kernel's thread ends and releases the lock. It writes
    /// nothing: from the log's side a stop is the same as a crash, and the
    /// next start recovers as after one (section 3.3).
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.hub.shutdown();
        self.server.shutdown(Duration::from_millis(500));
        // A kernel that already ended is fine.
        let _gone = self.kernel.tx.send(Req::Stop);
        let threads = std::mem::take(&mut self.threads);
        for t in threads {
            if t.join().is_err() {
                eprintln!("mitzo-kerneld: a daemon thread panicked during shutdown");
            }
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.shutdown();
        }
    }
}

fn join_all(threads: Vec<JoinHandle<()>>, diag: &DiagnosticSink) {
    for t in threads {
        if t.join().is_err() {
            diag(Diagnostic {
                stage: "start",
                code: "thread_panicked",
                session: None,
                step: None,
                detail: String::new(),
            });
        }
    }
}

/// Waits until the publisher has every step noted before this call, so a
/// receipt is never returned before its events can be read. A publisher
/// that has ended answers nothing; there is nothing left to wait for.
fn published(notes: &Sender<Note>) {
    let (done, rx) = mpsc::channel();
    if notes.send(Note::Barrier(done)).is_ok() {
        let _gone = rx.recv();
    }
}

/// Of `total` diagnostics ever made, `forwarded` already reported and the
/// newest `held` still kept: how many were lost unreported, and how many of
/// the kept ones to skip as already reported. `None` when nothing is new.
fn unforwarded(total: u64, forwarded: u64, held: usize) -> Option<(u64, usize)> {
    let new = total.saturating_sub(forwarded);
    if new == 0 {
        return None;
    }
    let shown = usize::try_from(new).unwrap_or(usize::MAX).min(held);
    Some((new - shown as u64, held - shown))
}

/// Hands the kernel's own diagnostics (why a session stopped, why a report
/// was refused) to the daemon's sink, each once, in order. The kernel keeps
/// only the newest of them in memory; if more arrived since the last call
/// than it keeps, the count of those lost is reported instead.
fn forward_diagnostics(k: &Kernel<FileStorage>, forwarded: &mut u64, diag: &DiagnosticSink) {
    let total: u64 = k.diagnostic_counts().values().sum();
    let held = k.diagnostics();
    let Some((dropped, skip)) = unforwarded(total, *forwarded, held.len()) else {
        return;
    };
    if dropped > 0 {
        diag(Diagnostic {
            stage: "kernel",
            code: "diagnostics_dropped",
            session: None,
            step: None,
            detail: format!("{dropped} kernel diagnostics were not kept"),
        });
    }
    for d in held.iter().skip(skip) {
        diag(Diagnostic {
            stage: d.stage,
            code: d.code,
            session: d.session.map(|s| s.0.to_string()),
            step: None,
            detail: d.detail.clone(),
        });
    }
    *forwarded = total;
}

fn run_kernel(
    k: &mut Kernel<FileStorage>,
    rx: &Receiver<Req>,
    notes: &Sender<Note>,
    generation: &AtomicU64,
    tick: Duration,
    clock: &Clock,
    diag: &DiagnosticSink,
) {
    let mut last_tick = Instant::now();
    let mut forwarded = 0;
    loop {
        forward_diagnostics(k, &mut forwarded, diag);
        if k.failed().is_some() {
            return;
        }
        let wait = tick.saturating_sub(last_tick.elapsed());
        match rx.recv_timeout(wait) {
            Ok(Req::Command { caller, raw, reply }) => {
                let answer = k.command(&caller, &raw, clock());
                generation.store(k.generation().0, Ordering::SeqCst);
                published(notes);
                // The caller may have gone; the answer is in the log.
                let _unheard = reply.send(answer);
            }
            Ok(Req::Drive(f, done)) => {
                f(k, clock());
                generation.store(k.generation().0, Ordering::SeqCst);
                published(notes);
                // The caller may have stopped waiting.
                let _unheard = done.send(());
            }
            Ok(Req::Stop) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // Rule CLOCK-first: due deadlines and expiries, on time whether or
        // not requests keep arriving.
        if last_tick.elapsed() >= tick {
            last_tick = Instant::now();
            if k.failed().is_some() {
                return;
            }
            if let Err(r) = k.tick(clock())
                && r != Refusal::StorageFailed
            {
                diag(Diagnostic {
                    stage: "tick",
                    code: "tick_refused",
                    session: None,
                    step: None,
                    detail: format!("{r:?}"),
                });
            }
        }
    }
}

fn publish(
    rx: Receiver<Note>,
    mut mapper: Mapper,
    store: &EventStore,
    hub: &Hub,
    server: &Server,
    diag: &DiagnosticSink,
    failing: &AtomicBool,
) {
    let mut failed = false;
    for note in rx {
        match note {
            Note::Step(pos, step, origin) => {
                // A violation's detail is in the log only: its event carries
                // the instance alone, and the kernel diagnoses only the
                // violations it counts after the first. Name it here, once:
                // when it is written, not again at each start's replay.
                let live = matches!(origin, Origin::Live);
                for r in step.records.iter().filter(|_| live) {
                    let (stage, session, detail) = match r {
                        Record::AdapterViolation {
                            session,
                            instance,
                            detail,
                        } => (
                            "harness",
                            Some(session.0.to_string()),
                            format!("instance {instance}: {detail}"),
                        ),
                        Record::ProviderViolation {
                            provider, detail, ..
                        } => ("provider", None, format!("{provider}: {detail}")),
                        _ => continue,
                    };
                    diag(Diagnostic {
                        stage,
                        code: "protocol_violation",
                        session,
                        step: Some(pos.0),
                        detail,
                    });
                }
                if failed {
                    continue;
                }
                match mapper.map(pos, &step) {
                    Ok(events) => {
                        // Head first, then publish (rule 2 of the seam).
                        store.append(&events);
                        hub.publish(&events);
                    }
                    Err(e) => {
                        failed = true;
                        let session = step
                            .records
                            .iter()
                            .find_map(|r| r.session())
                            .map(|s| s.0.to_string());
                        diag(Diagnostic {
                            stage: "event_map",
                            code: "step_not_mapped",
                            session,
                            step: Some(pos.0),
                            detail: e.to_string(),
                        });
                        hub.fail(SourceError {
                            stage: "event_map",
                            detail: format!("step {} could not be mapped", pos.0),
                        });
                    }
                }
            }
            Note::StorageFailed => {
                failing.store(true, Ordering::SeqCst);
                server.kernel_failing();
            }
            Note::Barrier(done) => {
                let _unheard = done.send(());
            }
        }
    }
}

/// Closes the connections of every credential a connection authenticated
/// with that is no longer in the store. It compares what was issued with
/// what is valid now, so a credential added, used and removed between two
/// polls is still closed. An unreadable store is reported and read again at
/// the next poll; no credential is forgotten meanwhile.
fn watch_credentials(
    creds: &credentials::Store,
    issued: &Issued,
    server: &Server,
    stop: &AtomicBool,
    poll: Duration,
    diag: &DiagnosticSink,
) {
    let step = Duration::from_millis(20).min(poll);
    let mut waited = Duration::ZERO;
    while !stop.load(Ordering::SeqCst) {
        thread::sleep(step);
        waited += step;
        if waited < poll {
            continue;
        }
        waited = Duration::ZERO;
        revoke_removed(creds, issued, server, diag);
    }
}

/// Refreshes the kernel's view of each label whose account file changed, in
/// what is in it or in who may open it, appeared or went away since the last
/// poll (R6: "the view refreshes at enrol and remove at the Mac"). The first
/// poll refreshes every enrolled label once, so an enrolment made while the
/// daemon started is not missed. A refresh writes nothing. A file that
/// cannot be read holds back no other; a store that cannot be listed is
/// reported and read again at the next poll, never taken for an empty one.
fn watch_accounts(
    accounts: &AccountStore,
    kernel: &KernelHandle,
    stop: &AtomicBool,
    poll: Duration,
    diag: &DiagnosticSink,
) {
    let step = Duration::from_millis(20).min(poll);
    let mut seen: BTreeMap<String, Fingerprint> = BTreeMap::new();
    let mut waited = poll;
    while !stop.load(Ordering::SeqCst) {
        if waited < poll {
            thread::sleep(step);
            waited += step;
            continue;
        }
        waited = Duration::ZERO;
        let now = match accounts.fingerprints() {
            Ok(f) => f,
            Err(e) => {
                diag(Diagnostic {
                    stage: "accounts",
                    code: "store_unreadable",
                    session: None,
                    step: None,
                    detail: e.to_string(),
                });
                continue;
            }
        };
        let changed: Vec<String> = now
            .iter()
            .filter(|(l, f)| seen.get(*l) != Some(*f))
            .map(|(l, _)| l.clone())
            .chain(seen.keys().filter(|l| !now.contains_key(*l)).cloned())
            .collect();
        if changed.is_empty() {
            continue;
        }
        let refresh = changed.clone();
        let drive: Drive = Box::new(move |k, _now| {
            for label in &refresh {
                k.account_changed(label);
            }
        });
        if kernel.drive(drive).is_err() {
            // The kernel's thread has ended; the daemon is stopping or
            // exiting, and the next start reads every label again.
            return;
        }
        seen = now;
    }
}

fn revoke_removed(
    creds: &credentials::Store,
    issued: &Issued,
    server: &Server,
    diag: &DiagnosticSink,
) {
    // The issued set is read before the store: a key issued after this read
    // was checked against a store at least as new as the one read below,
    // and is looked at again at the next poll.
    let seen: Vec<u64> = lock(issued).iter().copied().collect();
    if seen.is_empty() {
        return;
    }
    let valid: BTreeSet<u64> = match creds.ids() {
        Ok(ids) => ids.into_iter().collect(),
        Err(e) => {
            diag(Diagnostic {
                stage: "credentials",
                code: "store_unreadable",
                session: None,
                step: None,
                detail: e.to_string(),
            });
            return;
        }
    };
    for id in seen.into_iter().filter(|id| !valid.contains(id)) {
        // Credential numbers are never reused, and a removed one is refused
        // from now on, so once its connections are closed it is done with.
        server.revoke_credential(mitzo_client_transport::CredentialKey(id));
        lock(issued).remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::unforwarded;

    #[test]
    fn diagnostics_are_forwarded_once_and_losses_are_counted() {
        // Nothing new.
        assert_eq!(unforwarded(3, 3, 3), None);
        // Two new, all kept: skip the one already reported.
        assert_eq!(unforwarded(3, 1, 3), Some((0, 1)));
        // Ten new, four kept: six lost, none of the kept skipped.
        assert_eq!(unforwarded(10, 0, 4), Some((6, 0)));
        // A total behind what was forwarded is never negative.
        assert_eq!(unforwarded(1, 5, 1), None);
    }
}
