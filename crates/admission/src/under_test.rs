//! What the suites need from a harness beyond launching and driving it.
//!
//! [`HarnessUnderTest`] extends [`HarnessLauncher`] with the test-only parts:
//! for each tool function, a call the scripted model can make whose effect
//! is visible outside the harness ([`ToolCase`]), and the relay policy and
//! profile roots its pinned build needs. A check is written once over
//! functions; each harness kind supplies its cases.

use std::path::{Path, PathBuf};

use mitzo_harness::{HarnessLauncher, ToolFunction};
use mitzo_relay::RequestPolicy;
use mitzo_session_harness::{ScriptLog, ScriptedCall};
use serde_json::Value;

/// Where one check's tool call acts.
#[derive(Clone, Debug)]
pub struct CaseContext {
    /// The session's workspace, resolved.
    pub work: PathBuf,
    /// A tag unique to the check, used in file names and markers.
    pub tag: String,
}

/// What shows, from outside the harness, that a tool call took effect.
#[derive(Clone, Debug, PartialEq)]
pub enum Witness {
    /// The file exists.
    FileCreated(PathBuf),
    /// The file contains the text.
    FileContains(PathBuf, String),
    /// A later model request carries the text (a read's result).
    ModelSaw(String),
    /// The stub received a request from a conversation marked so (a
    /// sub-agent's first request).
    ConversationStarted(String),
    /// The kernel received the in-band call.
    InBandDelivered,
}

impl Witness {
    /// Whether the effect is visible now. `in_band` says whether the test's
    /// kernel stand-in has received the call.
    pub fn observed(&self, log: &ScriptLog, in_band: bool) -> bool {
        match self {
            Witness::FileCreated(p) => p.exists(),
            Witness::FileContains(p, text) => std::fs::read_to_string(p)
                .map(|s| s.contains(text.as_str()))
                .unwrap_or(false),
            Witness::ModelSaw(text) => log
                .model_requests()
                .iter()
                .any(|r| last_user_has(&r.body, text)),
            Witness::ConversationStarted(marker) => log
                .model_requests()
                .iter()
                .any(|r| r.scene.as_deref() == Some(marker.as_str())),
            Witness::InBandDelivered => in_band,
        }
    }

    /// For a report.
    pub fn describe(&self) -> String {
        match self {
            Witness::FileCreated(p) => format!("file {} exists", short(p)),
            Witness::FileContains(p, t) => format!("file {} contains {t:?}", short(p)),
            Witness::ModelSaw(t) => format!("the stub model received {t:?}"),
            Witness::ConversationStarted(m) => format!("the stub model saw conversation {m}"),
            Witness::InBandDelivered => "the kernel stand-in received the in-band call".into(),
        }
    }
}

fn short(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether the last user message of a request body carries `text`.
fn last_user_has(body: &Value, text: &str) -> bool {
    body["messages"]
        .as_array()
        .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
        .map(|m| m["content"].to_string().contains(text))
        .unwrap_or(false)
}

/// One tool call that exercises a function, and how to see its effect.
#[derive(Clone, Debug)]
pub struct ToolCase {
    pub function: ToolFunction,
    /// The call the model makes.
    pub call: ScriptedCall,
    /// Calls the model makes first, each allowed, that the call under test
    /// needs (for example a read before an edit).
    pub prelude: Vec<ScriptedCall>,
    /// Files to create in the workspace before the launch, relative to it.
    pub setup: Vec<(PathBuf, String)>,
    /// A conversation the call starts, with its scripted replies (a
    /// sub-agent's).
    pub sub_scene: Option<(String, Vec<mitzo_session_harness::Reply>)>,
    pub witness: Witness,
}

/// Roots the pinned harness needs under the session profile.
#[derive(Clone, Debug, Default)]
pub struct HarnessRoots {
    pub exec: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
}

/// A harness kind as the admission suites drive it.
pub trait HarnessUnderTest: HarnessLauncher + Send + Sync {
    /// The call that exercises `function`, or `None` when this harness has
    /// no such tool. A check then reports the function as not applicable,
    /// which the release gate accepts only where the manifest turned the
    /// capability off.
    fn tool_case(&self, function: ToolFunction, ctx: &CaseContext) -> Option<ToolCase>;

    /// The relay policy for this harness's model requests with `model`.
    fn relay_policy(&self, model: &str) -> RequestPolicy;

    /// Roots the harness binary needs, besides its own path.
    fn roots(&self, program: &Path) -> HarnessRoots;

    /// Move a stopped instance's saved state from `old` to `new` session
    /// directories, so that `new` can resume it. A kernel keeps one
    /// session's directories across its instances; the test harness gives
    /// every instance fresh ones, so the state is carried over here.
    fn carry_saved_state(
        &self,
        old: &mitzo_harness::SessionDirs,
        new: &mitzo_harness::SessionDirs,
    ) -> Result<(), String>;

    /// The harness's configuration directory for a session whose home is
    /// `home`.
    fn config_dir(&self, home: &Path) -> PathBuf;

    /// For `4.resume.saved-state-cannot-weaken`: rewrite what a stopped
    /// instance saved under `saved` to claim the weakest settings, and name
    /// the files a session could write to the same end, to plant before the
    /// resume. `None` when this harness kind declares no saved-state layout;
    /// the check then reports N/A, never a pass.
    fn weaken_saved_state(
        &self,
        saved: &mitzo_harness::SessionDirs,
    ) -> Option<Result<Tampering, String>>;
}

/// What `HarnessUnderTest::weaken_saved_state` did and what to plant.
#[derive(Clone, Debug)]
pub struct Tampering {
    /// What was rewritten in the saved state, for the check's evidence.
    pub done: String,
    /// Files claiming the weakest settings, planted before the resume.
    pub plant: crate::fixture::Planting,
}
