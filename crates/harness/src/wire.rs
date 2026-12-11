//! What the kernel sends a harness instance, and what the adapter reports.
//!
//! Tool calls are named by the harness's own tool-call ID (`tool_call`), and
//! in-band calls by the ID the adapter reports for them (`call`). Inputs are
//! named by the kernel's [`InputId`]; a turn is named by the input that
//! started it (kernel-v1 section 3.5, decision V14).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The kernel's identifier for one input: a prompt or a steer. A turn is
/// named by the input that started it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InputId(String);

impl InputId {
    /// An input ID: 1 to 200 printable ASCII characters, no spaces.
    pub fn new(id: impl Into<String>) -> Result<Self, String> {
        let id = id.into();
        if id.is_empty() || id.len() > 200 || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(format!(
                "input id {id:?} is not 1 to 200 printable ASCII characters"
            ));
        }
        Ok(Self(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for InputId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which report reached the gate: the pre-tool hook, or a permission request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateRoute {
    Hook,
    Permission,
}

/// What the harness reported about one input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputState {
    /// Accepted and waiting.
    Queued,
    /// Taken into a turn: as that turn's prompt, or into the running turn.
    Started,
    /// Its turn, or its part of the running turn, finished.
    Completed,
    /// Dropped without running.
    Cancelled,
    /// Refused outright: positive evidence that it will not run (for
    /// example a steer whose turn has already ended).
    Refused,
}

/// A command for one harness instance. These are the kernel's harness
/// actions (kernel-v1 section 3.9), plus [`Command::Steer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Start a turn with this input (row T1).
    Prompt { input: InputId, text: String },
    /// Deliver an input into the running turn `turn` (rows T9a and T10).
    Steer {
        input: InputId,
        turn: InputId,
        text: String,
    },
    /// Interrupt the running turn `turn` (row T4).
    Interrupt { turn: InputId },
    /// Answer a gate report (rows 1 to 10).
    Answer {
        tool_call: String,
        route: GateRoute,
        allow: bool,
        /// Why, for a deny. Shown to the model.
        reason: Option<String>,
    },
    /// A Mitzo tool's result on its in-band call, cut to the result bound
    /// (row 12).
    InBandResult {
        call: String,
        ok: bool,
        content: String,
        truncated: bool,
    },
    /// The in-band call's outcome is unknown; the harness must not retry it
    /// (row 13).
    InBandUnknown { call: String },
    /// The in-band call was not run (rows 2 to 10 and 29).
    InBandNotRun { call: String, reason: String },
}

/// A fact the adapter reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A tool call reached the gate, before it runs. `tool` is the
    /// harness's native name; the launch plan's tool table maps it to a
    /// [`crate::ToolFunction`].
    Gate {
        route: GateRoute,
        tool_call: String,
        tool: String,
        args: Value,
    },
    /// A Mitzo tool was called in-band: delivery to the kernel (section 4.2).
    InBand {
        call: String,
        tool: String,
        args: Value,
    },
    /// A native tool's result.
    ToolResult {
        tool_call: String,
        is_error: bool,
        /// The harness says the tool may have run in part or in full.
        uncertain: bool,
        content: String,
    },
    /// The harness withdrew a gate report, or cancelled its in-band call.
    Withdraw { tool_call: String },
    /// What became of an input.
    Input { input: InputId, state: InputState },
    /// The harness announced a turn (for example Claude Code's per-turn
    /// initialisation message).
    TurnAnnounced,
    /// A turn's result. `input` names the input the harness says the turn
    /// belongs to; `None` when it did not say, which the kernel treats as a
    /// turn it cannot match (row T10a). Never the subtype alone.
    TurnResult {
        input: Option<InputId>,
        is_error: bool,
    },
    /// After an interrupt, these inputs are still queued.
    InterruptLeftQueued { inputs: Vec<InputId> },
    /// Display-only content: assistant text, thinking, progress.
    Content { text: String },
    /// The instance exited, or its channel closed or failed.
    Exited,
    /// A message the adapter could not read, or one outside the protocol.
    Invalid { detail: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_ids_are_bounded_printable_ascii() {
        assert!(InputId::new("in-1").is_ok());
        assert!(InputId::new("").is_err());
        assert!(InputId::new("has space").is_err());
        assert!(InputId::new("x".repeat(201)).is_err());
        assert_eq!(
            serde_json::to_string(&InputId::new("in-1").unwrap()).unwrap(),
            r#""in-1""#
        );
    }

    #[test]
    fn routes_and_states_are_snake_case() {
        assert_eq!(
            serde_json::to_string(&GateRoute::Permission).unwrap(),
            r#""permission""#
        );
        assert_eq!(
            serde_json::to_string(&InputState::Refused).unwrap(),
            r#""refused""#
        );
    }
}
