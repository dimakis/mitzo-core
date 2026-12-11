//! Which harness, what it can do, and what it speaks.

use serde::{Deserialize, Serialize};

/// A kind of harness. The launch manifest names one (kernel-v1 section 4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessKind {
    /// Claude Code, over its stdio stream-json protocol.
    ClaudeCode,
    /// Codex.
    Codex,
}

impl HarnessKind {
    /// The manifest spelling: `claude-code` or `codex`.
    pub fn as_str(self) -> &'static str {
        match self {
            HarnessKind::ClaudeCode => "claude-code",
            HarnessKind::Codex => "codex",
        }
    }
}

impl std::fmt::Display for HarnessKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The manifest's `harness {kind, version, digest}`: one pinned build.
/// Deserializing applies [`HarnessIdentity::validate`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawIdentity")]
pub struct HarnessIdentity {
    pub kind: HarnessKind,
    /// The harness's own version string, for example `2.1.322`.
    pub version: String,
    /// The digest of the binary that runs, as `sha256:<64 lower-case hex>`.
    pub digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdentity {
    kind: HarnessKind,
    version: String,
    digest: String,
}

impl TryFrom<RawIdentity> for HarnessIdentity {
    type Error = String;

    fn try_from(r: RawIdentity) -> Result<Self, String> {
        HarnessIdentity::new(r.kind, r.version, r.digest)
    }
}

impl HarnessIdentity {
    /// An identity that passes [`HarnessIdentity::validate`].
    pub fn new(kind: HarnessKind, version: String, digest: String) -> Result<Self, String> {
        let id = HarnessIdentity {
            kind,
            version,
            digest,
        };
        id.validate()?;
        Ok(id)
    }

    /// The version is 1 to 64 characters of `[0-9A-Za-z.+-]`, and the
    /// digest is `sha256:` and 64 lower-case hex digits.
    pub fn validate(&self) -> Result<(), String> {
        let v = &self.version;
        if v.is_empty()
            || v.len() > 64
            || !v
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '-'))
        {
            return Err(format!(
                "harness version {v:?} is not [0-9A-Za-z.+-]{{1,64}}"
            ));
        }
        match self.digest.strip_prefix("sha256:") {
            Some(hex)
                if hex.len() == 64
                    && hex
                        .chars()
                        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) =>
            {
                Ok(())
            }
            _ => Err(format!(
                "harness digest {:?} is not sha256:<64 lower-case hex>",
                self.digest
            )),
        }
    }
}

/// The model API a harness speaks to its model provider, through the relay.
/// A stub model in tests answers in this dialect. The spellings are one
/// closed set, shared with the relay's provider names and compared by
/// equality: `anthropic-messages`, `openai-responses`, `openai-chat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelApi {
    /// Anthropic Messages (`/v1/messages`).
    #[serde(rename = "anthropic-messages")]
    AnthropicMessages,
    /// OpenAI Responses (`/v1/responses`).
    #[serde(rename = "openai-responses")]
    OpenAiResponses,
    /// OpenAI Chat Completions (`/v1/chat/completions`).
    #[serde(rename = "openai-chat")]
    OpenAiChat,
}

impl ModelApi {
    /// The closed spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            ModelApi::AnthropicMessages => "anthropic-messages",
            ModelApi::OpenAiResponses => "openai-responses",
            ModelApi::OpenAiChat => "openai-chat",
        }
    }
}

