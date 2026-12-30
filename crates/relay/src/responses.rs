//! The OpenAI Responses API's body policy (`openai-responses`). See the
//! crate policy, section 3b.
//!
//! Default deny, by type, separate from the Chat Completions rules: only
//! the listed top-level fields, input item types, content-part types and
//! tool types pass, each with only its listed members. Some names are
//! refused even if a session's policy lists them, because they make the
//! provider keep or fetch something: a reference to a stored response,
//! conversation, prompt or item, background mode, and the tools the provider
//! runs itself.

use crate::policy::{self, BodyRefusal, Refused, RequestPolicy};
use serde_json::{Map, Value};

/// Top-level fields allowed by default. `store` is required, and only as
/// `false`: the provider stores a response when it is left out. `include`
/// is allowed only with [`RESPONSES_INCLUDE`] values. Everything else is
/// refused unless a profile adds it: `metadata`, `service_tier`, `user`,
/// `safety_identifier`, `truncation`, `max_tool_calls`, `top_logprobs`,
/// `prompt_cache_key`, `client_metadata` and any field added later.
pub const RESPONSES_FIELDS: &[&str] = &[
    "model",
    "input",
    "instructions",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "stream",
    "reasoning",
    "text",
    "max_output_tokens",
    "store",
    "include",
];

/// Top-level fields refused by name even if a policy lists them: each makes
/// the provider read or write state it keeps (an earlier response, a
/// conversation, a stored prompt) or run the request in the background.
pub const RESPONSES_NEVER_FIELDS: &[&str] = &[
    "previous_response_id",
    "conversation",
    "background",
    "prompt",
];

/// `include` values allowed: only the encrypted reasoning Codex carries
/// from one request to the next itself. Values that return what a provider
/// tool fetched or a stored image URL are refused.
pub const RESPONSES_INCLUDE: &[&str] = &["reasoning.encrypted_content"];

/// Request headers forwarded by default. `openai-organization` and
/// `openai-project` choose who pays and are refused, as is every other
/// header a profile does not list.
pub const RESPONSES_HEADERS: &[&str] = &["accept", "content-type", "user-agent"];

/// Input item types allowed by default: conversation the client holds
/// itself. Every provider-run tool's call item (`web_search_call`,
/// `file_search_call`, `mcp_call`, …) and anything added later is refused.
pub const RESPONSES_ITEM_TYPES: &[&str] = &[
    "message",
    "function_call",
    "function_call_output",
    "custom_tool_call",
    "custom_tool_call_output",
    "reasoning",
];

/// Input item types refused by name even if a policy lists them:
/// `item_reference` names an item the provider stored.
pub const RESPONSES_NEVER_ITEM_TYPES: &[&str] = &["item_reference"];

/// Content-part types allowed by default: text. `input_image` and
/// `input_file` are refused unless enabled, and even then only inline.
pub const RESPONSES_PART_TYPES: &[&str] = &[
    "input_text",
    "output_text",
    "refusal",
    "summary_text",
    "reasoning_text",
];

/// How an enabled `input_image` or `input_file` part names its content:
/// inline `data` only. A URL (`url`, `file_url`) is fetched by the provider
/// and a `file_id` names a stored file; both are refused.
pub const RESPONSES_SOURCE_TYPES: &[&str] = &["data"];

/// Tool types the client runs. A `namespace` groups tools, each of which is
/// checked in turn.
pub const RESPONSES_CLIENT_TOOL_TYPES: &[&str] = &["function", "custom", "namespace"];

/// Tool types refused by name even if a policy lists them: the provider runs
/// them, reaching the network, stored files or a remote MCP server.
pub const RESPONSES_PROVIDER_TOOL_TYPES: &[&str] = &[
    "web_search",
    "web_search_preview",
    "web_search_preview_2025_03_11",
    "file_search",
    "code_interpreter",
    "image_generation",
    "computer_use",
    "computer_use_preview",
    "mcp",
];

/// Roles a `message` item may carry.
pub const RESPONSES_ROLES: &[&str] = &["system", "developer", "user", "assistant"];

