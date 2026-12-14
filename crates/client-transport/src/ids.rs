//! The identifier forms of the client wire (`schemas/client/v1`,
//! `common.schema.json`): one stated form for each kind, so that a value
//! copied from an event into a command is checked the same way everywhere.
//!
//! | Kind | Form |
//! |---|---|
//! | [`SessionId`] | decimal, no leading zero, at most 2^64 - 1 |
//! | [`OpId`] | `g<generation>.<n>`, both decimal as above |
//! | [`ApprovalId`] | decimal as above |
//! | [`TurnId`] | 32 lower-case hex digits (a turn's or a steer's input) |
//! | [`Digest`] | `sha256:` and 64 lower-case hex digits |
//! | [`GeneralId`] | the general `id` form: a command ID, an owner, a subscription |

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Why a string is not an identifier of the expected form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidId {
    /// What was being read, for example `session ID`.
    pub what: &'static str,
}

impl fmt::Display for InvalidId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a valid {}", self.what)
    }
}

impl std::error::Error for InvalidId {}

/// A decimal number with no leading zero that fits in 64 bits.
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

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

macro_rules! wire_string {
    ($name:ident) => {
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                s.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

/// A session: the kernel's number for it, written in decimal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub u64);

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for SessionId {
    type Err = InvalidId;
    fn from_str(s: &str) -> Result<Self, InvalidId> {
        decimal(s).map(Self).ok_or(InvalidId { what: "session ID" })
    }
}

wire_string!(SessionId);

/// An approval: the kernel's number for it, written in decimal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ApprovalId(pub u64);

impl fmt::Display for ApprovalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for ApprovalId {
    type Err = InvalidId;
    fn from_str(s: &str) -> Result<Self, InvalidId> {
        decimal(s).map(Self).ok_or(InvalidId {
            what: "approval ID",
        })
    }
}

wire_string!(ApprovalId);

/// An operation: `g<generation>.<n>`, the store generation it was created in
/// and its number in the installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpId {
    /// The store generation.
    pub generation: u64,
    /// The number within the installation.
    pub n: u64,
}

impl fmt::Display for OpId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "g{}.{}", self.generation, self.n)
    }
}

impl FromStr for OpId {
    type Err = InvalidId;
    fn from_str(s: &str) -> Result<Self, InvalidId> {
        let bad = InvalidId {
            what: "operation ID",
        };
        let rest = s.strip_prefix('g').ok_or(bad.clone())?;
        let (g, n) = rest.split_once('.').ok_or(bad.clone())?;
        match (decimal(g), decimal(n)) {
            (Some(generation), Some(n)) => Ok(Self { generation, n }),
            _ => Err(bad),
        }
    }
}

wire_string!(OpId);

/// A turn's or a steer's input identifier: 128 bits as 32 lower-case hex
/// digits, big-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TurnId(pub u128);

impl fmt::Display for TurnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl FromStr for TurnId {
    type Err = InvalidId;
    fn from_str(s: &str) -> Result<Self, InvalidId> {
        let bad = InvalidId { what: "turn ID" };
        if !lower_hex(s, 32) {
            return Err(bad);
        }
        u128::from_str_radix(s, 16).map(Self).map_err(|_| bad)
    }
}

wire_string!(TurnId);

/// A SHA-256 digest: `sha256:` and 64 lower-case hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Digest(pub [u8; 32]);

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sha256:")?;
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Digest {
    type Err = InvalidId;
    fn from_str(s: &str) -> Result<Self, InvalidId> {
        let bad = InvalidId { what: "digest" };
        let hex = s.strip_prefix("sha256:").ok_or(bad.clone())?;
        if !lower_hex(hex, 64) {
            return Err(bad);
        }
        let mut out = [0u8; 32];
        for (byte, pair) in out.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
            let pair = std::str::from_utf8(pair).map_err(|_| bad.clone())?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| bad.clone())?;
        }
        Ok(Self(out))
    }
}

wire_string!(Digest);

/// The general identifier form: 1 to 128 characters, an ASCII letter or
/// digit first, then ASCII letters, digits, `.`, `_`, `:` or `-`. A command
/// ID (the caller's), the owner, and a subscription (the kernel's).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeneralId(String);

impl GeneralId {
    /// The identifier as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GeneralId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for GeneralId {
    type Err = InvalidId;
    fn from_str(s: &str) -> Result<Self, InvalidId> {
        let b = s.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= 128
            && b[0].is_ascii_alphanumeric()
            && b.iter()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'));
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(InvalidId { what: "identifier" })
        }
    }
}

wire_string!(GeneralId);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_forms() {
        assert_eq!("0".parse::<SessionId>(), Ok(SessionId(0)));
        assert_eq!(
            "18446744073709551615".parse::<SessionId>(),
            Ok(SessionId(u64::MAX))
        );
        for bad in [
            "",
            "01",
            "-1",
            "+1",
            "1.0",
            "s-1",
            "18446744073709551616",
            " 1",
        ] {
            assert!(bad.parse::<SessionId>().is_err(), "{bad}");
            assert!(bad.parse::<ApprovalId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn op_forms() {
        let op: OpId = "g1.42".parse().unwrap();
        assert_eq!(
            op,
            OpId {
                generation: 1,
                n: 42
            }
        );
        assert_eq!(op.to_string(), "g1.42");
        for bad in [
            "1.42", "g1", "g01.2", "g1.02", "G1.2", "g1.2.3", "g.2", "g1.",
        ] {
            assert!(bad.parse::<OpId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn turn_and_digest_forms() {
        let t = TurnId(0xabc);
        let s = t.to_string();
        assert_eq!(s.len(), 32);
        assert_eq!(s.parse::<TurnId>(), Ok(t));
        assert!(s.to_uppercase().parse::<TurnId>().is_err());
        assert!("A".repeat(32).parse::<TurnId>().is_err());
        assert!("a".repeat(31).parse::<TurnId>().is_err());
        let d = Digest([0xab; 32]);
        assert_eq!(d.to_string().parse::<Digest>(), Ok(d));
        assert!("ab".repeat(32).parse::<Digest>().is_err());
        assert!(
            format!("sha256:{}", "AB".repeat(32))
                .parse::<Digest>()
                .is_err()
        );
    }

    #[test]
    fn general_form() {
        assert!("c-1".parse::<GeneralId>().is_ok());
        assert!("a".repeat(128).parse::<GeneralId>().is_ok());
        for bad in ["", "-a", "a b", "a/b", &"a".repeat(129)] {
            assert!(bad.parse::<GeneralId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn serde_is_the_string_form() {
        let v = serde_json::to_value(OpId {
            generation: 2,
            n: 3,
        })
        .unwrap();
        assert_eq!(v, serde_json::json!("g2.3"));
        assert!(serde_json::from_value::<SessionId>(serde_json::json!(7)).is_err());
        assert_eq!(
            serde_json::from_value::<SessionId>(serde_json::json!("7")).unwrap(),
            SessionId(7)
        );
    }
}
