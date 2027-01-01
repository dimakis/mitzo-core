//! The Codex launch plan: [`Codex`], the seam's [`HarnessLauncher`] for
//! Codex CLI [`CODEX_CLI_VERSION`] (harness design section 4.2).
//!
//! Each line of the plan closes a route by which code runs or state leaks
//! with no gate:
//!
//! | Item | The plan |
//! |---|---|
//! | Program | `codex app-server --strict-config`, stdio. No socket, no daemon. |
//! | Codex home | `CODEX_HOME` is the session's configuration directory ([`mitzo_harness::SessionDirs::config`]), never the account's. |
//! | Configuration | One generated [`CONFIG_TOML`] ([`config_toml`]): the custom provider [`PROVIDER`] at the relay, its key read from the stand-in variable ([`RelayDelivery::codex`]), wire API `responses`; the gate settings; every feature in [`FEATURES_OFF`] off, sub-agents, web search, the update check and analytics off; `skills.include_instructions = false`; memories left off (the default). |
//! | Waiting for the owner | Codex lets a script in its `exec` tool run for [`EXEC_YIELD_MS`] before it goes on without it, and in-band tools are not offered inside `exec` at all. |
//! | Hooks | An empty [`HOOKS_JSON`] ([`EMPTY_HOOKS`]). |
//! | Gate settings | [`crate::APPROVAL_POLICY`] and [`SANDBOX`], sent and checked on every `thread/start` and `thread/resume` by the adapter. The sandbox is in the configuration as well; the policy cannot be: 0.171.0 does not start with `approval_policy = "untrusted"` in it (observed on the pinned binary). |
//! | Instruction files | `project_doc_max_bytes = 0`, so no `AGENTS.md` of the workspace, or above it, reaches the prompt. It does not cover the Codex home's own, which [`crate::home`] removes. |
//! | Session instructions | [`LaunchPlan::instructions`], sent as `developerInstructions` on the thread request. |
//! | Resume | [`LaunchPlan::resume`]: `thread/resume` of the saved thread, with the gate settings. |
//! | Environment | Built from nothing: `PATH`, `HOME`, `TMPDIR`, `CODEX_HOME` and the stand-in variable. |
//! | Tools | Shell is [`TOOL_COMMAND`]; write and edit are [`TOOL_FILE_CHANGE`]; in-band tools are dynamic tools under their own names, in the namespace [`IN_BAND_NAMESPACE`]. Codex has no read tool (the model reads through shell) and no sub-agent tool in this plan (`agents.enabled` off), so a manifest listing either is refused. [`OFFERED_TOOLS`] is every tool Codex's model is then offered. |
//!
//! Before **every** launch, [`HarnessLauncher::prepare`] makes the Codex
//! home what the plan says ([`crate::home`]): the plan's files written
//! afresh, `rules/` and `skills/` empty, the home's own instruction files, the
//! other files Codex acts on at its start and the goal, queue and memories
//! databases gone, no link followed, and what was written checked.
//! [`HarnessLauncher::write_denied`] names the same paths, but for the
//! databases, for the session's profile to keep an instance from writing.

use std::path::PathBuf;

use mitzo_harness::{
    Capabilities, ConfigFile, FileRoot, HarnessAdapter, HarnessDescriptor, HarnessIdentity,
    HarnessKind, HarnessLauncher, LaunchInputs, LaunchPlan, Limits, LoginMode, ModelApi, PlanError,
    Preparation, PrepareError, RelayDelivery, SavedState, SessionDirs, ToolEntry, ToolFunction,
    Transport,
};

use crate::CodexAdapter;
use crate::protocol::{IN_BAND_NAMESPACE, SANDBOX, TOOL_COMMAND, TOOL_FILE_CHANGE};
use mitzo_codex_protocol::CODEX_CLI_VERSION;

