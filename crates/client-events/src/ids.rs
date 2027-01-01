//! Identifiers, names, digests, origins and principals as they appear on the
//! client wire.
//!
//! Every identifier but a command's is a string the kernel chooses, and each
//! kind has one form, stated in `schemas/client/v1/common.schema.json`:
//!
//! | Kind | Form |
//! |---|---|
//! | [`SessionId`], [`ApprovalId`] | the kernel's number, in decimal: `7` |
//! | [`OperationId`] | `g<generation>.<n>`, both decimal: `g1.42` |
//! | [`TurnId`], [`SteerId`] | the input's 128 random bits as 32 lower-case hex digits |
//! | [`CommandId`] | the general `id` form; the caller chooses it |
//! | [`CredentialId`] | the credential's 128 random bits as 32 lower-case hex digits |
//! | [`Digest`] | `sha256:` and 64 lower-case hex digits |
//! | [`GitObject`] | 40 lower-case hex digits, not all zero |
//!
//! Numbers have no leading zeros and fit in 64 bits. Each type checks its
//! form when it is built or decoded, so a value that reached a client has the
//! form the schema states.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Why a string was refused as an identifier, name or digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidValue {
    /// What was being built, for example `session ID`.
    pub what: &'static str,
    /// The rule it broke.
    pub rule: &'static str,
}

impl fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid {}: {}", self.what, self.rule)
    }
}

impl std::error::Error for InvalidValue {}

/// The form of every kernel identifier: 1 to 128 characters, an ASCII letter
/// or digit first, then ASCII letters, digits, `.`, `_`, `:` or `-`.
fn check_id(what: &'static str, s: &str) -> Result<(), InvalidValue> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return Err(InvalidValue {
            what,
            rule: "must be 1 to 128 characters",
        });
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(InvalidValue {
            what,
            rule: "must start with an ASCII letter or digit",
        });
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(InvalidValue {
            what,
            rule: "may hold only ASCII letters, digits, '.', '_', ':' and '-'",
        });
    }
    Ok(())
}

/// The form of a configured caller name (a service or a provider): 1 to 63
/// characters, a lowercase ASCII letter or digit first, then lowercase ASCII
/// letters, digits, `_` or `-`.
fn check_name(s: &str) -> Result<(), InvalidValue> {
    const WHAT: &str = "caller name";
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 {
        return Err(InvalidValue {
            what: WHAT,
            rule: "must be 1 to 63 characters",
        });
    }
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    if !first_ok {
        return Err(InvalidValue {
            what: WHAT,
            rule: "must start with a lowercase ASCII letter or digit",
        });
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(InvalidValue {
            what: WHAT,
            rule: "may hold only lowercase ASCII letters, digits, '_' and '-'",
        });
    }
    Ok(())
}

/// A decimal number with no leading zero that fits in 64 bits: the form of
/// every number inside an identifier.
fn decimal(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 20 || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if b.len() > 1 && b[0] == b'0' {
        return None;
    }
    s.parse().ok()
}

/// A session's or an approval's form: the kernel's number for it, in
/// decimal (`common.schema.json`, `session_id` and `approval_id`).
fn check_number(what: &'static str, s: &str) -> Result<(), InvalidValue> {
    match decimal(s) {
        Some(_) => Ok(()),
        None => Err(InvalidValue {
            what,
            rule: "must be a decimal number with no leading zero, at most 2^64 - 1",
        }),
    }
}

/// An operation's form: `g<generation>.<n>`, both decimal
/// (`common.schema.json`, `op_id`).
fn check_op(what: &'static str, s: &str) -> Result<(), InvalidValue> {
    let ok = s
        .strip_prefix('g')
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(g, n)| decimal(g).is_some() && decimal(n).is_some());
    if ok {
        Ok(())
    } else {
        Err(InvalidValue {
            what,
            rule: "must be 'g<generation>.<n>', both decimal with no leading zero, at most 2^64 - 1",
        })
    }
}

/// A turn's or a steer's form: its input's 128 random bits as 32 lower-case
/// hexadecimal digits (`common.schema.json`, `turn_id`; rule `INPUT-ID`).
fn check_input(what: &'static str, s: &str) -> Result<(), InvalidValue> {
    if s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(InvalidValue {
            what,
            rule: "must be 32 lower-case hexadecimal digits",
        })
    }
}

