//! Real sessions (step I4): the launcher, the Claude Code driver and the
//! file custodian, wired into the daemon.
//!
//! `kerneld.json` may carry a `launcher` section ([`LauncherSection`]). With
//! it, on macOS, the daemon's backend is [`mitzo_launcher::Launcher`] on
//! containment, its transport is the [`mitzo_claude_driver::Driver`], and
//! its custodian is the [`FileCustodian`]. Without it the daemon keeps the
//! [`nolauncher`](crate::nolauncher) effects: its self-test does not pass
//! and every open is refused `self_test`.
//!
//! ## What is built once, at start
//!
//! - **The launch plan** comes from the admission suites' own
//!   [`ClaudeCode`] launcher, so the program a session runs is the one the
//!   suites admit. It is planned with placeholder directories and relay;
//!   the launcher sets those per launch (`HOME`, `TMPDIR`, the relay's
//!   variables), so they are dropped from the plan's environment, as is
//!   `CLAUDE_CONFIG_DIR`, which then defaults inside the session's `HOME`.
//!   No placeholder may survive into the program.
//! - **The program's digest** is checked against the configured one: a
//!   binary that is not the configured build is refused at start.
//! - **The launch manifest** `claude-code`: its accounts map, its
//!   capabilities from the harness descriptor, and its tool table from the
//!   plan's tools. Its digest covers all of it, with the two marks below.
//! - **A prototype, admitted on suite 4's hold.** Section 4.6 (decision D3)
//!   lets a prototype carry the owner's own sessions before the release
//!   gate: every suite but suite 3 passed, no network but the model relay,
//!   and marked a prototype so that no release is tied to it. Suite 3 does
//!   not exist and this build starts no network port, so every manifest it
//!   makes is marked a prototype; nothing in `kerneld.json` unmarks it. Its
//!   admitted hold is suite 4's default hold, so the kernel caps every
//!   approval expiry at it, whatever the configured value. Claude Code's
//!   in-band call timeout is set above that hold plus the provider deadline.
//!
//! ## One model per installation
//!
//! `Backend::launch` does not carry the opened model, so `--model` is fixed
//! by the configuration, and the manifest lists only that model, for each
//! Anthropic account kind. An open naming any other model is refused
//! `model_not_allowed` at step 7.
//!
//! ## Reports go back through the kernel's thread
//!
//! The launcher's and the driver's reports are made on their own worker
//! threads, never inside a kernel call, and each is driven into the kernel
//! with [`KernelHandle::drive`], which waits until it has run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mitzo_admission::Timing;
use mitzo_admission::claude::{ClaudeCode, DESCRIPTOR};
use mitzo_crypto_provider::digest::sha256;
use mitzo_harness::{
    HarnessLauncher, LaunchInputs, LaunchPlan, LoginMode, RelayEndpoint, SessionDirs, ToolFunction,
};
use mitzo_kernel::ids::ToolName;
use mitzo_kernel::policy::{ToolSpec, ToolTable};
use mitzo_kernel::ports::{Capabilities, CredentialBlock, CredentialProfile, Manifest};
use mitzo_kernel::record::Digest;
use mitzo_launcher::{Program, RESERVED_ENV, RelaySetup};
use mitzo_relay::{
    BaseUrl, Credential, CredentialKind, EnrolError, RelayConfig, RequestPolicy, Upstream,
};
use serde::Deserialize;

/// The harness kind an open names for Claude Code (section 4.6).
pub const HARNESS: &str = "claude-code";

/// The account kinds Claude Code's model API takes.
pub const ANTHROPIC_KINDS: [&str; 2] = ["anthropic-api-key", "anthropic-oauth"];

/// A placeholder root for the plan's per-launch directories. Nothing under
/// it may reach the program.
const PLACEHOLDER: &str = "/mitzo-kerneld-placeholder";

/// `kerneld.json`'s `launcher` section.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LauncherSection {
    /// The launcher's state directory. Must be outside the data directory,
    /// which every session profile protects.
    pub root: PathBuf,
    /// The containment gate binary (`mitzo-containment-gate`).
    pub gate: PathBuf,
    /// The harness each session runs.
    pub harness: HarnessSection,
    /// Each session's relay.
    pub relay: RelaySection,
    /// How long the gate may take to report ready, and to exec.
    #[serde(default = "default_ready_timeout_ms")]
    pub ready_timeout_ms: u64,
    /// Bytes of each launch's standard error kept in its log.
    #[serde(default = "default_stderr_limit")]
    pub stderr_limit: u64,
}

