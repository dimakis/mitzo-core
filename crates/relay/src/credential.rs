//! The enrolled model credential. See the crate policy, section 2.

use std::fmt;
use std::io::Read;
use std::time::{Duration, SystemTime};
use zeroize::Zeroizing;

/// Shortest credential accepted. Provider tokens are far longer; this only
/// catches stray fragments.
pub const MIN_LEN: usize = 20;
/// Longest credential accepted.
pub const MAX_LEN: usize = 4096;
/// A credential whose declared expiry is this close is treated as expired.
pub const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

const OAUTH_PREFIX: &str = "sk-ant-oat";
const API_KEY_PREFIX: &str = "sk-ant-api";
const ANTHROPIC_PREFIX: &str = "sk-ant-";
/// GitHub's token prefixes: installation, personal, OAuth, user-to-server,
/// refresh and fine-grained personal tokens.
const GITHUB_PREFIXES: &[&str] = &["ghs_", "ghp_", "gho_", "ghu_", "ghr_", "github_pat_"];
/// OpenAI's key prefixes, longest first where one starts another.
const OPENAI_PREFIXES: &[&str] = &["sk-proj-", "sk-svcacct-", "sk-admin-", "sk-"];

/// This many characters of a credential in a row, after its known prefix,
/// count as a quote of it.
const QUOTE_LEN: usize = 8;
/// So do this many at its end: a masked key keeps its tail.
const TAIL_LEN: usize = 4;

/// The kind of account a credential belongs to. Always declared at
/// enrolment, never inferred from the value. The kind alone fixes how the
/// credential is sent; which providers accept it is a separate check
/// ([`crate::Provider::credential_kinds`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialKind {
    /// An Anthropic API key, sent as `x-api-key: <key>`.
    AnthropicApiKey,
    /// A Claude subscription's long-lived token, sent as `authorization:
    /// Bearer <token>` with the provider's OAuth beta flag. No refresh.
    AnthropicOauth,
    /// An OpenAI API key, sent as `authorization: Bearer <key>`.
    OpenAiApiKey,
    /// A GitHub App installation token, minted by the kernel for one
    /// session from the App the owner enrolled (the App's key never reaches
    /// the relay). Accepted only by the network profiles. Its presentation
    /// depends on the route and nothing else: on git's smart HTTP,
    /// `authorization: Basic` with user `x-access-token`. Never sent on a
    /// redirect. An expiry must be declared.
    GithubAppToken,
}

impl CredentialKind {
    pub const ALL: [CredentialKind; 4] = [
        CredentialKind::AnthropicApiKey,
        CredentialKind::AnthropicOauth,
        CredentialKind::OpenAiApiKey,
        CredentialKind::GithubAppToken,
    ];

    /// Whether a credential of this kind must declare an expiry.
    pub fn expiry_required(self) -> bool {
        self == CredentialKind::GithubAppToken
    }

    /// What values of this kind are known to start with, longest first where
    /// one starts another. It is the same for every such value, so it says
    /// nothing about one.
    fn known_prefixes(self) -> &'static [&'static str] {
        match self {
            Self::AnthropicApiKey => &[API_KEY_PREFIX, ANTHROPIC_PREFIX],
            Self::AnthropicOauth => &[OAUTH_PREFIX, ANTHROPIC_PREFIX],
            Self::OpenAiApiKey => OPENAI_PREFIXES,
            Self::GithubAppToken => GITHUB_PREFIXES,
        }
    }

    /// Parse the enrolment spelling: `anthropic-api-key`, `anthropic-oauth`,
    /// `openai-api-key` or `github-app-token`. Nothing else.
    pub fn parse(s: &str) -> Result<Self, EnrolError> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == s)
            .ok_or(EnrolError::UnknownKind)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AnthropicApiKey => "anthropic-api-key",
            Self::AnthropicOauth => "anthropic-oauth",
            Self::OpenAiApiKey => "openai-api-key",
            Self::GithubAppToken => "github-app-token",
        }
    }
}

