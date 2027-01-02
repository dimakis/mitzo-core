//! `account.add_key`, `account.replace_key` and `account.remove_key` on the
//! client wire, version 1 (`schemas/client/v1/account-methods.schema.json`;
//! kernel note revisions 24, 26 and 27, section 4.3, rules `ENROL-key`,
//! `ENROL-change` and `ENROL-unreadable`): the owner adds, replaces or removes
//! an API key from a client.
//!
//! None is a command: they have no command ID, receipt, digest, record or
//! event. **Nothing here says any of the value.** Its type prints as
//! redacted and is cleared when dropped, and a refusal has no free text. The
//! params are read by hand, because the JSON reader's own error messages
//! quote what they could not read.
//!
//! A replacement and a removal name the credential they change, so one that
//! is late or repeated is refused `stale`. An account whose file cannot be used
//! has no credential to name, and a removal names it by the word `unreadable`.

use std::collections::BTreeSet;
use std::fmt;

use mitzo_client_events::ids::InvalidValue;
use mitzo_client_events::{CredentialId, CredentialRef};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::Zeroize;

use crate::wipe::Wiped;
use crate::wire::{LABEL_MAX, present};

/// Adds an API key.
pub const ADD_KEY: &str = "account.add_key";
/// Puts a new API key under an account.
pub const REPLACE_KEY: &str = "account.replace_key";
/// Removes an account that is an API key.
pub const REMOVE_KEY: &str = "account.remove_key";

/// The longest account label, in characters.
pub const ACCOUNT_LABEL_MAX: usize = 64;
/// The most models a key can be given.
pub const MODELS_MAX: usize = 64;
/// The longest value, in characters: the longest the relay enrols.
pub const VALUE_MAX: usize = 4096;

/// The credential kinds a client may add, replace and remove.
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

/// What a removal names, and what `accounts.list` shows as an account's
/// credential (`state-methods.schema.json`, `account_credential`): a
/// credential, or the word `unreadable` for an account whose file cannot be
/// used (revision 27). A replacement never names the word, and no event has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum AccountCredential {
    /// The credential the account holds.
    Held(CredentialRef),
    /// The account is in the state `unreadable`.
    Unreadable,
}

impl AccountCredential {
    /// Reads an identifier, `none` or `unreadable`.
    pub fn new(s: &str) -> Result<Self, InvalidValue> {
        if s == "unreadable" {
            return Ok(Self::Unreadable);
        }
        CredentialRef::new(s)
            .map(Self::Held)
            .map_err(|_| InvalidValue {
                what: "credential",
                rule: "must be 'none', 'unreadable' or 32 lower-case hexadecimal digits",
            })
    }
}

impl From<CredentialRef> for AccountCredential {
    fn from(c: CredentialRef) -> Self {
        Self::Held(c)
    }
}

impl TryFrom<String> for AccountCredential {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        Self::new(&s)
    }
}

impl From<AccountCredential> for String {
    fn from(v: AccountCredential) -> String {
        v.to_string()
    }
}

impl fmt::Display for AccountCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Held(c) => c.fmt(f),
            Self::Unreadable => f.write_str("unreadable"),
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
        let label = label_of(o).ok_or_else(|| refused(Member::Label))?;
        let kind = text(o, "kind")
            .and_then(|s| ApiKeyKind::ALL.into_iter().find(|k| k.as_str() == s))
            .ok_or_else(|| refused(Member::Kind))?;
        let models = models_of(o).ok_or_else(|| refused(Member::Models))?;
        let value = value_of(o).ok_or_else(|| refused(Member::Value))?;
        if !only(o, &["label", "kind", "models", "value"]) {
            return Err(AddKeyRefusal::invalid(None));
        }
        Ok(Self {
            label,
            kind,
            models,
            value,
        })
    }
}

