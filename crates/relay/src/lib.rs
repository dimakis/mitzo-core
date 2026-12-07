//! # mitzo-relay: the per-session model relay
//!
//! Each agent session has no network except one relay, run by the kernel on a
//! loopback port. The relay holds the real model credential and forwards only
//! model requests to one fixed provider. The agent holds only a random,
//! per-session **stand-in** value, which is worthless anywhere except at its
//! own relay.
//!
//! This crate is the production form of the relay prototyped in kernel
//! experiment 3 (CHANNEL), which completed a real Claude Code turn under
//! macOS Seatbelt through the relay on 2026-12-07.
//!
//! ## Policy
//!
//! Every rule below is enforced in code and covered by a test against a stub
//! upstream (`tests/`). The policy is normative: a change to it is a change
//! to the kernel's model-connection contract.
//!
//! ### 1. One relay per session, on loopback, owned by the kernel
//!
//! - [`Relay::bind`] always binds `127.0.0.1` on an ephemeral port. The
//!   address is not configurable. The agent's sandbox profile allows an
//!   outbound connection to exactly this port.
//! - The agent authenticates with the session's [`StandIn`], presented as
//!   `authorization: Bearer <stand-in>` or `x-api-key: <stand-in>`. Every
//!   authentication header present must match; one is required. Comparison is
//!   constant time.
//! - The stand-in is 32 random bytes, hex encoded. It must be treated as
//!   readable by sibling processes of the same user (it sits in the agent's
//!   environment); it is protected by the network rule that stops a sibling
//!   reaching this relay, not by secrecy.
//!
//! ### 2. The credential is enrolled with an explicit kind
//!
//! - [`Credential::enrol`] takes a [`CredentialKind`]: [`CredentialKind::OAuthBearer`]
//!   (sent as `authorization: Bearer`, with the provider's OAuth beta flag) or
//!   [`CredentialKind::ApiKey`] (sent as `x-api-key`). The relay **never infers
//!   the kind from the token's text**. The prototype did, and a mis-pasted
//!   value was sent as the wrong kind.
//! - As a consistency check only, enrolment refuses a value whose well-known
//!   provider prefix contradicts the declared kind (`sk-ant-oat` declared as
//!   an API key, or `sk-ant-api` declared as OAuth). A value with no
//!   recognised prefix is accepted and sent as the declared kind.
//! - Fail closed: enrolment refuses an empty value, a value with whitespace,
//!   control or non-ASCII bytes, one shorter than [`credential::MIN_LEN`] or
//!   longer than [`credential::MAX_LEN`], and one whose declared expiry is
//!   within [`credential::EXPIRY_MARGIN`]. An expiry is re-checked before every
//!   forward; an expired credential is refused with 503 and no upstream call.
//!   Version 1 does no token refresh.
//! - The credential reaches the relay only over a pipe. The library reads it
//!   from a reader ([`Credential::enrol`]); the `mitzo-relay` binary reads it
//!   from its standard input and refuses to start unless that is a pipe or
//!   socket. It never takes a credential in its arguments or environment.
//!   The value is zeroed when dropped and redacted from `Debug`.
//!
//! ### 3. A fixed upstream over TLS, and a request allowlist
//!
//! - The upstream ([`Upstream`]) is fixed when the relay is built: one host
//!   and port over TLS with certificate verification. There is no plain-text
//!   mode. The binary's upstream is `api.anthropic.com:443` with the
//!   `webpki-roots` trust store.
//! - Allowed: `POST /v1/messages`, `POST /v1/messages/count_tokens`,
//!   `GET /v1/models` and `GET /v1/models/{id}`. A query string of
//!   `[A-Za-z0-9._~=&-]`, at most 256 bytes, is passed through (Claude Code
//!   sends `?beta=true`). Anything else is refused with 403.
//! - Optionally, a model allowlist ([`ModelPolicy::Only`]) refuses a message
//!   or token-count request whose JSON `model` is not on the list (403).
//! - `CONNECT` is refused with 405; absolute-form and asterisk-form targets
//!   with 403. The relay is not a general proxy.
//! - Redirects are not followed: an upstream 3xx is replaced with 502 and its
//!   `location` is not passed on. Each agent request causes at most one
//!   upstream request.
//! - Agent-supplied `authorization`, `x-api-key`, `proxy-authorization`,
//!   `cookie`, forwarding and hop-by-hop headers (and any header named in
//!   `connection`) are stripped. The relay sets `host`, `content-length`,
//!   `accept-encoding: identity`, `connection: close` and its own credential.
//! - Requests are strict HTTP/1.1: CRLF line endings, no obsolete line
//!   folding, no whitespace before a header colon, not both
//!   `content-length` and `transfer-encoding`, at most one `content-length`,
//!   only `chunked` transfer coding. Violations get 400. `expect:
//!   100-continue` is answered only after authentication and the allowlist
//!   pass; any other expectation gets 400.
//! - Sizes and times are bounded by [`Limits`]: request head, header count,
//!   request body (413 above it), upstream response head and total response
//!   bytes (the stream is cut at the cap), a deadline for reading the agent's
//!   request (408), an upstream connect timeout, an upstream idle timeout and
//!   an overall per-request deadline (504 if no response has started), and a
//!   cap on concurrent connections (503).
//!
//! ### 4. A per-session request budget
//!
//! - The relay forwards at most [`RelayConfig::budget`] requests upstream.
//!   A request past the cap is refused with 429 and is not forwarded. Only
//!   requests that pass every other check consume budget; each forwarded
//!   request consumes one unit whatever the upstream answers.
//! - Every refusal carries `x-should-retry: false`, so provider SDKs that honour
//!   it do not retry a policy refusal.
//!
//! ### 5. Logs carry no secrets
//!
//! - The access log ([`AccessLog`]) records only: a timestamp, the relay's
//!   name, the method (one of the standard methods or `OTHER`), the path (the
//!   matched allowlist route, or `-` for anything else, because a refused path
//!   is agent-controlled text), the status, the request and response sizes,
//!   and a fixed outcome code ([`Outcome`]).
//! - It never records a header value, a query string, a body, the credential
//!   or the stand-in. Errors are reduced to fixed codes before logging. The
//!   library prints only one fixed diagnostic (`access_log_write_failed`).
//!   Tests scan every file the relay writes, and the binary's output, for
//!   the credential, the stand-in and header values.
//!
//! ### Out of scope
//!
//! The policy gate, the kernel event log, token refresh, and choosing or
//! loading the credential (the kernel reads it from the Keychain and hands it
//! over the pipe).

pub mod credential;
mod http;
pub mod log;
pub mod policy;
mod server;
pub mod standin;
mod upstream;

pub use credential::{Clock, Credential, CredentialKind, EnrolError, SystemClock};
pub use log::{AccessLog, AccessRecord, JsonLinesLog, MemoryLog, Outcome};
pub use policy::{ModelPolicy, Route};
pub use server::{Limits, Relay, RelayConfig, RelayHandle};
pub use standin::StandIn;
pub use upstream::Upstream;