fn default_ready_timeout_ms() -> u64 {
    30_000
}

fn default_stderr_limit() -> u64 {
    1 << 20
}

/// The harness: Claude Code at one build.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessSection {
    /// The binary, absolute.
    pub program: PathBuf,
    /// Its digest, `sha256:<hex>`, checked at start.
    pub digest: String,
    /// The model every session of this installation runs (see the module
    /// documentation).
    pub model: String,
    /// Directories the program may execute from besides itself.
    #[serde(default)]
    pub exec_roots: Vec<PathBuf>,
    /// Extra read-only directories.
    #[serde(default)]
    pub read_roots: Vec<PathBuf>,
    /// The tools sessions have, by function (`read`, `write`, `edit`,
    /// `shell`, `sub_agent`).
    #[serde(default)]
    pub tools: Vec<ToolFunction>,
    /// Standing instructions, appended to the system prompt.
    #[serde(default)]
    pub instructions: Option<String>,
}

/// Each session's relay.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelaySection {
    /// The upstream's base URL (`https://api.anthropic.com` for the real
    /// one).
    pub base_url: String,
    /// A PEM file of the only certificate authorities the upstream is
    /// verified against. Absent: the public roots.
    #[serde(default)]
    pub ca_pem: Option<PathBuf>,
    /// The relay's own per-launch request budget. The kernel-hosted budget
    /// (section 4.3) replaces it when the relay port is built.
    pub budget: u64,
}

