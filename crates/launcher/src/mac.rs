//! The launcher on macOS. See the crate documentation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use mitzo_containment::journal::{
    EndRecord, FileJournal, JournalError, JournalRecord, LaunchJournal,
};
use mitzo_containment::macos::{
    ApplyMode, Containment, LaunchRequest, MacHost, SelfTestConfig, Session, StdioSpec, self_test,
};
use mitzo_containment::markers::{FileId, MarkerPair, MarkerStore};
use mitzo_containment::ports::{RelayPorts, reservation};
use mitzo_containment::profile::AgentProfile;
use mitzo_containment::recovery::{RecoveryAction, recover};
use mitzo_containment::session::SessionId as LaunchId;
use mitzo_containment::terminate::{EndOutcome, EndPolicy, terminate};
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::ports::{Backend, BackendError, ContainOutcome, CredentialBlock, SelfTestReport};
use mitzo_kernel::record::{Digest, LaunchParams};
use mitzo_relay::{AccessLog, JsonLinesLog, Relay, RelayHandle, StandIn};

use crate::{
    ConfigError, Diagnostic, LauncherConfig, Reporter, SessionIo, StartDir, check_program,
    launch_name, start_dir,
};

/// The backend's name, recorded in `session.opening`.
const KIND: &str = "macos-containment";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Containment's launch journal, shared by every launch: one append at a
/// time, so concurrent launches and ends never interleave or roll back each
/// other's records.
#[derive(Debug, Clone)]
struct SerialJournal(Arc<Mutex<FileJournal>>);

impl LaunchJournal for SerialJournal {
    fn record(&self, rec: &JournalRecord) -> Result<(), JournalError> {
        lock(&self.0).record(rec)
    }

    fn load(&self) -> Result<Vec<JournalRecord>, JournalError> {
        lock(&self.0).load()
    }
}

type Contained = Containment<SerialJournal>;

/// The launcher's directories.
#[derive(Debug, Clone)]
struct Dirs {
    root: PathBuf,
    journal: PathBuf,
    markers: PathBuf,
    logs: PathBuf,
    sessions: PathBuf,
}

impl Dirs {
    fn session(&self, session: SessionId) -> PathBuf {
        self.sessions.join(session.0.to_string())
    }
}

/// What a launch's `session.opening` records.
fn launch_params(
    dirs: &Dirs,
    session: SessionId,
    instance: InstanceNo,
    reservation: String,
) -> LaunchParams {
    let name = launch_name(session, instance);
    let work = dirs.session(session).join("work");
    LaunchParams {
        values: BTreeMap::from([
            ("backend".to_owned(), KIND.to_owned()),
            ("launch".to_owned(), name.clone()),
            (
                LaunchParams::WORK_DIR.to_owned(),
                work.display().to_string(),
            ),
        ]),
        reservation: Some(reservation),
        marker_dir: Some(dirs.markers.join(&name).display().to_string()),
    }
}

/// A running launch.
struct Live {
    session: Session,
    containment: Arc<Contained>,
    relay: RelayHandle,
    reservation: Option<String>,
}

/// One launch the kernel asked for, as its worker takes it.
struct Launch {
    session: SessionId,
    instance: InstanceNo,
    params: LaunchParams,
    /// The custodian's blocks (section 4.3), dropped once the relay holds
    /// its credential.
    credentials: Vec<CredentialBlock>,
    /// The grant's write roots, resolved.
    write_roots: Vec<PathBuf>,
    /// The digest of the session's instructions, from its open.
    instructions: Digest,
}

/// What the launcher knows of one launch.
enum Slot {
    /// The gated launch is running on a worker; `stop` is set when the
    /// kernel asked to stop it meanwhile.
    Launching { stop: bool },
    /// The program runs.
    Running(Box<Live>),
    /// A worker is ending it.
    Stopping,
}

/// The newest lifecycle of one launch in containment's journal.
#[derive(Default)]
struct Lifecycle {
    /// The intent's marker paths and identities.
    intent: Option<(PathBuf, FileId, PathBuf, FileId)>,
    /// Its recorded end.
    ended: Option<EndRecord>,
    /// Its markers' removal is recorded.
    markers_removed: bool,
}

/// Containment's recovery over the launch journal, run once per start.
enum Recovered {
    /// Each unfinished launch's outcome, by launch name.
    Report(BTreeMap<String, ContainOutcome>),
    /// Recovery could not run.
    Failed(String),
}

