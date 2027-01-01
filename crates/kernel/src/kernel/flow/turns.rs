//! Turns and steers: row T1 on an open session and on a quiesced one (row
//! S8, the reopen), the waiting turn (rows S2, T4a and T7), input framing
//! (section 3.5, the origin rule; rule `INPUT-ID`), the content limit, and
//! the steer rows T9, T9a, T9b, T10 and T10a with every steer outcome.
//!
//! Each rule cites its row or its section 3.13 identifier.

use mitzo_journal::Storage;

use super::super::{Diagnostic, Kernel, bounded};
use super::{TurnEnd, harness_origin};
use crate::admission::{Caller, Refusal};
use crate::ids::{InstanceNo, SessionId, TurnId};
use crate::op::{DiscardCause, OpId, Origin, SteerState, TurnCancelCause, TurnState};
use crate::ports::{HarnessAction, HarnessEvent};
use crate::record::{Digest, LaunchStart, PendingSeed, Record, Setter, StartKind, StopCause};
use crate::state::SessionState;

/// The harness seam's form of whoever supplied a seed.
fn setter_origin(s: &Setter) -> mitzo_harness::Origin {
    match s {
        Setter::Owner => mitzo_harness::Origin::Owner,
        Setter::Service { name } => mitzo_harness::Origin::Service(name.to_string()),
    }
}

impl<S: Storage> Kernel<S> {
    // ---- Row T1 and row S8 -------------------------------------------------

