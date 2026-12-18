//! Typed codec for the Codex CLI app-server protocol.
//!
//! Codex started as
//!
//! ```text
//! codex app-server
//! ```
//!
//! speaks JSON-RPC 2.0 (without the `"jsonrpc"` member) over standard input
//! and output, one JSON object per line. The host sends requests
//! (`initialize`, `thread/start`, `turn/start`, `turn/steer`,
//! `turn/interrupt`, ...) and answers Codex's requests (approvals before a
//! command runs or a file changes, tool calls, token refreshes); Codex sends
//! notifications about threads, turns and their items. This crate parses and
//! serialises those lines. It does not decide what to do with them.
//!
//! The types are pinned to Codex CLI [`CODEX_CLI_VERSION`]. The fixtures
//! under `fixtures/` were captured from that version against a stub model,
//! and the tests check every captured line against these types and against
//! the schema the same binary generates (`schema/`).
//!
//! # Typed, named and unknown
//!
//! - **Typed**: the methods a host acts on are decoded strictly. Each typed
//!   params and result type has exactly the schema's required members, with
//!   the right JSON types; members it does not name are kept in `extra`.
//!   Every server request is typed, so a host can answer or refuse each.
//! - **Named**: every other method of the pinned schema decodes as `Named`,
//!   its params kept as they are. The closed list is the committed schema
//!   summary.
//! - **Unknown**: a method not in the pinned schema decodes as `Unknown`. The
//!   kernel treats it as a protocol violation.
//!
//! A line that is not a JSON-RPC message, or a typed message without its
//! required members, fails with the shared
//! [`DecodeError`], which names the stage
//! and keeps the line.
//!
//! Nothing is dropped: re-encoding a decoded line gives the same JSON value.
//! Lines this crate encodes decode and re-encode byte for byte.
//!
//! # Answers
//!
//! A response does not name its method; the caller knows it from the id of
//! the request it sent. Read a [`Response`] with [`Response::result_as`].
//! To answer a server request, send a [`Response`] made with
//! [`Response::new`], or refuse it with [`ErrorResponse::refuse`].
//!
//! # Debug
//!
//! Messages can carry credentials: `account/login/start` sends an API key or
//! token, an answer to `account/chatgptAuthTokens/refresh` returns one. The
//! encoding carries them as it must, but `Debug` does not print them:
//! responses, error responses, requests, notifications, every method union
//! and the shared `DecodeError` (whose kept line can hold one) print their
//! JSON with the value of every credential-named member replaced by
//! `<redacted>` (`mitzo_protocol_support::redact`). `tests/redaction.rs`
//! checks each level.

pub mod client;
mod jsonrpc;
mod message;
pub mod methods;
pub mod server;
mod sets;
pub mod thread;

pub use jsonrpc::{ErrorResponse, REFUSED, RequestId, Response, RpcError};
pub use message::{
    ClientMessage, Message, Notification, Request, ServerMessage, decode_client, decode_server,
};
pub use methods::{MethodKind, MethodUnion};
pub use mitzo_protocol_support::{DecodeError, DecodeStage, Extra, LineError, WireMessage};
pub use sets::{
    ApprovalMode, AskForApproval, HookEventName, HookRunStatus, ItemStatus, SandboxMode,
    ThreadActiveFlag, TurnStatus,
};

/// The Codex CLI version these types and fixtures are pinned to.
pub const CODEX_CLI_VERSION: &str = "0.171.0";