struct Inner {
    cfg: LauncherConfig,
    dirs: Dirs,
    journal: SerialJournal,
    mode: ApplyMode,
    reporter: Arc<dyn Reporter>,
    /// The exclusive lock on the root, held for the launcher's life.
    _root_lock: fs::File,
    /// Told whenever a launch's slot changes, for `kill_all`'s wait.
    changed: Condvar,
    access: Arc<dyn AccessLog>,
    /// Set once the self-test passed and the instance was admitted.
    containment: Mutex<Option<Arc<Contained>>>,
    ports: Mutex<RelayPorts>,
    /// Reserved relay listeners not yet handed to a relay, by reservation.
    reserved: Mutex<BTreeMap<String, TcpListener>>,
    launches: Mutex<BTreeMap<(SessionId, InstanceNo), Slot>>,
    recovery: Mutex<Option<Recovered>>,
    /// Fail-stop: launches still in flight are ended and reported to no one.
    killed: AtomicBool,
}

/// The kernel's [`Backend`] on macOS containment. See the crate
/// documentation.
pub struct Launcher {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Launcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Launcher")
            .field("root", &self.inner.dirs.root)
            .finish_non_exhaustive()
    }
}

fn private_dir(dir: &Path) -> Result<(), ConfigError> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| ConfigError::Io("directory", e))
}

fn resolve(what: &str, p: &Path) -> Result<PathBuf, ConfigError> {
    fs::canonicalize(p).map_err(|e| ConfigError::Invalid(format!("{what} {}: {e}", p.display())))
}

/// Every grant write root resolves to itself: it exists and is named
/// without symlinks. Otherwise why, naming the root.
fn resolved_roots(roots: &[PathBuf]) -> Result<(), String> {
    for r in roots {
        match fs::canonicalize(r) {
            Ok(real) if &real == r => {}
            Ok(real) => {
                return Err(format!(
                    "grant write root {} is not resolved: it is {}",
                    r.display(),
                    real.display()
                ));
            }
            Err(e) => {
                return Err(format!("grant write root {}: {e}", r.display()));
            }
        }
    }
    Ok(())
}

fn end_outcome(o: &EndOutcome) -> ContainOutcome {
    match o {
        EndOutcome::Quiesced(_) => ContainOutcome::Quiesced,
        EndOutcome::Unavailable(u) => ContainOutcome::Unavailable(format!("{:?}", u.reason)),
    }
}

fn recovery_outcome(a: &RecoveryAction) -> ContainOutcome {
    match a {
        RecoveryAction::Ended(_, o) => end_outcome(o),
        RecoveryAction::MarkersCleaned => ContainOutcome::Quiesced,
        RecoveryAction::Inconsistent(why) => {
            ContainOutcome::MembershipUnknown(format!("launch records inconsistent: {why}"))
        }
        RecoveryAction::BadMarkers(e) => {
            ContainOutcome::MembershipUnknown(format!("marker record unusable: {e:?}"))
        }
    }
}

impl Launcher {
    /// A launcher. Resolves the program, its roots and the gate, and makes
    /// the launcher's directories and journal. Runs nothing: the kernel's
    /// start runs the self-test.
    pub fn new(cfg: LauncherConfig, reporter: Arc<dyn Reporter>) -> Result<Self, ConfigError> {
        let mut cfg = cfg;
        check_program(&cfg.program)?;
        if cfg.records.is_empty() {
            return Err(ConfigError::Invalid(
                "the kernel's records must be named, so every profile protects them".into(),
            ));
        }
        let argv0 = resolve("argv[0]", Path::new(&cfg.program.argv[0]))?;
        cfg.program.argv[0] = argv0
            .to_str()
            .ok_or_else(|| ConfigError::Invalid("argv[0] is not UTF-8".into()))?
            .to_owned();
        // `check_program` saw that these name the same program.
        for argv in cfg.program.argv_for.values_mut() {
            argv[0].clone_from(&cfg.program.argv[0]);
        }
        for r in cfg.program.exec_roots.iter_mut() {
            *r = resolve("exec root", r)?;
        }
        for r in cfg.program.read_roots.iter_mut() {
            *r = resolve("read root", r)?;
        }
        cfg.gate = resolve("gate", &cfg.gate)?;
        // The profile's exposure checks compare paths lexically, so the
        // records are compared in the same canonical form as every root.
        for r in cfg.records.iter_mut() {
            *r = resolve("record", r)?;
        }

        private_dir(&cfg.root)?;
        let root = resolve("root", &cfg.root)?;
        let dirs = Dirs {
            journal: root.join("journal"),
            markers: root.join("markers"),
            logs: root.join("logs"),
            sessions: root.join("sessions"),
            root,
        };
        // One launcher per root: before the journal is opened (which may
        // truncate a torn record) and long before recovery ends anything.
        let root_lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(dirs.root.join("launcher.lock"))
            .map_err(|e| ConfigError::Io("root lock", e))?;
        match root_lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(ConfigError::Invalid(format!(
                    "another launcher holds {}",
                    dirs.root.display()
                )));
            }
            Err(fs::TryLockError::Error(e)) => return Err(ConfigError::Io("root lock", e)),
        }
        for d in [&dirs.journal, &dirs.markers, &dirs.logs, &dirs.sessions] {
            private_dir(d)?;
        }
        let journal = FileJournal::open(dirs.journal.join("launches.jsonl"))
            .map_err(|e| ConfigError::Invalid(format!("launch journal: {e:?}")))?;
        let access = JsonLinesLog::open(&dirs.logs.join("relay-access.jsonl"))
            .map_err(|e| ConfigError::Io("relay access log", e))?;
        Ok(Self {
            inner: Arc::new(Inner {
                cfg,
                dirs,
                journal: SerialJournal(Arc::new(Mutex::new(journal))),
                mode: ApplyMode::SandboxExec,
                reporter,
                _root_lock: root_lock,
                changed: Condvar::new(),
                access: Arc::new(access),
                containment: Mutex::new(None),
                ports: Mutex::new(RelayPorts::new()),
                reserved: Mutex::new(BTreeMap::new()),
                launches: Mutex::new(BTreeMap::new()),
                recovery: Mutex::new(None),
                killed: AtomicBool::new(false),
            }),
        })
    }

    /// Where a session's own work directory is: writable in every launch,
    /// and where the harness starts when the grant names no workspace.
    pub fn work_dir(&self, session: SessionId) -> PathBuf {
        self.inner.dirs.session(session).join("work")
    }

    /// Where a launch's standard error is kept.
    pub fn stderr_log(&self, session: SessionId, instance: InstanceNo) -> PathBuf {
        self.inner
            .dirs
            .logs
            .join(format!("{}.stderr", launch_name(session, instance)))
    }

    /// Whether the self-test passed and launches are admitted.
    pub fn admitted(&self) -> bool {
        lock(&self.inner.containment).is_some()
    }
}

