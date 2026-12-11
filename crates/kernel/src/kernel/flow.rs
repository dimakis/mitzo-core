//! The operation rows (section 3.2), the turn rows this slice needs (T1 to
//! T8), the send gate's use (section 3.9) and the generic stop (rows S3 and
//! S4 with rows 10, 14, 22, 24, 26, 29, 30 and T7).
//!
//! Every row: guard, records, one durable step, then actions through the
//! gate. Each rule cites its row.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_journal::Storage;

use super::{Diagnostic, Kernel, bounded};
use crate::admission::{Answer, Command, Refusal};
use crate::ids::{InstanceNo, ProviderName, SessionId, ToolName, TurnId};
use crate::op::{
    ApprovalId, BoundedResult, CancelCause, ConnectionId, DenyReason, OpId, OpKind, OpState,
    Origin, QueryAnswer, ReportKind, TurnCancelCause, TurnEndReason, TurnState, UnknownReason,
};
use crate::ports::{
    Decision, Delivery, DenyCode, Dest, HarnessAction, HarnessEvent, Outbound, PolicyView,
    ProviderAction, ProviderMsg, ToolSpec,
};
use crate::record::{Digest, Receipt, Record, StopCause};
use crate::state::{Operation, SessionState};

/// What a row that removes operations' reasons to be sent must do after its
/// step (rows 10, 14 and 29).
#[derive(Debug, Default)]
struct Gone {
    /// Row 10: proposals and pending approvals cancelled.
    cancelled: Vec<OpId>,
    /// Row 29: dispatch actions still queued, taken back.
    taken_back: Vec<OpId>,
    /// Row 14: K operations whose invoke had left; a cancel is owed.
    k_sent: Vec<OpId>,
}

fn deny_code(r: DenyReason) -> DenyCode {
    match r {
        DenyReason::Policy => DenyCode::Policy,
        DenyReason::Approver => DenyCode::Approver,
        DenyReason::Expired => DenyCode::Expired,
        DenyReason::StaleAuthority | DenyReason::KernelRestart => DenyCode::StaleAuthority,
        DenyReason::ProviderUnavailable => DenyCode::ProviderUnavailable,
    }
}

impl<S: Storage> Kernel<S> {
    // ---- The send gate ---------------------------------------------------

    fn gate_open(&self, sid: SessionId) -> bool {
        self.gates.get(&sid).is_some_and(|g| g.is_open())
    }

    /// The operation's dispatch action is still queued and none has left
    /// (row 29 applies, not a row for a sent action).
    fn queued_only(&self, op: OpId, sid: SessionId) -> bool {
        self.gates
            .get(&sid)
            .is_some_and(|g| g.queued(op) && !g.has_left(op))
    }

    fn has_left(&self, op: OpId, sid: SessionId) -> bool {
        self.gates.get(&sid).is_some_and(|g| g.has_left(op))
    }

    fn push(&mut self, sid: SessionId, dest: Dest, dispatch: Option<OpId>, action: Outbound) {
        self.gates
            .entry(sid)
            .or_default()
            .push(dest, dispatch, action);
    }

    fn push_harness(&mut self, sid: SessionId, dispatch: Option<OpId>, action: HarnessAction) {
        self.push(sid, Dest::Harness, dispatch, Outbound::Harness(action));
    }

    /// Hand queued actions over, and note the connection each invoke left on.
    fn pump(&mut self, sid: SessionId, only: Option<&Dest>) {
        let Some(gate) = self.gates.get_mut(&sid) else {
            return;
        };
        let left = gate.pump(sid, self.transport.as_mut(), only);
        for op in left {
            if let Some(p) = self.state.ops.get(&op).and_then(|o| o.provider.clone())
                && let Some(c) = self.connected.get(&p)
            {
                self.sent_on.insert(op, *c);
            }
        }
    }

    /// The transport can take more for `dest`: hand over what is queued.
    pub fn transport_ready(&mut self, session: SessionId, dest: &Dest) -> Result<(), Refusal> {
        self.live()?;
        self.pump(session, Some(dest));
        Ok(())
    }

    /// Answer every report waiting on `op` with a deny (rows 2, 5, 7 to 10
    /// and 29), if the gate is open.
    fn deny_waiters(&mut self, op: OpId, code: DenyCode) {
        let Some(o) = self.state.ops.get(&op) else {
            return;
        };
        let (sid, call, kind) = (o.session, o.tool_call.clone(), o.kind);
        let waiting = self.waiters.remove(&op).unwrap_or_default();
        self.inband_open.remove(&op);
        match kind {
            OpKind::N => {
                for report in waiting {
                    self.push_harness(
                        sid,
                        None,
                        HarnessAction::Answer {
                            tool_call: call.clone(),
                            report,
                            allow: false,
                            reason: Some(code),
                        },
                    );
                }
            }
            OpKind::K => self.push_harness(
                sid,
                None,
                HarnessAction::InBandNotRun { call, reason: code },
            ),
        }
    }

    // ---- Violations (section 3.7): one record per instance, per provider
    // in an epoch; later ones are counted --------------------------------

    fn instance_violation(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        detail: &str,
    ) -> Vec<Record> {
        if self.state.instance_violations.contains(&(sid, instance)) {
            self.diagnose(Diagnostic {
                stage: "harness",
                code: "violation_counted",
                session: Some(sid),
                detail: bounded(detail),
            });
            return Vec::new();
        }
        vec![Record::AdapterViolation {
            session: sid,
            instance,
            detail: bounded(detail),
        }]
    }

    fn provider_violation(&mut self, name: &ProviderName, detail: &str) -> Vec<Record> {
        if self
            .state
            .provider_violations
            .contains(&(name.clone(), self.epoch))
        {
            self.diagnose(Diagnostic {
                stage: "provider",
                code: "violation_counted",
                session: None,
                detail: bounded(detail),
            });
            return Vec::new();
        }
        vec![Record::ProviderViolation {
            provider: name.clone(),
            detail: bounded(detail),
        }]
    }

    // ---- Rows 10, 14 and 29: an operation's reason to be sent is gone ----

    /// Records for the operations among `ops` whose reason to be sent is gone:
    /// row 10 for proposals and pending approvals, row 29 for dispatches still
    /// queued. K invokes that had left are listed for row 14.
    fn gone(&self, ops: &[OpId], cause: CancelCause) -> (Vec<Record>, Gone) {
        let mut records = Vec::new();
        let mut gone = Gone::default();
        for &op in ops {
            let Some(o) = self.state.ops.get(&op) else {
                continue;
            };
            match o.state {
                OpState::Proposed | OpState::AwaitingApproval => {
                    records.push(Record::OpCancelled {
                        op,
                        session: o.session,
                        reason: cause,
                        not_sent: false,
                    });
                    gone.cancelled.push(op);
                }
                OpState::Dispatching if self.queued_only(op, o.session) => {
                    records.push(Record::OpCancelled {
                        op,
                        session: o.session,
                        reason: cause,
                        not_sent: true,
                    });
                    gone.taken_back.push(op);
                }
                OpState::Dispatching if o.kind == OpKind::K => gone.k_sent.push(op),
                _ => {}
            }
        }
        (records, gone)
    }

    /// After the step: take back what row 29 recorded, answer deny to every
    /// report row 10 or row 29 left waiting, then (for a cancel) the
    /// interrupt, then row 14's cancels behind their invokes.
    fn after_gone(&mut self, sid: SessionId, gone: Gone, interrupt: Option<TurnId>) {
        for &op in &gone.taken_back {
            if let Some(g) = self.gates.get_mut(&sid) {
                g.take_back(op);
            }
            // Row 29, gate still open: N, answer deny to the reports whose
            // allow was taken back.
            if let Some(reports) = self.allowed.remove(&op) {
                self.waiters.entry(op).or_default().extend(reports);
            }
        }
        for &op in gone.cancelled.iter().chain(gone.taken_back.iter()) {
            self.deny_waiters(op, DenyCode::Cancelled);
        }
        if let Some(turn) = interrupt {
            self.push_harness(sid, None, HarnessAction::Interrupt { turn });
            for &op in &gone.k_sent {
                self.cancel_invoke(sid, op);
            }
        }
        self.pump(sid, None);
    }

