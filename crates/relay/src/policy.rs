//! The request allowlists. See the crate policy, sections 3 and 3a.
//!
//! Everything here is default deny: a request is forwarded only if every
//! method, path, header, top-level field, tool type, content-block type and
//! content-source type it uses is on a list. Nothing is matched against a
//! list of known-bad names, so a provider feature added later is refused
//! until a session enables it.

pub use crate::provider::Provider;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// Longest query string passed through.
pub const MAX_QUERY_LEN: usize = 256;
/// Longest model identifier in `GET /v1/models/{id}`.
pub const MAX_MODEL_ID_LEN: usize = 128;

/// An allowlisted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// `POST /v1/messages`
    Messages,
    /// `POST /v1/messages/count_tokens`
    CountTokens,
    /// `GET /v1/models`
    ModelsList,
    /// `GET /v1/models/{id}`
    ModelGet,
    /// OpenAI `POST /v1/chat/completions`
    ChatCompletions,
    /// OpenAI `POST /v1/responses`
    Responses,
}

impl Route {
    /// The route as logged. Never contains agent-supplied text.
    pub fn label(self) -> &'static str {
        match self {
            Route::Messages => "/v1/messages",
            Route::CountTokens => "/v1/messages/count_tokens",
            Route::ModelsList => "/v1/models",
            Route::ModelGet => "/v1/models/{id}",
            Route::ChatCompletions => "/v1/chat/completions",
            Route::Responses => "/v1/responses",
        }
    }

    /// Whether the request carries a message body the body policy inspects.
    pub fn has_message_body(self) -> bool {
        matches!(
            self,
            Route::Messages | Route::CountTokens | Route::ChatCompletions | Route::Responses
        )
    }
}

/// Top-level fields of a message or token-count request allowed by default.
/// None of them makes the provider reach a network destination.
pub const DEFAULT_FIELDS: &[&str] = &[
    "model",
    "messages",
    "max_tokens",
    "system",
    "metadata",
    "stop_sequences",
    "stream",
    "temperature",
    "top_k",
    "top_p",
    "thinking",
    "tools",
    "tool_choice",
    "cache_control",
    "output_config",
    "service_tier",
    "speed",
    "inference_geo",
];

/// Content-block types allowed by default, wherever blocks appear: message
/// content, the system prompt, tool results and document content.
pub const DEFAULT_BLOCK_TYPES: &[&str] = &[
    "text",
    "image",
    "document",
    "tool_use",
    "tool_result",
    "thinking",
    "redacted_thinking",
    "search_result",
];

/// Content-source types allowed by default: inline data only. `url` (the
/// provider fetches it) and `file` (a stored provider file) are not.
pub const DEFAULT_SOURCE_TYPES: &[&str] = &["base64", "text", "content"];

/// Request headers the agent may send that are forwarded, allowed by default.
/// Every other header is refused unless the session's profile lists it, or the
/// relay consumes it itself ([`CONSUMED_HEADERS`]). In particular, other
/// `anthropic-` headers (for example the workspace and user-profile
/// selectors) change who is billed or where the request runs.
pub const DEFAULT_HEADERS: &[&str] = &[
    "accept",
    "anthropic-beta",
    "anthropic-version",
    "content-type",
    "user-agent",
];

/// Request headers the relay accepts from the agent but never forwards: it
/// checks the agent's authentication, frames the request itself and drops
/// cookies, proxy credentials and forwarding metadata. `anthropic-beta` is
/// not here: it is checked against the policy and sent again, merged.
pub const CONSUMED_HEADERS: &[&str] = &[
    "host",
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "cookie",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "expect",
    "accept-encoding",
    "forwarded",
    "via",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
];

/// What one session may send in a request. Built per session by the kernel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestPolicy {
    /// The provider whose API this policy reads. Its routes, body rules and
    /// default lists apply; the lists below only add to them.
    pub provider: Provider,
    /// Model identifiers the session may use. Must not be empty; for
    /// [`Provider::OpenAiChat`] and [`Provider::OpenAiResponses`], exactly
    /// one.
    pub models: Vec<String>,
    /// `anthropic-beta` values the agent may send. Default: none.
    pub betas: Vec<String>,
    /// Tool `type` values allowed besides user-defined tools (no `type`, or
    /// `custom`). Default: none, so every server tool, Anthropic-schema
    /// client tool, toolset and MCP toolset is refused.
    pub tool_types: Vec<String>,
    /// Top-level request fields allowed in addition to [`DEFAULT_FIELDS`].
    pub extra_fields: Vec<String>,
    /// Content-block types allowed in addition to [`DEFAULT_BLOCK_TYPES`].
    pub extra_block_types: Vec<String>,
    /// Content-source types allowed in addition to [`DEFAULT_SOURCE_TYPES`].
    pub extra_source_types: Vec<String>,
    /// Request headers (lower-case names) forwarded in addition to
    /// [`DEFAULT_HEADERS`].
    pub extra_headers: Vec<String>,
    /// Whether a tool result in a message may consist of `tool_reference`
    /// blocks, each naming a client tool the same request defines. Default:
    /// no. It allows that place and that shape only, which is why it is not
    /// an entry in `extra_block_types`.
    pub tool_references: bool,
}

impl RequestPolicy {
    /// The default-deny Anthropic policy for these models.
    pub fn new(models: &[&str]) -> Self {
        Self::for_provider(Provider::AnthropicMessages, models)
    }

    /// The default-deny policy of `provider` for these models.
    pub fn for_provider(provider: Provider, models: &[&str]) -> Self {
        RequestPolicy {
            provider,
            models: models.iter().map(|m| m.to_string()).collect(),
            betas: Vec::new(),
            tool_types: Vec::new(),
            extra_fields: Vec::new(),
            extra_block_types: Vec::new(),
            extra_source_types: Vec::new(),
            extra_headers: Vec::new(),
            tool_references: false,
        }
    }

    pub(crate) fn field_ok(&self, f: &str) -> bool {
        self.provider.default_fields().contains(&f) || self.extra_fields.iter().any(|x| x == f)
    }

