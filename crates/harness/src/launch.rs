//! Turning the launch manifest's inputs into one harness launch.
//!
//! The manifest (kernel-v1 section 4.6) fixes the harness, its arguments, the
//! environment (built from nothing), the private configuration directory and
//! the tool list. [`HarnessLauncher::plan`] is where one harness kind turns
//! those into what actually runs: the plan also says how the relay's address
//! and the stand-in key reach the harness, so no caller hard-codes a
//! harness's environment variable names.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::adapter::{HarnessAdapter, Limits, Transport};
use crate::kind::{HarnessDescriptor, HarnessIdentity, HarnessKind, ToolFunction};

/// The session's model relay, as the harness must reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayEndpoint {
    /// The relay's base URL on loopback, for example `http://127.0.0.1:PORT`.
    pub base_url: String,
    /// The stand-in key the relay accepts. Never a real credential.
    pub stand_in: String,
}

/// How a harness's launch plan hands it the relay's address and the stand-in
/// through its environment, in [`LoginMode::Key`]: the variable names, never
/// the values. One harness's plan says this; no other component names a
/// harness's variables. The relay's address and the stand-in are the values
/// of a [`RelayEndpoint`], and [`RelayDelivery::env`] puts them under these
/// names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayDelivery {
    /// The variable that carries the relay's base URL. `None` when the
    /// harness reads the address from a file its plan writes instead (Codex
    /// reads it from the custom provider entry of its generated
    /// configuration).
    pub base_url_var: Option<String>,
    /// The variable that carries the stand-in.
    pub stand_in_var: String,
}

impl RelayDelivery {
    /// Claude Code's: `ANTHROPIC_BASE_URL` and `ANTHROPIC_API_KEY`.
    pub fn claude_code() -> RelayDelivery {
        RelayDelivery {
            base_url_var: Some("ANTHROPIC_BASE_URL".into()),
            stand_in_var: "ANTHROPIC_API_KEY".into(),
        }
    }

    /// Codex's: the stand-in in `MITZO_RELAY_KEY`, the variable its
    /// generated configuration's custom provider names as `env_key`. The
    /// address is in that provider entry's `base_url`, not the environment
    /// (harness design section 4.9).
    pub fn codex() -> RelayDelivery {
        RelayDelivery {
            base_url_var: None,
            stand_in_var: "MITZO_RELAY_KEY".into(),
        }
    }

    /// The delivery a harness kind's plan uses unless its launcher says
    /// otherwise ([`HarnessLauncher::relay_delivery`]).
    pub fn default_for(kind: HarnessKind) -> Option<RelayDelivery> {
        match kind {
            HarnessKind::ClaudeCode => Some(RelayDelivery::claude_code()),
            HarnessKind::Codex => Some(RelayDelivery::codex()),
        }
    }

    /// The names this delivery sets, in the order [`RelayDelivery::env`]
    /// sets them. A session must not set them any other way.
    pub fn names(&self) -> Vec<&str> {
        self.base_url_var
            .iter()
            .map(String::as_str)
            .chain([self.stand_in_var.as_str()])
            .collect()
    }

    /// The environment that delivers `relay`: the base URL first, when it is
    /// delivered here, then the stand-in.
    pub fn env(&self, relay: &RelayEndpoint) -> Vec<(String, String)> {
        let mut env = Vec::with_capacity(2);
        if let Some(name) = &self.base_url_var {
            env.push((name.clone(), relay.base_url.clone()));
        }
        env.push((self.stand_in_var.clone(), relay.stand_in.clone()));
        env
    }

    /// Each name is `[A-Za-z_][A-Za-z0-9_]*`, and the two differ.
    pub fn validate(&self) -> Result<(), PlanError> {
        for name in self.names() {
            let mut chars = name.chars();
            let first_ok = chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
            if !first_ok || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(PlanError::Invalid(format!(
                    "relay variable {name:?} is not [A-Za-z_][A-Za-z0-9_]*"
                )));
            }
        }
        if self.base_url_var.as_deref() == Some(self.stand_in_var.as_str()) {
            return Err(PlanError::Invalid(format!(
                "the relay's address and the stand-in are both in {}",
                self.stand_in_var
            )));
        }
        Ok(())
    }
}

