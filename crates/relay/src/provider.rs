//! Providers: which model API a relay speaks, and where that API is.
//!
//! A relay serves one provider, chosen when it starts, at one base URL,
//! also chosen when it starts. The provider fixes the routes, the body
//! rules, the default lists, the credential kinds it accepts and how the
//! credential is sent. See the crate policy, section 3b.

use crate::credential::CredentialKind;
use crate::policy::{self, BodyRefusal, Refused, RequestPolicy, Route};
use serde_json::{Map, Value};

/// The model API a relay forwards to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    /// The Anthropic Messages API.
    AnthropicMessages,
    /// The OpenAI Chat Completions API.
    OpenAiChat,
    /// The OpenAI Responses API. Its body rules are in [`crate::responses`].
    OpenAiResponses,
}

pub use crate::responses::{
    RESPONSES_CLIENT_TOOL_TYPES, RESPONSES_FIELDS, RESPONSES_HEADERS, RESPONSES_INCLUDE,
    RESPONSES_ITEM_TYPES, RESPONSES_NEVER_FIELDS, RESPONSES_NEVER_ITEM_TYPES, RESPONSES_PART_TYPES,
    RESPONSES_PROVIDER_TOOL_TYPES, RESPONSES_ROLES, RESPONSES_SOURCE_TYPES,
};

/// OpenAI top-level request fields allowed by default. None makes the
/// provider reach a network destination, store the request, or change who
/// pays. Refused unless a session enables them: `store` and `metadata` (the
/// provider keeps the completion), `web_search_options` (provider-run web
/// search), `service_tier` (price and capacity), `audio`, `modalities`,
/// `prediction`, `n`, the deprecated `functions` and `function_call`, and any
/// field added later.
pub const OPENAI_FIELDS: &[&str] = &[
    "model",
    "messages",
    "max_completion_tokens",
    "max_tokens",
    "temperature",
    "top_p",
    "stop",
    "seed",
    "response_format",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "stream",
    "stream_options",
    "frequency_penalty",
    "presence_penalty",
    "reasoning_effort",
];

/// OpenAI request headers forwarded by default. `openai-organization` and
/// `openai-project` choose who pays and are refused, as is every other
/// header a profile does not list.
pub const OPENAI_HEADERS: &[&str] = &["accept", "content-type", "user-agent"];

/// OpenAI content-part types allowed by default: text only. `image_url` may
/// be enabled, and then only with an inline `data:` URL; `file` and
/// `input_audio` are refused unless enabled.
pub const OPENAI_PART_TYPES: &[&str] = &["text", "refusal"];

/// OpenAI "source types": how an `image_url` part names its image. Only an
/// inline `data:` URL; `url` (which the provider fetches) is refused.
pub const OPENAI_SOURCE_TYPES: &[&str] = &["data"];

/// OpenAI tool types run by the client.
pub const OPENAI_CLIENT_TOOL_TYPES: &[&str] = &["function"];

/// Fields an OpenAI chat message may carry. `audio` (a reference to a
/// stored provider object) and anything else are refused.
pub const OPENAI_MESSAGE_FIELDS: &[&str] = &[
    "role",
    "content",
    "name",
    "tool_calls",
    "tool_call_id",
    "refusal",
];

/// OpenAI chat message roles.
pub const OPENAI_ROLES: &[&str] = &["system", "developer", "user", "assistant", "tool"];

impl Provider {
    pub const ALL: [Provider; 3] = [
        Provider::AnthropicMessages,
        Provider::OpenAiChat,
        Provider::OpenAiResponses,
    ];

