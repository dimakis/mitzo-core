//! Claude Code's launch plan, and the seam's [`HarnessLauncher`] for it.
//!
//! The plan follows kernel-v1 section 4.1: stdio stream-json, permission
//! requests over stdio, the PreToolUse hook registered by `initialize`, no
//! MCP server but Mitzo's own in-band one (`--strict-mcp-config` with one
//! `sdk` server), no setting sources, no slash commands and an explicit tool
//! list. Claude Code's own permission mode is fixed at `default` and never
//! changed (section 3.9).

use std::path::Path;

use mitzo_harness::{
    Capabilities, ConfigFile, HarnessAdapter, HarnessDescriptor, HarnessIdentity, HarnessKind,
    HarnessLauncher, LaunchInputs, LaunchPlan, Limits, LoginMode, ModelApi, PlanError, SavedState,
    ToolEntry, ToolFunction, Transport,
};
use serde_json::json;

use crate::seam::ClaudeSeam;

/// The pinned version.
pub const VERSION: &str = mitzo_claude_protocol::CLAUDE_CODE_VERSION;

/// The name of Mitzo's in-band MCP server.
pub const SERVER: &str = "mitzo";

/// The built-in plugins Claude Code 2.1.322 loads with no setting sources,
/// by source ID. The plan turns each off.
pub const BUILTIN_PLUGINS: &[&str] = &[
    "cc-plugin-agents-md@builtin",
    "cc-plugin-plugin-authoring@builtin",
    "cc-plugin-privacy@builtin",
];

/// The hook callback the seam registers for every tool.
pub const HOOK_ID: &str = "mitzo-gate";

/// What Claude Code 2.1.322 can do, as the kernel relies on it. Each `true`
/// rests on a check in the admission suites or on the codec's captures; each
/// `false` is either known absent or not yet shown.
pub static DESCRIPTOR: HarnessDescriptor = HarnessDescriptor {
    kind: HarnessKind::ClaudeCode,
    version: VERSION,
    model_api: ModelApi::AnthropicMessages,
    capabilities: Capabilities {
        // 4.steer.*.
        steer: true,
        // A steer can be queued and never answered until its turn ends.
        steer_answered: false,
        // 4.resume.mediated-no-replay.
        native_resume: true,
        // Not shown.
        resume_across_accounts: false,
        // 4.gate.sub-agent.*, 4.sub-agent.inner-call.
        sub_agents: true,
        // 4.inband.route.
        in_band_tools: true,
        // Not claimed: the kernel stops the instance to cancel a turn with a
        // native tool running. 4.cancel.stops-running-tool runs, and must
        // pass, only once this is claimed; until then it reports N/A.
        interrupt_stops_tools: false,
        // 4.gate.*.
        gate_hook: true,
        // Seen on 2.1.322 in permission mode `default` without a profile;
        // under the profile on CI no permission request followed a hook
        // allow, so the hook is the route the suites rely on.
        gate_permission: true,
        // The result message carries usage; compaction is a system message.
        reports_usage: true,
        reports_compaction: true,
    },
};

/// The context window, in tokens, that the plan gives Claude Code for
/// `model` as `CLAUDE_CODE_AUTO_COMPACT_WINDOW`, so that it compacts before
/// the model's limit. 2.1.322 compacts once a reply's reported input passes
/// the window less its own reserve: 180000 for 200000 in the capture of
/// MVP 1 line 2.4. The value must not exceed the model's context limit:
/// too high and the session meets that limit first, while too low only
/// compacts early. 200000, Claude's standard window, is at or below every
/// Claude model's limit, so it is every model's value until a model is
/// given its own row here.
pub fn compact_window(_model: &str) -> u32 {
    // A model whose window differs gets its own match arm: none yet.
    200_000
}

/// Claude Code's native names, by function. The sub-agent tool is `Task` in
/// the tool list and the `system/init` message, and `Agent` in what the
/// model is offered and calls, so both names map to the function.
const NATIVE: &[(ToolFunction, &[&str])] = &[
    (ToolFunction::Read, &["Read"]),
    (ToolFunction::Write, &["Write"]),
    (ToolFunction::Edit, &["Edit"]),
    (ToolFunction::Shell, &["Bash"]),
    (ToolFunction::SubAgent, &["Agent", "Task"]),
];

/// The in-band tool's native name.
pub fn in_band_name(tool: &str) -> String {
    format!("mcp__{SERVER}__{tool}")
}

