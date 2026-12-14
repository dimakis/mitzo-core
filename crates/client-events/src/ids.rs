//! Identifiers, names, digests, origins and principals as they appear on the
//! client wire.
//!
//! Every identifier is a string the kernel chooses. Each type checks its form
//! when it is built or decoded, so a value that reached a client has the form
//! the schema states.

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

macro_rules! string_id {
    ($(#[$doc:meta])* $name:ident, $what:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Builds the identifier, checking its form.
            pub fn new(s: impl Into<String>) -> Result<Self, InvalidValue> {
                let s = s.into();
                check_id($what, &s)?;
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
    /// A session's identifier.
    SessionId,
    "session ID"
);
string_id!(
    /// A turn's identifier. A cancel and a steer name it (section 2).
    TurnId,
    "turn ID"
);
string_id!(
    /// An operation's identifier. It names the log generation it was made in.
    OperationId,
    "operation ID"
);
string_id!(
    /// An approval's identifier. An answer must name it (rows 6 to 8 and 11).
    ApprovalId,
    "approval ID"
);
string_id!(
    /// A steer's identifier.
    SteerId,
    "steer ID"
);
string_id!(
    /// A command's identifier, chosen by the caller (section 3.6). The
    /// events a command's step wrote carry it.
    CommandId,
    "command ID"
);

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
/// On the wire: `owner`, `agent:<session>` or `service:<name>`.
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
    fn ids_check_their_form() {
        assert!(SessionId::new("s-1").is_ok());
        assert!(SessionId::new("op:2.3_x").is_ok());
        assert!(SessionId::new("").is_err());
        assert!(SessionId::new("-lead").is_err());
        assert!(SessionId::new("has space").is_err());
        assert!(SessionId::new("x".repeat(129)).is_err());
        assert!(SessionId::new("x".repeat(128)).is_ok());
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
        for s in ["owner", "agent:s-1", "service:timer"] {
            let o: Origin = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(&o).unwrap(), serde_json::json!(s));
        }
        for bad in ["Owner", "agent:", "service:Bad", "user:x"] {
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