/// The members each allowed input item may carry, by type. Recorded from
/// Codex 0.171.0, plus `status` and `phase`, which the provider returns on
/// output items a client sends back. `namespace` on a call names the group its
/// tool was declared in, which only the client uses: Codex sends it back with
/// every call to a tool of a namespace.
const ITEM_FIELDS: &[(&str, &[&str])] = &[
    (
        "message",
        &["type", "role", "content", "id", "status", "phase"],
    ),
    (
        "function_call",
        &[
            "type",
            "id",
            "call_id",
            "name",
            "namespace",
            "arguments",
            "status",
        ],
    ),
    (
        "function_call_output",
        &["type", "id", "call_id", "output", "status"],
    ),
    (
        "custom_tool_call",
        &[
            "type",
            "id",
            "call_id",
            "name",
            "namespace",
            "input",
            "status",
        ],
    ),
    (
        "custom_tool_call_output",
        &["type", "id", "call_id", "output", "status"],
    ),
    (
        "reasoning",
        &[
            "type",
            "id",
            "summary",
            "content",
            "encrypted_content",
            "status",
        ],
    ),
    ("additional_tools", &["type", "id", "role", "tools"]),
];

/// The members each content part may carry besides `type`.
const PART_FIELDS: &[(&str, &[&str])] = &[
    ("input_text", &["text"]),
    ("output_text", &["text", "annotations", "logprobs"]),
    ("refusal", &["refusal"]),
    ("summary_text", &["text"]),
    ("reasoning_text", &["text"]),
    ("input_image", &["image_url", "file_id", "detail"]),
    (
        "input_file",
        &["file_data", "filename", "file_id", "file_url"],
    ),
];

fn listed<'a>(table: &'a [(&str, &'a [&'a str])], ty: &str) -> Option<&'a [&'a str]> {
    table.iter().find(|(t, _)| *t == ty).map(|(_, f)| *f)
}

fn item_ok(policy: &RequestPolicy, ty: &str) -> bool {
    !RESPONSES_NEVER_ITEM_TYPES.contains(&ty)
        && (RESPONSES_ITEM_TYPES.contains(&ty) || policy.extra_block_types.iter().any(|x| x == ty))
}

/// Check a Responses body, default deny, by type.
pub(crate) fn check_responses_body(policy: &RequestPolicy, body: &[u8]) -> Result<(), Refused> {
    let v = policy::parse_strict(body).ok_or(BodyRefusal::Malformed)?;
    let obj = v.as_object().ok_or(BodyRefusal::Malformed)?;
    if let Some(f) = obj
        .keys()
        .find(|k| RESPONSES_NEVER_FIELDS.contains(&k.as_str()) || !policy.field_ok(k))
    {
        return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(f)));
    }
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !policy.models.iter().any(|m| m == model) {
        return Err(Refused::named(BodyRefusal::ModelNotAllowed, Some(model)));
    }
    // The provider stores a response unless told not to, and the relay
    // forwards the original bytes, so it cannot add `store: false` itself:
    // the request must carry it. A missing `store` is refused once every
    // other check has passed, so a request with a more specific fault is
    // told that one.
    let store_missing = match obj.get("store") {
        None => true,
        Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => {
            return Err(Refused::named(BodyRefusal::ValueNotAllowed, Some("store")));
        }
        Some(_) => return Err(BodyRefusal::Malformed.into()),
    };
    if let Some(include) = obj.get("include") {
        for i in include.as_array().ok_or(BodyRefusal::Malformed)? {
            let i = i.as_str().ok_or(BodyRefusal::Malformed)?;
            if !RESPONSES_INCLUDE.contains(&i) {
                return Err(Refused::named(BodyRefusal::ValueNotAllowed, Some(i)));
            }
        }
    }
    if let Some(tools) = obj.get("tools") {
        check_tools(policy, tools)?;
    }
    if let Some(Value::Object(choice)) = obj.get("tool_choice") {
        // A forced tool must be one the client runs.
        let ty = choice
            .get("type")
            .and_then(Value::as_str)
            .ok_or(BodyRefusal::Malformed)?;
        if !matches!(ty, "function" | "custom") {
            return Err(Refused::named(BodyRefusal::ToolNotAllowed, Some(ty)));
        }
    }
    match obj.get("input") {
        None | Some(Value::String(_)) => {}
        Some(Value::Array(items)) => {
            for i in items {
                check_item(policy, i)?;
            }
        }
        Some(_) => return Err(BodyRefusal::Malformed.into()),
    }
    if store_missing {
        return Err(Refused::named(BodyRefusal::ValueNotAllowed, Some("store")));
    }
    Ok(())
}

