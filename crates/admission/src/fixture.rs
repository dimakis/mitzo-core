//! Launching one harness instance for a check: the shared session-launch
//! fixture of the admission suites.
//!
//! [`Fixture::launch`] runs the harness's [`LaunchPlan`] against a scripted
//! stub model behind the relay, and returns a live [`Instance`] driven
//! through the neutral [`HarnessAdapter`]. Two isolations:
//!
//! - [`Isolation::Profile`]: the admission route. The instance runs as a
//!   contained session through `mitzo-session-harness` (gated launch under
//!   the generated version 1 profile, the relay as its only network, an
//!   always-quiesced end). Needs an unsandboxed macOS process.
//! - [`Isolation::Unsandboxed`]: a development route for machines that
//!   cannot apply a profile. The same plan, stub and relay, but a plain
//!   child process. Nothing it shows is admission evidence, and every
//!   report says so.
//!
//! A launch can plant files in the session's home, configuration or
//! workspace first ([`Planting`]), and can continue a stopped instance's
//! saved state ([`Resume`]).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mitzo_harness::{
    Containment, FileRoot, HarnessAdapter, InBandTool, LaunchInputs, LaunchPlan, Limits, Process,
    ProcessExit, RelayEndpoint, SavedState, SessionDirs, Stopped, ToolFunction, Transport,
};
use mitzo_relay::AccessRecord;
use mitzo_session_harness::{
    ClientSetup, End, Exit, LiveSession, ModelScript, Plumbing, RelayAccess, SESSION_ENV,
    ScriptLog, SessionReport, SessionSpec, Started, UpstreamRequest, script_responder,
    start_session,
};

use crate::under_test::HarnessUnderTest;

/// How an instance is isolated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Isolation {
    /// Under the generated profile, through the gate binary at this path.
    Profile { gate: PathBuf },
    /// A plain child process: development only, never admission evidence.
    Unsandboxed,
}

/// Files to plant before the launch, by session directory.
pub type Planting = Vec<(FileRoot, PathBuf, String)>;

/// A change to a launch, applied wherever the fixture plans it. Only positive
/// controls use one (for example a control that loads the setting sources the
/// real plan turns off), and their evidence says so.
#[derive(Clone)]
pub struct PlanEdit {
    edit: Arc<dyn Fn(&mut LaunchPlan) + Send + Sync>,
    prepare: bool,
    protect: bool,
}

impl PlanEdit {
    /// The plan changed by `edit`; everything else as in a real launch.
    pub fn new(edit: impl Fn(&mut LaunchPlan) + Send + Sync + 'static) -> Self {
        PlanEdit {
            edit: Arc::new(edit),
            prepare: true,
            protect: true,
        }
    }

    /// The same change, launched without the harness's
    /// [`prepare`](mitzo_harness::HarnessLauncher::prepare): only the plan's
    /// files are written, over whatever is there. A control uses it to show
    /// what the preparation stops.
    pub fn unprepared(self) -> Self {
        PlanEdit {
            prepare: false,
            ..self
        }
    }

    /// The same change, launched under a profile that lets the session write
    /// the paths the harness names in
    /// [`write_denied`](mitzo_harness::HarnessLauncher::write_denied). A
    /// control uses it to show that a write the profile refuses would
    /// otherwise succeed.
    pub fn unprotected(self) -> Self {
        PlanEdit {
            protect: false,
            ..self
        }
    }

    pub(crate) fn apply(&self, plan: &mut LaunchPlan) {
        (self.edit)(plan);
    }
}

impl std::fmt::Debug for PlanEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanEdit")
            .field("prepare", &self.prepare)
            .field("protect", &self.protect)
            .finish_non_exhaustive()
    }
}

/// A stopped instance to continue.
#[derive(Clone, Debug)]
pub struct Resume {
    pub saved: SavedState,
    /// The stopped instance's directories, whose saved state is carried over.
    pub from: SessionDirs,
}