/// Why enrolment was refused. Messages never include the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrolError {
    UnknownKind,
    Empty,
    Malformed,
    TooShort,
    TooLong,
    KindMismatch,
    ExpiryRequired,
    Expired,
    Read,
}

impl EnrolError {
    /// Stable code for diagnostics.
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownKind => "credential_kind_unknown",
            Self::Empty => "credential_empty",
            Self::Malformed => "credential_malformed",
            Self::TooShort => "credential_too_short",
            Self::TooLong => "credential_too_long",
            Self::KindMismatch => "credential_kind_mismatch",
            Self::ExpiryRequired => "credential_expiry_required",
            Self::Expired => "credential_expired",
            Self::Read => "credential_read_failed",
        }
    }
}

impl fmt::Display for EnrolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match self {
            Self::UnknownKind => {
                "credential kind must be declared as anthropic-api-key, anthropic-oauth or openai-api-key"
            }
            Self::Empty => "credential is empty",
            Self::Malformed => "credential contains whitespace, control or non-ASCII bytes",
            Self::TooShort => "credential is too short",
            Self::TooLong => "credential is too long",
            Self::KindMismatch => "credential's provider prefix contradicts its declared kind",
            Self::ExpiryRequired => "credential kind requires a declared expiry",
            Self::Expired => "credential has expired or expires within the safety margin",
            Self::Read => "credential could not be read from its pipe",
        };
        write!(f, "{} ({})", why, self.code())
    }
}

impl std::error::Error for EnrolError {}

/// Source of the current time, injectable for tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
}

/// The system wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// A validated credential held only in this process's memory.
pub struct Credential {
    kind: CredentialKind,
    secret: Zeroizing<String>,
    expires_at: Option<SystemTime>,
}

impl Credential {
    /// Enrol a credential of a declared kind, reading its value from `pipe`.
    ///
    /// Reads at most [`MAX_LEN`] + 2 bytes. One trailing `\n` or `\r\n` is
    /// removed; nothing else is trimmed.
    pub fn enrol(
        kind: CredentialKind,
        mut pipe: impl Read,
        expires_at: Option<SystemTime>,
        now: SystemTime,
    ) -> Result<Self, EnrolError> {
        let mut buf = Zeroizing::new(Vec::with_capacity(256));
        pipe.by_ref()
            .take((MAX_LEN + 3) as u64)
            .read_to_end(&mut buf)
            .map_err(|_| EnrolError::Read)?;
        Self::enrol_bytes(kind, buf, expires_at, now)
    }