/// `account.replace_key`'s params.
#[derive(Debug, Clone, Serialize)]
pub struct ReplaceKeyParams {
    /// The account's label.
    pub label: String,
    /// The credential the owner was shown. If the account now holds another,
    /// the call is `stale`.
    pub credential: CredentialRef,
    /// The models the owner says the new key allows. Absent: the account's
    /// list stays as it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    /// The new key.
    pub value: KeyValue,
}

impl ReplaceKeyParams {
    /// Reads a request's params, and clears them, as
    /// [`AddKeyParams::decode`] does.
    pub fn decode(params: Value) -> Result<Self, ChangeKeyRefusal> {
        let params = Wiped::new(params);
        let Value::Object(o) = &*params else {
            return Err(ChangeKeyRefusal::invalid(None));
        };
        let refused = |m| ChangeKeyRefusal::invalid(Some(m));
        let label = label_of(o).ok_or_else(|| refused(ChangeMember::Label))?;
        let credential = credential_of(o).ok_or_else(|| refused(ChangeMember::Credential))?;
        let models = models_of(o).ok_or_else(|| refused(ChangeMember::Models))?;
        let value = value_of(o).ok_or_else(|| refused(ChangeMember::Value))?;
        if !only(o, &["label", "credential", "models", "value"]) {
            return Err(ChangeKeyRefusal::invalid(None));
        }
        Ok(Self {
            label,
            credential,
            models,
            value,
        })
    }
}

/// `account.remove_key`'s params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoveKeyParams {
    /// The account's label.
    pub label: String,
    /// The credential the owner was shown, or `unreadable`. If the account
    /// now holds another, or can be used after all, the call is `stale`.
    pub credential: AccountCredential,
}

impl RemoveKeyParams {
    /// Reads a request's params, and clears them: they hold no key, but one
    /// sent here by mistake is not repeated or kept either.
    pub fn decode(params: Value) -> Result<Self, ChangeKeyRefusal> {
        let params = Wiped::new(params);
        let Value::Object(o) = &*params else {
            return Err(ChangeKeyRefusal::invalid(None));
        };
        let refused = |m| ChangeKeyRefusal::invalid(Some(m));
        let label = label_of(o).ok_or_else(|| refused(ChangeMember::Label))?;
        let credential = text(o, "credential")
            .and_then(|s| AccountCredential::new(s).ok())
            .ok_or_else(|| refused(ChangeMember::Credential))?;
        if !only(o, &["label", "credential"]) {
            return Err(ChangeKeyRefusal::invalid(None));
        }
        Ok(Self { label, credential })
    }
}

fn text<'a>(o: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    o.get(name).and_then(Value::as_str)
}

/// Whether `o` has no member but these.
fn only(o: &Map<String, Value>, members: &[&str]) -> bool {
    o.keys().all(|k| members.contains(&k.as_str()))
}

fn label_of(o: &Map<String, Value>) -> Option<String> {
    text(o, "label")
        .filter(|s| is_account_label(s))
        .map(str::to_owned)
}

fn credential_of(o: &Map<String, Value>) -> Option<CredentialRef> {
    text(o, "credential").and_then(|s| CredentialRef::new(s).ok())
}

/// `Some(None)` if no models are named; `None` if what is there is not a
/// list of models.
fn models_of(o: &Map<String, Value>) -> Option<Option<Vec<String>>> {
    let Some(v) = o.get("models") else {
        return Some(None);
    };
    v.as_array()
        .and_then(|a| a.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
        .filter(|m| are_models(m))
        .map(|m| Some(m.into_iter().map(str::to_owned).collect()))
}

fn value_of(o: &Map<String, Value>) -> Option<KeyValue> {
    text(o, "value")
        .filter(|s| is_key_value(s))
        .map(KeyValue::new)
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
    /// The new credential's identifier (revision 26). Absent from a kernel
    /// before that revision.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential: Option<CredentialId>,
}

/// `account.replace_key`'s result: the key is replaced, durably.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplaceKeyResult {
    /// The new credential's identifier.
    pub credential: CredentialId,
}