    /// Row 14 while the gate is open: a cancel, queued behind its invoke.
    fn cancel_invoke(&mut self, sid: SessionId, op: OpId) {
        if let Some(p) = self.state.ops.get(&op).and_then(|o| o.provider.clone()) {
            self.push(
                sid,
                Dest::Provider(p),
                None,
                Outbound::Provider(ProviderAction::Cancel { op }),
            );
        }
    }

    fn turn_ops(&self, turn: TurnId) -> Vec<OpId> {
        self.state
            .ops
            .values()
            .filter(|o| o.turn == turn)
            .map(|o| o.id)
            .collect()
    }

    // ---- Rows S3 and S4, with every operation and turn row they carry ----

    /// The records of a stop, after `pre`: row 10 for proposals and pending
    /// approvals; row 29 for queued dispatches; for a native operation that
    /// was sent, rows 16a, 22, 24, 26 or 30 by cause; row 14 for K invokes
    /// that had left (no record); row T7 for the turn; then
    /// `session.stopping`.
    fn stop_records(
        &self,
        sid: SessionId,
        cause: StopCause,
        overrides: &BTreeMap<OpId, Record>,
        turn_ended: bool,
    ) -> Vec<Record> {
        let mut records = Vec::new();
        for o in self.state.session_ops(sid) {
            if let Some(r) = overrides.get(&o.id) {
                records.push(r.clone());
                continue;
            }
            match o.state {
                OpState::Proposed | OpState::AwaitingApproval => {
                    records.push(Record::OpCancelled {
                        op: o.id,
                        session: sid,
                        reason: CancelCause::SessionStopped,
                        not_sent: false,
                    })
                }
                OpState::Dispatching if self.queued_only(o.id, sid) => {
                    records.push(Record::OpCancelled {
                        op: o.id,
                        session: sid,
                        reason: CancelCause::SessionStopped,
                        not_sent: true,
                    })
                }
                OpState::Dispatching if o.kind == OpKind::N => {
                    let reason = match cause {
                        StopCause::Revoked | StopCause::GrantExpired => UnknownReason::Revoked,
                        StopCause::InstanceLost => UnknownReason::HarnessLost,
                        StopCause::ProtocolViolation => UnknownReason::ProtocolViolation,
                        StopCause::CancelDeadline => UnknownReason::NoResult,
                        _ => UnknownReason::SessionStopped,
                    };
                    records.push(Record::OpOutcomeUnknown {
                        op: o.id,
                        session: sid,
                        reason,
                        local: true,
                    })
                }
                _ => {}
            }
        }
        if !turn_ended
            && let Some(turn) = self.state.sessions.get(&sid).and_then(|s| s.turn)
            && let Some(t) = self.state.turns.get(&turn)
        {
            // Row T7.
            let reason = match t.state {
                TurnState::Cancelling {
                    cause: TurnCancelCause::Limit,
                    ..
                } => TurnEndReason::Limit,
                TurnState::Cancelling { .. } => TurnEndReason::Cancelled,
                _ => match cause {
                    StopCause::Revoked
                    | StopCause::GrantExpired
                    | StopCause::Close
                    | StopCause::Restart => TurnEndReason::Cancelled,
                    _ => TurnEndReason::Failed,
                },
            };
            records.push(Record::TurnEnded {
                session: sid,
                turn,
                reason,
            });
        }
        records.push(Record::SessionStopping {
            session: sid,
            cause,
        });
        records
    }

    /// Stop a session (row S3 or S4) in one durable step with `pre`.
    pub(super) fn stop_session(
        &mut self,
        sid: SessionId,
        cause: StopCause,
        pre: Vec<Record>,
        now: u64,
    ) -> Result<(), Refusal> {
        self.stop_with(sid, cause, pre, BTreeMap::new(), false, now)
    }

    fn stop_with(
        &mut self,
        sid: SessionId,
        cause: StopCause,
        mut pre: Vec<Record>,
        overrides: BTreeMap<OpId, Record>,
        turn_ended: bool,
        now: u64,
    ) -> Result<(), Refusal> {
        pre.extend(self.stop_records(sid, cause, &overrides, turn_ended));
        self.commit(pre, now)?;
        self.finish_stop(sid);
        Ok(())
    }

    /// Row S4's actions: close the send gate (taking back everything queued
    /// and, as its last act, a cancel for each invoke that had left), detach
    /// the instance, then end the session by containment.
    fn finish_stop(&mut self, sid: SessionId) {
        let ops: Vec<OpId> = self.state.session_ops(sid).map(|o| o.id).collect();
        for op in &ops {
            self.waiters.remove(op);
            self.allowed.remove(op);
            self.inband_open.remove(op);
            self.seen.remove(op);
        }
        // The instance is detached: nothing more is read from it.
        self.answered.retain(|(s, _), _| *s != sid);
        if let Some(g) = self.gates.get_mut(&sid) {
            let closed = g.close(sid, self.transport.as_mut());
            for op in closed.cancels_dropped {
                self.diagnose(Diagnostic {
                    stage: "gate_close",
                    code: "cancel_dropped",
                    session: Some(sid),
                    detail: op.to_string(),
                });
            }
        }
        if let Some(i) = self.state.sessions.get(&sid).map(|s| s.instance) {
            self.backend.stop(sid, i);
        }
    }

    // ---- Close, restart and revoke of an open session --------------------

    pub(super) fn control(
        &mut self,
        cmd: &Command,
        receipt: Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        let answer = Answer::Admitted(match &receipt {
            Record::CommandAdmitted { receipt, .. } => receipt.clone(),
            _ => unreachable!("control is given a receipt"),
        });
        let Some(sid) = cmd.session_id() else {
            return Err(Refusal::Invalid);
        };
        let Some(s) = self.state.sessions.get(&sid) else {
            return Err(Refusal::Invalid);
        };
        let policy = crate::ids::PolicyRevision(s.policy.0 + 1);
        let turn = s
            .turn
            .and_then(|t| self.state.turns.get(&t).map(|x| (t, x.state)));
        match cmd {
            // Row S4 at once, with rows 10, 14, 24, 29 and T7. The receipt is
            // returned only once the gate is closed (section 3.9).
            Command::Revoke { .. } => {
                let revoked = Record::GrantRevoked {
                    session: sid,
                    expired: false,
                    policy,
                };
                self.stop_session(sid, StopCause::Revoked, vec![receipt, revoked], now)?;
            }
            Command::Close { .. } | Command::Restart { .. } => {
                let (request, cause, tcause) = if matches!(cmd, Command::Close { .. }) {
                    (
                        Record::CloseRequested { session: sid },
                        StopCause::Close,
                        TurnCancelCause::Close,
                    )
                } else {
                    (
                        Record::RestartRequested { session: sid },
                        StopCause::Restart,
                        TurnCancelCause::Restart,
                    )
                };
                match turn {
                    // Rows 25 and T4: cancel the turn; row S4 when it ends.
                    Some((t, TurnState::Running)) => {
                        let (mut records, gone) = self.cancel_records(sid, t, tcause, now);
                        records.insert(0, request);
                        records.insert(0, receipt);
                        self.commit(records, now)?;
                        self.after_gone(sid, gone, Some(t));
                    }
                    // Recorded; it waits for the cancelling turn (rows T5, T6).
                    Some((_, TurnState::Cancelling { .. })) => {
                        self.commit(vec![receipt, request], now)?;
                    }
                    _ => self.stop_session(sid, cause, vec![receipt, request], now)?,
                }
            }
            _ => return Err(Refusal::Invalid),
        }
        Ok(answer)
    }

    // ---- Turn and operation commands -------------------------------------

