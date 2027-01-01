//! # mitzo-session-harness: one program as a contained session
//!
//! [`run_session`] runs one program (Claude Code, or a test binary) the way the
//! kernel will run an agent, and reports what happened:
//!
//! 1. A stub model provider ([`stub::StubUpstream`]) starts on loopback over
//!    TLS, answering with the spec's [`Responder`].
//! 2. A [`mitzo_relay`] relay starts in front of it with the spec's
//!    [`RequestPolicy`] and budget. Its credential is [`STUB_CREDENTIAL`],
//!    which only the stub ever sees. The program gets a fresh stand-in.
//! 3. The program starts through the [`mitzo_containment`] gated launch under
//!    the generated version 1 profile, whose only network rule is the relay's
//!    port. Its environment tells it the relay's address and the stand-in
//!    under the names of the spec's [`RelayDelivery`], which comes from the
//!    harness's launch plan ([`mitzo_harness::HarnessLauncher::relay_delivery`]).
//!    [`SessionSpec::new`] starts from Claude Code's: `ANTHROPIC_BASE_URL`
//!    and `ANTHROPIC_API_KEY`. A spec may not set those names itself.
//! 4. The harness waits for the program to exit, at most
//!    [`SessionSpec::run_timeout`].
//! 5. The session is **always** ended (stopped, killed, scanned until
//!    quiescent), within the bounds of [`SessionSpec::end_policy`]. A session
//!    that cannot be shown quiescent is reported as [`End::Unavailable`],
//!    never as success.
//! 6. The relay and the stub are stopped. The report carries the program's
//!    exit, its bounded standard output and error, every request the stub
//!    received, the relay's access log and the containment outcome.
//!
//! [`start_session`] runs the same session **interactively**: the program's
//! standard input and output are pipes handed to the caller, which drives the
//! program (a protocol adapter, for example), polls for its exit with a bound,
//! and ends the session with [`LiveSession::end`] when it chooses. Steps 1 to
//! 3 and 5 to 6 are the same; step 4 is the caller's. A `LiveSession` dropped
//! without `end` is ended by its `Drop`, so step 5 still always runs.
//!
//! This is plumbing only: it records no kernel state and knows nothing of the
//! transition table. No model is called; the only provider is the stub.
//!
//! The gated launch needs an unsandboxed macOS process. Elsewhere
//! [`run_session`] returns [`HarnessError::Unsupported`]; the stub, the relay
//! wiring and output collection are portable and tested everywhere.
//!
//! ## Layout
//!
//! A run uses `work_root/<name>/`, which must not exist yet:
//!
//! ```text
//! <name>/journal/        containment's launch journal (protected from the session)
//! <name>/markers/        the session's marker pair
//! <name>/session/home/   HOME, writable
//! <name>/session/work/   working directory, writable
//! <name>/session/tmp/    TMPDIR and CLAUDE_CODE_TMPDIR, writable
//! ```
//!
//! The directory is left in place so the caller can inspect what the session
//! wrote; the caller removes it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mitzo_containment::profile::AgentProfile;
use mitzo_containment::terminate::EndPolicy;
pub use mitzo_harness::{RelayDelivery, RelayEndpoint};
use mitzo_relay::{
    AccessLog, AccessRecord, Credential, CredentialKind, MemoryLog, Provider, Relay, RelayConfig,
    RelayHandle, RequestPolicy, StandIn,
};

mod capture;
pub mod script;
pub mod stub;

pub use capture::Captured;
pub use script::{
    ModelScript, Reply, Scene, ScriptLog, ScriptedCall, ScriptedRequest, script_responder,
};
pub use stub::{
    Responder, StubResponse, StubUpstream, UnsupportedModelApi, UpstreamRequest,
    messages_responder, stub_responder,
};

/// The relay's credential in a harness run. It is not a real credential: only
/// the stub upstream receives it, and the stub ignores it.
pub const STUB_CREDENTIAL: &str = "mitzo-session-harness-stub-upstream-credential";

/// How the profile is applied: by `sandbox-exec`, or by the gate itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Apply {
    #[default]
    SandboxExec,
    InGate,
}

/// One session to run.
pub struct SessionSpec {
    /// Session name: `[A-Za-z0-9._-]`, also the run's directory name.
    pub name: String,
    /// The program and its arguments; `argv[0]` must be absolute. The harness
    /// resolves it (symlinks included) and runs the resolved path, because
    /// Seatbelt matches resolved paths.
    pub argv: Vec<String>,
    /// Extra environment. The names of [`SessionSpec::reserved_env`] are
    /// refused. `PATH` defaults to `/usr/bin:/bin`.
    pub env: Vec<(String, String)>,
    /// The variables that carry the relay's address and the stand-in: the
    /// harness's launch plan's ([`mitzo_harness::HarnessLauncher::relay_delivery`]).
    /// [`SessionSpec::new`] sets Claude Code's. The harness sets them when
    /// `client_setup` is `None`, and a spec may not set them in `env`
    /// either way.
    pub relay_delivery: RelayDelivery,
    /// Directory under which the run's directory is created.
    pub work_root: PathBuf,
    /// The trusted gate binary (`mitzo-containment-gate`).
    pub gate: PathBuf,
    /// Directories the program may execute from, besides `argv[0]` itself.
    /// Resolved like `argv[0]`; each must exist.
    pub exec_roots: Vec<PathBuf>,
    /// Extra read-only directories. Resolved like `argv[0]`; each must exist.
    pub read_roots: Vec<PathBuf>,
    /// Paths in the session's directories that the program may not write
    /// (`AgentProfile::write_denied`): a harness's
    /// [`mitzo_harness::HarnessLauncher::write_denied`]. The directories are
    /// `<work root>/<name>/session/{home,work,tmp}`, with the work root
    /// resolved.
    pub write_denied: Vec<PathBuf>,
    /// What the relay lets through.
    pub policy: RequestPolicy,
    /// Requests the relay forwards at most.
    pub budget: u64,
    /// The stub provider's answers.
    pub responder: Responder,
    /// How long the program may run before the session is ended anyway.
    /// [`start_session`] ignores it: there the caller decides when to end.
    pub run_timeout: Duration,
    /// How long the gate may take to report ready and to exec.
    pub ready_timeout: Duration,
    /// Bounds on ending the session.
    pub end_policy: EndPolicy,
    pub apply: Apply,
    /// Bytes kept from each of standard output and error.
    pub output_limit: usize,
    /// How long to wait for the output pipes to close after the session ended.
    pub output_grace: Duration,
    /// How the program reaches the relay. `None` sets the relay's address
    /// and the stand-in under `relay_delivery`'s names
    /// ([`Plumbing::client_env_for`]). A harness that needs more than that
    /// before its launch (files written into its home, a variable naming a
    /// session directory) supplies its own; see [`ClientSetup`].
    pub client_setup: Option<ClientSetup>,
}

/// Where a session's relay is, and where its own directories are, for a
/// [`ClientSetup`]. The directories exist and are resolved.
#[derive(Clone)]
pub struct RelayAccess {
    /// The relay's base URL on loopback: `http://127.0.0.1:PORT`.
    pub base_url: String,
    /// The stand-in the relay accepts. Never a real credential.
    pub stand_in: String,
    pub home: PathBuf,
    pub work: PathBuf,
    pub tmp: PathBuf,
}