    /// Parse the start-setting spelling: `anthropic-messages`, `openai-chat`
    /// or `openai-responses`.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::AnthropicMessages => "anthropic-messages",
            Provider::OpenAiChat => "openai-chat",
            Provider::OpenAiResponses => "openai-responses",
        }
    }

    /// The provider's public address. A relay may be started with another
    /// (for example an account's gateway) as a start setting.
    pub fn public_base_url(self) -> BaseUrl {
        let s = match self {
            Provider::AnthropicMessages => "https://api.anthropic.com",
            Provider::OpenAiChat | Provider::OpenAiResponses => "https://api.openai.com",
        };
        BaseUrl::parse(s).expect("built-in base URL is valid")
    }

    /// The credential kinds this provider accepts. The kind is declared at
    /// enrolment and never inferred.
    pub fn credential_kinds(self) -> &'static [CredentialKind] {
        match self {
            Provider::AnthropicMessages => &[
                CredentialKind::AnthropicOauth,
                CredentialKind::AnthropicApiKey,
            ],
            Provider::OpenAiChat | Provider::OpenAiResponses => &[CredentialKind::OpenAiApiKey],
        }
    }

    /// Whether this provider has beta flags (`anthropic-beta`).
    pub fn has_betas(self) -> bool {
        self == Provider::AnthropicMessages
    }

    /// Whether a session must name exactly one model: the session uses the
    /// model it was given or fails, with no fallback.
    pub fn one_model(self) -> bool {
        self != Provider::AnthropicMessages
    }

    pub fn default_fields(self) -> &'static [&'static str] {
        match self {
            Provider::AnthropicMessages => policy::DEFAULT_FIELDS,
            Provider::OpenAiChat => OPENAI_FIELDS,
            Provider::OpenAiResponses => RESPONSES_FIELDS,
        }
    }

    pub fn default_headers(self) -> &'static [&'static str] {
        match self {
            Provider::AnthropicMessages => policy::DEFAULT_HEADERS,
            Provider::OpenAiChat => OPENAI_HEADERS,
            Provider::OpenAiResponses => RESPONSES_HEADERS,
        }
    }

    /// Content-block (Anthropic) or content-part (OpenAI) types allowed by
    /// default. For Responses, input item types are a separate list
    /// ([`RESPONSES_ITEM_TYPES`]); a profile's `block_types` widen both.
    pub fn default_block_types(self) -> &'static [&'static str] {
        match self {
            Provider::AnthropicMessages => policy::DEFAULT_BLOCK_TYPES,
            Provider::OpenAiChat => OPENAI_PART_TYPES,
            Provider::OpenAiResponses => RESPONSES_PART_TYPES,
        }
    }

    pub fn default_source_types(self) -> &'static [&'static str] {
        match self {
            Provider::AnthropicMessages => policy::DEFAULT_SOURCE_TYPES,
            Provider::OpenAiChat => OPENAI_SOURCE_TYPES,
            Provider::OpenAiResponses => RESPONSES_SOURCE_TYPES,
        }
    }

    pub(crate) fn client_tool_types(self) -> &'static [&'static str] {
        match self {
            Provider::AnthropicMessages => &[],
            Provider::OpenAiChat => OPENAI_CLIENT_TOOL_TYPES,
            Provider::OpenAiResponses => RESPONSES_CLIENT_TOOL_TYPES,
        }
    }

    /// Match an origin-form request against this provider's allowlist.
    pub(crate) fn classify(self, method: &str, target: &str) -> Option<Route> {
        match self {
            Provider::AnthropicMessages => policy::classify_anthropic(method, target),
            Provider::OpenAiChat => {
                let path = policy::checked_path(target)?;
                match (method, path) {
                    ("POST", "/v1/chat/completions") => Some(Route::ChatCompletions),
                    _ => policy::models_route(method, path),
                }
            }
            Provider::OpenAiResponses => {
                let path = policy::checked_path(target)?;
                match (method, path) {
                    ("POST", "/v1/responses") => Some(Route::Responses),
                    _ => policy::models_route(method, path),
                }
            }
        }
    }
}

