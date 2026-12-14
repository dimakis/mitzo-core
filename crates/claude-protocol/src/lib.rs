//! Typed codec for Claude Code's stdio stream-json protocol.
//!
//! Claude Code started as
//!
//! ```text
//! claude -p --input-format stream-json --output-format stream-json --verbose
//! ```
//!
//! reads one JSON object per line on standard input and writes one JSON object
//! per line on standard output. This crate parses and serialises those lines.
//! It does not decide what to do with them.
//!
//! The types are pinned to Claude Code [`CLAUDE_CODE_VERSION`]. The fixtures
//! under `fixtures/` were captured from that version against a stub model, and
//! the tests check every captured line against these types.
//!
//! # Strict and tolerant
//!
//! - **Strict where the protocol is fixed.** A line must be a JSON object with
//!   a string `type`. A message of a type this crate knows must carry the
//!   fields that version requires, with the right JSON types; otherwise
//!   decoding fails with a [`DecodeError`] that names the stage and keeps the
//!   line. Closed sets are closed: a control response is `success` or `error`,
//!   a permission answer is `allow` or `deny`.
//! - **Tolerant where it is extensible.** A message, system subtype, control
//!   request subtype or content block of a type this crate does not know
//!   decodes as `Unknown`, holding the whole object. Fields a known type does
//!   not name are kept in its `extra` map. Open string sets (permission modes,
//!   result subtypes) keep values they do not know as `Other`.
//!
//! Nothing is dropped: re-encoding a decoded line gives the same JSON value,
//! with every member and every number (see [`decode_output`]). The bytes can
//! differ in two ways the protocol gives no meaning to: member order (this
//! crate writes members sorted by name) and number spelling (`1e-6` for
//! `0.000001`). Lines this crate encodes decode and re-encode byte for byte.
//!
//! # Direction
//!
//! [`OutputMessage`] is what Claude Code writes; [`InputMessage`] is what the
//! host writes. Control requests and responses travel both ways and share
//! their types (see [`control`]).

mod codec;
pub mod content;
pub mod control;
pub mod input;
pub mod output;
mod sets;

pub use codec::{decode_input, decode_output};
pub use input::InputMessage;
pub use mitzo_protocol_support::{DecodeError, DecodeStage, LineError, WireMessage};
pub use output::OutputMessage;

/// The Claude Code version these types and fixtures are pinned to.
pub const CLAUDE_CODE_VERSION: &str = "2.1.322";

/// Members of a known message that this crate does not name.
pub use mitzo_protocol_support::Extra;

pub use sets::{CommandState, PermissionMode, ResultSubtype};
