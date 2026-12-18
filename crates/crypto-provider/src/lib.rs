//! # mitzo-crypto-provider: the workspace's one choice of cryptography
//!
//! Every cryptographic primitive the workspace uses comes from here: the
//! rustls [`CryptoProvider`] for TLS ([`tls_provider`]), SHA-256
//! ([`digest`]), the system random source ([`rand`]) and PBKDF2
//! ([`pbkdf2`]). No other workspace crate depends on a backend (ring,
//! aws-lc-rs, aws-lc-sys, aws-lc-fips-sys) or selects one through rustls or
//! rcgen; `tests/backend_isolation.rs` fails if one does. Swapping the
//! backend is therefore a Cargo feature of this crate:
//!
//! | Feature | Backend | TLS key exchange, in preference order |
//! |---|---|---|
//! | `aws-lc-rs` (default) | aws-lc-rs over AWS-LC | X25519MLKEM768, then secp384r1, X25519, secp256r1 |
//! | `fips` | aws-lc-rs over the AWS-LC FIPS module | X25519MLKEM768, then secp384r1, secp256r1 |
//!
//! Both offer the hybrid post-quantum X25519MLKEM768 first and fall back to
//! a classical group for a peer without it. A FIPS build is made by adding
//! the feature, for example
//! `cargo build -p mitzo-gateway --features mitzo-crypto-provider/fips`.
//! What a FIPS build does and does not establish is in
//! `docs/crypto-provider.md`.
//!
//! Every binary that uses this crate calls [`check`] (or [`install_default`],
//! which calls it) before anything else. In a FIPS build it refuses to start
//! unless the provider reports FIPS mode ([`CryptoProvider::fips`]).

#[cfg(not(feature = "aws-lc-rs"))]
compile_error!(
    "mitzo-crypto-provider needs a backend: the `aws-lc-rs` (default) or `fips` feature"
);

use std::fmt;

#[cfg(feature = "tls")]
pub use rustls::crypto::CryptoProvider;

/// rcgen, with its key generation on this crate's backend. For crates that
/// make test certificates; depend on it through the `rcgen` feature.
#[cfg(feature = "rcgen")]
pub use rcgen;

/// A cryptography backend this crate can be built with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// aws-lc-rs over AWS-LC (the `aws-lc-rs` feature, the default).
    AwsLcRs,
    /// aws-lc-rs over the AWS-LC FIPS module (the `fips` feature).
    AwsLcFips,
}

impl Backend {
    /// A short name for logs and diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            Self::AwsLcRs => "aws-lc-rs",
            Self::AwsLcFips => "aws-lc-rs (AWS-LC FIPS module)",
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The backend this build uses.
pub const BACKEND: Backend = if cfg!(feature = "fips") {
    Backend::AwsLcFips
} else {
    Backend::AwsLcRs
};

/// Whether this is a FIPS build (the `fips` feature).
pub const FIPS: bool = cfg!(feature = "fips");

/// Why a binary must not start, or could not install its TLS provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupError {
    /// A FIPS build whose cryptographic module is not in FIPS mode, or whose
    /// TLS provider has a component that is not FIPS-approved.
    NotFips,
    /// Another rustls provider was already installed as the process default.
    AlreadyInstalled,
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFips => f.write_str(
                "crypto_not_fips: this is a FIPS build, but its cryptographic module \
                 does not report FIPS mode; refusing to start",
            ),
            Self::AlreadyInstalled => f.write_str(
                "crypto_provider_installed: a TLS provider was already installed \
                 as the process default",
            ),
        }
    }
}

impl std::error::Error for StartupError {}

/// Checks this build's cryptography may be used. Call it first in every
/// binary's `main`.
///
/// A FIPS build passes only if aws-lc-rs reports the module in FIPS mode
/// (`aws_lc_rs::try_fips_mode`, which runs its power-on self tests) and, with
/// the `tls` feature, every component of [`tls_provider`] reports itself
/// FIPS-approved ([`CryptoProvider::fips`]). Any other build always passes.
pub fn check() -> Result<(), StartupError> {
    if FIPS && !fips_mode() {
        return Err(StartupError::NotFips);
    }
    Ok(())
}