/// What a harness can do, as far as the kernel relies on it: one closed
/// list (the harness design's section 3.3).
///
/// A harness's [`HarnessDescriptor`] says what the pinned build has. A launch
/// manifest states every capability on or off. It may turn one off; it may
/// not claim one its harness lacks, and it must claim at least one gate
/// route ([`Capabilities::refusals`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Input written while a turn runs is taken into it or queued, and each
    /// input's identifier comes back in events (kernel-v1 section 3.5).
    pub steer: bool,
    /// Every steer gets exactly one answer: taken or refused.
    pub steer_answered: bool,
    /// A stopped instance can be continued from the harness's saved state.
    pub native_resume: bool,
    /// Saved state can be continued under another account.
    pub resume_across_accounts: bool,
    /// The harness can start sub-agents.
    pub sub_agents: bool,
    /// Mitzo's tools travel in-band on the harness's own channel (section
    /// 4.2), so no tool endpoint is needed.
    pub in_band_tools: bool,
    /// An interrupt stops a native tool that is already running. Where it
    /// does not, cancelling a turn with a native operation in flight stops
    /// the instance.
    pub interrupt_stops_tools: bool,
    /// Every tool call is reported to a pre-tool hook before it runs.
    pub gate_hook: bool,
    /// The harness asks the host for permission over its channel.
    pub gate_permission: bool,
    /// The harness reports usage (display only).
    pub reports_usage: bool,
    /// The harness reports compaction (display only).
    pub reports_compaction: bool,
}

impl Capabilities {
    /// Every capability by name. The destructuring has no `..`, so a field
    /// added to the struct fails to compile until it is listed here, and the
    /// manifest check can never miss one.
    fn named(&self) -> [(&'static str, bool); 11] {
        let Capabilities {
            steer,
            steer_answered,
            native_resume,
            resume_across_accounts,
            sub_agents,
            in_band_tools,
            interrupt_stops_tools,
            gate_hook,
            gate_permission,
            reports_usage,
            reports_compaction,
        } = *self;
        [
            ("steer", steer),
            ("steer_answered", steer_answered),
            ("native_resume", native_resume),
            ("resume_across_accounts", resume_across_accounts),
            ("sub_agents", sub_agents),
            ("in_band_tools", in_band_tools),
            ("interrupt_stops_tools", interrupt_stops_tools),
            ("gate_hook", gate_hook),
            ("gate_permission", gate_permission),
            ("reports_usage", reports_usage),
            ("reports_compaction", reports_compaction),
        ]
    }

    /// The capabilities `declared` turns on that `self` (the harness) lacks.
    pub fn missing(&self, declared: &Capabilities) -> Vec<&'static str> {
        self.named()
            .into_iter()
            .zip(declared.named())
            .filter(|((_, have), (_, wanted))| *wanted && !*have)
            .map(|((name, _), _)| name)
            .collect()
    }

    /// Why a manifest declaring `declared` for this harness is refused:
    /// each capability it claims that the harness lacks, and no gate route.
    /// Empty when it is acceptable.
    pub fn refusals(&self, declared: &Capabilities) -> Vec<String> {
        let mut r: Vec<String> = self
            .missing(declared)
            .into_iter()
            .map(|n| format!("claims {n}, which the harness lacks"))
            .collect();
        if !declared.gate_hook && !declared.gate_permission {
            r.push("claims no gate route".into());
        }
        r
    }
}

/// What is fixed for one harness kind and pinned version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HarnessDescriptor {
    pub kind: HarnessKind,
    /// The pinned version this descriptor describes.
    pub version: &'static str,
    pub model_api: ModelApi,
    pub capabilities: Capabilities,
}

/// A tool by what it does, not by a harness's name for it. The launch
/// manifest's tool list and the kernel's tool table are keyed by function
/// (kernel-v1 sections 3.11 and 4.6); each launch plan maps a function to the
/// harness's native name ([`crate::ToolEntry`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolFunction {
    /// Read a file, or a range of it.
    Read,
    /// Write a whole file.
    Write,
    /// Edit part of a file.
    Edit,
    /// A foreground shell command.
    Shell,
    /// Start a sub-agent.
    SubAgent,
    /// One of Mitzo's own tools, carried in-band and executed by the kernel.
    MitzoInBand,
    /// Mitzo's read-only search (decision V8), also in-band.
    MitzoSearch,
}