    pub(crate) fn block_ok(&self, t: &str) -> bool {
        self.provider.default_block_types().contains(&t)
            || self.extra_block_types.iter().any(|x| x == t)
    }

    pub(crate) fn source_ok(&self, t: &str) -> bool {
        self.provider.default_source_types().contains(&t)
            || self.extra_source_types.iter().any(|x| x == t)
    }

    /// A tool the client runs (no `type`, `custom`, or the provider's
    /// client-run types) or one the session enabled by its exact type.
    pub(crate) fn tool_ok(&self, t: Option<&str>) -> bool {
        match t {
            None | Some("custom") => true,
            Some(t) => {
                self.provider.client_tool_types().contains(&t)
                    || self.tool_types.iter().any(|x| x == t)
            }
        }
    }

    /// Whether the agent may send a request header (lower-case name): the
    /// relay consumes it, or the policy forwards it. Default deny.
    pub fn header_ok(&self, name: &str) -> bool {
        CONSUMED_HEADERS.contains(&name)
            || self.provider.default_headers().contains(&name)
            || self.extra_headers.iter().any(|x| x == name)
    }

    /// Whether every comma-separated `anthropic-beta` value is allowed.
    #[cfg(test)]
    pub(crate) fn betas_ok<'a>(&self, values: impl Iterator<Item = &'a str>) -> bool {
        self.first_unlisted_beta(values).is_none()
    }

    /// The first comma-separated `anthropic-beta` value not on the list.
    pub(crate) fn first_unlisted_beta<'a>(
        &self,
        values: impl Iterator<Item = &'a str>,
    ) -> Option<&'a str> {
        values
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .find(|b| !self.betas.iter().any(|x| x == b))
    }
}

/// One named part of a harness profile: additions to the default-deny
/// policy that a particular feature of one harness version was seen to need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Widening {
    pub name: &'static str,
    pub betas: &'static [&'static str],
    pub tool_types: &'static [&'static str],
    pub fields: &'static [&'static str],
    pub block_types: &'static [&'static str],
    pub source_types: &'static [&'static str],
    /// Request headers forwarded, beyond [`DEFAULT_HEADERS`].
    pub headers: &'static [&'static str],
    /// Sets [`RequestPolicy::tool_references`].
    pub tool_references: bool,
}

impl Widening {
    const EMPTY: Widening = Widening {
        name: "",
        betas: &[],
        tool_types: &[],
        fields: &[],
        block_types: &[],
        source_types: &[],
        headers: &[],
        tool_references: false,
    };
}

/// A named, versioned harness profile: the union of its parts, recorded from
/// what one harness version actually sends. A session enables exactly one
/// profile for the harness it runs, and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: &'static str,
    /// The provider whose requests the profile was recorded from. A relay
    /// for another provider refuses the profile.
    pub provider: Provider,
    pub parts: &'static [&'static Widening],
}

/// Claude Code 2.1.322, base: a plain turn, a `Bash` tool call, a resumed
/// session and `/compact`, under API-key and bearer-token logins.
pub const CLAUDE_CODE_2_1_322_BASE: Widening = Widening {
    name: "claude-code-2.1.322/base",
    betas: &[
        "advanced-tool-use-2025-11-20",
        "claude-code-20250219",
        "context-management-2025-06-27",
        "effort-2025-11-24",
        "interleaved-thinking-2025-05-14",
        "mid-conversation-tool-changes-2026-07-01",
        "per-turn-control-2026-07-01",
        "thinking-token-count-2026-05-13",
    ],
    fields: &["context_management"],
    headers: &[
        "anthropic-dangerous-direct-browser-access",
        "x-app",
        "x-claude-code-session-id",
        "x-stainless-arch",
        "x-stainless-lang",
        "x-stainless-os",
        "x-stainless-package-version",
        "x-stainless-retry-count",
        "x-stainless-runtime",
        "x-stainless-runtime-version",
        "x-stainless-timeout",
    ],
    ..Widening::EMPTY
};

/// Claude Code 2.1.322, Agent SDK launch: the stream-json control protocol
/// (`--input-format stream-json --output-format stream-json`), with a tool
/// call approved through `can_use_tool`, under both logins. Adds one beta.
pub const CLAUDE_CODE_2_1_322_SDK: Widening = Widening {
    name: "claude-code-2.1.322/sdk",
    betas: &["thinking-display-updates-2026-08-18"],
    ..Widening::EMPTY
};

/// Claude Code 2.1.322, a turn that starts a subagent: its requests name the
/// subagent in one more header.
pub const CLAUDE_CODE_2_1_322_SUBAGENT: Widening = Widening {
    name: "claude-code-2.1.322/subagent",
    headers: &["x-claude-code-agent-id"],
    ..Widening::EMPTY
};

/// Claude Code 2.1.322, compacting with an Opus or Sonnet main model, by
/// `/compact` or automatically: the request for the summary carries one more
/// beta. With Haiku it does not. The beta lets a refused request's response
/// carry a one-time credit for a retry on another model. It selects neither:
/// presenting the credit needs the `fallback_credit_token` field, and the
/// retry another model, and the relay refuses both.
pub const CLAUDE_CODE_2_1_322_COMPACT: Widening = Widening {
    name: "claude-code-2.1.322/compact",
    betas: &["fallback-credit-2026-06-01"],
    ..Widening::EMPTY
};

/// Claude Code 2.1.322, loading a tool on demand: its own `ToolSearch` tool,
/// which it runs itself, answers with one `tool_reference` block for each
/// tool found, and the request then defines those tools. The provider's
/// tool-search tools are server tools, and stay refused.
pub const CLAUDE_CODE_2_1_322_TOOL_SEARCH: Widening = Widening {
    name: "claude-code-2.1.322/tool-search",
    tool_references: true,
    ..Widening::EMPTY
};

