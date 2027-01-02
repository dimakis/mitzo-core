//! The Mitzo application's services process (application spec, `docs/app.md`
//! sections 3.1, 3.4 and 3.5; MVP 2 slice P1, the rest of section 9's slice 1).
//!
//! The application's server is two processes so that code handling an
//! agent's input holds none of the owner's credentials (application spec,
//! section 3.4). This is the second of them. The gateway holds the owner's
//! kernel credential and his GitHub login; this process holds neither: its
//! configuration has no field for either, and it keeps nothing it inherits
//! that could be one ([`boundary`]).
//!
//! It does these things, and nothing else:
//!
//! - **Its own store.** One PostgreSQL schema, `services`, owned by its own
//!   role, which has no right at all on the gateway's schema. The gateway's
//!   role reads this schema and cannot write it ([`store`]). Migrations are
//!   versioned and only go forward; the process refuses to start against a
//!   store whose recorded versions it does not know.
//! - **It runs Mitzo's own tools** ([`provider`]): the calls the kernel sends
//!   it as `provider:mitzo`, each once ([`operations`]). [`tools`] is the
//!   table of them: what an agent is told of each, and the rules each follows.
//!   Those for work items ([`work`]) ask the work-item service through its
//!   interface ([`work_service`]); this process never opens that service's
//!   store.
//! - **It reads the owner's published knowledge** ([`knowledge`]) for one of
//!   those tools: the latest publication, if it can be verified.
//! - **It reads the public web for agents** ([`web`]), as a provider of its own,
//!   `provider:web`, because a page can be slow.
//! - **It runs commands on the owner's Google Workspace for agents** ([`gws`]),
//!   to read and to write, as `provider:gws`. The sign-in is the `gws`
//!   program's. The kernel asks the owner first.
//! - **It hosts named services** ([`service`]): the tool provider, the
//!   pull-request watch and the flow runner (decision F1). All but the tool
//!   provider follow the gateway's channel: each reads the content-free
//!   session state the gateway forwards (`apps/gateway/src/service_feed.rs`)
//!   as `service:<name>`, from its own stored cursor, and persists that
//!   cursor. Each has its own connection, so one starting or stopping does
//!   not touch another.
//! - **It keeps the session inbox** ([`inbox`]): the queue of input for
//!   existing sessions that did not come from the owner, and what sends it
//!   ([`inbox::deliver`]), over two connections to the kernel
//!   ([`inbox::connections`]). It is sent only if the configuration has the
//!   credential for that. Nothing hands a row over yet.
//! - **It can read pull requests from GitHub** ([`pull_requests`]), with a
//!   credential of its own that can only read. Nothing calls this yet: the
//!   pull-request watch will.
//! - **It takes from the gateway what only the gateway knows** ([`channel`]):
//!   the owner's holds, his changes to what services own, and every session's
//!   state without content. No other caller is accepted there.
//! - **It reports health and takes local control** ([`http`]): one loopback
//!   listener, `GET /health` and a start and stop for each named service.
//!   This is the process's own control surface for its operator, not for
//!   either of the two authenticated callers of the application spec: the
//!   gateway has its channel, and the orchestrator's hand-over interface is
//!   not built yet.
//!
//! The only commands it sends the kernel are the inbox's turns and steers, to
//! the sessions where the owner lets it. Stopping this process, or any named
//! service in it, stops no turn. While the tool provider is stopped, the kernel denies
//! a call to one of its tools as `provider_unavailable`.

pub mod boundary;
pub mod channel;
pub mod check;
pub mod config;
pub mod feed;
pub mod gws;
pub mod http;
pub mod inbox;
pub mod knowledge;
pub mod operations;
mod parallel;
pub mod provider;
pub mod pull_requests;
pub mod service;
pub mod store;
mod tls;
pub mod tools;
pub mod web;
pub mod work;
pub mod work_service;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use mitzo_crypto_provider::digest::sha256;

/// An unexpected failure, reported for the operator. Carries no credential
/// and no event content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The failing stage, for example `feed_connect`.
    pub stage: &'static str,
    /// A stable code, for example `feed_unreachable`.
    pub code: &'static str,
    /// What went wrong.
    pub detail: String,
}

/// The SHA-256 of `bytes`, in lower-case hex digits.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Where diagnostics go.
pub type DiagnosticSink = Arc<dyn Fn(Diagnostic) + Send + Sync>;

/// One diagnostic per line on standard error, as JSON.
pub fn stderr_diagnostics() -> DiagnosticSink {
    Arc::new(|d: Diagnostic| {
        let line = serde_json::json!({
            "stage": d.stage,
            "code": d.code,
            "detail": d.detail,
        });
        eprintln!("{line}");
    })
}