    pub(super) fn turn_or_op_command(
        &mut self,
        cmd: &Command,
        receipt: Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        let r: Receipt = match &receipt {
            Record::CommandAdmitted { receipt, .. } => receipt.clone(),
            _ => unreachable!("a command's step starts with its receipt"),
        };
        match cmd {
            Command::SubmitTurn {
                session, prompt, ..
            } => self.submit(*session, prompt, receipt, now)?,
            Command::CancelTurn { session, turn } => {
                if !self.cancel(*session, *turn, receipt, now)? {
                    return Ok(Answer::NoEffect);
                }
            }
            Command::Approve {
                session,
                op,
                approval,
            }
            | Command::Reject {
                session,
                op,
                approval,
            } => {
                let approve = matches!(cmd, Command::Approve { .. });
                self.answer(*session, *op, *approval, approve, receipt, now)?;
            }
            Command::Acknowledge { session, op } => {
                // Row 19, in every session state. Anything else changes
                // nothing (interim, see r20 question).
                let Some(o) = self.state.ops.get(op).filter(|o| o.session == *session) else {
                    return Err(Refusal::Invalid);
                };
                if !matches!(o.state, OpState::OutcomeUnknown { .. }) {
                    return Ok(Answer::NoEffect);
                }
                self.commit(
                    vec![
                        receipt,
                        Record::OpAcknowledged {
                            op: *op,
                            session: *session,
                        },
                    ],
                    now,
                )?;
                self.gates.entry(*session).or_default().finished(*op);
            }
            _ => return Err(Refusal::Invalid),
        }
        Ok(Answer::Admitted(r))
    }

    /// Row T1 (an open session only; row S8's reopen is a later slice).
    fn submit(
        &mut self,
        sid: SessionId,
        prompt: &str,
        receipt: Record,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(s) = self.state.sessions.get(&sid) else {
            return Err(Refusal::Invalid);
        };
        match s.state {
            SessionState::Open => {}
            SessionState::Closed | SessionState::Abandoned => return Err(Refusal::Closed),
            SessionState::Unavailable(_) => return Err(Refusal::Unavailable),
            // Interim: row S8 (a submit to a quiesced session) is the next
            // slice; until then it is refused `busy`.
            SessionState::Opening | SessionState::Stopping | SessionState::Quiesced => {
                return Err(Refusal::Busy);
            }
        }
        if s.turn.is_some() {
            return Err(Refusal::Busy);
        }
        // Step 8.
        if s.revoked {
            return Err(Refusal::Revoked);
        }
        // Row T1 and section 5.
        if self.state.has_unknown(sid) {
            return Err(Refusal::OutcomeUnknown);
        }
        // Section 3.10: the content limit is on the encoded size, the size its
        // record is checked against (review of slice 2).
        if crate::op::escaped_len(prompt) > self.cfg.reserve.content_limit {
            return Err(Refusal::Limit);
        }
        let turn = TurnId(self.state.next_turn);
        self.commit(
            vec![
                receipt,
                Record::TurnStarted {
                    session: sid,
                    turn,
                    origin: Origin::Owner,
                },
                Record::ContentInput {
                    session: sid,
                    turn,
                    text: prompt.to_owned(),
                },
            ],
            now,
        )?;
        self.push_harness(
            sid,
            None,
            HarnessAction::Prompt {
                turn,
                text: prompt.to_owned(),
            },
        );
        self.pump(sid, None);
        Ok(())
    }

    /// Row T4's records: `turn.cancelling` with rows 10 and 29.
    fn cancel_records(
        &self,
        sid: SessionId,
        turn: TurnId,
        cause: TurnCancelCause,
        now: u64,
    ) -> (Vec<Record>, Gone) {
        let (gone_records, gone) = self.gone(&self.turn_ops(turn), CancelCause::TurnCancelled);
        let mut records = vec![Record::TurnCancelling {
            session: sid,
            turn,
            cause,
            deadline: now + self.cfg.cancel_deadline_ms,
        }];
        records.extend(gone_records);
        (records, gone)
    }

    /// Rows T4 and T8. Returns whether anything was written.
    fn cancel(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        receipt: Record,
        now: u64,
    ) -> Result<bool, Refusal> {
        let running = self
            .state
            .sessions
            .get(&sid)
            .and_then(|s| s.turn)
            .filter(|t| *t == turn)
            .and_then(|t| self.state.turns.get(&t))
            .is_some_and(|t| t.state == TurnState::Running);
        if !running {
            // Row T8: computed from state, nothing written.
            return Ok(false);
        }
        let (mut records, gone) = self.cancel_records(sid, turn, TurnCancelCause::Owner, now);
        records.insert(0, receipt);
        self.commit(records, now)?;
        self.after_gone(sid, gone, Some(turn));
        Ok(true)
    }

    /// Rows 6, 7, 8 and 11.
    fn answer(
        &mut self,
        sid: SessionId,
        op: OpId,
        approval: ApprovalId,
        approve: bool,
        receipt: Record,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(o) = self.state.ops.get(&op).filter(|o| o.session == sid) else {
            return Err(Refusal::Invalid);
        };
        // Row 11: any other state, another approval ID, or after the expiry.
        // Interim, see r20 question Q12: a `stale` refusal, nothing written.
        match o.approval {
            Some((id, expiry)) if o.state == OpState::AwaitingApproval && id == approval => {
                if now >= expiry {
                    return Err(Refusal::Stale);
                }
            }
            _ => return Err(Refusal::Stale),
        }
        if !approve {
            // Row 8.
            self.commit(
                vec![
                    receipt,
                    Record::OpDenied {
                        op,
                        session: sid,
                        reason: DenyReason::Approver,
                        rule: None,
                    },
                ],
                now,
            )?;
            self.deny_waiters(op, DenyCode::Approver);
            self.pump(sid, None);
            return Ok(());
        }
        match self.revalidate(op, now) {
            // Row 6. (The recovery hold's release is slice 3.)
            Ok(()) => {
                let dispatching = self.dispatch_record(op, Some(approval), now);
                self.commit(vec![receipt, dispatching], now)?;
                self.dispatch_actions(op);
            }
            // Row 7: nothing is released.
            Err(reason) => {
                self.commit(
                    vec![
                        receipt,
                        Record::OpDenied {
                            op,
                            session: sid,
                            reason,
                            rule: None,
                        },
                    ],
                    now,
                )?;
                self.deny_waiters(op, deny_code(reason));
            }
        }
        self.pump(sid, None);
        Ok(())
    }

    // ---- Rows 1 to 5 ----------------------------------------------------

    /// Revalidation (section 2).
    fn revalidate(&self, op: OpId, now: u64) -> Result<(), DenyReason> {
        let Some(o) = self.state.ops.get(&op) else {
            return Err(DenyReason::StaleAuthority);
        };
        let Some(s) = self.state.sessions.get(&o.session) else {
            return Err(DenyReason::StaleAuthority);
        };
        let turn_running = self
            .state
            .turns
            .get(&o.turn)
            .is_some_and(|t| t.state == TurnState::Running);
        let grant_ok = !s.revoked && s.grant_expiry.is_none_or(|e| now < e);
        let policy_ok =
            self.cfg.tools.get(&o.tool).is_some_and(|spec| {
                !matches!(self.policy_decide(o, spec, s), Decision::Deny { .. })
            });
        let others_ok = s.state == SessionState::Open
            && self.gate_open(o.session)
            && o.instance == s.instance
            && turn_running
            && grant_ok
            && policy_ok;
        let provider_ok = match o.kind {
            OpKind::N => true,
            OpKind::K => self
                .cfg
                .tools
                .get(&o.tool)
                .and_then(|spec| spec.provider.as_ref())
                .is_some_and(|p| self.connected.contains_key(p)),
        };
        match (others_ok, provider_ok) {
            (true, true) => Ok(()),
            // Row 5: when the only failure is the provider.
            (true, false) => Err(DenyReason::ProviderUnavailable),
            _ => Err(DenyReason::StaleAuthority),
        }
    }

    fn policy_decide(&self, o: &Operation, spec: &ToolSpec, s: &crate::state::Session) -> Decision {
        self.policy.decide(&PolicyView {
            mode: s.mode,
            overrides: &s.overrides,
            tool: &o.tool,
            spec,
            args: &o.args,
        })
    }