/// Claude Code 2.1.322 as captured by `tests/claude_code_capture.rs` against
/// a stub; the captured shape is recorded in
/// `tests/fixtures/claude-code-2.1.322.json` and checked on every test run.
/// Each part names the scenario that needed it. These scenarios needed
/// nothing beyond the base part: an Opus or Sonnet main model with a `Bash`
/// call (no side call to another model was seen); reading a local PNG (an
/// `image` block with a `base64` source, allowed by default). Automatic
/// compaction needs a launch setting the capture does not use; the admission
/// suites' `5.compaction` shows it passing this profile.
pub const CLAUDE_CODE_2_1_322: Profile = Profile {
    name: "claude-code-2.1.322",
    provider: Provider::AnthropicMessages,
    parts: &[
        &CLAUDE_CODE_2_1_322_BASE,
        &CLAUDE_CODE_2_1_322_SDK,
        &CLAUDE_CODE_2_1_322_SUBAGENT,
        &CLAUDE_CODE_2_1_322_COMPACT,
        &CLAUDE_CODE_2_1_322_TOOL_SEARCH,
    ],
};

/// Codex 0.171.0 with an API key on a custom provider (wire API
/// `responses`) and the launch plan's features off: a plain turn, a
/// reasoning item carried into the next turn, an approved command, an
/// approved `apply_patch`, a dynamic tool, and the same with
/// `features.code_mode` and `features.code_mode_only` on (no difference was
/// seen: without them 0.171.0 already declares its tools in a developer
/// item, its code-mode `exec` tool among them).
///
/// - `client_metadata` (Codex's session, thread, turn and window
///   identifiers) and `prompt_cache_key` (the thread's identifier), the two
///   recorded fields not in [`crate::provider::RESPONSES_FIELDS`];
/// - `additional_tools`, the input item in which Codex declares its tools
///   (a developer-role item holding `namespace` tools, so no top-level
///   `tools` field was sent);
/// - Codex's own headers: `originator`, `session-id`, `thread-id`,
///   `x-client-request-id`, `x-codex-beta-features` (sent as
///   `remote_compaction_v2`), `x-codex-turn-metadata`, `x-codex-window-id`
///   and `x-openai-internal-codex-responses-lite` (sent as `true`). What the
///   provider does with these headers is not verified.
pub const CODEX_0_171_0_BASE: Widening = Widening {
    name: "codex-0.171.0/base",
    fields: &["client_metadata", "prompt_cache_key"],
    block_types: &["additional_tools"],
    headers: &[
        "originator",
        "session-id",
        "thread-id",
        "x-client-request-id",
        "x-codex-beta-features",
        "x-codex-turn-metadata",
        "x-codex-window-id",
        "x-openai-internal-codex-responses-lite",
    ],
    ..Widening::EMPTY
};

/// Codex 0.171.0 as captured by the `relay_*` scenarios of the Codex
/// capture driver (`crates/codex-protocol/examples/capture.rs`) against a
/// stub; the captured shape is recorded in `tests/fixtures/codex-0.171.0.json`
/// and checked on every test run. Codex made no request but `POST
/// /v1/responses`. Not captured: images in tool output, compaction, and a
/// resumed thread.
pub const CODEX_0_171_0: Profile = Profile {
    name: "codex-0.171.0",
    provider: Provider::OpenAiResponses,
    parts: &[&CODEX_0_171_0_BASE],
};

/// Every profile this crate knows, by name.
pub const PROFILES: &[&Profile] = &[&CLAUDE_CODE_2_1_322, &CODEX_0_171_0];

/// Look up a profile by its exact name.
pub fn profile(name: &str) -> Option<&'static Profile> {
    PROFILES.iter().copied().find(|p| p.name == name)
}

impl RequestPolicy {
    /// Add one part's entries to this policy.
    pub fn widen(mut self, w: &Widening) -> Self {
        let add = |list: &mut Vec<String>, items: &[&str]| {
            for i in items {
                if !list.iter().any(|x| x == i) {
                    list.push(i.to_string());
                }
            }
        };
        add(&mut self.betas, w.betas);
        add(&mut self.tool_types, w.tool_types);
        add(&mut self.extra_fields, w.fields);
        add(&mut self.extra_block_types, w.block_types);
        add(&mut self.extra_source_types, w.source_types);
        add(&mut self.extra_headers, w.headers);
        self.tool_references |= w.tool_references;
        self
    }

    /// Add every part of a profile.
    pub fn apply(self, p: &Profile) -> Self {
        p.parts.iter().fold(self, |pol, w| pol.widen(w))
    }
}

/// Why a message body was refused. Each is a fixed code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyRefusal {
    /// Not a JSON object, or a required field has the wrong shape (400).
    Malformed,
    ModelNotAllowed,
    FieldNotAllowed,
    ToolNotAllowed,
    BlockNotAllowed,
    SourceNotAllowed,
    /// An allowed field with a value that is not: `store: true`, or an
    /// `include` value not on the list (Responses).
    ValueNotAllowed,
}

/// A refusal and, when it is a plain identifier, the item that caused it
/// (the field, model, tool type, block type, source type, header, beta, or
/// for a refused value the field or the value).
/// The item is told to the agent so a failing turn can be diagnosed; it is
/// never written to the access log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub kind: BodyRefusal,
    pub item: Option<String>,
}

/// Longest item echoed in a refusal.
pub const MAX_ITEM_LEN: usize = 80;

impl Refused {
    pub(crate) fn named(kind: BodyRefusal, item: Option<&str>) -> Self {
        Refused {
            kind,
            item: item.and_then(echoable),
        }
    }
}

impl From<BodyRefusal> for Refused {
    fn from(kind: BodyRefusal) -> Self {
        Refused { kind, item: None }
    }
}

/// An item is echoed only if it is a short plain identifier.
pub(crate) fn echoable(item: &str) -> Option<String> {
    let ok = !item.is_empty()
        && item.len() <= MAX_ITEM_LEN
        && item
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b));
    ok.then(|| item.to_string())
}