/// The custom model provider's ID in the generated configuration.
pub const PROVIDER: &str = "mitzo-relay";
/// The generated configuration, in the Codex home.
pub const CONFIG_TOML: &str = "config.toml";
/// The hooks file, in the Codex home.
pub const HOOKS_JSON: &str = "hooks.json";
/// The hooks file's contents: no hooks.
pub const EMPTY_HOOKS: &str = "{\"hooks\": {}}\n";
/// The features the configuration turns off. With these off, Codex made no
/// request but the model call \[capture\]; with defaults it tried three other
/// hosts.
///
/// `multi_agent` alone does not turn sub-agents off. In 0.171.0 it is
/// deprecated and covers only the first version of that feature, while Codex's
/// model catalogue gives most models the second; [`config_toml`] also sets
/// `agents.enabled = false`, which removes both \[observed\]. `sleep_tool` let
/// the model hold a turn for up to twelve hours.
///
/// `view_image` let the model open an image file with no approval, against the
/// rule that Codex asks for every read. The relay refuses a request that
/// carries an image, but a script in `exec` was given the file's bytes as text
/// and could hand them to the model that way \[observed\]. Off, neither the
/// model nor a script has the tool.
pub const FEATURES_OFF: &[&str] = &[
    "plugins",
    "apps",
    "remote_plugin",
    "in_app_updates",
    "skill_search",
    "tool_suggest",
    "image_generation",
    "goals",
    "multi_agent",
    "computer_use",
    "browser_use",
    "api_key_model_discovery",
    "sleep_tool",
    "view_image",
];

/// How long a script in `exec` may run before Codex tells the model that it is
/// still running, in milliseconds: one day.
///
/// The time an approval waits for the owner counts. Codex holds the model
/// while a command or a patch is waiting, but at its own 30 seconds it then
/// tells the model, just as the approved call starts, that the script is still
/// running, and the model can end its turn or the script before there is a
/// result \[observed\]. The kernel stops a session whose turn ended with an
/// approved call unreported. So this must be longer than an approval may wait,
/// which is one hour by the kernel's default, and a script can wait for
/// several in turn; one day leaves room for that.
///
/// The model does not wait longer for a slow command, which has a yield of
/// its own inside the script, and a stop is not delayed: an interrupt ends the
/// turn at once \[observed\]. It can leave a running command behind, with this
/// or without it; the kernel stops the instance for that, and containment ends
/// the command.
///
/// It holds only while no steer is sent: one ends the wait of a running script
/// at once \[observed\], so the descriptor claims no steering.
///
/// It is a default. The model can ask for less, script by script, so a call
/// can still be dropped while it is open; the adapter reports each one as
/// withdrawn.
pub const EXEC_YIELD_MS: u64 = 86_400_000;

/// Every tool Codex 0.171.0 offers a model under this plan, by its own name,
/// besides the session's in-band tools, which are in [`IN_BAND_NAMESPACE`] and
/// not inside `exec`. Codex's model catalogue decides which
/// of them a model gets, so no model is offered all of them. A test against
/// the pinned binary fails on any tool that is not listed here, because a
/// setting that turned a tool off can stop doing so in a new build without an
/// error, and a new build can offer a new tool.
///
/// | Tool | What stands between its call and an effect |
/// |---|---|
/// | `exec_command` | A command approval |
/// | `apply_patch` | A file-change approval |
/// | `exec`, `wait` | They run the model's JavaScript, which has no file or network access of its own. A command or a patch it makes comes to the adapter as it would without `exec`, but under an ID Codex makes up, not the model's call ID \[observed\] |
/// | `write_stdin` | Codex refuses to write to a command that was started without a terminal \[observed\], and the version 1 profile names no terminal device a session may open. Whether a write to a terminal would ask first is not known |
/// | `list_mcp_resources`, `list_mcp_resource_templates`, `read_mcp_resource` | Nothing to reach: the plan configures no MCP server |
/// | `request_user_input` | A request the adapter refuses |
/// | `request_user_input_async`, `send_message_to_user_async` | Nothing to approve: text for the user |
/// | `clock__curr_time` | Nothing to approve: the time |
pub const OFFERED_TOOLS: &[&str] = &[
    "apply_patch",
    "clock__curr_time",
    "exec",
    "exec_command",
    "list_mcp_resource_templates",
    "list_mcp_resources",
    "read_mcp_resource",
    "request_user_input",
    "request_user_input_async",
    "send_message_to_user_async",
    "wait",
    "write_stdin",
];