fn fips_mode() -> bool {
    let module = aws_lc_rs::try_fips_mode().is_ok();
    #[cfg(feature = "tls")]
    let module = module && tls_provider().fips();
    module
}

/// The TLS provider for every rustls configuration in the workspace.
///
/// The default build is rustls's aws-lc-rs provider, whose key exchange
/// groups are X25519MLKEM768 (hybrid post-quantum), then the classical
/// secp384r1, X25519 and secp256r1 for a peer without it. The FIPS build is
/// `rustls::crypto::default_fips_provider()`: the same provider with only
/// the groups and suites rustls marks FIPS-approved, X25519MLKEM768 first.
#[cfg(feature = "tls")]
pub fn tls_provider() -> CryptoProvider {
    #[cfg(feature = "fips")]
    {
        rustls::crypto::default_fips_provider()
    }
    #[cfg(not(feature = "fips"))]
    {
        rustls::crypto::aws_lc_rs::default_provider()
    }
}

/// [`check`]s, then installs [`tls_provider`] as the process's default
/// rustls provider, for libraries that build their own configurations from
/// it.
#[cfg(feature = "tls")]
pub fn install_default() -> Result<(), StartupError> {
    check()?;
    tls_provider()
        .install_default()
        .map_err(|_| StartupError::AlreadyInstalled)
}

/// SHA-256.
pub mod digest {
    use aws_lc_rs::digest as backend;

    /// A SHA-256 digest's length in bytes.
    pub const SHA256_LEN: usize = 32;

    /// The SHA-256 digest of `data`.
    pub fn sha256(data: &[u8]) -> [u8; SHA256_LEN] {
        finish(backend::digest(&backend::SHA256, data))
    }

    fn finish(d: backend::Digest) -> [u8; SHA256_LEN] {
        let mut out = [0u8; SHA256_LEN];
        out.copy_from_slice(d.as_ref());
        out
    }

    /// An incremental SHA-256, for input read in pieces.
    #[derive(Clone)]
    pub struct Sha256(backend::Context);

    impl std::fmt::Debug for Sha256 {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Sha256").finish_non_exhaustive()
        }
    }

    impl Default for Sha256 {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Sha256 {
        /// An empty hash.
        pub fn new() -> Self {
            Self(backend::Context::new(&backend::SHA256))
        }

        /// Adds `data`.
        pub fn update(&mut self, data: &[u8]) {
            self.0.update(data);
        }

        /// The digest of everything added.
        pub fn finish(self) -> [u8; SHA256_LEN] {
            finish(self.0.finish())
        }
    }
}

/// The operating system's random source, through the backend's DRBG.
pub mod rand {
    use std::fmt;

    /// The random source failed. Nothing more is known; callers refuse the
    /// operation that needed the bytes.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RandomUnavailable;

    impl fmt::Display for RandomUnavailable {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("random_unavailable: the system's random source failed")
        }
    }

    impl std::error::Error for RandomUnavailable {}

    /// Fills `buf` with random bytes.
    pub fn fill(buf: &mut [u8]) -> Result<(), RandomUnavailable> {
        aws_lc_rs::rand::fill(buf).map_err(|_| RandomUnavailable)
    }

    /// `N` random bytes.
    pub fn array<const N: usize>() -> Result<[u8; N], RandomUnavailable> {
        let mut b = [0u8; N];
        fill(&mut b)?;
        Ok(b)
    }
}

/// PBKDF2 with HMAC-SHA256 (RFC 8018).
///
/// In a FIPS build the module approves a derivation only with a salt of at
/// least 16 bytes, a secret of at least 14 bytes and at least 1,000
/// iterations; outside those it still computes the same value.
pub mod pbkdf2 {
    use std::num::NonZeroU32;

    use aws_lc_rs::pbkdf2 as backend;

