//! The Mitzo application's gateway (step I3 of the first v1 integration
//! slice; application spec sections 3.1 to 3.3, 3.5 and 3.8).
//!
//! It does these things, and nothing else:
//!
//! - **Sign-in.** One owner; each device gets a login that expires. A request
//!   without a live login is refused ([`logins`], one PostgreSQL table).
//! - **Commands pass through.** A command is made on the device, with its
//!   command ID and the session revision it expects. The gateway forwards it
//!   unchanged under the owner's role and returns the kernel's answer
//!   ([`kernel::Kernel::command`]). A retry is the same command with the same
//!   ID; the kernel answers it with the original receipt.
//! - **Events pass through.** One subscription to the kernel, relayed to
//!   signed-in devices in the kernel's own shape, by cursor, over one event
//!   stream ([`http`]). No acknowledgements, snapshots or periodic resync.
//! - **The owner's messages wait their turn.** A device hands over a
//!   message's text under its own ID; the gateway stores it and sends it,
//!   unchanged, as a turn or a steer when the session can take it, one steer
//!   at a time ([`deliver`], [`outbox`]). A stop records its hold before its
//!   commands are forwarded, in the store or, while the database is down, in
//!   a local file. These are the two delays the application's rule 5 allows;
//!   the gateway chooses only between turn and steer, and only for a
//!   message a signed-in device sent.
//! - **Services are told what only the gateway knows.** Over one local
//!   channel ([`services`]): the owner's holds, his changes to what services
//!   own, and every session's state without content. A stop waits a short
//!   time for services to confirm its hold, and never depends on them.
//! - **An API key passes through, once.** The owner adds one from a signed-in
//!   device; the gateway hands it to the kernel, keeps none of it, and
//!   records the try ([`secret_form`], [`add_key`], [`key_tries`]).
//! - **An approval is answered from the phone's notification.** With two
//!   secrets that are not its login, the phone fetches a waiting approval
//!   whole and approves it once or rejects it ([`phone_answers`]).
//! - **The owner's reactions stay here.** What he thinks of an agent's
//!   message is kept in the gateway's store for him to read back, and is
//!   never sent to the kernel, to services or to an agent ([`reactions`]).
//! - **What a chat is told is put together before an open.** One text, from
//!   the owner's published knowledge, the chat's agent profile and the
//!   working-copy line, kept under its digest and written where the kernel's
//!   daemon finds it ([`instructions`]). The device names the digest in the
//!   open it makes.
//! - **Working copies are made before an open.** For a chat on one of the
//!   repositories the owner configured, a new clone the session will own
//!   ([`working_copies`]). The device names it in the open it makes; the
//!   gateway never runs Git in it afterwards.
//! - **The owner's agent profiles are kept here.** What an agent is told, and
//!   what a new chat with it starts with, in revisions that never change
//!   ([`profiles`]).
//!
//! # A login is not a grant
//!
//! Nothing here revokes, cancels or closes anything at the kernel when a
//! device disconnects or a login expires or is signed out (kernel design
//! note, sections 3.6 and 3.12). An expired login only ends that device's
//! own requests and its own event stream. The gateway composes no command
//! but the turn or steer that carries an owner's message, and the approve or
//! reject that carries his answer on a notification.

pub mod add_key;
pub mod apns;
pub mod chats;
pub mod client_files;
pub mod config;
pub mod deliver;
pub mod http;
pub mod instructions;
pub mod kernel;
pub mod key_tries;
pub mod logins;
pub mod needs_you;
pub mod outbox;
pub mod passphrase;
pub mod pg;
pub mod phone_answers;
pub mod profiles;
pub mod push;
pub mod reactions;
pub mod secret_form;
pub mod service_feed;
pub mod services;
pub mod work_items;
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