impl std::fmt::Debug for RelayAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayAccess")
            .field("base_url", &self.base_url)
            .field("home", &self.home)
            .field("work", &self.work)
            .field("tmp", &self.tmp)
            .finish_non_exhaustive()
    }
}

/// Runs once the relay is up and the session's directories exist, before
/// the launch. It returns the environment that tells the program where the
/// relay is and what key to present, in place of the spec's relay delivery,
/// and may write files into the session's home or working directory (for a
/// harness that reads its model address from a configuration file). The
/// names in [`SESSION_ENV`] stay the harness's own and are refused. An error
/// refuses the launch.
pub type ClientSetup =
    Box<dyn FnOnce(&RelayAccess) -> Result<Vec<(String, String)>, String> + Send>;

/// Environment variables the harness always sets itself, however the
/// program reaches the relay: a [`ClientSetup`] may not set them.
pub const SESSION_ENV: &[&str] = &[
    "HOME",
    "TMPDIR",
    "CLAUDE_CODE_TMPDIR",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_ATTR_NOSYSTEM",
];

/// Run `setup` for a session and check what it returns.
pub fn run_client_setup(
    setup: ClientSetup,
    access: &RelayAccess,
) -> Result<Vec<(String, String)>, HarnessError> {
    let env = setup(access).map_err(|e| HarnessError::Setup("client setup", e))?;
    if let Some((k, _)) = env.iter().find(|(k, _)| SESSION_ENV.contains(&k.as_str())) {
        return Err(HarnessError::Setup(
            "client setup",
            format!("{k} is set by the harness"),
        ));
    }
    Ok(env)
}

impl std::fmt::Debug for SessionSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionSpec")
            .field("name", &self.name)
            .field("argv", &self.argv)
            .field("env", &self.env)
            .field("relay_delivery", &self.relay_delivery)
            .field("work_root", &self.work_root)
            .field("gate", &self.gate)
            .field("exec_roots", &self.exec_roots)
            .field("read_roots", &self.read_roots)
            .field("write_denied", &self.write_denied)
            .field("policy", &self.policy)
            .field("budget", &self.budget)
            .field("run_timeout", &self.run_timeout)
            .field("ready_timeout", &self.ready_timeout)
            .field("end_policy", &self.end_policy)
            .field("apply", &self.apply)
            .field("output_limit", &self.output_limit)
            .field("output_grace", &self.output_grace)
            .field("client_setup", &self.client_setup.is_some())
            .finish_non_exhaustive()
    }
}

impl SessionSpec {
    /// A spec with the defaults: Claude Code's relay delivery, exec roots
    /// `/bin` and `/usr/bin`, budget 16, a 120 s run timeout, a 10 s ready
    /// timeout, the default end policy, `sandbox-exec`, 1 MiB of each output
    /// and a 5 s output grace.
    pub fn new(
        name: &str,
        argv: Vec<String>,
        work_root: &Path,
        gate: &Path,
        policy: RequestPolicy,
        responder: Responder,
    ) -> SessionSpec {
        SessionSpec {
            name: name.to_string(),
            argv,
            env: Vec::new(),
            relay_delivery: RelayDelivery::claude_code(),
            work_root: work_root.to_path_buf(),
            gate: gate.to_path_buf(),
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: Vec::new(),
            write_denied: Vec::new(),
            policy,
            budget: 16,
            responder,
            run_timeout: Duration::from_secs(120),
            ready_timeout: Duration::from_secs(10),
            end_policy: EndPolicy::default(),
            apply: Apply::SandboxExec,
            output_limit: 1 << 20,
            output_grace: Duration::from_secs(5),
            client_setup: None,
        }
    }

    /// The names the harness sets and the spec's `env` may not: the relay
    /// delivery's, then [`SESSION_ENV`]. With Claude Code's delivery these
    /// are `ANTHROPIC_BASE_URL`, `ANTHROPIC_API_KEY`, `HOME`, `TMPDIR`,
    /// `CLAUDE_CODE_TMPDIR`, `GIT_CONFIG_NOSYSTEM` and `GIT_ATTR_NOSYSTEM`.
    pub fn reserved_env(&self) -> Vec<&str> {
        let mut names = self.relay_delivery.names();
        names.extend(SESSION_ENV.iter().copied());
        names
    }
}

/// How the program ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    /// It exited with this code.
    Code(i32),
    /// A signal ended it.
    Signal(i32),
    /// It was still running at the run timeout; ending the session stopped it.
    TimedOut,
    /// An interactive session's program was still running when the caller
    /// ended the session; ending the session stopped it.
    Running,
    /// It never started (see [`End::LaunchFailed`]).
    NotStarted,
}

/// How the session ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// A clean scan found no member left.
    Quiesced {
        rounds: u32,
        /// Distinct members killed by the first stage (freeze, then kill the
        /// frozen set).
        killed: usize,
        /// SIGKILLs sent by the kill-on-sight escalation, which runs only when
        /// the first stage could not settle in time. A member can be signalled
        /// more than once (in successive listings, or after stage 1 already
        /// killed it), so this is not a count of members.
        sweep_signals: usize,
    },
    /// Quiescence was not shown within the end policy's bounds. Processes of
    /// the session may still be running; the kernel must fence it.
    Unavailable { reason: String },
    /// Termination ran, but recording its end failed.
    NotRecorded { quiesced: bool, error: String },
    /// The gated launch failed; no program ran unless the error says so.
    /// `cleanup_quiesced` is whether cleanup showed the attempt left nothing,
    /// when cleanup was needed.
    LaunchFailed {
        error: String,
        cleanup_quiesced: Option<bool>,
    },
}

/// What one run produced.
#[derive(Clone, Debug)]
pub struct SessionReport {
    /// `work_root/<name>`.
    pub run_dir: PathBuf,
    /// The session's working directory.
    pub work_dir: PathBuf,
    pub exit: Exit,
    /// Empty for an interactive session, whose caller read standard output.
    pub stdout: Captured,
    pub stderr: Captured,
    /// Every request the stub received, in order (what the relay forwarded).
    pub upstream: Vec<UpstreamRequest>,
    /// Requests the relay forwarded.
    pub relay_forwarded: u64,
    /// The relay's access log: forwarded and refused requests alike.
    pub relay_log: Vec<AccessRecord>,
    /// When the program was released to run, if the launch succeeded.
    pub launched_at: Option<SystemTime>,
    /// When ending the session began (after the program exited or the run
    /// timeout passed), if the launch succeeded.
    pub end_began_at: Option<SystemTime>,
    pub end: End,
}

impl SessionReport {
    /// True when the harness showed that nothing of the session is left:
    /// it quiesced, or a failed launch's cleanup quiesced (or had nothing to do).
    pub fn contained(&self) -> bool {
        match &self.end {
            End::Quiesced { .. } => true,
            End::NotRecorded { quiesced, .. } => *quiesced,
            End::LaunchFailed {
                cleanup_quiesced, ..
            } => cleanup_quiesced.unwrap_or(true),
            End::Unavailable { .. } => false,
        }
    }
}