/// A Git object's form (`common.schema.json`, `git_object`).
fn check_git_object(what: &'static str, s: &str) -> Result<(), InvalidValue> {
    let hex = s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if s.len() == 40 && hex && s.bytes().any(|b| b != b'0') {
        Ok(())
    } else {
        Err(InvalidValue {
            what,
            rule: "must be 40 lower-case hexadecimal digits, not all zero",
        })
    }
}

macro_rules! string_id {
    ($(#[$doc:meta])* $name:ident, $what:literal, $check:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Builds the identifier, checking its form.
            pub fn new(s: impl Into<String>) -> Result<Self, InvalidValue> {
                let s = s.into();
                $check($what, &s)?;
                Ok(Self(s))
            }

            /// The identifier as a string.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = InvalidValue;
            fn try_from(s: String) -> Result<Self, InvalidValue> {
                Self::new(s)
            }
        }

        impl From<$name> for String {
            fn from(v: $name) -> String {
                v.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// A session's identifier: the kernel's number for it, in decimal (`7`).
    SessionId,
    "session ID",
    check_number
);
string_id!(
    /// A turn's identifier: its input's 128 random bits as 32 lower-case
    /// hexadecimal digits. A cancel and a steer name it (section 2).
    TurnId,
    "turn ID",
    check_input
);
string_id!(
    /// An operation's identifier, `g<generation>.<n>`: the store generation
    /// it was created in and its number in the installation (`g1.42`).
    OperationId,
    "operation ID",
    check_op
);
string_id!(
    /// An approval's identifier: the kernel's number for it, in decimal. An
    /// answer must name it (rows 6 to 8 and 11).
    ApprovalId,
    "approval ID",
    check_number
);
string_id!(
    /// A steer's identifier: like a turn's, its input's 128 random bits as
    /// 32 lower-case hexadecimal digits.
    SteerId,
    "steer ID",
    check_input
);
string_id!(
    /// A command's ID, as its caller chose it: the general identifier form.
    /// It names the command, not who sent it: command IDs are unique per
    /// caller, not across callers.
    CommandId,
    "command ID",
    check_id
);
string_id!(
    /// A Git object's SHA-1 ID. Git's own protocol writes 40 zeros for "no
    /// object"; here the member is left out instead.
    GitObject,
    "Git object ID",
    check_git_object
);

impl SessionId {
    /// The identifier of session number `n`.
    pub fn from_number(n: u64) -> Self {
        Self(n.to_string())
    }
}

impl ApprovalId {
    /// The identifier of approval number `n`.
    pub fn from_number(n: u64) -> Self {
        Self(n.to_string())
    }
}

impl OperationId {
    /// The identifier of operation `n` created in store generation `generation`.
    pub fn from_parts(generation: u64, n: u64) -> Self {
        Self(format!("g{generation}.{n}"))
    }
}

impl TurnId {
    /// The identifier of the input with these 128 bits, big-endian.
    pub fn from_bits(bits: u128) -> Self {
        Self(format!("{bits:032x}"))
    }
}

impl SteerId {
    /// The identifier of the input with these 128 bits, big-endian.
    pub fn from_bits(bits: u128) -> Self {
        Self(format!("{bits:032x}"))
    }
}

/// The identifier of an enrolled credential (`common.schema.json`,
/// `credential_id`; section 4.3, rule `ENROL-change`): 128 random bits as 32
/// lower-case hexadecimal digits. The custodian makes a new one whenever a
/// credential is enrolled, added or replaced. It says nothing about the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CredentialId(u128);

impl CredentialId {
    /// Reads the identifier, checking its form.
    pub fn new(s: &str) -> Result<Self, InvalidValue> {
        const WHAT: &str = "credential ID";
        check_input(WHAT, s)?;
        u128::from_str_radix(s, 16)
            .map(Self)
            .map_err(|_| InvalidValue {
                what: WHAT,
                rule: "must be a 128-bit number",
            })
    }

    /// The identifier with these 128 bits, big-endian.
    pub fn from_bits(bits: u128) -> Self {
        Self(bits)
    }

    /// Its 128 bits, big-endian.
    pub fn bits(self) -> u128 {
        self.0
    }
}

impl TryFrom<String> for CredentialId {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        Self::new(&s)
    }
}

impl From<CredentialId> for String {
    fn from(v: CredentialId) -> String {
        v.to_string()
    }
}

impl fmt::Display for CredentialId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// Which credential is meant (`common.schema.json`, `credential`): its
/// identifier, or `none` for one saved before revision 26.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum CredentialRef {
    /// A credential that has no identifier: `none`.
    None,
    /// The credential with this identifier.
    Id(CredentialId),
}

impl CredentialRef {
    /// Reads `none` or an identifier.
    pub fn new(s: &str) -> Result<Self, InvalidValue> {
        if s == "none" {
            return Ok(Self::None);
        }
        CredentialId::new(s)
            .map(Self::Id)
            .map_err(|_| InvalidValue {
                what: "credential",
                rule: "must be 'none' or 32 lower-case hexadecimal digits",
            })
    }
}

impl TryFrom<String> for CredentialRef {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        Self::new(&s)
    }
}

