# Cryptography: one provider, a FIPS build by feature

Every cryptographic primitive in the workspace comes from one crate,
[`crates/crypto-provider`](../crates/crypto-provider) (`mitzo-crypto-provider`):

| Use | Function | Where |
|---|---|---|
| TLS (rustls) | `tls_provider()`, `install_default()` | relay upstream, gateway server, the gateway's APNs client, the test stubs |
| SHA-256 | `digest::sha256`, `digest::Sha256` | kernel record digests, kerneld credentials, custodian and harness digests, gateway tokens and feed, maintenance keys, admission |
| Random bytes | `rand::fill`, `rand::array` | kernel turn IDs, relay stand-ins, credentials, tokens, salts, nonces |
| PBKDF2-HMAC-SHA256 | `pbkdf2::derive_hmac_sha256`, `pbkdf2::verify_hmac_sha256` | the gateway owner's passphrase |
| ES256 (ECDSA P-256, SHA-256) | `sign::Es256Key`, `sign::verify_es256`, `sign::generate_es256_pkcs8` | the gateway's APNs provider token (JWT) |
| Test certificates | `rcgen` (re-export, `rcgen` feature) | relay tests, session-harness stub |

No other workspace crate depends on a backend (ring, aws-lc-rs, aws-lc-sys,
aws-lc-fips-sys, OpenSSL, BoringSSL, rcgen), turns on rustls's (or a
rustls-based crate's) default features, or names a backend feature.
`crates/crypto-provider/tests/backend_isolation.rs` fails the build if one does,
and CI fails if `cargo tree -i ring` finds ring in either build.

## The backends

The backend is a Cargo feature of the provider crate and nothing else:

| Build | Feature | Library | TLS key exchange, in preference order |
|---|---|---|---|
| Default | `aws-lc-rs` | aws-lc-rs over AWS-LC (`aws-lc-sys`) | X25519MLKEM768, secp384r1, X25519, secp256r1 |
| FIPS | `fips` | aws-lc-rs over the AWS-LC FIPS module (`aws-lc-fips-sys`) | X25519MLKEM768, secp384r1, secp256r1 |

Both prefer the hybrid post-quantum X25519MLKEM768 (ML-KEM-768 with X25519)
and fall back to a classical group for a peer without it. The FIPS build is
`rustls::crypto::default_fips_provider()`, which drops what rustls marks
unapproved: X25519 alone and ChaCha20-Poly1305.

Make a FIPS build by adding the feature to any build of the workspace or of a
binary in it:

```sh
cargo build -p mitzo-gateway --features mitzo-crypto-provider/fips
cargo check --workspace --all-targets --features mitzo-crypto-provider/fips
```

A dependent crate never turns the feature on itself (the isolation test refuses
it), so the same source makes either build.

### At startup

Every binary that uses the provider (`mitzo-kerneld`, `mitzo-relay`,
`mitzo-gateway`, `mitzo-maintenance`, `mitzo-admission`) calls
`mitzo_crypto_provider::check()` first. In a FIPS build it refuses to start,
with `crypto_not_fips`, unless

- aws-lc-rs reports the module in FIPS mode (`aws_lc_rs::try_fips_mode()`,
  which runs the module's power-on self tests), and
- every component of the TLS provider reports itself FIPS-approved
  (`rustls::crypto::CryptoProvider::fips()`).

The default build always passes. The gateway then installs the provider as the
process default with `install_default()`.

## Building

| Build | Needs, besides the Rust toolchain |
|---|---|
| Default | a C compiler (`cc`): Xcode command line tools on macOS, `build-essential` on Linux. `aws-lc-sys` builds from its prebuilt source lists without CMake on the usual targets. |
| FIPS | a C compiler, **CMake**, **Go** and **Perl**. |

What the FIPS requirements rest on, in `aws-lc-fips-sys` 0.14.6 (the version
in `Cargo.lock`):

- `builder/main.rs` always takes the CMake builder for a FIPS build
  (`if is_fips_build() { return cmake_builder_builder(); }`), and the CMake
  builder needs a `cmake` command.
- The bundled `aws-lc/CMakeLists.txt` stops with `Building AWS-LC for FIPS
  requires Go and Perl` when either is missing.
- `bindgen` is a build dependency but runs only where no bindings are
  pre-generated. They are for `x86_64`/`aarch64` Linux (glibc and musl) and
  macOS, so libclang is not needed there.
- With no `AWS_LC_FIPS_SYS_SYSTEM_DIR` set, the build script looks for an
  installed AWS-LC FIPS library (OpenSSL-style environment variables,
  pkg-config) and links one it finds. CI sets `AWS_LC_FIPS_SYS_USE_SYSTEM=0`
  so the FIPS job always builds the bundled source.

CI's `Rust FIPS build (ubuntu-latest)` job installs Go if the runner lacks
it, prints each tool's version, lints the whole workspace with the `fips`
feature, runs the provider crate's tests in FIPS mode (the module reports FIPS
mode, the startup check passes, X25519MLKEM768 comes first) and checks ring is
not built. The macOS build of the FIPS module, a shared library, was also run
locally on 2026-12-17 with the same result; CI does not repeat it.