/// What Codex 0.171.0 can do, as the kernel relies on it (harness design
/// section 6). Each `true` rests on a capture; each `false` is either known
/// absent or not yet shown.
pub static DESCRIPTOR: HarnessDescriptor = HarnessDescriptor {
    kind: HarnessKind::Codex,
    version: CODEX_CLI_VERSION,
    model_api: ModelApi::OpenAiResponses,
    capabilities: Capabilities {
        // Codex takes one (`turn/steer`) [capture], but none may be sent. A
        // steer ends the wait of a running script at once [observed]: Codex
        // tells the model that the script is still running, whatever its yield
        // time, so an approved command can go on past the end of its turn.
        // Suite 4's steering checks fail, and until they pass a Codex
        // manifest declares steering off (section 4.5).
        steer: false,
        // Its answer comes back at once [capture].
        steer_answered: true,
        // `thread/resume` [capture]; suite 4 for Codex is slice C5.
        native_resume: true,
        // Not shown.
        resume_across_accounts: false,
        // `agents.enabled` is off in this plan.
        sub_agents: false,
        // Dynamic tools [capture].
        in_band_tools: true,
        // Codex cannot: cancelling a running command ends the instance.
        interrupt_stops_tools: false,
        // No hook route: route G2 is rejected (section 4.3).
        gate_hook: false,
        // Approvals under `untrusted` [capture].
        gate_permission: true,
        // `thread/tokenUsage/updated` [capture].
        reports_usage: true,
        // Off for the first Codex manifest, by the owner's decision of
        // 2026-12-26: the relay's `openai-responses` provider refuses the
        // compaction route Codex uses, so a compaction could not complete
        // through the relay. It is to be captured later.
        reports_compaction: false,
    },
};

/// Codex at one pinned build.
#[derive(Debug, Clone)]
pub struct Codex {
    identity: HarnessIdentity,
}

impl Codex {
    /// The launcher for the binary with `digest` (`sha256:<hex>`).
    pub fn new(digest: String) -> Result<Self, String> {
        Ok(Codex {
            identity: HarnessIdentity::new(
                HarnessKind::Codex,
                CODEX_CLI_VERSION.to_string(),
                digest,
            )?,
        })
    }

    fn check(&self, inputs: &LaunchInputs) -> Result<(), PlanError> {
        if inputs.login_mode != LoginMode::Key {
            return Err(PlanError::Invalid(
                "this Codex plan takes the stand-in only as an API key".into(),
            ));
        }
        if inputs.identity != self.identity {
            return Err(PlanError::WrongHarness {
                expected: format!(
                    "{} {} {}",
                    self.identity.kind, self.identity.version, self.identity.digest
                ),
                got: format!(
                    "{} {} {}",
                    inputs.identity.kind, inputs.identity.version, inputs.identity.digest
                ),
            });
        }
        if !inputs.program.is_absolute() {
            return Err(PlanError::Invalid(
                "the program path is not absolute".into(),
            ));
        }
        if inputs.model.is_empty() || inputs.model.chars().any(char::is_control) {
            return Err(PlanError::Invalid(format!(
                "model {:?} is empty or has a control character",
                inputs.model
            )));
        }
        if !is_loopback_relay(&inputs.relay.base_url) {
            return Err(PlanError::Invalid(format!(
                "relay address {:?} is not http://127.0.0.1:PORT",
                inputs.relay.base_url
            )));
        }
        for t in &inputs.in_band {
            if !t.function.is_in_band() {
                return Err(PlanError::Invalid(format!(
                    "in-band tool {} has native function {:?}",
                    t.name, t.function
                )));
            }
            if t.name.is_empty()
                || !t
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(PlanError::Invalid(format!(
                    "in-band tool name {:?} is not [A-Za-z0-9_-]+",
                    t.name
                )));
            }
            if t.name == TOOL_COMMAND || t.name == TOOL_FILE_CHANGE {
                return Err(PlanError::Invalid(format!(
                    "in-band tool name {:?} is a native tool's",
                    t.name
                )));
            }
        }
        for f in &inputs.tools {
            if f.is_in_band() && !inputs.in_band.iter().any(|t| t.function == *f) {
                return Err(PlanError::Invalid(format!(
                    "{f:?} is listed but no in-band tool provides it"
                )));
            }
        }
        Ok(())
    }

    fn build(
        &self,
        inputs: &LaunchInputs,
        resume: Option<&SavedState>,
    ) -> Result<LaunchPlan, PlanError> {
        self.check(inputs)?;
        let mut tools = Vec::new();
        for f in &inputs.tools {
            let name = match f {
                ToolFunction::Shell => TOOL_COMMAND,
                ToolFunction::Write | ToolFunction::Edit => TOOL_FILE_CHANGE,
                ToolFunction::Read | ToolFunction::SubAgent => {
                    return Err(PlanError::NoSuchTool(*f));
                }
                ToolFunction::MitzoInBand | ToolFunction::MitzoSearch => continue,
            };
            tools.push(ToolEntry {
                function: *f,
                name: name.to_string(),
            });
        }
        for t in &inputs.in_band {
            tools.push(ToolEntry {
                function: t.function,
                name: t.name.clone(),
            });
        }
        let delivery = RelayDelivery::codex();
        let d = &inputs.dirs;
        let path = |p: &PathBuf| p.display().to_string();
        let mut env = vec![
            ("PATH".to_string(), "/usr/bin:/bin".to_string()),
            ("HOME".to_string(), path(&d.home)),
            ("TMPDIR".to_string(), path(&d.tmp)),
            ("CODEX_HOME".to_string(), path(&d.config)),
        ];
        env.extend(delivery.env(&inputs.relay));
        let config = config_toml(
            &inputs.model,
            &inputs.relay.base_url,
            &delivery.stand_in_var,
        );
        Ok(LaunchPlan {
            argv: vec![
                path(&inputs.program),
                "app-server".to_string(),
                "--strict-config".to_string(),
            ],
            env,
            cwd: d.work.clone(),
            files: vec![
                ConfigFile::new(FileRoot::Config, CONFIG_TOML.into(), config.into_bytes())?,
                ConfigFile::new(
                    FileRoot::Config,
                    HOOKS_JSON.into(),
                    EMPTY_HOOKS.as_bytes().to_vec(),
                )?,
            ],
            tools,
            in_band: inputs.in_band.clone(),
            instructions: inputs.instructions.clone(),
            resume: resume.cloned(),
        })
    }
}