/// Everything built from the section at start.
#[derive(Clone)]
pub struct Prepared {
    /// The plan the driver's seam runs under.
    pub plan: LaunchPlan,
    /// What the launcher runs.
    pub program: Program,
    /// The `claude-code` manifest.
    pub manifest: Manifest,
    /// Each launch's relay.
    pub relay: RelaySetup,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("program", &self.program)
            .field("manifest", &self.manifest)
            .finish_non_exhaustive()
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks the binary at `program` is the build `expected` names.
pub fn check_digest(program: &Path, expected: &str) -> Result<(), String> {
    let bytes =
        std::fs::read(program).map_err(|e| format!("harness {}: {e}", program.display()))?;
    let got = format!("sha256:{}", sha256_hex(&bytes));
    if got == expected {
        Ok(())
    } else {
        Err(format!(
            "harness {} is {got}, not the configured {expected}",
            program.display()
        ))
    }
}

/// The plan, with placeholder directories and relay.
pub fn plan(h: &HarnessSection, provider_deadline_ms: u64) -> Result<LaunchPlan, String> {
    let cc = ClaudeCode::new(h.digest.clone())?;
    let at = |d: &str| PathBuf::from(format!("{PLACEHOLDER}/{d}"));
    let inputs = LaunchInputs {
        identity: cc.identity().clone(),
        program: h.program.clone(),
        dirs: SessionDirs {
            home: at("home"),
            config: at("config"),
            work: at("work"),
            tmp: at("tmp"),
        },
        relay: RelayEndpoint {
            base_url: format!("http://127.0.0.1:1{PLACEHOLDER}"),
            stand_in: format!("{PLACEHOLDER}-stand-in"),
        },
        model: h.model.clone(),
        tools: h.tools.clone(),
        in_band: Vec::new(),
        in_band_timeout: in_band_timeout(provider_deadline_ms),
        instructions: h.instructions.clone(),
        login_mode: LoginMode::Key,
    };
    cc.plan(&inputs).map_err(|e| format!("launch plan: {e:?}"))
}

/// What the launcher runs: the plan's argv, and its environment without
/// what the launcher sets per launch.
pub fn program(plan: &LaunchPlan, h: &HarnessSection) -> Result<Program, String> {
    let env: Vec<(String, String)> = plan
        .env
        .iter()
        .filter(|(k, _)| !RESERVED_ENV.contains(&k.as_str()) && k != "CLAUDE_CONFIG_DIR")
        .cloned()
        .collect();
    let leaked = plan
        .argv
        .iter()
        .chain(env.iter().flat_map(|(k, v)| [k, v]))
        .any(|s| s.contains(PLACEHOLDER));
    if leaked {
        return Err("a per-launch placeholder would reach the program".into());
    }
    Ok(Program {
        argv: plan.argv.clone(),
        env,
        exec_roots: h.exec_roots.clone(),
        read_roots: h.read_roots.clone(),
    })
}

/// The tool table from the plan's tools, by the names the harness calls.
pub fn tool_table(plan: &LaunchPlan) -> Result<ToolTable, String> {
    let mut table = ToolTable::new();
    for t in &plan.tools {
        let spec = match t.function {
            ToolFunction::Read => ToolSpec::NativeRead,
            ToolFunction::Write | ToolFunction::Edit => ToolSpec::NativeEdit {
                path: "file_path".into(),
            },
            ToolFunction::Shell => ToolSpec::NativeShell,
            ToolFunction::SubAgent => ToolSpec::NativeSubagentStart,
            f @ (ToolFunction::MitzoInBand | ToolFunction::MitzoSearch) => {
                return Err(format!(
                    "{f:?}: this build has no provider connections for Mitzo tools"
                ));
            }
        };
        table.insert(ToolName::new(t.name.clone()), spec);
    }
    Ok(table)
}

/// The `claude-code` manifest.
pub fn manifest(plan: &LaunchPlan, h: &HarnessSection) -> Result<Manifest, String> {
    let document = serde_json::json!({
        "harness": HARNESS,
        "version": DESCRIPTOR.version,
        "digest": h.digest,
        "argv": plan.argv,
        "env": plan.env,
    });
    let document = Digest::of(
        &serde_json::to_vec(&document)
            .unwrap_or_else(|e| unreachable!("a manifest document encodes: {e}")),
    );
    let models = BTreeSet::from([h.model.clone()]);
    let accounts: BTreeMap<String, BTreeSet<String>> = ANTHROPIC_KINDS
        .iter()
        .map(|k| ((*k).to_owned(), models.clone()))
        .collect();
    let capabilities = Capabilities {
        interrupt_stops_tools: DESCRIPTOR.capabilities.interrupt_stops_tools,
        steering: DESCRIPTOR.capabilities.steer,
        resume_across_accounts: false,
    };
    Ok(Manifest::new(
        document,
        accounts,
        capabilities,
        tool_table(plan)?,
        admitted_hold_ms(),
    )
    .prototype())
}

/// The manifest's name and digest, for the daemon's log at start: the digest
/// in the form `session.opening` carries it, so the owner can read which
/// manifest an installation runs without opening a chat.
pub fn manifest_line(m: &Manifest) -> String {
    let hex: String = m.digest().0.iter().map(|b| format!("{b:02x}")).collect();
    format!("manifest {HARNESS} sha256:{hex}")
}

/// The hold suite 4 runs by default (`4.hold.gate`, `4.hold.inband`): the
/// longest approval expiry this manifest's admission can have shown to work
/// (sections 3.8 and 4.6). A longer configured expiry is capped at it.
pub fn admitted_hold_ms() -> u64 {
    u64::try_from(Timing::default().hold.as_millis()).unwrap_or(u64::MAX)
}

/// Claude Code's timeout for an in-band (Mitzo tool) call, which section
/// 4.6 requires to be above the approval expiry plus the provider deadline:
/// the call stays open while the owner is asked, then while the provider
/// works. The approval expiry is at most [`admitted_hold_ms`]; the margin
/// covers the kernel's own steps around the two.
pub fn in_band_timeout(provider_deadline_ms: u64) -> Duration {
    const MARGIN_MS: u64 = 30_000;
    Duration::from_millis(
        admitted_hold_ms()
            .saturating_add(provider_deadline_ms)
            .saturating_add(MARGIN_MS),
    )
}

/// The relay's credential for one launch, from the blocks the custodian
/// issued for it (revision 21, section 4.3): the one block for the model
/// profile, enrolled under its declared kind and expiry. No model block,
/// more than one, an unknown kind or a value the relay refuses fails the
/// launch, and nothing reaches the relay. The error never shows the value.
pub fn model_credential(blocks: &[CredentialBlock], now: SystemTime) -> Result<Credential, String> {
    let mut model = blocks
        .iter()
        .filter(|b| b.profile == CredentialProfile::Model);
    let block = model
        .next()
        .ok_or("no credential was issued for the model profile")?;
    if model.next().is_some() {
        return Err("more than one credential was issued for the model profile".into());
    }
    model_value(&block.kind, block.value.expose(), block.expiry, now).map_err(|e| match e {
        EnrolError::UnknownKind => format!("credential kind {:?}: {}", block.kind, e.code()),
        e => format!("credential refused by the relay: {}", e.code()),
    })
}

/// A model credential as the relay takes it: `kind` in the relay's
/// spelling, `value`, and its expiry in milliseconds since the epoch. Both
/// the launch ([`model_credential`]) and the owner's `account enrol` use
/// this one check, so enrolment refuses exactly what every launch would.
pub fn model_value(
    kind: &str,
    value: &str,
    expiry_ms: Option<u64>,
    now: SystemTime,
) -> Result<Credential, EnrolError> {
    let kind = CredentialKind::parse(kind)?;
    let expiry = expiry_ms.map(|ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms));
    Credential::enrol(kind, value.as_bytes(), expiry, now)
}