/// A failure before the program was launched. Nothing ran.
#[derive(Debug)]
pub enum HarnessError {
    /// The gated launch needs macOS.
    Unsupported,
    /// The spec is invalid.
    Spec(String),
    /// Setting up the run failed at this stage.
    Setup(&'static str, String),
}

impl std::fmt::Display for HarnessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => write!(f, "the gated launch needs macOS"),
            Self::Spec(e) => write!(f, "invalid session spec: {e}"),
            Self::Setup(stage, e) => write!(f, "setup failed at {stage}: {e}"),
        }
    }
}

impl std::error::Error for HarnessError {}

/// The stub and the relay in front of it, for one session.
#[derive(Debug)]
pub struct Plumbing {
    stub: StubUpstream,
    relay: RelayHandle,
    stand_in: StandIn,
    log: Arc<MemoryLog>,
}

impl Plumbing {
    /// Start the stub with `responder`, then a relay named `name` in front of
    /// it, forwarding at most `budget` requests under `policy`.
    pub fn start(
        name: &str,
        policy: RequestPolicy,
        budget: u64,
        responder: Responder,
    ) -> Result<Plumbing, HarnessError> {
        let stub = StubUpstream::start(responder)
            .map_err(|e| HarnessError::Setup("stub", e.to_string()))?;
        let upstream = stub
            .upstream()
            .map_err(|e| HarnessError::Setup("stub upstream", e.to_string()))?;
        let stand_in = StandIn::generate()
            .map_err(|_| HarnessError::Setup("stand-in", "random generation failed".into()))?;
        // The provider's own kind of key: a relay refuses one its provider
        // does not take.
        let kind = match policy.provider {
            Provider::AnthropicMessages => CredentialKind::AnthropicApiKey,
            Provider::OpenAiChat | Provider::OpenAiResponses => CredentialKind::OpenAiApiKey,
        };
        let credential = Credential::enrol(
            kind,
            STUB_CREDENTIAL.as_bytes(),
            None,
            std::time::SystemTime::now(),
        )
        .map_err(|e| HarnessError::Setup("credential", e.to_string()))?;
        let config = RelayConfig::new(name, stand_in.clone(), credential, upstream, budget, policy);
        let log = Arc::new(MemoryLog::default());
        let relay = Relay::bind(config, log.clone() as Arc<dyn AccessLog>)
            .and_then(Relay::spawn)
            .map_err(|e| HarnessError::Setup("relay", e.to_string()))?;
        Ok(Plumbing {
            stub,
            relay,
            stand_in,
            log,
        })
    }

    /// The relay's loopback port: the session's only network destination.
    pub fn relay_port(&self) -> u16 {
        self.relay.local_addr().port()
    }

    /// The session's stand-in for the relay.
    pub fn stand_in(&self) -> &StandIn {
        &self.stand_in
    }

    /// The relay as a launch plan's inputs name it: its base URL on loopback,
    /// `http://127.0.0.1:PORT`, and the stand-in.
    pub fn relay_endpoint(&self) -> RelayEndpoint {
        RelayEndpoint {
            base_url: format!("http://127.0.0.1:{}", self.relay_port()),
            stand_in: self.stand_in.expose().to_string(),
        }
    }

    /// The environment that tells a program where the relay is and what key
    /// to present, under `delivery`'s names.
    pub fn client_env_for(&self, delivery: &RelayDelivery) -> Vec<(String, String)> {
        delivery.env(&self.relay_endpoint())
    }

    /// [`Plumbing::client_env_for`] Claude Code's delivery:
    /// `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY`.
    pub fn client_env(&self) -> Vec<(String, String)> {
        self.client_env_for(&RelayDelivery::claude_code())
    }

    /// Stop the relay and the stub: (stub requests, forwarded, access log).
    pub fn stop(self) -> (Vec<UpstreamRequest>, u64, Vec<AccessRecord>) {
        let forwarded = self.relay.forwarded();
        self.relay.shutdown();
        let upstream = self.stub.stop();
        (upstream, forwarded, self.log.records())
    }
}

// The helpers below run only on macOS outside tests; they stay portable so the
// unit tests cover them everywhere.

/// The session's directories, created by [`prepare`].
#[derive(Clone, Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
struct Dirs {
    run: PathBuf,
    journal: PathBuf,
    markers: PathBuf,
    session: PathBuf,
    home: PathBuf,
    work: PathBuf,
    tmp: PathBuf,
}

/// Resolve `argv[0]`, the exec roots and the read roots in place. Seatbelt
/// matches resolved paths, so a symlinked program or root would otherwise be
/// denied inside the session with no clear cause.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn canonicalize_paths(spec: &mut SessionSpec) -> Result<(), HarnessError> {
    let resolve = |what: &str, p: &Path| {
        std::fs::canonicalize(p)
            .map_err(|e| HarnessError::Spec(format!("{what} {}: {e}", p.display())))
    };
    let program = resolve("argv[0]", Path::new(&spec.argv[0]))?;
    spec.argv[0] = program
        .to_str()
        .ok_or_else(|| HarnessError::Spec(format!("argv[0] {} is not UTF-8", program.display())))?
        .to_string();
    for r in spec.exec_roots.iter_mut() {
        *r = resolve("exec root", r)?;
    }
    for r in spec.read_roots.iter_mut() {
        *r = resolve("read root", r)?;
    }
    Ok(())
}

fn check_spec(spec: &SessionSpec) -> Result<(), HarnessError> {
    let bad = |m: String| Err(HarnessError::Spec(m));
    if spec.name.is_empty()
        || spec.name.len() > 64
        || spec.name == "."
        || spec.name == ".."
        || !spec
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return bad(format!(
            "name {:?} is not [A-Za-z0-9._-]{{1,64}}",
            spec.name
        ));
    }
    match spec.argv.first() {
        Some(p) if Path::new(p).is_absolute() => {}
        _ => return bad("argv[0] must be an absolute path".into()),
    }
    spec.relay_delivery
        .validate()
        .map_err(|e| HarnessError::Spec(e.to_string()))?;
    if let Some(k) = spec
        .relay_delivery
        .names()
        .into_iter()
        // `PATH` is set by the harness too (`session_env`), though it is
        // not in `SESSION_ENV` because a spec may choose its value.
        .find(|k| SESSION_ENV.contains(k) || *k == "PATH")
    {
        return bad(format!(
            "the relay delivery names {k}, which the harness sets"
        ));
    }
    let reserved = spec.reserved_env();
    if let Some((k, _)) = spec
        .env
        .iter()
        .find(|(k, _)| reserved.contains(&k.as_str()))
    {
        return bad(format!("{k} is set by the harness"));
    }
    if spec.output_limit == 0 {
        return bad("output_limit must be positive".into());
    }
    Ok(())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn prepare(spec: &SessionSpec) -> Result<Dirs, HarnessError> {
    let root = std::fs::canonicalize(&spec.work_root)
        .map_err(|e| HarnessError::Setup("work root", e.to_string()))?;
    let run = root.join(&spec.name);
    std::fs::create_dir(&run).map_err(|e| HarnessError::Setup("run directory", e.to_string()))?;
    let session = run.join("session");
    let dirs = Dirs {
        journal: run.join("journal"),
        markers: run.join("markers"),
        home: session.join("home"),
        work: session.join("work"),
        tmp: session.join("tmp"),
        session,
        run,
    };
    for d in [&dirs.home, &dirs.work, &dirs.tmp] {
        std::fs::create_dir_all(d)
            .map_err(|e| HarnessError::Setup("session directories", e.to_string()))?;
    }
    Ok(dirs)
}