    /// Section 5's recovery hold, for row 3a. Slice 3 computes it from
    /// operation states; until then no session has a hold.
    fn recovery_hold(&self, _sid: SessionId) -> Option<Vec<OpId>> {
        None
    }

    fn dispatch_record(&self, op: OpId, approval: Option<ApprovalId>, now: u64) -> Record {
        let o = &self.state.ops[&op];
        let s = &self.state.sessions[&o.session];
        let provider = match o.kind {
            OpKind::K => self.cfg.tools.get(&o.tool).and_then(|t| t.provider.clone()),
            OpKind::N => None,
        };
        Record::OpDispatching {
            op,
            session: o.session,
            epoch: self.epoch,
            policy: s.policy,
            deadline: provider
                .as_ref()
                .map(|_| now + self.cfg.provider_deadline_ms),
            provider,
            instance: o.instance,
            approval,
        }
    }

    /// Row 4's action, after `op.dispatching` is durable: N, allow to every
    /// waiting report; K, the invoke. Both are dispatch actions: row 29 can
    /// take them back while they are queued.
    fn dispatch_actions(&mut self, op: OpId) {
        let o = self.state.ops[&op].clone();
        let waiting = self.waiters.remove(&op).unwrap_or_default();
        match o.kind {
            OpKind::N => {
                self.allowed
                    .entry(op)
                    .or_default()
                    .extend(waiting.iter().copied());
                for report in waiting {
                    self.push_harness(
                        o.session,
                        Some(op),
                        HarnessAction::Answer {
                            tool_call: o.tool_call.clone(),
                            report,
                            allow: true,
                            reason: None,
                        },
                    );
                }
            }
            OpKind::K => {
                if let Some(p) = o.provider.clone() {
                    self.push(
                        o.session,
                        Dest::Provider(p),
                        Some(op),
                        Outbound::Provider(ProviderAction::Invoke {
                            op,
                            session: o.session,
                            tool: o.tool.clone(),
                            args: o.args.clone(),
                            deadline: o.deadline.unwrap_or(0),
                        }),
                    );
                }
            }
        }
    }

    /// Row 1a: deny with a stable reason; nothing is recorded; counted.
    /// Remember a tool call answered without an operation, so that its echo
    /// is expected (finding of the review of slice 2; row 20a's reasoning).
    fn remember_answered(&mut self, sid: SessionId, call: &str, allowed: bool) {
        if let Some(instance) = self.state.sessions.get(&sid).map(|s| s.instance) {
            self.answered
                .entry((sid, instance))
                .or_default()
                .insert(call, allowed);
        }
    }

    /// Forget what the kernel kept in memory for operations a step has made
    /// terminal: the reports seen (row 1b denies every report for a terminal
    /// operation without them), the connection an invoke left on (row 13
    /// looks only at operations still dispatching), whether an action left
    /// the gate, and the reports a native allow answered. Rows 20, 20a and
    /// 27 decide by the recorded state and result digest alone.
    pub(super) fn forget_finished(&mut self, step: &crate::record::Step) {
        for r in &step.records {
            let Some(op) = r.op() else { continue };
            let Some(o) = self.state.ops.get(&op) else {
                continue;
            };
            // The reports answered allow are still needed by row 29 to answer
            // deny for an allow it takes back, which the caller does after
            // the step; they go with every other ending.
            let result = matches!(
                r,
                Record::OpCompleted { .. }
                    | Record::OpFailed { .. }
                    | Record::OpInterrupted { .. }
                    | Record::OpOutcomeUnknown { .. }
                    | Record::OpReconciled { .. }
                    | Record::OpAcknowledged { .. }
            );
            if result {
                self.allowed.remove(&op);
            }
            if o.state.is_terminal() {
                let sid = o.session;
                self.seen.remove(&op);
                self.sent_on.remove(&op);
                if let Some(g) = self.gates.get_mut(&sid) {
                    g.forget(op);
                }
            }
        }
    }

    fn deny_1a(&mut self, sid: SessionId, report: ReportKind, call: &str, code: DenyCode) {
        self.remember_answered(sid, call, false);
        self.diagnose(Diagnostic {
            stage: "row_1a",
            code: match code {
                DenyCode::NoRunningTurn => "no_running_turn",
                DenyCode::StaleInstance => "stale_instance",
                DenyCode::UnknownTool => "unknown_tool",
                DenyCode::Limit => "limit",
                DenyCode::Capacity => "capacity",
                _ => "other",
            },
            session: Some(sid),
            detail: bounded(call),
        });
        let action = match report {
            ReportKind::InBand => HarnessAction::InBandNotRun {
                call: call.to_owned(),
                reason: code,
            },
            _ => HarnessAction::Answer {
                tool_call: call.to_owned(),
                report,
                allow: false,
                reason: Some(code),
            },
        };
        self.push_harness(sid, None, action);
        self.pump(sid, None);
    }

    /// Row 1, then rows 2 to 5.
    #[allow(clippy::too_many_arguments)]
    fn propose(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        report: ReportKind,
        call: &str,
        tool: &ToolName,
        spec: &ToolSpec,
        args: &serde_json::Value,
        now: u64,
    ) -> Result<(), Refusal> {
        let s = &self.state.sessions[&sid];
        let turn = s.turn.filter(|t| {
            self.state
                .turns
                .get(t)
                .is_some_and(|t| t.state == TurnState::Running)
        });
        let Some(turn) = turn else {
            self.deny_1a(sid, report, call, DenyCode::NoRunningTurn);
            return Ok(());
        };
        let in_flight = self
            .state
            .session_ops(sid)
            .filter(|o| !o.state.is_terminal())
            .count();
        let pending = self
            .state
            .session_ops(sid)
            .filter(|o| o.state == OpState::AwaitingApproval)
            .count();
        if in_flight >= self.cfg.max_in_flight || pending >= self.cfg.max_pending_approvals {
            self.deny_1a(sid, report, call, DenyCode::Limit);
            return Ok(());
        }
        let op = OpId {
            generation: self.log.generation().0,
            n: self.state.next_op,
        };
        let canonical = serde_json::json!({ "tool": tool, "args": args });
        let digest = Digest::of(canonical.to_string().as_bytes());
        let proposed = Record::OpProposed {
            op,
            session: sid,
            instance,
            turn,
            op_kind: spec.kind,
            tool: tool.clone(),
            tool_call: call.to_owned(),
            args: args.clone(),
            digest,
            policy: s.policy,
        };
        // Section 3.8: record sizes are limits.
        if proposed.encoded_len() > proposed.bound(&self.cfg.reserve) {
            self.deny_1a(sid, report, call, DenyCode::Limit);
            return Ok(());
        }
        // Row 1's guard: the storage reserve holds (trace F7).
        if !self.fits(std::slice::from_ref(&proposed), 0) {
            self.deny_1a(sid, report, call, DenyCode::Capacity);
            return Ok(());
        }
        match self.commit(vec![proposed], now) {
            Ok(_) => {}
            Err(Refusal::Capacity) => {
                self.deny_1a(sid, report, call, DenyCode::Capacity);
                return Ok(());
            }
            Err(e) => return Err(e),
        }
        self.waiters.insert(op, vec![report]);
        self.seen.insert(op, BTreeSet::from([report]));
        if spec.kind == OpKind::K {
            self.inband_open.insert(op);
        }
        self.decide(op, now)
    }