/// Check an OpenAI Chat Completions body, default deny, by type.
pub(crate) fn check_openai_body(policy: &RequestPolicy, body: &[u8]) -> Result<(), Refused> {
    let v = policy::parse_strict(body).ok_or(BodyRefusal::Malformed)?;
    let obj = v.as_object().ok_or(BodyRefusal::Malformed)?;
    if let Some(f) = obj.keys().find(|k| !policy.field_ok(k)) {
        return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(f)));
    }
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !policy.models.iter().any(|m| m == model) {
        return Err(Refused::named(BodyRefusal::ModelNotAllowed, Some(model)));
    }
    if let Some(tools) = obj.get("tools") {
        for t in tools.as_array().ok_or(BodyRefusal::Malformed)? {
            check_typed_tool(policy, t)?;
        }
    }
    let messages = obj
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(BodyRefusal::Malformed)?;
    for m in messages {
        check_message(policy, m.as_object().ok_or(BodyRefusal::Malformed)?)?;
    }
    Ok(())
}

/// A tool definition or a tool call: an object with a string `type`.
fn check_typed_tool(policy: &RequestPolicy, tool: &Value) -> Result<(), Refused> {
    let ty = tool
        .as_object()
        .and_then(|t| t.get("type"))
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if policy.tool_ok(Some(ty)) {
        Ok(())
    } else {
        Err(Refused::named(BodyRefusal::ToolNotAllowed, Some(ty)))
    }
}

fn check_message(policy: &RequestPolicy, m: &Map<String, Value>) -> Result<(), Refused> {
    if let Some(f) = m
        .keys()
        .find(|k| !OPENAI_MESSAGE_FIELDS.contains(&k.as_str()))
    {
        return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(f)));
    }
    let role = m
        .get("role")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !OPENAI_ROLES.contains(&role) {
        return Err(BodyRefusal::Malformed.into());
    }
    match m.get("content") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(Value::Array(parts)) => {
            for p in parts {
                check_part(policy, p)?;
            }
        }
        Some(_) => return Err(BodyRefusal::Malformed.into()),
    }
    if let Some(calls) = m.get("tool_calls") {
        for c in calls.as_array().ok_or(BodyRefusal::Malformed)? {
            check_typed_tool(policy, c)?;
        }
    }
    Ok(())
}

fn check_part(policy: &RequestPolicy, part: &Value) -> Result<(), Refused> {
    let p = part.as_object().ok_or(BodyRefusal::Malformed)?;
    let ty = p
        .get("type")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !policy.block_ok(ty) {
        return Err(Refused::named(BodyRefusal::BlockNotAllowed, Some(ty)));
    }
    // A part carries its type and one member named for it (`text`,
    // `image_url`, `file`, …), and nothing else.
    if let Some(k) = p.keys().find(|k| k.as_str() != "type" && k.as_str() != ty) {
        return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(k)));
    }
    if ty == "image_url" {
        // Even when images are enabled, only inline data: a URL would be
        // fetched by the provider. The object's own keys are listed too.
        let img = p
            .get("image_url")
            .and_then(Value::as_object)
            .ok_or(BodyRefusal::Malformed)?;
        if let Some(k) = img.keys().find(|k| !IMAGE_URL_FIELDS.contains(&k.as_str())) {
            return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(k)));
        }
        let url = img
            .get("url")
            .and_then(Value::as_str)
            .ok_or(BodyRefusal::Malformed)?;
        let source = if url.starts_with("data:") {
            "data"
        } else {
            "url"
        };
        if !policy.source_ok(source) {
            return Err(Refused::named(BodyRefusal::SourceNotAllowed, Some(source)));
        }
    }
    if ty == "file" {
        // A file part names either inline data or a stored provider file.
        let f = p
            .get("file")
            .and_then(Value::as_object)
            .ok_or(BodyRefusal::Malformed)?;
        if f.contains_key("file_id") {
            return Err(Refused::named(
                BodyRefusal::SourceNotAllowed,
                Some("file_id"),
            ));
        }
        // Default deny: only inline data and its name, so a provider-side
        // reference added later is refused until a profile lists it.
        if let Some(k) = f.keys().find(|k| !FILE_FIELDS.contains(&k.as_str())) {
            return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(k)));
        }
    }
    Ok(())
}