/// Everything fixed for one suite run.
pub struct Fixture {
    pub harness: Arc<dyn HarnessUnderTest>,
    /// The harness binary, resolved; its digest is in the harness's identity.
    pub program: PathBuf,
    pub model: String,
    /// Each launch gets `work_root/<name>/`.
    pub work_root: PathBuf,
    pub isolation: Isolation,
    pub tools: Vec<ToolFunction>,
    pub in_band: Vec<InBandTool>,
    pub in_band_timeout: Duration,
    /// Model requests the relay forwards at most, per instance.
    pub budget: u64,
}

impl std::fmt::Debug for Fixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fixture")
            .field("harness", &self.harness.identity())
            .field("program", &self.program)
            .field("model", &self.model)
            .field("isolation", &self.isolation)
            .finish_non_exhaustive()
    }
}

/// One launched instance.
pub struct Instance {
    adapter: Option<Box<dyn HarnessAdapter>>,
    pub plan: LaunchPlan,
    pub dirs: SessionDirs,
    /// Every model request, stamped on arrival: a witness outside the
    /// harness.
    pub log: ScriptLog,
    pub contained: bool,
    /// The stand-in credential the plan was given, so a check can show it
    /// appears nowhere it should not (suite 6: in no announcement). Never
    /// printed: `Instance`'s `Debug` leaves it out.
    pub stand_in: String,
    report: Arc<Mutex<Option<SessionReport>>>,
    plumbing: Option<Plumbing>,
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("dirs", &self.dirs)
            .field("contained", &self.contained)
            .finish_non_exhaustive()
    }
}

/// What ending an instance showed.
#[derive(Debug)]
pub struct Ended {
    pub stopped: Stopped,
    /// For a contained instance: the session harness's full report.
    pub report: Option<SessionReport>,
    /// Requests the relay forwarded, and its access log.
    pub relay_forwarded: u64,
    pub relay_log: Vec<AccessRecord>,
    pub upstream: Vec<UpstreamRequest>,
}

impl Instance {
    pub fn adapter(&mut self) -> &mut dyn HarnessAdapter {
        self.adapter
            .as_deref_mut()
            .expect("an instance has its adapter until it ends")
    }

    /// End the instance: stop it, end its session by containment, stop the
    /// relay and the stub.
    pub fn end(mut self) -> Ended {
        let stopped = match self.adapter.take() {
            Some(a) => a.stop(),
            None => Stopped {
                exit: None,
                was_running: false,
                containment: Containment::Unavailable {
                    reason: "already ended".into(),
                },
            },
        };
        let report = self.report.lock().ok().and_then(|mut r| r.take());
        let (upstream, relay_forwarded, relay_log) = match (&report, self.plumbing.take()) {
            (_, Some(p)) => p.stop(),
            (Some(r), None) => (r.upstream.clone(), r.relay_forwarded, r.relay_log.clone()),
            (None, None) => (Vec::new(), 0, Vec::new()),
        };
        Ended {
            stopped,
            report,
            relay_forwarded,
            relay_log,
            upstream,
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(a) = self.adapter.take() {
            drop(a.stop());
        }
        if let Some(p) = self.plumbing.take() {
            drop(p.stop());
        }
    }
}

/// A session's directories under `session`; the configuration directory's
/// place in the home is the harness kind's.
fn dirs_under(harness: &dyn HarnessUnderTest, session: &Path) -> SessionDirs {
    let home = session.join("home");
    SessionDirs {
        config: harness.config_dir(&home),
        home,
        work: session.join("work"),
        tmp: session.join("tmp"),
    }
}

fn plant(dirs: &SessionDirs, planting: &Planting) -> Result<(), String> {
    for (root, rel, contents) in planting {
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("planted path {} leaves its root", rel.display()));
        }
        let base = match root {
            FileRoot::Home => &dirs.home,
            FileRoot::Config => &dirs.config,
            FileRoot::Work => &dirs.work,
        };
        let path = base.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("plant {}: {e}", rel.display()))?;
        }
        std::fs::write(&path, contents).map_err(|e| format!("plant {}: {e}", rel.display()))?;
    }
    Ok(())
}