    /// Rows 2 to 5: policy is evaluated when the proposal is recorded, and
    /// the decision record follows at once.
    fn decide(&mut self, op: OpId, now: u64) -> Result<(), Refusal> {
        let o = self.state.ops[&op].clone();
        let sid = o.session;
        let spec = self.cfg.tools[&o.tool].clone();
        let decision = self.policy_decide(&o, &spec, &self.state.sessions[&sid]);
        let hold = self.recovery_hold(sid);
        match (decision, hold) {
            // Row 2. Deny wins: no recovery rule changes it.
            (Decision::Deny { rule }, _) => {
                self.commit(
                    vec![Record::OpDenied {
                        op,
                        session: sid,
                        reason: DenyReason::Policy,
                        rule: Some(rule),
                    }],
                    now,
                )?;
                self.deny_waiters(op, DenyCode::Policy);
            }
            // Rows 3 and 3a.
            (Decision::Ask, hold) | (Decision::Allow, hold @ Some(_)) => {
                self.commit(
                    vec![Record::OpAwaitingApproval {
                        op,
                        session: sid,
                        approval: ApprovalId(self.state.next_approval),
                        expiry: now + self.cfg.approval_expiry_ms,
                        shown: hold.unwrap_or_default(),
                    }],
                    now,
                )?;
            }
            (Decision::Allow, None) => match self.revalidate(op, now) {
                // Row 4.
                Ok(()) => {
                    let r = self.dispatch_record(op, None, now);
                    self.commit(vec![r], now)?;
                    self.dispatch_actions(op);
                }
                // Row 5.
                Err(reason) => {
                    self.commit(
                        vec![Record::OpDenied {
                            op,
                            session: sid,
                            reason,
                            rule: None,
                        }],
                        now,
                    )?;
                    self.deny_waiters(op, deny_code(reason));
                }
            },
        }
        self.pump(sid, None);
        Ok(())
    }

    // ---- The harness -------------------------------------------------------

    /// An adapter event from a session's harness instance.
    pub fn harness(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
        now: u64,
    ) -> Result<(), Refusal> {
        self.live()?;
        // A harness instance's messages are accepted only while it is the
        // session's current, attached instance (section 2). Row 1a's
        // `stale_instance` cannot be answered to an instance that is gone.
        let attached = self
            .state
            .sessions
            .get(&sid)
            .is_some_and(|s| s.instance == instance && s.state == SessionState::Open);
        if !attached {
            self.diagnose(Diagnostic {
                stage: "harness",
                code: "stale_instance",
                session: Some(sid),
                detail: format!("instance {instance}"),
            });
            return Ok(());
        }
        match event {
            HarnessEvent::Hook {
                tool_call,
                tool,
                args,
            } => self.report(
                sid,
                instance,
                ReportKind::Hook,
                &tool_call,
                &tool,
                &args,
                now,
            ),
            HarnessEvent::Permission {
                tool_call,
                tool,
                args,
            } => self.report(
                sid,
                instance,
                ReportKind::Permission,
                &tool_call,
                &tool,
                &args,
                now,
            ),
            HarnessEvent::InBand { call, tool, args } => {
                self.report(sid, instance, ReportKind::InBand, &call, &tool, &args, now)
            }
            HarnessEvent::ToolResult {
                tool_call,
                is_error,
                content,
            } => self.native_result(sid, instance, &tool_call, is_error, &content, now),
            HarnessEvent::Withdraw { tool_call } => self.withdraw(sid, instance, &tool_call, now),
            HarnessEvent::TurnResult { input, is_error } => {
                self.turn_result(sid, instance, input, is_error, now)
            }
            // Rows 22 and S4: the instance exited or its channel closed.
            HarnessEvent::Exited => {
                self.stop_session(sid, StopCause::InstanceLost, Vec::new(), now)
            }
            // Section 3.7: anything unknown or invalid from the harness.
            HarnessEvent::Invalid { detail } => {
                self.harness_violation(sid, instance, &detail, BTreeMap::new(), now)
            }
        }
    }

    /// Section 3.7 for a harness instance: row 26 for every native operation
    /// in flight, rows 10 and 29 for everything not yet sent, the turn ends
    /// `failed` (row T7), one violation record, and row S4.
    fn harness_violation(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        detail: &str,
        overrides: BTreeMap<OpId, Record>,
        now: u64,
    ) -> Result<(), Refusal> {
        let pre = self.instance_violation(sid, instance, detail);
        self.stop_with(
            sid,
            StopCause::ProtocolViolation,
            pre,
            overrides,
            false,
            now,
        )
    }

    /// A hook request, a permission request or an in-band call.
    #[allow(clippy::too_many_arguments)]
    fn report(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        report: ReportKind,
        call: &str,
        tool: &ToolName,
        args: &serde_json::Value,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(spec) = self.cfg.tools.get(tool).cloned() else {
            // Row 1a: a tool the manifest does not name; and any other name
            // that looks like an MCP tool is denied at the hook.
            self.deny_1a(sid, report, call, DenyCode::UnknownTool);
            return Ok(());
        };
        match (spec.kind, report) {
            // Section 2, K: the hook and permission requests Claude Code
            // sends first for a Mitzo tool are answered allow and create no
            // operation; the in-band call is the proposal.
            (OpKind::K, ReportKind::Hook | ReportKind::Permission) => {
                self.remember_answered(sid, call, true);
                self.push_harness(
                    sid,
                    None,
                    HarnessAction::Answer {
                        tool_call: call.to_owned(),
                        report,
                        allow: true,
                        reason: None,
                    },
                );
                self.pump(sid, None);
                return Ok(());
            }
            // Interim, see r20 question: an in-band call naming a native
            // tool is refused as a tool the K table does not name.
            (OpKind::N, ReportKind::InBand) => {
                self.deny_1a(sid, report, call, DenyCode::UnknownTool);
                return Ok(());
            }
            _ => {}
        }
        match self
            .state
            .proposals
            .get(&(sid, instance, call.to_owned()))
            .copied()
        {
            None => self.propose(sid, instance, report, call, tool, &spec, args, now),
            Some(op) => self.report_again(sid, instance, op, report, tool, args, now),
        }
    }

    /// Row 1b: a later report for a proposal key that has an operation.
    #[allow(clippy::too_many_arguments)]
    fn report_again(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        op: OpId,
        report: ReportKind,
        tool: &ToolName,
        args: &serde_json::Value,
        now: u64,
    ) -> Result<(), Refusal> {
        let o = self.state.ops[&op].clone();
        let canonical = serde_json::json!({ "tool": tool, "args": args });
        if Digest::of(canonical.to_string().as_bytes()) != o.digest {
            // Rows 1b and 26: a report that contradicts the recorded
            // canonical operation is a protocol violation.
            return self.harness_violation(
                sid,
                instance,
                "report contradicts the recorded operation",
                BTreeMap::new(),
                now,
            );
        }
        // Any terminal state, or an unknown outcome: deny, without keeping
        // anything more about an operation that is finished.
        let finished = o.state.is_terminal() || matches!(o.state, OpState::OutcomeUnknown { .. });
        let first_of_kind = finished || self.seen.entry(op).or_default().insert(report);
        let deny = |k: &mut Self| {
            k.diagnose(Diagnostic {
                stage: "row_1b",
                code: "repeat",
                session: Some(sid),
                detail: op.to_string(),
            });
            let action = match report {
                ReportKind::InBand => HarnessAction::InBandNotRun {
                    call: o.tool_call.clone(),
                    reason: DenyCode::Repeat,
                },
                _ => HarnessAction::Answer {
                    tool_call: o.tool_call.clone(),
                    report,
                    allow: false,
                    reason: Some(DenyCode::Repeat),
                },
            };
            k.push_harness(sid, None, action);
            k.pump(sid, None);
        };
        // A second report of a kind already seen: denied and counted.
        if !first_of_kind {
            deny(self);
            return Ok(());
        }
        match o.state {
            // It waits and gets the same answer as the first report.
            OpState::Proposed | OpState::AwaitingApproval => {
                self.waiters.entry(op).or_default().push(report);
            }
            // Allow only while the instance is current, the turn is running
            // and the gate is open. An old allow is never replayed.
            OpState::Dispatching => {
                let turn_running = self
                    .state
                    .turns
                    .get(&o.turn)
                    .is_some_and(|t| t.state == TurnState::Running);
                let current = self.state.sessions[&sid].instance == o.instance;
                if turn_running && current && self.gate_open(sid) {
                    self.allowed.entry(op).or_default().push(report);
                    self.push_harness(
                        sid,
                        Some(op),
                        HarnessAction::Answer {
                            tool_call: o.tool_call.clone(),
                            report,
                            allow: true,
                            reason: None,
                        },
                    );
                    self.pump(sid, None);
                } else {
                    deny(self);
                }
            }
            // Any terminal state, and (interim, see r20 question) an unknown
            // outcome: deny.
            _ => deny(self),
        }
        Ok(())
    }