impl ToolFunction {
    /// Every function, in a fixed order.
    pub const ALL: [ToolFunction; 7] = [
        ToolFunction::Read,
        ToolFunction::Write,
        ToolFunction::Edit,
        ToolFunction::Shell,
        ToolFunction::SubAgent,
        ToolFunction::MitzoInBand,
        ToolFunction::MitzoSearch,
    ];

    /// Whether the kernel, not the harness, executes it.
    pub fn is_in_band(self) -> bool {
        matches!(self, ToolFunction::MitzoInBand | ToolFunction::MitzoSearch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_use_the_manifest_spelling() {
        assert_eq!(
            serde_json::to_string(&HarnessKind::ClaudeCode).unwrap(),
            r#""claude-code""#
        );
        assert_eq!(
            serde_json::from_str::<HarnessKind>(r#""codex""#).unwrap(),
            HarnessKind::Codex
        );
        assert_eq!(HarnessKind::ClaudeCode.to_string(), "claude-code");
    }

    #[test]
    fn a_manifest_may_turn_a_capability_off_but_not_claim_a_missing_one() {
        let harness = Capabilities {
            steer: true,
            native_resume: true,
            in_band_tools: true,
            gate_hook: true,
            reports_usage: true,
            ..Capabilities::default()
        };
        let off = Capabilities {
            steer: false,
            ..harness
        };
        assert!(harness.missing(&off).is_empty());
        assert!(harness.refusals(&off).is_empty());
        let claims = Capabilities {
            gate_permission: true,
            interrupt_stops_tools: true,
            ..harness
        };
        assert_eq!(
            harness.missing(&claims),
            vec!["interrupt_stops_tools", "gate_permission"]
        );
        assert_eq!(harness.refusals(&claims).len(), 2);
    }

    #[test]
    fn a_manifest_must_claim_a_gate_route() {
        let harness = Capabilities {
            gate_hook: true,
            gate_permission: true,
            ..Capabilities::default()
        };
        assert_eq!(
            harness.refusals(&Capabilities::default()),
            vec!["claims no gate route".to_string()]
        );
    }

    #[test]
    fn model_apis_use_the_closed_spellings() {
        for api in [
            ModelApi::AnthropicMessages,
            ModelApi::OpenAiResponses,
            ModelApi::OpenAiChat,
        ] {
            assert_eq!(
                serde_json::to_string(&api).unwrap(),
                format!("\"{}\"", api.as_str())
            );
        }
        assert_eq!(ModelApi::AnthropicMessages.as_str(), "anthropic-messages");
    }

    #[test]
    fn only_mitzo_tools_are_in_band() {
        let in_band: Vec<_> = ToolFunction::ALL
            .into_iter()
            .filter(|f| f.is_in_band())
            .collect();
        assert_eq!(
            in_band,
            [ToolFunction::MitzoInBand, ToolFunction::MitzoSearch]
        );
    }

    #[test]
    fn identity_refuses_unknown_fields_and_bad_values() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let ok = format!(r#"{{"kind":"claude-code","version":"2.1.322","digest":"{digest}"}}"#);
        let id = serde_json::from_str::<HarnessIdentity>(&ok).unwrap();
        assert_eq!(id.digest, digest);
        let extra = format!(r#"{{"kind":"codex","version":"1","digest":"{digest}","path":"x"}}"#);
        assert!(serde_json::from_str::<HarnessIdentity>(&extra).is_err());
        for (version, digest) in [
            ("2.1.322", "sha256:00".to_string()),
            ("2.1.322", format!("sha256:{}", "AB".repeat(32))),
            ("2.1.322", format!("md5:{}", "ab".repeat(32))),
            ("", digest.clone()),
            ("1 2", digest.clone()),
        ] {
            let bad =
                format!(r#"{{"kind":"claude-code","version":"{version}","digest":"{digest}"}}"#);
            assert!(
                serde_json::from_str::<HarnessIdentity>(&bad).is_err(),
                "{bad}"
            );
            assert!(HarnessIdentity::new(HarnessKind::ClaudeCode, version.into(), digest).is_err());
        }
    }
}
