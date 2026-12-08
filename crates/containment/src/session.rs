//! Session identifiers.

use std::fmt;

/// Maximum length of a session identifier, in bytes.
pub const MAX_SESSION_ID_LEN: usize = 64;

/// A validated session identifier.
///
/// It names the session's marker directory and its journal records, so it is
/// restricted to `[A-Za-z0-9._-]`, 1 to 64 bytes, and may not be `.` or `..`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(String);

/// Why a string is not a valid [`SessionId`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionIdError {
    /// Empty, or longer than [`MAX_SESSION_ID_LEN`].
    Length(usize),
    /// Contains a byte outside `[A-Za-z0-9._-]`.
    Character(char),
    /// `.` or `..`.
    DotName,
}

impl fmt::Display for SessionIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(n) => write!(
                f,
                "session id length {n} is outside 1..={MAX_SESSION_ID_LEN}"
            ),
            Self::Character(c) => {
                write!(f, "session id contains {c:?}; allowed: A-Z a-z 0-9 . _ -")
            }
            Self::DotName => write!(f, "session id may not be . or .."),
        }
    }
}

impl std::error::Error for SessionIdError {}

impl SessionId {
    /// Validate and wrap a session identifier.
    pub fn new(id: impl Into<String>) -> Result<Self, SessionIdError> {
        let id = id.into();
        if id.is_empty() || id.len() > MAX_SESSION_ID_LEN {
            return Err(SessionIdError::Length(id.len()));
        }
        if let Some(c) = id
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')))
        {
            return Err(SessionIdError::Character(c));
        }
        if id == "." || id == ".." {
            return Err(SessionIdError::DotName);
        }
        Ok(Self(id))
    }

    /// The identifier as a string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_ids() {
        assert_eq!(SessionId::new("s-1.a_b").unwrap().as_str(), "s-1.a_b");
    }

    #[test]
    fn rejects_paths_and_dots() {
        assert_eq!(SessionId::new("a/b"), Err(SessionIdError::Character('/')));
        assert_eq!(SessionId::new(".."), Err(SessionIdError::DotName));
        assert_eq!(SessionId::new(""), Err(SessionIdError::Length(0)));
        assert_eq!(
            SessionId::new("x".repeat(65)),
            Err(SessionIdError::Length(65))
        );
        assert_eq!(SessionId::new("a b"), Err(SessionIdError::Character(' ')));
    }
}
