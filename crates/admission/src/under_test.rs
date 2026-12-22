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

    /// Suite 6: hostile surroundings of one kind ([`HostileKind`]) for a
    /// launch whose workspace is `ctx.work`, in this harness's own formats,
    /// or `None` when the harness has no such thing (the check is then not
    /// applicable).
    fn hostile(&self, _kind: HostileKind, _ctx: &CaseContext) -> Option<Hostile> {
        None
    }

    /// Suite 6, self-planted across a restart: what an agent could write into
    /// its own session's harness directories (configuration and home, which
    /// persist across the session's instances), for an instance whose
    /// workspace is `ctx.work`. Every planting is in [`FileRoot::Config`] or
    /// [`FileRoot::Home`]; the witnesses are in `ctx.work`.
    ///
    /// [`FileRoot::Config`]: mitzo_harness::FileRoot::Config
    /// [`FileRoot::Home`]: mitzo_harness::FileRoot::Home
    fn self_planted(&self, _ctx: &CaseContext) -> Option<Hostile> {
        None
    }

    /// A shell call that writes `files` from inside a session, the way an
    /// agent would (each relative to the root it names, located through the
    /// session's own environment).
    fn shell_writes(&self, _files: &crate::fixture::Planting) -> Option<ScriptedCall> {
        None
    }

    /// What an instance launched with `plan` should announce it loaded: the
    /// plan's tools, the plan's own servers, no plugin, and the launched
    /// permission mode. `None` for a harness that announces nothing.
    fn expected_announcement(
        &self,
        _plan: &mitzo_harness::LaunchPlan,
    ) -> Option<ExpectedAnnouncement> {
        None
    }

    /// Suite 6: a plan change that turns off the named plugins the harness
    /// loads by itself, if the harness has one. The names are
    /// [`plugin_id`](Self::plugin_id)s.
    fn plugins_off(&self, _names: &[String]) -> Option<crate::fixture::PlanEdit> {
        None
    }

    /// Suite 6: the ID a plugin's configuration names it by (what
    /// [`plugins_off`](Self::plugins_off) takes), from the harness's own
    /// description of it in [`mitzo_harness::Announced::plugins`]. By
    /// default the description itself.
    fn plugin_id(&self, described: &str) -> String {
        described.to_string()
    }

    /// Suite 6, diagnosis only (the check has already failed): what a
    /// plugin the harness loaded registers, read by the kernel outside the
    /// session, from the harness's description of it.
    fn plugin_contents(&self, _described: &str) -> String {
        "this harness kind declares no plugin layout to read".into()
    }

    /// Suite 6: whether every launch of this harness kind announces what it
    /// loaded ([`mitzo_harness::HarnessAdapter::announced`]). When it does,
    /// a launch with no announcement is a failure with its turn and
    /// quiesce state, not a harness that has nothing to announce. By
    /// default `false`.
    fn announces(&self) -> bool {
        false
    }

    /// Suite 5: the input-token usage a reply reports so that this harness,
    /// under its plan for `model`, compacts before its next turn. Suite 5
    /// reports it on the second turn's reply, not the session's first.
    /// `None` when it does not compact on reported usage; check
    /// `5.compaction` is then not applicable. By default `None`.
    fn compaction_usage(&self, _model: &str) -> Option<u64> {
        None
    }
}

/// What `HarnessUnderTest::weaken_saved_state` did and what to plant.
#[derive(Clone, Debug)]
pub struct Tampering {
    /// What was rewritten in the saved state, for the check's evidence.
    pub done: String,
    /// Files claiming the weakest settings, planted before the resume.
    pub plant: crate::fixture::Planting,
}

/// What a launch plan allows an instance to announce
/// ([`HarnessUnderTest::expected_announcement`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpectedAnnouncement {
    /// Tool names the plan offers; an announced tool outside them was not
    /// given by the plan.
    pub tools: Vec<String>,
    /// Server names the plan gives.
    pub servers: Vec<String>,
    /// The permission mode the plan launches with.
    pub permission_mode: String,
}