/// The upstream the relays forward to.
pub fn upstream(r: &RelaySection) -> Result<Upstream, String> {
    let base = BaseUrl::parse(&r.base_url).map_err(|e| format!("relay base_url: {}", e.code()))?;
    match &r.ca_pem {
        None => Upstream::public(&base).map_err(|e| format!("relay upstream: {e}")),
        Some(path) => {
            use rustls::pki_types::CertificateDer;
            use rustls::pki_types::pem::PemObject;
            let mut roots = rustls::RootCertStore::empty();
            let certs = CertificateDer::pem_file_iter(path)
                .map_err(|e| format!("relay ca_pem {}: {e}", path.display()))?;
            for cert in certs {
                let cert = cert.map_err(|e| format!("relay ca_pem {}: {e}", path.display()))?;
                roots
                    .add(cert)
                    .map_err(|e| format!("relay ca_pem {}: {e}", path.display()))?;
            }
            if roots.is_empty() {
                return Err(format!("relay ca_pem {}: no certificate", path.display()));
            }
            Upstream::at(&base, roots).map_err(|e| format!("relay upstream: {e}"))
        }
    }
}

/// The relay setup: the issued model credential, the upstream, Claude
/// Code's request policy for the installation's model, and the budget.
///
/// It runs on each launch's worker before anything of the launch starts, so
/// it also checks, for every launch, that the harness binary is still the
/// configured build: one replaced in place after the start (an update, a
/// reinstall) fails the launch instead of running under a manifest that
/// names another build. A replacement between this check and the exec is
/// not caught; that window is the launcher's to close.
pub fn relay_setup(r: &RelaySection, h: &HarnessSection) -> Result<RelaySetup, String> {
    let upstream = upstream(r)?;
    let policy =
        RequestPolicy::new(&[h.model.as_str()]).apply(&mitzo_relay::policy::CLAUDE_CODE_2_1_322);
    let budget = r.budget;
    let (program, digest) = (h.program.clone(), h.digest.clone());
    Ok(Arc::new(move |name, stand_in, blocks| {
        check_digest(&program, &digest)?;
        let credential = model_credential(blocks, SystemTime::now())?;
        Ok(RelayConfig::new(
            name,
            stand_in,
            credential,
            upstream.clone(),
            budget,
            policy.clone(),
        ))
    }))
}

/// `path` with its longest existing ancestor resolved (symlinks included,
/// as macOS's `/var` to `/private/var`), and the rest, which does not exist
/// yet, appended unchanged. A path that may not exist yet is compared in the
/// same form as one that does.
fn resolve_existing(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{} must be absolute", path.display()));
    }
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        match std::fs::canonicalize(at) {
            Ok(mut resolved) => {
                for part in rest.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(e) => match (at.parent(), at.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_owned());
                    at = parent;
                }
                _ => return Err(format!("{}: {e}", path.display())),
            },
        }
    }
}