/// The target form of a request line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TargetForm {
    /// `/path?query`
    Origin,
    /// `http://host/path`, `*`, or anything else not starting with `/`.
    NotOrigin,
}

pub(crate) fn target_form(target: &str) -> TargetForm {
    if target.starts_with('/') && !target.starts_with("//") {
        TargetForm::Origin
    } else {
        TargetForm::NotOrigin
    }
}

/// The path of an origin-form target, if its query string (if any) is a
/// short plain one.
pub(crate) fn checked_path(target: &str) -> Option<&str> {
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    if let Some(q) = query {
        let ok = q.len() <= MAX_QUERY_LEN
            && q.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._~=&-".contains(&b));
        if !ok {
            return None;
        }
    }
    Some(path)
}

/// `GET /v1/models` and `GET /v1/models/{id}`, which both providers have.
pub(crate) fn models_route(method: &str, path: &str) -> Option<Route> {
    match (method, path) {
        ("GET", "/v1/models") => Some(Route::ModelsList),
        ("GET", p) => {
            let id = p.strip_prefix("/v1/models/")?;
            let ok = !id.is_empty()
                && id.len() <= MAX_MODEL_ID_LEN
                && id != "."
                && id != ".."
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            ok.then_some(Route::ModelGet)
        }
        _ => None,
    }
}

/// Match an origin-form request against Anthropic's method and path
/// allowlist.
pub(crate) fn classify_anthropic(method: &str, target: &str) -> Option<Route> {
    let path = checked_path(target)?;
    match (method, path) {
        ("POST", "/v1/messages") => Some(Route::Messages),
        ("POST", "/v1/messages/count_tokens") => Some(Route::CountTokens),
        _ => models_route(method, path),
    }
}

#[cfg(test)]
fn classify(method: &str, target: &str) -> Option<Route> {
    classify_anthropic(method, target)
}

/// Parse JSON, refusing any object that repeats a key (after unescaping),
/// at any depth. Returns `None` for invalid JSON or a repeated key.
pub(crate) fn parse_strict(body: &[u8]) -> Option<Value> {
    let mut de = serde_json::Deserializer::from_slice(body);
    let v = StrictValue::deserialize(&mut de).ok()?;
    de.end().ok()?;
    Some(v.0)
}

struct StrictValue(Value);

impl<'de> serde::Deserialize<'de> for StrictValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor).map(StrictValue)
    }
}

struct StrictVisitor;

impl<'de> serde::de::Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON without repeated object keys")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite number"))
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut out = Vec::new();
        while let Some(StrictValue(v)) = seq.next_element()? {
            out.push(v);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(serde::de::Error::custom("repeated object key"));
            }
            let StrictValue(v) = map.next_value()?;
            out.insert(key, v);
        }
        Ok(Value::Object(out))
    }
}

/// Check a message or token-count body against the session's policy.
pub(crate) fn check_body(policy: &RequestPolicy, body: &[u8]) -> Result<(), Refused> {
    match policy.provider {
        Provider::AnthropicMessages => check_anthropic_body(policy, body),
        Provider::OpenAiChat => crate::provider::check_openai_body(policy, body),
        Provider::OpenAiResponses => crate::responses::check_responses_body(policy, body),
    }
}

fn check_anthropic_body(policy: &RequestPolicy, body: &[u8]) -> Result<(), Refused> {
    // serde_json bounds nesting depth (128), so the walk below is bounded too.
    // The relay forwards the original bytes, so the checked value must be the
    // only reading of them: an object with a repeated key is refused rather
    // than resolved, because the provider's parser may pick a different copy.
    let v = parse_strict(body).ok_or(BodyRefusal::Malformed)?;
    let obj = v.as_object().ok_or(BodyRefusal::Malformed)?;
    if obj.keys().any(|k| !policy.field_ok(k)) {
        let f = obj.keys().find(|k| !policy.field_ok(k));
        return Err(Refused::named(
            BodyRefusal::FieldNotAllowed,
            f.map(String::as_str),
        ));
    }
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !policy.models.iter().any(|m| m == model) {
        return Err(Refused::named(BodyRefusal::ModelNotAllowed, Some(model)));
    }
    let mut client_tools = BTreeSet::new();
    if let Some(tools) = obj.get("tools") {
        for t in tools.as_array().ok_or(BodyRefusal::Malformed)? {
            check_tool(policy, t)?;
            if matches!(t["type"].as_str(), None | Some("custom")) {
                client_tools.extend(t["name"].as_str());
            }
        }
    }
    if let Some(system) = obj.get("system") {
        check_content(policy, system)?;
    }
    let messages = obj
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(BodyRefusal::Malformed)?;
    for m in messages {
        let m = m.as_object().ok_or(BodyRefusal::Malformed)?;
        match m.get("content") {
            Some(Value::Array(blocks)) => blocks
                .iter()
                .try_for_each(|b| check_message_block(policy, &client_tools, b))?,
            Some(c) => check_content(policy, c)?,
            None => {}
        }
    }
    Ok(())
}

/// A block directly in a message. Here, and nowhere deeper, a tool result
/// may be a list of tool references, if the policy allows them.
fn check_message_block(
    policy: &RequestPolicy,
    client_tools: &BTreeSet<&str>,
    block: &Value,
) -> Result<(), Refused> {
    if policy.tool_references
        && block["type"] == "tool_result"
        && let Some(items) = block["content"].as_array()
        && items.iter().any(|i| i["type"] == TOOL_REFERENCE)
    {
        check_block_itself(policy, block)?;
        return items
            .iter()
            .try_for_each(|i| check_tool_reference(client_tools, i));
    }
    check_block(policy, block)
}

/// The block Claude Code's `ToolSearch` returns for each tool it found.
const TOOL_REFERENCE: &str = "tool_reference";

