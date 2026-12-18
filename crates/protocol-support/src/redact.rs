//! Keeping credentials out of `Debug` output.
//!
//! A harness protocol can carry credentials: API keys and tokens a host
//! sends at sign-in, tokens it returns when the harness asks for fresh ones.
//! The wire encoding must carry them, but a message printed for debugging
//! must not. The codecs print the JSON of their messages through
//! [`Redacted`], which replaces the value of every member whose name looks
//! like a credential ([`is_credential_key`]) with [`REDACTED`], at any
//! depth. Encoding is unaffected.

use serde_json::{Map, Value};

/// What a credential's value is replaced with.
pub const REDACTED: &str = "<redacted>";

/// Whether a member named `key` holds a credential: compared without case,
/// `_` or `-`, a name ending in `token` (`accessToken`, `refresh_token`,
/// `token`), or containing `apikey`, `secret`, `password`, `authorization`
/// or `credential`. Broad on purpose: hiding a harmless value in debug
/// output costs little.
pub fn is_credential_key(key: &str) -> bool {
    let k: String = key
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect();
    k.ends_with("token")
        || [
            "apikey",
            "secret",
            "password",
            "authorization",
            "credential",
        ]
        .iter()
        .any(|w| k.contains(w))
}

/// `v` with the value of every credential member replaced, at any depth.
pub fn redact_value(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(redact_map(m)),
        Value::Array(a) => Value::Array(a.iter().map(redact_value).collect()),
        other => other.clone(),
    }
}

/// [`redact_value`] for an object's members.
pub fn redact_map(m: &Map<String, Value>) -> Map<String, Value> {
    m.iter()
        .map(|(k, v)| {
            let v = if is_credential_key(k) {
                Value::String(REDACTED.into())
            } else {
                redact_value(v)
            };
            (k.clone(), v)
        })
        .collect()
}

/// A line as it may be printed: if it is JSON, with its credentials
/// replaced; if it is not JSON and names something that looks like a
/// credential, withheld (only its length is shown); otherwise as it is.
pub fn redact_line(line: &str) -> String {
    match serde_json::from_str::<Value>(line) {
        Ok(v) => redact_value(&v).to_string(),
        Err(_) => {
            let lower = line.to_lowercase();
            let suspicious = [
                "token",
                "apikey",
                "api_key",
                "secret",
                "password",
                "authorization",
            ]
            .iter()
            .any(|w| lower.contains(w));
            if suspicious {
                format!(
                    "<{} bytes, not JSON, may hold a credential: withheld>",
                    line.len()
                )
            } else {
                line.to_string()
            }
        }
    }
}

/// Prints a JSON value with its credentials replaced.
pub struct Redacted<'a>(pub &'a Value);

impl std::fmt::Debug for Redacted<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", redact_value(self.0))
    }
}

/// Prints an object's members with their credentials replaced.
pub struct RedactedMap<'a>(pub &'a Map<String, Value>);

impl std::fmt::Debug for RedactedMap<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", Value::Object(redact_map(self.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn credential_members_are_replaced_at_any_depth() {
        let v = json!({"type": "apiKey", "apiKey": "k1", "nested": [{"accessToken": "t1",
            "chatgpt_account_id": "acct", "refresh-token": "r1", "token": "t2"}],
            "headers": {"Authorization": "Bearer b1"}, "tokensUsed": 5});
        let r = redact_value(&v).to_string();
        for secret in ["k1", "t1", "r1", "t2", "b1"] {
            assert!(!r.contains(secret), "{secret} in {r}");
        }
        // Not credentials: kept.
        assert!(r.contains("acct") && r.contains("\"tokensUsed\":5") && r.contains("apiKey\""));
    }

    #[test]
    fn lines_are_redacted_or_withheld() {
        assert!(!redact_line(r#"{"accessToken":"t1"}"#).contains("t1"));
        let broken = r#"{"accessToken":"t1""#;
        assert!(!redact_line(broken).contains("t1"));
        assert_eq!(redact_line("{oops"), "{oops");
    }

    #[test]
    fn redacted_prints_without_the_secret() {
        let v = json!({"password": "p1"});
        assert_eq!(
            format!("{:?}", Redacted(&v)),
            r#"{"password":"<redacted>"}"#
        );
    }
}