    fn enrol_bytes(
        kind: CredentialKind,
        mut buf: Zeroizing<Vec<u8>>,
        expires_at: Option<SystemTime>,
        now: SystemTime,
    ) -> Result<Self, EnrolError> {
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        }
        if buf.is_empty() {
            return Err(EnrolError::Empty);
        }
        if buf.len() > MAX_LEN {
            return Err(EnrolError::TooLong);
        }
        if !buf.iter().all(|b| (0x21..=0x7e).contains(b)) {
            return Err(EnrolError::Malformed);
        }
        if buf.len() < MIN_LEN {
            return Err(EnrolError::TooShort);
        }
        // Consistency check only: refuse a contradiction, never infer a kind.
        // Both directions: an Anthropic value is never sent to another
        // provider, and another provider's `sk-` key (`sk-proj-`,
        // `sk-svcacct-`, `sk-admin-`, …) is never sent to Anthropic.
        let other_providers_key =
            buf.starts_with(b"sk-") && !buf.starts_with(ANTHROPIC_PREFIX.as_bytes());
        // A GitHub token is never sent to a model provider.
        let github_token = GITHUB_PREFIXES
            .iter()
            .any(|p| buf.starts_with(p.as_bytes()));
        let contradicts = match kind {
            CredentialKind::AnthropicOauth => {
                buf.starts_with(API_KEY_PREFIX.as_bytes()) || other_providers_key || github_token
            }
            CredentialKind::AnthropicApiKey => {
                buf.starts_with(OAUTH_PREFIX.as_bytes()) || other_providers_key || github_token
            }
            CredentialKind::OpenAiApiKey => {
                buf.starts_with(ANTHROPIC_PREFIX.as_bytes()) || github_token
            }
            // A model provider's key is never sent to GitHub. No length is
            // assumed: installation tokens are moving to a longer format.
            CredentialKind::GithubAppToken => buf.starts_with(b"sk-"),
        };
        if contradicts {
            return Err(EnrolError::KindMismatch);
        }
        if kind.expiry_required() && expires_at.is_none() {
            return Err(EnrolError::ExpiryRequired);
        }
        let cred = Credential {
            kind,
            // All bytes are printable ASCII, so this is valid UTF-8.
            secret: Zeroizing::new(String::from_utf8_lossy(&buf).into_owned()),
            expires_at,
        };
        if cred.is_expired(now) {
            return Err(EnrolError::Expired);
        }
        Ok(cred)
    }

    pub fn kind(&self) -> CredentialKind {
        self.kind
    }

    pub fn expires_at(&self) -> Option<SystemTime> {
        self.expires_at
    }

    /// True when a declared expiry is at or within [`EXPIRY_MARGIN`] of `now`.
    pub fn is_expired(&self, now: SystemTime) -> bool {
        match self.expires_at {
            None => false,
            Some(t) => t <= now + EXPIRY_MARGIN,
        }
    }

    pub(crate) fn secret(&self) -> &str {
        &self.secret
    }

    /// Whether `text` quotes this credential (crate policy, section 3c): any
    /// eight characters in a row of it after its kind's known prefix, or its
    /// last four. A shorter quote from its start or middle, or a changed one,
    /// is not seen.
    pub(crate) fn quoted_in(&self, text: &[u8]) -> bool {
        fn word(w: &[u8]) -> u64 {
            w.iter().fold(0, |n, &b| n << 8 | u64::from(b))
        }
        let whole = self.secret.as_bytes();
        let own = self
            .kind
            .known_prefixes()
            .iter()
            .find_map(|p| whole.strip_prefix(p.as_bytes()))
            .unwrap_or(whole);
        let mut quotes = Zeroizing::new(own.windows(QUOTE_LEN).map(word).collect::<Vec<u64>>());
        quotes.sort_unstable();
        let tail = &whole[whole.len() - TAIL_LEN..];
        text.windows(TAIL_LEN).any(|w| w == tail)
            || text
                .windows(QUOTE_LEN)
                .any(|w| quotes.binary_search(&word(w)).is_ok())
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("kind", &self.kind)
            .field("expires_at", &self.expires_at)
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(2_000_000_000)
    }

    fn enrol(
        kind: CredentialKind,
        v: &[u8],
        exp: Option<SystemTime>,
    ) -> Result<Credential, EnrolError> {
        Credential::enrol(kind, v, exp, now())
    }

    #[test]
    fn another_providers_key_is_never_enrolled_as_an_anthropic_kind() {
        let anthropic = [
            CredentialKind::AnthropicApiKey,
            CredentialKind::AnthropicOauth,
        ];
        for v in [
            "sk-proj-relay-test-valueghijkl",
            "sk-svcacct-relay-test-valueghij",
            "sk-admin-relay-test-valueghijkl",
            "sk-relay-test-valueghijklmnop",
        ] {
            for k in anthropic {
                assert_eq!(
                    enrol(k, v.as_bytes(), None).err(),
                    Some(EnrolError::KindMismatch),
                    "{v} as {k:?}"
                );
            }
            // Declared as what it is, it is accepted.
            assert!(enrol(CredentialKind::OpenAiApiKey, v.as_bytes(), None).is_ok());
        }
        // And the reverse: an Anthropic value is never an OpenAI key.
        for v in [
            "sk-ant-api03-relay-test-value",
            "sk-ant-oat01-relay-test-value",
        ] {
            assert_eq!(
                enrol(CredentialKind::OpenAiApiKey, v.as_bytes(), None).err(),
                Some(EnrolError::KindMismatch),
                "{v}"
            );
        }
        // A value with no recognised prefix is accepted as its declared kind.
        for k in anthropic {
            assert!(enrol(k, b"relay-test-unprefixed-value-zz", None).is_ok());
        }
    }

    #[test]
    fn github_tokens_and_model_keys_never_cross() {
        let model_kinds = [
            CredentialKind::AnthropicApiKey,
            CredentialKind::AnthropicOauth,
            CredentialKind::OpenAiApiKey,
        ];
        for v in [
            "ghs_relaytestinstallationtokenAAAA",
            "ghp_relaytestpersonaltokenAAAAAAAA",
            "github_pat_relaytestfinegrainedAAAA",
        ] {
            for k in model_kinds {
                assert_eq!(
                    enrol(k, v.as_bytes(), None).err(),
                    Some(EnrolError::KindMismatch),
                    "{v} as {k:?}"
                );
            }
        }
        let exp = Some(now() + Duration::from_secs(3600));
        for v in [
            "sk-ant-api03-relay-test-value",
            "sk-proj-relay-test-value-zz",
        ] {
            assert_eq!(
                enrol(CredentialKind::GithubAppToken, v.as_bytes(), exp).err(),
                Some(EnrolError::KindMismatch),
                "{v}"
            );
        }
        assert!(
            enrol(
                CredentialKind::GithubAppToken,
                b"ghs_relaytestinstallationtokenAAAA",
                exp
            )
            .is_ok()
        );
        // An installation token must declare its expiry.
        assert_eq!(
            enrol(
                CredentialKind::GithubAppToken,
                b"ghs_relaytestinstallationtokenAAAA",
                None
            )
            .err(),
            Some(EnrolError::ExpiryRequired)
        );
    }

    #[test]
    fn kind_spelling_is_exact() {
        assert_eq!(
            CredentialKind::parse("anthropic-oauth"),
            Ok(CredentialKind::AnthropicOauth)
        );
        assert_eq!(
            CredentialKind::parse("anthropic-api-key"),
            Ok(CredentialKind::AnthropicApiKey)
        );
        for bad in [
            "",
            "oauth",
            "OAuth-Bearer",
            "apikey",
            "bearer",
            "auto",
            "guess",
        ] {
            assert_eq!(
                CredentialKind::parse(bad).unwrap_err(),
                EnrolError::UnknownKind,
                "{bad}"
            );
        }
    }

    #[test]
    fn refuses_empty_and_blank() {
        let k = CredentialKind::AnthropicApiKey;
        assert_eq!(enrol(k, b"", None).unwrap_err(), EnrolError::Empty);
        assert_eq!(enrol(k, b"\n", None).unwrap_err(), EnrolError::Empty);
        assert_eq!(enrol(k, b"\r\n", None).unwrap_err(), EnrolError::Empty);
        assert_eq!(enrol(k, b"   ", None).unwrap_err(), EnrolError::Malformed);
    }

    #[test]
    fn refuses_malformed_and_out_of_range_lengths() {
        let k = CredentialKind::AnthropicOauth;
        assert_eq!(
            enrol(k, b"abcdefghij klmnopqrstu", None).unwrap_err(),
            EnrolError::Malformed
        );
        assert_eq!(
            enrol(k, b"abcdefghij\tklmnopqrstu", None).unwrap_err(),
            EnrolError::Malformed
        );
        assert_eq!(
            enrol(k, b"abcdefghijklmnopqrstu\n\n", None).unwrap_err(),
            EnrolError::Malformed
        );
        assert_eq!(
            enrol(k, "abcdefghijklmnopqrstué".as_bytes(), None).unwrap_err(),
            EnrolError::Malformed
        );
        assert_eq!(
            enrol(k, b"short-token", None).unwrap_err(),
            EnrolError::TooShort
        );
        assert_eq!(
            enrol(k, &vec![b'a'; MAX_LEN + 1], None).unwrap_err(),
            EnrolError::TooLong
        );
        assert!(enrol(k, &vec![b'a'; MAX_LEN], None).is_ok());
    }

    #[test]
    fn strips_exactly_one_trailing_newline() {
        let c = enrol(
            CredentialKind::AnthropicApiKey,
            b"abcdefghijklmnopqrstuvwxyz\r\n",
            None,
        )
        .unwrap();
        assert_eq!(c.secret(), "abcdefghijklmnopqrstuvwxyz");
    }

    #[test]
    fn kind_is_declared_not_inferred() {
        // No recognised prefix: accepted as whichever kind was declared.
        let v = b"plain-value-with-no-provider-prefix";
        assert_eq!(
            enrol(CredentialKind::AnthropicApiKey, v, None)
                .unwrap()
                .kind(),
            CredentialKind::AnthropicApiKey
        );
        assert_eq!(
            enrol(CredentialKind::AnthropicOauth, v, None)
                .unwrap()
                .kind(),
            CredentialKind::AnthropicOauth
        );
        // An OAuth-looking value declared as OAuth stays OAuth, and an
        // API-key-looking value declared as an API key stays an API key.
        assert_eq!(
            enrol(
                CredentialKind::AnthropicOauth,
                b"sk-ant-oat01-xxxxxxxxxxxxxxxx",
                None
            )
            .unwrap()
            .kind(),
            CredentialKind::AnthropicOauth
        );
        assert_eq!(
            enrol(
                CredentialKind::AnthropicApiKey,
                b"sk-ant-api03-xxxxxxxxxxxxxxxx",
                None
            )
            .unwrap()
            .kind(),
            CredentialKind::AnthropicApiKey
        );
    }

    #[test]
    fn refuses_a_prefix_that_contradicts_the_declared_kind() {
        assert_eq!(
            enrol(
                CredentialKind::AnthropicApiKey,
                b"sk-ant-oat01-xxxxxxxxxxxxxxxx",
                None
            )
            .unwrap_err(),
            EnrolError::KindMismatch
        );
        assert_eq!(
            enrol(
                CredentialKind::AnthropicOauth,
                b"sk-ant-api03-xxxxxxxxxxxxxxxx",
                None
            )
            .unwrap_err(),
            EnrolError::KindMismatch
        );
    }

    #[test]
    fn refuses_expired_and_nearly_expired() {
        let k = CredentialKind::AnthropicOauth;
        let v = b"abcdefghijklmnopqrstuvwxyz";
        assert_eq!(
            enrol(k, v, Some(now() - Duration::from_secs(1))).unwrap_err(),
            EnrolError::Expired
        );
        assert_eq!(
            enrol(k, v, Some(now() + EXPIRY_MARGIN)).unwrap_err(),
            EnrolError::Expired
        );
        let c = enrol(k, v, Some(now() + EXPIRY_MARGIN + Duration::from_secs(1))).unwrap();
        assert!(!c.is_expired(now()));
        assert!(c.is_expired(now() + Duration::from_secs(2)));
    }

    #[test]
    fn debug_and_errors_never_show_the_value() {
        let secret = "sk-ant-oat01-SECRETSECRETSECRET";
        let c = enrol(CredentialKind::AnthropicOauth, secret.as_bytes(), None).unwrap();
        assert!(!format!("{c:?}").contains("SECRET"));
        let e = enrol(CredentialKind::AnthropicApiKey, secret.as_bytes(), None).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("SECRET"));
    }
}