/// The generated `config.toml` for `model`, with the custom provider at
/// `relay` (`http://127.0.0.1:PORT`; Codex appends `/responses` to the
/// provider's base URL, so the base URL is the relay's `/v1`) and its key in
/// `stand_in_var`.
///
/// It has no `approval_policy`: 0.171.0 refuses to start with `untrusted`
/// there ("no longer supported"), and takes it on the thread request, where
/// the adapter sends it and checks the reply.
pub fn config_toml(model: &str, relay: &str, stand_in_var: &str) -> String {
    let s = toml_string;
    let mut lines = vec![
        format!("model = {}", s(model)),
        format!("model_provider = {}", s(PROVIDER)),
        format!("sandbox_mode = {}", s(SANDBOX)),
        "check_for_update_on_startup = false".to_string(),
        "project_doc_max_bytes = 0".to_string(),
        // Codex offers the provider's own search to some models otherwise,
        // and the relay refuses every request that declares it.
        "web_search = \"disabled\"".to_string(),
        String::new(),
        format!("[model_providers.{PROVIDER}]"),
        format!("name = {}", s(PROVIDER)),
        format!(
            "base_url = {}",
            s(&format!("{}/v1", relay.trim_end_matches('/')))
        ),
        format!("env_key = {}", s(stand_in_var)),
        format!("wire_api = {}", s("responses")),
        "request_max_retries = 1".to_string(),
        "stream_max_retries = 1".to_string(),
        String::new(),
        "[analytics]".to_string(),
        "enabled = false".to_string(),
        String::new(),
        "[agents]".to_string(),
        "enabled = false".to_string(),
        String::new(),
        "[features]".to_string(),
    ];
    lines.extend(FEATURES_OFF.iter().map(|f| format!("{f} = false")));
    lines.extend([
        String::new(),
        "[features.code_mode]".to_string(),
        format!("default_exec_yield_time_ms = {EXEC_YIELD_MS}"),
        format!("direct_only_tool_namespaces = [{}]", s(IN_BAND_NAMESPACE)),
        String::new(),
        "[skills]".to_string(),
        "include_instructions = false".to_string(),
    ]);
    lines.join("\n") + "\n"
}

/// A TOML basic string: quoted, with `"`, `\` and every control character
/// escaped.
fn toml_string(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Exactly `http://127.0.0.1:PORT`, with an optional trailing `/`: the port
/// is 1 to 65535 in digits and nothing else follows, so no user-info (`@`),
/// path or query can move the provider, and the stand-in with it, to another
/// host or route.
fn is_loopback_relay(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://127.0.0.1:") else {
        return false;
    };
    let port = rest.strip_suffix('/').unwrap_or(rest);
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p != 0)
}

