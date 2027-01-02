//! Real sessions (step I4): the launcher, the Claude Code driver and the
//! file custodian, wired into the daemon.
//!
//! `kerneld.json` may carry a `launcher` section ([`LauncherSection`]), which
//! lists the harnesses sessions run:
//!
//! ```json
//! "launcher": {
//!   "root": "/…/launcher",
//!   "gate": "/…/mitzo-containment-gate",
//!   "harnesses": [{
//!     "kind": "claude-code",
//!     "program": "/…/claude", "digest": "sha256:…", "model": "…",
//!     "exec_roots": ["/bin", "/usr/bin"],
//!     "tools": ["read", "write", "edit", "shell"],
//!     "relay": {"base_url": "https://api.anthropic.com"}
//!   }]
//! }
//! ```
//!
//! A file with one `harness` and one `relay` in place of `harnesses`, as
//! earlier builds wrote it, is read as a list with one `claude-code` entry:
//! the same plan, and a manifest with the same digest. Claude Code is the
//! only kind this build runs.
//!
//! ## An address for an account
//!
//! An account's requests go to its harness's `relay`, unless the section
//! gives the account an address of its own, by its label. So two accounts of
//! one kind can be at two providers, such as an account at Anthropic and a
//! key for a company's gateway:
//!
//! ```json
//! "launcher": {
//!   "accounts": {
//!     "work": {"base_url": "https://gateway.example/anthropic", "ca_pem": "/…/ca.pem"}
//!   }
//! }
//! ```
//!
//! The custodian issues each credential with its account's label, and the
//! label alone picks the address ([`relay_setup`]). An address that is not
//! valid stops the start. A credential that does not say whose it is fails
//! the launch. An account's own address has its own `ca_pem`, and never the
//! harness's; without one, it is verified against the public roots.
//!
//! With the section, on macOS, the daemon's backend is [`mitzo_launcher::Launcher`] on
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
//!   plan's tools and the configured Mitzo tools ([`MitzoTool`]). Its digest
//!   covers all of it, with the two marks below.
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
    HarnessKind, HarnessLauncher, InBandTool, LaunchInputs, LaunchPlan, LoginMode, RelayEndpoint,
    SessionDirs, ToolFunction,
};
use mitzo_kernel::ids::{ProviderName, ToolName};
use mitzo_kernel::policy::{Mark, ToolSpec, ToolTable};
use mitzo_kernel::ports::{Capabilities, CredentialBlock, CredentialProfile, Manifest};
use mitzo_kernel::record::Digest;
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_launcher::{Program, RESERVED_ENV};
use mitzo_relay::{
    BaseUrl, Credential, CredentialKind, EnrolError, RelayConfig, RequestPolicy, Upstream,
};
use serde::{Deserialize, Serialize};

use crate::custodian::{ACCOUNT_LABEL, check_label};
use crate::installation::{self, Installed};
use crate::instructions::Texts;
use crate::relay_host::RelayBuild;

/// The harness kind an open names for Claude Code (section 4.6).
pub const HARNESS: &str = "claude-code";

/// The account kinds Claude Code's model API takes.
pub const ANTHROPIC_KINDS: [&str; 2] = ["anthropic-api-key", "anthropic-oauth"];

/// A placeholder root for the plan's per-launch directories. Nothing under
/// it may reach the program.
const PLACEHOLDER: &str = "/mitzo-kerneld-placeholder";

/// `kerneld.json`'s `launcher` section.
#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "LauncherFile")]
pub struct LauncherSection {
    /// The launcher's state directory. Must be outside the data directory,
    /// which every session profile protects.
    pub root: PathBuf,
    /// The containment gate binary (`mitzo-containment-gate`).
    pub gate: PathBuf,
    /// The harnesses sessions run: at least one, and one of a kind at most.
    pub harnesses: Vec<HarnessSection>,
    /// The accounts that have an address of their own, by label. Any other
    /// account's requests go to its harness's.
    pub accounts: BTreeMap<String, AccountAddress>,
    /// How long the gate may take to report ready, and to exec.
    pub ready_timeout_ms: u64,
    /// Bytes of each launch's standard error kept in its log.
    pub stderr_limit: u64,
}

/// The section as `kerneld.json` has it: with `harnesses`, or with the one
/// `harness` and `relay` of earlier builds.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LauncherFile {
    root: PathBuf,
    gate: PathBuf,
    harnesses: Option<Vec<HarnessSection>>,
    harness: Option<OneHarness>,
    relay: Option<RelaySection>,
    #[serde(default)]
    accounts: BTreeMap<String, AccountAddress>,
    #[serde(default = "default_ready_timeout_ms")]
    ready_timeout_ms: u64,
    #[serde(default = "default_stderr_limit")]
    stderr_limit: u64,
}

impl TryFrom<LauncherFile> for LauncherSection {
    type Error = String;

    fn try_from(f: LauncherFile) -> Result<Self, String> {
        let harnesses = match (f.harnesses, f.harness, f.relay) {
            (Some(all), None, None) => all,
            (None, Some(one), Some(relay)) => vec![one.with(relay)],
            (None, Some(_), None) => return Err("launcher.relay is missing".into()),
            (None, None, _) => return Err("launcher.harnesses is missing".into()),
            (Some(_), _, _) => {
                return Err(
                    "launcher has both forms: harnesses, and the earlier harness or relay".into(),
                );
            }
        };
        check_kinds(&harnesses)?;
        Ok(LauncherSection {
            root: f.root,
            gate: f.gate,
            harnesses,
            accounts: f.accounts,
            ready_timeout_ms: f.ready_timeout_ms,
            stderr_limit: f.stderr_limit,
        })
    }
}

/// An account's kind decides which harness a session runs, so no kind can
/// be listed twice.
fn check_kinds(harnesses: &[HarnessSection]) -> Result<(), String> {
    if harnesses.is_empty() {
        return Err("launcher.harnesses is empty".into());
    }
    let mut kinds = BTreeSet::new();
    for h in harnesses {
        h.runs_here()
            .map_err(|e| format!("launcher.harnesses: {e}"))?;
        if !kinds.insert(h.kind) {
            return Err(format!("launcher.harnesses: {} is listed twice", h.kind));
        }
    }
    Ok(())
}

fn default_ready_timeout_ms() -> u64 {
    30_000
}