impl Inner {
    fn diagnose(
        &self,
        stage: &'static str,
        code: &'static str,
        session: Option<SessionId>,
        detail: String,
    ) {
        self.reporter.diagnostic(Diagnostic {
            stage,
            code,
            session,
            detail,
        });
    }

    /// Runs `f` on a new worker thread. A thread that cannot be started is
    /// reported; the kernel's own deadlines then apply to the launch.
    fn worker(&self, name: &str, session: SessionId, f: impl FnOnce() + Send + 'static) {
        if let Err(e) = thread::Builder::new().name(name.into()).spawn(f) {
            self.diagnose("worker", "thread_unavailable", Some(session), e.to_string());
        }
    }

    /// Containment's recovery, once: before any launch of this start.
    fn recover_once(&self) {
        let mut slot = lock(&self.recovery);
        if slot.is_some() {
            return;
        }
        let run = MarkerStore::open(&self.dirs.markers)
            .map_err(|e| format!("marker root: {e:?}"))
            .and_then(|markers| {
                recover(
                    &MacHost::new(),
                    &self.journal,
                    &markers,
                    &self.cfg.end_policy,
                )
                .map_err(|e| format!("{e:?}"))
            });
        *slot = Some(match run {
            Ok(report) => {
                for dir in &report.orphan_marker_dirs {
                    self.diagnose(
                        "recovery",
                        "orphan_markers_removed",
                        None,
                        format!("{dir:?}"),
                    );
                }
                Recovered::Report(
                    report
                        .sessions
                        .iter()
                        .map(|(id, action)| (id.as_str().to_owned(), recovery_outcome(action)))
                        .collect(),
                )
            }
            Err(why) => {
                self.diagnose("recovery", "recovery_failed", None, why.clone());
                Recovered::Failed(why)
            }
        });
    }

    /// Holds a relay's port bound and not listening, until the kernel
    /// releases its reservation (row S5).
    fn hold(&self, session: SessionId, reservation: &str) {
        let unbound = lock(&self.ports).rebind(&[reservation.to_owned()]);
        if !unbound.is_empty() {
            self.diagnose(
                "relay_port",
                "port_not_held",
                Some(session),
                format!("port {reservation} could not be held after the relay stopped"),
            );
        }
    }

    /// Ends a running launch: the relay first, then containment.
    fn end(&self, session: SessionId, live: Live) -> ContainOutcome {
        live.relay.shutdown();
        if let Some(r) = &live.reservation {
            self.hold(session, r);
        }
        // Containment reaps its own child: a reap here could take a reused
        // PID belonging to another launch's gate.
        match live.containment.end(live.session) {
            Ok(o) => end_outcome(&o),
            Err(e) => {
                self.diagnose("contain", "end_not_recorded", Some(session), e.error);
                end_outcome(&e.outcome)
            }
        }
    }

    /// A launch's worker is done with it: forget its slot and wake
    /// `kill_all`.
    fn settle(&self, key: (SessionId, InstanceNo)) {
        lock(&self.launches).remove(&key);
        self.changed.notify_all();
    }

