//! The Mitzo application's gateway (step I3 of the first v1 integration
//! slice; application spec sections 3.1 to 3.3, 3.5 and 3.8).
//!
//! It does four things, and nothing else:
//!
//! - **Sign-in.** One owner; each device gets a login that expires. A request
//!   without a live login is refused. The logins are the only thing the
//!   gateway stores ([`logins`], one PostgreSQL table).
//! - **Commands pass through.** A command is made on the device, with its
//!   command ID and the session revision it expects. The gateway forwards it
//!   unchanged under the owner's role and returns the kernel's answer
//!   ([`kernel::Kernel::command`]). A retry is the same command with the same
//!   ID; the kernel answers it with the original receipt.
//! - **Events pass through.** One subscription to the kernel, relayed to
//!   signed-in devices in the kernel's own shape, by cursor, over one event
//!   stream ([`http`]). No acknowledgements, snapshots or periodic resync.
//! - **Working copies are made before an open.** For a chat on one of the
//!   repositories the owner configured, a new clone the session will own
//!   ([`working_copies`]). The device names it in the open it makes; the
//!   gateway never runs Git in it afterwards.
//!
//! # A login is not a grant
//!
//! Nothing here revokes, cancels or closes anything at the kernel when a
//! device disconnects or a login expires or is signed out (kernel design
//! note, sections 3.6 and 3.12). An expired login only ends that device's
//! own requests and its own event stream. The gateway composes no command.

pub mod apns;
pub mod chats;
pub mod client_files;
pub mod config;
pub mod http;
pub mod kernel;
pub mod logins;
pub mod needs_you;
pub mod passphrase;
pub mod pg;
pub mod push;
pub mod service_feed;
pub mod working_copies;

#[cfg(test)]
mod tests;

use std::sync::Arc;

/// An unexpected failure, reported for the operator. Carries no credential,
/// passphrase, token or event content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The failing stage, for example `kernel_connect`.
    pub stage: &'static str,
    /// A stable code, for example `kernel_unreachable`.
    pub code: &'static str,
    /// What went wrong.
    pub detail: String,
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