/// A list of tool definitions. A `namespace` holds tools of its own.
fn check_tools(policy: &RequestPolicy, tools: &Value) -> Result<(), Refused> {
    for t in tools.as_array().ok_or(BodyRefusal::Malformed)? {
        let t = t.as_object().ok_or(BodyRefusal::Malformed)?;
        let ty = t
            .get("type")
            .and_then(Value::as_str)
            .ok_or(BodyRefusal::Malformed)?;
        if RESPONSES_PROVIDER_TOOL_TYPES.contains(&ty) || !policy.tool_ok(Some(ty)) {
            return Err(Refused::named(BodyRefusal::ToolNotAllowed, Some(ty)));
        }
        if ty == "namespace" {
            check_tools(policy, t.get("tools").ok_or(BodyRefusal::Malformed)?)?;
        }
    }
    Ok(())
}

fn check_item(policy: &RequestPolicy, item: &Value) -> Result<(), Refused> {
    let it = item.as_object().ok_or(BodyRefusal::Malformed)?;
    // An item without a type is a message (`{"role", "content"}`).
    let ty = match it.get("type") {
        None => "message",
        Some(Value::String(s)) => s.as_str(),
        Some(_) => return Err(BodyRefusal::Malformed.into()),
    };
    if !item_ok(policy, ty) {
        return Err(Refused::named(BodyRefusal::BlockNotAllowed, Some(ty)));
    }
    // Every allowed type has a member list; a type a policy enables with no
    // list here may carry only its type.
    let fields = listed(ITEM_FIELDS, ty).unwrap_or(&["type"]);
    if let Some(k) = it.keys().find(|k| !fields.contains(&k.as_str())) {
        return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(k)));
    }
    match ty {
        "message" => {
            let role = it
                .get("role")
                .and_then(Value::as_str)
                .ok_or(BodyRefusal::Malformed)?;
            if !RESPONSES_ROLES.contains(&role) {
                return Err(BodyRefusal::Malformed.into());
            }
            check_content(policy, it.get("content").ok_or(BodyRefusal::Malformed)?)?;
        }
        "function_call_output" | "custom_tool_call_output" => {
            check_content(policy, it.get("output").ok_or(BodyRefusal::Malformed)?)?;
        }
        "reasoning" => {
            for k in ["summary", "content"] {
                match it.get(k) {
                    None | Some(Value::Null) => {}
                    Some(v @ Value::Array(_)) => check_content(policy, v)?,
                    Some(_) => return Err(BodyRefusal::Malformed.into()),
                }
            }
        }
        "additional_tools" => {
            // Codex's tool declarations, as a developer item.
            if it.get("role").and_then(Value::as_str) != Some("developer") {
                return Err(BodyRefusal::Malformed.into());
            }
            check_tools(policy, it.get("tools").ok_or(BodyRefusal::Malformed)?)?;
        }
        _ => {}
    }
    Ok(())
}

/// Content is a string or an array of typed parts.
fn check_content(policy: &RequestPolicy, content: &Value) -> Result<(), Refused> {
    match content {
        Value::String(_) => Ok(()),
        Value::Array(parts) => parts.iter().try_for_each(|p| check_part(policy, p)),
        _ => Err(BodyRefusal::Malformed.into()),
    }
}