impl From<CredentialRef> for String {
    fn from(v: CredentialRef) -> String {
        v.to_string()
    }
}

impl fmt::Display for CredentialRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Id(id) => id.fmt(f),
        }
    }
}

/// An accounting day, `YYYY-MM-DD` (`common.schema.json`, `day`): four, two
/// and two ASCII digits. The form is checked, as the schema does, not the
/// calendar.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Day(String);

impl Day {
    /// Builds the day, checking its form.
    pub fn new(s: impl Into<String>) -> Result<Self, InvalidValue> {
        let s = s.into();
        let ok = s.len() == 10
            && s.bytes().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            });
        if ok {
            Ok(Self(s))
        } else {
            Err(InvalidValue {
                what: "day",
                rule: "must be YYYY-MM-DD in ASCII digits",
            })
        }
    }

    /// The day as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Day {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        Self::new(s)
    }
}

impl From<Day> for String {
    fn from(v: Day) -> String {
        v.0
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A configured caller name: the `<name>` of `service:<name>` and
/// `provider:<name>`. Services and providers share one namespace, so
/// `service:x` and `provider:x` are the same configured caller.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Name(String);

impl Name {
    /// Builds the name, checking its form.
    pub fn new(s: impl Into<String>) -> Result<Self, InvalidValue> {
        let s = s.into();
        check_name(&s)?;
        Ok(Self(s))
    }

    /// The name as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Name {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        Self::new(s)
    }
}

impl From<Name> for String {
    fn from(v: Name) -> String {
        v.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A content digest: `sha256:` followed by 64 lowercase hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Digest(String);

impl Digest {
    /// Builds the digest, checking its form.
    pub fn new(s: impl Into<String>) -> Result<Self, InvalidValue> {
        const WHAT: &str = "digest";
        let s = s.into();
        let Some(hex) = s.strip_prefix("sha256:") else {
            return Err(InvalidValue {
                what: WHAT,
                rule: "must start with 'sha256:'",
            });
        };
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(InvalidValue {
                what: WHAT,
                rule: "must have 64 lowercase hexadecimal digits",
            });
        }
        Ok(Self(s))
    }

    /// The digest as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Digest {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        Self::new(s)
    }
}

impl From<Digest> for String {
    fn from(v: Digest) -> String {
        v.0
    }
}

/// Where a turn's input came from (section 3.5). The kernel sets it from the
/// authenticated caller, never from the payload. It is information and gives
/// no authority.
///
/// On the wire: `owner`, `agent:<session>` or `service:<name>`. The session
/// has the session ID's form: the schema's `origin` pattern admits the
/// general `id` form after `agent:`, but the kernel sets it from a session,
/// so a reader refuses any other form.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Origin {
    /// The installation's owner.
    Owner,
    /// Another session, through the provider serving one of its operations.
    Agent(SessionId),
    /// A configured service: a timer, a pull-request trigger, a pipeline.
    Service(Name),
}

impl TryFrom<String> for Origin {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        if s == "owner" {
            return Ok(Origin::Owner);
        }
        if let Some(rest) = s.strip_prefix("agent:") {
            return SessionId::new(rest).map(Origin::Agent);
        }
        if let Some(rest) = s.strip_prefix("service:") {
            return Name::new(rest).map(Origin::Service);
        }
        Err(InvalidValue {
            what: "origin",
            rule: "must be 'owner', 'agent:<session>' or 'service:<name>'",
        })
    }
}

impl From<Origin> for String {
    fn from(o: Origin) -> String {
        match o {
            Origin::Owner => "owner".to_owned(),
            Origin::Agent(s) => format!("agent:{s}"),
            Origin::Service(n) => format!("service:{n}"),
        }
    }
}

/// Who opened a session (section 3.5, rule 4): the owner directly, or a
/// provider serving an approved operation (`opened_for`).
///
/// On the wire: `owner` or `provider:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Principal {
    /// The installation's owner.
    Owner,
    /// A configured provider.
    Provider(Name),
}