    /// Rows 15, 16, 20, 20a, 27 and 29 for a native tool's result.
    fn native_result(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        call: &str,
        is_error: bool,
        content: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(op) = self
            .state
            .proposals
            .get(&(sid, instance, call.to_owned()))
            .copied()
        else {
            // A call the kernel answered without an operation: a row 1a deny,
            // whose error echo is expected as row 20a expects it after a
            // recorded deny; or a Mitzo tool's pre-allowed hook or permission
            // request, whose result is the kernel's own answer coming back.
            // Counted, not a violation. A result that is not an error for a
            // call row 1a denied means the instance ran it: a violation.
            let answered = self
                .answered
                .get(&(sid, instance))
                .and_then(|a| a.calls.get(call).copied());
            if answered == Some(true) || (answered == Some(false) && is_error) {
                self.diagnose(Diagnostic {
                    stage: "harness",
                    code: "echo_of_answered_call",
                    session: Some(sid),
                    detail: bounded(call),
                });
                return Ok(());
            }
            // Interim, see r20 question: a result for a tool call the kernel
            // never saw is outside the protocol.
            return self.harness_violation(
                sid,
                instance,
                "result for an unknown tool call",
                BTreeMap::new(),
                now,
            );
        };
        let o = self.state.ops[&op].clone();
        if o.kind == OpKind::K {
            // Interim, see r20 question: the adapter's echo of a Mitzo tool's
            // result is not evidence; counted only.
            self.diagnose(Diagnostic {
                stage: "harness",
                code: "k_result_echo",
                session: Some(sid),
                detail: op.to_string(),
            });
            return Ok(());
        }
        let result = BoundedResult::new(content, is_error, self.cfg.reserve.result_bound);
        match o.state {
            OpState::Dispatching if self.queued_only(op, sid) => {
                // Row 29: a result for an action still queued cannot be true.
                // The gate takes it back and the sender broke the protocol;
                // from a harness instance that also stops the session.
                let overrides = BTreeMap::from([(
                    op,
                    Record::OpCancelled {
                        op,
                        session: sid,
                        reason: CancelCause::ResultBeforeSend,
                        not_sent: true,
                    },
                )]);
                self.harness_violation(
                    sid,
                    instance,
                    "result before its allow was sent",
                    overrides,
                    now,
                )
            }
            OpState::Dispatching => {
                let turn = self.state.turns.get(&o.turn).map(|t| t.state);
                let record = match turn {
                    // Row 16.
                    Some(TurnState::Cancelling { .. }) if is_error => Record::OpInterrupted {
                        op,
                        session: sid,
                        result,
                    },
                    // Row 15.
                    _ if is_error => Record::OpFailed {
                        op,
                        session: sid,
                        result,
                    },
                    _ => Record::OpCompleted {
                        op,
                        session: sid,
                        result,
                    },
                };
                self.commit(vec![record], now)?;
                if let Some(g) = self.gates.get_mut(&sid) {
                    g.finished(op);
                }
                Ok(())
            }
            // Row 20: an identical repeat is nothing; anything else is a
            // violation, recorded once for the instance.
            OpState::Completed | OpState::Failed | OpState::Interrupted => {
                if o.result != Some(result.digest) {
                    let r = self.instance_violation(
                        sid,
                        instance,
                        "result contradicts the recorded one",
                    );
                    if !r.is_empty() {
                        self.commit(r, now)?;
                    }
                }
                Ok(())
            }
            // Row 20a: an error result echoes a refusal and is expected; a
            // result that is not an error means the instance ran something it
            // was not allowed to.
            OpState::Denied { .. } | OpState::Cancelled { .. } => {
                if is_error {
                    Ok(())
                } else {
                    self.harness_violation(
                        sid,
                        instance,
                        "ran a refused tool",
                        BTreeMap::new(),
                        now,
                    )
                }
            }
            // Row 27.
            OpState::OutcomeUnknown { .. } | OpState::UnknownAcknowledged => {
                self.diagnose(Diagnostic {
                    stage: "row_27",
                    code: "late_result",
                    session: Some(sid),
                    detail: op.to_string(),
                });
                Ok(())
            }
            // Interim, see r20 question: a result for a tool not yet allowed.
            OpState::Proposed | OpState::AwaitingApproval => self.harness_violation(
                sid,
                instance,
                "result before any allow",
                BTreeMap::new(),
                now,
            ),
        }
    }

    /// Rows 10, 14, 20b, 21 and 29 for a withdrawal.
    fn withdraw(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        call: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(op) = self
            .state
            .proposals
            .get(&(sid, instance, call.to_owned()))
            .copied()
        else {
            self.diagnose(Diagnostic {
                stage: "harness",
                code: "withdraw_unknown",
                session: Some(sid),
                detail: bounded(call),
            });
            return Ok(());
        };
        let o = self.state.ops[&op].clone();
        match o.state {
            OpState::Proposed | OpState::AwaitingApproval => {
                // Row 10.
                let (records, gone) = self.gone(&[op], CancelCause::Withdrawn);
                self.commit(records, now)?;
                self.after_gone(sid, gone, None);
            }
            OpState::Dispatching if self.queued_only(op, sid) => {
                // Row 29.
                let (records, gone) = self.gone(&[op], CancelCause::Withdrawn);
                self.commit(records, now)?;
                self.after_gone(sid, gone, None);
            }
            OpState::Dispatching if o.kind == OpKind::K => {
                // Row 14: the harness cancelled its in-band call. Nothing is
                // recorded; the provider is asked to cancel.
                self.inband_open.remove(&op);
                self.cancel_invoke(sid, op);
                self.pump(sid, None);
            }
            // Rows 21 and 20b: counted. The harness must still report a
            // result for a native tool it was allowed to run.
            _ => self.diagnose(Diagnostic {
                stage: "harness",
                code: "withdraw_counted",
                session: Some(sid),
                detail: op.to_string(),
            }),
        }
        Ok(())
    }

    /// Rows T2, T3 and T5, and row 17.
    fn turn_result(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        input: TurnId,
        is_error: bool,
        now: u64,
    ) -> Result<(), Refusal> {
        let current = self.state.sessions[&sid].turn;
        let Some(turn) = current.filter(|t| *t == input) else {
            // Interim, see r20 question (row T10a in the steer slice): a
            // result for an input other than the running turn's.
            return self.harness_violation(
                sid,
                instance,
                "result for another input",
                BTreeMap::new(),
                now,
            );
        };
        let tstate = self.state.turns[&turn].state;
        // Row 17: a native operation that was sent and has no result.
        let missing: Vec<OpId> = self
            .state
            .ops
            .values()
            .filter(|o| {
                o.turn == turn
                    && o.kind == OpKind::N
                    && o.state == OpState::Dispatching
                    && !self.queued_only(o.id, sid)
            })
            .map(|o| o.id)
            .collect();
        if !missing.is_empty() {
            let overrides = missing
                .iter()
                .map(|&op| {
                    (
                        op,
                        Record::OpOutcomeUnknown {
                            op,
                            session: sid,
                            reason: UnknownReason::NoResult,
                            local: true,
                        },
                    )
                })
                .collect();
            let mut pre = vec![Record::AdapterViolation {
                session: sid,
                instance,
                detail: "turn ended with a native result missing".to_owned(),
            }];
            if self.state.instance_violations.contains(&(sid, instance)) {
                pre.clear();
            }
            return self.stop_with(
                sid,
                StopCause::ProtocolViolation,
                pre,
                overrides,
                false,
                now,
            );
        }
        let ops = self.turn_ops(turn);
        match tstate {
            TurnState::Running => {
                // Rows T2 and T3, with rows 10 and 29 for its turn ending.
                let (mut records, gone) = self.gone(&ops, CancelCause::TurnEnded);
                records.push(Record::TurnEnded {
                    session: sid,
                    turn,
                    reason: if is_error {
                        TurnEndReason::Failed
                    } else {
                        TurnEndReason::Completed
                    },
                });
                self.commit(records, now)?;
                self.after_gone(sid, gone, None);
            }
            TurnState::Cancelling { cause, .. } => {
                // Row T5.
                let mut records = vec![Record::TurnEnded {
                    session: sid,
                    turn,
                    reason: if cause == TurnCancelCause::Limit {
                        TurnEndReason::Limit
                    } else {
                        TurnEndReason::Cancelled
                    },
                }];
                let s = &self.state.sessions[&sid];
                let stop = if s.close_requested {
                    Some(StopCause::Close)
                } else if s.restart_requested {
                    Some(StopCause::Restart)
                } else {
                    None
                };
                match stop {
                    // Row S4 in the same durable step.
                    Some(cause) => {
                        return self.stop_with(sid, cause, records, BTreeMap::new(), true, now);
                    }
                    None => {
                        let (gone_records, gone) = self.gone(&ops, CancelCause::TurnEnded);
                        records.extend(gone_records);
                        self.commit(records, now)?;
                        self.after_gone(sid, gone, None);
                    }
                }
            }
            TurnState::Ended { .. } => {}
        }
        Ok(())
    }