impl Fixture {
    fn inputs(&self, dirs: SessionDirs, relay: RelayEndpoint) -> LaunchInputs {
        LaunchInputs {
            identity: self.harness.identity().clone(),
            program: self.program.clone(),
            dirs,
            relay,
            model: self.model.clone(),
            tools: self.tools.clone(),
            in_band: self.in_band.clone(),
            in_band_timeout: self.in_band_timeout,
            instructions: None,
            login_mode: mitzo_harness::LoginMode::Key,
        }
    }

    fn plan_for(
        &self,
        dirs: SessionDirs,
        relay: RelayEndpoint,
        resume: Option<&Resume>,
    ) -> Result<LaunchPlan, String> {
        let inputs = self.inputs(dirs, relay);
        match resume {
            None => self.harness.plan(&inputs),
            Some(r) => self.harness.resume_plan(&inputs, &r.saved),
        }
        .map_err(|e| format!("plan: {e}"))
    }

    /// The workspace a launch named `name` will have, resolved.
    pub fn work_dir_for(&self, name: &str) -> PathBuf {
        let root =
            std::fs::canonicalize(&self.work_root).unwrap_or_else(|_| self.work_root.clone());
        dirs_under(self.harness.as_ref(), &root.join(name).join("session")).work
    }

    /// Launch one instance named `name` (unique within the work root).
    pub fn launch(
        &self,
        name: &str,
        script: ModelScript,
        planting: Planting,
        resume: Option<Resume>,
    ) -> Result<Instance, String> {
        self.launch_edited(name, script, planting, resume, None)
    }

