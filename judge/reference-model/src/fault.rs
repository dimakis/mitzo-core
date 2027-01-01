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
    /// Section 3.11: Auto allows a tool marked "asks until allowed" before
    /// the owner has named it.
    AutoAllowsAsksUntilAllowed,
    /// Section 3.11: a tool marked "asks until allowed" cannot be named, as
    /// if it were marked "always asks".
    OverrideRefusesAsksUntilAllowed,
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
    /// Step R5 and "every written steer ends with exactly one outcome
    /// record": a steer written and with no outcome is left without one
    /// after a restart.
    RecoveryLeavesWrittenSteer,
    /// Row T9b: the harness's refusal of a steer is ignored, so the steer is
    /// left over and the instance is ended.
    SteerRefusalIgnored,
    /// Row T9b: a refusal for a steer that already has an outcome writes a
    /// second outcome record instead of being dropped and counted.
    RefusalAfterOutcomeRecorded,
    /// "One steer at a time": a second steer is admitted while the first is
    /// still pending.
    SecondSteerWhilePending,
    /// The refusal codes' order (section 3.5): the steer limit, decided at
    /// step 9, is given before `steer_pending`, decided at step 7.
    LimitBeforeSteerPending,
    /// Row T4 and `interrupt_stops_tools`: a cancel sends the interrupt with
    /// a native tool in flight on a harness whose interrupt cannot stop it.
    InterruptSentWhenToolsCannotStop,
    /// The code table's `stale`: a steer or a restart that names an
    /// instance other than the newest is admitted.
    StaleInstanceAccepted,
    /// Rule 3: a repeat of a provider's open is answered from the
    /// operation's state rather than like a duplicate, so it is refused once
    /// the operation has finished.
    RepeatOpenCheckedAfterState,
    /// Rule 5: a provider's open is admitted though the opening operation's
    /// session no longer holds its grant.
    OpenIgnoresRevokedGrant,
    /// The role table: a provider's submit that names no operation it is
    /// serving is admitted with the origin `service:<name>` (revision 20's
    /// rule) instead of refused `forbidden`.
    ProviderSubmitWithoutOperation,
    /// The role table: a submit from a service is admitted to a session
    /// where its name does not hold `deliver`.
    DeliverWithoutGrant,
    /// The role table: a service may cancel a turn.
    ServiceCancelsTurn,
    /// Trace F4: a failed write of `session.quiesced` tells clients the
    /// session is `unavailable {storage}` (revision 19) instead of
    /// `kernel.failing {storage}`.
    FailingNoticeAsUnavailable,
    /// The start kind: the pending launch configuration is not emptied by
    /// the launch, so a later launch starts fresh again.
    PendingStartNotEmptied,
    /// Section 3.6, step 6: a turn that has ended still counts as current,
    /// so a cancel or a steer that names another turn is `stale`.
    EndedTurnStillCurrent,
    /// The code table: a submit that causes no launch and names a start
    /// kind gets `outcome_unknown`, which is lower in the table than
    /// `invalid`.
    OutcomeUnknownBeforeInvalid,
    /// The code table: a patch that puts a seed onto a pending `resume` is
    /// checked after step 6, so a stale command is not `invalid`.
    StaleBeforeInvalidPatch,
    /// Row 1a and trace F7: a proposal is admitted though the store has no
    /// room for its operation.
    ProposalIgnoresCapacity,
    /// Row 1a: `capacity` is given before `limit`.
    CapacityBeforeLimit,
    /// Section 3.10, the reserve: an operation is asked for more than the
    /// formula, so the kernel answers `capacity` when there is room.
    OperationOvercharged,
    /// Section 3.10, the reserve: the configured number of query answers is
    /// left out of an operation's allowance.
    ReserveForgetsQueryAnswers,
    /// Section 3.10, the reserve: a turn that waits for no launch is charged
    /// a waiting record.
    TurnAlwaysPaysWaiting,
    /// Section 3.10, the reserve: a turn's content is not paid for when the
    /// turn is admitted.
    TurnContentUnpaid,
    /// Section 3.10, the reserve: a launch is not paid for when the session
    /// opens or reopens.
    LaunchUnpaid,
    /// Row T10: a left-over steer becomes a turn that cannot be paid for.
    SteerTurnUnpaid,
    /// Section 3.10, the reserve: a steer is admitted at the bound.
    SteerUnpaid,
    /// Section 3.6, step 9: a mode change, an override change, a restart or
    /// a budget change is admitted at the bound, using space set aside for
    /// admitted work.
    CommandUsesReserve,
    /// Trace F6: a cancel, a close, a revocation and the other commands that
    /// create no work need free space.
    ControlNeedsFreeSpace,
    /// Row S7: retries of containment have no limit.
    RetriesUnbounded,
    /// Section 3.6: `capacity` (step 9) is decided before the session's
    /// state (step 7).
    CapacityBeforeState,
    /// Section 3.6: `capacity` (step 9) is decided before the duplicate
    /// check (step 4).
    CapacityBeforeDuplicate,
    /// Section 3.10: further starts are not paid for in advance.
    StartsNotPaidFor,
    /// Section 3.10: a start that cannot pay for its recovery pass goes on.
    UnpaidStartGoesOn,
    /// Section 3.10: a finished operation keeps its unused reservation.
    OperationKeepsReserve,
    /// Section 3.10: an ended turn keeps its unused reservation.
    TurnKeepsReserve,
    /// Section 3.10: a closed or abandoned session, and its launches, keep
    /// their unused reservations.
    SessionKeepsReserve,
    /// Section 3.10: an abandoned session is still counted in every further
    /// start's recovery pass.
    AbandonedCountsInStarts,
    /// Section 3.10: an operation's reservation is given back when its
    /// outcome becomes unknown, which is not a terminal state.
    UnknownReleasesReserve,
    /// Section 3.10: the reserve does not count receipts (revision 19).
    ReceiptsNotCounted,
    /// Section 3.6, step 10: a command's receipt is written in a step of its
    /// own.
    ReceiptInOwnStep,
    /// Section 3.6: a refused command stores a receipt.
    RefusalStoresReceipt,
    /// Section 3.10, bounded records: a result over the bound is stored
    /// whole.
    ResultNotCut,
    /// Section 3.10, bounded records: the harness gets a cut result with no
    /// truncation notice.
    TruncationNotTold,
    /// Section 3.10, bounded records: a turn's content has no limit.
    ContentUnbounded,
    /// Section 3.10, bounded records: a turn cancelled at its content limit
    /// ends `cancelled` instead of `limit`.
    LimitEndsCancelled,
    /// Section 3.10, what can be written about a finished thing: a result
    /// for an acknowledged operation is recorded.
    AcknowledgedReconciled,
    /// Step R1: the outstanding markers of a closed session's launch are not
    /// removed.
    ClosedMarkersForgotten,
    /// ROT-allowed: the log is rotated while a session is not `closed` or
    /// `abandoned`.
    RotationWithLiveSession,
    /// ROT-allowed: the log is rotated while a provider still has an
    /// operation.
    RotationStrandsOperation,
    /// ROT-allowed: the log is rotated while an unknown outcome is not
    /// acknowledged.
    RotationStrandsUnknown,
    /// ROT-allowed: the log is rotated while a closed session's markers are
    /// not recorded removed. Revision 21 (R40) added the condition.
    RotationForgetsOwedMarkers,
    /// Section 3.10: a rotation is refused when the store is at its bound.
    RotationNeedsFreeSpace,
    /// ROT-command: a rotation that names an older generation rotates again.
    RotationIgnoresGeneration,
    /// ROT-command: `busy` (step 7) is decided before `stale` (step 6).
    RotationBusyBeforeStale,
    /// ROT-command: a rotation stores a receipt.
    RotationStoresReceipt,
    /// ROT-carried: the new generation's first record names the digest of
    /// another record than the old generation's last.
    RotatedDigestWrong,
    /// ROT-carried: the carried records are a durable step of their own, so
    /// a crash can leave a generation without them.
    CarriedInOwnStep,
    /// ROT-carried: abandoned sessions are not carried.
    AbandonedNotCarried,
    /// ROT-carried: an abandoned session is carried without its relay port,
    /// so the port's quarantine ends.
    CarriedWithoutPort,
    /// ROT-carried: what one rotation carried, the next does not.
    CarriedOnlyOnce,
    /// ROT-carried: the next session ID is not carried, so a new session gets
    /// an old one's. Revision 21 (R41) added it to the list.
    SessionIdNotCarried,
    /// ROT-epoch-history: the epoch in force is not carried.
    EpochNotCarried,
    /// ROT-cap-history: the daily cap is not carried.
    CapNotCarried,
    /// ROT-cap-history: the day's count is not carried.
    DayCountNotCarried,
    /// ROT-cap-history: the count is carried to the day of the rotation, not
    /// the day it was charged to.
    CarriedDayIsToday,
    /// ROT-cap-history: a start does not add its allowance to a carried
    /// count.
    CarriedCountNoAllowance,
    /// ROT-cap-history: a rotation adds a start's allowance to the count,
    /// though the kernel did not restart.
    RotationAddsAllowance,
    /// ROT-not-carried: a command naming an older generation is admitted.
    CommandIgnoresGeneration,
    /// ROT-not-carried: a message about an operation of an older generation
    /// is a violation.
    EarlierGenerationIsViolation,
    /// ADM-1: a caller that did not authenticate is told that a command ID
    /// exists.
    UnauthenticatedLearnsId,
    /// ADM-2 and ADM-3: the caller's role is checked before the schema.
    RoleBeforeSchema,
    /// ADM-2: a command ID over 256 bytes is accepted (R3).
    LongIdAccepted,
    /// ADM-3: a duplicate gets its receipt before its caller's role is
    /// checked.
    DuplicateBeforeRole,
    /// ADM-4: a command sent again with the same ID is admitted again.
    DuplicateAdmitted,
    /// ADM-4: `stale` (step 6) is decided before the duplicate check.
    StaleBeforeDuplicate,
    /// ADM-4 and ADM-10: a restart loses the deduplication records.
    DuplicatesForgottenAtRestart,
    /// ADM-5: the same ID with another payload gets the original receipt.
    MismatchGetsReceipt,
    /// ADM-5: `stale` (step 6) is decided before `mismatch` (step 5).
    StaleBeforeMismatch,
    /// ADM-6: a command that names an older session revision is admitted.
    OldRevisionAccepted,
    /// ADM-6: a submit or a steer that names an older policy revision is
    /// admitted.
    OldPolicyAccepted,
    /// Section 3.6, step 6: a revocation names the session revision, so a
    /// turn that starts or ends while it is on its way makes it stale.
    RevocationNamesRevision,
    /// Section 3.6, step 6: a change of mode or of the overrides names the
    /// session revision too, so a busy session outruns it.
    PolicyChangeNamesRevision,
    /// Section 3.6, step 6: the policy revision a change of mode or of the
    /// overrides names is not checked, so a delayed "Auto" undoes a later
    /// "Ask".
    PolicyChangeNamesNothing,
    /// Section 3.6, step 6: a change of mode or of the overrides may leave
    /// out the policy revision.
    PolicyRevisionOptional,
    /// Section 2: a turn's start or end moves the policy revision.
    TurnMovesPolicyRevision,
    /// Section 2: a revocation or a grant's expiry makes no new policy
    /// revision.
    RevocationKeepsPolicyRevision,
    /// Section 3.12: the event of a policy change carries the policy
    /// revision from before its step.
    PolicyEventCarriesOld,
    /// ADM-6: the session's state (step 7) is decided before `stale`.
    StateBeforeStale,
    /// ADM-7: `no_effect` is stored as a receipt, so a retry gets it after
    /// the session has moved on.
    NoEffectStoresReceipt,
    /// ADM-8: `revoked` (step 8) is decided before the session's state (step
    /// 7).
    RevokedBeforeState,
    /// ADM-8: an act of the owner's own is refused on a session whose grant
    /// is revoked.
    RevokedRefusesOwnersActs,
    /// ADM-10: a command whose record could not be written is reported as
    /// done.
    ReceiptBeforeDurable,
    /// ADM-10: a refusal is remembered under the command's ID, so the same
    /// command sent again is not decided again.
    RefusalUsesUpId,
    /// ADM-scope: a command ID is unique in the installation, not in its
    /// session.
    OneScopeForEveryId,
    /// ADM-grant-not-login: a client's going away revokes the grants.
    ClientGoneRevokes,
    /// ADM-grant-not-login and row S4: a grant's own expiry does nothing.
    GrantExpiryIgnored,
    /// ADM-grant-not-login and row T7: a turn stopped by its grant's expiry
    /// ends `failed` rather than `cancelled`.
    ExpiredTurnFails,
    /// ADM-credentials: a connection made with a removed credential stays.
    RemovedCredentialKeepsConnections,
    /// ADM-credentials: a removed credential still authenticates.
    RemovedCredentialAccepted,
    /// UNK-display: an unknown message in a display-only envelope is a
    /// violation.
    UnknownDisplayIsViolation,
    /// UNK-harness: an unknown message outside a display-only envelope is
    /// dropped and counted.
    UnknownMessageDropped,
    /// UNK-provider: a message tied to one operation makes every operation
    /// of the connection unknown.
    ViolationReachesEveryOperation,
    /// UNK-provider: a message that cannot be read makes operations
    /// dispatched on an earlier connection unknown too.
    ViolationReachesEarlierConnection,
    /// UNK-provider and row 29: a provider's result for an invoke still at
    /// the gate gets a violation record, and its connection is kept.
    EarlyResultKeepsConnection,
    /// UNK-client: an invalid command closes its sender's connection.
    InvalidClosesConnection,
    /// LIM-approvals and LIM-in-flight: the limits are counted across
    /// sessions.
    LimitsAcrossSessions,
    /// LIM-steers: the limit is counted across the session's turns.
    SteerLimitPerSession,
    /// LIM-retries: a new launch gives the session its retries again.
    RetriesPerLaunch,
    /// LIM-queries: the query answers are counted across the session's
    /// operations.
    QueryLimitPerSession,
    /// LIM-content: the content limit is counted across the session's turns.
    ContentLimitPerSession,
    /// LIM-content: a prompt, a seed or a steer has no limit.
    PromptUnbounded,
    /// LIM-native-pause: an approval pending in another session stops the
    /// native deadline's clock.
    AnyApprovalPausesTheClock,
    /// GATE-order: a revocation is two steps, its record and then the stop.
    RevocationInTwoSteps,
    /// GATE-per-destination: one queue holds every destination's actions, so
    /// one that does not read holds up the others.
    OneQueueForEveryDestination,
    /// GATE-handover and row 29: an in-band call cancelled before its invoke
    /// left is recorded `withdrawn` rather than `in_band_cancelled`.
    InBandCancelIsWithdrawal,
    /// GATE-handover: recovery takes the queue's word that an action had not
    /// left.
    RecoveryTrustsTheQueue,
    /// GATE-close: a close shuts the gate at once, so the interrupt never
    /// leaves.
    CloseShutsTheGate,
    /// GATE-close: the relay goes on forwarding once the gate is closed.
    RelayForwardsAfterGateCloses,
    /// GATE-close-no-wait: a request to cancel that could not be handed over
    /// at once is kept, and leaves after the gate was reported closed.
    LastCancelLeavesLater,
    /// GATE-revoke-receipt: a revocation is answered while its session's
    /// gate is still open.
    RevokedGateStaysOpen,
    /// MODE-change: a change of mode applies from the next turn.
    ModeWaitsForNextTurn,
    /// MODE-change: a change of mode answers the approvals that wait.
    ModeChangeAnswersPending,
    /// MODE-change: a change to or from Ask ends the instance (revision 18's
    /// rule).
    ModeChangeRelaunches,
    /// MODE-change and section 2: a change of mode moves the session
    /// revision.
    ModeChangeMovesRevision,
    /// CLOCK-first: a message is applied before what was already due.
    DueAfterStep,
    /// CLOCK-first: what is due is not applied in time order.
    DueOutOfOrder,
    /// GATE-query: a provider is asked only about sessions whose gate is
    /// open.
    QueryNeedsOpenGate,
    /// EV-read: a read after a cursor returns the event at the cursor again.
    ReadRepeatsLast,
    /// EV-read: a session filter lets installation events through.
    FilterKeepsInstallation,
    /// EV-read: a list of groups is ignored.
    GroupsIgnored,
    /// EV-read: `adapter.protocol_violation` is an installation event, so
    /// its session's readers miss it.
    ViolationNamesNoSession,
    /// EV-read: a cursor past the head reads as "nothing more".
    CursorAheadReadsEmpty,
    /// EV-read: a cursor from before a rotation silently starts over at the
    /// new generation.
    RotatedCursorStartsOver,
    /// EV-read: a client that was caught up when the rotation happened is
    /// refused `history_rotated`.
    RotationRefusesCaughtUp,
    /// EV-read: a read from `start` serves the old generation.
    OldGenerationServed,
    /// EV-read: a read the kernel cannot make reads as "nothing more".
    ReadFailureReadsEmpty,
    /// EV-read: the owner's read of a session that does not exist is empty.
    UnknownSessionReadsEmpty,
    /// EV-read: an event carries the epoch of the kernel that serves it, not
    /// of the one that wrote it.
    EpochIsTheReaders,
    /// EV-read: an event's `at` is when it was read.
    AtIsWhenRead,
    /// EV-read: an event carries the session revision from before its step.
    RevisionBeforeStep,
    /// EV-read: a session keeps its revision through recovery, so a command
    /// written before the restart is not stale.
    RecoveryKeepsRevision,
    /// EV-subscribe: a subscription starts at the head, whatever its cursor.
    SubscribeSkipsCatchUp,
    /// EV-subscribe: the last event of the catch-up is delivered again when
    /// the next is appended.
    CatchUpRepeats,
    /// EV-subscribe: a caller may hold any number of subscriptions.
    SubscriptionsUnbounded,
    /// EV-subscribe: a stop in good order ends subscriptions without a
    /// reason.
    ShutdownIsSilent,
    /// EV-slow-subscriber: nothing leaves the send gate while a subscriber
    /// does not read.
    SlowSubscriberHoldsKernel,
    /// EV-slow-subscriber: events that do not fit the buffer are skipped,
    /// and the subscription goes on.
    FullBufferSkips,
    /// EV-slow-subscriber: a dropped subscriber is told to resume at the
    /// head, past what it never got.
    LaggedResumesAtHead,
    /// EV-durable-first: an event is delivered before its record is durable.
    DeliveredBeforeDurable,
    /// EV-closed-lists: the containment scan's own diagnostic is recorded as
    /// a session's reason.
    DiagnosticAsReason,
    /// EV-closed-lists: a command's receipt is shown to clients.
    ReceiptIsAnEvent,
    /// EV-closed-lists: the installation's day count is shown to clients.
    DayCountIsAnEvent,
    /// EV-closed-lists: a rotation's carried records are shown to clients.
    CarriedRecordsAreEvents,
    /// EV-who-reads: a service reads every session.
    ServiceReadsEverySession,
    /// EV-who-reads: the owner's grant of `deliver` also gives a read.
    DeliverGivesRead,
    /// EV-who-reads: a service reads installation events that configuration
    /// does not allow it.
    ServiceReadsInstallation,
    /// EV-who-reads: a service is told whether a session it does not serve
    /// exists.
    ServiceLearnsSessionExists,
    /// EV-who-reads: a provider reads the sessions its name serves.
    ProviderReads,
    /// EV-who-reads: a change of the read rules leaves subscriptions going.
    RulesChangeKeepsSubscriptions,
    /// EV-who-reads: a change of the read rules ends the owner's
    /// subscriptions too.
    RulesChangeEndsOwners,
    /// EV-content: a service is shown `content` members.
    ServiceReadsContent,
    /// EV-content: a service is delivered `turn.content`.
    ServiceReadsTurnContent,
    /// EV-content: a service is shown the backend's launch parameters.
    ServiceReadsLaunchParameters,
    /// EV-command-id: only one record of a command's step carries its ID.
    CommandIdOnOneRecord,
    /// EV-command-id: a step that a command did not write carries the ID of
    /// the command being decided.
    CommandIdOnLaterSteps,
    /// EV-server-restart: the kernel cancels running turns when its last
    /// client goes away.
    LastClientGoneCancelsTurn,
    /// EV-server-restart: a provider's going away cancels the turn that
    /// waits for it.
    ProviderGoneCancelsTurn,
    /// EV-login-expiry: a closed connection's subscriptions go on being
    /// delivered.
    ClosedConnectionIsDelivered,
    /// EV-login-expiry: the approvals that wait are dropped when a caller's
    /// credential ends.
    LoginEndDropsApprovals,
    /// EV-needs-owner: an approval's event does not say when it expires.
    ApprovalWithoutExpiry,
    /// EV-needs-owner: an approval's event does not name the at-risk
    /// operations it shows.
    ApprovalWithoutAtRisk,
    /// EV-needs-owner: a failed self-test is not in the log.
    SelfTestNotAnEvent,
    /// W1: a write is refused when no turn is running.
    WriteNeedsRunningTurn,
    /// W1: a write spends one of the day's requests.
    WriteSpendsRequest,
    /// Row 10: a write that waits for the owner is cancelled with the turn
    /// that was running when it came.
    WriteEndsWithItsTurn,
    /// Row 9: a write's approval waits as long as a tool's.
    WriteUsesInstallationExpiry,
    /// Row 9: the manifest's expiry for writes is not capped at the hold its
    /// admission showed.
    WriteExpiryNotCapped,
    /// Row 3a: a recovery hold does not make a write ask.
    WriteIgnoresHold,
    /// LIM-native-pause: the native deadline goes on while a write waits for
    /// the owner.
    WriteApprovalRunsNativeClock,
    /// W1a: a write is held after its session's gate has closed.
    WriteAfterGateCloses,
    /// W1a: the relay of an earlier launch may still have a write held.
    WriteFromAnyLaunch,
    /// W1a: a refusal is written to the log.
    RefusedWriteIsRecorded,
    /// W1a: a refusal is not counted.
    RefusedWriteNotCounted,
    /// W1a: one body has no cap.
    BodyUnbounded,
    /// W1a: an API write has the cap of a push.
    ApiBodyHasPushCap,
    /// W1a: a push has any number of commands.
    CommandsUnbounded,
    /// W1a: a session holds any number of bytes.
    HeldBodiesUnbounded,
    /// W1a: a body goes on being held when its operation has ended.
    HeldBodyOutlivesOperation,
    /// W1a: over the installation's cap on held bodies, the refusal is
    /// `too_large`.
    InstallationBodiesTooLarge,
    /// W1a: `limit` comes before `too_large`.
    WriteLimitBeforeTooLarge,
    /// W1a: writes do not count among the operations in flight.
    WriteNotInFlight,
    /// W1a: a session makes any number of writes in an hour.
    HourUnbounded,
    /// W1a: one session's writes count against another's hour.
    HourCountsEverySession,
    /// W1a: the hour's writes are counted for as long as the session lives.
    HourNeverEnds,
    /// W1a: a credential counts until its very expiry, not until a minute
    /// before it.
    CredentialJudgedAtExpiry,
    /// W1a: a write goes to a repository the grant only lets the session
    /// read.
    ReadGrantWrites,
    /// W1a: a write goes to a repository outside the grant.
    WriteOutsideGrant,
    /// GRANT-ruleset: a repository with no check record keeps its write
    /// permission.
    NoCheckRecordCounts,
    /// GRANT-ruleset: a record of a failed check counts.
    FailedCheckCounts,
    /// GRANT-ruleset: a record for another repository that had the name
    /// counts.
    CheckOfOtherRepositoryCounts,
    /// GRANT-ruleset: a record for another App counts.
    CheckOfOtherAppCounts,
    /// GRANT-ruleset: `session.opening` records the permission that was asked
    /// for, not the reduced one.
    OpeningRecordsAskedGrant,
    /// GRAM-push-class: only a push's first command is looked at.
    FirstCommandDecides,
    /// GRAM-push-class: a push that changes the protected ref is let
    /// through.
    ProtectedRefPushed,
    /// GRAM-push-class: a push to a ref that is neither a branch nor a tag
    /// is let through.
    OtherRefPushed,
    /// GRAM-push-class: a tag's class comes before the refusal of another
    /// ref in the push.
    TagBeforeRefusedRef,
    /// GRAM-push-class: a branch's deletion comes before a tag.
    DeletionBeforeTag,
    /// GRAM-tag: a push that deletes a tag has the class of a branch's
    /// deletion.
    TagDeletionIsBranchDeletion,
    /// GRAM-tag: a tag that moves is recorded like a branch's update.
    TagMoveIsUpdate,
    /// GRAM-refused: a refused route becomes an operation that asks.
    RefusedRouteAsks,
    /// GRAM-refused: an approving review is a review like another.
    ApprovalIsAReview,
    /// GRAM-not-listed: a write that is on no list becomes an operation.
    UnlistedWriteAsks,
    /// GRAM-not-listed: a write that is on no list is refused as one of the
    /// refused routes.
    UnlistedIsRefusedRoute,
    /// POL-R-push: a push asks in Auto.
    AutoAsksPush,
    /// POL-R-push: a push is allowed in Agent.
    AgentAllowsPush,
    /// POL-R-push-delete: deleting a branch follows the mode.
    BranchDeletionFollowsMode,
    /// POL-R-push-tag: a tag follows the mode.
    TagFollowsMode,
    /// POL-R-pr-open: opening a pull request always asks, as in revision 21.
    OpeningAlwaysAsks,
    /// POL-R-pr-write: a comment never asks.
    CommentNeverAsks,
    /// POL-R-pr-review: a review always asks.
    ReviewAlwaysAsks,
    /// POL-R-pr-other: a write to someone else's pull request follows the
    /// mode.
    OthersPullRequestFollowsMode,
    /// POL-R-pr-other: who opened the pull request is not looked at.
    AuthorIgnored,
    /// POL-override: an override may name a class of the relay's writes.
    OverrideNamesWriteClass,
    /// W2: a write is released while its approval still waits.
    WriteReleasedWhileAsked,
    /// W2: the relay is not told that the owner rejected a write.
    RejectedWriteNotRefused,
    /// BIND: a release carries the digest of the write held last, not of the
    /// one it names.
    ReleaseCarriesOtherDigest,
    /// BIND-kernel: a write is dispatched on an expired credential.
    DispatchIgnoresCredential,
    /// BIND-kernel: at dispatch a credential counts until its very expiry.
    DispatchJudgesCredentialLate,
    /// BIND-kernel: an expired credential is recorded as `stale_authority`.
    ExpiredCredentialIsStale,
    /// BIND-kernel and row 7: an approval that fails revalidation releases
    /// the recovery hold it showed.
    DeniedApprovalReleasesHold,
    /// W2a: a stop calls a write unknown whose release never left the gate.
    QueuedReleaseUnknownAtStop,
    /// W2a: a queued release stays queued when its client goes away.
    QueuedReleaseOutlivesItsClient,
    /// W2a: the write is cancelled with its client, and its queued release
    /// still leaves.
    ReleaseLeavesAfterClientGone,
    /// W2b: a change of mode leaves the writes that wait for the owner.
    ModeChangeKeepsWrite,
    /// W2b: a change of the overrides leaves them.
    OverrideChangeKeepsWrite,
    /// W2b: a change leaves a write that the new policy would ask about too.
    AuthorityChangeKeepsWriteThatAsks,
    /// W2b: a change ends the tool calls that wait for the owner as well.
    AuthorityChangeEndsTools,
    /// W2b: the writes end in a step of their own, after the change.
    AuthorityChangeInTwoSteps,
    /// W2b: a change ends the writes of every session.
    AuthorityChangeReachesEverySession,
    /// W2b: a change takes back a release that is still queued.
    AuthorityChangeTakesReleaseBack,
    /// W2b: a change to what is already in force ends them too.
    NoEffectChangeEndsWrite,
    /// W2b: a revocation ends them as a change of authority, not as a stop.
    RevocationIsAuthorityChange,
    /// W3: a write goes on waiting for the owner when its client has gone.
    WriteOutlivesItsClient,
    /// W3: a client that has gone is recorded as a withdrawal.
    LostClientIsWithdrawal,
    /// W4: a client that goes away after the release left makes the write
    /// not sent, though the relay has not said so.
    LostClientIsNotSent,
    /// W4: a write the relay did not send is called unknown.
    NotSentIsUnknown,
    /// W4: every cause is recorded as the client's going away.
    NotSentNamesOneCause,
    /// W4: a write the relay did not send is released again.
    NotSentIsReleasedAgain,
    /// W5: a push of which one ref was refused is `failed`.
    PartialPushFails,
    /// W5: the refs' results are left out of the operation's.
    RefResultsNotRecorded,
    /// W5: a GraphQL answer with a result and an error is `failed`.
    PartialErrorFails,
    /// W5: a GraphQL answer without a result is `completed`, since its HTTP
    /// status is 200.
    HttpStatusDecides,
    /// W5: a write answered with a redirect is `completed`.
    RedirectCompletes,
    /// W5: an answer whose status is a refusal makes the outcome unknown.
    RefusalIsNoAnswer,
    /// W5: an answer is dropped when its client has gone.
    AnswerNeedsItsClient,
    /// W5: an answer is dropped when no turn is running.
    AnswerNeedsARunningTurn,
    /// W5: a write is `completed` when the relay begins to send it.
    BegunWriteIsCompleted,
    /// W5-not-applied: a push of which every ref was refused does not say
    /// that nothing was applied.
    RefusedPushMayHaveApplied,
    /// W5-not-applied: an error while the mutation ran says that nothing was
    /// applied.
    ExecutionErrorIsNotApplied,
    /// W5-not-applied: so does an answer whose data is null.
    NullDataIsNotApplied,
    /// W5-not-applied: so does one without data, whatever its error's code.
    UnlistedCodeIsNotApplied,
    /// W5-not-applied: so does a REST status that refuses.
    RefusedStatusIsNotApplied,
    /// W5-not-applied: a failed write never holds the session.
    FailedWriteIsNoRisk,
    /// W5-not-applied: a failed write holds the session only if its turn
    /// ended badly, as a tool call does.
    FailedWriteGoesByItsTurn,
    /// W5-not-applied: a failure that applied nothing holds the session.
    NotAppliedIsAtRisk,
    /// W5-not-applied: recovery loses that a failure applied nothing.
    NotAppliedForgottenAtRestart,
    /// W6: a write without an answer is `failed`.
    NoAnswerIsAFailure,
    /// W6: a write waits for its answer for ever.
    UpstreamDeadlineIgnored,
    /// W6: a push has the deadline of an API write.
    PushHasApiDeadline,
    /// W6: an API write has the deadline of a push.
    ApiWriteHasPushDeadline,
    /// W6: a write without an answer is released again.
    UnansweredWriteIsReleasedAgain,
    /// W6: a provider that connects is asked about it.
    UnknownWriteIsQueried,
    /// W6a: an answer that comes late is dropped.
    LateAnswerDropped,
    /// W6a: it is recorded as a first result, not as a reconciliation.
    LateAnswerIsAFirstResult,
    /// W6a: it does not say that nothing was applied.
    LateAnswerLosesNotApplied,
    /// W6b: the same answer again is a violation.
    RepeatedAnswerIsViolation,
    /// W6b: another answer is dropped and counted like the same one.
    OtherAnswerOnlyCounted,
    /// W6b: another answer takes the first one's place.
    SecondAnswerReplacesTheFirst,
    /// W6b: the relay's contradiction is recorded against the harness.
    RelayViolationIsTheHarness,
    /// W7: the owner cannot acknowledge a write.
    UnknownWriteNotAcknowledged,
    /// W7: an answer reconciles a write that was acknowledged.
    AnswerUndoesAcknowledgement,
    /// W7: a write that was acknowledged no longer holds the session.
    AcknowledgedWriteIsNoRisk,
    /// W8: recovery calls a released write not sent, since the relay had not
    /// said that it had begun.
    RecoveryTrustsTheRelay,
    /// W8: the body of a write that recovery called unknown goes on being
    /// held.
    HeldBodyOutlivesRestart,
    /// ENROL-key: a key added under a label in use replaces the one there.
    AddReplaces,
    /// ENROL-key: a key that the kernel can not use yet is said to be ready.
    UnusableKeySaidReady,
    /// ENROL-key: the accounts read shows the kernel's view and does not ask
    /// the custodian first.
    AccountsReadAsksNobody,
    /// Section 3.12: any caller may read the accounts.
    AccountsReadByAnyCaller,
    /// ENROL-key and ENROL-change: any caller may change a key.
    KeyChangeFromAnyCaller,
    /// ENROL-key and ENROL-change: a value whose prefix shows another kind is
    /// taken.
    ContradictingPrefixAccepted,
    /// ENROL-change: a replacement is made whatever credential it names.
    StaleReplacementAccepted,
    /// ENROL-change: a removal is made whatever credential it names.
    StaleRemovalAccepted,
    /// ENROL-change: a credential's ID is made from its value.
    CredentialIdFromValue,
    /// ENROL-change: a credential's ID is the account's count of credentials,
    /// which starts again after a removal.
    CredentialIdCountsForAccount,
    /// ENROL-change: `none` names any credential, not only one without an ID.
    NoneNamesAny,
    /// ENROL-change: a replacement adds an account that is not there.
    ReplacementAddsMissing,
    /// ENROL-change: a device may change a subscription's token.
    DeviceChangesAnyKind,
    /// ENROL-change: a replacement that names no models drops the account's.
    ReplacementDropsModels,
    /// ENROL-change: the time and way stay those of the earlier credential.
    ReplacementKeepsOldTrace,
    /// ENROL-change: the old credential is removed before the new one is
    /// written, so a write that fails leaves neither.
    ReplacementRemovesFirst,
    /// ENROL-change: a removal is answered before it is on the disk.
    RemovalNotFlushed,
    /// ENROL-change: a write nobody knows the outcome of is said to have
    /// failed.
    UnknownWriteSaidFailed,
    /// ENROL-change: a view that can not be refreshed turns a change that was
    /// made into a refusal.
    ViewFailureRefusesChange,
    /// ENROL-change: a change of a key needs free space in the log's store.
    KeyChangeNeedsSpace,
    /// ENROL-change: a change of a key is recorded.
    KeyChangeIsRecorded,
    /// ENROL-change: enrolling at the Mac under a label in use replaces.
    MacEnrolReplaces,
    /// ENROL-change: the Mac's commands change an account whatever credential
    /// they name.
    MacChangeNamesNothing,
    /// ENROL-in-use: a replacement reaches the relay of a running launch.
    ReplacementReachesRunningRelay,
    /// ENROL-in-use: a replacement stops the sessions on the account.
    ReplacementStopsSessions,
    /// ENROL-in-use: a removal stops the sessions on the account.
    RemovalStopsSessions,
    /// ENROL-in-use: after a replacement the next launch starts `fresh`.
    ReplacementStartsFresh,
    /// ENROL-in-use: a session goes on with the credential of its first
    /// launch.
    SessionKeepsFirstCredential,
    /// ENROL-in-use: a launch takes its credential from the kernel's view.
    LaunchUsesTheView,
    /// ENROL-in-use: a launch takes the credential that was there at its
    /// opening, though another one was by the time it was issued.
    LaunchUsesCredentialAtOpening,
    /// ENROL-in-use: a launch on a removed account gets the credential the
    /// session had last.
    RemovedCredentialStillIssued,
    /// ENROL-in-use: a launch with no credential to issue goes on.
    LaunchGoesOnWithoutCredential,
    /// ENROL-in-use and row S3: such a launch stops as `launch_failed`.
    NoCredentialIsLaunchFailed,
    /// ENROL-in-use: the record names the credential the kernel's view has.
    IssueRecordsTheView,
    /// ENROL-in-use: an open or a restart may name an account that is not
    /// there.
    MissingAccountAdmitted,
    /// ENROL-in-use and section 3.5: a launch under another account resumes.
    AccountChangeResumes,
    /// ENROL: the relay gets its credential before the issue is recorded.
    BlockPassedBeforeRecord,
    /// ENROL: the custodian issues a credential that has expired.
    ExpiredCredentialIssued,
    /// LIM-call-size: a call of any size is admitted.
    CallLimitIgnored,
    /// LIM-call-size: a call of exactly the call limit is refused.
    CallLimitOffByOne,
    /// LIM-call-size: the limit is the one it starts with, whatever is set.
    CallLimitNotASetting,
    /// LIM-call-size: only native calls are held to the limit.
    CallLimitOnlyForNative,
    /// LIM-call-size: only Mitzo tools' calls are held to the limit.
    CallLimitOnlyForMitzo,
    /// LIM-call-size: a call over the limit is cut to fit.
    TooLargeCallIsCut,
    /// Row 1a: a call over the limit is denied `limit`.
    TooLargeIsLimit,
    /// Row 1a: the answer `too_large` does not say how large.
    TooLargeSaysNoSizes,
    /// Row 1a: `limit` and `capacity` come before `too_large`.
    TooLargeAfterLimit,
    /// Row 1a: `too_large` comes before `unknown_tool`.
    TooLargeBeforeUnknownTool,
    /// LIM-call-size: a call denied `too_large` is recorded.
    TooLargeIsRecorded,
    /// LIM-call-size: a call denied `too_large` ends its turn.
    TooLargeEndsTurn,
    /// LIM-call-size: a tool-call ID of any length is admitted.
    LongCallIdAccepted,
    /// LIM-call-size: a call that opens a session may be as large as any
    /// other.
    OpeningCallHasWholeLimit,
    /// LIM-call-size: a start applies the call limit to what is recorded.
    ReplayAppliesCallLimit,
    /// LIM-call-size: the kernel starts with a bound that cannot carry a call
    /// at the call limit.
    SmallBoundStarts,
    /// CALL-whole: the proposal holds a large call cut.
    ProposalCut,
    /// CALL-whole: the proposal holds only the digest of a large call.
    LargeCallRecordedAsDigest,
    /// CALL-whole: an invoke carries a large call cut.
    InvokeCarriesCutArguments,
    /// Row 1b: two reports of one size are taken for the same call.
    RepeatComparedInPart,
    /// Section 3.10: a proposal whose write was torn is kept.
    TornCallIsKept,
    /// CALL-whole: a large call is dropped when its operation ends.
    ArgumentsDroppedAtEnd,
    /// LIM-tool-content: there is no tool limit.
    ToolLimitIgnored,
    /// LIM-tool-content: calls and results count against the content limit.
    CallsCountAsContent,
    /// LIM-tool-content: the model's output counts against the tool limit.
    ContentCountsAsTools,
    /// Row T4: a turn past its tool limit is cancelled `content_limit`.
    ToolLimitNamesContentLimit,
    /// LIM-tool-content: a turn past its tool limit ends `cancelled`.
    ToolLimitEndsCancelled,
    /// LIM-tool-content: one turn's calls count against the next turn's limit.
    ToolLimitPerSession,
    /// LIM-tool-content: the call that passes the limit is decided.
    CallPastToolLimitIsDecided,
    /// LIM-tool-content: the call that passes the limit is refused instead.
    CallPastToolLimitNotRecorded,
    /// LIM-tool-content: that call is cancelled in a write of its own, before
    /// its turn.
    ToolLimitTakesTwoWrites,
    /// LIM-tool-content: a refused call counts against the limit.
    RefusedCallCounts,
    /// LIM-tool-content: results do not count against the limit.
    ResultsNotCounted,
    /// LIM-tool-content: a result that is stored cut counts with its full
    /// length.
    ResultCountedWhole,
    /// Row 12: the result that passes the limit does not reach the harness.
    ResultPastLimitNotDelivered,
    /// LIM-tool-content: a result past the limit cancels a turn that is
    /// already `cancelling`.
    ResultPastLimitCancelsAgain,
    /// CALL-one-copy: a call in the harness's stream is recorded as content.
    EchoedCallIsContent,
    /// CALL-one-copy: a result in the harness's stream is recorded as content.
    EchoedResultIsContent,
    /// Row 4: the dispatch record repeats the operation.
    DispatchRepeatsCall,
    /// Section 3.10: a proposal is paid for as a control record, whatever its
    /// size.
    LargeCallChargedAsRecord,
    /// Section 3.10: a proposal is paid for at the call limit, not at its real
    /// size.
    SmallCallNeedsCallLimit,
    /// STO-call: an operation sets a call at the limit aside.
    OperationReservesCallLimit,
    /// STO-call: a turn sets a call at the limit aside.
    TurnReservesCallLimit,
    /// STO-call: a launch sets a call at the limit aside.
    LaunchReservesCallLimit,
    /// STO-call: a steer sets a call at the limit aside.
    SteerReservesCallLimit,
    /// EV-call-whole: the owner is shown a large call cut.
    EventArgumentsCut,
    /// EV-slow-subscriber: a subscriber's buffer is bounded in events only.
    BufferBytesUnbounded,
    /// EV-read: a page of events is bounded in events only.
    PageBytesUnbounded,
    /// EV-read: a page that its bytes ended says that nothing follows it.
    EarlyPageEndIsTheEnd,
    /// EV-read: a page's cursor is past the event that did not fit in it.
    PageSkipsWhatDidNotFit,
    /// EV-subscribe: a delivery is bounded in events only.
    DeliveryBytesUnbounded,
}