    /// The fewest secret bytes a FIPS build approves.
    pub const FIPS_MIN_SECRET_LEN: usize = 14;
    /// The fewest salt bytes a FIPS build approves.
    pub const FIPS_MIN_SALT_LEN: usize = 16;

    /// Derives `out.len()` bytes from `secret` and `salt`.
    pub fn derive_hmac_sha256(iterations: NonZeroU32, salt: &[u8], secret: &[u8], out: &mut [u8]) {
        backend::derive(backend::PBKDF2_HMAC_SHA256, iterations, salt, secret, out);
    }

    /// Whether `secret` and `salt` derive `previous`, compared in constant
    /// time.
    pub fn verify_hmac_sha256(
        iterations: NonZeroU32,
        salt: &[u8],
        secret: &[u8],
        previous: &[u8],
    ) -> bool {
        backend::verify(
            backend::PBKDF2_HMAC_SHA256,
            iterations,
            salt,
            secret,
            previous,
        )
        .is_ok()
    }
}

/// ECDSA P-256 with SHA-256 (ES256, RFC 7518 section 3.4), as JSON Web
/// Tokens use it: fixed-length `r || s` signatures.
pub mod sign {
    use std::fmt;

    use aws_lc_rs::signature::{
        ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair,
        UnparsedPublicKey,
    };

    /// An ES256 signature's length: `r` and `s`, 32 bytes each.
    pub const ES256_SIGNATURE_LEN: usize = 64;