impl TryFrom<String> for Principal {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        if s == "owner" {
            return Ok(Principal::Owner);
        }
        if let Some(rest) = s.strip_prefix("provider:") {
            return Name::new(rest).map(Principal::Provider);
        }
        Err(InvalidValue {
            what: "principal",
            rule: "must be 'owner' or 'provider:<name>'",
        })
    }
}

impl From<Principal> for String {
    fn from(p: Principal) -> String {
        match p {
            Principal::Owner => "owner".to_owned(),
            Principal::Provider(n) => format!("provider:{n}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_ids_check_their_form() {
        assert!(CommandId::new("x1").is_ok());
        assert!(CommandId::new("op:2.3_x").is_ok());
        assert!(CommandId::new("").is_err());
        assert!(CommandId::new("-lead").is_err());
        assert!(CommandId::new("has space").is_err());
        assert!(CommandId::new("x".repeat(129)).is_err());
        assert!(CommandId::new("x".repeat(128)).is_ok());
    }

    #[test]
    fn numbered_ids_are_canonical_decimal() {
        for ok in ["0", "7", "18446744073709551615"] {
            assert!(SessionId::new(ok).is_ok(), "{ok}");
            assert!(ApprovalId::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "01",
            "-1",
            "+1",
            "1.0",
            "s-1",
            " 1",
            "1a",
            "18446744073709551616",
        ] {
            assert!(SessionId::new(bad).is_err(), "{bad}");
            assert!(ApprovalId::new(bad).is_err(), "{bad}");
        }
        assert_eq!(SessionId::from_number(7).as_str(), "7");
        assert_eq!(ApprovalId::from_number(3).as_str(), "3");
    }

    #[test]
    fn operation_ids_name_their_generation() {
        assert!(OperationId::new("g1.42").is_ok());
        assert!(OperationId::new("g0.0").is_ok());
        assert_eq!(OperationId::from_parts(1, 42).as_str(), "g1.42");
        for bad in [
            "",
            "op-1",
            "1.42",
            "g1",
            "g01.2",
            "g1.02",
            "G1.2",
            "g1.2.3",
            "g.2",
            "g1.",
            "g-1.2",
            "g18446744073709551616.1",
        ] {
            assert!(OperationId::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn input_ids_are_32_lower_hex() {
        let t = TurnId::from_bits(0xabc);
        assert_eq!(t.as_str().len(), 32);
        assert!(t.as_str().ends_with("abc"));
        assert!(TurnId::new(t.as_str()).is_ok());
        assert!(SteerId::new(t.as_str()).is_ok());
        assert_eq!(SteerId::from_bits(0xabc).as_str(), t.as_str());
        for bad in [
            "t-1".to_owned(),
            "ab".repeat(15),
            "ab".repeat(17),
            t.as_str().to_uppercase(),
            format!("{}g", &t.as_str()[..31]),
        ] {
            assert!(TurnId::new(bad.clone()).is_err(), "{bad}");
            assert!(SteerId::new(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn days_are_yyyy_mm_dd() {
        assert!(Day::new("2026-12-14").is_ok());
        for bad in ["2026-1-14", "2026/12/14", "20261214", "2026-12-14x", ""] {
            assert!(Day::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_are_lowercase() {
        assert!(Name::new("pr-trigger").is_ok());
        assert!(Name::new("Timer").is_err());
        assert!(Name::new("a:b").is_err());
    }

    #[test]
    fn digests_are_sha256_hex() {
        let ok = format!("sha256:{}", "0a".repeat(32));
        assert!(Digest::new(ok).is_ok());
        assert!(Digest::new(format!("sha256:{}", "0A".repeat(32))).is_err());
        assert!(Digest::new(format!("md5:{}", "0a".repeat(32))).is_err());
        assert!(Digest::new("sha256:00").is_err());
    }

    #[test]
    fn origin_round_trips() {
        for s in ["owner", "agent:7", "service:timer"] {
            let o: Origin = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(&o).unwrap(), serde_json::json!(s));
        }
        for bad in ["Owner", "agent:", "agent:s-1", "service:Bad", "user:x"] {
            assert!(
                serde_json::from_value::<Origin>(serde_json::json!(bad)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn principal_round_trips() {
        for s in ["owner", "provider:mitzo"] {
            let p: Principal = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(&p).unwrap(), serde_json::json!(s));
        }
        assert!(serde_json::from_value::<Principal>(serde_json::json!("service:x")).is_err());
    }
}
