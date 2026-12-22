//! Planted bugs: deliberate defects the scenarios must catch.
//!
//! Each fault makes the model wrong in one known way, named after the row or
//! rule it breaks. `tests/scenarios.rs` runs the whole suite against the
//! correct model and against the model with each fault, and requires every
//! fault to be caught by at least one scenario's expectation (the runner's
//! planted-bug harness).

/// Declares [`Fault`] and [`Fault::ALL`] from one list, so no fault can be
/// left out of the planted-bug run.
macro_rules! faults {
    ($($(#[$doc:meta])* $name:ident,)*) => {
        /// One deliberate defect.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Fault {
            $($(#[$doc])* $name,)*
        }

        impl Fault {
            /// Every planted fault.
            pub const ALL: &[Fault] = &[$(Fault::$name,)*];
        }
    };
}

faults! {
    /// Row 1b: a repeat report creates a second operation instead of joining
    /// the first.
    RepeatReportCreatesOperation,
    /// Row 1b: a later report of a dispatched native operation is answered
    /// allow after its turn was cancelled ("an old allow is never replayed").
    ReplaysOldAllow,
    /// Row 1a: a proposal with no running turn is recorded and decided.
    ProposalWithoutRunningTurn,
    /// Row 1a: the pending-approval limit refuses a proposal that policy
    /// would allow, as if every proposal waited for an approval.
    PendingLimitIgnoresPolicy,
    /// Row 3a: a recovery hold does not turn an allow into an ask.
    HoldIgnored,
    /// Row 2 and "deny wins": a recovery hold turns a policy deny into an ask.
    HoldOverridesDeny,
    /// Rows 6 and 7: an approval is dispatched without revalidation.
    ApprovalSkipsRevalidation,
    /// Row 11: an approval naming another approval ID is applied.
    MismatchedApprovalApplied,
    /// Row 10: a pending approval is left pending when its turn is cancelled.
    PendingSurvivesCancel,
    /// Row 13: a provider protocol error is recorded as `failed`.
    ProtocolErrorIsFailure,
    /// Rows 13 and 29: a deadline that passes while the invoke is still
    /// queued makes the outcome unknown, and the invoke still leaves later.
    QueuedInvokeLeavesAfterDeadline,
    /// Row 14: closing the gate sends a request to cancel for an invoke that
    /// was still queued, so the provider hears "cancel" before "invoke".
    CancelOvertakesInvoke,
    /// Row 16: an error result during a cancel is recorded `failed`.
    InterruptedRecordedFailed,
    /// Row 17: a turn that ends with a native operation unanswered does not
    /// stop the session.
    NoStopOnMissingResult,
    /// Row 18: a late result from another provider identity reconciles.
    ReconcileFromAnyProvider,
    /// Row 20: every repeat of a result is a protocol violation, even an
    /// identical one.
    IdenticalRepeatIsViolation,
    /// Row 20: a harness instance that contradicts its own recorded result
    /// gets a violation record, and the session goes on.
    ContradictionKeepsSession,
    /// Rows 20 and 20a: a provider's result for a finished, denied or
    /// cancelled operation gets a violation record, and its connection is
    /// kept.
    ViolationKeepsProviderConnected,
    /// Section 3.2, notes: the harness's report of a Mitzo tool's result is
    /// treated as the harness's violation instead of dropped and counted.
    HarnessResultForMitzoToolIsViolation,
    /// Row 20a: the harness's expected echo of a refusal stops the session.
    DenyEchoIsViolation,
    /// Row 22: a lost harness leaves its native operation `dispatching`.
    HarnessLossLeavesDispatching,
    /// Row 23: the native deadline runs while an approval is pending.
    NativeClockRunsDuringApproval,
    /// Row 24: a revocation waits for the native tool's report.
    RevokeWaitsForReport,
    /// The command table: revoking the grant of a closed or abandoned
    /// session is recorded instead of having no effect.
    RevokeRecordedWhenClosed,
    /// Rule 4 of opening from inside another: a provider other than the
    /// one serving the operation repeats the open of its child.
    RepeatOpenByOtherProvider,
    /// INPUT-ID: a steer may reuse an earlier turn's ID.
    SteerReusesTurnId,
    /// Row 27: a late native result reconciles an unknown outcome.
    NativeUnknownReconciled,
    /// Row 28: query answers are recorded without limit.
    QueryAnswersUnbounded,
    /// Row 29: a queued allow still leaves after its turn was cancelled.
    QueuedAllowLeavesAfterCancel,
    /// Section 3.10 and row 20: a provider's violations are recorded once per
    /// connection rather than once per epoch.
    ViolationPerConnection,
    /// Section 3.11: Auto asks before a shell command.
    AutoAsksShell,
    /// Section 3.11: Ask allows a file edit inside the write roots.
    AskAllowsEdit,
    /// Section 3.11: a named-tool override may name an "always asks" tool.
    OverrideAcceptsAlwaysAsks,
    /// Row T5: a cancel the instance answers in time still stops the session
    /// (revision 17's rule, superseded on Claude Code 2.1.322).
    CancelStopsSession,
    /// Row T9: a steer still queued when its turn is cancelled leaves later.
    QueuedSteerLeavesAfterCancel,
    /// Row T9a: a steer reported completed without having been reported
    /// queued is recorded taken.
    SteerTakenWithoutQueued,
    /// Row T10: a left-over steer never reported queued becomes a turn
    /// ("relax only on positive evidence").
    SteerTurnWithoutEvidence,
    /// Row T10 and the steer table: a cancelled turn's left-over steer
    /// becomes a turn instead of ending the instance.
    SteerTurnAfterCancel,
    /// Row T10a: a turn begun by row T10 has no start deadline.
    NoSteerStartDeadline,
    /// Row T10a: a turn or result for an input other than the running
    /// turn's is accepted.
    UnmatchedInputAccepted,
    /// Row S8: a launch goes ahead while the earlier launch's markers are
    /// not recorded removed.
    LaunchBesideMarkers,
    /// Row S9: a close of an `unavailable` session records it closed
    /// without quiescence.
    CloseWithoutQuiescence,
    /// Section 3.5, opening from inside another, rule 3: one approval opens
    /// a second child.
    SecondChildForOneApproval,
    /// Rule 1: the open's configuration is not compared with the approved
    /// operation's arguments.
    OpenConfigUnchecked,
    /// Section 3.10: recovery follows what the caller was told, treating a
    /// failed write that reached the disk as absent.
    RecoveryFollowsReply,
    /// Section 3.10: a failed write does not latch fail-stop; other work
    /// goes on.
    NoFailStopLatch,
    /// Section 3.10 and trace F1: actions still leave after a failed write.
    FailedWriteStillSends,
    /// Step R0: every start takes epoch 2, reusing an epoch already used.
    EpochReused,
    /// Step R0: a log found untrusted is trusted again at the next start,
    /// although the unreadable record is still on the device.
    UntrustedForgottenAtRestart,
    /// Step R3: a native operation that was dispatching is denied after a
    /// restart, though it may have run.
    RecoveryDeniesDispatched,
    /// Step R4: a Mitzo tool's invoke is sent again after a restart instead
    /// of a query.
    RecoveryReinvokes,
    /// Step R5: an open turn is left running across a restart.
    RecoveryLeavesTurnRunning,
}
