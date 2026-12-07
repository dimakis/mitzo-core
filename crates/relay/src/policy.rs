//! The method, path and model allowlists. See the crate policy, section 3.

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
}

impl Route {
    /// The route as logged. Never contains agent-supplied text.
    pub fn label(self) -> &'static str {
        match self {
            Route::Messages => "/v1/messages",
            Route::CountTokens => "/v1/messages/count_tokens",
            Route::ModelsList => "/v1/models",
            Route::ModelGet => "/v1/models/{id}",
        }
    }

    /// Whether the request body names a model the model policy must check.
    pub fn carries_model(self) -> bool {
        matches!(self, Route::Messages | Route::CountTokens)
    }
}

/// Which models may be requested.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPolicy {
    /// Any model the credential can use.
    Any,
    /// Only these exact model identifiers.
    Only(Vec<String>),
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

/// Match an origin-form request against the allowlist.
pub(crate) fn classify(method: &str, target: &str) -> Option<Route> {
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
    match (method, path) {
        ("POST", "/v1/messages") => Some(Route::Messages),
        ("POST", "/v1/messages/count_tokens") => Some(Route::CountTokens),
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

/// Why a body failed the model policy.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ModelCheck {
    Allowed,
    NotAllowed,
    Unreadable,
}

pub(crate) fn check_model(policy: &ModelPolicy, body: &[u8]) -> ModelCheck {
    let ModelPolicy::Only(models) = policy else {
        return ModelCheck::Allowed;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return ModelCheck::Unreadable;
    };
    match v.get("model").and_then(|m| m.as_str()) {
        Some(m) if models.iter().any(|a| a == m) => ModelCheck::Allowed,
        Some(_) => ModelCheck::NotAllowed,
        None => ModelCheck::Unreadable,
    }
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

    #[test]
    fn model_policy() {
        let only = ModelPolicy::Only(vec!["claude-haiku-5-5".into()]);
        assert_eq!(
            check_model(&only, br#"{"model":"claude-haiku-5-5"}"#),
            ModelCheck::Allowed
        );
        assert_eq!(
            check_model(&only, br#"{"model":"claude-opus-5-5"}"#),
            ModelCheck::NotAllowed
        );
        assert_eq!(
            check_model(&only, br#"{"messages":[]}"#),
            ModelCheck::Unreadable
        );
        assert_eq!(check_model(&only, b"not json"), ModelCheck::Unreadable);
        assert_eq!(
            check_model(&ModelPolicy::Any, b"not json"),
            ModelCheck::Allowed
        );
    }
}
