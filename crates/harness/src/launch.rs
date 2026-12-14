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
use crate::kind::{HarnessDescriptor, HarnessIdentity, ToolFunction};

/// The session's model relay, as the harness must reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayEndpoint {
    /// The relay's base URL on loopback, for example `http://127.0.0.1:PORT`.
    pub base_url: String,
    /// The stand-in key the relay accepts. Never a real credential.
    pub stand_in: String,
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
    pub tools: Vec<ToolEntry>,
    pub in_band: Vec<InBandTool>,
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

/// One harness kind at one pinned version.
pub trait HarnessLauncher {
    fn identity(&self) -> &HarnessIdentity;
    fn descriptor(&self) -> &'static HarnessDescriptor;
    /// A fresh instance.
    fn plan(&self, inputs: &LaunchInputs) -> Result<LaunchPlan, PlanError>;
    /// An instance that continues `saved`. Needs
    /// [`crate::Capabilities::native_resume`].
    fn resume_plan(
        &self,
        inputs: &LaunchInputs,
        saved: &SavedState,
    ) -> Result<LaunchPlan, PlanError>;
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
        };
        assert_eq!(plan.function_of("Bash"), Some(ToolFunction::Shell));
        assert_eq!(plan.function_of("Read"), None);
        assert_eq!(
            plan.name_of(ToolFunction::MitzoInBand),
            Some("mcp__mitzo__probe")
        );
        assert_eq!(plan.name_of(ToolFunction::Edit), None);
    }
}