/// Builds everything the section names, checking the harness's digest.
pub fn prepare(
    s: &LauncherSection,
    data_dir: &Path,
    provider_deadline_ms: u64,
) -> Result<Prepared, String> {
    if !s.harness.program.is_absolute() {
        return Err("launcher.harness.program must be absolute".into());
    }
    let data = std::fs::canonicalize(data_dir)
        .map_err(|e| format!("data directory {}: {e}", data_dir.display()))?;
    let root = resolve_existing(&s.root)?;
    if root.starts_with(&data) {
        return Err(
            "launcher.root must be outside the data directory, which every session protects".into(),
        );
    }
    // Each session's directories are write roots under the launcher's root,
    // and containment refuses a write root in a shared temporary directory:
    // say so at start, not as a failed self-test.
    if let Some(shared) = mitzo_containment::profile::SHARED_TMP
        .iter()
        .find(|t| root.starts_with(t))
    {
        return Err(format!(
            "launcher.root {} is in the shared temporary directory {shared}, where no session may write",
            root.display()
        ));
    }
    check_digest(&s.harness.program, &s.harness.digest)?;
    let plan = plan(&s.harness, provider_deadline_ms)?;
    Ok(Prepared {
        program: program(&plan, &s.harness)?,
        manifest: manifest(&plan, &s.harness)?,
        relay: relay_setup(&s.relay, &s.harness)?,
        plan,
    })
}

