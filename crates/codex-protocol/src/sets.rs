//! String sets. Sets Codex reports (statuses, modes) are open: a value this
//! codec does not know is kept as `Other`. Decisions a host sends back are
//! closed (see [`crate::server`]).

use mitzo_protocol_support::open_enum;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

open_enum! {
    /// When Codex asks before running a command (`approvalPolicy`), in its
    /// string form. See [`AskForApproval`].
    ApprovalMode {
        /// Asks for every command it does not class as safe.
        Untrusted => "untrusted",
        /// Asks only when the model requests escalation.
        OnRequest => "on-request",
        /// Never asks.
        Never => "never",
    }
}

/// `approvalPolicy`: a mode, or a granular policy object.
#[derive(Clone, Debug, PartialEq)]
pub enum AskForApproval {
    Mode(ApprovalMode),
    /// `{"granular": {...}}`, kept whole.
    Granular(Map<String, Value>),
}

impl Serialize for AskForApproval {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            AskForApproval::Mode(m) => m.serialize(s),
            AskForApproval::Granular(g) => g.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for AskForApproval {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(s) => Ok(AskForApproval::Mode(ApprovalMode::from(s.as_str()))),
            Value::Object(m) if m.contains_key("granular") => Ok(AskForApproval::Granular(m)),
            other => Err(serde::de::Error::custom(format!(
                "approvalPolicy must be a mode or a granular object, not {other}"
            ))),
        }
    }
}

open_enum! {
    /// `sandbox` on `thread/start` and `thread/resume`.
    SandboxMode {
        ReadOnly => "read-only",
        WorkspaceWrite => "workspace-write",
        /// No sandbox of Codex's own. The mode to use under the kernel's
        /// containment: Codex's own sandbox cannot start inside another.
        DangerFullAccess => "danger-full-access",
    }
}

open_enum! {
    /// A turn's `status`.
    TurnStatus {
        InProgress => "inProgress",
        Completed => "completed",
        /// Stopped by `turn/interrupt` (or a `cancel` decision).
        Interrupted => "interrupted",
        Failed => "failed",
    }
}

open_enum! {
    /// A `commandExecution` or `fileChange` item's `status`.
    ItemStatus {
        InProgress => "inProgress",
        Completed => "completed",
        Failed => "failed",
        /// The host declined it; it did not run.
        Declined => "declined",
    }
}

open_enum! {
    /// An `activeFlags` entry of an active thread.
    ThreadActiveFlag {
        WaitingOnApproval => "waitingOnApproval",
        WaitingOnUserInput => "waitingOnUserInput",
    }
}

open_enum! {
    /// A hook run's `eventName`.
    HookEventName {
        PreModelRequest => "preModelRequest",
        PostModelRequest => "postModelRequest",
        PreToolUse => "preToolUse",
        PermissionRequest => "permissionRequest",
        PostToolUse => "postToolUse",
        PreCompact => "preCompact",
        PostCompact => "postCompact",
        SessionStart => "sessionStart",
        SessionEnd => "sessionEnd",
        UserPromptSubmit => "userPromptSubmit",
        SubagentStart => "subagentStart",
        SubagentStop => "subagentStop",
        Stop => "stop",
        Interrupt => "interrupt",
    }
}

open_enum! {
    /// A hook run's `status`.
    HookRunStatus {
        Running => "running",
        Completed => "completed",
        Failed => "failed",
        Blocked => "blocked",
        Stopped => "stopped",
    }
}

/// Declares a closed string set: an unknown value is refused, because the
/// host must not send, or act on, a decision it does not understand.
macro_rules! closed_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $text:literal ),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
        }

        impl $name {
            /// The protocol's spelling.
            pub fn as_str(&self) -> &'static str {
                match self {
                    $( Self::$variant => $text, )*
                }
            }

            /// The value spelled `s`, if there is one.
            pub fn parse(s: &str) -> Option<Self> {
                match s {
                    $( $text => Some(Self::$variant), )*
                    _ => None,
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Self::parse(&s).ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "unknown {} {s:?}", stringify!($name)
                    ))
                })
            }
        }
    };
}
pub(crate) use closed_enum;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn approval_policy_takes_a_mode_or_a_granular_object() {
        for v in [
            json!("untrusted"),
            json!("later"),
            json!({"granular": {"a": 1}}),
        ] {
            let p: AskForApproval = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(serde_json::to_value(&p).unwrap(), v);
        }
        for bad in [json!(1), json!({"other": 1}), json!(null)] {
            assert!(serde_json::from_value::<AskForApproval>(bad).is_err());
        }
    }
}