fn default_stderr_limit() -> u64 {
    1 << 20
}

/// One harness, at one build, and the relay of its sessions.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessSection {
    /// Which harness it is.
    pub kind: HarnessKind,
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
    /// Mitzo's own tools, each run by a provider (sections 3.2 and 3.11).
    #[serde(default)]
    pub mitzo_tools: Vec<MitzoTool>,
    /// Standing instructions, appended to the system prompt of every
    /// session. A session's own ([`crate::instructions`]) come after them.
    #[serde(default)]
    pub instructions: Option<String>,
    /// The directory of the texts a session can be opened with, by digest
    /// ([`crate::instructions`]). It need not exist yet. Not in the manifest:
    /// neither where a text was read nor the text is part of the plan.
    #[serde(default)]
    pub instructions_dir: Option<PathBuf>,
    /// Each of its sessions' relay.
    pub relay: RelaySection,
}

impl HarnessSection {
    /// `why`, for the operator, with the harness it is about.
    pub(crate) fn fault(&self, why: &str) -> String {
        format!("launcher harness {}: {why}", self.kind)
    }

    /// Refuses a kind that this build does not run. The file is checked as it
    /// is read; what makes a launch of a section checks too, because a
    /// section can be made without a file, and everything here is Claude
    /// Code's.
    fn runs_here(&self) -> Result<(), String> {
        match self.kind {
            HarnessKind::ClaudeCode => Ok(()),
            other => Err(format!("this build does not run {other}")),
        }
    }
}

/// `launcher.harness` of earlier builds: Claude Code, with its relay beside
/// it. What a harness can be configured with since is not added here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OneHarness {
    program: PathBuf,
    digest: String,
    model: String,
    #[serde(default)]
    exec_roots: Vec<PathBuf>,
    #[serde(default)]
    read_roots: Vec<PathBuf>,
    #[serde(default)]
    tools: Vec<ToolFunction>,
    #[serde(default)]
    mitzo_tools: Vec<MitzoTool>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    instructions_dir: Option<PathBuf>,
}

impl OneHarness {
    /// The same harness as an entry of `harnesses`.
    fn with(self, relay: RelaySection) -> HarnessSection {
        HarnessSection {
            kind: HarnessKind::ClaudeCode,
            program: self.program,
            digest: self.digest,
            model: self.model,
            exec_roots: self.exec_roots,
            read_roots: self.read_roots,
            tools: self.tools,
            mitzo_tools: self.mitzo_tools,
            instructions: self.instructions,
            instructions_dir: self.instructions_dir,
            relay,
        }
    }
}

/// The one line a chat with a working copy has in its instructions (MVP 1
/// line 3.3c, the owner's decision 12 of 2026-12-22): the model reads the
/// repository's instruction files itself, inside its sandbox. Nothing loads
/// them for it: the plan passes no setting sources (admission suite 6), and
/// the application never reads a working copy.
///
/// The client opens such a chat with the digest of this text, so the two
/// have to agree. `apps/client` has the text too, and its tests compare it
/// with this file.
pub const WORKING_COPY_INSTRUCTIONS: &str =
    include_str!("working-copy-instructions.txt").trim_ascii_end();

/// One of Mitzo's own tools: a row of the manifest's tool table, and what
/// the harness tells the model of it. `docs/app.md`, section 3.11, has the
/// rules for its name and description; [`check_mitzo_tools`] refuses what
/// breaks one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MitzoTool {
    /// The one name it has, for the kernel, its provider, an override and an
    /// approval's expiry: an area and an action, such as `work_update`.
    pub name: String,
    /// The provider that runs it: one of `kerneld.json`'s `providers`.
    pub provider: String,
    /// Whether it changes anything.
    pub class: ToolClass,
    /// It asks the owner in every mode, and no override can name it
    /// (decision V13).
    #[serde(default)]
    pub always_asks: bool,
    /// It asks the owner in every mode until an override names it, and then
    /// it is allowed in that session (decision V33). Left out of the
    /// manifest's document where it is not set, so that a table without such
    /// a tool keeps its digest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asks_until_allowed: bool,
    /// Its provider may open a session for it (section 3.5). Such a tool
    /// always asks, and has to say so.
    #[serde(default)]
    pub opens_session: bool,
    /// What it does and when to use it, for the model.
    pub description: String,
    /// The JSON Schema of its arguments.
    pub input_schema: serde_json::Value,
}

/// A Mitzo tool's class (section 3.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolClass {
    /// It changes nothing, and is allowed in every mode.
    ReadOnly,
    /// It changes something.
    Effectful,
}

impl MitzoTool {
    fn spec(&self) -> ToolSpec {
        let provider = ProviderName::new(self.provider.clone());
        match self.class {
            ToolClass::ReadOnly => ToolSpec::MitzoReadOnly { provider },
            ToolClass::Effectful => ToolSpec::MitzoEffectful {
                provider,
                // The stricter mark first. [`fault`](Self::fault) refuses a
                // tool whose marks do not go together.
                mark: if self.opens_session {
                    Mark::OpensSession
                } else if self.always_asks {
                    Mark::AlwaysAsks
                } else if self.asks_until_allowed {
                    Mark::AsksUntilAllowed
                } else {
                    Mark::None
                },
            },
        }
    }

    fn in_band(&self) -> InBandTool {
        InBandTool {
            function: ToolFunction::MitzoInBand,
            name: self.name.clone(),
            description: self.description.clone(),
            input_schema: self.input_schema.clone(),
        }
    }

    /// What breaks a rule of its own, if anything does.
    fn fault(&self) -> Option<String> {
        if !named_area_and_action(&self.name) {
            return Some("the name is not <area>_<action> in lower-case letters and _".into());
        }
        if self.name.len() > TOOL_NAME_MAX {
            return Some(format!("the name is over {TOOL_NAME_MAX} characters"));
        }
        let long = self.description.chars().count() > TOOL_DESCRIPTION_MAX;
        if long || self.description.trim().is_empty() {
            return Some(format!(
                "the description is empty or over {TOOL_DESCRIPTION_MAX} characters"
            ));
        }
        if self.input_schema["type"] != "object" {
            return Some("input_schema is not the schema of an object".into());
        }
        if self.opens_session && !self.always_asks {
            return Some("a tool that opens a session must always ask".into());
        }
        if self.always_asks && self.asks_until_allowed {
            return Some("a tool cannot both always ask and ask until allowed".into());
        }
        if self.class == ToolClass::ReadOnly && (self.always_asks || self.asks_until_allowed) {
            return Some("a read-only tool carries no mark".into());
        }
        None
    }
}