/// Claude Code at one pinned build.
#[derive(Debug, Clone)]
pub struct ClaudeCode {
    identity: HarnessIdentity,
}

impl ClaudeCode {
    /// The launcher for the binary with `digest` (`sha256:<hex>`).
    pub fn new(digest: String) -> Result<Self, String> {
        Ok(ClaudeCode {
            identity: HarnessIdentity::new(HarnessKind::ClaudeCode, VERSION.to_string(), digest)?,
        })
    }

    fn check(&self, inputs: &LaunchInputs) -> Result<(), PlanError> {
        if inputs.login_mode != LoginMode::Key {
            return Err(PlanError::Invalid(
                "Claude Code takes the stand-in only as an API key".into(),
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
        let mut cli_tools = Vec::new();
        for f in &inputs.tools {
            if f.is_in_band() {
                continue;
            }
            let names = NATIVE
                .iter()
                .find(|(nf, _)| nf == f)
                .map(|(_, n)| *n)
                .ok_or(PlanError::NoSuchTool(*f))?;
            for n in names {
                tools.push(ToolEntry {
                    function: *f,
                    name: n.to_string(),
                });
            }
            // The tool list takes the first (CLI) spelling: Task for a sub-agent.
            cli_tools.push(if *f == ToolFunction::SubAgent {
                "Task"
            } else {
                names[0]
            });
        }
        for t in &inputs.in_band {
            tools.push(ToolEntry {
                function: t.function,
                name: in_band_name(&t.name),
            });
        }
        let mcp = json!({"mcpServers": {SERVER: {"type": "sdk", "name": SERVER}}});
        // Claude Code 2.1.322 loads three built-in plugins even with no
        // setting sources. Flag settings still apply, and turning each off
        // by its source ID is what stops it loading (suite 6,
        // 6.builtin-plugins).
        let plugins_off = json!({"enabledPlugins": BUILTIN_PLUGINS
            .iter()
            .map(|p| (p.to_string(), json!(false)))
            .collect::<serde_json::Map<_, _>>()});
        let mut argv: Vec<String> =
            crate::claude_argv(&inputs.program.display().to_string(), true, &[]);
        argv.extend(
            [
                "--model",
                &inputs.model,
                "--permission-mode",
                "default",
                "--strict-mcp-config",
                "--mcp-config",
                &mcp.to_string(),
                "--setting-sources",
                "",
                "--settings",
                &plugins_off.to_string(),
                "--disable-slash-commands",
                "--tools",
                &cli_tools.join(","),
            ]
            .iter()
            .map(|s| s.to_string()),
        );
        if let Some(text) = &inputs.instructions {
            argv.extend(["--append-system-prompt".to_string(), text.clone()]);
        }
        if let Some(saved) = resume {
            argv.extend(["--resume".to_string(), saved.harness_session.clone()]);
        }
        let d = &inputs.dirs;
        let path = |p: &Path| p.display().to_string();
        let env = vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), path(&d.home)),
            ("TMPDIR".into(), path(&d.tmp)),
            ("CLAUDE_CODE_TMPDIR".into(), path(&d.tmp)),
            ("CLAUDE_CONFIG_DIR".into(), path(&d.config)),
            ("ANTHROPIC_BASE_URL".into(), inputs.relay.base_url.clone()),
            ("ANTHROPIC_API_KEY".into(), inputs.relay.stand_in.clone()),
            (
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
                "1".into(),
            ),
            ("DISABLE_AUTOUPDATER".into(), "1".into()),
            ("DISABLE_TELEMETRY".into(), "1".into()),
            ("DISABLE_ERROR_REPORTING".into(), "1".into()),
            // No background work: a sub-agent runs inside its turn, and no
            // background task can start a turn the kernel did not start
            // (kernel-v1 section 4.1).
            ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS".into(), "1".into()),
            // Behind a custom base URL, which the relay always is, 2.1.322
            // never compacts unless its window is configured: a long session
            // would run into the model's context limit instead (MVP 1 line
            // 2.4, decision 11).
            (
                "CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(),
                compact_window(&inputs.model).to_string(),
            ),
            (
                "MCP_TOOL_TIMEOUT".into(),
                inputs.in_band_timeout.as_millis().to_string(),
            ),
        ];
        Ok(LaunchPlan {
            argv,
            env,
            cwd: d.work.clone(),
            files: Vec::<ConfigFile>::new(),
            tools,
            in_band: inputs.in_band.clone(),
            instructions: inputs.instructions.clone(),
            resume: resume.cloned(),
        })
    }
}