/// The profile inputs for a run: the program, the exec and read roots, the
/// session's writable directories and the relay port.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn profile_for(spec: &SessionSpec, dirs: &Dirs, relay_port: u16) -> AgentProfile {
    let mut read_roots = vec![dirs.session.clone()];
    read_roots.extend(spec.read_roots.iter().cloned());
    AgentProfile {
        tag: format!("mitzo-harness-{}", spec.name),
        executables: vec![PathBuf::from(&spec.argv[0])],
        exec_roots: spec.exec_roots.clone(),
        read_roots,
        write_roots: vec![dirs.home.clone(), dirs.work.clone()],
        write_denied: spec.write_denied.clone(),
        session_tmp: dirs.tmp.clone(),
        relay_port: Some(relay_port),
        protected: vec![dirs.journal.clone()],
        ..AgentProfile::default()
    }
}

/// The variables that tell the program where the relay is: the spec's
/// relay delivery, or what its client setup returns. Takes the setup.
/// `relay` is [`Plumbing::relay_endpoint`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn relay_client_env(
    spec: &mut SessionSpec,
    relay: RelayEndpoint,
    dirs: &Dirs,
) -> Result<Vec<(String, String)>, HarnessError> {
    match spec.client_setup.take() {
        None => Ok(spec.relay_delivery.env(&relay)),
        Some(setup) => {
            let RelayEndpoint { base_url, stand_in } = relay;
            let access = RelayAccess {
                base_url,
                stand_in,
                home: dirs.home.clone(),
                work: dirs.work.clone(),
                tmp: dirs.tmp.clone(),
            };
            run_client_setup(setup, &access)
        }
    }
}

/// The session's whole environment: the profile's (`TMPDIR`,
/// `CLAUDE_CODE_TMPDIR`, `GIT_CONFIG_NOSYSTEM`, `GIT_ATTR_NOSYSTEM`), `HOME`,
/// the relay client
/// variables, then the spec's,
/// with `PATH` defaulting to `/usr/bin:/bin`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn session_env(
    spec: &SessionSpec,
    profile: &AgentProfile,
    dirs: &Dirs,
    client: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let mut env = profile.session_env();
    env.push(("HOME".into(), dirs.home.display().to_string()));
    env.extend(client);
    if !spec.env.iter().any(|(k, _)| k == "PATH") {
        env.push(("PATH".into(), "/usr/bin:/bin".into()));
    }
    env.extend(spec.env.iter().cloned());
    env
}

/// Run one session; see the crate documentation.
///
/// `Err` means nothing was launched. Once a launch was attempted the result
/// is a report, whatever happened, with the session ended.
#[cfg(target_os = "macos")]
pub fn run_session(spec: SessionSpec) -> Result<SessionReport, HarnessError> {
    mac::run(spec)
}

/// Run one session; see the crate documentation. Needs macOS.
#[cfg(not(target_os = "macos"))]
pub fn run_session(spec: SessionSpec) -> Result<SessionReport, HarnessError> {
    check_spec(&spec)?;
    Err(HarnessError::Unsupported)
}

/// The caller's ends of an interactive session's standard input and output.
#[derive(Debug)]
pub struct SessionPipes {
    /// The program's standard input. Dropping it closes the program's input.
    pub stdin: std::io::PipeWriter,
    /// The program's standard output. The caller must keep reading it: a
    /// program blocked on a full pipe never exits by itself.
    pub stdout: std::io::PipeReader,
}

/// What [`start_session`] produced.
#[derive(Debug)]
pub enum Started {
    /// The program is running under containment.
    Running(LiveSession, SessionPipes),
    /// The gated launch failed. The report says why; the relay and the stub
    /// are already stopped. Boxed: a report is much larger than the running
    /// variant.
    LaunchFailed(Box<SessionReport>),
}

/// A running interactive session. [`LiveSession::end`] ends it and returns the
/// report. Dropping it without `end` (an early return, a panic) still ends
/// it, in the same way, and discards the report: step 5 runs either way.
#[must_use = "a dropped session is ended at once; call end() for its report"]
pub struct LiveSession {
    /// `Some` until `end` or `drop` takes it.
    #[cfg(target_os = "macos")]
    inner: Option<Box<mac::Live>>,
    #[cfg(not(target_os = "macos"))]
    never: std::convert::Infallible,
}

impl Drop for LiveSession {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(live) = self.inner.take() {
            // The report has no reader; ending the session is the point.
            drop(live.end());
        }
        #[cfg(not(target_os = "macos"))]
        match self.never {}
    }
}

#[cfg(target_os = "macos")]
impl LiveSession {
    fn live(&self) -> &mac::Live {
        // Only end() and drop() take it, and both consume the session.
        self.inner
            .as_deref()
            .expect("a LiveSession is live until it ends")
    }
}

impl std::fmt::Debug for LiveSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveSession")
            .field("pid", &self.pid())
            .finish_non_exhaustive()
    }
}

impl LiveSession {
    /// The program's process id (the gate exec'd into it).
    pub fn pid(&self) -> i32 {
        #[cfg(target_os = "macos")]
        return self.live().pid();
        #[cfg(not(target_os = "macos"))]
        match self.never {}
    }

    /// The program's exit, waiting at most `limit` for it; `None` while it is
    /// still running. Once it has exited, every later call returns the same
    /// exit at once.
    pub fn exit(&mut self, limit: Duration) -> Option<Exit> {
        #[cfg(target_os = "macos")]
        return self
            .inner
            .as_deref_mut()
            .expect("a LiveSession is live until it ends")
            .exit(limit);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = limit;
            match self.never {}
        }
    }

    /// End the session (stop, kill, scan until quiescent, within the spec's
    /// end policy), stop the relay and the stub, and report. A program still
    /// running is reported as [`Exit::Running`].
    pub fn end(self) -> SessionReport {
        #[cfg(target_os = "macos")]
        {
            let mut this = self;
            this.inner
                .take()
                .expect("a LiveSession is live until it ends")
                .end()
        }
        #[cfg(not(target_os = "macos"))]
        match self.never {}
    }
}

/// Start one session interactively; see the crate documentation.
///
/// `Err` means nothing was launched. The spec's `run_timeout` is not used:
/// the caller bounds its own waits and ends the session.
#[cfg(target_os = "macos")]
pub fn start_session(spec: SessionSpec) -> Result<Started, HarnessError> {
    Ok(match mac::launch(spec, true)? {
        mac::Launch::Live(inner, Some(pipes)) => {
            Started::Running(LiveSession { inner: Some(inner) }, pipes)
        }
        mac::Launch::Live(inner, None) => {
            // launch(_, true) always returns the pipes; ending here keeps the
            // always-ended promise even if that is ever broken.
            Started::LaunchFailed(Box::new(inner.end()))
        }
        mac::Launch::Failed(report) => Started::LaunchFailed(report),
    })
}