    /// Why a key or a signature could not be made. Carries no key material.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SignError {
        /// The bytes are not a PKCS#8 P-256 private key this backend accepts.
        KeyRejected,
        /// Signing or key generation failed inside the backend.
        Failed,
    }

    impl fmt::Display for SignError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self {
                Self::KeyRejected => "es256_key_rejected: not a PKCS#8 P-256 private key",
                Self::Failed => "es256_failed: the signing backend failed",
            })
        }
    }

    impl std::error::Error for SignError {}

    /// A P-256 private key, loaded once and used for many signatures.
    pub struct Es256Key(EcdsaKeyPair);

    impl fmt::Debug for Es256Key {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("Es256Key").finish_non_exhaustive()
        }
    }

    impl Es256Key {
        /// Loads a PKCS#8 private key (DER), such as an Apple `.p8` file's
        /// contents after PEM decoding.
        pub fn from_pkcs8(der: &[u8]) -> Result<Self, SignError> {
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der)
                .map(Self)
                .map_err(|_| SignError::KeyRejected)
        }

        /// The ES256 signature of `msg`: `r || s`.
        pub fn sign(&self, msg: &[u8]) -> Result<[u8; ES256_SIGNATURE_LEN], SignError> {
            let sig = self
                .0
                .sign(&aws_lc_rs::rand::SystemRandom::new(), msg)
                .map_err(|_| SignError::Failed)?;
            sig.as_ref().try_into().map_err(|_| SignError::Failed)
        }

        /// The public key, as an uncompressed SEC1 point (65 bytes).
        pub fn public_key(&self) -> Vec<u8> {
            self.0.public_key().as_ref().to_vec()
        }
    }

    /// Whether `sig` (`r || s`) is `public`'s ES256 signature of `msg`.
    /// `public` is an uncompressed SEC1 point, as [`Es256Key::public_key`]
    /// gives.
    pub fn verify_es256(public: &[u8], msg: &[u8], sig: &[u8]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public)
            .verify(msg, sig)
            .is_ok()
    }

    /// A fresh P-256 private key as PKCS#8 (DER). For tests that need a
    /// throwaway key.
    pub fn generate_es256_pkcs8() -> Result<Vec<u8>, SignError> {
        EcdsaKeyPair::generate_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            &aws_lc_rs::rand::SystemRandom::new(),
        )
        .map(|d| d.as_ref().to_vec())
        .map_err(|_| SignError::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn es256_signs_verifies_and_never_shows_its_key() {
        use sign::*;
        fn send_sync<T: Send + Sync>() {}
        send_sync::<Es256Key>();
        let der = generate_es256_pkcs8().unwrap();
        let key = Es256Key::from_pkcs8(&der).unwrap();
        let sig = key.sign(b"header.claims").unwrap();
        assert_eq!(sig.len(), ES256_SIGNATURE_LEN);
        let public = key.public_key();
        assert_eq!(public.len(), 65);
        assert!(verify_es256(&public, b"header.claims", &sig));
        assert!(!verify_es256(&public, b"header.claimz", &sig));
        assert_eq!(format!("{key:?}"), "Es256Key { .. }");
        assert_eq!(
            Es256Key::from_pkcs8(b"not a key").unwrap_err(),
            SignError::KeyRejected
        );
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_standard_vectors() {
        // FIPS 180-2, appendix B.1, and the empty string.
        assert_eq!(
            hex(&digest::sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&digest::sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut h = digest::Sha256::new();
        h.update(b"a");
        h.update(b"bc");
        assert_eq!(h.finish(), digest::sha256(b"abc"));
    }

    #[test]
    fn random_bytes_differ_between_draws() {
        let a: [u8; 32] = rand::array().unwrap();
        let b: [u8; 32] = rand::array().unwrap();
        assert_ne!(a, b);
        let mut empty = [];
        rand::fill(&mut empty).unwrap();
    }

    #[test]
    fn pbkdf2_matches_rfc_7914_and_verifies_only_its_secret() {
        // RFC 7914, section 11: PBKDF2-HMAC-SHA256, P = "passwd",
        // S = "salt", c = 1, dkLen = 64 (first 32 bytes here).
        let one = std::num::NonZeroU32::new(1).unwrap();
        let mut out = [0u8; 32];
        pbkdf2::derive_hmac_sha256(one, b"salt", b"passwd", &mut out);
        assert_eq!(
            hex(&out),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc"
        );
        assert!(pbkdf2::verify_hmac_sha256(one, b"salt", b"passwd", &out));
        assert!(!pbkdf2::verify_hmac_sha256(one, b"salt", b"passwe", &out));
    }

    #[test]
    fn the_backend_matches_the_features() {
        assert_eq!(FIPS, cfg!(feature = "fips"));
        assert_eq!(BACKEND == Backend::AwsLcFips, FIPS);
    }

    #[cfg(not(feature = "fips"))]
    #[test]
    fn a_non_fips_build_always_starts() {
        assert_eq!(check(), Ok(()));
    }

    #[cfg(feature = "fips")]
    #[test]
    fn a_fips_build_runs_the_module_in_fips_mode_and_starts() {
        assert_eq!(aws_lc_rs::try_fips_mode(), Ok(()));
        #[cfg(feature = "tls")]
        assert!(tls_provider().fips());
        assert_eq!(check(), Ok(()));
    }

    #[cfg(feature = "tls")]
    mod tls {
        use super::super::*;
        use rustls::NamedGroup;

        fn groups() -> Vec<NamedGroup> {
            tls_provider().kx_groups.iter().map(|g| g.name()).collect()
        }

        #[test]
        fn hybrid_post_quantum_key_exchange_comes_first() {
            assert_eq!(groups().first(), Some(&NamedGroup::X25519MLKEM768));
        }

        #[test]
        fn a_peer_without_it_still_gets_a_classical_group() {
            let g = groups();
            assert!(g.contains(&NamedGroup::secp256r1), "{g:?}");
            assert!(g.contains(&NamedGroup::secp384r1), "{g:?}");
        }

        #[cfg(not(feature = "fips"))]
        #[test]
        fn the_default_build_offers_x25519_alone_too() {
            assert!(groups().contains(&NamedGroup::X25519));
            assert!(!tls_provider().fips());
        }

        #[cfg(feature = "fips")]
        #[test]
        fn the_fips_build_offers_only_approved_groups() {
            // X25519 alone is not FIPS-approved; rustls filters it out.
            assert!(!groups().contains(&NamedGroup::X25519));
        }
    }
}