/// The longest name of a Mitzo tool. The model API takes 64 characters, and
/// Claude Code puts `mcp__mitzo__` before the name.
const TOOL_NAME_MAX: usize = 52;

/// The longest description of a Mitzo tool (`docs/app.md`, section 3.11).
const TOOL_DESCRIPTION_MAX: usize = 300;

/// Rule 1 of `docs/app.md`, section 3.11: words of lower-case letters with
/// one `_` between them, and at least two of them.
fn named_area_and_action(name: &str) -> bool {
    let mut words = name.split('_');
    let well_formed = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase());
    words.clone().count() > 1 && words.all(well_formed)
}

/// Checks the configured Mitzo tools before anything is built from them:
/// each one's own rules, that no name comes twice, and that each provider is
/// one of `providers`, without which no call of the tool could ever run.
///
/// A name in this form is never a native tool's: those start with a capital
/// ([`tool_table`] refuses a name that is there already all the same).
pub fn check_mitzo_tools(
    tools: &[MitzoTool],
    providers: &BTreeSet<ProviderName>,
) -> Result<(), String> {
    let mut names = BTreeSet::new();
    for t in tools {
        let fault = t.fault().or_else(|| {
            if !names.insert(&t.name) {
                return Some("the name is listed twice".into());
            }
            let known = providers.contains(&ProviderName::new(t.provider.clone()));
            (!known).then(|| format!("provider {:?} is not one of `providers`", t.provider))
        });
        if let Some(why) = fault {
            return Err(format!("mitzo_tools: {:?}: {why}", t.name));
        }
    }
    Ok(())
}

/// The relay of each session of one harness.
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
    /// Read and not used, so that a `kerneld.json` written for an earlier
    /// build still loads: it was the relay's own request budget for one
    /// launch. The kernel now answers every ask, from the session's budget
    /// and the daily cap (section 4.3).
    #[serde(default)]
    pub budget: Option<u64>,
}

/// One account's own address.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountAddress {
    /// As [`RelaySection::base_url`].
    pub base_url: String,
    /// As [`RelaySection::ca_pem`]. Absent: the public roots, whatever the
    /// harness's relay has.
    #[serde(default)]
    pub ca_pem: Option<PathBuf>,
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
    /// Each launch's relay, but for the host it asks.
    pub relay: RelayBuild,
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

/// The plan, with placeholder directories and relay, for a session with no
/// instructions of its own.
pub fn plan(h: &HarnessSection, provider_deadline_ms: u64) -> Result<LaunchPlan, String> {
    plan_with(h, provider_deadline_ms, None)
}

/// [`plan`] for a session whose own instructions are `session`. They follow
/// the installation's in the one argument the admitted plan has for
/// instructions; nothing else of the plan depends on them.
fn plan_with(
    h: &HarnessSection,
    provider_deadline_ms: u64,
    session: Option<&str>,
) -> Result<LaunchPlan, String> {
    h.runs_here()?;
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
        in_band: h.mitzo_tools.iter().map(MitzoTool::in_band).collect(),
        in_band_timeout: in_band_timeout(provider_deadline_ms),
        instructions: match (h.instructions.as_deref(), session) {
            (Some(all), Some(own)) => Some(format!("{all}\n\n{own}")),
            (all, own) => all.or(own).map(str::to_owned),
        },
        login_mode: LoginMode::Key,
    };
    cc.plan(&inputs).map_err(|e| format!("launch plan: {e:?}"))
}

/// Refuses a per-launch placeholder in what the program would get.
fn without_placeholder<'a>(mut given: impl Iterator<Item = &'a String>) -> Result<(), String> {
    if given.any(|s| s.contains(PLACEHOLDER)) {
        return Err("a per-launch placeholder would reach the program".into());
    }
    Ok(())
}

/// What the launcher runs: the plan's argv, the argv of the same plan with
/// the instructions an open names, found at each launch, and its environment
/// without what the launcher sets per launch.
pub fn program(
    plan: &LaunchPlan,
    h: &HarnessSection,
    provider_deadline_ms: u64,
) -> Result<Program, String> {
    let texts = Texts::new(h.instructions_dir.as_deref())?;
    let section = h.clone();
    let told = move |named: &Digest| -> Result<Vec<String>, String> {
        let text = texts.find(named)?;
        let argv = plan_with(&section, provider_deadline_ms, Some(&text))?.argv;
        without_placeholder(argv.iter())?;
        Ok(argv)
    };
    let env: Vec<(String, String)> = plan
        .env
        .iter()
        .filter(|(k, _)| !RESERVED_ENV.contains(&k.as_str()) && k != "CLAUDE_CONFIG_DIR")
        .cloned()
        .collect();
    let env_text = env.iter().flat_map(|(k, v)| [k, v]);
    without_placeholder(plan.argv.iter().chain(env_text))?;
    Ok(Program {
        argv: plan.argv.clone(),
        told: Arc::new(told),
        env,
        exec_roots: h.exec_roots.clone(),
        read_roots: h.read_roots.clone(),
    })
}

/// The tool table: the plan's native tools by the names the harness calls,
/// and `mitzo_tools` by their configured names, which the driver gives the
/// kernel in place of the harness's.
pub fn tool_table(plan: &LaunchPlan, mitzo_tools: &[MitzoTool]) -> Result<ToolTable, String> {
    let mut table = ToolTable::new();
    for t in &plan.tools {
        let spec = match t.function {
            ToolFunction::Read => ToolSpec::NativeRead,
            ToolFunction::Write | ToolFunction::Edit => ToolSpec::NativeEdit {
                path: "file_path".into(),
            },
            ToolFunction::Shell => ToolSpec::NativeShell,
            ToolFunction::SubAgent => ToolSpec::NativeSubagentStart,
            // From `mitzo_tools`, below.
            ToolFunction::MitzoInBand => continue,
            f @ ToolFunction::MitzoSearch => {
                return Err(format!("{f:?}: tools are not loaded on demand yet"));
            }
        };
        table.insert(ToolName::new(t.name.clone()), spec);
    }
    for t in mitzo_tools {
        if let Some(there) = table.insert(ToolName::new(t.name.clone()), t.spec()) {
            return Err(format!("two tools are named {:?}: {there:?}", t.name));
        }
    }
    Ok(table)
}