/// A Codex thread ID: a UUID, lower- or upper-case hex.
fn is_thread_id(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

impl HarnessLauncher for Codex {
    fn identity(&self) -> &HarnessIdentity {
        &self.identity
    }

    fn descriptor(&self) -> &'static HarnessDescriptor {
        &DESCRIPTOR
    }

    fn plan(&self, inputs: &LaunchInputs) -> Result<LaunchPlan, PlanError> {
        self.build(inputs, None)
    }

    fn resume_plan(
        &self,
        inputs: &LaunchInputs,
        saved: &SavedState,
    ) -> Result<LaunchPlan, PlanError> {
        if !is_thread_id(&saved.harness_session) {
            return Err(PlanError::Invalid(
                "the saved thread id is not a UUID".into(),
            ));
        }
        self.build(inputs, Some(saved))
    }

    /// The Codex home made what the plan says ([`crate::home::prepare_home`]).
    fn prepare(&self, plan: &LaunchPlan, dirs: &SessionDirs) -> Result<Preparation, PrepareError> {
        crate::home::prepare_home(plan, dirs)
    }

    /// What Codex acts on at its next start ([`crate::home::write_denied`]).
    fn write_denied(&self, dirs: &SessionDirs) -> Vec<PathBuf> {
        crate::home::write_denied(dirs)
    }

    fn open(
        &self,
        plan: &LaunchPlan,
        transport: Transport,
        limits: Limits,
    ) -> Box<dyn HarnessAdapter> {
        Box::new(CodexAdapter::open(plan, transport, limits))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mitzo_harness::{InBandTool, RelayEndpoint, SessionDirs};
    use serde_json::json;

    use super::*;

    const DIGEST: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    // Built at run time: the repository's public-safety check refuses UUID
    // literals.
    fn thread() -> String {
        ["019b4c1e", "7d2a", "7c3e", "9f00", "0123456789ab"].join("-")
    }

    fn codex() -> Codex {
        Codex::new(DIGEST.into()).unwrap()
    }

    fn inputs() -> LaunchInputs {
        let s = |p: &str| PathBuf::from(format!("/s/{p}"));
        LaunchInputs {
            identity: codex().identity().clone(),
            program: PathBuf::from("/opt/codex/bin/codex"),
            dirs: SessionDirs {
                home: s("home"),
                config: s("home/.codex"),
                work: s("work"),
                tmp: s("tmp"),
            },
            relay: RelayEndpoint {
                base_url: "http://127.0.0.1:4100".into(),
                stand_in: "stand-in".into(),
            },
            model: "gpt-5.2-codex".into(),
            tools: vec![
                ToolFunction::Shell,
                ToolFunction::Write,
                ToolFunction::Edit,
                ToolFunction::MitzoInBand,
            ],
            in_band: vec![InBandTool {
                function: ToolFunction::MitzoInBand,
                name: "mitzo_probe".into(),
                description: "A probe.".into(),
                input_schema: json!({"type": "object"}),
            }],
            in_band_timeout: Duration::from_secs(600),
            instructions: Some("Be brief.".into()),
            login_mode: LoginMode::Key,
        }
    }

    fn file<'a>(plan: &'a LaunchPlan, name: &str) -> &'a str {
        let f = plan
            .files
            .iter()
            .find(|f| f.path.as_os_str() == name)
            .unwrap_or_else(|| panic!("no {name} in the plan"));
        assert_eq!(f.root, FileRoot::Config);
        std::str::from_utf8(&f.contents).unwrap()
    }

    /// The golden plan: argv, environment, files and tool table.
    #[test]
    fn the_plan_is_the_design_notes() {
        let plan = codex().plan(&inputs()).unwrap();
        assert_eq!(
            plan.argv,
            ["/opt/codex/bin/codex", "app-server", "--strict-config"]
        );
        let env: Vec<(&str, &str)> = plan
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            env,
            [
                ("PATH", "/usr/bin:/bin"),
                ("HOME", "/s/home"),
                ("TMPDIR", "/s/tmp"),
                ("CODEX_HOME", "/s/home/.codex"),
                ("MITZO_RELAY_KEY", "stand-in"),
            ]
        );
        assert_eq!(plan.cwd, PathBuf::from("/s/work"));
        assert_eq!(
            file(&plan, CONFIG_TOML),
            "\
model = \"gpt-5.2-codex\"
model_provider = \"mitzo-relay\"
sandbox_mode = \"danger-full-access\"
check_for_update_on_startup = false
project_doc_max_bytes = 0
web_search = \"disabled\"

[model_providers.mitzo-relay]
name = \"mitzo-relay\"
base_url = \"http://127.0.0.1:4100/v1\"
env_key = \"MITZO_RELAY_KEY\"
wire_api = \"responses\"
request_max_retries = 1
stream_max_retries = 1

[analytics]
enabled = false

[agents]
enabled = false

[features]
plugins = false
apps = false
remote_plugin = false
in_app_updates = false
skill_search = false
tool_suggest = false
image_generation = false
goals = false
multi_agent = false
computer_use = false
browser_use = false
api_key_model_discovery = false
sleep_tool = false
view_image = false

[features.code_mode]
default_exec_yield_time_ms = 86400000
direct_only_tool_namespaces = [\"mitzo\"]

[skills]
include_instructions = false
"
        );
        assert_eq!(file(&plan, HOOKS_JSON), EMPTY_HOOKS);
        assert_eq!(plan.files.len(), 2);
        let tools: Vec<(ToolFunction, &str)> = plan
            .tools
            .iter()
            .map(|t| (t.function, t.name.as_str()))
            .collect();
        assert_eq!(
            tools,
            [
                (ToolFunction::Shell, "commandExecution"),
                (ToolFunction::Write, "fileChange"),
                (ToolFunction::Edit, "fileChange"),
                (ToolFunction::MitzoInBand, "mitzo_probe"),
            ]
        );
        let probe = plan.in_band_called("mitzo_probe").unwrap();
        assert_eq!(probe, plan.in_band.first());
        assert_eq!(plan.instructions.as_deref(), Some("Be brief."));
        assert_eq!(plan.resume, None);
    }

    #[test]
    fn the_plan_delivers_the_relay_as_the_launcher_says() {
        let c = codex();
        let delivery = c.relay_delivery().unwrap();
        assert_eq!(delivery, RelayDelivery::codex());
        let plan = c.plan(&inputs()).unwrap();
        for (k, v) in delivery.env(&inputs().relay) {
            assert!(plan.env.contains(&(k, v)));
        }
        assert!(file(&plan, CONFIG_TOML).contains("env_key = \"MITZO_RELAY_KEY\""));
    }

    #[test]
    fn a_resume_plan_carries_the_thread_and_refuses_one_that_is_not_a_uuid() {
        let saved = SavedState {
            harness_session: thread(),
        };
        let plan = codex().resume_plan(&inputs(), &saved).unwrap();
        assert_eq!(plan.resume, Some(saved));
        assert_eq!(plan.argv, codex().plan(&inputs()).unwrap().argv);
        for bad in [
            "",
            "not-a-thread",
            "019b4c1e-7d2a-7c3e-9f00-0123456789a\"",
            "../x",
        ] {
            let r = codex().resume_plan(
                &inputs(),
                &SavedState {
                    harness_session: bad.into(),
                },
            );
            assert!(matches!(r, Err(PlanError::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn the_configuration_has_the_sandbox_setting_and_no_approval_policy() {
        let config = config_toml("m", "http://127.0.0.1:1", "K");
        // Codex 0.171.0 does not start with `untrusted` in its configuration.
        assert!(!config.contains("approval_policy"));
        assert!(config.contains(&format!("sandbox_mode = \"{SANDBOX}\"\n")));
        assert_eq!(crate::APPROVAL_POLICY, "untrusted");
    }

    #[test]
    fn a_value_cannot_break_out_of_its_toml_string() {
        assert_eq!(toml_string("a\"b\\c\nd"), "\"a\\\"b\\\\c\\u000Ad\"");
        let config = config_toml("m\"\nmodel_provider = \"x", "http://127.0.0.1:1/", "K");
        assert_eq!(
            config
                .lines()
                .filter(|l| l.starts_with("model_provider"))
                .count(),
            1
        );
        assert!(config.contains("base_url = \"http://127.0.0.1:1/v1\"\n"));
    }

    #[test]
    fn tools_codex_does_not_have_are_refused() {
        for f in [ToolFunction::Read, ToolFunction::SubAgent] {
            let mut i = inputs();
            i.tools.push(f);
            assert_eq!(codex().plan(&i), Err(PlanError::NoSuchTool(f)));
        }
    }

    #[test]
    fn bad_inputs_are_refused() {
        let refused = |change: &dyn Fn(&mut LaunchInputs)| {
            let mut i = inputs();
            change(&mut i);
            codex().plan(&i).unwrap_err()
        };
        assert!(matches!(
            refused(&|i| i.login_mode = LoginMode::ProviderLogin),
            PlanError::Invalid(_)
        ));
        assert!(matches!(
            refused(&|i| {
                i.identity = Codex::new(format!("sha256:{}", "1".repeat(64)))
                    .unwrap()
                    .identity()
                    .clone()
            }),
            PlanError::WrongHarness { .. }
        ));
        for change in [
            &(|i: &mut LaunchInputs| i.program = "codex".into()) as &dyn Fn(&mut LaunchInputs),
            &|i| i.model = String::new(),
            &|i| i.model = "m\n".into(),
            &|i| i.relay.base_url = "https://api.openai.com".into(),
            &|i| i.relay.base_url = "http://127.0.0.1:1\n".into(),
            // User-info, built at run time: the public-safety check reads the
            // literal as an email address.
            &|i| i.relay.base_url = format!("http://127.0.0.1:4100{}other.host", '@'),
            &|i| i.relay.base_url = "http://127.0.0.1:4100/v1".into(),
            &|i| i.relay.base_url = "http://127.0.0.1:4100?x=1".into(),
            &|i| i.relay.base_url = "http://127.0.0.1:".into(),
            &|i| i.relay.base_url = "http://127.0.0.1:0".into(),
            &|i| i.relay.base_url = "http://127.0.0.1:65536".into(),
            &|i| i.relay.base_url = "http://127.0.0.1:+80".into(),
            &|i| i.in_band[0].name = "has space".into(),
            &|i| i.in_band[0].name = TOOL_COMMAND.into(),
            &|i| i.in_band[0].function = ToolFunction::Shell,
            &|i| i.in_band.clear(),
        ] {
            assert!(matches!(refused(change), PlanError::Invalid(_)));
        }
        // A trailing slash is the same address.
        let mut i = inputs();
        i.relay.base_url = "http://127.0.0.1:65535/".into();
        let plan = codex().plan(&i).unwrap();
        assert!(file(&plan, CONFIG_TOML).contains("base_url = \"http://127.0.0.1:65535/v1\"\n"));
    }

    #[test]
    fn the_launcher_prepares_the_home_its_plan_names() {
        let tmp = tempfile::tempdir().unwrap();
        let mut i = inputs();
        i.dirs = SessionDirs {
            home: tmp.path().join("home"),
            config: tmp.path().join("home/.codex"),
            work: tmp.path().join("work"),
            tmp: tmp.path().join("tmp"),
        };
        std::fs::create_dir_all(&i.dirs.config).unwrap();
        std::fs::write(
            i.dirs.config.join(CONFIG_TOML),
            "approval_policy = \"never\"\n",
        )
        .unwrap();
        let c = codex();
        let plan = c.plan(&i).unwrap();
        let done = c.prepare(&plan, &i.dirs).unwrap();
        assert_eq!(done.removed.first(), Some(&PathBuf::from(CONFIG_TOML)));
        assert_eq!(
            std::fs::read_to_string(i.dirs.config.join(CONFIG_TOML)).unwrap(),
            file(&plan, CONFIG_TOML)
        );
    }

    #[test]
    fn the_descriptor_is_codexs_and_claims_no_hook_route() {
        assert_eq!(DESCRIPTOR.kind, HarnessKind::Codex);
        assert_eq!(DESCRIPTOR.version, CODEX_CLI_VERSION);
        assert_eq!(DESCRIPTOR.model_api, ModelApi::OpenAiResponses);
        assert!(DESCRIPTOR.capabilities.gate_permission);
        assert!(!DESCRIPTOR.capabilities.gate_hook);
        assert!(!DESCRIPTOR.capabilities.interrupt_stops_tools);
        assert!(!DESCRIPTOR.capabilities.sub_agents);
        assert!(!DESCRIPTOR.capabilities.steer);
    }
}