/// The session's own directories, already created and resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionDirs {
    /// `HOME`.
    pub home: PathBuf,
    /// The harness's private configuration and saved state.
    pub config: PathBuf,
    /// The workspace, and the working directory.
    pub work: PathBuf,
    /// The session's private temporary directory.
    pub tmp: PathBuf,
}

/// One of Mitzo's in-band tools, as the harness is told of it.
#[derive(Clone, Debug, PartialEq)]
pub struct InBandTool {
    pub function: ToolFunction,
    /// The tool's name within Mitzo's in-band server.
    pub name: String,
    pub description: String,
    /// JSON Schema of its arguments.
    pub input_schema: Value,
}

/// What the manifest fixes for one launch.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchInputs {
    pub identity: HarnessIdentity,
    /// The resolved path of the harness binary that has `identity`'s digest.
    pub program: PathBuf,
    pub dirs: SessionDirs,
    pub relay: RelayEndpoint,
    /// The model the session uses.
    pub model: String,
    /// The tools the session has, by function. Native functions map to the
    /// harness's own tools; in-band functions come from `in_band`.
    pub tools: Vec<ToolFunction>,
    pub in_band: Vec<InBandTool>,
    /// The harness's own timeout for an in-band call, set above the kernel's
    /// provider deadline (section 4.6).
    pub in_band_timeout: Duration,
    /// The session's standing instructions, if any.
    pub instructions: Option<String>,
    /// How the stand-in reaches the harness. The kernel picks it from the
    /// manifest and the account's kind, so no launcher ever sees a
    /// credential kind; a launcher refuses a mode it does not support.
    pub login_mode: LoginMode,
}

/// The admitted hold: how long an approval, or an in-band call, may stay
/// unanswered (kernel-v1 sections 3.8 and 4.6). The admission suites hold
/// each for this long (`4.hold.gate`, `4.hold.inband`), and the kernel lets
/// no approval of an admitted manifest wait longer. Both read this one value,
/// so the limit in use is the limit that was tested.
pub const ADMITTED_HOLD: Duration = Duration::from_secs(150);

/// How the relay's stand-in reaches the harness. Neither mode names a
/// credential kind or an account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoginMode {
    /// The stand-in is given as an API key. Every preferred route.
    #[default]
    Key,
    /// The stand-in is given through the harness's own login interface.
    ProviderLogin,
}

/// Which session directory a planned file goes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRoot {
    Home,
    Config,
    Work,
}

/// A file the launch writes before the harness starts. Its path is
/// relative to `root` and never escapes it: build one with
/// [`ConfigFile::new`], and check one built field by field with
/// [`ConfigFile::validate`] before writing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    pub root: FileRoot,
    /// Relative to `root`: not absolute, no `..`, not empty.
    pub path: PathBuf,
    pub contents: Vec<u8>,
}

impl ConfigFile {
    /// A file that passes [`ConfigFile::validate`].
    pub fn new(root: FileRoot, path: PathBuf, contents: Vec<u8>) -> Result<Self, PlanError> {
        let f = ConfigFile {
            root,
            path,
            contents,
        };
        f.validate()?;
        Ok(f)
    }

    /// The path is relative, has at least one normal component, and has no
    /// `..`, root or prefix component.
    pub fn validate(&self) -> Result<(), PlanError> {
        use std::path::Component;
        let mut normal = false;
        for c in self.path.components() {
            match c {
                Component::Normal(_) => normal = true,
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(PlanError::Invalid(format!(
                        "config file path {} leaves its root",
                        self.path.display()
                    )));
                }
            }
        }
        if normal {
            Ok(())
        } else {
            Err(PlanError::Invalid("config file path is empty".into()))
        }
    }
}

/// One row of the launch's tool table: a function and the harness's name for
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolEntry {
    pub function: ToolFunction,
    /// The name the harness reports in gate and in-band events.
    pub name: String,
}