/// Start one session interactively; see the crate documentation. Needs macOS.
#[cfg(not(target_os = "macos"))]
pub fn start_session(spec: SessionSpec) -> Result<Started, HarnessError> {
    check_spec(&spec)?;
    Err(HarnessError::Unsupported)
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use mitzo_containment::journal::FileJournal;
    use mitzo_containment::macos::{
        ApplyMode, Containment, LaunchRequest, SelfTestConfig, SelfTestProof, Session, StdioSpec,
        self_test, wait_own_child,
    };
    use mitzo_containment::markers::MarkerStore;
    use mitzo_containment::session::SessionId;
    use mitzo_containment::terminate::{EndOutcome, EndPolicy};

    use crate::capture::Collector;

    /// Proofs of the self-test, one per gate and apply mode, for this process.
    static PROOFS: std::sync::Mutex<Vec<SelfTestProof>> = std::sync::Mutex::new(Vec::new());

    /// The proof that admits a containment instance: the self-test runs once
    /// per process for each gate and mode, the first time a session needs it.
    /// A failed self-test is a setup failure: nothing is launched.
    fn proof(
        gate: &Path,
        mode: ApplyMode,
        policy: &EndPolicy,
    ) -> Result<SelfTestProof, HarnessError> {
        let mut proofs = PROOFS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(p) = proofs.iter().find(|p| p.gate() == gate && p.mode() == mode) {
            return Ok(p.clone());
        }
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work_dir = std::env::temp_dir().join(format!(
            "mitzo-harness-selftest-{}-{nanos}",
            std::process::id()
        ));
        let report = self_test(&SelfTestConfig {
            work_dir: work_dir.clone(),
            gate: gate.to_path_buf(),
            mode,
            policy: policy.clone(),
        });
        let _ = std::fs::remove_dir_all(&work_dir);
        let p = report.proof().cloned().ok_or_else(|| {
            let failed: Vec<String> = report
                .checks
                .iter()
                .filter(|c| !c.passed)
                .map(|c| format!("{}: {}", c.name, c.detail))
                .collect();
            HarnessError::Setup("self-test", failed.join("; "))
        })?;
        proofs.push(p.clone());
        Ok(p)
    }

    fn end_of(o: &EndOutcome) -> End {
        match o {
            EndOutcome::Quiesced(q) => End::Quiesced {
                rounds: q.rounds,
                killed: q.killed.len(),
                sweep_signals: q.sweep.map(|s| s.killed).unwrap_or(0),
            },
            EndOutcome::Unavailable(u) => End::Unavailable {
                reason: format!("{:?}", u.reason),
            },
        }
    }

    fn exit_of(status: Option<i32>) -> Exit {
        match status {
            None => Exit::TimedOut,
            Some(st) if libc::WIFEXITED(st) => Exit::Code(libc::WEXITSTATUS(st)),
            Some(st) if libc::WIFSIGNALED(st) => Exit::Signal(libc::WTERMSIG(st)),
            Some(st) => Exit::Signal(st),
        }
    }

    /// A launched session, until it is ended.
    pub(super) struct Live {
        containment: Containment<FileJournal>,
        session: Session,
        plumbing: Plumbing,
        dirs: Dirs,
        /// `None` when the caller reads standard output.
        stdout: Option<Collector>,
        stderr: Collector,
        output_grace: Duration,
        /// The program's wait status, once reaped.
        status: Option<i32>,
        /// When the gated launch released the program.
        launched_at: SystemTime,
    }

    pub(super) enum Launch {
        Live(Box<Live>, Option<SessionPipes>),
        Failed(Box<SessionReport>),
    }

    impl Live {
        pub(super) fn pid(&self) -> i32 {
            self.session.root().pid
        }

        pub(super) fn exit(&mut self, limit: Duration) -> Option<Exit> {
            if self.status.is_none() {
                self.status = wait_own_child(self.pid(), limit);
            }
            self.status.map(|st| exit_of(Some(st)))
        }

        /// End an interactive session: a program still running is reported
        /// as [`Exit::Running`].
        pub(super) fn end(mut self) -> SessionReport {
            let exit = self.exit(Duration::ZERO).unwrap_or(Exit::Running);
            self.finish(exit)
        }

        /// Always end the session, whether the program exited or not, then
        /// stop the plumbing and collect the output.
        fn finish(self, exit: Exit) -> SessionReport {
            let end_began_at = SystemTime::now();
            let end = match self.containment.end(self.session) {
                Ok(o) => end_of(&o),
                Err(e) => End::NotRecorded {
                    quiesced: e.outcome.is_quiesced(),
                    error: e.error,
                },
            };
            let (upstream, relay_forwarded, relay_log) = self.plumbing.stop();
            SessionReport {
                run_dir: self.dirs.run.clone(),
                work_dir: self.dirs.work.clone(),
                exit,
                stdout: self
                    .stdout
                    .map(|c| c.finish(self.output_grace))
                    .unwrap_or_default(),
                stderr: self.stderr.finish(self.output_grace),
                upstream,
                relay_forwarded,
                relay_log,
                launched_at: Some(self.launched_at),
                end_began_at: Some(end_began_at),
                end,
            }
        }
    }

    pub(super) fn run(spec: SessionSpec) -> Result<SessionReport, HarnessError> {
        let run_timeout = spec.run_timeout;
        match launch(spec, false)? {
            Launch::Failed(report) => Ok(*report),
            Launch::Live(mut live, _) => {
                live.status = wait_own_child(live.pid(), run_timeout);
                let exit = exit_of(live.status);
                Ok(live.finish(exit))
            }
        }
    }

    /// Steps 1 to 3: the plumbing, then the gated launch. With `interactive`,
    /// standard input and output are pipes returned to the caller; otherwise
    /// standard input is `/dev/null` and standard output is collected.
    pub(super) fn launch(mut spec: SessionSpec, interactive: bool) -> Result<Launch, HarnessError> {
        check_spec(&spec)?;
        canonicalize_paths(&mut spec)?;
        let session_id =
            SessionId::new(spec.name.clone()).map_err(|e| HarnessError::Spec(format!("{e:?}")))?;
        let gate = std::fs::canonicalize(&spec.gate)
            .map_err(|e| HarnessError::Setup("gate", e.to_string()))?;
        let mode = match spec.apply {
            Apply::SandboxExec => ApplyMode::SandboxExec,
            Apply::InGate => ApplyMode::InGate,
        };
        let proof = proof(&gate, mode, &spec.end_policy)?;
        let dirs = prepare(&spec)?;
        let journal = FileJournal::open(&dirs.journal)
            .map_err(|e| HarnessError::Setup("journal", format!("{e:?}")))?;
        let markers = MarkerStore::open(&dirs.markers)
            .map_err(|e| HarnessError::Setup("markers", format!("{e:?}")))?;
        let mut containment = Containment::new(
            journal,
            markers,
            gate,
            vec![dirs.journal.clone()],
            mode,
            spec.end_policy.clone(),
        );
        containment
            .admit(&proof)
            .map_err(|e| HarnessError::Setup("admission", e.to_string()))?;
        let plumbing = Plumbing::start(
            &spec.name,
            spec.policy.clone(),
            spec.budget,
            spec.responder.clone(),
        )?;
        let client = match relay_client_env(&mut spec, plumbing.relay_endpoint(), &dirs) {
            Ok(env) => env,
            Err(e) => {
                // Nothing was launched: stop the plumbing, then refuse.
                drop(plumbing.stop());
                return Err(e);
            }
        };
        // The launch adds the setid denials and protects the journal and the
        // marker root itself.
        let profile = profile_for(&spec, &dirs, plumbing.relay_port());
        let env = session_env(&spec, &profile, &dirs, client);
        let pipe = |stage| std::io::pipe().map_err(|e| HarnessError::Setup(stage, e.to_string()));
        let (out_r, out_w) = pipe("stdout pipe")?;
        let (err_r, err_w) = pipe("stderr pipe")?;
        // Our ends are close-on-exec, so the program holds only its own: when
        // the caller drops the stdin writer the program reads end of file.
        let (stdin, stdin_writer) = if interactive {
            let (r, w) = pipe("stdin pipe")?;
            (StdioSpec::Fd(r.into()), Some(w))
        } else {
            (StdioSpec::Null, None)
        };
        // The write ends move into the launch: they close in this process when
        // the request is consumed, so end of file means every session writer
        // has closed.
        let (stdout, stdout_reader) = if interactive {
            (None, Some(out_r))
        } else {
            (Some(Collector::spawn(out_r, spec.output_limit)), None)
        };
        let stderr = Collector::spawn(err_r, spec.output_limit);

        let request = LaunchRequest {
            session: session_id,
            profile,
            argv: spec.argv.clone(),
            env,
            cwd: Some(dirs.work.clone()),
            stdio: [
                stdin,
                StdioSpec::Fd(out_w.into()),
                StdioSpec::Fd(err_w.into()),
            ],
            ready_timeout: spec.ready_timeout,
        };
        match containment.launch(request) {
            Err(e) => {
                let (upstream, relay_forwarded, relay_log) = plumbing.stop();
                Ok(Launch::Failed(Box::new(SessionReport {
                    run_dir: dirs.run.clone(),
                    work_dir: dirs.work.clone(),
                    exit: Exit::NotStarted,
                    stdout: stdout
                        .map(|c| c.finish(spec.output_grace))
                        .unwrap_or_default(),
                    stderr: stderr.finish(spec.output_grace),
                    upstream,
                    relay_forwarded,
                    relay_log,
                    launched_at: None,
                    end_began_at: None,
                    end: End::LaunchFailed {
                        error: e.to_string(),
                        cleanup_quiesced: e.cleanup.as_ref().map(|c| c.outcome.is_quiesced()),
                    },
                })))
            }
            Ok(session) => {
                let launched_at = SystemTime::now();
                let pipes = match (stdin_writer, stdout_reader) {
                    (Some(stdin), Some(stdout)) => Some(SessionPipes { stdin, stdout }),
                    _ => None,
                };
                Ok(Launch::Live(
                    Box::new(Live {
                        containment,
                        session,
                        plumbing,
                        dirs,
                        stdout,
                        stderr,
                        output_grace: spec.output_grace,
                        status: None,
                        launched_at,
                    }),
                    pipes,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;

    fn spec(root: &Path) -> SessionSpec {
        SessionSpec::new(
            "t1",
            vec!["/usr/bin/true".into()],
            root,
            Path::new("/nonexistent/gate"),
            RequestPolicy::new(&["stub-model"]),
            messages_responder("stub-reply"),
        )
    }

    fn access() -> RelayAccess {
        RelayAccess {
            base_url: "http://127.0.0.1:1".into(),
            stand_in: "stand-in-value".into(),
            home: "h".into(),
            work: "w".into(),
            tmp: "t".into(),
        }
    }

    #[test]
    fn a_client_setup_chooses_the_relay_variables_but_not_the_session_ones() {
        let ok: ClientSetup =
            Box::new(|a: &RelayAccess| Ok(vec![("MODEL_BASE".into(), a.base_url.clone())]));
        assert_eq!(
            run_client_setup(ok, &access()).unwrap(),
            vec![("MODEL_BASE".to_string(), "http://127.0.0.1:1".to_string())]
        );
        for name in SESSION_ENV {
            let bad: ClientSetup =
                Box::new(move |_: &RelayAccess| Ok(vec![(name.to_string(), "x".into())]));
            assert!(matches!(
                run_client_setup(bad, &access()),
                Err(HarnessError::Setup("client setup", _))
            ));
        }
        let fails: ClientSetup = Box::new(|_: &RelayAccess| Err("no".into()));
        assert!(run_client_setup(fails, &access()).is_err());
        assert!(!format!("{:?}", access()).contains("stand-in-value"));
    }

    #[test]
    fn paths_are_resolved_before_the_profile() {
        let root = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(root.path()).unwrap();
        std::fs::create_dir(real.join("bin")).unwrap();
        std::fs::write(real.join("bin/prog"), b"").unwrap();
        std::os::unix::fs::symlink(real.join("bin/prog"), real.join("link")).unwrap();
        std::os::unix::fs::symlink(real.join("bin"), real.join("binlink")).unwrap();
        let mut s = spec(root.path());
        s.argv = vec![real.join("link").display().to_string(), "arg".into()];
        s.exec_roots = vec![real.join("binlink")];
        s.read_roots = vec![real.join("bin/../bin")];
        canonicalize_paths(&mut s).unwrap();
        assert_eq!(
            s.argv,
            vec![real.join("bin/prog").display().to_string(), "arg".into()]
        );
        assert_eq!(s.exec_roots, vec![real.join("bin")]);
        assert_eq!(s.read_roots, vec![real.join("bin")]);
        let mut s = spec(root.path());
        s.read_roots = vec![real.join("missing")];
        assert!(matches!(
            canonicalize_paths(&mut s),
            Err(HarnessError::Spec(_))
        ));
    }

    #[test]
    fn spec_checks() {
        let root = tempfile::tempdir().unwrap();
        assert!(check_spec(&spec(root.path())).is_ok());
        for name in ["", ".", "..", "a/b", "a b"] {
            let mut s = spec(root.path());
            s.name = name.into();
            assert!(
                matches!(check_spec(&s), Err(HarnessError::Spec(_))),
                "{name:?}"
            );
        }
        let mut s = spec(root.path());
        s.argv = vec!["true".into()];
        assert!(check_spec(&s).is_err());
        s.argv = vec![];
        assert!(check_spec(&s).is_err());
        for k in spec(root.path()).reserved_env() {
            let mut s = spec(root.path());
            s.env.push((k.to_string(), "x".into()));
            assert!(check_spec(&s).is_err(), "{k}");
        }
        let mut s = spec(root.path());
        s.output_limit = 0;
        assert!(check_spec(&s).is_err());
    }

    /// A Codex-shaped delivery: the relay under names of the plan's own.
    fn other_names() -> RelayDelivery {
        RelayDelivery {
            base_url_var: Some("MITZO_TEST_RELAY_URL".into()),
            stand_in_var: "MITZO_TEST_STAND_IN".into(),
        }
    }

    #[test]
    fn a_default_spec_reserves_what_it_always_did() {
        let root = tempfile::tempdir().unwrap();
        // Claude Code's names, in the order the constant RESERVED_ENV had
        // before the delivery came from the plan.
        assert_eq!(
            spec(root.path()).reserved_env(),
            [
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_API_KEY",
                "HOME",
                "TMPDIR",
                "CLAUDE_CODE_TMPDIR",
                "GIT_CONFIG_NOSYSTEM",
                "GIT_ATTR_NOSYSTEM",
            ]
        );
        assert_eq!(
            spec(root.path()).relay_delivery,
            RelayDelivery::claude_code()
        );
    }

    #[test]
    fn a_spec_may_not_set_a_variable_its_plan_reserves() {
        let root = tempfile::tempdir().unwrap();
        let with = |env: (&str, &str)| {
            let mut s = spec(root.path());
            s.relay_delivery = other_names();
            s.env.push((env.0.into(), env.1.into()));
            check_spec(&s)
        };
        for k in [
            "MITZO_TEST_RELAY_URL",
            "MITZO_TEST_STAND_IN",
            "HOME",
            "TMPDIR",
        ] {
            assert!(matches!(with((k, "x")), Err(HarnessError::Spec(_))), "{k}");
        }
        // Claude Code's names are this plan's to leave alone, not the harness's.
        assert!(with(("ANTHROPIC_API_KEY", "x")).is_ok());
        // A delivery that names one of the harness's own, or no valid name,
        // is refused before anything starts.
        for d in [
            RelayDelivery {
                base_url_var: None,
                stand_in_var: "HOME".into(),
            },
            RelayDelivery {
                base_url_var: Some("TMPDIR".into()),
                stand_in_var: "K".into(),
            },
            RelayDelivery {
                base_url_var: Some("K".into()),
                stand_in_var: "K".into(),
            },
            // The harness sets PATH itself (session_env).
            RelayDelivery {
                base_url_var: Some("PATH".into()),
                stand_in_var: "K".into(),
            },
            RelayDelivery {
                base_url_var: None,
                stand_in_var: "PATH".into(),
            },
            RelayDelivery {
                base_url_var: None,
                stand_in_var: "A=B".into(),
            },
        ] {
            let mut s = spec(root.path());
            s.relay_delivery = d.clone();
            assert!(
                matches!(check_spec(&s), Err(HarnessError::Spec(_))),
                "{d:?}"
            );
        }
    }

    /// A relay as [`Plumbing::relay_endpoint`] gives it, without starting
    /// one (binding a listener is not allowed everywhere tests run).
    fn endpoint() -> RelayEndpoint {
        RelayEndpoint {
            base_url: "http://127.0.0.1:4242".into(),
            stand_in: "stand-in-for-4242".into(),
        }
    }

    /// The environment a launch of `s` would give its program, with the relay
    /// [`endpoint`], and what `/usr/bin/env` run with exactly that
    /// environment prints. The gated launch passes the environment through
    /// unchanged (the sandboxed suite shows the same under containment, on
    /// macOS).
    fn program_env(mut s: SessionSpec) -> (Vec<(String, String)>, Vec<String>) {
        check_spec(&s).unwrap();
        let dirs = prepare(&s).unwrap();
        let profile = profile_for(&s, &dirs, 4242);
        let client = relay_client_env(&mut s, endpoint(), &dirs).unwrap();
        let env = session_env(&s, &profile, &dirs, client);
        let out = std::process::Command::new("/usr/bin/env")
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap();
        assert!(out.status.success());
        let lines = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        (env, lines)
    }

    #[test]
    fn a_plan_with_other_variable_names_reaches_the_program() {
        let root = tempfile::tempdir().unwrap();
        let relay = endpoint();
        let mut s = spec(root.path());
        s.relay_delivery = other_names();
        let (_, lines) = program_env(s);
        assert!(
            lines.contains(&format!("MITZO_TEST_RELAY_URL={}", relay.base_url)),
            "{lines:?}"
        );
        assert!(
            lines.contains(&format!("MITZO_TEST_STAND_IN={}", relay.stand_in)),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.starts_with("ANTHROPIC_")),
            "{lines:?}"
        );

        // A delivery whose address is in a file sets only the stand-in.
        let mut s = spec(root.path());
        s.name = "file".into();
        s.relay_delivery = RelayDelivery {
            base_url_var: None,
            stand_in_var: "MITZO_TEST_STAND_IN".into(),
        };
        let (_, lines) = program_env(s);
        assert!(lines.contains(&format!("MITZO_TEST_STAND_IN={}", relay.stand_in)));
        assert!(
            !lines.iter().any(|l| l.contains(&relay.base_url)),
            "{lines:?}"
        );
    }

    #[test]
    fn claude_codes_environment_is_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let mut s = spec(root.path());
        s.env.push(("FOO".into(), "bar".into()));
        let home = std::fs::canonicalize(root.path())
            .unwrap()
            .join("t1/session/home");
        let (env, lines) = program_env(s);
        // The same variables, values and order as before the delivery came
        // from the plan: the profile's, HOME, the two Anthropic variables
        // (the relay's base URL, then the stand-in), PATH, then the spec's.
        let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "TMPDIR",
                "CLAUDE_CODE_TMPDIR",
                "GIT_CONFIG_NOSYSTEM",
                "GIT_ATTR_NOSYSTEM",
                "HOME",
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_API_KEY",
                "PATH",
                "FOO",
            ]
        );
        assert_eq!(
            env[5..7],
            [
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "http://127.0.0.1:4242".to_string()
                ),
                (
                    "ANTHROPIC_API_KEY".to_string(),
                    "stand-in-for-4242".to_string()
                ),
            ]
        );
        assert!(lines.contains(&"ANTHROPIC_BASE_URL=http://127.0.0.1:4242".to_string()));
        assert!(lines.contains(&"ANTHROPIC_API_KEY=stand-in-for-4242".to_string()));
        assert!(lines.contains(&format!("HOME={}", home.display())));
    }

    #[test]
    fn a_client_setup_still_replaces_the_delivery() {
        let root = tempfile::tempdir().unwrap();
        let mut s = spec(root.path());
        s.client_setup = Some(Box::new(|a: &RelayAccess| {
            Ok(vec![("OWN".into(), a.base_url.clone())])
        }));
        let (env, _) = program_env(s);
        assert!(env.contains(&("OWN".into(), endpoint().base_url)));
        assert!(!env.iter().any(|(k, _)| k.starts_with("ANTHROPIC_")));
    }

    #[test]
    fn layout_profile_and_environment() {
        let root = tempfile::tempdir().unwrap();
        let mut s = spec(root.path());
        s.env.push(("FOO".into(), "bar".into()));
        let canon = std::fs::canonicalize(root.path()).unwrap();
        s.write_denied = vec![canon.join("t1/session/home/.codex/rules")];
        let dirs = prepare(&s).unwrap();
        assert_eq!(dirs.run, canon.join("t1"));
        for d in [&dirs.home, &dirs.work, &dirs.tmp] {
            assert!(d.is_dir());
        }
        // A second run with the same name is refused rather than reused.
        assert!(matches!(
            prepare(&s),
            Err(HarnessError::Setup("run directory", _))
        ));

        let p = profile_for(&s, &dirs, 4242);
        assert_eq!(p.relay_port, Some(4242));
        assert_eq!(p.executables, vec![PathBuf::from("/usr/bin/true")]);
        assert_eq!(p.write_roots, vec![dirs.home.clone(), dirs.work.clone()]);
        assert_eq!(p.write_denied, vec![dirs.home.join(".codex/rules")]);
        assert_eq!(p.read_roots, vec![dirs.session.clone()]);
        assert_eq!(p.protected, vec![dirs.journal.clone()]);
        // Journal and markers sit outside every root the session can touch, so
        // the profile renders. (On Linux the temporary directory is /tmp,
        // which the profile refuses as a write root, so this runs on macOS.)
        #[cfg(target_os = "macos")]
        {
            let gate = canon.join("gate");
            let rendered = p.render(&dirs.markers.join("a"), &dirs.markers.join("b"), &gate);
            assert!(rendered.is_ok(), "{rendered:?}");
        }

        let env = session_env(
            &s,
            &p,
            &dirs,
            vec![("ANTHROPIC_BASE_URL".into(), "u".into())],
        );
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("HOME"), Some(dirs.home.to_str().unwrap()));
        assert_eq!(get("TMPDIR"), Some(dirs.tmp.to_str().unwrap()));
        assert_eq!(get("GIT_CONFIG_NOSYSTEM"), Some("1"));
        assert_eq!(get("PATH"), Some("/usr/bin:/bin"));
        assert_eq!(get("ANTHROPIC_BASE_URL"), Some("u"));
        assert_eq!(get("FOO"), Some("bar"));
    }

    #[test]
    fn report_contained() {
        let r = |end| SessionReport {
            run_dir: PathBuf::new(),
            work_dir: PathBuf::new(),
            exit: Exit::NotStarted,
            stdout: Captured::default(),
            stderr: Captured::default(),
            upstream: vec![],
            relay_forwarded: 0,
            relay_log: vec![],
            launched_at: None,
            end_began_at: None,
            end,
        };
        assert!(
            r(End::Quiesced {
                rounds: 2,
                killed: 0,
                sweep_signals: 0
            })
            .contained()
        );
        assert!(!r(End::Unavailable { reason: "x".into() }).contained());
        assert!(
            r(End::LaunchFailed {
                error: "x".into(),
                cleanup_quiesced: None
            })
            .contained()
        );
        assert!(
            !r(End::LaunchFailed {
                error: "x".into(),
                cleanup_quiesced: Some(false)
            })
            .contained()
        );
        assert!(
            !r(End::NotRecorded {
                quiesced: false,
                error: "x".into()
            })
            .contained()
        );
    }

    /// One Messages request to the relay; returns (status, body).
    fn post(port: u16, key: &str, body: &str) -> (u16, String) {
        let headers = format!("x-api-key: {key}\r\nanthropic-version: 2023-06-01\r\n");
        post_to(port, "/v1/messages", &headers, body)
    }

    /// One plain HTTP/1.1 request to the relay; returns (status, body).
    fn post_to(port: u16, path: &str, headers: &str, body: &str) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(
            s,
            "POST {path} HTTP/1.1\r\nhost: 127.0.0.1\r\n{headers}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out.split(' ').nth(1).unwrap_or("0").parse().unwrap_or(0);
        let body = out
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or_default();
        (status, body)
    }

    #[test]
    fn relay_forwards_to_the_stub_with_its_own_credential() {
        let p = Plumbing::start(
            "plumbing",
            RequestPolicy::new(&["stub-model"]),
            4,
            messages_responder("stub-reply"),
        )
        .unwrap();
        let key = p.stand_in().expose().to_string();
        let env = p.client_env();
        assert_eq!(env[0].1, format!("http://127.0.0.1:{}", p.relay_port()));
        assert_eq!(env[1].1, key);
        // Claude Code's delivery is the old fixed pair, and another plan's
        // names carry the same two values.
        assert_eq!(env[0].0, "ANTHROPIC_BASE_URL");
        assert_eq!(env[1].0, "ANTHROPIC_API_KEY");
        assert_eq!(env.len(), 2);
        assert_eq!(p.client_env_for(&RelayDelivery::claude_code()), env);
        assert_eq!(
            p.client_env_for(&other_names()),
            vec![
                ("MITZO_TEST_RELAY_URL".to_string(), env[0].1.clone()),
                ("MITZO_TEST_STAND_IN".to_string(), key.clone()),
            ]
        );
        let msg =
            r#"{"model":"stub-model","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#;
        let (status, body) = post(p.relay_port(), &key, msg);
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("stub-reply"));
        // A model off the list is refused by the relay and never forwarded.
        let (status, _) = post(
            p.relay_port(),
            &key,
            r#"{"model":"other","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#,
        );
        assert_eq!(status, 403);
        // A wrong stand-in is refused.
        assert_eq!(post(p.relay_port(), "wrong", msg).0, 401);
        let (upstream, forwarded, log) = p.stop();
        assert_eq!(forwarded, 1);
        assert_eq!(upstream.len(), 1);
        let r = &upstream[0];
        assert_eq!(r.path(), "/v1/messages");
        assert_eq!(r.body, msg.as_bytes());
        // The stub sees the relay's credential, never the session's stand-in.
        assert_eq!(r.header("x-api-key"), vec![STUB_CREDENTIAL]);
        assert!(!r.headers.iter().any(|(_, v)| v.contains(&key)));
        assert_eq!(log.len(), 3);
    }

    #[test]
    fn relay_for_an_openai_policy_holds_an_openai_key() {
        let (responder, _) = script_responder(
            mitzo_harness::ModelApi::OpenAiResponses,
            ModelScript::new(Reply::text("stub-reply")),
        )
        .unwrap();
        let p = Plumbing::start(
            "plumbing-openai",
            RequestPolicy::for_provider(Provider::OpenAiResponses, &["stub-model"]),
            4,
            responder,
        )
        .unwrap();
        let key = p.stand_in().expose().to_string();
        let msg = r#"{"model":"stub-model","stream":true,"store":false,"input":[{"role":"user","content":[{"type":"input_text","text":"hi"}]}]}"#;
        let send = |key: &str| {
            let headers = format!("authorization: Bearer {key}\r\n");
            post_to(p.relay_port(), "/v1/responses", &headers, msg)
        };
        let (status, body) = send(&key);
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("stub-reply"), "{body}");
        // A wrong stand-in is refused.
        assert_eq!(send("wrong").0, 401);
        let (upstream, forwarded, _) = p.stop();
        assert_eq!(forwarded, 1);
        assert_eq!(upstream.len(), 1);
        let r = &upstream[0];
        assert_eq!(r.path(), "/v1/responses");
        // The relay's credential goes out as OpenAI takes it, and the
        // session's stand-in does not.
        assert_eq!(
            r.header("authorization"),
            vec![format!("Bearer {STUB_CREDENTIAL}")]
        );
        assert!(r.header("x-api-key").is_empty());
        assert!(!r.headers.iter().any(|(_, v)| v.contains(&key)));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn run_session_is_unsupported_off_macos() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            run_session(spec(root.path())),
            Err(HarnessError::Unsupported)
        ));
        assert!(matches!(
            start_session(spec(root.path())),
            Err(HarnessError::Unsupported)
        ));
    }
}