    // ---- Providers ---------------------------------------------------------

    /// A message from a provider on a connection authenticated as `name`.
    pub fn provider(
        &mut self,
        name: &ProviderName,
        connection: ConnectionId,
        msg: ProviderMsg,
        now: u64,
    ) -> Result<(), Refusal> {
        self.live()?;
        if !self.cfg.providers.contains(name) {
            self.diagnose(Diagnostic {
                stage: "provider",
                code: "unknown_provider",
                session: None,
                detail: name.to_string(),
            });
            return Ok(());
        }
        match msg {
            ProviderMsg::Connected => {
                self.connected.insert(name.clone(), connection);
                // A provider that reconnects is asked about each operation
                // it was sent (section 3.2, notes; rows 18 and 28).
                let ask: Vec<(SessionId, OpId)> = self
                    .state
                    .ops
                    .values()
                    .filter(|o| o.provider.as_ref() == Some(name))
                    .filter(|o| match o.state {
                        OpState::Dispatching => self.has_left(o.id, o.session),
                        OpState::OutcomeUnknown { .. } => o.kind == OpKind::K,
                        _ => false,
                    })
                    .map(|o| (o.session, o.id))
                    .collect();
                for (sid, op) in ask {
                    self.query(name, sid, op);
                }
                Ok(())
            }
            ProviderMsg::Lost => {
                if self.connected.get(name) == Some(&connection) {
                    self.connected.remove(name);
                }
                self.provider_lost(name, now)
            }
            ProviderMsg::Result { op, ok, content } => {
                self.provider_result(name, op, ok, &content, now)
            }
            ProviderMsg::QueryAnswer { op, answer } => self.query_answer(name, op, answer, now),
            ProviderMsg::Invalid { op, detail } => {
                // Section 3.7 for a provider: row 13 for the operation the
                // message was for, or every operation dispatched on that
                // connection; the connection is dropped; one violation
                // record per provider in an epoch.
                let targets: Vec<OpId> = match op {
                    Some(op) => vec![op],
                    None => self
                        .sent_on
                        .iter()
                        .filter(|(_, c)| **c == connection)
                        .map(|(op, _)| *op)
                        .collect(),
                };
                let mut records = self.provider_violation(name, &detail);
                let mut unknown = Vec::new();
                for op in targets {
                    if let Some(o) = self.state.ops.get(&op)
                        && o.state == OpState::Dispatching
                        && o.provider.as_ref() == Some(name)
                        && self.has_left(op, o.session)
                    {
                        records.push(Record::OpOutcomeUnknown {
                            op,
                            session: o.session,
                            reason: UnknownReason::ProviderProtocol,
                            local: false,
                        });
                        unknown.push((o.session, op));
                    }
                }
                if !records.is_empty() {
                    self.commit(records, now)?;
                }
                for (sid, op) in unknown {
                    self.tell_unknown(sid, op);
                }
                self.transport.drop_connection(name, connection);
                if self.connected.get(name) == Some(&connection) {
                    self.connected.remove(name);
                }
                self.provider_lost(name, now)
            }
        }
    }

    /// Row 29: invokes still queued for a provider whose connection is lost
    /// are taken back. Sent ones wait for a reconnect or their deadline.
    fn provider_lost(&mut self, name: &ProviderName, now: u64) -> Result<(), Refusal> {
        if self.connected.contains_key(name) {
            return Ok(());
        }
        let dest = Dest::Provider(name.clone());
        let by_session: Vec<(SessionId, Vec<OpId>)> = self
            .gates
            .iter()
            .map(|(sid, g)| (*sid, g.queued_for(&dest)))
            .filter(|(_, ops)| !ops.is_empty())
            .collect();
        for (sid, ops) in by_session {
            let (records, gone) = self.gone(&ops, CancelCause::ProviderLost);
            if !records.is_empty() {
                self.commit(records, now)?;
            }
            self.after_gone(sid, gone, None);
        }
        Ok(())
    }

    /// Rows 12, 18, 20, 20a, 27 and 29 for a provider's result.
    fn provider_result(
        &mut self,
        name: &ProviderName,
        op: OpId,
        ok: bool,
        content: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        if op.generation != self.log.generation().0 {
            // Section 3.10: an operation that was not carried is finished;
            // a message about it is dropped and counted.
            self.diagnose(Diagnostic {
                stage: "provider",
                code: "other_generation",
                session: None,
                detail: op.to_string(),
            });
            return Ok(());
        }
        let Some(o) = self.state.ops.get(&op).cloned() else {
            let r = self.provider_violation(name, "result for an unknown operation");
            if !r.is_empty() {
                self.commit(r, now)?;
            }
            return Ok(());
        };
        let sid = o.session;
        if o.kind != OpKind::K || o.provider.as_ref() != Some(name) {
            let r = self.provider_violation(name, "result for an operation it was not sent");
            if !r.is_empty() {
                self.commit(r, now)?;
            }
            return Ok(());
        }
        let result = BoundedResult::new(content, !ok, self.cfg.reserve.result_bound);
        match o.state {
            OpState::Dispatching if self.queued_only(op, sid) => {
                // Row 29: nothing was sent, so nothing can have been done.
                let mut records =
                    self.provider_violation(name, "result before its invoke was sent");
                let (gone_records, gone) = self.gone(&[op], CancelCause::ResultBeforeSend);
                records.extend(gone_records);
                self.commit(records, now)?;
                self.after_gone(sid, gone, None);
            }
            OpState::Dispatching => {
                // Row 12 requires the deadline not to have passed; the clock
                // decides that first (row 13), then row 18 applies.
                if o.deadline.is_some_and(|d| now >= d) {
                    self.tick_operations(now)?;
                    return self.provider_result(name, op, ok, content, now);
                }
                let record = if ok {
                    Record::OpCompleted {
                        op,
                        session: sid,
                        result: result.clone(),
                    }
                } else {
                    Record::OpFailed {
                        op,
                        session: sid,
                        result: result.clone(),
                    }
                };
                self.commit(vec![record], now)?;
                if let Some(g) = self.gates.get_mut(&sid) {
                    g.finished(op);
                }
                // Return it to the instance that made the call, if it is still
                // current and its in-band call is open; otherwise record only.
                let current = self.state.sessions[&sid].instance == o.instance;
                if current && self.inband_open.remove(&op) {
                    self.push_harness(
                        sid,
                        None,
                        HarnessAction::InBandResult {
                            call: o.tool_call.clone(),
                            ok,
                            content: result.content,
                            truncated: result.truncated,
                        },
                    );
                    self.pump(sid, None);
                }
            }
            // Row 18: on any connection, in any epoch.
            OpState::OutcomeUnknown { .. } => {
                self.commit(
                    vec![Record::OpReconciled {
                        op,
                        session: sid,
                        ok,
                        result,
                    }],
                    now,
                )?;
                self.next_query.remove(&op);
            }
            // Row 20.
            OpState::Completed | OpState::Failed => {
                if o.result != Some(result.digest) {
                    let r = self.provider_violation(name, "result contradicts the recorded one");
                    if !r.is_empty() {
                        self.commit(r, now)?;
                    }
                }
            }
            // Row 20a: nothing was sent to it.
            OpState::Denied { .. }
            | OpState::Cancelled { .. }
            | OpState::Proposed
            | OpState::AwaitingApproval
            | OpState::Interrupted => {
                let r = self.provider_violation(name, "result for an operation never sent");
                if !r.is_empty() {
                    self.commit(r, now)?;
                }
            }
            // Row 27.
            OpState::UnknownAcknowledged => self.diagnose(Diagnostic {
                stage: "row_27",
                code: "late_result",
                session: Some(sid),
                detail: op.to_string(),
            }),
        }
        Ok(())
    }