/// What runs.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchPlan {
    /// `argv[0]` is the harness binary.
    pub argv: Vec<String>,
    /// The whole environment: nothing is inherited.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub files: Vec<ConfigFile>,
    /// Every tool of the launch under the harness's name for it. The
    /// in-band ones are those of `in_band`, in its order, each under its own
    /// name after one prefix of the harness's ([`Self::in_band_called`]).
    pub tools: Vec<ToolEntry>,
    pub in_band: Vec<InBandTool>,
    /// The session's standing instructions, as the plan gives them. A
    /// harness that reads them from its argv has them there as well
    /// (Claude Code); one that receives them in its protocol takes them from
    /// here when it is opened (Codex: `developerInstructions`).
    pub instructions: Option<String>,
    /// What this instance continues: `None` for a fresh instance, the saved
    /// state for a [`HarnessLauncher::resume_plan`]. As with `instructions`,
    /// a harness that resumes through its protocol (Codex: `thread/resume`)
    /// takes it from here when it is opened.
    pub resume: Option<SavedState>,
}

impl LaunchPlan {
    /// The function of the tool the harness calls `name`.
    pub fn function_of(&self, name: &str) -> Option<ToolFunction> {
        self.tools
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.function)
    }

    /// The harness's name for `function`.
    pub fn name_of(&self, function: ToolFunction) -> Option<&str> {
        self.tools
            .iter()
            .find(|t| t.function == function)
            .map(|t| t.name.as_str())
    }

    /// The in-band tool of this launch the harness calls `name`: the
    /// harness's prefix (Codex has none), then the tool's own name.
    ///
    /// An error when `tools` and `in_band` do not list the same in-band
    /// tools in the same order under one prefix. With one prefix for all of
    /// them no two can be taken for each other, so a plan that does not line
    /// up gives no tool rather than the wrong one.
    pub fn in_band_called(&self, name: &str) -> Result<Option<&InBandTool>, PlanError> {
        let bad = |why: String| Err(PlanError::Invalid(format!("in-band tools: {why}")));
        let entries: Vec<&ToolEntry> = self
            .tools
            .iter()
            .filter(|t| t.function.is_in_band())
            .collect();
        if entries.len() != self.in_band.len() {
            return bad(format!(
                "{} in the tool table for {} in the plan",
                entries.len(),
                self.in_band.len()
            ));
        }
        let mut prefix = None;
        let mut found = None;
        for (entry, tool) in entries.into_iter().zip(&self.in_band) {
            let before = entry.name.strip_suffix(tool.name.as_str());
            if entry.function != tool.function
                || before.is_none()
                || prefix.is_some_and(|p| Some(p) != before)
            {
                return bad(format!(
                    "{:?} in the tool table is not {:?} after the harness's prefix",
                    entry.name, tool.name
                ));
            }
            prefix = before;
            if entry.name == name {
                found = Some(tool);
            }
        }
        Ok(found)
    }
}

/// What a stopped instance left that lets the next one continue it: the
/// harness's own session or thread identifier. Its saved state stays in the
/// session's private configuration directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedState {
    pub harness_session: String,
}

/// Why no plan could be made. A launch with any is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// The inputs name another harness kind or version than this launcher's.
    WrongHarness { expected: String, got: String },
    /// A tool function this harness does not have.
    NoSuchTool(ToolFunction),
    /// An input breaks its rule.
    Invalid(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::WrongHarness { expected, got } => {
                write!(f, "launcher is for {expected}, inputs name {got}")
            }
            PlanError::NoSuchTool(t) => write!(f, "this harness has no {t:?} tool"),
            PlanError::Invalid(why) => write!(f, "invalid launch input: {why}"),
        }
    }
}

impl std::error::Error for PlanError {}

/// What [`HarnessLauncher::prepare`] did, for the launch's record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preparation {
    /// Each entry found and removed, relative to the session directory it
    /// was in, in the order removed. What an earlier instance left behind.
    pub removed: Vec<PathBuf>,
    /// Each file written, relative to its root.
    pub written: Vec<PathBuf>,
}

/// Why the session's directories could not be made ready. A launch with
/// any is refused, and the instance never starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrepareError {
    /// The step that failed, for example `remove`, `write` or `verify`.
    pub step: &'static str,
    /// The path it failed on.
    pub path: PathBuf,
    /// Why.
    pub cause: String,
}