## What a FIPS build does and does not establish

Verified for this change (2026-12-17), from the sources in the lockfile and
the FIPS build:

- The FIPS build links the AWS-LC FIPS module that `aws-lc-fips-sys` 0.14.6
  bundles. Its `include/openssl/base.h` gives AWS-LC version 4.3.0, and the
  crate's build script calls the FIPS 4.x line (`fips-2025-09-12-lts`) its
  floor. The crate's README still says it binds AWS-LC-FIPS 3.0.x; the bundled
  source is the newer line.
- At run time the module reports FIPS mode and passes its power-on self tests,
  and the provider's components all report FIPS-approved, or the binary does
  not start.
- The bundled module's source includes ML-KEM-512/768/1024 in its self tests
  and marks ML-KEM key generation, encapsulation and decapsulation as approved
  services in its service indicator.
- rustls 0.23.49 counts X25519MLKEM768 as FIPS-approved when the module is in
  FIPS mode. Its source gives the reasoning: ML-KEM in AWS-LC-FIPS 3.0 was
  "FIPS-pending", some regimes (for example FedRAMP rev 5 SC-13) accept
  pending implementations, and under SP 800-56C rev 2 a hybrid shared secret
  `Z' = Z || T` is approved when its first component `Z` is; in
  X25519MLKEM768 the ML-KEM share comes first.
- SHA-256, the random source and PBKDF2 go through the same module. The module
  approves PBKDF2 only with a salt of at least 16 bytes, a secret of at least
  14 bytes and at least 1,000 iterations. The gateway uses a 16-byte salt and
  600,000 iterations, and in a FIPS build requires a passphrase of at least 14
  characters (12 otherwise).

Not verified, so not claimed:

- **CMVP validation.** No CMVP certificate was checked for this module version
  or its ML-KEM. Whether AWS-LC 4.3.0 on the FIPS 4.x line has a certificate,
  is in process, or covers ML-KEM as an approved algorithm is unknown here.
  Check the NIST CMVP validated-modules and modules-in-process lists, and the
  certificate's security policy, before calling a build FIPS-validated.
- **Operating environment.** A certificate covers the operating environments
  and build procedure in its security policy. A module compiled by this
  workspace's build, on a CI runner or a Mac, is not thereby one of them.
- **Protocol level.** `check()` uses `CryptoProvider::fips()`, which covers
  the cryptography only. rustls's `ClientConfig::fips()` and
  `ServerConfig::fips()` also weigh TLS protocol settings (for example extended
  master secret for TLS 1.2); they are not checked at startup.
- **Cryptography outside the provider.** The gateway's PostgreSQL client
  (`tokio-postgres`, through `postgres-protocol`) authenticates with its own
  RustCrypto `sha2`, `hmac` and `md-5` and the `rand` crate, not this module.
  The relay and kerneld compare secrets in constant time with `subtle`, which
  implements no algorithm.

So a FIPS build is: the workspace's own cryptography and TLS running on the
AWS-LC FIPS module in FIPS mode, refusing to start otherwise, with hybrid
post-quantum key exchange first. Whether that meets a particular FIPS 140-3
requirement depends on the certificate and operating environment, which this
document does not establish.

## Adding a cryptographic use

Add the primitive to the provider crate, behind its backend, and call it from
there. Do not add a backend to another crate: the isolation test will fail.
The gateway's Apple push provider token (ES256) signs through
`sign::Es256Key`, and its APNs client config is built on `tls_provider()`.