/// The `claude-code` manifest. A session's own instructions are not in it:
/// they are a launch parameter with a digest of their own, which
/// `session.opening` records beside this one (section 4.6), and the plan's
/// arguments fix how they are delivered.
pub fn manifest(plan: &LaunchPlan, h: &HarnessSection) -> Result<Manifest, String> {
    let mut document = serde_json::json!({
        "harness": HARNESS,
        "version": DESCRIPTOR.version,
        "digest": h.digest,
        "argv": plan.argv,
        "env": plan.env,
    });
    // What the model is told of each is in neither the arguments nor the
    // tool table. Absent when there are none, so that an installation with
    // no Mitzo tools keeps the digest it was admitted under.
    if !h.mitzo_tools.is_empty() {
        document["mitzo_tools"] = serde_json::json!(h.mitzo_tools);
    }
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
        tool_table(plan, &h.mitzo_tools)?,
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
    let block = model_block(blocks)?;
    model_value(&block.kind, block.value.expose(), block.expiry, now).map_err(|e| match e {
        EnrolError::UnknownKind => format!("credential kind {:?}: {}", block.kind, e.code()),
        e => format!("credential refused by the relay: {}", e.code()),
    })
}

/// The one block for the model profile.
fn model_block(blocks: &[CredentialBlock]) -> Result<&CredentialBlock, String> {
    let mut model = blocks
        .iter()
        .filter(|b| b.profile == CredentialProfile::Model);
    let block = model
        .next()
        .ok_or("no credential was issued for the model profile")?;
    if model.next().is_some() {
        return Err("more than one credential was issued for the model profile".into());
    }
    Ok(block)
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

/// An upstream that relays forward to.
fn upstream(base_url: &str, ca_pem: Option<&Path>) -> Result<Upstream, String> {
    let base = BaseUrl::parse(base_url).map_err(|e| format!("relay base_url: {}", e.code()))?;
    match ca_pem {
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

/// The upstream of each account that has an address of its own, by label.
/// Two labels that differ only in case are refused: they may be one stored
/// account (see `upstream_of`), which would then have two addresses.
pub fn account_upstreams(
    accounts: &BTreeMap<String, AccountAddress>,
) -> Result<BTreeMap<String, Upstream>, String> {
    let mut own = BTreeMap::new();
    for (label, at) in accounts {
        let made = check_label(label)
            .map_err(|e| e.to_string())
            .and_then(|()| match same_but_for_case(&own, label) {
                None => Ok(()),
                Some(other) => Err(format!("{other:?} differs from it only in case")),
            })
            .and_then(|()| upstream(&at.base_url, at.ca_pem.as_deref()))
            .map_err(|e| format!("launcher.accounts {label:?}: {e}"))?;
        own.insert(label.clone(), made);
    }
    Ok(own)
}

/// The label in `own` that is `label` in any case.
fn same_but_for_case<'a>(own: &'a BTreeMap<String, Upstream>, label: &str) -> Option<&'a String> {
    own.keys().find(|l| l.eq_ignore_ascii_case(label))
}

/// Where the credential in `block` goes: its account's own address in `own`,
/// or `default`. A credential that does not name its account goes nowhere.
/// Nor does one whose label differs from a label in `own` only in case: the
/// account store is in files, whose names may not tell the two apart, so it
/// may be that account's.
fn upstream_of<'a>(
    block: &CredentialBlock,
    own: &'a BTreeMap<String, Upstream>,
    default: &'a Upstream,
) -> Result<&'a Upstream, String> {
    let label = block
        .metadata
        .get(ACCOUNT_LABEL)
        .ok_or("the credential does not say which account it is")?;
    if let Some(at) = own.get(label) {
        return Ok(at);
    }
    match same_but_for_case(own, label) {
        None => Ok(default),
        Some(other) => Err(format!(
            "account {label:?} has no address, and launcher.accounts has one for {other:?}"
        )),
    }
}