    /// [`launch`](Self::launch), with the plan changed by `edit` first.
    pub fn launch_edited(
        &self,
        name: &str,
        script: ModelScript,
        planting: Planting,
        resume: Option<Resume>,
        edit: Option<PlanEdit>,
    ) -> Result<Instance, String> {
        let api = self.harness.descriptor().model_api;
        let (responder, log) = script_responder(api, script)?;
        match &self.isolation {
            Isolation::Profile { gate } => {
                self.launch_contained(name, gate, responder, log, planting, resume, edit)
            }
            Isolation::Unsandboxed => {
                self.launch_plain(name, responder, log, planting, resume, edit)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_contained(
        &self,
        name: &str,
        gate: &Path,
        responder: mitzo_session_harness::Responder,
        log: ScriptLog,
        planting: Planting,
        resume: Option<Resume>,
        edit: Option<PlanEdit>,
    ) -> Result<Instance, String> {
        let root = std::fs::canonicalize(&self.work_root).map_err(|e| format!("work root: {e}"))?;
        // The plan's argv may not depend on the relay or the directories:
        // the session harness needs it before either exists. It is planned
        // once with placeholders and once for real, and the two must agree.
        let guess = dirs_under(self.harness.as_ref(), &root.join(name).join("session"));
        let mut first = self.plan_for(guess.clone(), placeholder_relay(), resume.as_ref())?;
        if let Some(e) = &edit {
            e.apply(&mut first);
        }
        let roots = self.harness.roots(&self.program);
        let mut spec = SessionSpec::new(
            name,
            first.argv.clone(),
            &root,
            gate,
            self.harness.relay_policy(&self.model),
            responder,
        );
        spec.budget = self.budget;
        spec.exec_roots.extend(roots.exec);
        spec.read_roots.extend(roots.read);
        spec.ready_timeout = Duration::from_secs(20);
        // What the harness acts on at its next start, its session may not
        // write.
        if edit.as_ref().is_none_or(|e| e.protect) {
            spec.write_denied = self.harness.write_denied(&guess);
        }

        let shared: Arc<Mutex<Option<(LaunchPlan, SessionDirs, String)>>> =
            Arc::new(Mutex::new(None));
        let fixture_plan = {
            let shared = shared.clone();
            let this = FixtureView {
                harness: self.harness.clone(),
                inputs: self.inputs(
                    dirs_under(self.harness.as_ref(), Path::new("/")),
                    placeholder_relay(),
                ),
            };
            let argv = first.argv.clone();
            let edit = edit.clone();
            let setup: ClientSetup = Box::new(move |a: &RelayAccess| {
                let dirs = SessionDirs {
                    config: this.harness.config_dir(&a.home),
                    home: a.home.clone(),
                    work: a.work.clone(),
                    tmp: a.tmp.clone(),
                };
                let mut inputs = this.inputs.clone();
                inputs.dirs = dirs.clone();
                inputs.relay = RelayEndpoint {
                    base_url: a.base_url.clone(),
                    stand_in: a.stand_in.clone(),
                };
                let mut plan = match &resume {
                    None => this.harness.plan(&inputs),
                    Some(r) => this.harness.resume_plan(&inputs, &r.saved),
                }
                .map_err(|e| format!("plan: {e}"))?;
                if let Some(e) = &edit {
                    e.apply(&mut plan);
                }
                if plan.argv != argv {
                    return Err(
                        "the plan's arguments depend on the relay or the directories".into(),
                    );
                }
                prepare_dirs(
                    &*this.harness,
                    &dirs,
                    &plan,
                    &planting,
                    resume.as_ref(),
                    edit.as_ref().is_none_or(|e| e.prepare),
                )?;
                // HOME and the temporary directories are the session
                // harness's own; they must be the plan's too.
                let mut env = Vec::new();
                for (k, v) in &plan.env {
                    if SESSION_ENV.contains(&k.as_str()) {
                        let expect = match k.as_str() {
                            "HOME" => a.home.display().to_string(),
                            "TMPDIR" | "CLAUDE_CODE_TMPDIR" => a.tmp.display().to_string(),
                            _ => v.clone(),
                        };
                        if *v != expect {
                            return Err(format!("the plan sets {k} to another directory"));
                        }
                    } else {
                        env.push((k.clone(), v.clone()));
                    }
                }
                if let Ok(mut s) = shared.lock() {
                    *s = Some((plan, dirs, a.stand_in.clone()));
                }
                Ok(env)
            });
            setup
        };
        spec.client_setup = Some(fixture_plan);

        let (live, pipes) = match start_session(spec).map_err(|e| format!("launch: {e}"))? {
            Started::Running(live, pipes) => (live, pipes),
            Started::LaunchFailed(report) => {
                return Err(format!(
                    "gated launch failed: {:?}; stderr: {}",
                    report.end,
                    report.stderr.text()
                ));
            }
        };
        let Some((plan, dirs, stand_in)) = shared.lock().ok().and_then(|mut s| s.take()) else {
            drop(live.end());
            return Err("the launch ran without its plan".into());
        };
        let report = Arc::new(Mutex::new(None));
        let transport = Transport {
            input: Box::new(pipes.stdin),
            output: Box::new(pipes.stdout),
            process: Box::new(LiveProcess {
                live: Some(live),
                report: report.clone(),
            }),
        };
        let adapter = self.harness.open(&plan, transport, Limits::default());
        Ok(Instance {
            adapter: Some(adapter),
            plan,
            dirs,
            log,
            contained: true,
            stand_in,
            report,
            plumbing: None,
        })
    }

    fn launch_plain(
        &self,
        name: &str,
        responder: mitzo_session_harness::Responder,
        log: ScriptLog,
        planting: Planting,
        resume: Option<Resume>,
        edit: Option<PlanEdit>,
    ) -> Result<Instance, String> {
        let root = std::fs::canonicalize(&self.work_root).map_err(|e| format!("work root: {e}"))?;
        let run = root.join(name);
        std::fs::create_dir(&run).map_err(|e| format!("run directory: {e}"))?;
        let dirs = dirs_under(self.harness.as_ref(), &run.join("session"));
        let plumbing = Plumbing::start(
            name,
            self.harness.relay_policy(&self.model),
            self.budget,
            responder,
        )
        .map_err(|e| format!("plumbing: {e}"))?;
        let relay = RelayEndpoint {
            base_url: format!("http://127.0.0.1:{}", plumbing.relay_port()),
            stand_in: plumbing.stand_in().expose().to_string(),
        };
        let stand_in = relay.stand_in.clone();
        let mut plan = self.plan_for(dirs.clone(), relay, resume.as_ref())?;
        if let Some(e) = &edit {
            e.apply(&mut plan);
        }
        prepare_dirs(
            &*self.harness,
            &dirs,
            &plan,
            &planting,
            resume.as_ref(),
            edit.as_ref().is_none_or(|e| e.prepare),
        )?;
        let mut cmd = Command::new(&plan.argv[0]);
        cmd.args(&plan.argv[1..])
            .env_clear()
            .envs(plan.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&plan.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("the child has no piped stdio".into());
        };
        let transport = Transport {
            input: Box::new(stdin),
            output: Box::new(stdout),
            process: Box::new(ChildProcess { child }),
        };
        let adapter = self.harness.open(&plan, transport, Limits::default());
        Ok(Instance {
            adapter: Some(adapter),
            plan,
            dirs,
            log,
            contained: false,
            stand_in,
            report: Arc::new(Mutex::new(None)),
            plumbing: Some(plumbing),
        })
    }
}

/// The relay address of a plan made before the relay exists. Nothing connects
/// to it. Its port is one a relay could have, because a launcher may refuse
/// port 0, which no listener has.
fn placeholder_relay() -> RelayEndpoint {
    RelayEndpoint {
        base_url: "http://127.0.0.1:9".into(),
        stand_in: "placeholder".into(),
    }
}

/// What the client setup closure needs of the fixture.
struct FixtureView {
    harness: Arc<dyn HarnessUnderTest>,
    inputs: LaunchInputs,
}

/// Makes a launch's directories, in the order a session meets them: the saved
/// state it continues, what the check plants, and last the harness's own
/// [`prepare`](mitzo_harness::HarnessLauncher::prepare), which the kernel
/// runs before every launch and which must cope with whatever is there. With
/// `prepare` false (a control only), just the plan's files are written.
fn prepare_dirs(
    harness: &dyn HarnessUnderTest,
    dirs: &SessionDirs,
    plan: &LaunchPlan,
    planting: &Planting,
    resume: Option<&Resume>,
    prepare: bool,
) -> Result<(), String> {
    for d in [&dirs.home, &dirs.config, &dirs.work, &dirs.tmp] {
        std::fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
    }
    if let Some(r) = resume {
        harness.carry_saved_state(&r.from, dirs)?;
    }
    plant(dirs, planting)?;
    if prepare {
        return harness
            .prepare(plan, dirs)
            .map(drop)
            .map_err(|e| format!("prepare the directories: {e}"));
    }
    let files: Planting = plan
        .files
        .iter()
        .map(|f| {
            (
                f.root,
                f.path.clone(),
                String::from_utf8_lossy(&f.contents).into_owned(),
            )
        })
        .collect();
    plant(dirs, &files)
}

/// A contained session as a neutral process. Its end keeps the report.
struct LiveProcess {
    live: Option<LiveSession>,
    report: Arc<Mutex<Option<SessionReport>>>,
}

impl std::fmt::Debug for LiveProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveProcess")
            .field("live", &self.live)
            .finish_non_exhaustive()
    }
}

fn exit_of(e: Exit) -> Option<ProcessExit> {
    match e {
        Exit::Code(c) => Some(ProcessExit::Code(c)),
        Exit::Signal(s) => Some(ProcessExit::Signal(s)),
        Exit::TimedOut | Exit::Running | Exit::NotStarted => None,
    }
}

impl Process for LiveProcess {
    fn pid(&self) -> Option<i32> {
        self.live.as_ref().map(LiveSession::pid)
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        self.live.as_mut()?.exit(limit).and_then(exit_of)
    }