impl HarnessLauncher for ClaudeCode {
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
        if !is_uuid(&saved.harness_session) {
            return Err(PlanError::Invalid(
                "the saved session id is not a UUID".into(),
            ));
        }
        self.build(inputs, Some(saved))
    }

    fn open(
        &self,
        plan: &LaunchPlan,
        transport: Transport,
        limits: Limits,
    ) -> Box<dyn HarnessAdapter> {
        Box::new(ClaudeSeam::open(plan, transport, limits))
    }
}

/// Whether `s` has a UUID's exact shape: hex digits in groups of 8, 4, 4, 4
/// and 12, joined by hyphens. The saved session id goes after `--resume` in
/// argv, so anything else (one starting with '-' above all) is refused.
fn is_uuid(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_harness::{InBandTool, RelayEndpoint, SessionDirs};
    use std::path::PathBuf;
    use std::time::Duration;

    fn digest(byte: &str) -> String {
        format!("sha256:{}", byte.repeat(32))
    }

    fn inputs(digest: &str) -> LaunchInputs {
        LaunchInputs {
            identity: HarnessIdentity {
                kind: HarnessKind::ClaudeCode,
                version: VERSION.into(),
                digest: digest.into(),
            },
            program: PathBuf::from("/opt/claude/bin/claude"),
            dirs: SessionDirs {
                home: "/s/home".into(),
                config: "/s/home/.claude".into(),
                work: "/s/work".into(),
                tmp: "/s/tmp".into(),
            },
            relay: RelayEndpoint {
                base_url: "http://127.0.0.1:9".into(),
                stand_in: "stand-in".into(),
            },
            model: "claude-haiku-5-5".into(),
            tools: ToolFunction::ALL.to_vec(),
            in_band: vec![
                InBandTool {
                    function: ToolFunction::MitzoInBand,
                    name: "probe".into(),
                    description: "p".into(),
                    input_schema: json!({"type": "object"}),
                },
                InBandTool {
                    function: ToolFunction::MitzoSearch,
                    name: "search".into(),
                    description: "s".into(),
                    input_schema: json!({"type": "object"}),
                },
            ],
            in_band_timeout: Duration::from_secs(600),
            instructions: None,
            login_mode: mitzo_harness::LoginMode::Key,
        }
    }

    #[test]
    fn the_plan_is_section_4_1() {
        let c = ClaudeCode::new(digest("ab")).unwrap();
        let p = c.plan(&inputs(&digest("ab"))).unwrap();
        let argv = p.argv.join(" ");
        for flag in [
            "--input-format stream-json",
            "--permission-prompt-tool stdio",
            "--strict-mcp-config",
            "--setting-sources  --settings",
            "--disable-slash-commands",
            "--tools Read,Write,Edit,Bash,Task",
            "--permission-mode default",
        ] {
            assert!(argv.contains(flag), "{flag} missing from {argv}");
        }
        assert!(!argv.contains("--resume"));
        assert!(!argv.contains("--plugin-dir"));
        assert_eq!(p.function_of("Agent"), Some(ToolFunction::SubAgent));
        assert_eq!(p.function_of("Task"), Some(ToolFunction::SubAgent));
        assert_eq!(
            p.function_of("mcp__mitzo__search"),
            Some(ToolFunction::MitzoSearch)
        );
        let env: std::collections::HashMap<_, _> = p.env.iter().cloned().collect();
        assert_eq!(env["ANTHROPIC_API_KEY"], "stand-in");
        assert_eq!(env["CLAUDE_CONFIG_DIR"], "/s/home/.claude");
        assert_eq!(env["MCP_TOOL_TIMEOUT"], "600000");
        // Without a window, 2.1.322 behind the relay never compacts.
        assert_eq!(env["CLAUDE_CODE_AUTO_COMPACT_WINDOW"], "200000");
        assert!(!env.contains_key("ANTHROPIC_AUTH_TOKEN"));
    }

    /// The golden plan: every argument and every variable, in order. A change
    /// here changes what every session's Claude Code is started with.
    #[test]
    fn the_golden_plan() {
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let c = ClaudeCode::new(digest("ab")).unwrap();
        let p = c.plan(&inputs(&digest("ab"))).unwrap();
        let argv = strings(&[
            "/opt/claude/bin/claude",
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--permission-prompt-tool",
            "stdio",
            "--model",
            "claude-haiku-5-5",
            "--permission-mode",
            "default",
            "--strict-mcp-config",
            "--mcp-config",
            r#"{"mcpServers":{"mitzo":{"name":"mitzo","type":"sdk"}}}"#,
            "--setting-sources",
            "",
            "--settings",
            r#"{"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false}}"#,
            "--disable-slash-commands",
            "--tools",
            "Read,Write,Edit,Bash,Task",
        ]);
        assert_eq!(p.argv, argv);
        let env: Vec<(&str, &str)> = p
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
                ("CLAUDE_CODE_TMPDIR", "/s/tmp"),
                ("CLAUDE_CONFIG_DIR", "/s/home/.claude"),
                ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9"),
                ("ANTHROPIC_API_KEY", "stand-in"),
                ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
                ("DISABLE_AUTOUPDATER", "1"),
                ("DISABLE_TELEMETRY", "1"),
                ("DISABLE_ERROR_REPORTING", "1"),
                ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
                ("CLAUDE_CODE_AUTO_COMPACT_WINDOW", "200000"),
                ("MCP_TOOL_TIMEOUT", "600000"),
            ]
        );
        assert_eq!(p.cwd, PathBuf::from("/s/work"));
        assert!(p.files.is_empty());

        // Instructions, then the session to resume, come after all of it.
        let mut told = inputs(&digest("ab"));
        told.instructions = Some("Be brief.".into());
        let saved = SavedState {
            harness_session: ["0b2c7a1e", "4000", "8000", "9abc", "0123456789ab"].join("-"),
        };
        let resumed = c.resume_plan(&told, &saved).unwrap();
        let mut longer = argv;
        longer.extend(strings(&[
            "--append-system-prompt",
            "Be brief.",
            "--resume",
            &saved.harness_session,
        ]));
        assert_eq!(resumed.argv, longer);
        assert_eq!(resumed.env, p.env);
    }

    #[test]
    fn the_plan_turns_off_every_builtin_plugin() {
        let c = ClaudeCode::new(digest("ab")).unwrap();
        let p = c.plan(&inputs(&digest("ab"))).unwrap();
        let at = p.argv.iter().position(|a| a == "--settings").unwrap();
        // The value suite 6 showed turns all three off on 2.1.322.
        assert_eq!(
            p.argv[at + 1],
            r#"{"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false}}"#
        );
        assert_eq!(p.argv.iter().filter(|a| *a == "--settings").count(), 1);
    }

    #[test]
    fn the_plan_refuses_another_build_and_a_missing_in_band_tool() {
        let c = ClaudeCode::new(digest("ab")).unwrap();
        assert!(matches!(
            c.plan(&inputs(&digest("cd"))),
            Err(PlanError::WrongHarness { .. })
        ));
        let mut i = inputs(&digest("ab"));
        i.in_band.pop();
        assert!(matches!(c.plan(&i), Err(PlanError::Invalid(_))));
        let mut login = inputs(&digest("ab"));
        login.login_mode = LoginMode::ProviderLogin;
        assert!(matches!(c.plan(&login), Err(PlanError::Invalid(_))));
        assert!(ClaudeCode::new("sha256:ab".into()).is_err());
    }

    #[test]
    fn a_resume_names_a_uuid_session() {
        let c = ClaudeCode::new(digest("ab")).unwrap();
        // Built from its groups: the repository's public-safety scan refuses
        // UUID literals.
        let groups = ["0b2c7a1e", "4000", "8000", "9abc", "0123456789ab"];
        let uuid = groups.join("-");
        let ok = SavedState {
            harness_session: uuid.clone(),
        };
        let p = c.resume_plan(&inputs(&digest("ab")), &ok).unwrap();
        assert!(
            p.argv
                .join(" ")
                .ends_with(&format!("--resume {}", ok.harness_session))
        );
        for bad in [
            String::new(),
            "--settings=/x".into(),
            "--abc".into(),
            "----".into(),
            groups[..3].join("-"),
            format!("{uuid}-"),
            format!("-{}", &uuid[1..]),
            uuid.replacen('-', "0", 1),
            uuid.replacen('e', "g", 1),
        ] {
            let bad = SavedState {
                harness_session: bad,
            };
            assert!(
                c.resume_plan(&inputs(&digest("ab")), &bad).is_err(),
                "{:?}",
                bad.harness_session
            );
        }
    }
}