    /// Row T1 (rule `CMD-submit`): on an open session the turn starts; on a
    /// quiesced one the submit reopens it (row S8) and the turn waits.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::kernel) fn submit_turn(
        &mut self,
        caller: &Caller,
        sid: SessionId,
        prompt: &str,
        start: Option<StartKind>,
        seed: Option<&str>,
        operation: Option<OpId>,
        receipt: Record,
        now: u64,
    ) -> Result<(), Refusal> {
        let origin = self.origin(caller, sid, operation)?;
        let Some(s) = self.state.sessions.get(&sid).cloned() else {
            return Err(Refusal::Invalid);
        };
        // Step 7, by the command table.
        match s.state {
            SessionState::Open | SessionState::Quiesced => {}
            SessionState::Closed | SessionState::Abandoned => return Err(Refusal::Closed),
            SessionState::Unavailable(_) => return Err(Refusal::Unavailable),
            SessionState::Opening | SessionState::Stopping => return Err(Refusal::Busy),
        }
        if s.turn.is_some() {
            return Err(Refusal::Busy);
        }
        if s.state == SessionState::Quiesced {
            return self.reopen(&s, prompt, origin, start, seed, receipt, now);
        }
        // An open session: the start kind and seed are for the launch a
        // submit to a quiesced session causes (rule `START-kind`); here they
        // have nothing to apply to. Interim, see r21 question.
        if start.is_some() || seed.is_some() {
            return Err(Refusal::Invalid);
        }
        // Row T1 and section 5.
        if self.state.has_unknown(sid) {
            return Err(Refusal::OutcomeUnknown);
        }
        // Step 8.
        if s.revoked || s.grant_expiry.is_some_and(|e| now >= e) {
            return Err(Refusal::Revoked);
        }
        // Step 9: the content limit is on the size its record is charged
        // (sections 3.10 and 3.12).
        if self.input_charge(sid, prompt) > self.cfg.reserve.content_limit {
            return Err(Refusal::Limit);
        }
        // Step 10: one value for the input, drawn now that its last part is
        // fixed (rule `INPUT-ID`).
        let parts = [mitzo_harness::InputPart {
            origin: harness_origin(&origin),
            text: prompt.to_owned(),
        }];
        let turn = self.draw_id(sid, &parts)?;
        self.commit(
            vec![
                receipt,
                Record::TurnStarted {
                    session: sid,
                    turn,
                    origin,
                    digest: Digest::of(prompt.as_bytes()),
                    from_steer: false,
                },
                Record::ContentInput {
                    session: sid,
                    turn,
                    text: prompt.to_owned(),
                },
            ],
            now,
        )?;
        self.write_prompt(sid, turn);
        Ok(())
    }

    /// Row S8: a submit to a quiesced session launches instance n+1, with the
    /// pending launch configuration (rule `START-kind`), and the turn waits
    /// for its handshake (row S2). A refused submit writes nothing and leaves
    /// the configuration as it was.
    #[allow(clippy::too_many_arguments)]
    fn reopen(
        &mut self,
        s: &crate::state::Session,
        prompt: &str,
        origin: Origin,
        start: Option<StartKind>,
        seed: Option<&str>,
        receipt: Record,
        now: u64,
    ) -> Result<(), Refusal> {
        let sid = s.id;
        // Step 7, in the code table's order.
        if s.close_requested {
            return Err(Refusal::Closed);
        }
        if self.state.has_unknown(sid) {
            return Err(Refusal::OutcomeUnknown);
        }
        // The owner's submit is a patch, applied in the step that launches.
        let mut pending = s.pending.clone();
        if let Some(kind) = start {
            pending.start = Some((kind, Setter::Owner));
            if kind == StartKind::Resume {
                pending.seed = None;
            }
        }
        let new_seed = seed.map(|t| (Digest::of(t.as_bytes()), t.to_owned()));
        if let Some((digest, _)) = &new_seed {
            pending.seed = Some(PendingSeed {
                digest: *digest,
                supplier: Setter::Owner,
            });
        }
        // Checked as a whole, whatever the submit asks for.
        let account = pending.account.clone().unwrap_or_else(|| s.account.clone());
        let changed = account != s.account;
        let manifest = self.cfg.manifests.get(&s.harness).cloned();
        let across = manifest
            .as_ref()
            .is_some_and(|m| m.capabilities().resume_across_accounts);
        let kind = match &pending.start {
            Some((k, _)) => *k,
            // A changed account with no start kind named is a fresh start.
            None if changed && !across => StartKind::Fresh,
            None => StartKind::Resume,
        };
        if kind == StartKind::Resume && changed && !across {
            return Err(Refusal::Unsupported);
        }
        // Interim, see r21 question: a seed under a named `resume`.
        if kind == StartKind::Resume && pending.seed.is_some() {
            return Err(Refusal::Invalid);
        }
        if self.state.self_test != Some((self.epoch, true)) {
            return Err(Refusal::SelfTest);
        }
        let Some(manifest) = manifest else {
            return Err(Refusal::HarnessNotAdmitted);
        };
        self.check_account(&manifest, &account, &s.model, now)?;
        // Row S8: the earlier launch's markers must be recorded removed; an
        // outstanding removal is tried first.
        if !s.cleaned {
            self.retry_cleanup(sid, now)?;
        }
        if !self.state.sessions.get(&sid).is_some_and(|x| x.cleaned) {
            return Err(Refusal::Markers);
        }
        // Step 8.
        if s.revoked || s.grant_expiry.is_some_and(|e| now >= e) {
            return Err(Refusal::Revoked);
        }
        // Step 9: limit (the prompt and the seed count against the first
        // turn's content limit), budget, reservation, capacity.
        let seed = match kind {
            StartKind::Fresh => pending.seed.clone(),
            StartKind::Resume => None,
        };
        let seed_text = match (&seed, &new_seed) {
            (Some(p), Some((d, t))) if p.digest == *d => Some(t.clone()),
            (Some(p), _) => s.seeds.get(&p.digest).cloned(),
            (None, _) => None,
        };
        if seed.is_some() && seed_text.is_none() {
            return Err(Refusal::Invalid);
        }
        let seed_charge = match (&seed, &seed_text) {
            (Some(p), Some(text)) => self.cfg.reserve.charge(&Record::ContentSeed {
                session: sid,
                digest: p.digest,
                text: text.clone(),
            }),
            _ => 0,
        };
        let content = self.input_charge(sid, prompt) + seed_charge;
        if content > self.cfg.reserve.content_limit {
            return Err(Refusal::Limit);
        }
        // Row S8: the session's budget and the daily cap have room (section
        // 4.3).
        if self.budget.session(sid) >= s.budget || !self.cap_has_room(now) {
            return Err(Refusal::Budget);
        }
        // Step 10: one value for the whole input, drawn at its last part, the
        // submit. A pending seed is framed with it too, never with anything
        // recorded earlier (section 3.5, the origin rule).
        let mut parts = Vec::new();
        if let (Some(p), Some(text)) = (&seed, &seed_text) {
            parts.push(mitzo_harness::InputPart {
                origin: setter_origin(&p.supplier),
                text: text.clone(),
            });
        }
        parts.push(mitzo_harness::InputPart {
            origin: harness_origin(&origin),
            text: prompt.to_owned(),
        });
        let turn = self.draw_id(sid, &parts)?;
        let instance = InstanceNo(s.instance.0 + 1);
        let quarantined = self.state.quarantined();
        let launch = self
            .backend
            .reserve(sid, instance, &quarantined)
            .map_err(|_| Refusal::Reservation)?;
        let mut records = vec![receipt];
        if let Some((digest, text)) = &new_seed
            && !s.seeds.contains_key(digest)
        {
            records.push(Record::ContentSeed {
                session: sid,
                digest: *digest,
                text: text.clone(),
            });
        }
        records.push(Record::SessionOpening {
            session: sid,
            instance,
            backend: self.backend.kind().to_owned(),
            manifest: manifest.digest(),
            launch: launch.clone(),
            launch_digest: launch.digest(),
            instructions: s.instructions,
            // Row S8: a later instance; the owner's grants are the session's,
            // recorded on instance 1 and by `session.served`.
            serves: Vec::new(),
            // The same for the network grant: fixed at the open.
            network: None,
            opener: None,
            config: None,
            launched: Some(LaunchStart {
                start: kind,
                seed,
                account,
            }),
        });
        records.push(Record::TurnWaiting {
            session: sid,
            turn,
            origin,
            digest: Digest::of(prompt.as_bytes()),
        });
        records.push(Record::ContentInput {
            session: sid,
            turn,
            text: prompt.to_owned(),
        });
        if !self.fits(&records, 0) {
            self.backend.unreserve(&launch);
            return Err(Refusal::Capacity);
        }
        if let Err(r) = self.commit(records, now) {
            self.backend.unreserve(&launch);
            return Err(r);
        }
        self.launch(sid, instance, &launch, now)?;
        Ok(())
    }

    /// Row S2: the handshake is complete; a waiting turn starts and its
    /// prompt is written.
    pub(in crate::kernel) fn start_waiting(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        now: u64,
    ) -> Result<(), Refusal> {
        let waiting = self
            .state
            .sessions
            .get(&sid)
            .and_then(|s| s.turn)
            .and_then(|t| self.state.turns.get(&t))
            .filter(|t| t.state == TurnState::Waiting)
            .map(|t| (t.id, t.origin.clone(), t.digest));
        let mut records = vec![Record::SessionOpen {
            session: sid,
            instance,
        }];
        if let Some((turn, origin, digest)) = &waiting {
            records.push(Record::TurnStarted {
                session: sid,
                turn: *turn,
                origin: origin.clone(),
                digest: *digest,
                from_steer: false,
            });
        }
        self.commit(records, now)?;
        self.gates.entry(sid).or_default().open();
        if let Some((turn, ..)) = waiting {
            self.write_prompt(sid, turn);
        }
        Ok(())
    }

    /// Render a turn's input from its records (its seed and its prompt) and
    /// write it to the instance. A replay renders the same bytes: the value
    /// and the parts are all recorded.
    fn write_prompt(&mut self, sid: SessionId, turn: TurnId) {
        let Some(t) = self.state.turns.get(&turn).cloned() else {
            return;
        };
        let mut parts = Vec::new();
        if let Some(seed) = &t.seed
            && let Some(text) = self
                .state
                .sessions
                .get(&sid)
                .and_then(|s| s.seeds.get(&seed.digest))
        {
            parts.push(mitzo_harness::InputPart {
                origin: setter_origin(&seed.supplier),
                text: text.clone(),
            });
        }
        parts.push(mitzo_harness::InputPart {
            origin: harness_origin(&t.origin),
            text: t.prompt.clone().unwrap_or_default(),
        });
        match render(turn, &parts) {
            Ok(frames) => {
                self.push_harness(
                    sid,
                    None,
                    HarnessAction::Prompt {
                        input: turn,
                        frames,
                    },
                );
                self.pump(sid, None);
            }
            Err(e) => self.diagnose(Diagnostic {
                stage: "frame",
                code: "render_failed",
                session: Some(sid),
                detail: bounded(&e),
            }),
        }
    }

    /// Row T4a: the owner cancels a waiting turn. Nothing is sent: the prompt
    /// was never written. The launch goes on.
    pub(in crate::kernel) fn cancel_waiting(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        receipt: Record,
        now: u64,
    ) -> Result<(), Refusal> {
        self.commit(
            vec![
                receipt,
                Record::TurnEnded {
                    session: sid,
                    turn,
                    reason: crate::op::TurnEndReason::Cancelled,
                },
            ],
            now,
        )?;
        Ok(())
    }

    // ---- Row T9 ------------------------------------------------------------

    /// Row T9 (rule `CMD-steer`): a steer of the running turn.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::kernel) fn steer(
        &mut self,
        caller: &Caller,
        sid: SessionId,
        turn: TurnId,
        text: &str,
        operation: Option<OpId>,
        receipt: Record,
        now: u64,
    ) -> Result<(), Refusal> {
        let origin = self.origin(caller, sid, operation)?;
        let Some(s) = self.state.sessions.get(&sid).cloned() else {
            return Err(Refusal::Invalid);
        };
        // Step 7 (the command table: refused `no_running_turn` in every
        // state but `open`, and while the turn is not running).
        if s.state != SessionState::Open || self.running_turn(sid) != Some(turn) {
            return Err(Refusal::NoRunningTurn);
        }
        // Rule `STEER-one`: one pending steer at a time.
        if self
            .state
            .steers
            .values()
            .any(|st| st.turn == turn && st.state.pending())
        {
            return Err(Refusal::SteerPending);
        }
        // Steering is a capability (section 4.6).
        if !self.capabilities(sid).steering {
            return Err(Refusal::Unsupported);
        }
        // Step 8.
        if s.revoked || s.grant_expiry.is_some_and(|e| now >= e) {
            return Err(Refusal::Revoked);
        }
        // Step 9: steers in a turn (rule `LIM-steers`), and the turn's
        // content limit.
        let count = self
            .state
            .steers
            .values()
            .filter(|st| st.turn == turn)
            .count();
        if count >= self.cfg.max_steers_per_turn {
            return Err(Refusal::Limit);
        }
        // A steer's content counts once, against the turn whose input it
        // becomes: the turn it steers when taken (row T9a), or the turn it
        // becomes (row T10), at its record's charged size (sections 3.10 and
        // 3.12). Alone it must fit a turn's limit. Interim, see r21
        // question: the note does not say which turn's.
        let charge = self.cfg.reserve.charge(&Record::ContentSteer {
            session: sid,
            steer: TurnId(0),
            text: text.to_owned(),
        });
        if charge > self.cfg.reserve.content_limit {
            return Err(Refusal::Limit);
        }
        // Step 10.
        let parts = [mitzo_harness::InputPart {
            origin: harness_origin(&origin),
            text: text.to_owned(),
        }];
        let steer = self.draw_id(sid, &parts)?;
        let frames = render(steer, &parts).map_err(|_| Refusal::Invalid)?;
        self.commit(
            vec![
                receipt,
                Record::TurnSteer {
                    session: sid,
                    turn,
                    steer,
                    origin,
                    digest: Digest::of(text.as_bytes()),
                },
                Record::ContentSteer {
                    session: sid,
                    steer,
                    text: text.to_owned(),
                },
            ],
            now,
        )?;
        // Written through the send gate; `steer.written` once it has left
        // (see `pump`), `steer.not_delivered` if it is taken back.
        self.push_harness(sid, None, HarnessAction::Steer { steer, frames });
        self.pump(sid, None);
        Ok(())
    }

    /// Row T9: record `steer.written` for each steer that left the gate.
    pub(in crate::kernel) fn steers_written(&mut self, sid: SessionId, steers: Vec<TurnId>) {
        let now = self.last_now;
        let records: Vec<Record> = steers
            .into_iter()
            .filter(|st| {
                self.state
                    .steers
                    .get(st)
                    .is_some_and(|x| x.state == SteerState::Accepted)
            })
            .map(|steer| Record::SteerWritten {
                session: sid,
                steer,
            })
            .collect();
        if !records.is_empty()
            && let Err(r) = self.commit(records, now)
        {
            // A failed write is fail-stop (section 3.10): the kernel is
            // already stopping. The refusal is kept as a diagnostic, since
            // no caller waits for this step.
            self.diagnose(Diagnostic {
                stage: "steer",
                code: "written_not_recorded",
                session: Some(sid),
                detail: format!("{r:?}"),
            });
        }
    }

    /// Steers of `turn` still queued at the gate: they are taken back, and
    /// the step that does so records `steer.not_delivered` (row T9).
    pub(in crate::kernel) fn undelivered_steers(&self, turn: TurnId) -> (Vec<Record>, Vec<TurnId>) {
        let mut records = Vec::new();
        let mut ids = Vec::new();
        for st in self.state.steers.values().filter(|st| st.turn == turn) {
            if st.state == SteerState::Accepted {
                records.push(Record::SteerNotDelivered {
                    session: st.session,
                    steer: st.id,
                });
                ids.push(st.id);
            }
        }
        (records, ids)
    }

    /// Take back steers recorded as not delivered.
    pub(in crate::kernel) fn take_back_steers(&mut self, sid: SessionId, steers: &[TurnId]) {
        if let Some(g) = self.gates.get_mut(&sid) {
            for st in steers {
                g.take_back_steer(*st);
            }
        }
    }

    /// Written steers of `turn` with no outcome: left over when it ends.
    pub(in crate::kernel) fn left_over_steers(&self, turn: TurnId) -> Vec<TurnId> {
        self.state
            .steers
            .values()
            .filter(|st| st.turn == turn && st.state == SteerState::Written)
            .map(|st| st.id)
            .collect()
    }

    /// Row S4: every steer of the session with no outcome gets one in the
    /// stop's step: `not_delivered` if it never left the gate, `discarded`
    /// if it was written (cause `left_over` for `steer_unresolved`,
    /// `stopped` for any other cause).
    pub(in crate::kernel) fn stop_steer_records(
        &self,
        sid: SessionId,
        cause: StopCause,
    ) -> Vec<Record> {
        let mut records = Vec::new();
        for st in self.state.steers.values().filter(|st| st.session == sid) {
            match st.state {
                SteerState::Accepted => records.push(Record::SteerNotDelivered {
                    session: sid,
                    steer: st.id,
                }),
                SteerState::Written => records.push(Record::SteerDiscarded {
                    session: sid,
                    steer: st.id,
                    cause: if cause == StopCause::SteerUnresolved {
                        DiscardCause::LeftOver
                    } else {
                        DiscardCause::Stopped
                    },
                }),
                _ => {}
            }
        }
        records
    }

    /// Rows T2, T3 and T10: the end of a running turn, with what becomes of
    /// its steers. `ended` is its `turn.ended`; `pre` the rows 10 and 29
    /// records of its operations.
    pub(super) fn end_running_turn(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        mut pre: Vec<Record>,
        gone: super::Gone,
        now: u64,
    ) -> Result<(), Refusal> {
        let left = self.left_over_steers(turn);
        let (undelivered, taken_back) = self.undelivered_steers(turn);
        if left.is_empty() {
            pre.extend(undelivered);
            self.commit(pre, now)?;
            self.take_back_steers(sid, &taken_back);
            self.after_gone(sid, gone, None);
            return Ok(());
        }
        // Row T10: exactly one left over, reported queued, row T1's guards
        // hold, and the rest of the new turn's allowance can be paid for.
        if let [one] = left[..]
            && self.steer_queued.contains(&one)
            && self.t1_guards_hold(sid, now)
            && let Some(st) = self.state.steers.get(&one).cloned()
        {
            let mut records = pre.clone();
            records.extend(undelivered.clone());
            records.push(Record::TurnStarted {
                session: sid,
                turn: one,
                origin: st.origin,
                // The steer's digest, as its `turn.steer` record has it.
                digest: Digest::of(st.text.as_bytes()),
                from_steer: true,
            });
            records.push(Record::SteerBecameTurn {
                session: sid,
                steer: one,
            });
            if self.fits(&records, 0) {
                self.commit(records, now)?;
                self.take_back_steers(sid, &taken_back);
                self.after_gone(sid, gone, None);
                return Ok(());
            }
        }
        // Anything else: the instance is ended (row S4, `steer_unresolved`),
        // and each left-over steer is discarded in the same step.
        self.stop_with(
            sid,
            StopCause::SteerUnresolved,
            pre.into_iter()
                .filter(|r| matches!(r, Record::TurnEnded { .. }))
                .collect(),
            Default::default(),
            TurnEnd::AlreadyEnded,
            now,
        )
    }

    /// Row T1's guards for a new turn (row T10).
    fn t1_guards_hold(&self, sid: SessionId, now: u64) -> bool {
        self.state.sessions.get(&sid).is_some_and(|s| {
            s.state == SessionState::Open
                && !s.revoked
                && s.grant_expiry.is_none_or(|e| now < e)
                && !self.state.has_unknown(sid)
        })
    }

    // ---- Adapter events: section 3.5's table ---------------------------------

    /// What became of an input, a turn announced, and content.
    pub(in crate::kernel) fn input_event(
        &mut self,
        sid: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
        now: u64,
    ) -> Result<(), Refusal> {
        let count = |k: &mut Self, code: &'static str, input: Option<TurnId>| {
            k.diagnose(Diagnostic {
                stage: "adapter",
                code,
                session: Some(sid),
                detail: input.map(|i| i.to_string()).unwrap_or_default(),
            });
        };
        match event {
            HarnessEvent::InputQueued { input } => {
                if self.state.steers.contains_key(&input) {
                    self.steer_queued.insert(input);
                }
                Ok(())
            }
            // An input is the session's turn or one of its pending steers,
            // by the kernel's own identifier. Any other is a message outside
            // the protocol (section 3.7; row T10a checks the announcement),
            // so what is remembered is bounded by the session's own inputs
            // (CEN-BC41050A7E7E).
            HarnessEvent::InputStarted { input } => {
                let known = self.state.sessions.get(&sid).and_then(|s| s.turn) == Some(input)
                    || self
                        .state
                        .steers
                        .get(&input)
                        .is_some_and(|st| st.session == sid && st.state.pending());
                if !known {
                    return self.harness_violation(
                        sid,
                        instance,
                        "an input started that is not this session's",
                        Default::default(),
                        now,
                    );
                }
                self.last_started.insert(sid, input);
                self.started_inputs.insert(input, sid);
                Ok(())
            }
            // Row T9a: taken, on positive evidence only.
            HarnessEvent::InputCompleted { input } => {
                let taken = self.state.steers.get(&input).is_some_and(|st| {
                    st.state == SteerState::Written
                        && self.steer_queued.contains(&input)
                        && self.state.turns.get(&st.turn).is_some_and(|t| {
                            matches!(t.state, TurnState::Running | TurnState::Cancelling { .. })
                        })
                });
                if taken {
                    let turn = self.state.steers[&input].turn;
                    self.commit(
                        vec![Record::SteerTaken {
                            session: sid,
                            steer: input,
                        }],
                        now,
                    )?;
                    // A taken steer's text is now part of its turn's input:
                    // it counts against that turn's content limit, once, and
                    // passing it cancels the turn as other content does
                    // (CEN-829E4729C914).
                    self.content_check(sid, turn, now)?;
                } else {
                    count(self, "completed_counted", Some(input));
                }
                Ok(())
            }
            // Row T9b: a written steer with no outcome that the harness
            // refused is discarded, and the instance stays up.
            HarnessEvent::InputRefused { input } => {
                let refused = self
                    .state
                    .steers
                    .get(&input)
                    .is_some_and(|st| st.state == SteerState::Written);
                if refused {
                    self.commit(
                        vec![Record::SteerDiscarded {
                            session: sid,
                            steer: input,
                            cause: DiscardCause::Refused,
                        }],
                        now,
                    )?;
                } else {
                    count(self, "refusal_counted", Some(input));
                }
                Ok(())
            }
            HarnessEvent::InputCancelled { input } => {
                count(self, "input_cancelled", Some(input));
                Ok(())
            }
            HarnessEvent::StillQueued { inputs } => {
                for i in inputs {
                    count(self, "still_queued", Some(i));
                }
                Ok(())
            }
            // Row T10a: a turn is announced for the input that started last;
            // any other is a violation.
            HarnessEvent::TurnAnnounced => {
                let running = self.running_turn(sid);
                let started = self.last_started.get(&sid).copied();
                if running.is_some() && running == started {
                    Ok(())
                } else {
                    self.harness_violation(
                        sid,
                        instance,
                        "turn announced for another input",
                        Default::default(),
                        now,
                    )
                }
            }
            HarnessEvent::Content { kind, text } => self.content(sid, kind, &text, now),
            _ => Ok(()),
        }
    }

    /// Sections 3.10 and 3.12: content counts against the turn's content
    /// limit. This is the output, usage and compaction a harness reports. It
    /// never carries a tool call or a tool result (`CALL-one-copy`, revision
    /// 24): their operation records are the only copies, and count against
    /// the tool limit ([`tool_check`](Self::tool_check)). Content that would
    /// pass the limit is not recorded: the turn is cancelled (row T4, cause
    /// `content_limit`) and ends `limit` (rows T5 and T6).
    fn content(
        &mut self,
        sid: SessionId,
        kind: crate::record::ContentKind,
        text: &str,
        now: u64,
    ) -> Result<(), Refusal> {
        let Some(turn) = self.state.sessions.get(&sid).and_then(|s| s.turn) else {
            self.diagnose(Diagnostic {
                stage: "adapter",
                code: "content_without_turn",
                session: Some(sid),
                detail: String::new(),
            });
            return Ok(());
        };
        let Some(t) = self.state.turns.get(&turn).cloned() else {
            return Ok(());
        };
        let record = Record::ContentOutput {
            session: sid,
            turn,
            kind,
            text: text.to_owned(),
        };
        // Counted at the size the turn's allowance is charged for it, so a
        // stream of many small or empty records is bounded by the limit too
        // (CEN-2D0E09F43E38).
        let over = t.content + self.cfg.reserve.charge(&record) > self.cfg.reserve.content_limit;
        match (t.state, over) {
            (TurnState::Running, true) => {
                self.cancel_turn(sid, turn, TurnCancelCause::Limit, Vec::new(), now)
            }
            (TurnState::Running | TurnState::Cancelling { .. }, false) => {
                self.commit(vec![record], now).map(|_| ())
            }
            // Over the limit while already cancelling: nothing more is
            // recorded for the turn.
            _ => {
                self.diagnose(Diagnostic {
                    stage: "adapter",
                    code: "content_dropped",
                    session: Some(sid),
                    detail: String::new(),
                });
                Ok(())
            }
        }
    }
}

