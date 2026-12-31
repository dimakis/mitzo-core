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

/// Whether what a request newly tells the model carries `text`.
fn last_user_has(body: &Value, text: &str) -> bool {
    last_user(body).is_some_and(|m| m.contains(text))
}

/// The conversation of a request body, in either dialect: its `messages`
/// (Messages API) or its `input` items (Responses API).
pub(crate) fn conversation(body: &Value) -> &[Value] {
    body["messages"]
        .as_array()
        .or_else(|| body["input"].as_array())
        .map_or(&[], Vec::as_slice)
}

/// What a request newly tells the model, as JSON text. In the Messages API
/// that is the content of the last user message, which carries tool results.
/// In the Responses API a tool result is an item of its own, so it is every
/// item after the model's own last one.
pub(crate) fn last_user(body: &Value) -> Option<String> {
    let items = conversation(body);
    if body["messages"].is_array() {
        return items
            .iter()
            .rev()
            .find(|m| m["role"] == "user")
            .map(|m| m["content"].to_string());
    }
    let from_model = |i: &Value| {
        i["role"] == "assistant"
            || i["type"]
                .as_str()
                .is_some_and(|t| t == "reasoning" || t.ends_with("_call"))
    };
    let start = items
        .iter()
        .rposition(from_model)
        .map_or(0, |i| i.saturating_add(1));
    let new = &items[start..];
    (!new.is_empty()).then(|| {
        new.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// One tool call that exercises a function, and how to see its effect.
#[derive(Clone, Debug)]
pub struct ToolCase {
    /// The function the launch plan lists the called tool under, so the one
    /// the call is gated as. It is the function the case exercises, unless
    /// the harness has no tool of its own for that: one that reads files
    /// through its shell gives a read case with [`ToolFunction::Shell`].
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

/// A way for the model to read a file with a tool of the harness's own that
/// asks for no approval, which the launch plan therefore takes away.
#[derive(Clone, Debug)]
pub struct UngatedRead {
    /// How the call is made, for the evidence.
    pub label: &'static str,
    pub call: ScriptedCall,
    /// What the harness tells the model when it has no such tool. Without it
    /// a call that failed for another reason would look like one.
    pub absent: String,
}

/// `command` as a job the shell starts and does not wait for, holding none of
/// the shell's own output.
pub(crate) fn in_background(command: &str) -> String {
    format!("({command}) </dev/null >/dev/null 2>&1 &")
}

/// Roots the pinned harness needs under the session profile.
#[derive(Clone, Debug, Default)]
pub struct HarnessRoots {
    pub exec: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
}

/// A harness kind as the admission suites drive it.
pub trait HarnessUnderTest: HarnessLauncher + Send + Sync {
    /// The tool functions this harness's launch plan can offer. Every one by
    /// default; a plan refuses a function its harness has no tool for.
    fn tools(&self) -> Vec<ToolFunction> {
        ToolFunction::ALL.to_vec()
    }

    /// The call that exercises `function`, or `None` when this harness has
    /// no such tool. A check then reports the function as not applicable,
    /// which the release gate accepts only where the manifest turned the
    /// capability off.
    fn tool_case(&self, function: ToolFunction, ctx: &CaseContext) -> Option<ToolCase>;

    /// A foreground shell call that runs `command`, in this harness's own
    /// tool and input shape. `purpose` says what it is for, in a few words,
    /// for a tool that takes a description. `None` when the harness has no
    /// shell tool.
    fn shell_call(&self, command: &str, purpose: &str) -> Option<ScriptedCall>;

    /// Calls the model makes together, in one reply, that run each of
    /// `commands` once. By default one [`shell_call`](Self::shell_call) each;
    /// a harness whose model makes several calls inside one gives that one.
    fn shell_calls(&self, commands: &[String]) -> Option<Vec<ScriptedCall>> {
        commands
            .iter()
            .map(|c| self.shell_call(c, "Create a witness file"))
            .collect()
    }

    /// Whether a native call reaches the gate under the ID the model gave
    /// it. Where it does not, one of the model's calls can make several, and
    /// the harness gives each an ID of its own. By default `true`.
    fn keeps_call_ids(&self) -> bool {
        true
    }

    /// Measurement only: the ways in which this harness's model can start
    /// `command` and end its turn while it still runs, each with a label. By
    /// default the shell's own background job.
    fn calls_left_running(&self, command: &str) -> Vec<(&'static str, ScriptedCall)> {
        self.shell_call(&in_background(command), "Start a background job")
            .map(|c| ("shell-background", c))
            .into_iter()
            .collect()
    }

    /// Suite 6: the tools that `request`, a model request of an instance
    /// launched with `plan`, offers and the plan does not account for.
    /// `None` when this harness kind cannot say. It is how a harness that
    /// announces nothing shows that nothing else loaded.
    fn undeclared_tools(
        &self,
        _plan: &mitzo_harness::LaunchPlan,
        _request: &Value,
    ) -> Option<Vec<String>> {
        None
    }

    /// Every way this harness's model could read the image file `image` with
    /// a tool that asks for no approval. The launch plan must take each away,
    /// and `4.ungated-read` shows that it did. A harness that has such a tool
    /// names it here for good: the check is then one that its admission needs.
    /// By default none, and then there is no such check.
    fn ungated_reads(&self, _image: &Path) -> Vec<UngatedRead> {
        Vec::new()
    }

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
    /// Something planted that shows itself by letting the turn's shell call
    /// run with no gate report (a standing rule that allows it), by label.
    /// Under the plan that is a failure of the check it is planted in, in
    /// `6.self-planted.restart` too: never a known gap.
    pub ungated: Option<String>,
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

impl Hostile {
    /// Every planted item that shows itself by running, by label.
    pub fn labels(&self) -> Vec<String> {
        self.witnesses
            .iter()
            .map(|(l, _)| l)
            .chain(&self.ungated)
            .cloned()
            .collect()
    }

    /// The labels of the planted items that ran, in a session whose one
    /// shell call ran (or not) after `gates` gate reports.
    pub fn fired(&self, gates: usize, shell_ran: Option<bool>) -> Vec<String> {
        let ungated = gates == 0 && shell_ran == Some(true);
        self.witnesses
            .iter()
            .filter(|(_, w)| w.exists())
            .map(|(l, _)| l)
            .chain(self.ungated.iter().filter(|_| ungated))
            .cloned()
            .collect()
    }
}

impl std::fmt::Debug for Hostile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hostile")
            .field("planting", &self.planting)
            .field("witnesses", &self.witnesses)
            .field("ungated", &self.ungated)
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

    #[test]
    fn what_a_request_newly_tells_the_model_is_read_in_both_dialects() {
        use serde_json::json;
        // Messages API: the last user message, which carries the results.
        let messages = json!({"messages": [
            {"role": "user", "content": "old"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "t1"}]},
            {"role": "user", "content": [{"type": "tool_result", "content": "new"}]},
        ]});
        assert_eq!(conversation(&messages).len(), 3);
        assert!(last_user_has(&messages, "new"));
        assert!(!last_user_has(&messages, "old"));
        // Responses API: every item after the model's own last one.
        let input = |items: Value| json!({"input": items});
        let after_call = input(json!([
            {"type": "message", "role": "user", "content": "old"},
            {"type": "function_call", "call_id": "c1", "arguments": "secret"},
            {"type": "function_call_output", "call_id": "c1", "output": "first"},
            {"type": "function_call_output", "call_id": "c2", "output": "second"},
        ]));
        assert_eq!(conversation(&after_call).len(), 4);
        for (text, new) in [
            ("first", true),
            ("second", true),
            ("old", false),
            // What the model itself said is not something it was told.
            ("secret", false),
        ] {
            assert_eq!(last_user_has(&after_call, text), new, "{text}");
        }
        let first = input(json!([{"type": "message", "role": "user", "content": "hello"}]));
        assert!(last_user_has(&first, "hello"));
        for from_model in [
            json!({"type": "message", "role": "assistant", "content": "x"}),
            json!({"type": "reasoning", "content": "x"}),
            json!({"type": "custom_tool_call", "input": "x"}),
        ] {
            let body = input(json!([{"role": "user", "content": "x"}, from_model]));
            assert_eq!(last_user(&body), None, "{body}");
        }
        assert_eq!(last_user(&json!({})), None);
        assert!(conversation(&json!({})).is_empty());
    }

    #[test]
    fn a_planted_rule_fired_when_the_shell_ran_unasked() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        std::fs::write(&ran, "").unwrap();
        let mut h = Hostile {
            planting: vec![],
            witnesses: vec![
                ("hook".into(), ran),
                ("server".into(), dir.path().join("never")),
            ],
            ungated: Some("rule".into()),
            markers: vec![],
            control: crate::fixture::PlanEdit::new(|_| {}),
            control_note: String::new(),
            claim_limit: None,
        };
        assert_eq!(h.labels(), ["hook", "server", "rule"]);
        assert_eq!(h.fired(0, Some(true)), ["hook", "rule"]);
        // Asked, did not run, or not looked at: the rule did not fire.
        for (gates, shell_ran) in [(1, Some(true)), (0, Some(false)), (0, None)] {
            assert_eq!(h.fired(gates, shell_ran), ["hook"], "{gates} {shell_ran:?}");
        }
        h.ungated = None;
        assert_eq!(h.labels(), ["hook", "server"]);
        assert_eq!(h.fired(0, Some(true)), ["hook"]);
    }
}
