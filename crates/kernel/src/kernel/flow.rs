//! The operation rows (section 3.2), the turn rows this slice needs (T1 to
//! T8), the send gate's use (section 3.9) and the generic stop (rows S3 and
//! S4 with rows 10, 14, 22, 24, 26, 29, 30 and T7).
//!
//! Every row: guard, records, one durable step, then actions through the
//! gate. Each rule cites its row.

use std::collections::{BTreeMap, BTreeSet};

mod turns;

use mitzo_journal::Storage;

use super::{Diagnostic, Kernel, bounded};
use crate::admission::{Answer, Caller, Command, Refusal};
use crate::ids::{InstanceNo, ProviderName, SessionId, ToolName, TurnId};
use crate::op::{
    ApprovalId, BoundedResult, CancelCause, ConnectionId, DenyReason, OpId, OpKind, OpState,
    Origin, QueryAnswer, ReportKind, TurnCancelCause, TurnEndReason, TurnState, UnknownReason,
};
use crate::policy::{Decision, PolicyView, ToolSpec};
use crate::ports::{
    Capabilities, Delivery, DenyCode, Dest, HarnessAction, HarnessEvent, Outbound, Oversize,
    ProviderAction, ProviderMsg,
};
use crate::record::{
    Digest, Opener, PendingSeed, Receipt, Record, SessionConfig, Setter, StartKind, StopCause,
};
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

/// What becomes of a session's current turn in a stop's step (row T7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnEnd {
    /// Row T7 ends it, if there is one.
    Open,
    /// The step has already ended it (rows T5 and T6).
    AlreadyEnded,
    /// Row T4 cancels it in this same step (cause `interrupt_cannot_stop`);
    /// it ends with the reason of that cancel.
    CancelledHere(TurnCancelCause),
}

