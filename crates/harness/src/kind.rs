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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessIdentity {
    pub kind: HarnessKind,
    /// The harness's own version string, for example `2.1.322`.
    pub version: String,
    /// The digest of the binary that runs, as `sha256:<64 hex>`.
    pub digest: String,
}

/// The model API a harness speaks to its model provider, through the relay.
/// A stub model in tests answers in this dialect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelApi {
    /// Anthropic Messages (`/v1/messages`).
    AnthropicMessages,
    /// OpenAI Responses (`/v1/responses`).
    OpenAiResponses,
    /// OpenAI Chat Completions (`/v1/chat/completions`).
    OpenAiChat,
}

/// What a harness can do, as far as the kernel relies on it.
///
/// A harness's [`HarnessDescriptor`] says what the pinned build has. A launch
/// manifest says what the session uses. A manifest may turn a capability
/// off; it may not claim one its harness lacks ([`Capabilities::missing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Input written while a turn runs is taken into it or queued, and each
    /// input's identifier comes back in events (kernel-v1 section 3.5).
    pub steer: bool,
    /// A stopped instance can be continued from the harness's saved state.
    pub native_resume: bool,
    /// Mitzo's tools travel in-band on the harness's own channel (section
    /// 4.2), so no tool endpoint is needed.
    pub in_band_tools: bool,
    /// Every tool call is reported to a pre-tool hook before it runs.
    pub gate_hook: bool,
    /// The harness asks the host for permission over its channel.
    pub gate_permission: bool,
}

impl Capabilities {
    /// The capabilities `declared` turns on that `self` (the harness) lacks.
    /// A manifest with any is refused.
    pub fn missing(&self, declared: &Capabilities) -> Vec<&'static str> {
        [
            ("steer", declared.steer, self.steer),
            ("native_resume", declared.native_resume, self.native_resume),
            ("in_band_tools", declared.in_band_tools, self.in_band_tools),
            ("gate_hook", declared.gate_hook, self.gate_hook),
            (
                "gate_permission",
                declared.gate_permission,
                self.gate_permission,
            ),
        ]
        .into_iter()
        .filter(|(_, wanted, have)| *wanted && !*have)
        .map(|(name, ..)| name)
        .collect()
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
            gate_permission: false,
        };
        let off = Capabilities {
            steer: false,
            ..harness
        };
        assert!(harness.missing(&off).is_empty());
        let claims = Capabilities {
            gate_permission: true,
            ..harness
        };
        assert_eq!(harness.missing(&claims), vec!["gate_permission"]);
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
    fn identity_refuses_unknown_fields() {
        let ok = r#"{"kind":"claude-code","version":"2.1.322","digest":"sha256:00"}"#;
        assert!(serde_json::from_str::<HarnessIdentity>(ok).is_ok());
        let extra = r#"{"kind":"codex","version":"1","digest":"d","path":"/x"}"#;
        assert!(serde_json::from_str::<HarnessIdentity>(extra).is_err());
    }
}