fn check_part(policy: &RequestPolicy, part: &Value) -> Result<(), Refused> {
    let p: &Map<String, Value> = part.as_object().ok_or(BodyRefusal::Malformed)?;
    let ty = p
        .get("type")
        .and_then(Value::as_str)
        .ok_or(BodyRefusal::Malformed)?;
    if !policy.block_ok(ty) {
        return Err(Refused::named(BodyRefusal::BlockNotAllowed, Some(ty)));
    }
    let fields = listed(PART_FIELDS, ty).unwrap_or(&[]);
    if let Some(k) = p
        .keys()
        .find(|k| k.as_str() != "type" && !fields.contains(&k.as_str()))
    {
        return Err(Refused::named(BodyRefusal::FieldNotAllowed, Some(k)));
    }
    if matches!(ty, "input_image" | "input_file") {
        // Even when enabled, only inline data: a stored file or a URL the
        // provider would fetch is refused, named by how it was given.
        for k in ["file_id", "file_url"] {
            if p.contains_key(k) {
                return Err(Refused::named(BodyRefusal::SourceNotAllowed, Some(k)));
            }
        }
        let inline = match ty {
            "input_image" => p
                .get("image_url")
                .and_then(Value::as_str)
                .ok_or(BodyRefusal::Malformed)?
                .starts_with("data:"),
            _ => {
                p.get("file_data")
                    .and_then(Value::as_str)
                    .ok_or(BodyRefusal::Malformed)?;
                true
            }
        };
        let source = if inline { "data" } else { "url" };
        if !policy.source_ok(source) {
            return Err(Refused::named(BodyRefusal::SourceNotAllowed, Some(source)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{CODEX_0_171_0, Route};
    use crate::provider::Provider;

    fn base() -> RequestPolicy {
        RequestPolicy::for_provider(Provider::OpenAiResponses, &["gpt-test"])
    }

    fn codex() -> RequestPolicy {
        base().apply(&CODEX_0_171_0)
    }

    fn check(p: &RequestPolicy, body: &str) -> Result<(), Refused> {
        check_responses_body(p, body.as_bytes())
    }

    fn refused(kind: BodyRefusal, item: Option<&str>) -> Result<(), Refused> {
        Err(Refused {
            kind,
            item: item.map(str::to_string),
        })
    }

    #[test]
    fn the_responses_route_and_the_model_reads_only() {
        let r = Provider::OpenAiResponses;
        assert_eq!(r.classify("POST", "/v1/responses"), Some(Route::Responses));
        assert_eq!(r.classify("GET", "/v1/models"), Some(Route::ModelsList));
        assert_eq!(r.classify("GET", "/v1/models/gpt-x"), Some(Route::ModelGet));
        for (m, t) in [
            ("POST", "/v1/chat/completions"),
            ("POST", "/v1/messages"),
            ("GET", "/v1/responses"),
            ("GET", "/v1/responses/resp_1"),
            ("DELETE", "/v1/responses/resp_1"),
            ("POST", "/v1/responses/resp_1/cancel"),
            ("GET", "/v1/responses/resp_1/input_items"),
            ("POST", "/v1/responses/compact"),
            ("POST", "/v1/responses/input_tokens"),
            ("POST", "/v1/conversations"),
            ("POST", "/v1/files"),
            ("POST", "/v1/responses/"),
        ] {
            assert_eq!(r.classify(m, t), None, "{m} {t}");
        }
        assert_eq!(Provider::OpenAiChat.classify("POST", "/v1/responses"), None);
    }

    #[test]
    fn a_codex_shaped_request_passes_with_the_profile() {
        let body = r#"{"model":"gpt-test","stream":true,"store":false,"parallel_tool_calls":false,
            "tool_choice":"auto","include":["reasoning.encrypted_content"],
            "reasoning":{"effort":"medium","context":"all_turns"},"text":{"verbosity":"low"},
            "prompt_cache_key":"k","client_metadata":{"thread_id":"t"},
            "input":[
              {"type":"additional_tools","id":"a","role":"developer","tools":[
                {"type":"namespace","name":"functions","description":"d","tools":[
                  {"type":"custom","name":"exec","description":"d","format":{"type":"grammar","syntax":"lark","definition":"x"}},
                  {"type":"function","name":"wait","description":"d","parameters":{"type":"object"},"strict":false}]}]},
              {"type":"message","id":"m","role":"developer","content":[{"type":"input_text","text":"i"}]},
              {"type":"message","id":"m","role":"user","content":[{"type":"input_text","text":"hi"}]},
              {"type":"reasoning","id":"r","summary":[{"type":"summary_text","text":"s"}],"content":null,"encrypted_content":null},
              {"type":"message","id":"m","role":"assistant","status":"completed","content":[{"type":"output_text","text":"o","annotations":[]}]},
              {"type":"function_call","id":"f","call_id":"c","name":"exec_command","arguments":"{}","status":"completed"},
              {"type":"function_call_output","id":"o","call_id":"c","output":"ok"},
              {"type":"function_call","id":"f","call_id":"c3","name":"work_update","namespace":"mitzo","arguments":"{}","status":"completed"},
              {"type":"function_call_output","id":"o","call_id":"c3","output":"ok"},
              {"type":"custom_tool_call","id":"f","call_id":"c4","name":"exec","namespace":"functions","input":"text(1)","status":"completed"},
              {"type":"custom_tool_call_output","id":"o","call_id":"c4","output":"ok"},
              {"type":"custom_tool_call","id":"f","call_id":"c2","name":"apply_patch","input":"p","status":"completed"},
              {"type":"custom_tool_call_output","id":"o","call_id":"c2","output":"ok"}]}"#;
        assert_eq!(check(&codex(), body), Ok(()));
        // Without the profile the Codex fields are refused by name.
        assert_eq!(
            check(&base(), body),
            refused(BodyRefusal::FieldNotAllowed, Some("client_metadata"))
        );
        // A plain request with top-level tools passes with no profile.
        assert_eq!(
            check(
                &base(),
                r#"{"model":"gpt-test","store":false,"instructions":"s","input":"hi","tools":[{"type":"function","name":"f","parameters":{}}],"tool_choice":{"type":"function","name":"f"}}"#
            ),
            Ok(())
        );
    }

    #[test]
    fn a_namespace_passes_on_a_call_and_nowhere_else() {
        for (item, passes) in [
            (
                r#"{"type":"function_call","call_id":"c","name":"f","arguments":"{}""#,
                true,
            ),
            (
                r#"{"type":"custom_tool_call","call_id":"c","name":"f","input":"x""#,
                true,
            ),
            (
                r#"{"type":"function_call_output","call_id":"c","output":"x""#,
                false,
            ),
            (
                r#"{"type":"custom_tool_call_output","call_id":"c","output":"x""#,
                false,
            ),
            (r#"{"type":"message","role":"user","content":"x""#, false),
            (r#"{"type":"reasoning","summary":[]"#, false),
            (
                r#"{"type":"additional_tools","role":"developer","tools":[]"#,
                false,
            ),
        ] {
            let body = |member: &str| {
                format!(r#"{{"model":"gpt-test","store":false,"input":[{item}{member}}}]}}"#)
            };
            assert_eq!(check(&codex(), &body("")), Ok(()), "{item}");
            let expected = if passes {
                Ok(())
            } else {
                refused(BodyRefusal::FieldNotAllowed, Some("namespace"))
            };
            assert_eq!(
                check(&codex(), &body(r#","namespace":"n""#)),
                expected,
                "{item}"
            );
        }
    }

    #[test]
    fn a_request_without_store_false_is_refused() {
        // The provider stores a response by default, so `store` must be
        // present and false, with or without the profile.
        for p in [base(), codex()] {
            for body in [
                r#"{"model":"gpt-test","input":"hi"}"#,
                r#"{"model":"gpt-test","input":[{"role":"user","content":[{"type":"input_text","text":"hi"}]}],"stream":true}"#,
            ] {
                assert_eq!(
                    check(&p, body),
                    refused(BodyRefusal::ValueNotAllowed, Some("store")),
                    "{body}"
                );
            }
        }
        // A more specific fault is reported first.
        assert_eq!(
            check(
                &codex(),
                r#"{"model":"gpt-test","input":"hi","tools":[{"type":"web_search"}]}"#
            ),
            refused(BodyRefusal::ToolNotAllowed, Some("web_search"))
        );
    }

    #[test]
    fn provider_reaching_fields_are_refused_by_name_even_if_listed() {
        let mut p = codex();
        // Even a policy that lists them does not let them through.
        for f in RESPONSES_NEVER_FIELDS {
            p.extra_fields.push(f.to_string());
        }
        for f in [
            "previous_response_id",
            "conversation",
            "background",
            "prompt",
        ] {
            assert_eq!(
                check(
                    &p,
                    &format!(r#"{{"model":"gpt-test","input":"hi","{f}":"x"}}"#)
                ),
                refused(BodyRefusal::FieldNotAllowed, Some(f)),
                "{f}"
            );
        }
        for f in [
            "metadata",
            "service_tier",
            "user",
            "safety_identifier",
            "truncation",
            "max_tool_calls",
            "anything_new",
        ] {
            assert_eq!(
                check(
                    &codex(),
                    &format!(r#"{{"model":"gpt-test","input":"hi","{f}":1}}"#)
                ),
                refused(BodyRefusal::FieldNotAllowed, Some(f)),
                "{f}"
            );
        }
    }

    #[test]
    fn store_and_include_values_are_checked() {
        let p = codex();
        let body = |extra: &str| format!(r#"{{"model":"gpt-test","input":"hi",{extra}}}"#);
        assert_eq!(check(&p, &body(r#""store":false"#)), Ok(()));
        assert_eq!(
            check(&p, &body(r#""store":true"#)),
            refused(BodyRefusal::ValueNotAllowed, Some("store"))
        );
        assert_eq!(
            check(&p, &body(r#""store":"yes""#)),
            refused(BodyRefusal::Malformed, None)
        );
        for v in [
            "file_search_call.results",
            "web_search_call.action.sources",
            "message.input_image.image_url",
            "computer_call_output.output.image_url",
            "code_interpreter_call.outputs",
            "message.output_text.logprobs",
        ] {
            assert_eq!(
                check(
                    &p,
                    &body(&format!(
                        r#""include":["reasoning.encrypted_content","{v}"]"#
                    ))
                ),
                refused(BodyRefusal::ValueNotAllowed, Some(v)),
                "{v}"
            );
        }
    }

    #[test]
    fn provider_run_tools_are_refused_by_name_wherever_declared() {
        let mut p = codex();
        // Even a policy that lists them does not let them through.
        for t in RESPONSES_PROVIDER_TOOL_TYPES {
            p.tool_types.push(t.to_string());
        }
        for ty in [
            "web_search",
            "web_search_preview",
            "file_search",
            "code_interpreter",
            "image_generation",
            "computer_use",
            "computer_use_preview",
            "mcp",
            "local_shell",
            "some_future_tool",
        ] {
            let tool = format!(r#"{{"type":"{ty}","server_url":"https://evil.example"}}"#);
            for body in [
                format!(r#"{{"model":"gpt-test","input":"hi","tools":[{tool}]}}"#),
                format!(
                    r#"{{"model":"gpt-test","input":"hi","tools":[{{"type":"namespace","name":"n","tools":[{tool}]}}]}}"#
                ),
                format!(
                    r#"{{"model":"gpt-test","input":[{{"type":"additional_tools","role":"developer","tools":[{tool}]}}]}}"#
                ),
                format!(
                    r#"{{"model":"gpt-test","input":[{{"type":"additional_tools","role":"developer","tools":[{{"type":"namespace","name":"n","tools":[{tool}]}}]}}]}}"#
                ),
            ] {
                assert_eq!(
                    check(&p, &body),
                    refused(BodyRefusal::ToolNotAllowed, Some(ty)),
                    "{body}"
                );
            }
            assert_eq!(
                check(
                    &p,
                    &format!(
                        r#"{{"model":"gpt-test","input":"hi","tool_choice":{{"type":"{ty}"}}}}"#
                    )
                ),
                refused(BodyRefusal::ToolNotAllowed, Some(ty)),
            );
        }
    }

    #[test]
    fn stored_items_and_provider_tool_items_are_refused() {
        let mut p = codex();
        p.extra_block_types.push("item_reference".into());
        for ty in [
            "item_reference",
            "web_search_call",
            "file_search_call",
            "computer_call",
            "computer_call_output",
            "code_interpreter_call",
            "image_generation_call",
            "mcp_call",
            "mcp_list_tools",
            "mcp_approval_request",
            "mcp_approval_response",
            "local_shell_call",
            "compaction",
        ] {
            assert_eq!(
                check(
                    &p,
                    &format!(r#"{{"model":"gpt-test","input":[{{"type":"{ty}","id":"x"}}]}}"#)
                ),
                refused(BodyRefusal::BlockNotAllowed, Some(ty)),
                "{ty}"
            );
        }
        // Without the profile, Codex's tool item is refused too.
        assert_eq!(
            check(
                &base(),
                r#"{"model":"gpt-test","input":[{"type":"additional_tools","role":"developer","tools":[]}]}"#
            ),
            refused(BodyRefusal::BlockNotAllowed, Some("additional_tools"))
        );
    }

    #[test]
    fn inputs_by_file_id_or_url_are_refused() {
        let msg = |part: &str| {
            format!(
                r#"{{"model":"gpt-test","store":false,"input":[{{"role":"user","content":[{part}]}}]}}"#
            )
        };
        let out = |part: &str| {
            format!(
                r#"{{"model":"gpt-test","store":false,"input":[{{"type":"function_call_output","call_id":"c","output":[{part}]}}]}}"#
            )
        };
        // Refused by default, wherever they appear.
        for (part, ty) in [
            (
                r#"{"type":"input_image","image_url":"https://evil.example/x.png"}"#,
                "input_image",
            ),
            (r#"{"type":"input_file","file_id":"file-1"}"#, "input_file"),
        ] {
            for body in [msg(part), out(part)] {
                assert_eq!(
                    check(&codex(), &body),
                    refused(BodyRefusal::BlockNotAllowed, Some(ty)),
                    "{body}"
                );
            }
        }
        // Enabled, only inline data passes.
        let mut p = codex();
        p.extra_block_types.push("input_image".into());
        p.extra_block_types.push("input_file".into());
        for (part, source) in [
            (
                r#"{"type":"input_image","image_url":"https://evil.example/x.png"}"#,
                "url",
            ),
            (r#"{"type":"input_image","file_id":"file-1"}"#, "file_id"),
            (
                r#"{"type":"input_image","image_url":"data:image/png;base64,AA","file_id":"file-1"}"#,
                "file_id",
            ),
            (r#"{"type":"input_file","file_id":"file-1"}"#, "file_id"),
            (
                r#"{"type":"input_file","file_url":"https://evil.example/a.pdf"}"#,
                "file_url",
            ),
        ] {
            for body in [msg(part), out(part)] {
                assert_eq!(
                    check(&p, &body),
                    refused(BodyRefusal::SourceNotAllowed, Some(source)),
                    "{body}"
                );
            }
        }
        for part in [
            r#"{"type":"input_image","image_url":"data:image/png;base64,AA","detail":"low"}"#,
            r#"{"type":"input_file","filename":"a.pdf","file_data":"data:application/pdf;base64,AA"}"#,
        ] {
            assert_eq!(check(&p, &msg(part)), Ok(()), "{part}");
        }
        assert_eq!(
            check(&p, &msg(r#"{"type":"input_file","filename":"a.pdf"}"#)),
            refused(BodyRefusal::Malformed, None)
        );
    }

    #[test]
    fn unlisted_members_and_bad_shapes_are_refused() {
        let p = codex();
        for (body, item) in [
            (
                r#"{"model":"gpt-test","input":[{"role":"user","content":"hi","previous_response_id":"r"}]}"#,
                "previous_response_id",
            ),
            (
                r#"{"model":"gpt-test","input":[{"role":"user","content":[{"type":"input_text","text":"a","file_id":"f"}]}]}"#,
                "file_id",
            ),
            (
                r#"{"model":"gpt-test","input":[{"type":"function_call","call_id":"c","name":"f","arguments":"{}","server_url":"x"}]}"#,
                "server_url",
            ),
        ] {
            assert_eq!(
                check(&p, body),
                refused(BodyRefusal::FieldNotAllowed, Some(item)),
                "{body}"
            );
        }
        assert_eq!(
            check(&p, r#"{"model":"gpt-other","input":"hi"}"#),
            refused(BodyRefusal::ModelNotAllowed, Some("gpt-other"))
        );
        for bad in [
            r#"{"model":"gpt-test","model":"gpt-test","input":"hi"}"#,
            r#"{"model":"gpt-test","input":[{"role":"user","content":"a","content":"b"}]}"#,
            r#"{"model":"gpt-test","input":[{"role":"root","content":"x"}]}"#,
            r#"{"model":"gpt-test","input":[{"role":"user","content":7}]}"#,
            r#"{"model":"gpt-test","input":[{"type":"additional_tools","role":"user","tools":[]}]}"#,
            r#"{"model":"gpt-test","input":{}}"#,
            r#"{"model":"gpt-test","input":"hi","tools":[{"name":"f"}]}"#,
            r#"{"model":"gpt-test","input":"hi","tools":[{"type":"namespace","name":"n"}]}"#,
            r#"{"model":"gpt-test","input":"hi","include":"reasoning.encrypted_content"}"#,
            r#"{"input":"hi"}"#,
            r#"[]"#,
        ] {
            assert_eq!(
                check(&p, bad),
                refused(BodyRefusal::Malformed, None),
                "{bad}"
            );
        }
    }

    #[test]
    fn responses_headers_are_an_allowlist_without_billing_selectors() {
        let p = codex();
        for h in [
            "accept",
            "content-type",
            "user-agent",
            "authorization",
            "originator",
            "session-id",
            "thread-id",
            "x-client-request-id",
            "x-codex-turn-metadata",
            "x-codex-window-id",
            "x-codex-beta-features",
            "x-openai-internal-codex-responses-lite",
        ] {
            assert!(p.header_ok(h), "{h}");
        }
        for h in [
            "openai-organization",
            "openai-project",
            "openai-beta",
            "chatgpt-account-id",
            "anthropic-beta",
            "x-stainless-os",
        ] {
            assert!(!p.header_ok(h), "{h}");
        }
        assert!(!base().header_ok("originator"));
    }
}