/// The harness seam's form of an input's origin (rule `ORIGIN`).
fn harness_origin(origin: &Origin) -> mitzo_harness::Origin {
    match origin {
        Origin::Owner => mitzo_harness::Origin::Owner,
        Origin::Agent { session } => mitzo_harness::Origin::Agent(session.to_string()),
        Origin::Service { name } => mitzo_harness::Origin::Service(name.to_string()),
    }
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

    pub(super) fn gate_open(&self, sid: SessionId) -> bool {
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
        let steers = gate.take_left_steers();
        for op in left {
            if let Some(p) = self.state.ops.get(&op).and_then(|o| o.provider.clone())
                && let Some(c) = self.connected.get(&p)
            {
                self.sent_on.insert(op, *c);
            }
        }
        // Row T9: a steer that left the gate is recorded written.
        if !steers.is_empty() {
            self.steers_written(sid, steers);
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
            // No harness waits for a write. Its relay is told through a
            // destination of its own, which comes with the release (row W2).
            OpKind::R => {}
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
            .filter(|o| o.turn == Some(turn))
            .map(|o| o.id)
            .collect()
    }

    // ---- Rows S3 and S4, with every operation and turn row they carry ----

    /// The records of a stop, after `pre`: row 10 for proposals and pending
    /// approvals; row 29 for queued dispatches (cause `gate_closed`); for a
    /// native operation that was sent, rows 16a, 22, 24, 26 or 30 by cause;
    /// row 14 for K invokes that had left (no record); row T7 for the turn;
    /// then `session.stopping`.
    fn stop_records(
        &self,
        sid: SessionId,
        cause: StopCause,
        overrides: &BTreeMap<OpId, Record>,
        turn: TurnEnd,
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
                // Row 29: `gate_closed` whenever the gate closed, whatever
                // closed it (section 13.7).
                OpState::Dispatching if self.queued_only(o.id, sid) => {
                    records.push(Record::OpCancelled {
                        op: o.id,
                        session: sid,
                        reason: CancelCause::GateClosed,
                        not_sent: true,
                    })
                }
                OpState::Dispatching if o.kind == OpKind::N => {
                    let reason = match cause {
                        // Row 24.
                        StopCause::Revoked | StopCause::GrantExpired => UnknownReason::Revoked,
                        // Row 22.
                        StopCause::HarnessLost => UnknownReason::HarnessLost,
                        // Rows 17 and 26.
                        StopCause::ProtocolViolation => UnknownReason::ProtocolViolation,
                        // Row 16a.
                        StopCause::CancelDeadline => UnknownReason::NoResult,
                        // Row 30: the relay failed, or (revision 20) a cancel
                        // stopped the instance because its interrupt cannot
                        // stop a running tool.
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
        let current = self.state.sessions.get(&sid).and_then(|s| s.turn);
        if let (Some(turn_id), false) = (current, turn == TurnEnd::AlreadyEnded)
            && let Some(t) = self.state.turns.get(&turn_id)
        {
            // Row T7. A turn already cancelling, or cancelled in this same
            // step by row T4 (cause `interrupt_cannot_stop`), ends with the
            // reason of its cancel.
            let cancelled = match (t.state, turn) {
                (TurnState::Cancelling { cause, .. }, _) => Some(cause),
                (_, TurnEnd::CancelledHere(cause)) => Some(cause),
                _ => None,
            };
            let reason = match cancelled {
                Some(cause) => cause.end_reason(),
                None => match cause {
                    StopCause::Revoked
                    | StopCause::GrantExpired
                    | StopCause::Close
                    | StopCause::Restart => TurnEndReason::Cancelled,
                    _ => TurnEndReason::Failed,
                },
            };
            records.push(Record::TurnEnded {
                session: sid,
                turn: turn_id,
                reason,
            });
        }
        // Row S4: every steer with no outcome gets one in the same step.
        records.extend(self.stop_steer_records(sid, cause));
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
        self.stop_with(sid, cause, pre, BTreeMap::new(), TurnEnd::Open, now)
    }

    fn stop_with(
        &mut self,
        sid: SessionId,
        cause: StopCause,
        mut pre: Vec<Record>,
        overrides: BTreeMap<OpId, Record>,
        turn: TurnEnd,
        now: u64,
    ) -> Result<(), Refusal> {
        pre.extend(self.stop_records(sid, cause, &overrides, turn));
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
        let steers: Vec<TurnId> = self
            .state
            .steers
            .values()
            .filter(|st| st.session == sid)
            .map(|st| st.id)
            .collect();
        for st in steers {
            self.steer_queued.remove(&st);
        }
        self.last_started.remove(&sid);
        self.started_inputs.retain(|_, s| *s != sid);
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

    // ---- Row T4 ----------------------------------------------------------

    /// The session's manifest's capabilities.
    fn capabilities(&self, sid: SessionId) -> Capabilities {
        self.manifest_of(sid)
            .map(|m| m.capabilities())
            .unwrap_or_default()
    }

    /// Row T4: cancel a running turn in one step after `pre`.
    ///
    /// Revision 20: where the manifest declares `interrupt_stops_tools` off
    /// and a native operation of the turn has left the gate with no result,
    /// no interrupt is sent. The same step writes `turn.cancelling` with
    /// `session.stopping {interrupt_cannot_stop}` (row S4): rows 10 and 29
    /// for what was not sent, row 30 for the operation in flight, and the
    /// turn's end by row T7, with the reason of its cancel.
    fn cancel_turn(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        cause: TurnCancelCause,
        pre: Vec<Record>,
        now: u64,
    ) -> Result<(), Refusal> {
        let cancelling = Record::TurnCancelling {
            session: sid,
            turn,
            cause,
            deadline: now + self.cfg.cancel_deadline_ms,
        };
        let in_flight = self.state.ops.values().any(|o| {
            o.turn == Some(turn)
                && o.kind == OpKind::N
                && o.state == OpState::Dispatching
                && self.has_left(o.id, sid)
        });
        if in_flight && !self.capabilities(sid).interrupt_stops_tools {
            let mut records = pre;
            records.push(cancelling);
            return self.stop_with(
                sid,
                StopCause::InterruptCannotStop,
                records,
                BTreeMap::new(),
                TurnEnd::CancelledHere(cause),
                now,
            );
        }
        let (gone_records, gone) = self.gone(&self.turn_ops(turn), CancelCause::TurnCancelled);
        // Row T9: a steer still queued is taken back in the cancel's step.
        let (undelivered, taken_back) = self.undelivered_steers(turn);
        let mut records = pre;
        records.push(cancelling);
        records.extend(gone_records);
        records.extend(undelivered);
        self.commit(records, now)?;
        self.take_back_steers(sid, &taken_back);
        self.after_gone(sid, gone, Some(turn));
        Ok(())
    }

    // ---- Close, restart and revoke of an open session --------------------

    /// `extra` holds a restart's own records (its pending configuration and
    /// any seed's text), written after the receipt.
    pub(super) fn control(
        &mut self,
        cmd: &Command,
        receipt: Record,
        extra: Vec<Record>,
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
                let (mut pre, cause, tcause) = if matches!(cmd, Command::Close { .. }) {
                    (
                        vec![receipt, Record::CloseRequested { session: sid }],
                        StopCause::Close,
                        TurnCancelCause::Close,
                    )
                } else {
                    let mut pre = vec![receipt];
                    pre.extend(extra);
                    (pre, StopCause::Restart, TurnCancelCause::Restart)
                };
                match turn {
                    // Rows 25 and T4: cancel the turn; row S4 when it ends.
                    Some((t, TurnState::Running)) => self.cancel_turn(sid, t, tcause, pre, now)?,
                    // Recorded; it waits for the cancelling turn (rows T5, T6).
                    Some((_, TurnState::Cancelling { .. })) => {
                        self.commit(pre, now)?;
                    }
                    _ => {
                        let pre = std::mem::take(&mut pre);
                        self.stop_session(sid, cause, pre, now)?
                    }
                }
            }
            _ => return Err(Refusal::Invalid),
        }
        Ok(answer)
    }

    /// The command table's restart line (rule `CMD-restart`, revision 20),
    /// with the pending launch configuration (rule `START-kind`) and the one
    /// restart a service may send (decision D2).
    pub(super) fn restart(
        &mut self,
        caller: &Caller,
        cmd: &Command,
        receipt: Record,
        now: u64,
    ) -> Result<Answer, Refusal> {
        let Command::Restart {
            session: sid,
            start,
            seed,
            account,
            ..
        } = cmd
        else {
            return Err(Refusal::Invalid);
        };
        let sid = *sid;
        let Some(s) = self.state.sessions.get(&sid).cloned() else {
            return Err(Refusal::Invalid);
        };
        let close_requested = s.close_requested;
        let setter = match caller {
            Caller::Service(name) => Setter::Service { name: name.clone() },
            _ => Setter::Owner,
        };
        // Step 7: the state's own code first.
        match s.state {
            SessionState::Opening => return Err(Refusal::Busy),
            SessionState::Unavailable(_) => return Err(Refusal::Unavailable),
            SessionState::Closed | SessionState::Abandoned => return Err(Refusal::Closed),
            SessionState::Open | SessionState::Stopping | SessionState::Quiesced => {}
        }
        // The code table: `closed` when a close has been requested; the
        // session will close, so nothing may be set for a next launch.
        if close_requested {
            return Err(Refusal::Closed);
        }
        if let Setter::Service { .. } = setter {
            // Decision D2: a service never cancels anyone's turn.
            if s.turn.is_some() {
                return Err(Refusal::Busy);
            }
            // It never replaces what the owner has pending.
            let owner_kind = matches!(&s.pending.start, Some((_, Setter::Owner)));
            let owner_seed = matches!(
                &s.pending.seed,
                Some(PendingSeed {
                    supplier: Setter::Owner,
                    ..
                })
            );
            if owner_kind || owner_seed {
                return Err(Refusal::Forbidden);
            }
        }
        let stop_only = cmd.is_stop_only_restart();
        if stop_only {
            return match s.state {
                // As a close, without the close.
                SessionState::Open if s.restart_requested => Ok(Answer::NoEffect),
                SessionState::Open => {
                    let pending = Record::RestartRequested {
                        session: sid,
                        pending: s.pending.clone(),
                    };
                    self.control(cmd, receipt, vec![pending], now)
                }
                // It is stopping, or has stopped.
                _ => Ok(Answer::NoEffect),
            };
        }
        // A restart that sets something: the patch (rule `START-kind`).
        let mut pending = s.pending.clone();
        if let Some(kind) = start {
            pending.start = Some((*kind, setter.clone()));
            // Setting the start kind to `resume` clears the seed.
            if *kind == StartKind::Resume {
                pending.seed = None;
            }
        }
        let mut seed_record = None;
        if let Some(text) = seed {
            let digest = Digest::of(text.as_bytes());
            pending.seed = Some(PendingSeed {
                digest,
                supplier: setter.clone(),
            });
            // Stored once, as content of this command's step.
            if !s.seeds.contains_key(&digest) {
                seed_record = Some(Record::ContentSeed {
                    session: sid,
                    digest,
                    text: text.clone(),
                });
            }
        }
        if let Some(label) = account {
            pending.account = Some(label.clone());
        }
        // Interim, see r21 question: a seed pending under a named `resume`
        // would be a `resume` converted to `fresh` by implication, which no
        // command may do; the patch is refused as not fitting.
        if matches!(&pending.start, Some((StartKind::Resume, _))) && pending.seed.is_some() {
            return Err(Refusal::Invalid);
        }
        let manifest = self.cfg.manifests.get(&s.harness).cloned();
        // An account the restart names: the open's codes (revision 20).
        if let Some(label) = account {
            let Some(m) = &manifest else {
                return Err(Refusal::HarnessNotAdmitted);
            };
            self.check_account(m, label, &s.model, now)?;
        }
        // `resume` with a changed account, on the configuration this command
        // would leave, unless the manifest declares it (rule `START-kind`).
        let changed = pending.account.as_ref().is_some_and(|a| *a != s.account);
        let resume = matches!(&pending.start, Some((StartKind::Resume, _)));
        let across = manifest
            .as_ref()
            .is_some_and(|m| m.capabilities().resume_across_accounts);
        if changed && resume && !across {
            return Err(Refusal::Unsupported);
        }
        // Step 9: a seed is bounded as row S8 will count it: its
        // `content.seed` record's charged size, with room left for the
        // smallest prompt, so a seed accepted here never makes every later
        // submit refuse `limit` (sections 3.10 and 3.12).
        if let Some(text) = seed {
            let seed_charge = self.cfg.reserve.charge(&Record::ContentSeed {
                session: sid,
                digest: Digest::of(text.as_bytes()),
                text: text.clone(),
            });
            if seed_charge + self.input_charge(sid, "") > self.cfg.reserve.content_limit {
                return Err(Refusal::Limit);
            }
        }
        let mut extra = Vec::new();
        extra.extend(seed_record);
        extra.push(Record::RestartRequested {
            session: sid,
            pending,
        });
        match s.state {
            // It stops the instance too, as a close without the close.
            SessionState::Open => self.control(cmd, receipt, extra, now),
            // Recorded, with its receipt, for the next launch; never
            // `no_effect`.
            _ => {
                let answer = Answer::Admitted(match &receipt {
                    Record::CommandAdmitted { receipt, .. } => receipt.clone(),
                    _ => unreachable!("a command's step starts with its receipt"),
                });
                let mut records = vec![receipt];
                records.extend(extra);
                self.commit(records, now)?;
                Ok(answer)
            }
        }
    }

    // ---- Turn and operation commands -------------------------------------

    pub(super) fn turn_or_op_command(
        &mut self,
        caller: &Caller,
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
                session,
                prompt,
                start,
                seed,
                operation,
                ..
            } => self.submit_turn(
                caller,
                *session,
                prompt,
                *start,
                seed.as_deref(),
                *operation,
                receipt,
                now,
            )?,
            Command::SteerTurn {
                session,
                turn,
                text,
                operation,
                ..
            } => self.steer(caller, *session, *turn, text, *operation, receipt, now)?,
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
                // Row 19, in every session state; `no_effect` for an
                // operation that is not `outcome_unknown` (revision 20,
                // kernel core Q27).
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

    /// Rule `ORIGIN`: set from the authenticated caller, never the payload.
    /// `target` is the session the input is for.
    pub(super) fn origin(
        &self,
        caller: &Caller,
        target: SessionId,
        operation: Option<OpId>,
    ) -> Result<Origin, Refusal> {
        match (caller, operation) {
            (Caller::Owner, _) => Ok(Origin::Owner),
            // Step 3 has checked that a service may reach `target`
            // (`provider_may_reach`).
            (Caller::Service(name), _) => Ok(Origin::Service { name: name.clone() }),
            // Section 3.5, "How `agent:<session>` is set": a provider names
            // the operation it is serving; it must have been dispatched to
            // that provider, in flight or completed ("a completed operation
            // is enough"), and the origin is that operation's session. An
            // operation of another generation is not in this log's state.
            // Interim, see r21 question: the note names no code for an
            // operation that does not check; it is refused `forbidden`.
            (Caller::Provider(name), Some(op)) => {
                let o = self
                    .state
                    .ops
                    .get(&op)
                    .filter(|o| {
                        o.provider.as_ref() == Some(name)
                            && matches!(o.state, OpState::Dispatching | OpState::Completed)
                    })
                    .ok_or(Refusal::Forbidden)?;
                // Step 3 has checked that the provider may reach `target`; a
                // second look here keeps the origin from ever naming a
                // session's input it may not give.
                debug_assert!(self.provider_may_reach(name, target));
                Ok(Origin::Agent { session: o.session })
            }
            // Rule `ROLE-send`: a provider's input names the operation it
            // serves; with none it has no origin of its own, and is refused
            // `forbidden`. A process that also holds a service's credential
            // submits on that connection, as the service.
            (Caller::Provider(_), None) => Err(Refusal::Forbidden),
            (Caller::Unauthenticated, _) => Err(Refusal::Unauthenticated),
        }
    }

    /// Which sessions a configured name's input may go to, as a provider or
    /// as a service, checked at step 3 (section 3.6). Revision 21 (section
    /// 3.5, "Where such input may go"; decision E1): only a session where
    /// that name holds `deliver`, from the opened-child case or the owner's
    /// grant. Any other target is `forbidden` at step 3, whether or not it
    /// exists: a session that does not exist gives no power.
    pub(super) fn provider_may_reach(&self, name: &ProviderName, target: SessionId) -> bool {
        self.state
            .power(target, name, crate::serve::Power::Deliver)
            .is_some()
    }

    /// Section 2, "Turn ID" (rule `INPUT-ID`, revision 20): 128 bits from
    /// the injected random source, drawn at admission once the input's
    /// content is fixed, in the frame's format: 32 lower-case hex digits of
    /// the 16 bytes in order (`mitzo_harness::frame`). A value is drawn
    /// again if the session has ever recorded it, or if it occurs in any part
    /// of the input, as `mitzo_harness::frame::id_occurs` decides, the same
    /// check the renderer makes, so the two cannot drift. The draws are
    /// bounded; if no usable value is drawn, or the source fails, the command
    /// is refused `identifier_unavailable` before anything is written
    /// (`frame::FrameError::NoFreshId`). The value is recorded in
    /// `turn.started`, so replay reads it and never draws it again.
    ///
    /// `frame::draw_id` is not used directly: its source cannot fail and it
    /// cannot see the session's earlier identifiers, both of which the rule
    /// needs. Its content check, `id_occurs`, is.
    fn draw_id(
        &mut self,
        sid: SessionId,
        parts: &[mitzo_harness::InputPart],
    ) -> Result<TurnId, Refusal> {
        let used = self
            .state
            .sessions
            .get(&sid)
            .map(|s| s.used_ids.clone())
            .unwrap_or_default();
        for _ in 0..self.cfg.max_id_draws {
            let Ok(bytes) = self.random.draw() else {
                break;
            };
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let Ok(id) = mitzo_harness::InputId::new(hex) else {
                break;
            };
            let turn = TurnId(u128::from_be_bytes(bytes));
            if used.contains(&turn) || mitzo_harness::frame::id_occurs(&id, parts).is_some() {
                continue;
            }
            debug_assert_eq!(turn.hex(), id.as_str());
            return Ok(turn);
        }
        Err(Refusal::IdentifierUnavailable)
    }

    /// Rows T4 and T8. Returns whether anything was written.
    fn cancel(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        receipt: Record,
        now: u64,
    ) -> Result<bool, Refusal> {
        let state = self
            .state
            .sessions
            .get(&sid)
            .and_then(|s| s.turn)
            .filter(|t| *t == turn)
            .and_then(|t| self.state.turns.get(&t))
            .map(|t| t.state);
        // Row T4a.
        if state == Some(TurnState::Waiting) {
            self.cancel_waiting(sid, turn, receipt, now)?;
            return Ok(true);
        }
        if state != Some(TurnState::Running) {
            // Row T8: computed from state, nothing written.
            return Ok(false);
        }
        self.cancel_turn(sid, turn, TurnCancelCause::Owner, vec![receipt], now)?;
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
        let Some(o) = self
            .state
            .ops
            .get(&op)
            .filter(|o| o.session == sid)
            .cloned()
        else {
            return Err(Refusal::Invalid);
        };
        // Row 11: any other state, another approval ID, or after the expiry.
        // Revision 20 (kernel core Q12): a `stale` refusal, nothing written.
        // Rule `CLOCK-first` has already applied a due expiry (row 9).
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
            // Row 6, and section 5's release in the same durable step: an
            // approval that showed at-risk operations releases every one up
            // to the position it was raised at.
            Ok(()) => {
                let dispatching = self.dispatch_record(op, Some(approval), now);
                let mut records = vec![receipt, dispatching];
                let held = !o.shown.is_empty() || o.more > 0;
                if let (true, Some(up_to)) = (held, o.approval_at) {
                    records.push(Record::RecoveryReleased {
                        session: sid,
                        op,
                        up_to,
                    });
                }
                self.commit(records, now)?;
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
        // A write belongs to no turn, so it always fails here: nothing can
        // dispatch one until check one (section 4.7.3) is built with the
        // release (row W2).
        let turn_running = o
            .turn
            .and_then(|t| self.state.turns.get(&t))
            .is_some_and(|t| t.state == TurnState::Running);
        let grant_ok = !s.revoked && s.grant_expiry.is_none_or(|e| now < e);
        let spec = self.tool_spec(o.session, &o.tool);
        // Section 2: policy, under the current policy revision, does not
        // deny it. A mode or override change is in force here (rows 6, 7).
        let policy_ok = spec
            .as_ref()
            .is_some_and(|spec| !self.policy_decide(o, spec, s).is_deny());
        let others_ok = s.state == SessionState::Open
            && self.gate_open(o.session)
            && o.instance == s.instance
            && turn_running
            && grant_ok
            && policy_ok;
        let provider_ok = match o.kind {
            OpKind::N | OpKind::R => true,
            OpKind::K => spec
                .as_ref()
                .and_then(ToolSpec::provider)
                .is_some_and(|p| self.connected.contains_key(p)),
        };
        match (others_ok, provider_ok) {
            (true, true) => Ok(()),
            // Row 5: when the only failure is the provider.
            (true, false) => Err(DenyReason::ProviderUnavailable),
            _ => Err(DenyReason::StaleAuthority),
        }
    }

    /// Section 3.11, under the session's current mode and grant.
    fn policy_decide(&self, o: &Operation, spec: &ToolSpec, s: &crate::state::Session) -> Decision {
        let write_roots = s.write_roots_in_force();
        crate::policy::decide(&PolicyView {
            mode: s.mode,
            overrides: &s.overrides,
            write_roots: &write_roots,
            tool: &o.tool,
            spec,
            args: &o.args,
        })
    }

    /// Section 5: an operation's at-risk position, if it is at risk: the
    /// position of the newest record that put it at risk or changed why.
    /// Only effectful operations are at risk; a sub-agent start is not
    /// effectful for the hold.
    pub(crate) fn at_risk(&self, o: &Operation) -> Option<crate::ids::Position> {
        // Classified by the manifest in force at its proposal, as recorded;
        // failing that by the session's manifest; and an operation that
        // cannot be classified counts as held (CEN-8B63E8F25210).
        let held = o
            .held
            .or_else(|| self.tool_spec(o.session, &o.tool).map(|t| t.held()))
            .unwrap_or(true);
        if !held {
            return None;
        }
        // Revision 21, R24: a failure recorded `not_applied` rests on the
        // provider's durable no-apply record (rows 12 and 18): nothing ran
        // and nothing will, so it is never at risk, under any of the cases.
        if o.not_applied {
            return None;
        }
        let turn = o.turn.and_then(|t| self.state.turns.get(&t));
        let ended = turn.and_then(|t| match t.state {
            TurnState::Ended { reason } => t.ended_at.map(|at| (reason, at)),
            _ => None,
        });
        // Its turn ended in any way but `completed`, and when.
        let not_completed = ended
            .filter(|(reason, _)| *reason != TurnEndReason::Completed)
            .map(|(_, at)| at);
        match o.state {
            // Case (a).
            OpState::Interrupted
            | OpState::OutcomeUnknown { .. }
            | OpState::UnknownAcknowledged => Some(o.changed_at),
            // Case (c): still at its provider, or still running, after its
            // turn ended, however it ended. Its at-risk position is the end
            // of its turn.
            OpState::Dispatching => ended.map(|(_, at)| at),
            OpState::Completed | OpState::Failed => {
                // Case (b): failed, and its turn ended in any way but
                // `completed`.
                let b = (o.state == OpState::Failed)
                    .then_some(not_completed)
                    .flatten()
                    .map(|at| at.max(o.changed_at));
                // Case (d): a Mitzo tool's result recorded and never
                // delivered: reconciled late (row 18), or recorded only (row
                // 12). Interim, see r21 question: one returned to a turn that
                // then ended in any way but `completed` may have been taken
                // back at the gate, which the log cannot tell, so it counts
                // as never delivered from that end.
                let d = if o.kind != OpKind::K {
                    None
                } else if o.reconciled || !o.returned {
                    Some(o.changed_at)
                } else {
                    not_completed.map(|at| at.max(o.changed_at))
                };
                b.max(d)
            }
            _ => None,
        }
    }

    /// Section 5: the session's at-risk operations that no release covers,
    /// in order. The hold is computed from operation states and has no
    /// record of its own, so it is always current and needs no recovery
    /// step; a late result moves an operation's at-risk position past an
    /// earlier release and opens the hold again.
    pub fn uncovered(&self, sid: SessionId) -> Vec<OpId> {
        let released = self.state.sessions.get(&sid).and_then(|s| s.released_up_to);
        self.state
            .session_ops(sid)
            .filter(|o| {
                self.at_risk(o)
                    .is_some_and(|at| released.is_none_or(|up_to| at > up_to))
            })
            .map(|o| o.id)
            .collect()
    }

    /// Row 3a: the recovery hold, as it applies to a proposal of `spec`:
    /// every effectful proposal is asked while the session has a hold, with
    /// the at-risk operations not yet covered. Read-only operations and a
    /// sub-agent start are not held.
    fn recovery_hold(&self, sid: SessionId, spec: &ToolSpec) -> Option<Vec<OpId>> {
        if !spec.held() {
            return None;
        }
        let shown = self.uncovered(sid);
        (!shown.is_empty()).then_some(shown)
    }

    /// Rows 3 and 3a: the approval's record, showing the newest uncovered
    /// at-risk operations that fit the record bound and counting the rest
    /// (CEN-E6B67A39F6BF). The release its approval writes covers every
    /// at-risk operation up to the position it is raised at, shown or not
    /// (section 5: one number, however many it covers).
    fn awaiting_record(
        &self,
        op: OpId,
        session: SessionId,
        approval: ApprovalId,
        expiry: u64,
        uncovered: Vec<OpId>,
    ) -> Record {
        let build = |shown: Vec<OpId>, more: u64| Record::OpAwaitingApproval {
            op,
            session,
            approval,
            expiry,
            shown,
            more,
        };
        let total = uncovered.len();
        let mut shown: Vec<OpId> = Vec::new();
        // Newest first, while the record, with the count of the rest at
        // its widest, stays within the bound.
        for id in uncovered.iter().rev() {
            let mut next = shown.clone();
            next.insert(0, *id);
            if build(next.clone(), u64::MAX).encoded_len() > self.cfg.reserve.record_bound {
                break;
            }
            shown = next;
        }
        let more = (total - shown.len()) as u64;
        build(shown, more)
    }

    fn dispatch_record(&self, op: OpId, approval: Option<ApprovalId>, now: u64) -> Record {
        let o = &self.state.ops[&op];
        let s = &self.state.sessions[&o.session];
        let provider = match o.kind {
            OpKind::K => self
                .tool_spec(o.session, &o.tool)
                .and_then(|t| t.provider().cloned()),
            OpKind::N | OpKind::R => None,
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
            // `revalidate` refuses every write, so none is dispatched.
            OpKind::R => self.diagnose(Diagnostic {
                stage: "dispatch",
                code: "write_has_no_release",
                session: Some(o.session),
                detail: op.to_string(),
            }),
        }
    }

    /// The session's running turn, if it has one.
    pub(super) fn running_turn(&self, sid: SessionId) -> Option<TurnId> {
        self.state.sessions.get(&sid)?.turn.filter(|t| {
            self.state
                .turns
                .get(t)
                .is_some_and(|t| t.state == TurnState::Running)
        })
    }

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
            // Row 12: a turn's end closes the in-band calls of its
            // operations; a result that arrives later is recorded only, not
            // returned (CEN-135CAE813C8B), and section 5's case (d) holds it.
            if let Record::TurnEnded { turn, .. } = r {
                let ended: Vec<OpId> = self
                    .inband_open
                    .iter()
                    .copied()
                    .filter(|op| {
                        self.state
                            .ops
                            .get(op)
                            .is_some_and(|o| o.turn == Some(*turn))
                    })
                    .collect();
                for op in ended {
                    self.inband_open.remove(&op);
                }
            }
            // Row T10a's memory of started inputs: a turn that ended, or a
            // steer that has its outcome, is not checked again.
            match r {
                Record::TurnEnded { turn: id, .. }
                | Record::SteerTaken { steer: id, .. }
                | Record::SteerDiscarded { steer: id, .. }
                | Record::SteerNotDelivered { steer: id, .. }
                | Record::SteerDeliveryUnknown { steer: id, .. } => {
                    self.started_inputs.remove(id);
                }
                _ => {}
            }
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

    /// Row 1a: deny with a stable reason; nothing is recorded; counted.
    fn deny_1a(&mut self, sid: SessionId, report: ReportKind, call: &str, code: DenyCode) {
        self.remember_answered(sid, call, false);
        self.diagnose(Diagnostic {
            stage: "row_1a",
            code: match code {
                DenyCode::NoRunningTurn => "no_running_turn",
                DenyCode::StaleInstance => "stale_instance",
                DenyCode::UnknownTool => "unknown_tool",
                DenyCode::TooLarge { .. } => "too_large",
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
        let Some(turn) = self.running_turn(sid) else {
            self.deny_1a(sid, report, call, DenyCode::NoRunningTurn);
            return Ok(());
        };
        let op = OpId {
            generation: self.log.generation().0,
            n: self.state.next_op,
        };
        let canonical = crate::op::canonical_call(tool, args).to_string();
        let proposed = Record::OpProposed {
            op,
            session: sid,
            instance,
            turn: Some(turn),
            op_kind: spec.kind(),
            tool: tool.clone(),
            tool_call: call.to_owned(),
            args: args.clone(),
            digest: Digest::of(canonical.as_bytes()),
            // Section 3.12: what a client is shown in place of the
            // arguments, encoded as the operation's digest encodes them.
            args_digest: Digest::of(args.to_string().as_bytes()),
            class: spec.effect(),
            policy: s.policy,
            held: Some(spec.held()),
            write: None,
        };
        if let Some(code) = self.too_large(op, spec, args, canonical.len() as u64, &proposed) {
            self.deny_1a(sid, report, call, code);
            return Ok(());
        }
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
        // Row 1a (revision 20): pending approvals are a limit only when
        // policy would ask, or the recovery hold would (row 3a). A deny is
        // never asked.
        let write_roots = s.write_roots_in_force();
        let decision = crate::policy::decide(&PolicyView {
            mode: s.mode,
            overrides: &s.overrides,
            write_roots: &write_roots,
            tool,
            spec,
            args,
        });
        let asks =
            decision.is_ask() || (!decision.is_deny() && self.recovery_hold(sid, spec).is_some());
        if in_flight >= self.cfg.max_in_flight
            || (asks && pending >= self.cfg.max_pending_approvals)
        {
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
        if spec.kind() == OpKind::K {
            self.inband_open.insert(op);
        }
        // Section 3.10 (revision 24): the call counts against its turn's tool
        // limit. One that passes it cancels the turn (row T4, cause
        // `tool_limit`), and row 10 cancels the proposal in that step,
        // before policy decides it.
        if self.tool_check(sid, turn, now)? {
            return Ok(());
        }
        self.decide(op, now)
    }

    /// Row 1a's `too_large` (`LIM-call-size`, revision 24): whether a new
    /// call, whose canonical operation is `size` bytes, is too large to be
    /// recorded as `proposed`. Never asked at replay.
    fn too_large(
        &self,
        op: OpId,
        spec: &ToolSpec,
        args: &serde_json::Value,
        size: u64,
        proposed: &Record,
    ) -> Option<DenyCode> {
        let over =
            |what, size, limit| (size > limit).then_some(DenyCode::TooLarge { what, size, limit });
        let record_bound = self.cfg.reserve.record_bound;
        // The canonical operation: the tool's name and its arguments.
        over(Oversize::Call, size, self.cfg.reserve.call_limit)
            // The rest of the record keeps a control record's bound.
            .or_else(|| {
                let rest = proposed.encoded_len().saturating_sub(size);
                over(Oversize::Record, rest, record_bound)
            })
            // The arguments of a call that opens a session are written again
            // in the child's `session.opening`, a control record.
            .or_else(|| {
                let opening = self.opening_len(op, spec, args)?;
                over(Oversize::Opening, opening, record_bound)
            })
    }

    /// For a tool that opens a session: the size of the `session.opening`
    /// that `args` would make, with the backend's launch parameters at their
    /// largest. `None` for any other tool, and for arguments that are not a
    /// configuration, which match no open (section 3.5, rule 1).
    fn opening_len(&self, op: OpId, spec: &ToolSpec, args: &serde_json::Value) -> Option<u64> {
        if !spec.opens_session() {
            return None;
        }
        let config: SessionConfig = serde_json::from_value(args.clone()).ok()?;
        let launch = self.backend.largest_launch();
        let opening = Record::SessionOpening {
            session: SessionId(u64::MAX),
            instance: InstanceNo(1),
            backend: self.backend.kind().to_owned(),
            manifest: Digest::of(b""),
            launch_digest: launch.digest(),
            launch,
            instructions: config.instructions,
            opener: Some(Opener::Provider {
                name: spec.provider()?.clone(),
                operation: op,
            }),
            config: Some(Box::new(config)),
            launched: None,
            serves: Vec::new(),
            // A provider's open is given no network (see `network_grant`).
            network: None,
        };
        Some(opening.encoded_len())
    }

    /// Rows 2 to 5: policy is evaluated when the proposal is recorded, and
    /// the decision record follows at once.
    fn decide(&mut self, op: OpId, now: u64) -> Result<(), Refusal> {
        let o = self.state.ops[&op].clone();
        let sid = o.session;
        // Row 1 found the tool in the session's manifest in this same call,
        // and a manifest is fixed for its launch. Should it be gone, the
        // operation fails revalidation (row 5) rather than resting in
        // `proposed`.
        let Some(spec) = self.tool_spec(sid, &o.tool) else {
            self.diagnose(Diagnostic {
                stage: "policy",
                code: "tool_not_in_manifest",
                session: Some(sid),
                detail: op.to_string(),
            });
            self.commit(
                vec![Record::OpDenied {
                    op,
                    session: sid,
                    reason: DenyReason::StaleAuthority,
                    rule: None,
                }],
                now,
            )?;
            self.deny_waiters(op, DenyCode::StaleAuthority);
            self.pump(sid, None);
            return Ok(());
        };
        let decision = self.policy_decide(&o, &spec, &self.state.sessions[&sid]);
        let hold = self.recovery_hold(sid, &spec);
        match (decision, hold) {
            // Row 2. Deny wins: no recovery rule changes it (section 5).
            (Decision::Deny { rule }, _) => {
                self.commit(
                    vec![Record::OpDenied {
                        op,
                        session: sid,
                        reason: DenyReason::Policy,
                        rule: Some(rule.to_owned()),
                    }],
                    now,
                )?;
                self.deny_waiters(op, DenyCode::Policy);
            }
            // Rows 3 and 3a: the approval shows the at-risk operations not
            // yet covered.
            (Decision::Ask { .. }, hold) | (Decision::Allow { .. }, hold @ Some(_)) => {
                let record = self.awaiting_record(
                    op,
                    sid,
                    ApprovalId(self.state.next_approval),
                    now + self.approval_expiry_ms(sid, &o.tool),
                    hold.unwrap_or_default(),
                );
                self.commit(vec![record], now)?;
            }
            (Decision::Allow { .. }, None) => match self.revalidate(op, now) {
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
        // Rule `CLOCK-first`.
        self.clock(now)?;
        if matches!(
            event,
            HarnessEvent::Ready | HarnessEvent::HandshakeFailed { .. }
        ) {
            return self.handshake(sid, instance, event, now);
        }
        // A harness instance's messages are accepted only while it is the
        // session's current, attached instance (section 2). Row 1a's
        // `stale_instance` cannot be answered to an instance whose channel
        // is detached; it is counted.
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
            HarnessEvent::Exited => self.stop_session(sid, StopCause::HarnessLost, Vec::new(), now),
            HarnessEvent::Ready | HarnessEvent::HandshakeFailed { .. } => Ok(()),
            e @ (HarnessEvent::InputQueued { .. }
            | HarnessEvent::InputStarted { .. }
            | HarnessEvent::InputCompleted { .. }
            | HarnessEvent::InputCancelled { .. }
            | HarnessEvent::InputRefused { .. }
            | HarnessEvent::TurnAnnounced
            | HarnessEvent::StillQueued { .. }
            | HarnessEvent::Content { .. }) => self.input_event(sid, instance, e, now),
            // Section 3.7: anything unknown or invalid from the harness.
            HarnessEvent::Invalid { detail } => {
                self.harness_violation(sid, instance, &detail, BTreeMap::new(), now)
            }
        }
    }

    /// Row S2 (revision 20): the gate opens on the adapter's whole launch
    /// handshake; a handshake step that fails or is refused is a failed
    /// launch step (row S3), and the gate never opens.
    fn handshake(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
        now: u64,
    ) -> Result<(), Refusal> {
        let opening = self
            .state
            .sessions
            .get(&sid)
            .is_some_and(|s| s.instance == instance && s.state == SessionState::Opening);
        if !opening {
            self.diagnose(Diagnostic {
                stage: "handshake",
                code: "stale_instance",
                session: Some(sid),
                detail: format!("instance {instance}"),
            });
            return Ok(());
        }
        match event {
            // Row S2, with a waiting turn's start (row S8).
            HarnessEvent::Ready => self.start_waiting(sid, instance, now),
            HarnessEvent::HandshakeFailed { detail } => {
                self.diagnose(Diagnostic {
                    stage: "handshake",
                    code: "launch_failed",
                    session: Some(sid),
                    detail: bounded(&detail),
                });
                self.stop_session(sid, StopCause::LaunchFailed, Vec::new(), now)
            }
            _ => Ok(()),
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
            TurnEnd::Open,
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
        let spec = self.tool_spec(sid, tool);
        // Row 1a (revision 20): the first reason that applies, in order;
        // `no_running_turn` comes before `unknown_tool`. A tool the manifest
        // does not name, or an in-band call that names a native tool (kernel
        // core Q21), is `unknown_tool`.
        let unknown = match &spec {
            None => true,
            Some(t) => t.kind() == OpKind::N && report == ReportKind::InBand,
        };
        if unknown {
            let code = if self.running_turn(sid).is_none() {
                DenyCode::NoRunningTurn
            } else {
                DenyCode::UnknownTool
            };
            self.deny_1a(sid, report, call, code);
            return Ok(());
        }
        let Some(spec) = spec else {
            return Ok(());
        };
        // Section 2, K: the hook and permission requests Claude Code sends
        // first for a Mitzo tool are answered allow and create no operation;
        // the in-band call is the proposal.
        if let (OpKind::K, ReportKind::Hook | ReportKind::Permission) = (spec.kind(), report) {
            {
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
        let canonical = crate::op::canonical_call(tool, args);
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
                let turn_running = o
                    .turn
                    .and_then(|t| self.state.turns.get(&t))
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
            // Any other state, `outcome_unknown` and `unknown_acknowledged`
            // included: deny (row 1b, revision 20).
            _ => deny(self),
        }
        Ok(())
    }

    /// Section 3.10: a result counts against its turn's tool limit. An
    /// operation of no turn (R) counts against none.
    fn result_check(
        &mut self,
        sid: SessionId,
        turn: Option<TurnId>,
        now: u64,
    ) -> Result<(), Refusal> {
        match turn {
            Some(turn) => self.tool_check(sid, turn, now).map(|_| ()),
            None => Ok(()),
        }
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
            // Section 3.2, notes (revision 20, kernel core Q20): a native
            // result that no allow explains is a violation by the instance.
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
            // Section 3.2, notes (revision 20, kernel core Q22): the
            // harness's echo of a Mitzo tool's result is the kernel's own
            // answer coming back; dropped and counted, in every state.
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
                let turn = o.turn.and_then(|t| self.state.turns.get(&t));
                let turn = turn.map(|t| t.state);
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
                        returned: false,
                        not_applied: false,
                    },
                    _ => Record::OpCompleted {
                        op,
                        session: sid,
                        result,
                        returned: false,
                    },
                };
                self.commit(vec![record], now)?;
                if let Some(g) = self.gates.get_mut(&sid) {
                    g.finished(op);
                }
                // Section 3.10: the result counts against the turn's tool
                // limit.
                self.result_check(sid, o.turn, now)
            }
            // Row 20: an identical repeat is nothing; anything else is a
            // violation, recorded once for the instance.
            // Revision 20: a harness instance that contradicts its own
            // recorded result breaks the protocol, and the session stops
            // (section 3.7; row S4).
            OpState::Completed | OpState::Failed | OpState::Interrupted => {
                if o.result == Some(result.digest) {
                    return Ok(());
                }
                self.harness_violation(
                    sid,
                    instance,
                    "result contradicts the recorded one",
                    BTreeMap::new(),
                    now,
                )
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
            // Section 3.2, notes (revision 20, kernel core Q20): a result
            // before the decision; the operation is cancelled by row 10 in
            // the stop's step.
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
                // Row 29: a withdrawn request (N), or a cancelled in-band call
                // (K), with the cause from row 29's list (section 3.12).
                let cause = if o.kind == OpKind::K {
                    CancelCause::InBandCancelled
                } else {
                    CancelCause::Withdrawn
                };
                let (records, gone) = self.gone(&[op], cause);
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
            // Row T10a (revision 20, kernel core Q31): a result for an input
            // other than the running turn's.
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
                o.turn == Some(turn)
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
                TurnEnd::Open,
                now,
            );
        }
        let ops = self.turn_ops(turn);
        match tstate {
            // A result for a turn whose input was never written.
            TurnState::Waiting => {
                return self.harness_violation(
                    sid,
                    instance,
                    "result for a waiting turn",
                    BTreeMap::new(),
                    now,
                );
            }
            TurnState::Running => {
                // Rows T2 and T3, with rows 10 and 29 for its turn ending, and
                // row T10 or row S4 for a steer left over.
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
                self.end_running_turn(sid, turn, records, gone, now)?;
            }
            TurnState::Cancelling { cause, .. } => {
                // Row T5.
                let mut records = vec![Record::TurnEnded {
                    session: sid,
                    turn,
                    reason: cause.end_reason(),
                }];
                let s = &self.state.sessions[&sid];
                // The steer table: a cancelled turn with a steer left over ends
                // the instance (row S4, `steer_unresolved`).
                let stop = if !self.left_over_steers(turn).is_empty() {
                    Some(StopCause::SteerUnresolved)
                } else if s.close_requested {
                    Some(StopCause::Close)
                } else if s.restart_requested {
                    Some(StopCause::Restart)
                } else {
                    None
                };
                match stop {
                    // Row S4 in the same durable step.
                    Some(cause) => {
                        return self.stop_with(
                            sid,
                            cause,
                            records,
                            BTreeMap::new(),
                            TurnEnd::AlreadyEnded,
                            now,
                        );
                    }
                    None => {
                        let (gone_records, gone) = self.gone(&ops, CancelCause::TurnEnded);
                        records.extend(gone_records);
                        let (undelivered, taken_back) = self.undelivered_steers(turn);
                        records.extend(undelivered);
                        self.commit(records, now)?;
                        self.take_back_steers(sid, &taken_back);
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
        // Rule `CLOCK-first`: a result after its deadline meets row 13's
        // record and reconciles it (row 18).
        self.clock(now)?;
        if !self.cfg.providers.contains(name) {
            self.diagnose(Diagnostic {
                stage: "provider",
                code: "unknown_provider",
                session: None,
                detail: name.to_string(),
            });
            return Ok(());
        }
        // Section 3.12: `not_applied` goes with a failure only. A success that
        // carries it says two things at once, so it is an invalid message for
        // the operation it names.
        let msg = match msg {
            ProviderMsg::Result {
                op,
                ok: true,
                not_applied: true,
                ..
            } => ProviderMsg::Invalid {
                op: Some(op),
                detail: "a success said to be not applied".into(),
            },
            msg => msg,
        };
        match msg {
            ProviderMsg::Connected => {
                self.connected.insert(name.clone(), connection);
                // Section 3.2, notes, "When the kernel asks": at each
                // authenticated connection, for each of its operations that is
                // `dispatching` with its invoke sent, or `outcome_unknown`. Not
                // on a timer (row 28, revision 20).
                let ask: Vec<(SessionId, OpId)> = self
                    .state
                    .ops
                    .values()
                    .filter(|o| o.provider.as_ref() == Some(name))
                    .filter(|o| match o.state {
                        OpState::Dispatching => self.has_left(o.id, o.session),
                        OpState::OutcomeUnknown { .. } => {
                            o.kind == OpKind::K && o.queries < self.cfg.reserve.query_answers
                        }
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
            ProviderMsg::Result {
                op,
                ok,
                content,
                not_applied,
            } => self.provider_result(name, connection, op, ok, &content, not_applied, now),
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
                self.drop_provider(name, connection, now)
            }
        }
    }

    /// Section 3.7 for a provider: drop the connection. Invokes still queued
    /// for it are taken back (row 29, `provider_disconnected`).
    fn drop_provider(
        &mut self,
        name: &ProviderName,
        connection: ConnectionId,
        now: u64,
    ) -> Result<(), Refusal> {
        self.transport.drop_connection(name, connection);
        if self.connected.get(name) == Some(&connection) {
            self.connected.remove(name);
        }
        self.provider_lost(name, now)
    }

    /// A provider's violation (rows 20, 20a and section 3.2's notes,
    /// revision 20): one record per provider in an epoch, and the connection
    /// is dropped. No operation changes.
    fn provider_breach(
        &mut self,
        name: &ProviderName,
        connection: ConnectionId,
        detail: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        let r = self.provider_violation(name, detail);
        if !r.is_empty() {
            self.commit(r, now)?;
        }
        self.drop_provider(name, connection, now)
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
            let (records, gone) = self.gone(&ops, CancelCause::ProviderDisconnected);
            if !records.is_empty() {
                self.commit(records, now)?;
            }
            self.after_gone(sid, gone, None);
        }
        Ok(())
    }

    /// Rows 12, 18, 20, 20a, 27 and 29 for a provider's result.
    #[allow(clippy::too_many_arguments)]
    fn provider_result(
        &mut self,
        name: &ProviderName,
        connection: ConnectionId,
        op: OpId,
        ok: bool,
        content: &str,
        not_applied: bool,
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
        // Section 3.2, notes (revision 20): a result that names no operation
        // of this provider is its violation; the connection is dropped and no
        // operation changes.
        let Some(o) = self
            .state
            .ops
            .get(&op)
            .filter(|o| o.kind == OpKind::K && o.provider.as_ref() == Some(name))
            .cloned()
        else {
            return self.provider_breach(
                name,
                connection,
                "result for an operation it was not sent",
                now,
            );
        };
        let sid = o.session;
        let result = BoundedResult::new(content, !ok, self.cfg.reserve.result_bound);
        match o.state {
            OpState::Dispatching if self.queued_only(op, sid) => {
                // Row 29: nothing was sent, so nothing can have been done.
                let mut records =
                    self.provider_violation(name, "result before its invoke was sent");
                let (gone_records, gone) = self.gone(&[op], CancelCause::ResultBeforeSend);
                records.extend(gone_records);
                self.commit(records, now)?;
                // Section 3.7: a violation drops the connection. The invoke
                // is taken back first and the gate pumped last, so nothing
                // queued for the provider leaves on the dropped connection.
                if let Some(g) = self.gates.get_mut(&sid) {
                    g.take_back(op);
                }
                self.drop_provider(name, connection, now)?;
                self.after_gone(sid, gone, None);
            }
            OpState::Dispatching => {
                // Row 12. The clock went first, so the deadline has not
                // passed. It is returned to the instance that made the call
                // if that is still current, attached, and its in-band call is
                // open; otherwise it is recorded only, and section 5's case
                // (d) holds the session.
                let returned = self.state.sessions[&sid].instance == o.instance
                    && self.gate_open(sid)
                    && self.inband_open.contains(&op);
                let record = if ok {
                    Record::OpCompleted {
                        op,
                        session: sid,
                        result: result.clone(),
                        returned,
                    }
                } else {
                    Record::OpFailed {
                        op,
                        session: sid,
                        result: result.clone(),
                        returned,
                        not_applied,
                    }
                };
                self.commit(vec![record], now)?;
                if let Some(g) = self.gates.get_mut(&sid) {
                    g.finished(op);
                }
                if returned && self.inband_open.remove(&op) {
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
                // Section 3.10: the result counts against the turn's tool
                // limit.
                self.result_check(sid, o.turn, now)?;
            }
            // Row 18: on any connection, in any epoch.
            OpState::OutcomeUnknown { .. } => {
                self.commit(
                    vec![Record::OpReconciled {
                        op,
                        session: sid,
                        ok,
                        result,
                        not_applied,
                    }],
                    now,
                )?;
                self.result_check(sid, o.turn, now)?;
            }
            // Row 20: an identical repeat is nothing; a contradiction is the
            // provider's violation, and its connection is dropped.
            OpState::Completed | OpState::Failed => {
                if o.result != Some(result.digest) {
                    return self.provider_breach(
                        name,
                        connection,
                        "result contradicts the recorded one",
                        now,
                    );
                }
            }
            // Row 20a, K: nothing was sent to it.
            OpState::Denied { .. }
            | OpState::Cancelled { .. }
            | OpState::Proposed
            | OpState::AwaitingApproval
            | OpState::Interrupted => {
                return self.provider_breach(
                    name,
                    connection,
                    "result for an operation never sent",
                    now,
                );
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
            // Section 3.10: an answer about an operation of another
            // generation, or of none, is dropped and counted.
            self.diagnose(Diagnostic {
                stage: "provider",
                code: if op.generation != self.log.generation().0 {
                    "other_generation"
                } else {
                    "query_answer_unknown"
                },
                session: None,
                detail: op.to_string(),
            });
            return Ok(());
        };
        let unknown = matches!(o.state, OpState::OutcomeUnknown { .. }) && o.kind == OpKind::K;
        if !unknown
            || o.provider.as_ref() != Some(name)
            || o.queries >= self.cfg.reserve.query_answers
        {
            // While still dispatching, the deadline decides (section 3.2,
            // notes); beyond the configured number, counted.
            self.diagnose(Diagnostic {
                stage: "row_28",
                code: "query_answer_counted",
                session: Some(o.session),
                detail: op.to_string(),
            });
            return Ok(());
        }
        // The kernel asks again at the provider's next connection, not on a
        // timer (row 28, revision 20).
        self.commit(
            vec![Record::OpQueryAnswer {
                op,
                session: o.session,
                answer,
            }],
            now,
        )?;
        Ok(())
    }

    /// Send `provider.query` (rule `GATE-query`): it is not an action of any
    /// session's gate, so it is sent for a stopped or closed session too. If
    /// the provider's queue has no room it is dropped and asked again at the
    /// next connection.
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
        self.clock(now)?;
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

    /// Rule `CLOCK-first` (revision 20): apply every deadline and expiry that
    /// is due by `now`, in time order, before the next step. Each is checked
    /// again when its turn comes, because an earlier one may have changed
    /// the state it applies to.
    pub(super) fn clock(&mut self, now: u64) -> Result<(), Refusal> {
        self.apply_all_due(now, |_| true)
    }

    /// As [`clock`](Self::clock), for a call a relay made and waits on. A
    /// renewal (`RENEW`) asks the custodian and then hands the block to a
    /// relay, perhaps the one that is waiting, so it is left for the next
    /// call that no relay waits on: at the latest the next tick.
    pub(super) fn clock_for_relay(&mut self, now: u64) -> Result<(), Refusal> {
        self.apply_all_due(now, |d| !matches!(d, Due::Renewal(_)))
    }

    /// Apply what is due by `now` and `takes` takes, in time order.
    fn apply_all_due(&mut self, now: u64, takes: impl Fn(&Due) -> bool) -> Result<(), Refusal> {
        // Revision 21: installation-level expiries go first (section 3.9).
        self.expire_grants_all(now)?;
        loop {
            let mut due = self.due(now);
            due.retain(|(_, d)| takes(d));
            if due.is_empty() {
                return Ok(());
            }
            due.sort_by_key(|(at, _)| *at);
            let (at, first) = due.swap_remove(0);
            let _ = at;
            self.apply_due(first, now)?;
        }
    }

    /// Everything due by `now`, with the time it fell due.
    fn due(&self, now: u64) -> Vec<(u64, Due)> {
        let mut due = Vec::new();
        for s in self.state.sessions.values().filter(|s| !s.state.is_final()) {
            // A grant's own expiry is a revocation made by the clock.
            if let Some(e) = s.grant_expiry
                && !s.revoked
                && e <= now
            {
                due.push((e, Due::GrantExpiry(s.id)));
            }
            // Row S3: the launch deadline.
            let launch = s.opening_at.saturating_add(self.cfg.launch_deadline_ms);
            if s.state == SessionState::Opening && launch <= now {
                due.push((launch, Due::LaunchDeadline(s.id)));
            }
            // Section 4.7.4 (`RENEW`).
            if let Some(at) = self.renewal_at(s)
                && at <= now
            {
                due.push((at, Due::Renewal(s.id)));
            }
        }
        for o in self.state.ops.values() {
            match o.state {
                // Row 9.
                OpState::AwaitingApproval => {
                    if let Some((_, e)) = o.approval
                        && e <= now
                    {
                        due.push((e, Due::ApprovalExpiry(o.id)));
                    }
                }
                // Rows 13 and 29: a K deadline.
                OpState::Dispatching if o.kind == OpKind::K => {
                    if let Some(d) = o.deadline
                        && d <= now
                    {
                        due.push((d, Due::ProviderDeadline(o.id)));
                    }
                }
                // Row 23: the native deadline, whose clock stops while any
                // operation of the session awaits approval; a sub-agent start
                // has none. A write has neither deadline: its own is the
                // relay's (row W6).
                OpState::Dispatching if o.kind == OpKind::N => {
                    if !self.has_left(o.id, o.session)
                        || self
                            .tool_spec(o.session, &o.tool)
                            .is_some_and(|t| t.subagent_start())
                    {
                        continue;
                    }
                    let (Some(at), Some(turn)) = (o.dispatched_at, o.turn) else {
                        continue;
                    };
                    let s = &self.state.sessions[&o.session];
                    if s.pause_since.is_some() {
                        continue;
                    }
                    let paused = s.paused(now).saturating_sub(o.paused_at_dispatch);
                    let deadline = at
                        .saturating_add(paused)
                        .saturating_add(self.cfg.native_deadline_ms);
                    let running = self
                        .state
                        .turns
                        .get(&turn)
                        .is_some_and(|t| t.state == TurnState::Running);
                    if running && deadline <= now {
                        due.push((deadline, Due::NativeDeadline(o.session, turn)));
                    }
                }
                _ => {}
            }
        }
        // Row T10a: a turn begun by row T10 must be reported started for its
        // steer within the steer deadline.
        for t in self.state.turns.values() {
            let deadline = t.started_at.saturating_add(self.cfg.steer_deadline_ms);
            if t.from_steer
                && t.state == TurnState::Running
                && !self.started_inputs.contains_key(&t.id)
                && deadline <= now
            {
                due.push((deadline, Due::SteerStart(t.session, t.id)));
            }
        }
        // Row T6: the cancel deadline.
        for t in self.state.turns.values() {
            if let TurnState::Cancelling { deadline, .. } = t.state
                && deadline <= now
            {
                due.push((deadline, Due::CancelDeadline(t.session, t.id)));
            }
        }
        due
    }

    fn apply_due(&mut self, due: Due, now: u64) -> Result<(), Refusal> {
        match due {
            Due::GrantExpiry(sid) => {
                let Some(s) = self.state.sessions.get(&sid) else {
                    return Ok(());
                };
                let revoked = Record::GrantRevoked {
                    session: sid,
                    expired: true,
                    policy: crate::ids::PolicyRevision(s.policy.0 + 1),
                };
                if matches!(s.state, SessionState::Opening | SessionState::Open) {
                    // Rows 10, 14, 24 and 29, row T7 and row S3 or S4.
                    self.stop_session(sid, StopCause::GrantExpired, vec![revoked], now)
                } else {
                    self.commit(vec![revoked], now).map(|_| ())
                }
            }
            Due::Renewal(sid) => self.renew(sid, now),
            Due::LaunchDeadline(sid) => {
                self.stop_session(sid, StopCause::LaunchDeadline, Vec::new(), now)
            }
            Due::ApprovalExpiry(op) => {
                let Some(o) = self.state.ops.get(&op) else {
                    return Ok(());
                };
                let sid = o.session;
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
                Ok(())
            }
            Due::ProviderDeadline(op) => {
                let Some(sid) = self.state.ops.get(&op).map(|o| o.session) else {
                    return Ok(());
                };
                if self.queued_only(op, sid) {
                    // Row 29: never `outcome_unknown` for an invoke that never
                    // left.
                    let (records, gone) = self.gone(&[op], CancelCause::Deadline);
                    self.commit(records, now)?;
                    self.after_gone(sid, gone, None);
                } else {
                    // Row 13.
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
                Ok(())
            }
            // Row T10a.
            Due::SteerStart(sid, turn) => {
                let Some(instance) = self.state.sessions.get(&sid).map(|s| s.instance) else {
                    return Ok(());
                };
                if self.running_turn(sid) != Some(turn) {
                    return Ok(());
                }
                self.harness_violation(
                    sid,
                    instance,
                    "steer's turn not started within the steer deadline",
                    BTreeMap::new(),
                    now,
                )
            }
            // Row 23, by row T4.
            Due::NativeDeadline(sid, turn) => {
                self.cancel_turn(sid, turn, TurnCancelCause::OpDeadline, Vec::new(), now)
            }
            Due::CancelDeadline(sid, turn) => {
                let Some(TurnState::Cancelling { cause, .. }) =
                    self.state.turns.get(&turn).map(|t| t.state)
                else {
                    return Ok(());
                };
                let ended = Record::TurnEnded {
                    session: sid,
                    turn,
                    reason: cause.end_reason(),
                };
                // Row T6, with row 16a for native operations with no result,
                // then row S4.
                self.stop_with(
                    sid,
                    StopCause::CancelDeadline,
                    vec![ended],
                    BTreeMap::new(),
                    TurnEnd::AlreadyEnded,
                    now,
                )
            }
        }
    }
}

/// A deadline or an expiry that the clock applies (rule `CLOCK-first`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    GrantExpiry(SessionId),
    LaunchDeadline(SessionId),
    Renewal(SessionId),
    ApprovalExpiry(OpId),
    ProviderDeadline(OpId),
    NativeDeadline(SessionId, TurnId),
    SteerStart(SessionId, TurnId),
    CancelDeadline(SessionId, TurnId),
}