    /// The newest lifecycle of one launch in containment's journal.
    fn lifecycle(&self, id: &LaunchId) -> Result<Lifecycle, String> {
        let records = self
            .journal
            .load()
            .map_err(|e| format!("launch journal: {e:?}"))?;
        let mut life = Lifecycle::default();
        for r in records.into_iter().filter(|r| r.session() == id) {
            match r {
                JournalRecord::Intent { allow, deny, .. } => {
                    life = Lifecycle {
                        intent: Some((allow.0, allow.1, deny.0, deny.1)),
                        ..Lifecycle::default()
                    };
                }
                JournalRecord::Ended { outcome, .. } => life.ended = Some(outcome),
                JournalRecord::MarkersRemoved { .. } => life.markers_removed = true,
                JournalRecord::Registered { .. } | JournalRecord::Released { .. } => {}
            }
        }
        Ok(life)
    }

    /// Ends a launch that is not running here, from containment's journal:
    /// a launch with no intent never spawned anything, and one whose
    /// newest lifecycle is recorded quiesced is gone. Anything else (an
    /// earlier end that was not quiesced, a failed launch's unfinished
    /// clean-up, a launch recovery could not show gone) is ended again by
    /// membership, and its end recorded. Never answers quiesced without a
    /// record or a clean scan that shows it.
    fn end_recorded(&self, session: SessionId, instance: InstanceNo) -> ContainOutcome {
        let name = launch_name(session, instance);
        let id = match LaunchId::new(name.clone()) {
            Ok(id) => id,
            Err(e) => return ContainOutcome::MembershipUnknown(format!("launch name: {e:?}")),
        };
        let life = match self.lifecycle(&id) {
            Ok(l) => l,
            Err(why) => return ContainOutcome::MembershipUnknown(why),
        };
        let Some((allow, allow_id, deny, deny_id)) = life.intent else {
            return ContainOutcome::Quiesced;
        };
        if life.ended == Some(EndRecord::Quiesced) {
            return ContainOutcome::Quiesced;
        }
        // R0: only a membership check the self-test showed works may end it.
        if lock(&self.containment).is_none() {
            return ContainOutcome::MembershipUnknown(
                "the self-test has not passed: membership is not used to end anything".into(),
            );
        }
        let pair = match MarkerPair::from_parts(allow, allow_id, deny, deny_id) {
            Ok(p) => p,
            Err(e) => {
                return ContainOutcome::MembershipUnknown(format!("marker record unusable: {e:?}"));
            }
        };
        let outcome = terminate(&MacHost::new(), &pair, None, &self.cfg.end_policy);
        let rec = match &outcome {
            EndOutcome::Quiesced(_) => EndRecord::Quiesced,
            EndOutcome::Unavailable(u) => EndRecord::Unavailable(format!("{:?}", u.reason)),
        };
        if let Err(e) = self.journal.record(&JournalRecord::Ended {
            session: id,
            outcome: rec,
        }) {
            self.diagnose(
                "contain",
                "end_not_recorded",
                Some(session),
                format!("{e:?}"),
            );
        }
        end_outcome(&outcome)
    }

    /// The gated launch, on a worker thread.
    fn launch_worker(
        self: Arc<Self>,
        launch: Launch,
        listener: Option<TcpListener>,
        containment: Option<Arc<Contained>>,
    ) {
        let (session, instance) = (launch.session, launch.instance);
        let key = (session, instance);
        let started = self.start(&launch, listener, containment);
        // The credential blocks go no further than the relay's configuration.
        drop(launch);
        let mut launches = lock(&self.launches);
        let stop = matches!(launches.get(&key), Some(Slot::Launching { stop: true }));
        let killed = self.killed.load(Ordering::SeqCst);
        match started {
            Ok((live, io)) if stop || killed => {
                launches.insert(key, Slot::Stopping);
                drop(launches);
                drop(io);
                let outcome = self.end(session, live);
                self.settle(key);
                if !killed {
                    self.reporter.contained(session, instance, outcome);
                }
            }
            Ok((live, io)) => {
                launches.insert(key, Slot::Running(Box::new(live)));
                drop(launches);
                self.changed.notify_all();
                self.reporter.launched(session, instance, io);
            }
            Err((detail, outcome)) => {
                // Nothing is kept: a later stop asks the launch journal,
                // which holds what the clean-up recorded.
                launches.remove(&key);
                drop(launches);
                self.changed.notify_all();
                self.diagnose("launch", "launch_failed", Some(session), detail.clone());
                if !killed {
                    self.reporter.launch_failed(session, instance, detail);
                    if stop {
                        // The stop arrived during the launch; answer it from
                        // the journal like any stop of a launch not running.
                        let outcome = match outcome {
                            ContainOutcome::Quiesced => self.end_recorded(session, instance),
                            other => other,
                        };
                        self.reporter.contained(session, instance, outcome);
                    }
                }
            }
        }
    }

