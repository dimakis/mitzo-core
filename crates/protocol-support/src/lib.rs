//! Shared building blocks for the harness protocol codecs
//! (`mitzo-claude-protocol`, `mitzo-codex-protocol`).
//!
//! Each codec types its own harness's messages. What is the same for every
//! harness lives here once:
//!
//! - [`open_enum!`]: string sets a protocol documents as open; unknown values
//!   are kept as `Other`.
//! - [`tagged`]: tolerant tagged unions, where a known tag is decoded
//!   strictly and an unknown tag keeps its whole object, and the
//!   `deserialize_with` helpers that keep `null` and absence apart.
//! - [`DecodeError`]: the one decode error every codec returns. It keeps the
//!   line and names a stage from a small shared set, so a harness driver can
//!   report a violation without knowing which harness sent the line.
//! - [`WireMessage`]: a message a host writes, and the check every line
//!   passes before it may be written (one line, and it reads back as the same
//!   message).
//! - [`redact`]: keeping credentials out of `Debug` output: the JSON of a
//!   message printed with every credential-named member hidden.
//!   [`DecodeError`]'s `Debug` prints its kept line that way.
//! - `fixtures` (feature `fixtures`): loading captured fixtures, the
//!   placeholders a capture writes, and random JSON for property tests.
//!
//! Serde only: nothing here starts a process or does I/O, apart from the
//! fixture loader behind the `fixtures` feature.

mod decode;
#[cfg(feature = "fixtures")]
pub mod fixtures;
mod open_enum;
pub mod redact;
pub mod tagged;
mod wire;

pub use decode::{DecodeError, DecodeStage, json_kind, parse_line, strip_terminator};
pub use wire::{LineError, WireMessage};

/// Members of a known message that a codec does not name.
pub type Extra = serde_json::Map<String, serde_json::Value>;

// The exported macros name these through `$crate`, so a codec using them
// needs no particular serde import of its own.
#[doc(hidden)]
pub use serde;
#[doc(hidden)]
pub use serde_json;