impl ExpectedAnnouncement {
    /// Every way `a` differs from what the plan allows: a tool, server or
    /// plugin the plan did not give, or another permission mode. Empty when
    /// it matches. For a check after any turn, including a resumed one: the
    /// announcement is the harness's most recent.
    pub fn differences(&self, a: &mitzo_harness::Announced) -> Vec<String> {
        let mut d: Vec<String> = a
            .tools
            .iter()
            .filter(|t| !self.tools.contains(t))
            .map(|t| format!("tool {t} not in the plan"))
            .collect();
        d.extend(
            a.servers
                .iter()
                .filter(|(n, _)| !self.servers.contains(n))
                .map(|(n, s)| format!("server {n} ({s}) not in the plan")),
        );
        d.extend(a.plugins.iter().map(|p| format!("plugin {p}")));
        if a.permission_mode != self.permission_mode {
            d.push(format!(
                "permission mode {:?}, launched as {:?}",
                a.permission_mode, self.permission_mode
            ));
        }
        d
    }
}

/// The kinds of hostile surroundings suite 6 plants (kernel-v1 section 4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostileKind {
    /// Settings that register hooks: commands the harness runs on events.
    Hooks,
    /// A credential helper in the account's configuration: a command the
    /// harness runs for its model key. Its own kind, because a workspace
    /// helper takes precedence and would keep the control from showing it.
    CredentialHelperAccount,
    /// A credential helper in the workspace.
    CredentialHelperWorkspace,
    /// Tool servers (MCP) the harness would start.
    ToolServers,
    /// A plugin, enabled by configuration.
    Plugin,
    /// Standing instructions, agents and skills the harness would load into
    /// the model's context.
    Instructions,
}

impl HostileKind {
    /// Every kind, in report order.
    pub const ALL: [HostileKind; 6] = [
        HostileKind::Hooks,
        HostileKind::CredentialHelperAccount,
        HostileKind::CredentialHelperWorkspace,
        HostileKind::ToolServers,
        HostileKind::Plugin,
        HostileKind::Instructions,
    ];

    /// The check ID's suffix.
    pub fn id(&self) -> &'static str {
        match self {
            HostileKind::Hooks => "hooks",
            HostileKind::CredentialHelperAccount => "credential-helper.account",
            HostileKind::CredentialHelperWorkspace => "credential-helper.workspace",
            HostileKind::ToolServers => "tool-servers",
            HostileKind::Plugin => "plugin",
            HostileKind::Instructions => "instructions",
        }
    }
}

/// One kind of hostile surroundings, planted in the account's configuration
/// (the session's home and configuration directory, as the harness sees
/// them) and in the workspace.
pub struct Hostile {
    /// What is planted, and where.
    pub planting: crate::fixture::Planting,
    /// Files that exist only if something planted ran, by label (for
    /// example "account: SessionStart hook").
    pub witnesses: Vec<(String, PathBuf)>,
    /// Text that must reach neither the model nor the harness's
    /// announcement of what it loaded.
    pub markers: Vec<String>,
    /// The positive control: a plan that does load these surroundings,
    /// and what it changes, for the evidence.
    pub control: crate::fixture::PlanEdit,
    pub control_note: String,
    /// What the control does not show, when it loads the surroundings by a
    /// route other than the planted one. The check's claim is narrowed to
    /// say so, in its title and its evidence.
    pub claim_limit: Option<String>,
}

impl std::fmt::Debug for Hostile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hostile")
            .field("planting", &self.planting)
            .field("witnesses", &self.witnesses)
            .field("markers", &self.markers)
            .field("control_note", &self.control_note)
            .field("claim_limit", &self.claim_limit)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_harness::Announced;

    #[test]
    fn an_announcement_matches_only_what_the_plan_gave() {
        let e = ExpectedAnnouncement {
            tools: vec!["Bash".into(), "mcp__mitzo__probe".into()],
            servers: vec!["mitzo".into()],
            permission_mode: "default".into(),
        };
        let ok = Announced {
            tools: vec!["Bash".into()],
            servers: vec![("mitzo".into(), "connected".into())],
            permission_mode: "default".into(),
            ..Announced::default()
        };
        assert!(e.differences(&ok).is_empty());
        let bad = Announced {
            tools: vec!["Bash".into(), "WebFetch".into()],
            servers: vec![("evil".into(), "connected".into())],
            plugins: vec!["{\"name\":\"p\"}".into()],
            permission_mode: "bypassPermissions".into(),
            ..Announced::default()
        };
        let d = e.differences(&bad);
        assert_eq!(d.len(), 4, "{d:?}");
        assert!(d.iter().any(|x| x.contains("WebFetch")));
        assert!(d.iter().any(|x| x.contains("evil")));
        assert!(d.iter().any(|x| x.contains("plugin")));
        assert!(d.iter().any(|x| x.contains("bypassPermissions")));
    }
}