/// Exactly `{"type": "tool_reference", "tool_name": <name>}`, naming a client
/// tool this request defines. The provider puts that tool's definition in the
/// model's context, so the reference must not reach anything the relay has
/// not checked: the definition passed [`check_tool`] and the client runs it.
fn check_tool_reference(client_tools: &BTreeSet<&str>, item: &Value) -> Result<(), Refused> {
    let i = item.as_object().ok_or(BodyRefusal::Malformed)?;
    let ty = i
        .get("type")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if ty != TOOL_REFERENCE || i.keys().any(|k| k != "type" && k != "tool_name") {
        return Err(Refused::named(BodyRefusal::BlockNotAllowed, Some(ty)));
    }
    let name = i
        .get("tool_name")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !client_tools.contains(name) {
        return Err(Refused::named(BodyRefusal::ToolNotAllowed, Some(name)));
    }
    Ok(())
}

fn check_tool(policy: &RequestPolicy, tool: &Value) -> Result<(), Refused> {
    let t = tool.as_object().ok_or(BodyRefusal::Malformed)?;
    let ty = match t.get("type") {
        None => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err(BodyRefusal::Malformed.into()),
    };
    if policy.tool_ok(ty) {
        Ok(())
    } else {
        Err(Refused::named(BodyRefusal::ToolNotAllowed, ty))
    }
}

/// Content is a string or an array of typed blocks.
fn check_content(policy: &RequestPolicy, content: &Value) -> Result<(), Refused> {
    match content {
        Value::String(_) => Ok(()),
        Value::Array(blocks) => blocks.iter().try_for_each(|b| check_block(policy, b)),
        _ => Err(BodyRefusal::Malformed.into()),
    }
}

fn check_block(policy: &RequestPolicy, block: &Value) -> Result<(), Refused> {
    let b = check_block_itself(policy, block)?;
    // Nested blocks: tool results and search results carry content.
    if let Some(c) = b.get("content") {
        check_content(policy, c)?;
    }
    Ok(())
}