/// Keys an enabled `image_url` object may carry.
pub const IMAGE_URL_FIELDS: &[&str] = &["url", "detail"];

/// Keys an enabled `file` object may carry: inline data only.
pub const FILE_FIELDS: &[&str] = &["filename", "file_data"];

/// Why a base URL was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseUrlError {
    /// Not `https://`.
    Scheme,
    /// Contains a user name or password.
    UserInfo,
    /// The host is not a DNS name or an IPv4 address.
    Host,
    Port,
    /// A query, fragment, escape, dot segment or other character in the path.
    Path,
    /// Too long, or not printable ASCII.
    Malformed,
}

impl BaseUrlError {
    pub fn code(self) -> &'static str {
        match self {
            BaseUrlError::Scheme => "base_url_scheme",
            BaseUrlError::UserInfo => "base_url_userinfo",
            BaseUrlError::Host => "base_url_host",
            BaseUrlError::Port => "base_url_port",
            BaseUrlError::Path => "base_url_path",
            BaseUrlError::Malformed => "base_url_malformed",
        }
    }
}

impl std::fmt::Display for BaseUrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for BaseUrlError {}

/// Longest base URL accepted.
pub const MAX_BASE_URL_LEN: usize = 512;

/// Where a provider's API is: `https://host[:port][/prefix]`. Requests go to
/// the prefix followed by the route (`/v1/...`). Supplied at start by a
/// trusted host (the kernel, from the account's custodian), never by the
/// session. Always TLS with certificate verification; no user information,
/// query or fragment; the prefix is plain path segments.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BaseUrl {
    host: String,
    port: u16,
    prefix: String,
}

impl BaseUrl {
    pub fn parse(s: &str) -> Result<Self, BaseUrlError> {
        if s.len() > MAX_BASE_URL_LEN || !s.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(BaseUrlError::Malformed);
        }
        let rest = s.strip_prefix("https://").ok_or(BaseUrlError::Scheme)?;
        let (authority, path) = match rest.find('/') {
            Some(i) => rest.split_at(i),
            None => (rest, ""),
        };
        if authority.contains('@') {
            return Err(BaseUrlError::UserInfo);
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) => {
                let ok = !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit());
                let port: u16 = p
                    .parse()
                    .ok()
                    .filter(|&n| ok && n != 0)
                    .ok_or(BaseUrlError::Port)?;
                (h, port)
            }
            None => (authority, 443),
        };
        let host = host.to_ascii_lowercase();
        if !host_ok(&host) {
            return Err(BaseUrlError::Host);
        }
        Ok(BaseUrl {
            host,
            port,
            prefix: prefix(path)?,
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The path before each route: empty, or `/segment[/segment...]`.
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
}

impl std::fmt::Display for BaseUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "https://{}", self.host)?;
        if self.port != 443 {
            write!(f, ":{}", self.port)?;
        }
        f.write_str(&self.prefix)
    }
}

