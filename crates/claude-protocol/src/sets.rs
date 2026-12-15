//! String sets the protocol documents as open: known values get a variant,
//! any other value is kept verbatim as `Other`.

use mitzo_protocol_support::open_enum;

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
