//! The named services this process hosts, and how each runs.
//!
//! A named service (application spec, section 3.1: the tool provider, the
//! pull-request watch and the flow runner) is one thread of this process with
//! its own connection. The tool provider's is to the kernel, where it runs
//! the calls it is sent ([`provider`]), and so is the web provider's
//! ([`crate::web`]). The inbox's only holds the connection that its rows are
//! sent over ([`connections`]). Every other one follows the gateway's
//! feed — read, subscribe, persist its cursor ([`feed`]) — and nothing else;
//! what it *does* with the state it follows arrives with the slice that owns
//! it.
//!
//! Each one is started and stopped on its own, and each has its own
//! connection and its own lock, so a second named service starting or
//! stopping touches nothing of the first and never waits for it
//! (application spec, section 9, slice 1). A session
//! that fails — a feed that is down, or a refusal — is retried after
//! `retry_delay`, from the stored cursor, and the failure is visible in
//! health and in the diagnostics; a refusal that will not fix itself (the
//! gateway's feed does not serve this name, or the credential is wrong) is
//! retried too, because the configuration can be fixed without restarting
//! this process: the gateway's feed reads its rules per session.
//!
//! The supervisor is deliberately plain: one thread per service, a stop
//! flag checked on every tick, and no shared mutable state beyond each
//! service's status. A failing service cannot take down another.

use std::collections::BTreeMap;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use mitzo_client_events::Name;

use crate::config::Config;
use crate::feed::{self, Connect, Follower, Status};
use crate::gws::Gws;
use crate::inbox::connections::{self, Connections, InboxService};
use crate::knowledge::Library;
use crate::parallel::{self, ParallelProvider, Runs};
use crate::provider::{self, ToolProvider};
use crate::store::Store;
use crate::tools;
use crate::web::Web;
use crate::{Diagnostic, DiagnosticSink};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long the calls of one feed session may take, and how the supervisor
/// paces itself.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The bound on one call to the feed or to the store. A live
    /// subscription is not a call: it may be quiet for longer.
    pub call_timeout: Duration,
    /// How often a call and a live subscription are checked for a stop.
    pub recv_tick: Duration,
    /// The wait between two connection attempts.
    pub retry_delay: Duration,
    /// The most live batches that wait for a service that takes them slowly.
    pub live_queue: usize,
}

/// The timing tests run with: fast ticks, no long waits.
impl Timing {
    /// A fast timing for tests.
    pub fn test() -> Self {
        Timing {
            call_timeout: Duration::from_secs(2),
            recv_tick: Duration::from_millis(10),
            retry_delay: Duration::from_millis(10),
            live_queue: 64,
        }
    }
}

/// Why a named service could not be started, stopped or reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceError {
    /// The configuration names no such service.
    Unknown(Name),
    /// Its thread could not be started.
    Thread(Name, String),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServiceError::Unknown(name) => write!(f, "no service named {name}"),
            ServiceError::Thread(name, why) => write!(f, "start {name}'s thread: {why}"),
        }
    }
}

impl std::error::Error for ServiceError {}

/// One run of a named service: its thread, and the flag that ends it. Each
/// run has a flag of its own, so starting a service never revives a run
/// that was told to stop.
struct Run {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// What a named service does with its thread.
#[derive(Clone)]
enum Work {
    /// It follows the gateway's feed.
    Feed(Follower),
    /// It runs tool calls for the kernel.
    Tools(ToolProvider),
    /// It runs the calls of tools that reach the internet.
    Parallel(ParallelProvider),
    /// It holds the connection for the inbox's rows that no agent made.
    Inbox(InboxService),
}

/// Why a named service's session ended.
struct Failure {
    stage: &'static str,
    code: &'static str,
    detail: String,
}

impl Work {
    fn timing(&self) -> Timing {
        match self {
            Work::Feed(f) => f.timing,
            Work::Tools(p) => p.timing,
            Work::Parallel(p) => p.timing,
            Work::Inbox(i) => i.timing,
        }
    }