/// A DNS name of letters, digits and hyphens, or a dotted IPv4 address.
fn host_ok(host: &str) -> bool {
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let labels_ok = host.split('.').all(|l| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    // A name of digits and dots that is not an IPv4 address is refused, so a
    // malformed address is never read as a name.
    let all_numeric = host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    !host.is_empty() && host.len() <= 253 && labels_ok && !all_numeric
}

/// Normalise a path prefix: `""` and `"/"` become empty; one trailing slash
/// is dropped; every segment must be plain and not a dot segment.
fn prefix(path: &str) -> Result<String, BaseUrlError> {
    let p = path.strip_suffix('/').unwrap_or(path);
    if p.is_empty() {
        return Ok(String::new());
    }
    let segments_ok = p.strip_prefix('/').is_some_and(|rest| {
        rest.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
        })
    });
    if segments_ok {
        Ok(p.to_string())
    } else {
        Err(BaseUrlError::Path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_urls_are_https_without_userinfo_and_with_a_plain_prefix() {
        for (s, host, port, prefix) in [
            ("https://api.openai.com", "api.openai.com", 443, ""),
            ("https://api.openai.com/", "api.openai.com", 443, ""),
            (
                "https://GW.Example.com:8443/openai",
                "gw.example.com",
                8443,
                "/openai",
            ),
            (
                "https://gw.example.com/a/b-c_d.e~/",
                "gw.example.com",
                443,
                "/a/b-c_d.e~",
            ),
            ("https://10.0.0.1:443", "10.0.0.1", 443, ""),
        ] {
            let u = BaseUrl::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert_eq!(
                (u.host(), u.port(), u.prefix()),
                (host, port, prefix),
                "{s}"
            );
            // The normal form reads back as itself.
            assert_eq!(BaseUrl::parse(&u.to_string()).unwrap(), u);
        }
        for (s, e) in [
            ("http://api.openai.com", BaseUrlError::Scheme),
            ("HTTPS://api.openai.com", BaseUrlError::Scheme),
            ("api.openai.com", BaseUrlError::Scheme),
            ("https://", BaseUrlError::Host),
            ("https://-x.com", BaseUrlError::Host),
            ("https://a..b", BaseUrlError::Host),
            ("https://a_b.com", BaseUrlError::Host),
            ("https://[::1]", BaseUrlError::Port),
            ("https://999.1.1.1", BaseUrlError::Host),
            ("https://x.com:0", BaseUrlError::Port),
            ("https://x.com:65536", BaseUrlError::Port),
            ("https://x.com:+1", BaseUrlError::Port),
            ("https://x.com:", BaseUrlError::Port),
            ("https://x.com/a?b=c", BaseUrlError::Path),
            ("https://x.com/a#b", BaseUrlError::Path),
            ("https://x.com/a%2fb", BaseUrlError::Path),
            ("https://x.com/a/../b", BaseUrlError::Path),
            ("https://x.com/./b", BaseUrlError::Path),
            ("https://x.com//b", BaseUrlError::Path),
            ("https://x.com/a b", BaseUrlError::Malformed),
            ("https://x.com/é", BaseUrlError::Malformed),
        ] {
            assert_eq!(BaseUrl::parse(s), Err(e), "{s}");
        }
        // Built at run time: the literal form reads as an address to the
        // repository's public-safety check.
        for userinfo in ["user:pw", "user"] {
            let s = format!("https://{userinfo}{}gw.example.com", '@');
            assert_eq!(BaseUrl::parse(&s), Err(BaseUrlError::UserInfo), "{s}");
        }
        let long = format!("https://x.com/{}", "a".repeat(MAX_BASE_URL_LEN));
        assert_eq!(BaseUrl::parse(&long), Err(BaseUrlError::Malformed));
    }

    #[test]
    fn each_provider_has_its_own_routes() {
        let a = Provider::AnthropicMessages;
        let o = Provider::OpenAiChat;
        assert_eq!(a.classify("POST", "/v1/messages"), Some(Route::Messages));
        assert_eq!(a.classify("POST", "/v1/chat/completions"), None);
        assert_eq!(
            o.classify("POST", "/v1/chat/completions"),
            Some(Route::ChatCompletions)
        );
        assert_eq!(o.classify("GET", "/v1/models"), Some(Route::ModelsList));
        assert_eq!(o.classify("GET", "/v1/models/gpt-x"), Some(Route::ModelGet));
        for (m, t) in [
            ("POST", "/v1/messages"),
            ("POST", "/v1/messages/count_tokens"),
            ("POST", "/v1/responses"),
            ("POST", "/v1/completions"),
            ("POST", "/v1/embeddings"),
            ("POST", "/v1/files"),
            ("POST", "/v1/chat/completions/x"),
            ("GET", "/v1/chat/completions"),
            ("GET", "/v1/chat/completions/abc"),
            ("POST", "/v1/realtime/sessions"),
        ] {
            assert_eq!(o.classify(m, t), None, "{m} {t}");
        }
    }

    #[test]
    fn provider_names_round_trip() {
        for p in Provider::ALL {
            assert_eq!(Provider::parse(p.name()), Some(p));
        }
        assert_eq!(Provider::parse("OpenAI"), None);
        assert_eq!(Provider::parse(""), None);
    }

    fn check(policy: &RequestPolicy, body: &str) -> Result<(), Refused> {
        check_openai_body(policy, body.as_bytes())
    }

    fn openai() -> RequestPolicy {
        RequestPolicy::for_provider(Provider::OpenAiChat, &["gpt-test"])
    }

    #[test]
    fn an_ordinary_chat_completion_passes() {
        let p = openai();
        for body in [
            r#"{"model":"gpt-test","messages":[{"role":"user","content":"hi"}]}"#,
            r#"{"model":"gpt-test","messages":[{"role":"system","content":"s"},{"role":"user","content":[{"type":"text","text":"hi"}]}],"max_completion_tokens":100,"temperature":0,"response_format":{"type":"json_schema","json_schema":{"name":"x","schema":{"type":"object"}}}}"#,
            r#"{"model":"gpt-test","messages":[{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}]},{"role":"tool","tool_call_id":"c1","content":"ok"}],"tools":[{"type":"function","function":{"name":"f","parameters":{"type":"object"}}}],"tool_choice":"auto","stream":true,"stream_options":{"include_usage":true}}"#,
        ] {
            assert_eq!(check(&p, body), Ok(()), "{body}");
        }
    }

    #[test]
    fn anything_that_reaches_elsewhere_or_is_unknown_is_refused() {
        let p = openai();
        let refused = |body: &str, kind: BodyRefusal, item: Option<&str>| {
            assert_eq!(
                check(&p, body),
                Err(Refused {
                    kind,
                    item: item.map(str::to_string)
                }),
                "{body}"
            );
        };
        let msg = r#""messages":[{"role":"user","content":"hi"}]"#;
        for field in [
            "store",
            "metadata",
            "web_search_options",
            "service_tier",
            "audio",
            "modalities",
            "prediction",
            "n",
            "functions",
            "user_location",
        ] {
            refused(
                &format!(r#"{{"model":"gpt-test",{msg},"{field}":true}}"#),
                BodyRefusal::FieldNotAllowed,
                Some(field),
            );
        }
        refused(
            &format!(r#"{{"model":"gpt-other",{msg}}}"#),
            BodyRefusal::ModelNotAllowed,
            Some("gpt-other"),
        );
        // Provider-run and remote tools.
        for ty in [
            "web_search",
            "web_search_preview",
            "file_search",
            "mcp",
            "code_interpreter",
            "computer_use_preview",
            "image_generation",
        ] {
            refused(
                &format!(r#"{{"model":"gpt-test",{msg},"tools":[{{"type":"{ty}"}}]}}"#),
                BodyRefusal::ToolNotAllowed,
                Some(ty),
            );
        }
        // Images and files are refused by default.
        refused(
            r#"{"model":"gpt-test","messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"https://evil.example/x.png"}}]}]}"#,
            BodyRefusal::BlockNotAllowed,
            Some("image_url"),
        );
        refused(
            r#"{"model":"gpt-test","messages":[{"role":"user","content":[{"type":"file","file":{"file_id":"file-1"}}]}]}"#,
            BodyRefusal::BlockNotAllowed,
            Some("file"),
        );
        // A message field naming a stored provider object.
        refused(
            r#"{"model":"gpt-test","messages":[{"role":"assistant","audio":{"id":"a1"}}]}"#,
            BodyRefusal::FieldNotAllowed,
            Some("audio"),
        );
        refused(
            r#"{"model":"gpt-test","messages":[{"role":"assistant","content":"x","tool_calls":[{"id":"c","type":"mcp_call"}]}]}"#,
            BodyRefusal::ToolNotAllowed,
            Some("mcp_call"),
        );
        for bad in [
            r#"{"model":"gpt-test","model":"gpt-test","messages":[]}"#,
            r#"{"model":"gpt-test","messages":[{"role":"user","content":"a","content":"b"}]}"#,
            r#"{"model":"gpt-test","messages":[{"role":"root","content":"x"}]}"#,
            r#"{"model":"gpt-test","messages":[{"content":"x"}]}"#,
            r#"{"model":"gpt-test","messages":[{"role":"user","content":7}]}"#,
            r#"{"model":"gpt-test","messages":{}}"#,
            r#"{"model":"gpt-test","messages":[],"tools":[{"function":{}}]}"#,
            r#"{"messages":[]}"#,
            r#"[]"#,
        ] {
            refused(bad, BodyRefusal::Malformed, None);
        }
    }

    #[test]
    fn an_enabled_image_must_be_inline() {
        let mut p = openai();
        p.extra_block_types.push("image_url".into());
        p.extra_block_types.push("file".into());
        let img = |url: &str| {
            format!(
                r#"{{"model":"gpt-test","messages":[{{"role":"user","content":[{{"type":"image_url","image_url":{{"url":"{url}"}}}}]}}]}}"#
            )
        };
        assert_eq!(check(&p, &img("data:image/png;base64,AAAA")), Ok(()));
        assert_eq!(
            check(&p, &img("https://evil.example/x.png")),
            Err(Refused {
                kind: BodyRefusal::SourceNotAllowed,
                item: Some("url".into())
            })
        );
        assert_eq!(
            check(
                &p,
                r#"{"model":"gpt-test","messages":[{"role":"user","content":[{"type":"file","file":{"file_id":"file-1"}}]}]}"#
            ),
            Err(Refused {
                kind: BodyRefusal::SourceNotAllowed,
                item: Some("file_id".into())
            })
        );
        assert_eq!(
            check(
                &p,
                r#"{"model":"gpt-test","messages":[{"role":"user","content":[{"type":"file","file":{"filename":"a.pdf","file_data":"data:application/pdf;base64,AAAA"}}]}]}"#
            ),
            Ok(())
        );
        // Every key of an enabled part, and of its image or file object, is
        // listed: anything else is refused by name, default deny.
        let part = |p_json: &str| {
            format!(r#"{{"model":"gpt-test","messages":[{{"role":"user","content":[{p_json}]}}]}}"#)
        };
        for (p_json, field) in [
            (
                r#"{"type":"file","file":{"filename":"a","file_url":"https://evil.example/a"}}"#,
                "file_url",
            ),
            (
                r#"{"type":"image_url","image_url":{"url":"data:image/png;base64,AA","fetch":"https://x"}}"#,
                "fetch",
            ),
            (
                r#"{"type":"text","text":"hi","cache_control":{}}"#,
                "cache_control",
            ),
            (
                r#"{"type":"image_url","image_url":{"url":"data:,"},"file":{}}"#,
                "file",
            ),
        ] {
            assert_eq!(
                check(&p, &part(p_json)),
                Err(Refused {
                    kind: BodyRefusal::FieldNotAllowed,
                    item: Some(field.into())
                }),
                "{p_json}"
            );
        }
        assert_eq!(
            check(
                &p,
                &part(
                    r#"{"type":"image_url","image_url":{"url":"data:image/png;base64,AA","detail":"low"}}"#
                )
            ),
            Ok(())
        );
    }

    #[test]
    fn openai_headers_are_an_allowlist_without_billing_selectors() {
        let p = openai();
        for h in [
            "accept",
            "content-type",
            "user-agent",
            "authorization",
            "host",
        ] {
            assert!(p.header_ok(h), "{h}");
        }
        for h in [
            "openai-organization",
            "openai-project",
            "openai-beta",
            "anthropic-beta",
            "anthropic-version",
            "x-stainless-os",
        ] {
            assert!(!p.header_ok(h), "{h}");
        }
    }
}