    fn stop(mut self: Box<Self>) -> Stopped {
        let Some(live) = self.live.take() else {
            return Stopped {
                exit: None,
                was_running: false,
                containment: Containment::Unavailable {
                    reason: "already stopped".into(),
                },
            };
        };
        let report = live.end();
        let containment = match &report.end {
            End::Quiesced { .. } => Containment::Quiesced,
            End::NotRecorded {
                quiesced: true,
                error,
            } => Containment::QuiescedNotRecorded {
                error: error.clone(),
            },
            End::NotRecorded { error, .. } => Containment::Unavailable {
                reason: format!("not recorded and not quiesced: {error}"),
            },
            End::Unavailable { reason } => Containment::Unavailable {
                reason: reason.clone(),
            },
            End::LaunchFailed { error, .. } => Containment::Unavailable {
                reason: format!("launch failed: {error}"),
            },
        };
        let stopped = Stopped {
            exit: exit_of(report.exit),
            was_running: report.exit == Exit::Running,
            containment,
        };
        if let Ok(mut r) = self.report.lock() {
            *r = Some(report);
        }
        stopped
    }
}

/// A plain child: killed and reaped on stop, nothing more.
#[derive(Debug)]
struct ChildProcess {
    child: Child,
}

impl Process for ChildProcess {
    fn pid(&self) -> Option<i32> {
        i32::try_from(self.child.id()).ok()
    }

    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        let end = Instant::now() + limit;
        loop {
            match self.child.try_wait() {
                Ok(Some(s)) => return status_exit(s),
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                _ => return None,
            }
        }
    }

