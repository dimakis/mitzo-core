//! The owner's passphrase, kept only as a PBKDF2-HMAC-SHA256 hash in the
//! gateway's configuration file. `mitzo-gateway passphrase` makes the hash.
//!
//! The stored form is `pbkdf2-sha256$ITERATIONS$SALT$HASH`, with the salt and
//! the hash in unpadded base64url.

use std::num::NonZeroU32;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mitzo_crypto_provider::pbkdf2;

const SCHEME: &str = "pbkdf2-sha256";

/// The iterations a new hash uses (OWASP's figure for PBKDF2-HMAC-SHA256).
pub const ITERATIONS: u32 = 600_000;

/// The fewest iterations a configured hash may use.
pub const MIN_ITERATIONS: u32 = 100_000;

/// The shortest passphrase `hash` accepts, in characters. A FIPS build
/// asks for 14, the shortest secret (in bytes) its module approves PBKDF2
/// with; a character is at least one byte.
pub const MIN_LENGTH: usize = if mitzo_crypto_provider::FIPS {
    mitzo_crypto_provider::pbkdf2::FIPS_MIN_SECRET_LEN
} else {
    12
};

/// A parsed passphrase hash.
#[derive(Clone, PartialEq, Eq)]
pub struct PassphraseHash {
    iterations: NonZeroU32,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

impl std::fmt::Debug for PassphraseHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PassphraseHash")
            .field("iterations", &self.iterations)
            .finish_non_exhaustive()
    }
}

/// Why a passphrase or its stored hash is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PassphraseError {
    /// The stored form does not parse.
    Malformed(&'static str),
    /// Fewer than [`MIN_ITERATIONS`].
    TooFewIterations(u32),
    /// A new passphrase shorter than [`MIN_LENGTH`].
    TooShort,
    /// The system's random source failed.
    Random,
}

impl std::fmt::Display for PassphraseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "passphrase hash: {why}"),
            Self::TooFewIterations(n) => {
                write!(
                    f,
                    "passphrase hash: {n} iterations, fewer than {MIN_ITERATIONS}"
                )
            }
            Self::TooShort => write!(f, "a passphrase has at least {MIN_LENGTH} characters"),
            Self::Random => f.write_str("the system's random source failed"),
        }
    }
}

impl std::error::Error for PassphraseError {}

impl PassphraseHash {
    /// Hashes a new passphrase with a fresh salt.
    pub fn hash(passphrase: &str) -> Result<Self, PassphraseError> {
        if passphrase.chars().count() < MIN_LENGTH {
            return Err(PassphraseError::TooShort);
        }
        Self::hash_with(passphrase, ITERATIONS)
    }

    /// Hashes with a chosen iteration count. Tests use a small one.
    pub(crate) fn hash_with(passphrase: &str, iterations: u32) -> Result<Self, PassphraseError> {
        let iterations = NonZeroU32::new(iterations).ok_or(PassphraseError::TooFewIterations(0))?;
        let mut salt = vec![0u8; 16];
        mitzo_crypto_provider::rand::fill(&mut salt).map_err(|_| PassphraseError::Random)?;
        let mut hash = vec![0u8; 32];
        pbkdf2::derive_hmac_sha256(iterations, &salt, passphrase.as_bytes(), &mut hash);
        Ok(Self {
            iterations,
            salt,
            hash,
        })
    }

    /// Parses the stored form, refusing fewer than [`MIN_ITERATIONS`].
    pub fn parse(stored: &str) -> Result<Self, PassphraseError> {
        let h = Self::parse_any(stored)?;
        if h.iterations.get() < MIN_ITERATIONS {
            return Err(PassphraseError::TooFewIterations(h.iterations.get()));
        }
        Ok(h)
    }

    fn parse_any(stored: &str) -> Result<Self, PassphraseError> {
        let mut parts = stored.split('$');
        if parts.next() != Some(SCHEME) {
            return Err(PassphraseError::Malformed("not pbkdf2-sha256"));
        }
        let iterations = parts
            .next()
            .and_then(|n| n.parse::<u32>().ok())
            .and_then(NonZeroU32::new)
            .ok_or(PassphraseError::Malformed("iterations"))?;
        let salt = parts
            .next()
            .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
            .filter(|s| s.len() >= 16)
            .ok_or(PassphraseError::Malformed("salt"))?;
        let hash = parts
            .next()
            .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
            .filter(|h| h.len() == 32)
            .ok_or(PassphraseError::Malformed("hash"))?;
        if parts.next().is_some() {
            return Err(PassphraseError::Malformed("trailing fields"));
        }
        Ok(Self {
            iterations,
            salt,
            hash,
        })
    }

    /// Whether `passphrase` matches, in constant time. Slow by design: run
    /// it off the request threads.
    pub fn verify(&self, passphrase: &str) -> bool {
        pbkdf2::verify_hmac_sha256(
            self.iterations,
            &self.salt,
            passphrase.as_bytes(),
            &self.hash,
        )
    }
}

impl std::fmt::Display for PassphraseHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{SCHEME}${}${}${}",
            self.iterations,
            URL_SAFE_NO_PAD.encode(&self.salt),
            URL_SAFE_NO_PAD.encode(&self.hash)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_round_trips_and_verifies_only_its_passphrase() {
        let h = PassphraseHash::hash_with("correct horse battery", 1_000).unwrap();
        let again = PassphraseHash::parse_any(&h.to_string()).unwrap();
        assert_eq!(h, again);
        assert!(again.verify("correct horse battery"));
        assert!(!again.verify("correct horse batterY"));
        assert!(!again.verify(""));
    }

    #[test]
    fn a_weak_or_malformed_hash_is_refused() {
        let weak = PassphraseHash::hash_with("correct horse battery", 1_000).unwrap();
        assert_eq!(
            PassphraseHash::parse(&weak.to_string()),
            Err(PassphraseError::TooFewIterations(1_000))
        );
        for bad in [
            "",
            "argon2id$x",
            "pbkdf2-sha256$0$AAAAAAAAAAAAAAAAAAAAAA$AAAA",
            "pbkdf2-sha256$600000$short$AAAA",
        ] {
            assert!(PassphraseHash::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            PassphraseHash::hash("too short"),
            Err(PassphraseError::TooShort)
        );
    }

    #[test]
    fn debug_shows_no_salt_or_hash() {
        let h = PassphraseHash::hash_with("correct horse battery", 1_000).unwrap();
        let shown = format!("{h:?}");
        assert!(!shown.contains(&URL_SAFE_NO_PAD.encode(&h.hash)));
    }
}
