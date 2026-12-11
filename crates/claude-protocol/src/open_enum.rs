//! String sets the protocol documents as open: known values get a variant,
//! any other value is kept verbatim as `Other`.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $text:literal ),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
            /// A value this version of the codec does not know, kept verbatim.
            Other(String),
        }

        impl $name {
            /// The protocol's spelling.
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $text, )*
                    Self::Other(s) => s,
                }
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                match s {
                    $( $text => Self::$variant, )*
                    other => Self::Other(other.to_string()),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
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
                Ok(Self::from(s.as_str()))
            }
        }
    };
}

open_enum! {
    /// How Claude Code handles tool permission checks: `permissionMode` on
    /// `system/init`, `mode` on `set_permission_mode`.
    PermissionMode {
        /// Prompts for operations that need approval.
        Default => "default",
        /// Accepts file edits without asking.
        AcceptEdits => "acceptEdits",
        /// Skips permission checks.
        BypassPermissions => "bypassPermissions",
        /// Plans without running tools that change anything.
        Plan => "plan",
        /// Denies anything not already allowed instead of asking.
        DontAsk => "dontAsk",
        /// A classifier decides; escalates to a prompt when unsure.
        Auto => "auto",
    }
}

open_enum! {
    /// The `state` of a `command_lifecycle` message: what has become of an
    /// input the host wrote.
    CommandState {
        /// Read from standard input and waiting.
        Queued => "queued",
        /// Claude Code has begun to act on it: as a turn of its own, or
        /// inside the turn that was already running.
        Started => "started",
        /// Done with: the turn it started, or joined, has dealt with it.
        Completed => "completed",
        /// The turn it started was interrupted.
        Cancelled => "cancelled",
    }
}

open_enum! {
    /// The `subtype` of a `result` message.
    ResultSubtype {
        /// The turn ran to its end (`is_error` can still be true, for example
        /// when the model request failed).
        Success => "success",
        /// The turn stopped on an error or an interrupt.
        ErrorDuringExecution => "error_during_execution",
        /// The turn hit `--max-turns`.
        ErrorMaxTurns => "error_max_turns",
        /// The turn hit the spending limit.
        ErrorMaxBudgetUsd => "error_max_budget_usd",
        /// Structured output failed validation too many times.
        ErrorMaxStructuredOutputRetries => "error_max_structured_output_retries",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_and_unknown_values_round_trip() {
        for s in ["default", "acceptEdits", "auto", "someFutureMode"] {
            let m: PermissionMode = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(&m).unwrap(), serde_json::json!(s));
        }
        assert_eq!(PermissionMode::from("plan"), PermissionMode::Plan);
        assert_eq!(
            PermissionMode::from("x"),
            PermissionMode::Other("x".to_string())
        );
    }

    #[test]
    fn a_non_string_is_refused() {
        assert!(serde_json::from_value::<PermissionMode>(serde_json::json!(3)).is_err());
    }
}