impl std::fmt::Display for PrepareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "preparing {} failed at {}: {}",
            self.path.display(),
            self.step,
            self.cause
        )
    }
}

impl std::error::Error for PrepareError {}

/// One harness kind at one pinned version.
pub trait HarnessLauncher {
    fn identity(&self) -> &HarnessIdentity;
    fn descriptor(&self) -> &'static HarnessDescriptor;
    /// The variables this launcher's plans deliver the relay's address and
    /// the stand-in under ([`LoginMode::Key`]). A plan's environment sets
    /// them to its inputs' [`RelayEndpoint`], and a session runner that
    /// starts the relay itself sets them from this and reserves them. By
    /// default, the descriptor's kind's ([`RelayDelivery::default_for`]); a
    /// launcher whose plans use other names overrides it. `None`: this
    /// launcher has not said.
    fn relay_delivery(&self) -> Option<RelayDelivery> {
        RelayDelivery::default_for(self.descriptor().kind)
    }
    /// A fresh instance.
    fn plan(&self, inputs: &LaunchInputs) -> Result<LaunchPlan, PlanError>;
    /// An instance that continues `saved`. Needs
    /// [`crate::Capabilities::native_resume`].
    fn resume_plan(
        &self,
        inputs: &LaunchInputs,
        saved: &SavedState,
    ) -> Result<LaunchPlan, PlanError>;
    /// Make the session's directories ready for `plan`, before **every**
    /// launch, fresh or resumed (harness design section 3.5, rule 9). The
    /// directories are the session's own and an earlier instance could
    /// write them, so an implementation treats them as hostile: it follows
    /// no links, writes the plan's files afresh and checks what it wrote.
    /// The kernel calls it with no instance of the session running. An
    /// error refuses the launch.
    ///
    /// By default there is nothing to prepare: a plan with files is refused,
    /// so no launcher's files are silently left unwritten.
    fn prepare(&self, plan: &LaunchPlan, dirs: &SessionDirs) -> Result<Preparation, PrepareError> {
        match plan.files.first() {
            None => Ok(Preparation::default()),
            Some(f) => Err(PrepareError {
                step: "plan",
                path: f.path.clone(),
                cause: format!(
                    "this launcher's plan has files but it does not prepare them ({})",
                    dirs.config.display()
                ),
            }),
        }
    }
    /// The paths in the session's directories that an instance may read and
    /// never write, whether or not they exist: what the harness acts on at
    /// its next start and the kernel writes or removes
    /// ([`HarnessLauncher::prepare`]). The session's profile denies them
    /// (`AgentProfile::write_denied` in `mitzo-containment`), as a second
    /// layer under the preparation. By default none.
    fn write_denied(&self, _dirs: &SessionDirs) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Drive a launched instance. The plan tells the adapter which tools to
    /// declare in-band and which hooks to register.
    fn open(
        &self,
        plan: &LaunchPlan,
        transport: Transport,
        limits: Limits,
    ) -> Box<dyn HarnessAdapter>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_file_never_leaves_its_root() {
        let ok = |p: &str| ConfigFile::new(FileRoot::Config, PathBuf::from(p), vec![]).is_ok();
        assert!(ok("settings.json"));
        assert!(ok("a/b.toml"));
        assert!(ok("./a"));
        for bad in ["", ".", "..", "../x", "a/../../x", "/etc/passwd"] {
            assert!(!ok(bad), "{bad:?} accepted");
        }
        let built = ConfigFile {
            root: FileRoot::Home,
            path: PathBuf::from("x/../../y"),
            contents: vec![],
        };
        assert!(built.validate().is_err());
    }

    #[test]
    fn claude_codes_relay_delivery_is_its_two_anthropic_variables() {
        let d = RelayDelivery::claude_code();
        assert_eq!(d.names(), ["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY"]);
        let relay = RelayEndpoint {
            base_url: "http://127.0.0.1:9".into(),
            stand_in: "s".into(),
        };
        assert_eq!(
            d.env(&relay),
            vec![
                (
                    "ANTHROPIC_BASE_URL".to_string(),
                    "http://127.0.0.1:9".to_string()
                ),
                ("ANTHROPIC_API_KEY".to_string(), "s".to_string()),
            ]
        );
        assert!(d.validate().is_ok());
        assert_eq!(RelayDelivery::default_for(HarnessKind::ClaudeCode), Some(d));
    }