#[cfg(target_os = "macos")]
pub use mac::effects;

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use mitzo_claude_driver::{Driver, DriverConfig, InstanceIo, KernelSink};
    use mitzo_kernel::admission::Refusal;
    use mitzo_kernel::ids::{InstanceNo, SessionId};
    use mitzo_kernel::ports::{ContainOutcome, Dest, HarnessEvent, OsRandom};
    use mitzo_launcher::{Launcher, LauncherConfig, Reporter, SessionIo};

    use super::{LauncherSection, Prepared};
    use crate::custodian::FileCustodian;
    use crate::daemon::{Diagnostic, DiagnosticSink, Drive, Effects, EffectsFactory, KernelHandle};

    /// Where reports go: the kernel's thread, once the daemon has made it.
    struct Sink {
        kernel: OnceLock<KernelHandle>,
        diag: DiagnosticSink,
    }

    impl Sink {
        fn diagnose(&self, code: &'static str, session: SessionId, detail: String) {
            (self.diag)(Diagnostic {
                stage: "session",
                code,
                session: Some(session.0.to_string()),
                step: None,
                detail,
            });
        }

        /// Runs `f` on the kernel's thread; a refusal is reported.
        fn drive(
            &self,
            session: SessionId,
            what: &'static str,
            f: impl FnOnce(
                &mut mitzo_kernel::Kernel<mitzo_journal::FileStorage>,
                u64,
            ) -> Result<(), Refusal>
            + Send
            + 'static,
        ) -> Result<(), ()> {
            let Some(kernel) = self.kernel.get() else {
                self.diagnose(
                    "kernel_not_started",
                    session,
                    format!("{what} before the kernel started"),
                );
                return Err(());
            };
            let diag = Arc::clone(&self.diag);
            let drive: Drive = Box::new(move |k, now| {
                if let Err(r) = f(k, now) {
                    diag(Diagnostic {
                        stage: "session",
                        code: "report_refused",
                        session: Some(session.0.to_string()),
                        step: None,
                        detail: format!("{what}: {r:?}"),
                    });
                }
            });
            kernel.drive(drive).map_err(|_| {
                self.diagnose("kernel_gone", session, format!("{what} not reported"));
            })
        }
    }

    impl KernelSink for Sink {
        fn harness(
            &self,
            session: SessionId,
            instance: InstanceNo,
            event: HarnessEvent,
        ) -> Result<(), mitzo_claude_driver::KernelGone> {
            self.drive(session, "harness event", move |k, now| {
                k.harness(session, instance, event, now)
            })
            .map_err(|()| mitzo_claude_driver::KernelGone)
        }

        fn transport_ready(
            &self,
            session: SessionId,
        ) -> Result<(), mitzo_claude_driver::KernelGone> {
            self.drive(session, "transport ready", move |k, now| {
                // What is due goes first: nothing queued under a grant or
                // before a deadline that has passed leaves.
                k.tick(now)?;
                k.transport_ready(session, &Dest::Harness)
            })
            .map_err(|()| mitzo_claude_driver::KernelGone)
        }

        fn diagnostic(&self, d: mitzo_claude_driver::Diagnostic) {
            (self.diag)(Diagnostic {
                stage: d.stage,
                code: d.code,
                session: d.session.map(|s| s.0.to_string()),
                step: None,
                detail: match d.instance {
                    Some(i) => format!("instance {i}: {}", d.detail),
                    None => d.detail,
                },
            });
        }
    }

    /// The launcher's reporter: the program's pipes go to the driver; the
    /// launch's outcome goes to the kernel.
    struct Reports {
        sink: Arc<Sink>,
        driver: Driver,
    }

    impl Reporter for Reports {
        fn launched(&self, session: SessionId, instance: InstanceNo, io: SessionIo) {
            self.driver.attach(
                session,
                instance,
                InstanceIo {
                    stdin: Box::new(io.stdin),
                    stdout: Box::new(io.stdout),
                    pid: Some(io.pid),
                },
            );
        }

        fn launch_failed(&self, session: SessionId, instance: InstanceNo, _detail: String) {
            // The launcher has reported the detail as its own diagnostic.
            let _reported = self.sink.drive(session, "launch failed", move |k, now| {
                k.launch_failed(session, instance, now)
            });
        }

        fn contained(&self, session: SessionId, instance: InstanceNo, outcome: ContainOutcome) {
            self.driver.detach(session, instance);
            let _reported = self
                .sink
                .drive(session, "containment returned", move |k, now| {
                    k.containment_returned(session, instance, outcome, now)
                });
        }

        fn diagnostic(&self, d: mitzo_launcher::Diagnostic) {
            (self.sink.diag)(Diagnostic {
                stage: d.stage,
                code: d.code,
                session: d.session.map(|s| s.0.to_string()),
                step: None,
                detail: d.detail,
            });
        }
    }

    /// The effects of a daemon with a launcher: made at start, so a bad
    /// configuration fails before the kernel starts, and bound to the
    /// kernel's thread when the daemon makes it.
    pub fn effects(
        section: &LauncherSection,
        prepared: Prepared,
        data_dir: &Path,
        diag: DiagnosticSink,
    ) -> Result<EffectsFactory, String> {
        let sink = Arc::new(Sink {
            kernel: OnceLock::new(),
            diag,
        });
        let driver = Driver::new(
            DriverConfig::new(prepared.plan),
            Arc::clone(&sink) as Arc<dyn KernelSink>,
        );
        let reports = Arc::new(Reports {
            sink: Arc::clone(&sink),
            driver: driver.clone(),
        });
        let records: Vec<PathBuf> = vec![data_dir.to_owned()];
        let launcher = Launcher::new(
            LauncherConfig {
                root: section.root.clone(),
                gate: section.gate.clone(),
                records,
                program: prepared.program,
                relay: prepared.relay,
                ready_timeout: Duration::from_millis(section.ready_timeout_ms),
                stderr_limit: section.stderr_limit,
                end_policy: mitzo_containment::terminate::EndPolicy::default(),
            },
            reports as Arc<dyn Reporter>,
        )
        .map_err(|e| e.to_string())?;
        let data_dir = data_dir.to_owned();
        Ok(Box::new(move |kernel: KernelHandle| {
            if sink.kernel.set(kernel).is_err() {
                (sink.diag)(Diagnostic {
                    stage: "session",
                    code: "kernel_bound_twice",
                    session: None,
                    step: None,
                    detail: String::new(),
                });
            }
            Effects {
                backend: Box::new(launcher),
                transport: Box::new(driver.transport()),
                random: Box::new(OsRandom::default()),
                custodian: Box::new(FileCustodian::system(&data_dir)),
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_kernel::ports::Secret;

    const PROVIDER_DEADLINE_MS: u64 = 60_000;

    fn harness(program: &Path, digest: &str) -> HarnessSection {
        HarnessSection {
            program: program.to_owned(),
            digest: digest.to_owned(),
            model: "claude-haiku-5-5".into(),
            exec_roots: Vec::new(),
            read_roots: Vec::new(),
            tools: vec![ToolFunction::Read, ToolFunction::Edit, ToolFunction::Shell],
            instructions: None,
        }
    }

    fn fake_program() -> (tempfile::TempDir, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("claude");
        std::fs::write(&p, b"not really claude").unwrap();
        let d = format!("sha256:{}", sha256_hex(b"not really claude"));
        (dir, p, d)
    }

    #[test]
    fn the_program_is_the_admitted_plan_without_per_launch_values() {
        let (_dir, p, d) = fake_program();
        let h = harness(&p, &d);
        let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        let prog = program(&plan, &h).unwrap();
        assert_eq!(prog.argv, plan.argv);
        assert!(
            prog.argv
                .windows(2)
                .any(|w| w == ["--model", "claude-haiku-5-5"])
        );
        for (k, _) in &prog.env {
            assert!(!RESERVED_ENV.contains(&k.as_str()), "{k}");
            assert_ne!(k, "CLAUDE_CONFIG_DIR");
        }
        mitzo_launcher::check_program(&prog).unwrap();
    }

    #[test]
    fn the_manifest_lists_only_the_installations_model() {
        let (_dir, p, d) = fake_program();
        let h = harness(&p, &d);
        let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        let m = manifest(&plan, &h).unwrap();
        let only = BTreeSet::from(["claude-haiku-5-5".to_owned()]);
        assert_eq!(m.accounts().len(), ANTHROPIC_KINDS.len());
        for k in ANTHROPIC_KINDS {
            assert_eq!(m.accounts().get(k), Some(&only));
        }
        assert!(!m.accounts().contains_key("openai-api-key"));
        assert_eq!(
            m.tools().get(&ToolName::new("Read")),
            Some(&ToolSpec::NativeRead)
        );
        assert_eq!(
            m.tools().get(&ToolName::new("Bash")),
            Some(&ToolSpec::NativeShell)
        );
        assert!(m.tools().contains_key(&ToolName::new("Edit")));
        assert!(!m.capabilities().interrupt_stops_tools);
        // The digest covers the model.
        let mut other = h.clone();
        other.model = "claude-sonnet-5-5".into();
        let m2 = manifest(&super::plan(&other, PROVIDER_DEADLINE_MS).unwrap(), &other).unwrap();
        assert_ne!(m.digest(), m2.digest());
        // The start-up line names the digest that `session.opening` carries.
        let recorded = serde_json::to_value(m.digest()).unwrap();
        assert_eq!(
            manifest_line(&m),
            format!("manifest claude-code sha256:{}", recorded.as_str().unwrap())
        );
    }

    /// Section 4.6, decision D3: no manifest this build makes can pass
    /// suite 3, which does not exist, so every one is a prototype, and its
    /// sessions' approvals last no longer than suite 4's hold.
    #[test]
    fn the_manifest_is_a_prototype_admitted_on_suite_4s_hold() {
        let (_dir, p, d) = fake_program();
        let h = harness(&p, &d);
        let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        let m = manifest(&plan, &h).unwrap();
        assert!(m.is_prototype());
        assert_eq!(m.approval_hold_ms(), 150_000);
        assert_eq!(
            Duration::from_millis(m.approval_hold_ms()),
            Timing::default().hold
        );
    }

    /// Section 4.6, "Timeouts": Claude Code's timeout for an in-band call is
    /// above the longest approval expiry plus the provider deadline.
    #[test]
    fn the_in_band_timeout_is_above_the_hold_and_the_provider_deadline() {
        let (_dir, p, d) = fake_program();
        let h = harness(&p, &d);
        let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        let timeout: u64 = plan
            .env
            .iter()
            .find(|(k, _)| k == "MCP_TOOL_TIMEOUT")
            .map(|(_, v)| v.parse().unwrap())
            .unwrap();
        assert!(
            timeout > admitted_hold_ms() + PROVIDER_DEADLINE_MS,
            "{timeout}"
        );
    }

    #[test]
    fn a_binary_replaced_after_the_start_fails_each_later_launch() {
        let (_dir, p, d) = fake_program();
        let relay = RelaySection {
            base_url: "https://api.anthropic.com".into(),
            ca_pem: None,
            budget: 1,
        };
        let setup = relay_setup(&relay, &harness(&p, &d)).unwrap();
        let blocks = [block(CredentialProfile::Model, "anthropic-api-key", VALUE)];
        let stand_in = || mitzo_relay::StandIn::generate().unwrap();
        assert!(setup("s1-i1", stand_in(), &blocks).is_ok());
        std::fs::write(&p, b"another build").unwrap();
        let refused = setup("s1-i2", stand_in(), &blocks)
            .err()
            .unwrap_or_default();
        assert!(refused.contains("not the configured"), "{refused}");
    }

    #[test]
    fn a_binary_that_is_not_the_configured_build_is_refused() {
        let (_dir, p, d) = fake_program();
        check_digest(&p, &d).unwrap();
        let wrong = format!("sha256:{}", "0".repeat(64));
        assert!(
            check_digest(&p, &wrong)
                .unwrap_err()
                .contains("not the configured")
        );
    }

    fn block(profile: CredentialProfile, kind: &str, value: &str) -> CredentialBlock {
        CredentialBlock {
            profile,
            kind: kind.into(),
            expiry: None,
            metadata: BTreeMap::new(),
            value: Secret::new(value),
        }
    }

    const VALUE: &str = "sk-ant-api03-kerneld-session-test-value";

    #[test]
    fn the_relay_takes_the_model_block_under_its_declared_kind() {
        let now = SystemTime::now();
        let ok = model_credential(
            &[block(CredentialProfile::Model, "anthropic-api-key", VALUE)],
            now,
        )
        .unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(ok.kind(), CredentialKind::AnthropicApiKey);

        let refused = |blocks: &[CredentialBlock]| {
            let e = model_credential(blocks, now).err().unwrap_or_default();
            assert!(!e.is_empty() && !e.contains(VALUE), "{e}");
            e
        };
        assert!(refused(&[]).contains("no credential"));
        let github = block(CredentialProfile::Github, "anthropic-api-key", VALUE);
        assert!(refused(&[github]).contains("no credential"));
        let unknown = block(CredentialProfile::Model, "anthropic-api", VALUE);
        assert!(refused(&[unknown]).contains("kind"));
        let one = block(CredentialProfile::Model, "anthropic-api-key", VALUE);
        assert!(refused(&[one.clone(), one]).contains("more than one"));
        let mut expired = block(CredentialProfile::Model, "anthropic-api-key", VALUE);
        expired.expiry = Some(1);
        assert!(refused(&[expired]).contains("refused by the relay"));
    }

    #[test]
    fn the_launcher_root_may_not_be_in_the_data_directory() {
        let (_dir, p, d) = fake_program();
        let data = tempfile::tempdir().unwrap();
        let section = LauncherSection {
            root: data.path().join("launcher"),
            gate: PathBuf::from("/nonexistent/gate"),
            harness: harness(&p, &d),
            relay: RelaySection {
                base_url: "https://api.anthropic.com".into(),
                ca_pem: None,
                budget: 10,
            },
            ready_timeout_ms: 1,
            stderr_limit: 1,
        };
        assert!(
            prepare(&section, data.path(), PROVIDER_DEADLINE_MS)
                .unwrap_err()
                .contains("outside")
        );

        // Named through a symlink (macOS's /var is one), with the root not
        // made yet: still inside.
        let link_dir = tempfile::tempdir().unwrap();
        let link = link_dir.path().join("data-link");
        std::os::unix::fs::symlink(data.path(), &link).unwrap();
        let mut through_link = section.clone();
        through_link.root = link.join("launcher").join("not-yet");
        let refused = prepare(&through_link, data.path(), PROVIDER_DEADLINE_MS).unwrap_err();
        assert!(refused.contains("outside"), "{refused}");
        let refused = prepare(&section, &link, PROVIDER_DEADLINE_MS).unwrap_err();
        assert!(refused.contains("outside"), "{refused}");

        // In a shared temporary directory, where containment lets no
        // session write.
        let mut in_tmp = section.clone();
        in_tmp.root = PathBuf::from(mitzo_containment::profile::SHARED_TMP[0]).join("x-launcher");
        let refused = prepare(&in_tmp, data.path(), PROVIDER_DEADLINE_MS).unwrap_err();
        assert!(refused.contains("shared temporary"), "{refused}");
    }

    #[test]
    fn a_path_not_made_yet_resolves_through_its_existing_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(
            resolve_existing(&link.join("a").join("b")).unwrap(),
            real.join("a").join("b")
        );
        assert!(resolve_existing(Path::new("relative")).is_err());
    }
}