    /// One session, until it fails or `stop` is set.
    fn session(
        &self,
        store: &Store,
        handle: &tokio::runtime::Handle,
        stop: &Arc<AtomicBool>,
        status: &Mutex<Status>,
    ) -> Result<(), Failure> {
        match self {
            Work::Feed(f) => feed::run_session(f, store, handle, stop, status, &|_| {})
                .map(|_| ())
                .map_err(|e| Failure {
                    stage: "feed",
                    code: e.code(),
                    detail: e.to_string(),
                }),
            Work::Tools(p) => {
                provider::run_session(p, store, handle, stop, status).map_err(|e| Failure {
                    stage: "provider",
                    code: e.code(),
                    detail: e.to_string(),
                })
            }
            Work::Parallel(p) => {
                parallel::run_session(p, handle, stop, status).map_err(|e| Failure {
                    stage: p.runs.stage(),
                    code: e.code(),
                    detail: e.to_string(),
                })
            }
            Work::Inbox(i) => connections::run_session(i, stop, status).map_err(|e| Failure {
                stage: "inbox",
                code: e.code(),
                detail: e.to_string(),
            }),
        }
    }
}

/// One named service.
struct Entry {
    work: Work,
    status: Arc<Mutex<Status>>,
    /// Held while this service starts or stops, and only then: its status
    /// is read without it.
    run: Mutex<Option<Run>>,
}

impl Entry {
    fn new(work: Work) -> Self {
        Entry {
            work,
            status: Arc::new(Mutex::new(Status::stopped())),
            run: Mutex::new(None),
        }
    }
}

/// The named services, by name.
pub struct Registry {
    entries: BTreeMap<Name, Entry>,
    knowledge: Arc<Library>,
    connections: Arc<Connections>,
    store: Store,
    handle: tokio::runtime::Handle,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for Registry {
    /// The named services only: no credential and no store connection
    /// string is shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("services", &self.entries.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Registry {
    /// Builds the registry from the checked configuration and the call
    /// timing (the configuration's own for a served process, a faster one
    /// for tests), each named service connecting to the gateway's feed
    /// socket and the providers to the kernel's. Nothing runs yet.
    pub fn new(
        config: &Config,
        timing: Timing,
        store: Store,
        handle: tokio::runtime::Handle,
        diag: DiagnosticSink,
    ) -> Self {
        let to = |socket: PathBuf| -> Connect { Arc::new(move || UnixStream::connect(&socket)) };
        let feed = to(config.feed_socket.clone());
        let kernel = to(config
            .provider
            .as_ref()
            .map(|p| p.kernel_socket.clone())
            .unwrap_or_default());
        Self::over_connectors(config, timing, store, handle, diag, feed, kernel)
    }

    /// The same, with every session's connection made by `feed` or `kernel`
    /// instead of a socket. For tests, which hand over one end of a pair to
    /// an in-process server.
    pub fn over_connectors(
        config: &Config,
        timing: Timing,
        store: Store,
        handle: tokio::runtime::Handle,
        diag: DiagnosticSink,
        feed: Connect,
        kernel: Connect,
    ) -> Self {
        let mut entries: BTreeMap<Name, Entry> = config
            .services
            .iter()
            .map(|(name, credential)| {
                let follower = Follower::connected(
                    name.clone(),
                    credential.clone(),
                    timing,
                    Arc::clone(&feed),
                );
                (name.clone(), Entry::new(Work::Feed(follower)))
            })
            .collect();
        let knowledge = Arc::new(Library::new(
            config.knowledge.clone(),
            Arc::clone(&diag),
            // Half of a call, so that its answer can still be recorded.
            timing.call_timeout / 2,
        ));
        let connections = Arc::new(Connections::default());
        if let Some(p) = &config.provider {
            let name = tools::provider_name();
            let provider = ToolProvider {
                name: name.clone(),
                credential: p.credential.clone(),
                timing,
                connect: Arc::clone(&kernel),
                connections: Arc::clone(&connections),
                knowledge: Arc::clone(&knowledge),
                work_items: p.work_items.clone(),
                diag: Arc::clone(&diag),
            };
            entries.insert(name, Entry::new(Work::Tools(provider)));
            let mut parallel = |name: Name, credential: &str, runs: Arc<dyn Runs>| {
                let provider = ParallelProvider {
                    name: name.clone(),
                    credential: credential.to_owned(),
                    timing,
                    connect: Arc::clone(&kernel),
                    runs,
                };
                entries.insert(name, Entry::new(Work::Parallel(provider)));
            };
            if let Some(w) = &p.web {
                let web = Web::new(
                    Arc::clone(&w.way),
                    w.setting.clone(),
                    w.search.clone(),
                    Arc::clone(&diag),
                );
                parallel(crate::web::provider_name(), &w.credential, Arc::new(web));
            }
            if let Some(g) = &p.gws {
                let gws = Gws::new(g.program.clone(), Arc::clone(&g.renews), Arc::clone(&diag));
                parallel(crate::gws::provider_name(), &g.credential, Arc::new(gws));
            }
            if let Some(credential) = &p.inbox {
                let service = InboxService {
                    credential: credential.clone(),
                    timing,
                    connect: Arc::clone(&kernel),
                    connections: Arc::clone(&connections),
                };
                entries.insert(
                    connections::service_name(),
                    Entry::new(Work::Inbox(service)),
                );
            }
        }
        Registry {
            entries,
            knowledge,
            connections,
            store,
            handle,
            diag,
        }
    }

    /// The owner's published knowledge, which the tool provider reads.
    pub fn knowledge(&self) -> Arc<Library> {
        Arc::clone(&self.knowledge)
    }

    /// The connections to the kernel that the inbox's rows go over.
    pub fn connections(&self) -> Arc<Connections> {
        Arc::clone(&self.connections)
    }

    fn entry(&self, name: &Name) -> Result<&Entry, ServiceError> {
        self.entries
            .get(name)
            .ok_or_else(|| ServiceError::Unknown(name.clone()))
    }

    /// Starts every named service. One that cannot start is reported, and
    /// the others start all the same.
    pub fn start_all(&self) {
        for name in self.entries.keys() {
            if let Err(e) = self.start(name) {
                (self.diag)(Diagnostic {
                    stage: "service_start",
                    code: "service_not_started",
                    detail: e.to_string(),
                });
            }
        }
    }

    /// Starts one named service. A service that is already running is left
    /// as it is.
    pub fn start(&self, name: &Name) -> Result<(), ServiceError> {
        let entry = self.entry(name)?;
        let mut run = lock(&entry.run);
        if let Some(r) = run.take() {
            if !r.thread.is_finished() {
                *run = Some(r);
                return Ok(());
            }
            // Its thread ended without being told to: it panicked.
            self.join(name, r);
        }
        // `running` is set here, before the thread is spawned, so a start
        // answer reports it at once; the thread clears it when it ends.
        lock(&entry.status).running = true;
        let stop = Arc::new(AtomicBool::new(false));
        let (named, work) = (name.clone(), entry.work.clone());
        let store = self.store.clone();
        let handle = self.handle.clone();
        let stopping = Arc::clone(&stop);
        let status = Arc::clone(&entry.status);
        let diag = Arc::clone(&self.diag);
        let spawned = std::thread::Builder::new()
            .name(format!("service-{name}"))
            .spawn(move || supervise(&named, &work, store, handle, stopping, status, diag));
        match spawned {
            Ok(thread) => {
                *run = Some(Run { stop, thread });
                Ok(())
            }
            Err(e) => {
                lock(&entry.status).running = false;
                Err(ServiceError::Thread(name.clone(), e.to_string()))
            }
        }
    }

    /// Stops one named service and waits for its thread to end: at most one
    /// tick for a call to the feed, one `call_timeout` for a write to the
    /// store, and two requests to the work-item service. It blocks, so an
    /// async caller runs it on a blocking thread. A service that is not
    /// running is a no-op.
    pub fn stop(&self, name: &Name) -> Result<(), ServiceError> {
        let entry = self.entry(name)?;
        let mut run = lock(&entry.run);
        if let Some(r) = run.take() {
            r.stop.store(true, Ordering::Relaxed);
            self.join(name, r);
        }
        Ok(())
    }

    /// Waits for a run's thread, and reports one that panicked.
    fn join(&self, name: &Name, run: Run) {
        if run.thread.join().is_err() {
            (self.diag)(Diagnostic {
                stage: "service",
                code: "service_panicked",
                detail: format!("{name}'s thread panicked"),
            });
        }
    }

    /// Stops every named service.
    pub fn stop_all(&self) {
        // Told first and waited for second, so they stop together.
        for entry in self.entries.values() {
            if let Some(r) = lock(&entry.run).as_ref() {
                r.stop.store(true, Ordering::Relaxed);
            }
        }
        for (name, entry) in &self.entries {
            let run = lock(&entry.run).take();
            if let Some(r) = run {
                self.join(name, r);
            }
        }
    }

    /// One named service's status.
    pub fn status(&self, name: &Name) -> Result<Status, ServiceError> {
        Ok(lock(&self.entry(name)?.status).clone())
    }

    /// Every named service's status, by name.
    pub fn statuses(&self) -> Vec<(Name, Status)> {
        self.entries
            .iter()
            .map(|(name, e)| (name.clone(), lock(&e.status).clone()))
            .collect()
    }
}

impl Clone for Follower {
    /// The thread must own its copy of the credential, and shares the
    /// connection maker.
    fn clone(&self) -> Self {
        Follower {
            name: self.name.clone(),
            credential: self.credential.clone(),
            timing: self.timing,
            connect: Arc::clone(&self.connect),
        }
    }
}

/// Clears `running` when the service's thread ends, however it ends.
struct Running(Arc<Mutex<Status>>);

impl Drop for Running {
    fn drop(&mut self) {
        lock(&self.0).running = false;
    }
}

/// One named service's thread: run its session, and on failure report
/// it, wait, and run it again, until the stop flag is set.
fn supervise(
    name: &Name,
    work: &Work,
    store: Store,
    handle: tokio::runtime::Handle,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    diag: DiagnosticSink,
) {
    let _running = Running(Arc::clone(&status));
    // The last failure already reported, so a persistent one is not
    // repeated on every retry.
    let mut reported: Option<String> = None;
    while !stop.load(Ordering::Relaxed) {
        match work.session(&store, &handle, &stop, &status) {
            Ok(()) => break,
            Err(e) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Health shows the failure as long as it stands. One that
                // comes back after the service recovered is reported again.
                let standing = lock(&status)
                    .last_error
                    .replace(format!("{}: {}", e.code, e.detail));
                if standing.is_none() || reported.as_deref() != Some(e.detail.as_str()) {
                    diag(Diagnostic {
                        stage: e.stage,
                        code: e.code,
                        detail: format!("{} {name}: {}", e.code, e.detail),
                    });
                    reported = Some(e.detail);
                }
                // Wait before trying again, in ticks, so a stop is answered
                // within one tick and not one retry delay.
                let deadline = std::time::Instant::now() + work.timing().retry_delay;
                while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                    std::thread::sleep(work.timing().recv_tick);
                }
            }
        }
    }
}