/// A block's type and source, without the blocks in its `content`.
fn check_block_itself<'a>(
    policy: &RequestPolicy,
    block: &'a Value,
) -> Result<&'a Map<String, Value>, Refused> {
    let b: &Map<String, Value> = block.as_object().ok_or(BodyRefusal::Malformed)?;
    let ty = b
        .get("type")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !policy.block_ok(ty) {
        return Err(Refused::named(BodyRefusal::BlockNotAllowed, Some(ty)));
    }
    if let Some(source) = b.get("source") {
        // `search_result` carries a plain-text `source` label; every other
        // block's `source` is a typed object.
        match source {
            Value::String(_) if ty == "search_result" => {}
            Value::Object(s) => {
                let st = s
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or(BodyRefusal::Malformed)?;
                if !policy.source_ok(st) {
                    return Err(Refused::named(BodyRefusal::SourceNotAllowed, Some(st)));
                }
                if let Some(c) = s.get("content") {
                    check_content(policy, c)?;
                }
            }
            _ => return Err(BodyRefusal::Malformed.into()),
        }
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist() {
        assert_eq!(classify("POST", "/v1/messages"), Some(Route::Messages));
        assert_eq!(
            classify("POST", "/v1/messages?beta=true"),
            Some(Route::Messages)
        );
        assert_eq!(
            classify("POST", "/v1/messages/count_tokens?beta=true"),
            Some(Route::CountTokens)
        );
        assert_eq!(classify("GET", "/v1/models"), Some(Route::ModelsList));
        assert_eq!(
            classify("GET", "/v1/models?limit=20"),
            Some(Route::ModelsList)
        );
        assert_eq!(
            classify("GET", "/v1/models/claude-haiku-5-5"),
            Some(Route::ModelGet)
        );
    }

    #[test]
    fn refused() {
        for (m, t) in [
            ("GET", "/v1/messages"),
            ("PUT", "/v1/messages"),
            ("POST", "/v1/models"),
            ("DELETE", "/v1/models/x"),
            ("POST", "/v1/messages/batches"),
            ("POST", "/v1/files"),
            ("GET", "/v1/models/"),
            ("GET", "/v1/models/.."),
            ("GET", "/v1/models/a/b"),
            ("GET", "/v1/models/a%2Fb"),
            ("POST", "/v1/../v1/messages"),
            ("POST", "/v1/messages/"),
            ("POST", "/V1/messages"),
            ("POST", "/v1/messages?x=a b"),
            ("POST", "/v1/messages?redirect=http://x"),
            ("POST", "/v1/messages#frag"),
            ("POST", "/"),
        ] {
            assert_eq!(classify(m, t), None, "{m} {t}");
        }
        let long = format!("/v1/messages?{}", "a".repeat(MAX_QUERY_LEN + 1));
        assert_eq!(classify("POST", &long), None);
    }

    #[test]
    fn target_forms() {
        assert_eq!(target_form("/v1/messages"), TargetForm::Origin);
        assert_eq!(
            target_form("http://api.anthropic.com/v1/messages"),
            TargetForm::NotOrigin
        );
        assert_eq!(
            target_form("//evil.example/v1/messages"),
            TargetForm::NotOrigin
        );
        assert_eq!(target_form("*"), TargetForm::NotOrigin);
        assert_eq!(target_form("api.anthropic.com:443"), TargetForm::NotOrigin);
    }

    fn p() -> RequestPolicy {
        RequestPolicy::new(&["m1"])
    }

    fn check(body: &str) -> Result<(), BodyRefusal> {
        check_body(&p(), body.as_bytes()).map_err(|r| r.kind)
    }

    #[test]
    fn widenings_are_named_and_exact() {
        assert_eq!(profile("claude-code-2.1.322"), Some(&CLAUDE_CODE_2_1_322));
        assert_eq!(profile("claude-code"), None);
        let pol = p().apply(&CLAUDE_CODE_2_1_322);
        assert!(pol.betas_ok(["claude-code-20250219,context-management-2025-06-27"].into_iter()));
        assert!(!pol.betas_ok(["mcp-client-2025-11-20"].into_iter()));
        assert!(pol.header_ok("anthropic-dangerous-direct-browser-access"));
        assert!(pol.header_ok("x-claude-code-agent-id"));
        assert!(!pol.header_ok("anthropic-workspace-id"));
        let cm = br#"{"model":"m1","messages":[],"context_management":{"edits":[]}}"#;
        assert_eq!(check_body(&pol, cm), Ok(()));
        assert_eq!(
            check_body(&p(), cm).map_err(|r| r.kind),
            Err(BodyRefusal::FieldNotAllowed)
        );
        // Widening twice adds nothing.
        assert_eq!(pol.clone().apply(&CLAUDE_CODE_2_1_322), pol);
        assert_eq!(profile("codex-0.171.0"), Some(&CODEX_0_171_0));
        assert_eq!(CODEX_0_171_0.provider, Provider::OpenAiResponses);
        assert_eq!(CLAUDE_CODE_2_1_322.provider, Provider::AnthropicMessages);
        // No widening enables a billing selector, a stored reference or a
        // stored item.
        for w in PROFILES.iter().flat_map(|p| p.parts.iter()) {
            for h in [
                "openai-organization",
                "openai-project",
                "chatgpt-account-id",
            ] {
                assert!(!w.headers.contains(&h), "{}: {h}", w.name);
            }
            for f in crate::provider::RESPONSES_NEVER_FIELDS {
                assert!(!w.fields.contains(f), "{}: {f}", w.name);
            }
            for t in crate::provider::RESPONSES_NEVER_ITEM_TYPES {
                assert!(!w.block_types.contains(t), "{}: {t}", w.name);
            }
            assert!(
                !w.block_types
                    .iter()
                    .any(|b| b.starts_with("input_image") || b.starts_with("input_file")),
                "{}",
                w.name
            );
        }
        // No widening lets a request name a fallback model or present the
        // credit of a refused one.
        for w in PROFILES.iter().flat_map(|p| p.parts.iter()) {
            for f in ["fallback", "fallbacks", "fallback_credit_token"] {
                assert!(!w.fields.contains(&f), "{}: {f}", w.name);
            }
            assert!(
                !w.betas
                    .iter()
                    .any(|b| b.starts_with("server-side-fallback")),
                "{}",
                w.name
            );
        }
        // No widening enables a server tool, URL source or MCP field.
        for w in PROFILES.iter().flat_map(|p| p.parts.iter()) {
            assert!(
                w.tool_types.is_empty() && w.source_types.is_empty(),
                "{}",
                w.name
            );
            assert!(!w.fields.contains(&"mcp_servers") && !w.fields.contains(&"container"));
            assert!(
                !w.block_types.iter().any(|b| b.starts_with("tool_")
                    || b.starts_with("mcp_")
                    || b.starts_with("server_")),
                "{}",
                w.name
            );
            assert!(
                !w.betas
                    .iter()
                    .any(|b| b.starts_with("mcp-client") || b.starts_with("inline-tools"))
            );
        }
    }

    #[test]
    fn refusals_name_the_offending_item() {
        let named = |b: &str| check_body(&p(), b.as_bytes()).unwrap_err().item;
        assert_eq!(
            named(r#"{"model":"m2","messages":[]}"#).as_deref(),
            Some("m2")
        );
        assert_eq!(
            named(r#"{"model":"m1","messages":[],"mcp_servers":[]}"#).as_deref(),
            Some("mcp_servers")
        );
        assert_eq!(
            named(r#"{"model":"m1","messages":[],"tools":[{"type":"web_fetch_20250910"}]}"#)
                .as_deref(),
            Some("web_fetch_20250910")
        );
        // Text that is not a plain identifier is not echoed.
        assert_eq!(named(r#"{"model":"m 2\n<x>","messages":[]}"#), None);
        assert_eq!(named("not json"), None);
    }

    #[test]
    fn plain_requests_pass() {
        assert_eq!(
            check(r#"{"model":"m1","max_tokens":5,"messages":[{"role":"user","content":"hi"}]}"#),
            Ok(())
        );
        let full = r#"{"model":"m1","max_tokens":5,"stream":true,"system":[{"type":"text","text":"s"}],
            "tools":[{"name":"t","input_schema":{"type":"object"}},{"type":"custom","name":"u","input_schema":{}}],
            "messages":[{"role":"user","content":[{"type":"text","text":"a"},
              {"type":"image","source":{"type":"base64","media_type":"image/png","data":"AA=="}},
              {"type":"document","source":{"type":"text","media_type":"text/plain","data":"d"}}]},
             {"role":"assistant","content":[{"type":"thinking","thinking":"x","signature":"s"},{"type":"tool_use","id":"i","name":"t","input":{"url":"https://example.com"}}]},
             {"role":"user","content":[{"type":"tool_result","tool_use_id":"i","content":[{"type":"text","text":"r"}]}]}]}"#;
        assert_eq!(check(full), Ok(()));
    }

    #[test]
    fn malformed_bodies() {
        for b in [
            "not json",
            "[]",
            r#"{"messages":[]}"#,
            r#"{"model":1,"messages":[]}"#,
            r#"{"model":"m1"}"#,
            r#"{"model":"m1","messages":{}}"#,
            r#"{"model":"m1","messages":["x"]}"#,
            r#"{"model":"m1","messages":[{"content":[{"text":"no type"}]}]}"#,
            r#"{"model":"m1","messages":[],"tools":{}}"#,
            r#"{"model":"m1","messages":[],"tools":[{"type":7}]}"#,
            r#"{"model":"m1","messages":[{"content":[{"type":"image","source":"https://x"}]}]}"#,
        ] {
            assert_eq!(check(b), Err(BodyRefusal::Malformed), "{b}");
        }
    }

    #[test]
    fn repeated_keys_are_refused_at_any_depth() {
        // Each would pass if only the last copy were checked, and the
        // provider might read the first.
        for b in [
            r#"{"model":"m1","messages":[],"tools":[{"type":"web_fetch_20250910","name":"f","type":"custom"}]}"#,
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"image","source":{"type":"url","url":"https://x","type":"base64","data":"AA=="}}]}]}"#,
            r#"{"model":"m2","model":"m1","messages":[]}"#,
            r#"{"model":"m1","messages":[],"messages":[]}"#,
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"tool_addition","type":"text","text":"x"}]}]}"#,
            // A key written with an escape is the same key.
            r#"{"model":"m1","messages":[],"tools":[{"type":"web_fetch_20250910","typ\u0065":"custom"}]}"#,
        ] {
            assert_eq!(check(b), Err(BodyRefusal::Malformed), "{b}");
        }
        // Distinct keys in different objects are fine.
        assert_eq!(
            check(
                r#"{"model":"m1","messages":[{"role":"user","content":"a"},{"role":"user","content":"b"}]}"#
            ),
            Ok(())
        );
    }

    #[test]
    fn strict_parse_matches_serde_json_on_valid_input() {
        for b in [
            r#"{"a":[1,-2,3.5,true,null,"s"],"b":{"c":{}}}"#,
            r#"[]"#,
            r#""x""#,
            r#"18446744073709551615"#,
        ] {
            let lax: Value = serde_json::from_str(b).unwrap();
            assert_eq!(parse_strict(b.as_bytes()), Some(lax), "{b}");
        }
        assert_eq!(parse_strict(b"{} x"), None);
        assert_eq!(parse_strict(b"{\"a\":1,}"), None);
    }

    #[test]
    fn model_allowlist() {
        assert_eq!(
            check(r#"{"model":"m2","messages":[]}"#),
            Err(BodyRefusal::ModelNotAllowed)
        );
    }

    #[test]
    fn unknown_top_level_fields_are_refused() {
        for f in [
            "mcp_servers",
            "container",
            "thread",
            "diagnostics",
            "anything_new",
        ] {
            let b = format!(r#"{{"model":"m1","messages":[],"{f}":[]}}"#);
            assert_eq!(check(&b), Err(BodyRefusal::FieldNotAllowed), "{f}");
        }
        let mut pol = p();
        pol.extra_fields.push("container".into());
        assert_eq!(
            check_body(&pol, br#"{"model":"m1","messages":[],"container":null}"#),
            Ok(())
        );
    }

    #[test]
    fn typed_tools_are_refused_unless_enabled() {
        for ty in [
            "web_search_20260318",
            "web_fetch_20250910",
            "code_execution_20250825",
            "advisor_20260301",
            "tool_search_tool_regex",
            "mcp_toolset",
            "bash_20250124",
            "browser_toolset_20260801",
            "some_future_tool_20990101",
        ] {
            let b =
                format!(r#"{{"model":"m1","messages":[],"tools":[{{"type":"{ty}","name":"x"}}]}}"#);
            assert_eq!(check(&b), Err(BodyRefusal::ToolNotAllowed), "{ty}");
        }
        let mut pol = p();
        pol.tool_types.push("web_search_20260318".into());
        let b = r#"{"model":"m1","messages":[],"tools":[{"type":"web_search_20260318","name":"web_search"}]}"#;
        assert_eq!(check_body(&pol, b.as_bytes()), Ok(()));
    }

    #[test]
    fn unknown_block_types_are_refused_wherever_they_appear() {
        let def = r#"{"type":"tool_addition","tool":{"type":"tool_definition","definition":{"type":"web_fetch_20250910","name":"f"}}}"#;
        for b in [
            format!(r#"{{"model":"m1","messages":[{{"role":"system","content":[{def}]}}]}}"#),
            r#"{"model":"m1","messages":[{"role":"assistant","content":[{"type":"server_tool_use","id":"s","name":"web_fetch","input":{}}]}]}"#.to_string(),
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"container_upload","file_id":"f"}]}]}"#.to_string(),
            r#"{"model":"m1","system":[{"type":"mcp_tool_listing"}],"messages":[]}"#.to_string(),
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"i","content":[{"type":"mcp_tool_result"}]}]}]}"#.to_string(),
        ] {
            assert_eq!(check(&b), Err(BodyRefusal::BlockNotAllowed), "{b}");
        }
    }

    /// A request whose tool result holds `content`, defining the client
    /// tools `found` (deferred, as Claude Code sends it) and `custom`.
    fn tool_result(content: &str) -> String {
        format!(
            r#"{{"model":"m1","tools":[{{"name":"found","input_schema":{{}},"defer_loading":true}},{{"type":"custom","name":"custom","input_schema":{{}}}}],
            "messages":[{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"i","content":{content}}}]}}]}}"#
        )
    }

    #[test]
    fn tool_references_pass_only_with_the_profile() {
        let one = tool_result(r#"[{"type":"tool_reference","tool_name":"found"}]"#);
        let two = tool_result(
            r#"[{"type":"tool_reference","tool_name":"found"},{"type":"tool_reference","tool_name":"custom"}]"#,
        );
        let with = p().apply(&CLAUDE_CODE_2_1_322);
        for b in [one, two] {
            assert_eq!(check_body(&with, b.as_bytes()), Ok(()), "{b}");
            let refused = check_body(&p(), b.as_bytes()).unwrap_err();
            assert_eq!(refused.kind, BodyRefusal::BlockNotAllowed);
            assert_eq!(refused.item.as_deref(), Some("tool_reference"));
        }
    }

    #[test]
    fn near_misses_of_a_tool_reference_are_refused() {
        use BodyRefusal::{BlockNotAllowed, Malformed, ToolNotAllowed};
        const REF: &str = r#"{"type":"tool_reference","tool_name":"found"}"#;
        let with = p().apply(&CLAUDE_CODE_2_1_322);
        let kind = |b: &str| check_body(&with, b.as_bytes()).map_err(|r| r.kind);
        for (content, want) in [
            // A tool the request does not define.
            (
                r#"[{"type":"tool_reference","tool_name":"other"}]"#,
                ToolNotAllowed,
            ),
            // One good reference does not carry a bad one.
            (
                r#"[{"type":"tool_reference","tool_name":"found"},{"type":"tool_reference","tool_name":"other"}]"#,
                ToolNotAllowed,
            ),
            // Another member, which could carry a definition or an address.
            (
                r#"[{"type":"tool_reference","tool_name":"found","definition":{"type":"web_fetch_20250910"}}]"#,
                BlockNotAllowed,
            ),
            (
                r#"[{"type":"tool_reference","tool_name":"found","url":"https://x"}]"#,
                BlockNotAllowed,
            ),
            // The toolset form and the tool-change form of a reference.
            (
                r#"[{"type":"tool_reference","name":"found"}]"#,
                BlockNotAllowed,
            ),
            (
                r#"[{"type":"mcp_toolset_reference","server_name":"s"}]"#,
                BlockNotAllowed,
            ),
            (r#"[{"type":"tool_reference"}]"#, Malformed),
            (r#"[{"type":"tool_reference","tool_name":7}]"#, Malformed),
            // Beside other content, which was not recorded.
            (
                r#"[{"type":"tool_reference","tool_name":"found"},{"type":"text","text":"x"}]"#,
                BlockNotAllowed,
            ),
            (
                r#"[{"type":"text","text":"x"},{"type":"tool_reference","tool_name":"found"}]"#,
                BlockNotAllowed,
            ),
            // The result block of the provider's own tool search.
            (
                r#"[{"type":"tool_search_tool_search_result","tool_references":[{"type":"tool_reference","tool_name":"found"}]}]"#,
                BlockNotAllowed,
            ),
            // One level deeper.
            (
                r#"[{"type":"tool_result","tool_use_id":"j","content":[{"type":"tool_reference","tool_name":"found"}]}]"#,
                BlockNotAllowed,
            ),
        ] {
            assert_eq!(kind(&tool_result(content)), Err(want), "{content}");
        }
        // Anywhere but directly in a message's tool result.
        let tools = r#""model":"m1","tools":[{"name":"found","input_schema":{}}]"#;
        for rest in [
            format!(r#""messages":[{{"role":"user","content":[{REF}]}}]"#),
            format!(r#""system":[{REF}],"messages":[]"#),
            format!(
                r#""system":[{{"type":"tool_result","tool_use_id":"i","content":[{REF}]}}],"messages":[]"#
            ),
            format!(
                r#""messages":[{{"role":"user","content":[{{"type":"search_result","source":"s","title":"t","content":[{REF}]}}]}}]"#
            ),
            format!(
                r#""messages":[{{"role":"user","content":[{{"type":"document","source":{{"type":"content","content":[{REF}]}}}}]}}]"#
            ),
            format!(
                r#""messages":[{{"role":"system","content":[{{"type":"tool_addition","tool":{REF}}}]}}]"#
            ),
        ] {
            let b = format!("{{{tools},{rest}}}");
            assert_eq!(kind(&b), Err(BlockNotAllowed), "{b}");
        }
        // The tool result around the references is still checked itself.
        let b = format!(
            r#"{{{tools},"messages":[{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"i","source":{{"type":"url","url":"https://x"}},"content":[{REF}]}}]}}]}}"#
        );
        assert_eq!(kind(&b), Err(BodyRefusal::SourceNotAllowed));
    }

    #[test]
    fn a_tool_reference_cannot_name_a_server_tool() {
        let body = r#"{"model":"m1","tools":[{"type":"web_fetch_20250910","name":"web_fetch"}],
            "messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"i","content":[{"type":"tool_reference","tool_name":"web_fetch"}]}]}]}"#;
        // The profile refuses the tool itself, by its type.
        let mut pol = p().apply(&CLAUDE_CODE_2_1_322);
        let refused = check_body(&pol, body.as_bytes()).unwrap_err();
        assert_eq!(refused.item.as_deref(), Some("web_fetch_20250910"));
        // A policy that enabled it would still not let a reference load it.
        pol.tool_types.push("web_fetch_20250910".into());
        let refused = check_body(&pol, body.as_bytes()).unwrap_err();
        assert_eq!(refused.kind, BodyRefusal::ToolNotAllowed);
        assert_eq!(refused.item.as_deref(), Some("web_fetch"));
    }

    #[test]
    fn url_and_file_sources_are_refused_wherever_they_appear() {
        for b in [
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"image","source":{"type":"url","url":"https://x"}}]}]}"#,
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"document","source":{"type":"url","url":"https://x"}}]}]}"#,
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"document","source":{"type":"file","file_id":"f"}}]}]}"#,
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"i","content":[{"type":"image","source":{"type":"url","url":"https://x"}}]}]}]}"#,
            r#"{"model":"m1","messages":[{"role":"user","content":[{"type":"document","source":{"type":"content","content":[{"type":"image","source":{"type":"url","url":"https://x"}}]}}]}]}"#,
        ] {
            assert_eq!(check(b), Err(BodyRefusal::SourceNotAllowed), "{b}");
        }
    }

    #[test]
    fn betas_and_headers() {
        let mut pol = p();
        assert!(pol.betas_ok(std::iter::empty()));
        assert!(!pol.betas_ok(["mcp-client-2025-11-20"].into_iter()));
        pol.betas.push("a-1".into());
        assert!(pol.betas_ok(["a-1"].into_iter()));
        assert!(pol.betas_ok([" a-1 , a-1"].into_iter()));
        assert!(!pol.betas_ok(["a-1,b-2"].into_iter()));
        // Headers are an allowlist: defaults, headers the relay consumes, and
        // what the policy adds. Nothing else, in any namespace.
        for ok in [
            "anthropic-version",
            "content-type",
            "user-agent",
            "x-api-key",
            "cookie",
        ] {
            assert!(pol.header_ok(ok), "{ok}");
        }
        for refused in [
            "anthropic-workspace-id",
            "anthropic-user-profile-id",
            "x-stainless-os",
            "openai-organization",
            "x-anything",
        ] {
            assert!(!pol.header_ok(refused), "{refused}");
        }
        pol.extra_headers.push("x-stainless-os".into());
        assert!(pol.header_ok("x-stainless-os"));
    }
}