/// The relay setup of one harness: the issued model credential, the upstream
/// of its account (one of `accounts`, or the harness's) and Claude Code's
/// request policy for the harness's model. The caller names the
/// host the relay asks: in the daemon, the kernel
/// ([`relay_host`](crate::relay_host)).
///
/// It runs on each launch's worker before anything of the launch starts, so
/// it also checks, for every launch, that the harness binary is still the
/// configured build: one replaced in place after the start (an update, a
/// reinstall) fails the launch instead of running under a manifest that
/// names another build. A replacement between this check and the exec is
/// not caught; that window is the launcher's to close.
pub fn relay_setup(
    h: &HarnessSection,
    accounts: &BTreeMap<String, Upstream>,
) -> Result<RelayBuild, String> {
    h.runs_here()?;
    let default = upstream(&h.relay.base_url, h.relay.ca_pem.as_deref())?;
    let own = accounts.clone();
    let policy =
        RequestPolicy::new(&[h.model.as_str()]).apply(&mitzo_relay::policy::CLAUDE_CODE_2_1_322);
    let (program, digest) = (h.program.clone(), h.digest.clone());
    Ok(Arc::new(move |name, stand_in, blocks, host| {
        check_digest(&program, &digest)?;
        let credential = model_credential(blocks, SystemTime::now())?;
        let upstream = upstream_of(model_block(blocks)?, &own, &default)?;
        Ok(RelayConfig::with_host(
            name,
            stand_in,
            credential,
            upstream.clone(),
            host,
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

/// Builds everything the section names: what the harness runs
/// ([`installation::installed`], with its checks), and each launch's relay.
pub fn prepare(
    s: &LauncherSection,
    data_dir: &Path,
    providers: &BTreeSet<ProviderName>,
    provider_deadline_ms: u64,
) -> Result<Prepared, String> {
    // The launcher runs one program for now, and `check_kinds` takes one
    // kind, so the list has one entry.
    let [h] = s.harnesses.as_slice() else {
        return Err("launcher.harnesses: this build runs one harness".into());
    };
    let Installed {
        plan,
        program,
        manifest,
    } = installation::installed(h, providers, provider_deadline_ms)?;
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
    Ok(Prepared {
        plan,
        program,
        manifest,
        relay: relay_setup(h, &account_upstreams(&s.accounts)?).map_err(|e| h.fault(&e))?,
    })
}

/// Section 3.8 (`LIM-call-size`): whether the harness's channel, which
/// reads lines of at most `max_line` bytes, carries a call at the call
/// limit. A harness may write each character of a call longer than the
/// kernel's encoding does, though at most three times: a two-byte character
/// as a six-byte escape.
pub fn harness_carries(max_line: usize, cfg: &ReserveConfig) -> Result<(), String> {
    let largest = cfg
        .call_limit
        .saturating_mul(3)
        .saturating_add(cfg.record_bound);
    if largest > max_line as u64 {
        return Err(format!(
            "a call at the call limit of {} bytes may take a line of {largest} bytes, and the harness's channel reads {max_line}",
            cfg.call_limit
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub use mac::effects;

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use mitzo_claude_driver::{Driver, DriverConfig, InstanceIo, KernelSink};
    use mitzo_kernel::ids::{InstanceNo, SessionId};
    use mitzo_kernel::ports::{ContainOutcome, OsRandom};
    use mitzo_kernel::reserve::ReserveConfig;
    use mitzo_launcher::{Launcher, LauncherConfig, Reporter, SessionIo};

    use super::{LauncherSection, Prepared};
    use crate::custodian::FileCustodian;
    use crate::daemon::{Diagnostic, DiagnosticSink, Effects, EffectsFactory, KernelHandle};
    use crate::relay_host::kernel_hosted;
    use crate::sink::HarnessSink;

    /// The launcher's reporter: the program's pipes go to the driver; the
    /// launch's outcome goes to the kernel.
    struct Reports {
        sink: Arc<HarnessSink>,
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
        reserve: &ReserveConfig,
        data_dir: &Path,
        diag: DiagnosticSink,
    ) -> Result<EffectsFactory, String> {
        let sink = Arc::new(HarnessSink::new(diag));
        let config = DriverConfig::new(prepared.plan);
        super::harness_carries(config.limits.max_line, reserve)?;
        let driver = Driver::new(config, Arc::clone(&sink) as Arc<dyn KernelSink>);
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
                relay: kernel_hosted(prepared.relay, Arc::clone(&sink)),
                ready_timeout: Duration::from_millis(section.ready_timeout_ms),
                stderr_limit: section.stderr_limit,
                end_policy: mitzo_containment::terminate::EndPolicy::default(),
            },
            reports as Arc<dyn Reporter>,
        )
        .map_err(|e| e.to_string())?;
        let data_dir = data_dir.to_owned();
        Ok(Box::new(move |kernel: KernelHandle| {
            sink.bind(kernel);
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
    use crate::installation::PROVIDER_DEADLINE_MS;
    use mitzo_kernel::ports::Secret;
    use mitzo_relay::HostLink;
    use mitzo_relay::control::LocalBudget;

    /// A `kerneld.json` written for an earlier build named a budget for the
    /// relay. It still loads, and `serve` says the number is not used.
    #[test]
    fn a_relay_section_loads_with_or_without_the_old_budget() {
        for (text, budget) in [
            (r#"{"base_url": "https://api.anthropic.com"}"#, None),
            (
                r#"{"base_url": "https://api.anthropic.com", "budget": 1000}"#,
                Some(1000),
            ),
        ] {
            let r: RelaySection = serde_json::from_str(text).unwrap();
            assert_eq!(r.budget, budget);
        }
    }

    fn harness(program: &Path, digest: &str) -> HarnessSection {
        HarnessSection {
            kind: HarnessKind::ClaudeCode,
            program: program.to_owned(),
            digest: digest.to_owned(),
            model: "claude-haiku-5-5".into(),
            exec_roots: Vec::new(),
            read_roots: Vec::new(),
            tools: vec![ToolFunction::Read, ToolFunction::Edit, ToolFunction::Shell],
            mitzo_tools: Vec::new(),
            instructions: None,
            instructions_dir: None,
            relay: RelaySection {
                base_url: "https://api.anthropic.com".into(),
                ca_pem: None,
                budget: None,
            },
        }
    }

    /// A section made in code is not checked as a file is, and would
    /// otherwise run Claude Code under another kind's name.
    #[test]
    fn a_section_of_another_kind_makes_no_launch() {
        let (_dir, p, d) = fake_program();
        let mut h = harness(&p, &d);
        let installed = |h: &HarnessSection| {
            installation::installed(h, &BTreeSet::new(), PROVIDER_DEADLINE_MS).map(|_| ())
        };
        let relay = |h: &HarnessSection| relay_setup(h, &BTreeMap::new()).map(|_| ());
        assert_eq!((installed(&h), relay(&h)), (Ok(()), Ok(())));
        h.kind = HarnessKind::Codex;
        let why = "this build does not run codex";
        assert_eq!(installed(&h), Err(format!("launcher harness codex: {why}")));
        assert_eq!(relay(&h), Err(why.to_owned()));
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
        let prog = program(&plan, &h, PROVIDER_DEADLINE_MS).unwrap();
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

    /// The value of `--append-system-prompt`, the last one if it came twice,
    /// and `argv` without the flag.
    fn told(argv: &[String]) -> (Option<String>, Vec<String>) {
        let mut rest = argv.to_vec();
        let mut text = None;
        while let Some(at) = rest.iter().position(|a| a == "--append-system-prompt") {
            rest.remove(at);
            text = Some(rest.remove(at));
        }
        (text, rest)
    }

    /// MVP 1 line 3.3c: the digest a chat with a working copy is opened with
    /// adds the one line to its harness's instructions, the digest of no
    /// instructions does not, and nothing else of the launch differs.
    #[test]
    fn a_chat_with_a_working_copy_is_told_to_read_the_repositorys_instructions() {
        let (_dir, p, d) = fake_program();
        let line = WORKING_COPY_INSTRUCTIONS;
        assert!(line.contains("AGENTS.md") && line.contains("CLAUDE.md"));
        assert_eq!(line.lines().count(), 1, "one line: {line:?}");
        let with_copy = Digest::of(line.as_bytes());

        let mut h = harness(&p, &d);
        for (standing, both) in [
            (None, line.to_owned()),
            (Some("Be brief."), format!("Be brief.\n\n{line}")),
        ] {
            h.instructions = standing.map(str::to_owned);
            let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
            let prog = program(&plan, &h, PROVIDER_DEADLINE_MS).unwrap();
            let (text, rest) = told(&prog.argv_with(&Digest::of(b"")).unwrap());
            assert_eq!(text.as_deref(), standing);
            let argv = prog.argv_with(&with_copy).unwrap();
            assert_eq!(told(&argv), (Some(both), rest));
            mitzo_launcher::check_program(&prog).unwrap();
        }
    }

    /// Slice 17: a text the application wrote after the daemon started is
    /// what the harness is told, and it changes neither the manifest nor
    /// anything else of the launch. A digest with no text gives no program
    /// to run.
    #[test]
    fn a_session_is_told_the_text_its_open_names_or_does_not_start() {
        let (dir, p, d) = fake_program();
        let mut h = harness(&p, &d);
        let bare = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        let admitted = manifest(&bare, &h).unwrap().digest();
        h.instructions_dir = Some(dir.path().to_owned());
        h.instructions = Some("Be brief.".into());
        let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        let prog = program(&plan, &h, PROVIDER_DEADLINE_MS).unwrap();

        let text = "Keep the lamp lit.\nTrim the wick.";
        let named = Digest::of(text.as_bytes());
        let why = prog.argv_with(&named).unwrap_err();
        assert!(why.starts_with("instructions: "), "{why}");

        let file = dir.path().join(crate::instructions::file_name(&named));
        std::fs::write(file, text).unwrap();
        let (given, rest) = told(&prog.argv_with(&named).unwrap());
        assert_eq!(given, Some(format!("Be brief.\n\n{text}")));
        assert_eq!(rest, told(&prog.argv).1);

        h.instructions = None;
        assert_eq!(manifest(&bare, &h).unwrap().digest(), admitted);
        h.instructions_dir = Some("texts".into());
        let why = program(&plan, &h, PROVIDER_DEADLINE_MS).unwrap_err();
        assert!(why.contains("instructions_dir must be absolute"), "{why}");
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
        // Section 4.7: the installed sessions have no network.
        assert!(m.network().is_empty());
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

    fn mitzo_tool() -> MitzoTool {
        MitzoTool {
            name: "work_update".into(),
            provider: "services".into(),
            class: ToolClass::Effectful,
            always_asks: false,
            asks_until_allowed: false,
            opens_session: false,
            description: "Updates a work item.".into(),
            input_schema: serde_json::json!({"type": "object"}),
        }
    }

    fn services() -> ProviderName {
        ProviderName::new("services")
    }

    fn check(tools: &[MitzoTool]) -> Result<(), String> {
        check_mitzo_tools(tools, &BTreeSet::from([services()]))
    }

    /// Section 3.11: each class and mark is the kernel's, under the
    /// configured name, beside the native tools.
    #[test]
    fn the_tool_table_has_each_mitzo_tool_by_its_configured_name() {
        let (_dir, p, d) = fake_program();
        let mut h = harness(&p, &d);
        let tool = |name: &str, class, always_asks, opens_session| MitzoTool {
            name: name.into(),
            class,
            always_asks,
            opens_session,
            ..mitzo_tool()
        };
        h.mitzo_tools = vec![
            tool("work_search", ToolClass::ReadOnly, false, false),
            tool("work_update", ToolClass::Effectful, false, false),
            tool("work_close", ToolClass::Effectful, true, false),
            tool("seat_open", ToolClass::Effectful, true, true),
            MitzoTool {
                asks_until_allowed: true,
                ..tool("mail_send", ToolClass::Effectful, false, false)
            },
        ];
        check(&h.mitzo_tools).unwrap();
        let plan = plan(&h, PROVIDER_DEADLINE_MS).unwrap();
        // Claude Code's name for each leads back to its own.
        for t in &h.mitzo_tools {
            let said = mitzo_admission::claude::in_band_name(&t.name);
            let found = plan.in_band_called(&said).unwrap().unwrap();
            assert_eq!(found.name, t.name);
        }
        let m = manifest(&plan, &h).unwrap();
        let effectful = |mark| ToolSpec::MitzoEffectful {
            provider: services(),
            mark,
        };
        for (name, spec) in [
            (
                "work_search",
                ToolSpec::MitzoReadOnly {
                    provider: services(),
                },
            ),
            ("work_update", effectful(Mark::None)),
            ("work_close", effectful(Mark::AlwaysAsks)),
            ("seat_open", effectful(Mark::OpensSession)),
            ("mail_send", effectful(Mark::AsksUntilAllowed)),
            ("Bash", ToolSpec::NativeShell),
        ] {
            assert_eq!(m.tools().get(&ToolName::new(name)), Some(&spec), "{name}");
        }
        assert_eq!(m.tools().len(), 8, "{:?}", m.tools());
    }

    /// The digest covers all that is configured of a Mitzo tool, and is what
    /// it was before there were any when none is configured.
    #[test]
    fn the_digest_covers_the_mitzo_tools_and_does_not_change_without_any() {
        let (_dir, p, d) = fake_program();
        let mut h = harness(&p, &d);
        let made = |h: &HarnessSection| {
            let plan = plan(h, PROVIDER_DEADLINE_MS).unwrap();
            (manifest(&plan, h).unwrap(), plan)
        };
        let (none, plan) = made(&h);
        let document = serde_json::json!({
            "harness": HARNESS,
            "version": DESCRIPTOR.version,
            "digest": h.digest,
            "argv": plan.argv,
            "env": plan.env,
        });
        let before = Manifest::new(
            Digest::of(&serde_json::to_vec(&document).unwrap()),
            none.accounts().clone(),
            none.capabilities(),
            none.tools().clone(),
            none.approval_hold_ms(),
        )
        .prototype();
        assert_eq!(none.digest(), before.digest());

        let mut digests = BTreeSet::from([none.digest().0]);
        let one = mitzo_tool();
        for t in [
            one.clone(),
            MitzoTool {
                name: "work_close".into(),
                ..one.clone()
            },
            MitzoTool {
                provider: "other".into(),
                ..one.clone()
            },
            MitzoTool {
                class: ToolClass::ReadOnly,
                ..one.clone()
            },
            MitzoTool {
                always_asks: true,
                ..one.clone()
            },
            MitzoTool {
                always_asks: true,
                opens_session: true,
                ..one.clone()
            },
            MitzoTool {
                asks_until_allowed: true,
                ..one.clone()
            },
            MitzoTool {
                description: "Another.".into(),
                ..one.clone()
            },
            MitzoTool {
                input_schema: serde_json::json!({"type": "object", "properties": {}}),
                ..one
            },
        ] {
            h.mitzo_tools = vec![t.clone()];
            assert!(digests.insert(made(&h).0.digest().0), "not covered: {t:?}");
        }
    }

    /// The mark "asks until allowed" is in the document of a tool that has
    /// it and of no other, so a table written before the mark existed keeps
    /// its digest.
    #[test]
    fn a_tool_without_the_newer_mark_is_written_as_before() {
        let plain = serde_json::json!({
            "name": "work_update",
            "provider": "services",
            "class": "effectful",
            "always_asks": false,
            "opens_session": false,
            "description": "Updates a work item.",
            "input_schema": {"type": "object"},
        });
        assert_eq!(serde_json::to_value(mitzo_tool()).unwrap(), plain);
        let read: MitzoTool = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(read, mitzo_tool());

        let marked = MitzoTool {
            asks_until_allowed: true,
            ..mitzo_tool()
        };
        let mut document = plain;
        document["asks_until_allowed"] = true.into();
        assert_eq!(serde_json::to_value(&marked).unwrap(), document);
        let read: MitzoTool = serde_json::from_value(document).unwrap();
        assert_eq!(read, marked);
    }

    /// Rules 1 and 3 of `docs/app.md`, section 3.11, the seat's rule for a
    /// tool that opens a session, and what the wire and the model API take.
    #[test]
    fn a_mitzo_tool_that_breaks_a_rule_is_refused_at_the_start() {
        let refused = |why: &str, change: &dyn Fn(&mut MitzoTool)| {
            let mut t = mitzo_tool();
            change(&mut t);
            let e = check(&[t]).unwrap_err();
            assert!(e.contains(why), "{e}, not {why}");
        };
        for name in [
            "",
            "work",
            "Bash",
            "Work_update",
            "work-update",
            "work_update2",
            "work__update",
            "_work",
            "work_",
            "mcp__mitzo__work_update",
            "work update",
        ] {
            refused("the name is not", &|t| t.name = name.into());
        }
        let longest = format!("work_{}", "a".repeat(47));
        refused("over 52", &|t| t.name = format!("{longest}a"));
        for description in [String::new(), " ".into(), "\u{e9}".repeat(301)] {
            refused("description", &|t| t.description.clone_from(&description));
        }
        for schema in [serde_json::json!({}), serde_json::json!({"type": "string"})] {
            refused("input_schema", &|t| t.input_schema = schema.clone());
        }
        refused("must always ask", &|t| t.opens_session = true);
        refused("no mark", &|t| {
            t.class = ToolClass::ReadOnly;
            t.always_asks = true;
        });
        refused("no mark", &|t| {
            t.class = ToolClass::ReadOnly;
            t.asks_until_allowed = true;
        });
        refused("both always ask", &|t| {
            t.always_asks = true;
            t.asks_until_allowed = true;
        });
        refused("must always ask", &|t| {
            t.opens_session = true;
            t.asks_until_allowed = true;
        });
        refused("not one of `providers`", &|t| t.provider = "other".into());
        let twice = check(&[mitzo_tool(), mitzo_tool()]).unwrap_err();
        assert!(twice.contains("listed twice"), "{twice}");

        // At each bound it is taken, and with the prefix the name fits the
        // model API's 64 characters.
        let at_the_bounds = MitzoTool {
            name: longest,
            description: "\u{e9}".repeat(300),
            ..mitzo_tool()
        };
        let full = mitzo_admission::claude::in_band_name(&at_the_bounds.name);
        assert_eq!(full.len(), 64);
        check(&[at_the_bounds]).unwrap();
    }

    /// A native tool's name is refused by its form. Were it not, the table
    /// would still not take it.
    #[test]
    fn a_mitzo_tool_never_replaces_a_native_one() {
        let (_dir, p, d) = fake_program();
        let plan = plan(&harness(&p, &d), PROVIDER_DEADLINE_MS).unwrap();
        let bash = MitzoTool {
            name: "Bash".into(),
            ..mitzo_tool()
        };
        let refused = tool_table(&plan, &[bash]).unwrap_err();
        assert!(refused.contains("two tools are named"), "{refused}");
    }

    /// The marks have defaults; the class has none, so a tool that changes
    /// something is never taken for read-only by omission.
    #[test]
    fn a_mitzo_tools_class_is_always_stated() {
        let json = |class: &str| {
            format!(
                r#"{{"name": "work_update", "provider": "services", {class}
                    "description": "Updates a work item.",
                    "input_schema": {{"type": "object"}}}}"#
            )
        };
        let t: MitzoTool = serde_json::from_str(&json(r#""class": "effectful","#)).unwrap();
        assert_eq!(t, mitzo_tool());
        for bad in [
            "",
            r#""class": "native","#,
            r#""class": "effectful", "mark": 1,"#,
        ] {
            assert!(
                serde_json::from_str::<MitzoTool>(&json(bad)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_binary_replaced_after_the_start_fails_each_later_launch() {
        let (_dir, p, d) = fake_program();
        let setup = relay_setup(&harness(&p, &d), &BTreeMap::new()).unwrap();
        let blocks = [block(CredentialProfile::Model, "anthropic-api-key", VALUE)];
        let stand_in = || mitzo_relay::StandIn::generate().unwrap();
        let host = || HostLink::embedded(Arc::new(LocalBudget::new(0)));
        assert!(setup("s1-i1", stand_in(), &blocks, host()).is_ok());
        std::fs::write(&p, b"another build").unwrap();
        let refused = setup("s1-i2", stand_in(), &blocks, host())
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
            credential: mitzo_kernel::ids::CredentialRef::None,
            profile,
            kind: kind.into(),
            expiry: None,
            metadata: BTreeMap::from([(ACCOUNT_LABEL.to_owned(), "personal".to_owned())]),
            value: Secret::new(value),
        }
    }

    fn address(base_url: &str) -> AccountAddress {
        AccountAddress {
            base_url: base_url.into(),
            ca_pem: None,
        }
    }

    /// The label in the credential picks the address, and a credential that
    /// may be another account's goes to neither.
    #[test]
    fn a_credential_goes_to_its_own_accounts_address_or_nowhere() {
        let accounts = BTreeMap::from([
            ("work".to_owned(), address("https://gateway.example/a")),
            ("other".to_owned(), address("https://other.example")),
        ]);
        let own = account_upstreams(&accounts).unwrap();
        let default = upstream("https://api.anthropic.com", None).unwrap();
        let sent = |label: Option<&str>| {
            let mut b = block(CredentialProfile::Model, "anthropic-api-key", VALUE);
            b.metadata = label
                .map(|l| (ACCOUNT_LABEL.to_owned(), l.to_owned()))
                .into_iter()
                .collect();
            upstream_of(&b, &own, &default).map(|u| format!("{}{}", u.host(), u.prefix()))
        };
        assert_eq!(sent(Some("work")).unwrap(), "gateway.example/a");
        assert_eq!(sent(Some("other")).unwrap(), "other.example");
        assert_eq!(sent(Some("personal")).unwrap(), "api.anthropic.com");
        let why = sent(None).unwrap_err();
        assert!(why.contains("does not say which account"), "{why}");
        let why = sent(Some("Work")).unwrap_err();
        assert!(why.contains("has one for \"work\""), "{why}");
    }

    /// The whole setup of a launch fails for a credential with no address
    /// to go to, and its error does not show the value.
    #[test]
    fn a_launch_whose_credential_names_no_account_fails() {
        let (_dir, p, d) = fake_program();
        let setup = relay_setup(&harness(&p, &d), &BTreeMap::new()).unwrap();
        let mut unnamed = block(CredentialProfile::Model, "anthropic-api-key", VALUE);
        unnamed.metadata.clear();
        let refused = setup(
            "s1-i1",
            mitzo_relay::StandIn::generate().unwrap(),
            &[unnamed],
            HostLink::embedded(Arc::new(LocalBudget::new(0))),
        )
        .err()
        .unwrap_or_default();
        assert!(refused.contains("which account"), "{refused}");
        assert!(!refused.contains(VALUE), "{refused}");
    }

    /// An address that is not one stops the start, and the error says whose
    /// it is. A start that went on would send the account to the default.
    #[test]
    fn an_accounts_address_that_is_not_one_is_refused() {
        let no_file = AccountAddress {
            ca_pem: Some(PathBuf::from("/nonexistent/ca.pem")),
            ..address("https://gateway.example")
        };
        for (label, at, why) in [
            ("work", address(""), "base_url_scheme"),
            ("work", address("http://gateway.example"), "base_url_scheme"),
            ("work", address("https://"), "base_url_host"),
            ("work", no_file, "ca_pem"),
            ("../work", address("https://gateway.example"), "is not 1 to"),
        ] {
            let accounts = BTreeMap::from([(label.to_owned(), at)]);
            let got = account_upstreams(&accounts).err().unwrap_or_default();
            let named = format!("launcher.accounts {label:?}: ");
            assert!(got.starts_with(&named) && got.contains(why), "{got}");

            let (_dir, p, d) = fake_program();
            let data = tempfile::tempdir().unwrap();
            let section = LauncherSection {
                root: PathBuf::from("/mitzo-test-launcher"),
                gate: PathBuf::from("/nonexistent/gate"),
                harnesses: vec![harness(&p, &d)],
                accounts,
                ready_timeout_ms: 1,
                stderr_limit: 1,
            };
            let none = BTreeSet::new();
            let start = prepare(&section, data.path(), &none, PROVIDER_DEADLINE_MS);
            assert_eq!(start.unwrap_err(), got);
        }
    }

    /// Two spellings of one label may be one stored credential, which has to
    /// have one address.
    #[test]
    fn two_labels_that_differ_only_in_case_are_refused() {
        let accounts = BTreeMap::from([
            ("Work".to_owned(), address("https://gateway.example")),
            ("work".to_owned(), address("https://other.example")),
        ]);
        let why = account_upstreams(&accounts).err().unwrap_or_default();
        let expected = "launcher.accounts \"work\": \"Work\" differs from it only in case";
        assert_eq!(why, expected);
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
            harnesses: vec![harness(&p, &d)],
            accounts: BTreeMap::new(),
            ready_timeout_ms: 1,
            stderr_limit: 1,
        };
        assert!(
            prepare(
                &section,
                data.path(),
                &BTreeSet::new(),
                PROVIDER_DEADLINE_MS
            )
            .unwrap_err()
            .contains("outside")
        );

        // A Mitzo tool whose provider is not configured stops the start.
        let mut unprovided = section.clone();
        unprovided.harnesses[0].mitzo_tools = vec![mitzo_tool()];
        let refused = prepare(
            &unprovided,
            data.path(),
            &BTreeSet::new(),
            PROVIDER_DEADLINE_MS,
        )
        .unwrap_err();
        assert!(refused.contains("providers"), "{refused}");

        // Named through a symlink (macOS's /var is one), with the root not
        // made yet: still inside.
        let link_dir = tempfile::tempdir().unwrap();
        let link = link_dir.path().join("data-link");
        std::os::unix::fs::symlink(data.path(), &link).unwrap();
        let mut through_link = section.clone();
        through_link.root = link.join("launcher").join("not-yet");
        let refused = prepare(
            &through_link,
            data.path(),
            &BTreeSet::new(),
            PROVIDER_DEADLINE_MS,
        )
        .unwrap_err();
        assert!(refused.contains("outside"), "{refused}");
        let refused = prepare(&section, &link, &BTreeSet::new(), PROVIDER_DEADLINE_MS).unwrap_err();
        assert!(refused.contains("outside"), "{refused}");

        // In a shared temporary directory, where containment lets no
        // session write.
        let mut in_tmp = section.clone();
        in_tmp.root = PathBuf::from(mitzo_containment::profile::SHARED_TMP[0]).join("x-launcher");
        let refused =
            prepare(&in_tmp, data.path(), &BTreeSet::new(), PROVIDER_DEADLINE_MS).unwrap_err();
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