/// `account.remove_key`'s result: the account is removed, durably.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveKeyResult {}

/// Which member of `account.add_key` was refused.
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

/// `account.add_key`'s refusal, carried as the JSON-RPC error's data. It has
/// no free text.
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

/// Which member of `account.replace_key` or `account.remove_key` was
/// refused. The second has only the first two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeMember {
    /// `label`.
    Label,
    /// `credential`.
    Credential,
    /// `models`.
    Models,
    /// `value`.
    Value,
}

/// Why a key was not replaced or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKeyRefusalCode {
    /// The params do not fit the schema, or the value's prefix contradicts
    /// the account's kind.
    Invalid,
    /// The caller is not the owner.
    Forbidden,
    /// There is no account under the label.
    AccountMissing,
    /// The account is not an API key: it is changed at the Mac.
    KindNotChangeable,
    /// The account holds another credential than the one named, or its file
    /// cannot be used and was not named so, or was and can be. It is
    /// unchanged.
    Stale,
    /// The custodian says it wrote nothing.
    StoreFailed,
    /// It is not known whether the change was made.
    StoreUnknown,
}

/// The refusal of `account.replace_key` and `account.remove_key`, carried as
/// the JSON-RPC error's data. It has no free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeKeyRefusal {
    /// Why.
    pub code: ChangeKeyRefusalCode,
    /// The member at fault; only with `invalid`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub member: Option<ChangeMember>,
}

impl ChangeKeyRefusal {
    /// `invalid`, and the member at fault when it is one.
    pub fn invalid(member: Option<ChangeMember>) -> Self {
        Self {
            code: ChangeKeyRefusalCode::Invalid,
            member,
        }
    }

    /// Any other code.
    pub fn bare(code: ChangeKeyRefusalCode) -> Self {
        Self { code, member: None }
    }

    /// The schema's tie between the two: only `invalid` names a member.
    pub fn check(&self) -> bool {
        self.member.is_none() || self.code == ChangeKeyRefusalCode::Invalid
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

    #[test]
    fn a_change_says_nothing_of_the_value_either() {
        // A slash, so that it is not a label either.
        let value = format!("{MARK}/{}", "x".repeat(20));
        let ok = ReplaceKeyParams::decode(
            json!({"label": "work", "credential": "none", "value": value}),
        )
        .unwrap();
        assert_eq!(ok.value.expose(), value);
        assert!(!format!("{ok:?}").contains(MARK));

        let replace = |v: Value| ReplaceKeyParams::decode(v).unwrap_err();
        let remove = |v: Value| RemoveKeyParams::decode(v).unwrap_err();
        use ChangeMember as M;
        for (r, member) in [
            (
                replace(json!({"label": value, "credential": "none", "value": value})),
                Some(M::Label),
            ),
            (
                replace(json!({"label": "work", "credential": value, "value": value})),
                Some(M::Credential),
            ),
            (
                replace(
                    json!({"label": "work", "credential": "none", "models": value, "value": value}),
                ),
                Some(M::Models),
            ),
            (
                replace(json!({"label": "work", "credential": "none", "value": [value]})),
                Some(M::Value),
            ),
            (
                replace(json!({"label": "work", "credential": "none", "value": value, MARK: 1})),
                None,
            ),
            (replace(json!(value)), None),
            (
                remove(json!({"label": value, "credential": "none"})),
                Some(M::Label),
            ),
            (
                remove(json!({"label": "work", "credential": value})),
                Some(M::Credential),
            ),
            (
                remove(json!({"label": "work", "credential": "none", "value": value})),
                None,
            ),
            (remove(json!([value])), None),
        ] {
            assert_eq!(r, ChangeKeyRefusal::invalid(member));
            let said = format!("{r:?} {}", serde_json::to_string(&r).unwrap());
            assert!(!said.contains(MARK), "{said}");
        }
    }
}
