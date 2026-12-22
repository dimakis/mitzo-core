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
#[serde(try_from = "String", into = "String")]
pub struct InputId(String);

impl TryFrom<String> for InputId {
    type Error = String;

    /// Deserializing applies the same rule as [`InputId::new`].
    fn try_from(id: String) -> Result<Self, String> {
        InputId::new(id)
    }
}

impl From<InputId> for String {
    fn from(id: InputId) -> String {
        id.0
    }
}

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

/// Who supplied an input part (kernel-v1 section 3.5, the origin rule). The
/// kernel sets it from the authenticated caller, never from the payload. It
/// is information and grants nothing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The owner.
    Owner,
    /// Another session, by its ID.
    Agent(String),
    /// A configured service, by its name.
    Service(String),
}

impl Origin {
    /// `owner`, `agent:<session>` or `service:<name>`. `None` when a name is
    /// empty or not `[A-Za-z0-9._-]`: such an origin cannot be framed.
    pub fn label(&self) -> Option<String> {
        let ok = |s: &str| {
            !s.is_empty()
                && s.len() <= 200
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        };
        match self {
            Origin::Owner => Some("owner".into()),
            Origin::Agent(s) if ok(s) => Some(format!("agent:{s}")),
            Origin::Service(s) if ok(s) => Some(format!("service:{s}")),
            _ => None,
        }
    }
}

/// One part of an input: a text under its supplier's origin. An input is
/// one or more parts (a seed and a prompt, say), each from its own supplier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputPart {
    pub origin: Origin,
    pub text: String,
}

/// A command for one harness instance. These are the kernel's harness
/// actions (kernel-v1 section 3.9), plus [`Command::Steer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Start a turn with this input (row T1). The adapter writes the frames
    /// [`crate::frame::render`] makes from `input` and `parts`, in order, as
    /// one input, and adds nothing between them.
    Prompt {
        input: InputId,
        parts: Vec<InputPart>,
    },
    /// Deliver an input into the running turn `turn` (rows T9a and T10),
    /// written as [`Command::Prompt`]'s parts are.
    Steer {
        input: InputId,
        turn: InputId,
        parts: Vec<InputPart>,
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

/// What one [`Event::Content`] is. Display-only either way; the kernel
/// records it as content of the matching kind (section 3.12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentKind {
    /// The model's output: assistant text, thinking, progress.
    Output,
    /// The harness compacted its context. The session goes on.
    Compaction,
}

/// A fact the adapter reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The launch handshake is complete, and the instance can take a
    /// prompt (row S2). A handshake step that fails is a failed launch,
    /// reported as [`Event::Invalid`] or [`Event::Exited`], never as ready.
    Ready,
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
    /// The harness withdrew a gate report, named by its tool-call ID and
    /// route.
    Withdraw { tool_call: String, route: GateRoute },
    /// The harness cancelled an in-band call, named by the ID
    /// [`Event::InBand`] gave it. A separate ID space from gate reports, and
    /// a separate transition row.
    InBandCancelled { call: String },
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
    /// Display-only content: assistant text, thinking, progress, or a
    /// compaction report. `kind` says which.
    Content { kind: ContentKind, text: String },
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
    fn deserializing_an_input_id_applies_its_rule() {
        assert_eq!(
            serde_json::from_str::<InputId>(r#""in-1""#).unwrap(),
            InputId::new("in-1").unwrap()
        );
        for bad in [r#""""#, r#""has space""#, r#""tab\tin""#] {
            assert!(serde_json::from_str::<InputId>(bad).is_err(), "{bad}");
        }
        let long = format!("\"{}\"", "x".repeat(201));
        assert!(serde_json::from_str::<InputId>(&long).is_err());
    }

    #[test]
    fn a_withdrawn_gate_report_and_a_cancelled_in_band_call_differ() {
        let gate = Event::Withdraw {
            tool_call: "t1".into(),
            route: GateRoute::Hook,
        };
        let in_band = Event::InBandCancelled { call: "t1".into() };
        assert_ne!(gate, in_band);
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