    /// Row 28.
    fn query_answer(
        &mut self,
        name: &ProviderName,
        op: OpId,
        answer: QueryAnswer,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(o) = self.state.ops.get(&op).cloned() else {
            return Ok(());
        };
        let unknown = matches!(o.state, OpState::OutcomeUnknown { .. }) && o.kind == OpKind::K;
        if !unknown
            || o.provider.as_ref() != Some(name)
            || o.queries >= self.cfg.reserve.query_answers
        {
            // While still dispatching, the deadline decides (rows 12 and 13);
            // beyond the configured number, counted.
            self.diagnose(Diagnostic {
                stage: "row_28",
                code: "query_answer_counted",
                session: Some(o.session),
                detail: op.to_string(),
            });
            return Ok(());
        }
        self.commit(
            vec![Record::OpQueryAnswer {
                op,
                session: o.session,
                answer,
            }],
            now,
        )?;
        if answer == QueryAnswer::StillRunning {
            self.next_query.insert(op, now + self.cfg.query_interval_ms);
        } else {
            self.next_query.remove(&op);
        }
        Ok(())
    }

    /// Send `provider.query`. It starts no effect, so it is not held by the
    /// session's gate (interim, see r20 question: the gate of a stopped
    /// session is closed, and rows 18 and 28 still need the answer). Never
    /// waits: a full destination drops it, and a reconnect asks again.
    fn query(&mut self, name: &ProviderName, sid: SessionId, op: OpId) {
        let action = Outbound::Provider(ProviderAction::Query { op });
        if self
            .transport
            .try_send(sid, &Dest::Provider(name.clone()), &action)
            == Delivery::Full
        {
            self.diagnose(Diagnostic {
                stage: "provider",
                code: "query_dropped",
                session: Some(sid),
                detail: op.to_string(),
            });
        }
    }

    /// Row 13's action: tell the harness, if still attached, that the outcome
    /// is unknown and not to retry.
    fn tell_unknown(&mut self, sid: SessionId, op: OpId) {
        if let Some(g) = self.gates.get_mut(&sid) {
            g.finished(op);
        }
        let Some(o) = self.state.ops.get(&op).cloned() else {
            return;
        };
        if self.state.sessions[&sid].instance == o.instance && self.inband_open.remove(&op) {
            self.push_harness(
                sid,
                None,
                HarnessAction::InBandUnknown { call: o.tool_call },
            );
            self.pump(sid, None);
        }
    }

    /// The session's relay failed: row S4, with row 30 for each native
    /// operation that was sent (and rows 10, 14 and 29 for the rest).
    pub fn relay_failed(&mut self, session: SessionId, now: u64) -> Result<(), Refusal> {
        self.live()?;
        if self
            .state
            .sessions
            .get(&session)
            .is_none_or(|s| s.state != SessionState::Open)
        {
            return Ok(());
        }
        self.stop_session(session, StopCause::RelayFailed, Vec::new(), now)
    }

    // ---- The clock ---------------------------------------------------------

    /// Rows 9, 13, 23, 29 (a K deadline while queued), T6 and 28's re-ask.
    pub(super) fn tick_operations(&mut self, now: u64) -> Result<(), Refusal> {
        // Row 9.
        let expired: Vec<(SessionId, OpId)> = self
            .state
            .ops
            .values()
            .filter(|o| o.state == OpState::AwaitingApproval)
            .filter(|o| o.approval.is_some_and(|(_, e)| now >= e))
            .map(|o| (o.session, o.id))
            .collect();
        for (sid, op) in expired {
            self.commit(
                vec![Record::OpDenied {
                    op,
                    session: sid,
                    reason: DenyReason::Expired,
                    rule: None,
                }],
                now,
            )?;
            self.deny_waiters(op, DenyCode::Expired);
            self.pump(sid, None);
        }
        // Rows 13 and 29: a K deadline.
        let late: Vec<(SessionId, OpId)> = self
            .state
            .ops
            .values()
            .filter(|o| o.state == OpState::Dispatching && o.kind == OpKind::K)
            .filter(|o| o.deadline.is_some_and(|d| now >= d))
            .map(|o| (o.session, o.id))
            .collect();
        for (sid, op) in late {
            if self.queued_only(op, sid) {
                let (records, gone) = self.gone(&[op], CancelCause::Deadline);
                self.commit(records, now)?;
                self.after_gone(sid, gone, None);
            } else {
                self.commit(
                    vec![Record::OpOutcomeUnknown {
                        op,
                        session: sid,
                        reason: UnknownReason::Timeout,
                        local: false,
                    }],
                    now,
                )?;
                self.tell_unknown(sid, op);
            }
        }
        // Row 23: the native deadline, whose clock stops while any operation
        // of the session awaits approval; a sub-agent start has none.
        let mut over: BTreeSet<(SessionId, TurnId)> = BTreeSet::new();
        for o in self.state.ops.values() {
            if o.kind != OpKind::N
                || o.state != OpState::Dispatching
                || !self.has_left(o.id, o.session)
                || self
                    .cfg
                    .tools
                    .get(&o.tool)
                    .is_some_and(|t| t.subagent_start)
            {
                continue;
            }
            let Some(at) = o.dispatched_at else { continue };
            let s = &self.state.sessions[&o.session];
            let paused = s.paused(now).saturating_sub(o.paused_at_dispatch);
            let ran = now.saturating_sub(at).saturating_sub(paused);
            let running = self
                .state
                .turns
                .get(&o.turn)
                .is_some_and(|t| t.state == TurnState::Running);
            if running && ran >= self.cfg.native_deadline_ms {
                over.insert((o.session, o.turn));
            }
        }
        for (sid, turn) in over {
            let (records, gone) = self.cancel_records(sid, turn, TurnCancelCause::OpDeadline, now);
            self.commit(records, now)?;
            self.after_gone(sid, gone, Some(turn));
        }
        // Row T6: the cancel deadline.
        let stuck: Vec<(SessionId, TurnId, TurnCancelCause)> = self
            .state
            .turns
            .values()
            .filter_map(|t| match t.state {
                TurnState::Cancelling { cause, deadline } if now >= deadline => {
                    Some((t.session, t.id, cause))
                }
                _ => None,
            })
            .collect();
        for (sid, turn, cause) in stuck {
            let ended = Record::TurnEnded {
                session: sid,
                turn,
                reason: if cause == TurnCancelCause::Limit {
                    TurnEndReason::Limit
                } else {
                    TurnEndReason::Cancelled
                },
            };
            // Row 16a for native operations with no result, then row S4.
            self.stop_with(
                sid,
                StopCause::CancelDeadline,
                vec![ended],
                BTreeMap::new(),
                true,
                now,
            )?;
        }
        // Row 28: ask again after `still_running`.
        let due: Vec<OpId> = self
            .next_query
            .iter()
            .filter(|(_, at)| now >= **at)
            .map(|(op, _)| *op)
            .collect();
        for op in due {
            self.next_query.remove(&op);
            if let Some(o) = self.state.ops.get(&op).cloned()
                && let Some(p) = o.provider.clone()
                && self.connected.contains_key(&p)
                && o.queries < self.cfg.reserve.query_answers
            {
                self.query(&p, o.session, op);
            }
        }
        Ok(())
    }
}