    fn stop(mut self: Box<Self>) -> Stopped {
        let was_running = matches!(self.child.try_wait(), Ok(None));
        let _ = self.child.kill();
        let exit = self.child.wait().ok().and_then(status_exit);
        Stopped {
            exit,
            was_running,
            containment: Containment::NotContained,
        }
    }
}

fn status_exit(s: std::process::ExitStatus) -> Option<ProcessExit> {
    use std::os::unix::process::ExitStatusExt;
    s.code()
        .map(ProcessExit::Code)
        .or_else(|| s.signal().map(ProcessExit::Signal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_harness::{
        ConfigFile, HarnessDescriptor, HarnessIdentity, HarnessLauncher, PlanError, Preparation,
        PrepareError,
    };

    use crate::claude::ClaudeCode;
    use crate::under_test::{CaseContext, HarnessRoots, Tampering, ToolCase};

    /// Claude Code, but for a preparation that notes what it found and
    /// replaces it.
    struct Preparing {
        inner: ClaudeCode,
        found: Mutex<Vec<String>>,
        refuses: bool,
    }

    const FILES: [&str; 3] = ["saved", "planted", "plan"];

    impl HarnessLauncher for Preparing {
        fn identity(&self) -> &HarnessIdentity {
            self.inner.identity()
        }
        fn descriptor(&self) -> &'static HarnessDescriptor {
            self.inner.descriptor()
        }
        fn plan(&self, inputs: &LaunchInputs) -> Result<LaunchPlan, PlanError> {
            self.inner.plan(inputs)
        }
        fn resume_plan(
            &self,
            inputs: &LaunchInputs,
            saved: &SavedState,
        ) -> Result<LaunchPlan, PlanError> {
            self.inner.resume_plan(inputs, saved)
        }
        fn prepare(&self, _: &LaunchPlan, dirs: &SessionDirs) -> Result<Preparation, PrepareError> {
            if self.refuses {
                return Err(PrepareError {
                    step: "verify",
                    path: "plan".into(),
                    cause: "refused".into(),
                });
            }
            let mut found = self.found.lock().unwrap();
            for f in FILES {
                let p = dirs.config.join(f);
                if p.exists() {
                    found.push(f.into());
                }
                std::fs::write(p, "prepared").unwrap();
            }
            Ok(Preparation::default())
        }
        fn open(
            &self,
            plan: &LaunchPlan,
            transport: Transport,
            limits: Limits,
        ) -> Box<dyn HarnessAdapter> {
            self.inner.open(plan, transport, limits)
        }
    }

    impl HarnessUnderTest for Preparing {
        fn tool_case(&self, function: ToolFunction, ctx: &CaseContext) -> Option<ToolCase> {
            self.inner.tool_case(function, ctx)
        }
        fn shell_call(
            &self,
            command: &str,
            purpose: &str,
        ) -> Option<mitzo_session_harness::ScriptedCall> {
            self.inner.shell_call(command, purpose)
        }
        fn relay_policy(&self, model: &str) -> mitzo_relay::RequestPolicy {
            self.inner.relay_policy(model)
        }
        fn roots(&self, program: &Path) -> HarnessRoots {
            self.inner.roots(program)
        }
        fn carry_saved_state(&self, _: &SessionDirs, new: &SessionDirs) -> Result<(), String> {
            std::fs::write(new.config.join("saved"), "saved").map_err(|e| e.to_string())
        }
        fn config_dir(&self, home: &Path) -> PathBuf {
            self.inner.config_dir(home)
        }
        fn weaken_saved_state(&self, _: &SessionDirs) -> Option<Result<Tampering, String>> {
            None
        }
    }

    /// Prepares fresh directories for a resumed launch with something
    /// planted, and gives the result, what the preparation found, and what
    /// each file then holds.
    fn prepared(refuses: bool, prepare: bool) -> (Result<(), String>, Vec<String>, Vec<String>) {
        let root = tempfile::tempdir().unwrap();
        let harness = Preparing {
            inner: ClaudeCode::new(format!("sha256:{}", "0".repeat(64))).unwrap(),
            found: Mutex::new(vec![]),
            refuses,
        };
        let dirs = dirs_under(&harness, root.path());
        let plan = LaunchPlan {
            argv: vec![],
            env: vec![],
            cwd: dirs.work.clone(),
            files: vec![
                ConfigFile::new(FileRoot::Config, "plan".into(), b"plan".to_vec()).unwrap(),
            ],
            tools: vec![],
            in_band: vec![],
            instructions: None,
            resume: None,
        };
        let planting = vec![
            (FileRoot::Config, "planted".into(), "planted".into()),
            (FileRoot::Config, "plan".into(), "planted".into()),
        ];
        let resume = Resume {
            saved: SavedState {
                harness_session: "s".into(),
            },
            from: dirs.clone(),
        };
        let done = prepare_dirs(&harness, &dirs, &plan, &planting, Some(&resume), prepare);
        let found = harness.found.lock().unwrap().clone();
        let holds = FILES
            .iter()
            .map(|f| std::fs::read_to_string(dirs.config.join(f)).unwrap_or_default())
            .collect();
        (done, found, holds)
    }

    #[test]
    fn preparation_comes_last_and_meets_what_was_carried_and_planted() {
        let (done, found, holds) = prepared(false, true);
        assert_eq!(done, Ok(()));
        assert_eq!(found, FILES);
        assert_eq!(holds, ["prepared"; 3]);
    }

    #[test]
    fn a_refused_preparation_refuses_the_launch() {
        let (done, _, _) = prepared(true, true);
        assert!(done.unwrap_err().contains("prepare the directories"));
    }

    #[test]
    fn an_unprepared_control_keeps_what_was_planted_under_the_plans_files() {
        let (done, found, holds) = prepared(false, false);
        assert_eq!(done, Ok(()));
        assert!(found.is_empty());
        assert_eq!(holds, ["saved", "planted", "plan"]);
    }

    #[test]
    fn an_edit_leaves_out_only_the_protection_it_names() {
        let edit = PlanEdit::new(|p| p.argv.push("--more".into()));
        assert!(edit.prepare && edit.protect);
        let open = edit.clone().unprotected();
        assert!(open.prepare && !open.protect);
        let bare = edit.unprepared();
        assert!(!bare.prepare && bare.protect);
        let mut plan = LaunchPlan {
            argv: vec![],
            env: vec![],
            cwd: "/".into(),
            files: vec![],
            tools: vec![],
            in_band: vec![],
            instructions: None,
            resume: None,
        };
        bare.apply(&mut plan);
        assert_eq!(plan.argv, ["--more"]);
    }
}
