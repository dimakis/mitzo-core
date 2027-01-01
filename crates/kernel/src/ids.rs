//! Identifiers and counters. Every one is a newtype so that a session ID can
//! never be passed where a turn ID is expected.

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! number_id {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

macro_rules! text_id {
    ($(#[$m:meta])* $name:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// Wrap a string.
            pub fn new(s: impl Into<String>) -> Self {
                Self(s.into())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_id!(
    /// The installation's one owner (section 1). Every step carries it.
    OwnerId
);
text_id!(
    /// A tool provider's configured name: its identity across connections
    /// and kernel restarts (section 3.2, notes).
    ProviderName
);
text_id!(
    /// A caller's command ID, unique within its [`Scope`](crate::Scope)
    /// (section 3.6).
    CommandId
);
text_id!(
    /// A tool's exact name, as in the launch manifest's tool table.
    ToolName
);

number_id!(
    /// A session, chosen by the kernel when `session.opening` is written.
    SessionId
);
number_id!(
    /// A kernel instance's epoch (section 2). Only increases.
    Epoch
);
number_id!(
    /// A session's revision (section 2): moved by its state, its instance
    /// and its turns starting or ending; nothing else.
    SessionRevision
);
number_id!(
    /// A session's policy revision (section 2): moved by a mode change, a
    /// change to the grant, or a change to its named-tool overrides.
    PolicyRevision
);
number_id!(
    /// A store generation (section 3.10).
    Generation
);
number_id!(
    /// A harness instance of one session, numbered from 1 (section 2).
    InstanceNo
);
/// A turn's ID, which is also the identifier on its input (section 2, "Turn
/// ID"; rule `INPUT-ID`).
///
/// Revision 20: it is 128 bits from the operating system's random source,
/// drawn when the input is admitted and recorded in `turn.started`, so a
/// replay reads it and never draws it again. It is never derived from a
/// counter or the clock, and never used twice in a session. Written as 32
/// lower-case hex digits, the format of the frame's input identifier
/// (`mitzo_harness::frame`): the value's big-endian bytes in order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TurnId(pub u128);

impl TurnId {
    /// The 32-hex-digit form, as rendered and as an input's content is
    /// checked against it.
    pub fn hex(&self) -> String {
        format!("{:032x}", self.0)
    }
}

impl fmt::Debug for TurnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TurnId({})", self.hex())
    }
}

impl fmt::Display for TurnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

impl Serialize for TurnId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for TurnId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() != 32 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(serde::de::Error::custom(
                "a turn ID is 32 lowercase hex digits",
            ));
        }
        u128::from_str_radix(&s, 16)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// Which credential an account holds, or a launch was given (revision 26,
/// section 4.3, `ENROL-change`): the custodian's identifier, or `none` for
/// one saved before that revision. The custodian makes a new identifier
/// whenever a credential is enrolled, added or replaced; it says nothing
/// about the value. Written as `none` or 32 lower-case hex digits.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub enum CredentialRef {
    /// It has no identifier.
    #[default]
    None,
    /// Its identifier: 128 random bits, big-endian.
    Id(u128),
}

impl fmt::Display for CredentialRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Id(bits) => write!(f, "{bits:032x}"),
        }
    }
}

impl From<CredentialRef> for String {
    fn from(v: CredentialRef) -> String {
        v.to_string()
    }
}

impl std::str::FromStr for CredentialRef {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const FORM: &str = "a credential is 'none' or 32 lower-case hex digits";
        if s == "none" {
            return Ok(Self::None);
        }
        if s.len() != 32 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(FORM);
        }
        u128::from_str_radix(s, 16).map(Self::Id).map_err(|_| FORM)
    }
}

impl TryFrom<String> for CredentialRef {
    type Error = &'static str;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

number_id!(
    /// The journal sequence number of a durable step. Continues across
    /// generations, so it orders the whole history.
    Position
);