impl<S: Storage> Kernel<S> {
    /// Section 3.10: the text of a steer the turn took counts against its
    /// content limit ([`State`](crate::state::State) counts it as its record
    /// is applied). If it took a running turn past the limit, the turn is
    /// cancelled (row T4, cause `content_limit`) and ends `limit`.
    pub(super) fn content_check(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        now: u64,
    ) -> Result<(), Refusal> {
        let limit = self.cfg.reserve.content_limit;
        self.limit_check(
            sid,
            turn,
            TurnCancelCause::Limit,
            |t| t.content > limit,
            now,
        )
        .map(|_| ())
    }

    /// Section 3.10 (`LIM-tool-content`, revision 24): each tool call and
    /// each tool result counts against its turn's tool limit, at the size
    /// its record is charged. The record is always written whole; if it took
    /// a running turn past the limit, the turn is then cancelled (row T4,
    /// cause `tool_limit`) and ends `limit`. Exactly at the limit is not
    /// past it, and a turn already cancelling is not cancelled again.
    /// Returns whether it was.
    pub(super) fn tool_check(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        now: u64,
    ) -> Result<bool, Refusal> {
        let limit = self.cfg.reserve.tool_limit;
        self.limit_check(
            sid,
            turn,
            TurnCancelCause::ToolLimit,
            |t| t.tool_content > limit,
            now,
        )
    }