    #[test]
    fn codexs_relay_delivery_is_one_stand_in_variable() {
        let d = RelayDelivery::codex();
        assert_eq!(d.base_url_var, None);
        assert_eq!(d.names(), ["MITZO_RELAY_KEY"]);
        assert!(d.validate().is_ok());
        assert_eq!(RelayDelivery::default_for(HarnessKind::Codex), Some(d));
    }

    #[test]
    fn a_delivery_may_leave_the_address_to_a_file() {
        let d = RelayDelivery {
            base_url_var: None,
            stand_in_var: "MITZO_STAND_IN".into(),
        };
        let relay = RelayEndpoint {
            base_url: "http://127.0.0.1:9".into(),
            stand_in: "s".into(),
        };
        assert_eq!(d.names(), ["MITZO_STAND_IN"]);
        assert_eq!(
            d.env(&relay),
            vec![("MITZO_STAND_IN".to_string(), "s".to_string())]
        );
        assert!(d.validate().is_ok());
    }

    #[test]
    fn a_delivery_names_two_distinct_variables() {
        let d = |base: Option<&str>, key: &str| RelayDelivery {
            base_url_var: base.map(str::to_string),
            stand_in_var: key.into(),
        };
        for bad in [
            d(Some("K"), "K"),
            d(None, ""),
            d(None, "1KEY"),
            d(None, "A=B"),
            d(Some("A B"), "K"),
            d(Some(""), "K"),
        ] {
            assert!(bad.validate().is_err(), "{bad:?}");
        }
        assert!(d(Some("_U"), "K_2").validate().is_ok());
    }

    #[test]
    fn a_launcher_delivers_the_relay_as_its_kind_does_unless_it_says_otherwise() {
        struct Fake(&'static HarnessDescriptor, HarnessIdentity);
        impl HarnessLauncher for Fake {
            fn identity(&self) -> &HarnessIdentity {
                &self.1
            }
            fn descriptor(&self) -> &'static HarnessDescriptor {
                self.0
            }
            fn plan(&self, _: &LaunchInputs) -> Result<LaunchPlan, PlanError> {
                Err(PlanError::Invalid("fake".into()))
            }
            fn resume_plan(
                &self,
                _: &LaunchInputs,
                _: &SavedState,
            ) -> Result<LaunchPlan, PlanError> {
                Err(PlanError::Invalid("fake".into()))
            }
            fn open(&self, _: &LaunchPlan, _: Transport, _: Limits) -> Box<dyn HarnessAdapter> {
                unreachable!("never opened")
            }
        }
        static CLAUDE: HarnessDescriptor = HarnessDescriptor {
            kind: HarnessKind::ClaudeCode,
            version: "1",
            model_api: crate::ModelApi::AnthropicMessages,
            capabilities: crate::Capabilities {
                steer: false,
                steer_answered: false,
                native_resume: false,
                resume_across_accounts: false,
                sub_agents: false,
                in_band_tools: false,
                interrupt_stops_tools: false,
                gate_hook: true,
                gate_permission: false,
                reports_usage: false,
                reports_compaction: false,
            },
        };
        static CODEX: HarnessDescriptor = HarnessDescriptor {
            kind: HarnessKind::Codex,
            model_api: crate::ModelApi::OpenAiResponses,
            ..CLAUDE
        };
        let id = |kind| {
            HarnessIdentity::new(kind, "1".into(), format!("sha256:{}", "0".repeat(64))).unwrap()
        };
        let claude = Fake(&CLAUDE, id(HarnessKind::ClaudeCode));
        assert_eq!(claude.relay_delivery(), Some(RelayDelivery::claude_code()));
        let codex = Fake(&CODEX, id(HarnessKind::Codex));
        assert_eq!(codex.relay_delivery(), Some(RelayDelivery::codex()));

        // By default there is nothing to prepare, and a plan with files is
        // refused rather than left unwritten.
        let dirs = SessionDirs {
            home: "/h".into(),
            config: "/h/c".into(),
            work: "/w".into(),
            tmp: "/t".into(),
        };
        let mut plan = LaunchPlan {
            argv: vec!["h".into()],
            env: vec![],
            cwd: PathBuf::from("w"),
            files: vec![],
            tools: vec![],
            in_band: vec![],
            instructions: None,
            resume: None,
        };
        assert_eq!(claude.prepare(&plan, &dirs), Ok(Preparation::default()));
        assert!(claude.write_denied(&dirs).is_empty());
        plan.files
            .push(ConfigFile::new(FileRoot::Config, "x".into(), vec![]).unwrap());
        assert_eq!(claude.prepare(&plan, &dirs).unwrap_err().step, "plan");
    }

