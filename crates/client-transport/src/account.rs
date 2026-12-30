//! `account.add_key` on the client wire, version 1
//! (`schemas/client/v1/account-methods.schema.json`; kernel note revision
//! 24, section 4.3, rule `ENROL-key`): the owner adds an API key from a
//! client.
//!
//! It is not a command: it has no command ID, receipt, digest, record or
//! event. **Nothing here says any of the value.** Its type prints as
//! redacted and is cleared when dropped, and a refusal has no free text. The
//! params are read by hand, because the JSON reader's own error messages
//! quote what they could not read.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize;

use crate::wipe::Wiped;
use crate::wire::LABEL_MAX;

/// The method's name.
pub const ADD_KEY: &str = "account.add_key";

/// The longest account label, in characters.
pub const ACCOUNT_LABEL_MAX: usize = 64;
/// The most models a key can be added with.
pub const MODELS_MAX: usize = 64;
/// The longest value, in characters: the longest the relay enrols.
pub const VALUE_MAX: usize = 4096;

/// The credential kinds a client may add.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApiKeyKind {
    /// An Anthropic API key.
    #[serde(rename = "anthropic-api-key")]
    Anthropic,
    /// An OpenAI API key.
    #[serde(rename = "openai-api-key")]
    OpenAi,
}

impl ApiKeyKind {
    /// Every kind, in schema order.
    pub const ALL: [Self; 2] = [Self::Anthropic, Self::OpenAi];

    /// The kind's name on the wire and in the custodian's store.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic-api-key",
            Self::OpenAi => "openai-api-key",
        }
    }
}

/// The key itself. It prints as redacted, is cleared when dropped and has no
/// way to be compared or displayed; [`expose`](Self::expose) is for the
/// custodian.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyValue(String);

impl KeyValue {
    /// Wraps a value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for KeyValue {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for KeyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// `account.add_key`'s params.
#[derive(Debug, Clone, Serialize)]
pub struct AddKeyParams {
    /// The account's label.
    pub label: String,
    /// The key's kind.
    pub kind: ApiKeyKind,
    /// The models the owner says it allows; absent if none are named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    /// The key.
    pub value: KeyValue,
}

impl AddKeyParams {
    /// Reads a request's params, and clears them. A refusal names the member
    /// at fault and says nothing of what was in it.
    ///
    /// Whether the value's prefix contradicts its kind is the custodian's to
    /// check: it knows the prefixes.
    pub fn decode(params: Value) -> Result<Self, AddKeyRefusal> {
        let params = Wiped::new(params);
        let Value::Object(o) = &*params else {
            return Err(AddKeyRefusal::invalid(None));
        };
        let refused = |m| AddKeyRefusal::invalid(Some(m));
        let text = |name: &str| o.get(name).and_then(Value::as_str);
        let label = text("label")
            .filter(|s| is_account_label(s))
            .ok_or_else(|| refused(Member::Label))?;
        let kind = text("kind")
            .and_then(|s| ApiKeyKind::ALL.into_iter().find(|k| k.as_str() == s))
            .ok_or_else(|| refused(Member::Kind))?;
        let models = match o.get("models") {
            None => None,
            Some(v) => Some(
                v.as_array()
                    .and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
                    .filter(|m| are_models(m))
                    .ok_or_else(|| refused(Member::Models))?,
            ),
        };
        let value = text("value")
            .filter(|s| is_key_value(s))
            .ok_or_else(|| refused(Member::Value))?;
        if o.keys()
            .any(|k| !matches!(k.as_str(), "label" | "kind" | "models" | "value"))
        {
            return Err(AddKeyRefusal::invalid(None));
        }
        Ok(Self {
            label: label.to_owned(),
            kind,
            models: models.map(|m| m.into_iter().map(str::to_owned).collect()),
            value: KeyValue::new(value),
        })
    }
}

/// 1 to [`ACCOUNT_LABEL_MAX`] of `[A-Za-z0-9._-]`, not starting with a dot.
fn is_account_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= ACCOUNT_LABEL_MAX
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn are_models(m: &[&str]) -> bool {
    (1..=MODELS_MAX).contains(&m.len())
        && m.iter()
            .all(|x| (1..=LABEL_MAX).contains(&x.chars().count()))
        && m.iter().collect::<BTreeSet<_>>().len() == m.len()
}

/// 1 to [`VALUE_MAX`] printable ASCII characters, with no space.
fn is_key_value(s: &str) -> bool {
    (1..=VALUE_MAX).contains(&s.len()) && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// `account.add_key`'s result: the key is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddKeyResult {
    /// Whether a session opened now can use it. False: it is usable once the
    /// kernel's view of the accounts has been refreshed.
    pub ready: bool,
}

/// Which member was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Member {
    /// `label`.
    Label,
    /// `kind`.
    Kind,
    /// `models`.
    Models,
    /// `value`.
    Value,
}

/// Why no key was added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddKeyRefusalCode {
    /// The params do not fit the schema, or the value's prefix contradicts
    /// its kind.
    Invalid,
    /// The caller is not the owner.
    Forbidden,
    /// There is an account under the label, and it is unchanged.
    LabelInUse,
    /// The custodian says it wrote nothing.
    StoreFailed,
    /// It is not known whether the key was saved.
    StoreUnknown,
}

/// The refusal, carried as the JSON-RPC error's data. It has no free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddKeyRefusal {
    /// Why.
    pub code: AddKeyRefusalCode,
    /// The member at fault; only with `invalid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<Member>,
}

impl AddKeyRefusal {
    /// `invalid`, and the member at fault when it is one.
    pub fn invalid(member: Option<Member>) -> Self {
        Self {
            code: AddKeyRefusalCode::Invalid,
            member,
        }
    }

    /// Any other code.
    pub fn bare(code: AddKeyRefusalCode) -> Self {
        Self { code, member: None }
    }

    /// The schema's tie between the two: only `invalid` names a member.
    pub fn check(&self) -> bool {
        self.member.is_none() || self.code == AddKeyRefusalCode::Invalid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A string that is in the value and must be nowhere else.
    const MARK: &str = "MARK-7f3a";

    #[test]
    fn nothing_printed_or_refused_has_any_of_the_value() {
        let value = format!("{MARK}-{}", "x".repeat(20));
        let ok = AddKeyParams::decode(
            json!({"label": "work", "kind": "openai-api-key", "value": value}),
        )
        .unwrap();
        assert_eq!(ok.value.expose(), value);
        assert!(!format!("{ok:?}").contains(MARK));

        // The value in each place a reader's own error message would quote.
        for params in [
            json!({"label": value, "kind": value, "value": value}),
            json!({"label": "work", "kind": value, "value": value}),
            json!({"label": "work", "kind": "openai-api-key", "value": {MARK: value}}),
            json!({"label": "work", "kind": "openai-api-key", "value": format!("{value} ")}),
            json!({"label": "work", "kind": "openai-api-key", "models": value, "value": value}),
            json!({"label": "work", "kind": "openai-api-key", "value": value, MARK: 1}),
            json!([value]),
        ] {
            let r = AddKeyParams::decode(params).unwrap_err();
            assert_eq!(r.code, AddKeyRefusalCode::Invalid);
            let said = format!("{r:?} {}", serde_json::to_string(&r).unwrap());
            assert!(!said.contains(MARK), "{said}");
        }
    }
}