    fn limit_check(
        &mut self,
        sid: SessionId,
        turn: TurnId,
        cause: TurnCancelCause,
        over: impl Fn(&crate::state::Turn) -> bool,
        now: u64,
    ) -> Result<bool, Refusal> {
        let over = self
            .state
            .turns
            .get(&turn)
            .is_some_and(|t| t.state == TurnState::Running && over(t));
        let current = self.state.sessions.get(&sid).and_then(|s| s.turn) == Some(turn);
        if over && current {
            self.cancel_turn(sid, turn, cause, Vec::new(), now)?;
            return Ok(true);
        }
        Ok(false)
    }
}

impl<S: Storage> Kernel<S> {
    /// What a turn's `content.input` with `prompt` is charged (section
    /// 3.10). A turn's identifier has a fixed width, so any stands in.
    pub(in crate::kernel) fn input_charge(&self, sid: SessionId, prompt: &str) -> u64 {
        self.cfg.reserve.charge(&Record::ContentInput {
            session: sid,
            turn: TurnId(0),
            text: prompt.to_owned(),
        })
    }
}

/// Render an input under its identifier (`mitzo_harness::frame::render`).
fn render(id: TurnId, parts: &[mitzo_harness::InputPart]) -> Result<Vec<String>, String> {
    let input = mitzo_harness::InputId::new(id.hex())?;
    mitzo_harness::frame::render(&input, parts).map_err(|e| e.to_string())
}