    /// The relay, then the gated launch. On failure: why, and what the
    /// clean-up showed.
    fn start(
        &self,
        launch: &Launch,
        listener: Option<TcpListener>,
        containment: Option<Arc<Contained>>,
    ) -> Result<(Live, SessionIo), (String, ContainOutcome)> {
        let (session, instance) = (launch.session, launch.instance);
        let (params, credentials) = (&launch.params, launch.credentials.as_slice());
        let nothing = |why: String| (why, ContainOutcome::Quiesced);
        let containment = containment.ok_or_else(|| {
            nothing("containment is not admitted: the self-test has not passed".into())
        })?;
        let listener =
            listener.ok_or_else(|| nothing("the launch has no reserved relay port".into()))?;
        let res = params.reservation.clone();
        let release = |why: String| {
            if let Some(r) = &res {
                self.hold(session, r);
            }
            nothing(why)
        };
        // The profile's checks (shared and per-user temporary directories,
        // protected records, write-not-readable) compare paths as text, and
        // Seatbelt matches resolved paths: a grant root named through a
        // symlink would pass the checks unseen and grant nothing, while the
        // kernel's policy allowed edits under it. So a grant root must
        // already be in its resolved form.
        if let Err(why) = resolved_roots(&launch.write_roots) {
            drop(listener);
            return Err(release(why));
        }
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => {
                drop(listener);
                return Err(release(format!("relay port: {e}")));
            }
        };
        let name = launch_name(session, instance);

        // The relay, on the kernel's reserved port.
        let stand_in = match StandIn::generate() {
            Ok(s) => s,
            Err(_) => {
                drop(listener);
                return Err(release("stand-in: random generation failed".into()));
            }
        };
        let relay = match (self.cfg.relay)(session, instance, stand_in.clone(), credentials)
            .and_then(|config| {
                Relay::on_listener(listener, config, Arc::clone(&self.access))
                    .map_err(|e| format!("relay: {e}"))
            })
            .and_then(|r| r.spawn().map_err(|e| format!("relay: {e}")))
        {
            Ok(r) => r,
            Err(why) => return Err(release(why)),
        };
        let fail = |why: String, relay: RelayHandle, outcome: ContainOutcome| {
            relay.shutdown();
            if let Some(r) = &res {
                self.hold(session, r);
            }
            (why, outcome)
        };

        // The session's directories, made at the reservation.
        let dir = self.dirs.session(session);
        let (home, work, tmp) = (dir.join("home"), dir.join("work"), dir.join("tmp"));
        // The harness starts in the session's workspace when the grant has
        // one; it changes no root (see the crate documentation).
        let cwd = match start_dir(&launch.write_roots) {
            StartDir::Workspace(copy) => copy,
            StartDir::Own => work.clone(),
            StartDir::Undecided(why) => {
                self.diagnose("launch", "workspace_undecided", Some(session), why);
                work.clone()
            }
        };
        let mut read_roots = vec![dir.clone()];
        read_roots.extend(self.cfg.program.read_roots.iter().cloned());
        // The profile requires every write root to be readable as well.
        read_roots.extend(launch.write_roots.iter().cloned());
        let profile = AgentProfile {
            tag: format!("mitzo-{name}"),
            executables: vec![PathBuf::from(&self.cfg.program.argv[0])],
            exec_roots: self.cfg.program.exec_roots.clone(),
            read_roots,
            // The session's own directories, and the grant's write roots
            // (section 4: "from the grant, resolved"). A root the profile
            // refuses (a shared temporary directory, a protected record)
            // fails the launch when the profile is rendered.
            write_roots: [home.clone(), work.clone()]
                .into_iter()
                .chain(launch.write_roots.iter().cloned())
                .collect(),
            session_tmp: tmp,
            relay_port: Some(port),
            protected: vec![self.dirs.journal.clone()],
            ..AgentProfile::default()
        };
        let mut env = profile.session_env();
        env.push(("HOME".into(), home.display().to_string()));
        env.push((
            "ANTHROPIC_BASE_URL".into(),
            format!("http://127.0.0.1:{port}"),
        ));
        env.push(("ANTHROPIC_API_KEY".into(), stand_in.expose().to_owned()));
        if !self.cfg.program.env.iter().any(|(k, _)| k == "PATH") {
            env.push(("PATH".into(), "/usr/bin:/bin".into()));
        }
        env.extend(self.cfg.program.env.iter().cloned());

        // Not a failed launch: the session runs, without the text, and the
        // operator is told.
        let (argv, known) = self.cfg.program.argv_with(&launch.instructions);
        if !known {
            self.diagnose(
                "launch",
                "instructions_unknown",
                Some(session),
                format!(
                    "the open named instructions this installation has no text for: {:?}",
                    launch.instructions
                ),
            );
        }