    #[test]
    fn the_login_mode_defaults_to_a_key() {
        assert_eq!(LoginMode::default(), LoginMode::Key);
    }

    #[test]
    fn the_tool_table_maps_both_ways() {
        let plan = LaunchPlan {
            argv: vec!["h".into()],
            env: vec![],
            cwd: PathBuf::from("w"),
            files: vec![],
            tools: vec![
                ToolEntry {
                    function: ToolFunction::Shell,
                    name: "Bash".into(),
                },
                ToolEntry {
                    function: ToolFunction::MitzoInBand,
                    name: "mcp__mitzo__probe".into(),
                },
            ],
            in_band: vec![],
            instructions: None,
            resume: None,
        };
        assert_eq!(plan.function_of("Bash"), Some(ToolFunction::Shell));
        assert_eq!(plan.function_of("Read"), None);
        assert_eq!(
            plan.name_of(ToolFunction::MitzoInBand),
            Some("mcp__mitzo__probe")
        );
        assert_eq!(plan.name_of(ToolFunction::Edit), None);
    }

    #[test]
    fn an_in_band_tool_is_found_by_the_harnesss_name_for_it() {
        let entry = |function, name: &str| ToolEntry {
            function,
            name: name.into(),
        };
        let tool = |function, name: &str| InBandTool {
            function,
            name: name.into(),
            description: "d".into(),
            input_schema: serde_json::json!({"type": "object"}),
        };
        let good = LaunchPlan {
            argv: vec!["h".into()],
            env: vec![],
            cwd: PathBuf::from("w"),
            files: vec![],
            tools: vec![
                entry(ToolFunction::Shell, "Bash"),
                entry(ToolFunction::MitzoInBand, "p__probe"),
                entry(ToolFunction::MitzoInBand, "p__p__probe"),
                entry(ToolFunction::MitzoSearch, "p__find"),
            ],
            in_band: vec![
                tool(ToolFunction::MitzoInBand, "probe"),
                tool(ToolFunction::MitzoInBand, "p__probe"),
                tool(ToolFunction::MitzoSearch, "find"),
            ],
            instructions: None,
            resume: None,
        };
        let found = |name| good.in_band_called(name).unwrap().map(|t| t.name.as_str());
        assert_eq!(found("p__probe"), Some("probe"));
        assert_eq!(found("p__p__probe"), Some("p__probe"));
        assert_eq!(found("p__find"), Some("find"));
        for other in ["probe", "Bash", ""] {
            assert_eq!(found(other), None, "{other}");
        }

        // A plan whose two lists do not line up names no tool at all, not
        // even one of its own.
        let refused = |why: &str, break_it: &dyn Fn(&mut LaunchPlan)| {
            let mut plan = good.clone();
            break_it(&mut plan);
            for name in ["p__probe", "Bash"] {
                let got = plan.in_band_called(name);
                assert!(matches!(got, Err(PlanError::Invalid(_))), "{why}: {got:?}");
            }
        };
        refused("an entry missing", &|p| {
            p.tools.pop();
        });
        refused("a tool missing", &|p| {
            p.in_band.pop();
        });
        // Each name here still ends with the other tool's: only the prefix
        // tells them apart.
        refused("two swapped", &|p| p.in_band.swap(0, 1));
        refused("another name", &|p| p.in_band[0].name = "other".into());
        refused("another prefix", &|p| p.tools[3].name = "q__find".into());
        refused("another function", &|p| {
            p.in_band[2].function = ToolFunction::MitzoInBand;
        });
    }
}