        let id = match LaunchId::new(name.clone()) {
            Ok(id) => id,
            Err(e) => {
                return Err(fail(
                    format!("launch name: {e:?}"),
                    relay,
                    ContainOutcome::Quiesced,
                ));
            }
        };
        let pipes = (|| Ok::<_, io::Error>((io::pipe()?, io::pipe()?, io::pipe()?)))();
        let ((in_r, in_w), (out_r, out_w), (err_r, err_w)) = match pipes {
            Ok(p) => p,
            Err(e) => return Err(fail(format!("pipes: {e}"), relay, ContainOutcome::Quiesced)),
        };
        self.drain_stderr(session, &name, err_r);
        let request = LaunchRequest {
            session: id,
            profile,
            argv: argv.to_vec(),
            env,
            cwd: Some(cwd),
            stdio: [
                StdioSpec::Fd(in_r.into()),
                StdioSpec::Fd(out_w.into()),
                StdioSpec::Fd(err_w.into()),
            ],
            ready_timeout: self.cfg.ready_timeout,
        };
        match containment.launch(request) {
            Ok(s) => {
                let pid = s.root().pid;
                Ok((
                    Live {
                        session: s,
                        containment,
                        relay,
                        reservation: res.clone(),
                    },
                    SessionIo {
                        stdin: in_w,
                        stdout: out_r,
                        pid,
                    },
                ))
            }
            Err(e) => {
                let outcome = match &e.cleanup {
                    // No markers existed: nothing was spawned.
                    None => ContainOutcome::Quiesced,
                    Some(c) => end_outcome(&c.outcome),
                };
                Err(fail(e.to_string(), relay, outcome))
            }
        }
    }

    /// Keeps the first `stderr_limit` bytes of the program's standard error
    /// in its log and reads the rest away, so the program never blocks on it.
    fn drain_stderr(&self, session: SessionId, name: &str, mut err: io::PipeReader) {
        let path = self.dirs.logs.join(format!("{name}.stderr"));
        let limit = self.cfg.stderr_limit;
        let reporter = Arc::clone(&self.reporter);
        self.worker("launcher-stderr", session, move || {
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&path);
            if let Err(e) = &file {
                reporter.diagnostic(Diagnostic {
                    stage: "stderr",
                    code: "stderr_log_unavailable",
                    session: Some(session),
                    detail: e.to_string(),
                });
            }
            let mut kept = 0u64;
            let mut buf = [0u8; 8192];
            loop {
                match err.read(&mut buf) {
                    Ok(0) => return,
                    Ok(n) => {
                        let room =
                            usize::try_from(limit.saturating_sub(kept)).unwrap_or(usize::MAX);
                        let take = n.min(room);
                        if take > 0
                            && let Ok(f) = &mut file
                        {
                            if f.write_all(&buf[..take]).is_err() {
                                file = Err(io::Error::other("write failed"));
                                reporter.diagnostic(Diagnostic {
                                    stage: "stderr",
                                    code: "stderr_log_write_failed",
                                    session: Some(session),
                                    detail: String::new(),
                                });
                            }
                            kept += take as u64;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
        });
    }
}

impl Backend for Launcher {
    fn kind(&self) -> &str {
        KIND
    }

    fn self_test(&mut self, quarantined: &[String]) -> SelfTestReport {
        let inner = &self.inner;
        // The quarantine is bound again first, so no session's relay can be
        // given a port an abandoned process may still dial.
        let unbound = lock(&inner.ports).rebind(quarantined);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work_dir = inner.dirs.root.join(format!("selftest-{nanos}"));
        let report = self_test(&SelfTestConfig {
            work_dir: work_dir.clone(),
            gate: inner.cfg.gate.clone(),
            mode: inner.mode,
            // The self-test's own bounds: it proves membership works, and
            // does not take an end policy tuned for sessions.
            policy: EndPolicy::default(),
        });
        if let Err(e) = fs::remove_dir_all(&work_dir)
            && e.kind() != io::ErrorKind::NotFound
        {
            inner.diagnose("self_test", "work_dir_not_removed", None, e.to_string());
        }
        let Some(proof) = report.proof() else {
            let failed: Vec<String> = report
                .checks
                .iter()
                .filter(|c| !c.passed)
                .map(|c| format!("{}: {}", c.name, c.detail))
                .collect();
            inner.diagnose("self_test", "self_test_failed", None, failed.join("; "));
            *lock(&inner.containment) = None;
            // R0: nothing is ended by a membership check that has not been
            // shown to work, so recovery does not run.
            return SelfTestReport {
                passed: false,
                unbound,
            };
        };
        // Step R1: the self-test passed, so recovery ends by membership
        // whatever an earlier start left, before any launch.
        inner.recover_once();
        let mut admitted = lock(&inner.containment);
        if admitted.is_none() {
            let markers = match MarkerStore::open(&inner.dirs.markers) {
                Ok(m) => m,
                Err(e) => {
                    inner.diagnose("self_test", "marker_root", None, format!("{e:?}"));
                    return SelfTestReport {
                        passed: false,
                        unbound,
                    };
                }
            };
            let mut records = inner.cfg.records.clone();
            records.push(inner.dirs.journal.clone());
            let mut c = Containment::new(
                inner.journal.clone(),
                markers,
                inner.cfg.gate.clone(),
                records,
                inner.mode,
                inner.cfg.end_policy.clone(),
            );
            if let Err(e) = c.admit(proof) {
                inner.diagnose("self_test", "admission_refused", None, e.to_string());
                return SelfTestReport {
                    passed: false,
                    unbound,
                };
            }
            *admitted = Some(Arc::new(c));
        }
        SelfTestReport {
            passed: true,
            unbound,
        }
    }

    fn reserve(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        quarantined: &[String],
    ) -> Result<LaunchParams, BackendError> {
        let inner = &self.inner;
        if lock(&inner.containment).is_none() {
            return Err(BackendError(
                "containment is not admitted: the self-test has not passed".into(),
            ));
        }
        let dir = inner.dirs.session(session);
        for d in ["home", "work", "tmp"] {
            private_dir(&dir.join(d)).map_err(|e| BackendError(e.to_string()))?;
        }
        let listener = lock(&inner.ports)
            .reserve(quarantined)
            .map_err(|e| BackendError(format!("relay port: {e:?}")))?;
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => return Err(BackendError(format!("relay port: {e}"))),
        };
        let res = reservation(port);
        lock(&inner.reserved).insert(res.clone(), listener);
        Ok(launch_params(&inner.dirs, session, instance, res))
    }

    fn largest_launch(&self) -> LaunchParams {
        launch_params(
            &self.inner.dirs,
            SessionId(u64::MAX),
            InstanceNo(1),
            reservation(u16::MAX),
        )
    }

    fn unreserve(&mut self, params: &LaunchParams) {
        self.release(params);
    }

    fn launch(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
        credentials: &[CredentialBlock],
        write_roots: &BTreeSet<String>,
        instructions: Digest,
    ) {
        let inner = &self.inner;
        let listener = params
            .reservation
            .as_ref()
            .and_then(|r| lock(&inner.reserved).remove(r));
        let containment = lock(&inner.containment).clone();
        lock(&inner.launches).insert((session, instance), Slot::Launching { stop: false });
        let launch = Launch {
            session,
            instance,
            params: params.clone(),
            credentials: credentials.to_vec(),
            write_roots: write_roots.iter().map(PathBuf::from).collect(),
            instructions,
        };
        let worker = Arc::clone(inner);
        inner.worker("launcher-launch", session, move || {
            worker.launch_worker(launch, listener, containment);
        });
    }

    /// This launcher starts no network relay yet, so there is none to hand
    /// the block to, and it is dropped. The kernel renews only for a launch
    /// it issued a GitHub block, and no installed manifest names that
    /// profile.
    fn reenrol(&mut self, _session: SessionId, _instance: InstanceNo, _block: &CredentialBlock) {}

    fn stop(&mut self, session: SessionId, instance: InstanceNo) {
        let inner = &self.inner;
        let key = (session, instance);
        let mut launches = lock(&inner.launches);
        match launches.remove(&key) {
            Some(Slot::Launching { .. }) => {
                // The launch worker ends it and answers.
                launches.insert(key, Slot::Launching { stop: true });
            }
            Some(Slot::Stopping) => {
                launches.insert(key, Slot::Stopping);
            }
            Some(Slot::Running(live)) => {
                launches.insert(key, Slot::Stopping);
                drop(launches);
                let worker = Arc::clone(inner);
                inner.worker("launcher-stop", session, move || {
                    let outcome = worker.end(session, *live);
                    worker.settle(key);
                    if !worker.killed.load(Ordering::SeqCst) {
                        worker.reporter.contained(session, instance, outcome);
                    }
                });
            }
            None => {
                // Not running here: never launched, a failed launch, an
                // earlier end that was not quiesced (the owner's retry), or a
                // launch recovery could not show gone. The launch journal
                // decides; an unfinished launch is ended again by membership.
                launches.insert(key, Slot::Stopping);
                drop(launches);
                let worker = Arc::clone(inner);
                inner.worker("launcher-stop", session, move || {
                    let outcome = worker.end_recorded(session, instance);
                    worker.settle(key);
                    if !worker.killed.load(Ordering::SeqCst) {
                        worker.reporter.contained(session, instance, outcome);
                    }
                });
            }
        }
    }

    fn recover(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        _params: &LaunchParams,
    ) -> ContainOutcome {
        match &*lock(&self.inner.recovery) {
            Some(Recovered::Report(outcomes)) => outcomes
                .get(&launch_name(session, instance))
                .cloned()
                // Not in the report: its intent was never recorded, so
                // nothing was spawned, or its quiescence already was.
                .unwrap_or(ContainOutcome::Quiesced),
            Some(Recovered::Failed(why)) => {
                ContainOutcome::MembershipUnknown(format!("containment recovery failed: {why}"))
            }
            // R0: a membership check that has not been shown to work is
            // never used to end anything.
            None => ContainOutcome::MembershipUnknown(
                "containment recovery has not run: the self-test has not passed".into(),
            ),
        }
    }

    fn cleanup(&mut self, session: SessionId, instance: InstanceNo) -> Result<(), BackendError> {
        let id = LaunchId::new(launch_name(session, instance))
            .map_err(|e| BackendError(format!("launch name: {e:?}")))?;
        MarkerStore::open(&self.inner.dirs.markers)
            .and_then(|m| m.remove(&id))
            .map_err(|e| BackendError(format!("markers: {e:?}")))?;
        // Closes the launch's lifecycle in containment's journal, only when
        // one is open: a launch that never recorded an intent has none, and
        // a removal record without an intent would read as inconsistent to
        // every later recovery.
        let life = self.inner.lifecycle(&id).map_err(BackendError)?;
        if life.intent.is_none() || life.markers_removed {
            return Ok(());
        }
        self.inner
            .journal
            .record(&JournalRecord::MarkersRemoved { session: id })
            .map_err(|e| BackendError(format!("launch journal: {e:?}")))
    }

    fn release(&mut self, params: &LaunchParams) {
        if let Some(r) = &params.reservation {
            lock(&self.inner.reserved).remove(r);
            lock(&self.inner.ports).release(r);
        }
    }

    fn kill_all(&mut self) {
        let inner = &self.inner;
        inner.killed.store(true, Ordering::SeqCst);
        let running: Vec<((SessionId, InstanceNo), Box<Live>)> = {
            let mut launches = lock(&inner.launches);
            let keys: Vec<_> = launches
                .iter()
                .filter(|(_, s)| matches!(s, Slot::Running(_)))
                .map(|(k, _)| *k)
                .collect();
            keys.into_iter()
                .filter_map(|k| match launches.insert(k, Slot::Stopping) {
                    Some(Slot::Running(live)) => Some((k, live)),
                    _ => None,
                })
                .collect()
        };
        for (key, live) in running {
            let outcome = inner.end(key.0, *live);
            inner.settle(key);
            if outcome != ContainOutcome::Quiesced {
                inner.diagnose(
                    "kill_all",
                    "not_quiesced",
                    Some(key.0),
                    format!("{outcome:?}"),
                );
            }
        }
        // Launches still starting, and ends already under way, finish on
        // their workers: the killed flag makes a launch worker end what it
        // started. Wait for them, within their own bounds.
        let bound = inner.cfg.ready_timeout
            + inner.cfg.end_policy.deadline
            + inner.cfg.end_policy.sweep_deadline
            + Duration::from_secs(10);
        let deadline = Instant::now() + bound;
        let mut launches = lock(&inner.launches);
        while !launches.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let keys: Vec<String> = launches.keys().map(|(s, i)| launch_name(*s, *i)).collect();
                drop(launches);
                inner.diagnose(
                    "kill_all",
                    "workers_unfinished",
                    None,
                    format!("still ending after {bound:?}: {}", keys.join(", ")),
                );
                break;
            }
            launches = inner
                .changed
                .wait_timeout(launches, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        lock(&inner.reserved).clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Section 3.8 (`LIM-call-size`): no first launch of a session records
    /// longer parameters than the largest the launcher tells the kernel of.
    #[test]
    fn no_new_sessions_parameters_are_longer_than_the_largest() {
        let root = PathBuf::from("/var/launcher");
        let dirs = Dirs {
            journal: root.join("journal"),
            markers: root.join("markers"),
            logs: root.join("logs"),
            sessions: root.join("sessions"),
            root,
        };
        let len = |session, port| {
            let p = launch_params(&dirs, SessionId(session), InstanceNo(1), reservation(port));
            let named = p.values.iter().map(|(k, v)| k.len() + v.len());
            let rest = [p.reservation, p.marker_dir].into_iter().flatten();
            named.sum::<usize>() + rest.map(|v| v.len()).sum::<usize>()
        };
        let largest = len(u64::MAX, u16::MAX);
        for (session, port) in [(1, 1_024), (999, 9_999), (u64::MAX - 1, 49_152)] {
            assert!(len(session, port) <= largest);
        }
    }
}
