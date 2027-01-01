//! Section 3.10: the reserve is a formula, not a fixed sum.
//!
//! Every record the kernel can write belongs to exactly one **payer**. A thing
//! that creates work (a session, a launch, later an operation, a turn and a
//! steer) is given an **allowance** when it is admitted: room for each record
//! it may still write, each at its maximum size. Those records are written
//! with [`Funding::Reserve`](mitzo_journal::Funding::Reserve). A command that
//! creates work is paid for from free space: its step is written with
//! [`Funding::Admission`](mitzo_journal::Funding::Admission) and must leave
//! every allowance, plus the space for further starts, free after it.
//!
//! An allowance is given back when its owner can write no more: a launch's
//! when its clean-up is recorded or its session is abandoned, a session's
//! when it is closed. An abandoned session keeps room for exactly one record,
//! the removal of its markers after a reboot.
//!
//! The ledger is rebuilt from the log at every start by the same code that
//! keeps it while running ([`Ledger::account`]), so the formula is an oracle:
//! the judge can compute the same answer.
//!
//! **Charging.** A record is charged `record_size(its encoded length plus
//! the step framing)`, as if it were alone in a step of its own: each record
//! pays for a journal header and for a step's header fields and separator.
//! A step holds several records under one of each, so the sum of the charges
//! is never less than the step's size.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_journal::record_size;

use crate::ids::{InstanceNo, SessionId, TurnId};
use crate::op::OpId;
use crate::record::{Method, Record, Subject};

/// The formula's constants. Part of the configuration schema, so a reference
/// model computes the same reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReserveConfig {
    /// The largest encoded size of one control record, in bytes.
    pub record_bound: u64,
    /// The largest result recorded for an operation (section 3.10, bounded
    /// records).
    pub result_bound: u64,
    /// The content limit of one turn (`LIM-content`): its input, seed and
    /// steers, and the output, usage and compaction its harness streams. Set
    /// aside in full when the turn is admitted.
    pub content_limit: u64,
    /// The call limit (`LIM-call-size`, revision 24): the largest canonical
    /// operation of a tool call, in bytes. No allowance contains it
    /// (`STO-call`): `op.proposed` is paid from free space at its real size.
    pub call_limit: u64,
    /// The tool limit of one turn (`LIM-tool-content`, revision 24): its
    /// tool calls and results, each at the size its record is charged. Not
    /// set aside: a call is paid from free space and a result by its
    /// operation.
    pub tool_limit: u64,
    /// Query answers recorded for one operation (row 28).
    pub query_answers: u64,
    /// Containment retries for one session (row S7).
    pub containment_retries: u64,
    /// Reasons a relay request can be refused by the kernel (row B2).
    pub budget_reasons: u64,
    /// Reasons the upstream can refuse a credential (row B3).
    pub upstream_reasons: u64,
    /// Further kernel starts the reserve always keeps room for.
    pub further_starts: u64,
    /// Profiles every launch's relay serves, each issued one credential
    /// block recorded as `relay.credential_issued` (section 4.3): `model`.
    /// A session with a network grant has one more, `github`
    /// ([`networked_launch`](Self::networked_launch)).
    pub relay_profiles: u64,
    /// Configured providers: one violation record each per start.
    pub providers: u64,
    /// Records of one recovery pass, for one live session (steps R1 to R5a).
    pub recovery_pass: u64,
    /// What a step adds around its records, at most
    /// ([`Step::framing`](crate::record::Step::framing)). Set by the kernel
    /// from the owner at start; it is part of every charge.
    pub step_framing: u64,
}

impl Default for ReserveConfig {
    fn default() -> Self {
        Self {
            record_bound: 2048,
            result_bound: 64 * 1024,
            content_limit: 1 << 20,
            call_limit: 256 * 1024,
            tool_limit: 16 << 20,
            query_answers: 3,
            containment_retries: 3,
            budget_reasons: 4,
            upstream_reasons: 4,
            further_starts: 2,
            relay_profiles: 1,
            providers: 1,
            recovery_pass: 4,
            step_framing: 0,
        }
    }
}

impl ReserveConfig {
    /// One control record at its maximum size.
    pub fn record(&self) -> u64 {
        record_size(self.record_bound + self.step_framing)
    }

    /// A launch (rows S1 and S8): opening and open; stopping; quiesced or
    /// unavailable; marker removal; the containment journal's five records;
    /// from revision 21, one `relay.credential_issued` for each profile the
    /// relay serves (section 4.3); one violation record for the instance;
    /// one budget refusal and one upstream refusal per reason for relay
    /// requests outside a turn.
    pub fn launch(&self) -> u64 {
        (2 + 1 + 1 + 1 + 5 + self.relay_profiles + 1 + self.budget_reasons + self.upstream_reasons)
            * self.record()
    }

    /// A launch of a session with a network grant: its relay serves the
    /// GitHub profile too, whose credential block is one more
    /// `relay.credential_issued`.
    pub fn networked_launch(&self) -> u64 {
        self.launch() + self.record()
    }

    /// A session (row S1): its close (receipt, request and close) or its
    /// abandonment (receipt, record and the later marker removal); one
    /// revocation (receipt and record); the containment retries, three
    /// records each (receipt, stopping, and the outcome). Section 3.8 limits
    /// the retries to `containment_retries`, so the allowance covers them.
    pub fn session(&self) -> u64 {
        (3 + 2 + 3 * self.containment_retries) * self.record()
    }

    /// An operation (row 1): its decision (awaiting approval); one approval
    /// answer (its receipt); its dispatch; its cancellation or denial; an
    /// unknown outcome; its terminal result at the result bound; the query
    /// answers; one reconciliation at the result bound; one acknowledgement
    /// (receipt and record); one hold release.
    ///
    /// Revision 20 (kernel core Q17) adds the unknown-outcome record to the
    /// list, and counts each command's receipt (rule `STO-receipt`).
    pub fn operation(&self) -> u64 {
        (1 + 1 + 1 + 1 + 1 + self.query_answers + 2 + 1) * self.record()
            + 2 * record_size(self.result_bound + self.record_bound + self.step_framing)
    }

    /// What one record is charged: `record_size` of its encoded length plus
    /// the step framing, as if it were alone in a step.
    pub fn charge(&self, record: &Record) -> u64 {
        record_size(record.encoded_len() + self.step_framing)
    }

    /// A turn (row T1): its waiting record; its start; its cancelling and the
    /// cancel's receipt; its end; one budget refusal and one upstream refusal
    /// per reason; and its content. The content limit is counted in charged
    /// bytes (sections 3.10 and 3.12: every content record at
    /// [`charge`](Self::charge)), so the turn's content records together are
    /// never charged more than the limit, whatever their number.
    pub fn turn(&self) -> u64 {
        (5 + self.budget_reasons + self.upstream_reasons) * self.record() + self.content_limit
    }

    /// A steer (row T9): its own records, at most three: accepted; written,
    /// or not delivered; and taken, discarded or delivery unknown. Its
    /// content and its becoming a turn are paid for from free space, and the
    /// turn it becomes gets a whole turn's allowance then (row T10). Interim,
    /// see r21 question: section 3.10's table also gives a steer the start
    /// and end of that turn; paying the whole turn at row T10 covers them.
    pub fn steer(&self) -> u64 {
        3 * self.record()
    }

    /// What an abandoned session keeps: one record.
    pub fn abandoned_keeps(&self) -> u64 {
        self.record()
    }

    /// One kernel start with `live` sessions that are neither closed nor
    /// abandoned: the epoch; the self-test; the day's resumed budget count;
    /// one violation record per provider; and for each live session, a
    /// recovery pass and its resumed budget count.
    pub fn start(&self, live: u64) -> u64 {
        (3 + self.providers + live * (self.recovery_pass + 1)) * self.record()
    }
}

/// Who pays for a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payer {
    /// Paid from free space when its command is admitted.
    Admission,
    /// The kernel start's share, always held for further starts.
    Start,
    /// A session's allowance.
    Session(SessionId),
    /// A launch's allowance; when it is spent, the session's.
    Launch(SessionId, InstanceNo),
    /// An operation's allowance.
    Op(OpId),
    /// A turn's allowance.
    Turn(TurnId),
    /// A steer's allowance.
    Steer(TurnId),
    /// Revision 21: an all-sessions grant's allowance, for its one end. The
    /// grant is the one the record names.
    GrantAll,
}

/// The allowances still held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    sessions: BTreeMap<SessionId, u64>,
    launches: BTreeMap<(SessionId, InstanceNo), u64>,
    /// The live sessions whose first `session.opening` recorded a network
    /// grant. What a launch is allowed follows the log and not the manifests
    /// configured now, so a replay allows each launch what it was given.
    networked: BTreeSet<SessionId>,
    /// What an abandoned session keeps: room for its markers' removal after
    /// a reboot, and for nothing else.
    kept: BTreeMap<SessionId, u64>,
    ops: BTreeMap<OpId, u64>,
    turns: BTreeMap<TurnId, u64>,
    steers: BTreeMap<TurnId, u64>,
    /// Revision 21 (section 3.10's reserve table): a live all-sessions
    /// grant's room for its one end, whatever the cause.
    grant_all: BTreeMap<crate::ids::ProviderName, u64>,
    /// Bytes charged beyond an allowance. A correct kernel keeps this zero.
    overdrawn: u64,
}

impl Ledger {
    /// Bytes held by allowances, plus room for further starts with `live`
    /// live sessions.
    pub fn held(&self, cfg: &ReserveConfig, live: u64) -> u64 {
        let allowances: u64 = self.sessions.values().sum::<u64>()
            + self.launches.values().sum::<u64>()
            + self.kept.values().sum::<u64>()
            + self.ops.values().sum::<u64>()
            + self.turns.values().sum::<u64>()
            + self.steers.values().sum::<u64>()
            + self.grant_all.values().sum::<u64>();
        allowances + cfg.further_starts * cfg.start(live)
    }

    /// Bytes charged beyond an allowance.
    pub fn overdrawn(&self) -> u64 {
        self.overdrawn
    }

    /// The payer of `record`, given the session's current instance.
    ///
    /// A record that a session's allowance would pay, about a session that no
    /// longer has one (closed or abandoned), is paid from free space instead:
    /// a finished session's allowance is never drawn on again (section 3.10,
    /// "Everything that can still be written about a finished thing").
    pub fn payer(&self, record: &Record, instance: Option<InstanceNo>) -> Payer {
        match Self::table_payer(record, instance) {
            Payer::Session(s) if !self.sessions.contains_key(&s) => Payer::Admission,
            p => p,
        }
    }

    fn table_payer(record: &Record, instance: Option<InstanceNo>) -> Payer {
        use Record::*;
        match record {
            KernelStarted { .. } | SelfTest { .. } => Payer::Start,
            CommandAdmitted {
                method,
                scope,
                subject,
                ..
            } => match (method, scope, subject) {
                (
                    Method::Close | Method::Revoke | Method::Abandon | Method::RetryContainment,
                    crate::Scope::Session(s),
                    _,
                ) => Payer::Session(*s),
                (Method::CancelTurn, _, Some(Subject::Turn(t))) => Payer::Turn(*t),
                (
                    Method::Approve | Method::Reject | Method::Acknowledge,
                    _,
                    Some(Subject::Op(o)),
                ) => Payer::Op(*o),
                _ => Payer::Admission,
            },
            // Row 1 is paid from free space; everything after it from the
            // operation's allowance.
            OpProposed { .. } => Payer::Admission,
            OpAwaitingApproval { op, .. }
            | OpDispatching { op, .. }
            | OpDenied { op, .. }
            | OpCancelled { op, .. }
            | OpCompleted { op, .. }
            | OpFailed { op, .. }
            | OpInterrupted { op, .. }
            | OpOutcomeUnknown { op, .. }
            | OpReconciled { op, .. }
            | OpAcknowledged { op, .. }
            | OpQueryAnswer { op, .. } => Payer::Op(*op),
            // Section 5: a hold release is written with the dispatch of the
            // approved operation, from that operation's allowance (its
            // "one hold release").
            RecoveryReleased { op, .. } => Payer::Op(*op),
            // One per instance, paid by its launch; one per provider in an
            // epoch, paid by the start's share.
            AdapterViolation {
                session, instance, ..
            } => Payer::Launch(*session, *instance),
            ProviderViolation { .. } => Payer::Start,
            TurnStarted { turn, .. }
            | TurnWaiting { turn, .. }
            | TurnCancelling { turn, .. }
            | TurnEnded { turn, .. }
            | ContentInput { turn, .. }
            | ContentOutput { turn, .. } => Payer::Turn(*turn),
            // Row T9: a steer is paid for from free space when admitted, and
            // its records from the allowance it is given then. Row T10 pays
            // the rest of a turn's allowance from free space: its step is an
            // admission, so it must fit, or the instance is ended instead.
            TurnSteer { steer, .. }
            | SteerWritten { steer, .. }
            | SteerTaken { steer, .. }
            | SteerDiscarded { steer, .. }
            | SteerNotDelivered { steer, .. }
            | SteerDeliveryUnknown { steer, .. } => Payer::Steer(*steer),
            ContentSteer { .. } | SteerBecameTurn { .. } => Payer::Admission,
            SessionOpening {
                session, instance, ..
            } => Payer::Launch(*session, *instance),
            // Row S7: a retry's stop is paid by the session's retries.
            SessionStopping {
                session,
                cause: crate::record::StopCause::Retry,
            } => Payer::Session(*session),
            SessionOpen { session, .. }
            | SessionStopping { session, .. }
            | SessionQuiesced { session, .. }
            | SessionUnavailable { session, .. } => match instance {
                Some(i) => Payer::Launch(*session, i),
                None => Payer::Session(*session),
            },
            SessionCleanup {
                session, instance, ..
            } => Payer::Launch(*session, *instance),
            SessionClosed { session }
            | SessionAbandoned { session, .. }
            | CloseRequested { session }
            | GrantRevoked { session, .. } => Payer::Session(*session),
            RestartRequested { .. }
            | ContentSeed { .. }
            | ModeChanged { .. }
            // Revision 21: paid from free space, like a change of mode; an
            // all-sessions grant's start is paid when it is admitted, and
            // pays for its end (section 3.10's reserve table).
            | SessionServed { .. }
            | GrantAllStarted { .. }
            | ServeListConverted {}
            | OverridesChanged { .. }
            | BudgetCap { .. }
            | BudgetSession { .. } => Payer::Admission,
            // Section 3.10: a budget count, and the day's record with the
            // first of a day, are paid for when due, from free space (row
            // B1 refuses `capacity` if they cannot be); a count step R1
            // resumes is paid for by the start's share.
            BudgetCount { resumed: true, .. } | BudgetDayCount { .. } => Payer::Start,
            // Section 3.10: the carried records are written by the rotation
            // itself, into a new generation that must hold them; no
            // allowance pays for them.
            StoreRotated { .. }
            | CarriedEpoch { .. }
            | CarriedAbandoned { .. }
            | CarriedBudget { .. } => Payer::Start,
            BudgetCount { .. } | BudgetDay { .. } => Payer::Admission,
            GrantAllEnded { .. } => Payer::GrantAll,
            // A refusal in a turn is paid for by the turn's allowance, and
            // outside a turn by the launch's: one for each reason.
            BudgetRefused { turn: Some(t), .. } | UpstreamRefused { turn: Some(t), .. } => {
                Payer::Turn(*t)
            }
            BudgetRefused {
                session, instance, ..
            }
            | UpstreamRefused {
                session, instance, ..
            } => Payer::Launch(*session, *instance),
            // Section 4.3 (revision 21): the first issue for each profile of
            // a launch is paid by the launch's allowance; a re-enrolment
            // from free space.
            CredentialIssued {
                reenrolment: true, ..
            } => Payer::Admission,
            CredentialIssued {
                session, instance, ..
            } => Payer::Launch(*session, *instance),
        }
    }

    /// Account for one record that was written: give allowances to what it
    /// admits, charge it to its payer, and give back what can write no more.
    /// Used while running and at replay alike.
    pub fn account(&mut self, cfg: &ReserveConfig, record: &Record, instance: Option<InstanceNo>) {
        if let Record::SessionOpening {
            session,
            instance,
            network,
            ..
        } = record
        {
            if instance.0 == 1 {
                self.sessions.insert(*session, cfg.session());
                if network.is_some() {
                    self.networked.insert(*session);
                }
            }
            let allowance = if self.networked.contains(session) {
                cfg.networked_launch()
            } else {
                cfg.launch()
            };
            self.launches.insert((*session, *instance), allowance);
        }
        match record {
            Record::OpProposed { op, .. } => {
                self.ops.insert(*op, cfg.operation());
            }
            // An abandoned session carried into a new generation keeps room
            // for its one owed record, as it did in the old one.
            Record::CarriedAbandoned { session, .. } => {
                self.kept.insert(*session, cfg.abandoned_keeps());
            }
            Record::TurnStarted { turn, .. } | Record::TurnWaiting { turn, .. } => {
                self.turns.entry(*turn).or_insert(cfg.turn());
            }
            Record::TurnSteer { steer, .. } => {
                self.steers.insert(*steer, cfg.steer());
            }
            // Its one end, whatever the cause. A replacement's step ends the
            // old grant (charged to the old allowance) before it starts the
            // new one.
            Record::GrantAllStarted { name, .. } => {
                self.grant_all.insert(name.clone(), cfg.record());
            }
            _ => {}
        }
        let size = record_size(record.encoded_len() + cfg.step_framing);
        match self.payer(record, instance) {
            Payer::Admission | Payer::Start => {}
            Payer::Session(s) => self.charge_session(s, size),
            Payer::Op(o) => Self::charge(&mut self.ops, o, size, &mut self.overdrawn),
            Payer::Turn(t) => Self::charge(&mut self.turns, t, size, &mut self.overdrawn),
            Payer::Steer(t) => Self::charge(&mut self.steers, t, size, &mut self.overdrawn),
            Payer::GrantAll => {
                if let Record::GrantAllEnded { name, .. } = record {
                    Self::charge(&mut self.grant_all, name.clone(), size, &mut self.overdrawn)
                }
            }
            Payer::Launch(s, i) => {
                let left = self.launches.get_mut(&(s, i));
                match left {
                    Some(left) if *left >= size => *left -= size,
                    Some(left) => {
                        let rest = size - *left;
                        *left = 0;
                        self.charge_session(s, rest);
                    }
                    // An abandoned session's launch: its one owed record,
                    // the markers' removal after a reboot, is what it kept.
                    None if self.kept.contains_key(&s) => self.charge_kept(s, size),
                    None => self.charge_session(s, size),
                }
            }
        }
        match record {
            // An operation's reservation is given back at a terminal state.
            Record::OpCompleted { op, .. }
            | Record::OpFailed { op, .. }
            | Record::OpInterrupted { op, .. }
            | Record::OpDenied { op, .. }
            | Record::OpCancelled { op, .. }
            | Record::OpReconciled { op, .. }
            | Record::OpAcknowledged { op, .. } => {
                self.ops.remove(op);
            }
            Record::TurnEnded { turn, .. } => {
                self.turns.remove(turn);
            }
            Record::GrantAllEnded { name, .. } => {
                self.grant_all.remove(name);
            }
            // A steer's reservation is given back at its outcome.
            Record::SteerTaken { steer, .. }
            | Record::SteerBecameTurn { steer, .. }
            | Record::SteerDiscarded { steer, .. }
            | Record::SteerNotDelivered { steer, .. }
            | Record::SteerDeliveryUnknown { steer, .. } => {
                self.steers.remove(steer);
            }
            Record::SessionCleanup {
                session, instance, ..
            } => {
                self.launches.remove(&(*session, *instance));
                // Written once: nothing more is owed for an abandoned
                // session (section 3.10), so what it kept is given back.
                self.kept.remove(session);
            }
            Record::SessionClosed { session } => {
                self.sessions.remove(session);
                self.networked.remove(session);
                // A launch whose clean-up is not yet recorded keeps room for
                // that one record (rows S5 and S8, step R1): its removal is
                // still owed after the close.
                for ((s, _), left) in self.launches.iter_mut() {
                    if s == session {
                        *left = (*left).min(cfg.record());
                    }
                }
            }
            Record::SessionAbandoned { session, .. } => {
                self.launches.retain(|(s, _), _| s != session);
                self.networked.remove(session);
                if let Some(left) = self.sessions.remove(session) {
                    self.kept.insert(*session, left.min(cfg.abandoned_keeps()));
                }
            }
            _ => {}
        }
    }

    fn charge_kept(&mut self, s: SessionId, size: u64) {
        if let Some(left) = self.kept.get_mut(&s) {
            if *left >= size {
                *left -= size;
            } else {
                self.overdrawn += size - *left;
                *left = 0;
            }
        }
    }

    fn charge<K: Ord>(map: &mut BTreeMap<K, u64>, k: K, size: u64, overdrawn: &mut u64) {
        match map.get_mut(&k) {
            Some(left) if *left >= size => *left -= size,
            Some(left) => {
                *overdrawn += size - *left;
                *left = 0;
            }
            None => *overdrawn += size,
        }
    }

    fn charge_session(&mut self, s: SessionId, size: u64) {
        match self.sessions.get_mut(&s) {
            Some(left) if *left >= size => *left -= size,
            Some(left) => {
                self.overdrawn += size - *left;
                *left = 0;
            }
            None => self.overdrawn += size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Digest, LaunchParams};

    fn opening(s: u64, i: u64) -> Record {
        Record::SessionOpening {
            session: SessionId(s),
            instance: InstanceNo(i),
            backend: "fake".into(),
            manifest: Digest::of(b"m"),
            launch: LaunchParams::default(),
            launch_digest: LaunchParams::default().digest(),
            instructions: Digest::of(b"i"),
            opener: None,
            config: None,
            launched: None,
            serves: Vec::new(),
            network: None,
        }
    }

    #[test]
    fn an_opening_grants_a_session_and_a_launch_and_closing_gives_both_back() {
        let cfg = ReserveConfig::default();
        let mut l = Ledger::default();
        let base = l.held(&cfg, 0);
        l.account(&cfg, &opening(1, 1), Some(InstanceNo(1)));
        let r = opening(1, 1);
        let after = base + cfg.session() + cfg.launch() - record_size(r.encoded_len());
        assert_eq!(l.held(&cfg, 0), after);
        l.account(
            &cfg,
            &Record::SessionCleanup {
                session: SessionId(1),
                instance: InstanceNo(1),
            },
            Some(InstanceNo(1)),
        );
        l.account(
            &cfg,
            &Record::SessionClosed {
                session: SessionId(1),
            },
            None,
        );
        assert_eq!(l.held(&cfg, 0), base);
        assert_eq!(l.overdrawn(), 0);
    }

    /// Only the first `session.opening` records the grant, and each launch of
    /// the session is allowed the GitHub block's record.
    #[test]
    fn every_launch_of_a_session_with_a_network_grant_is_allowed_one_more_record() {
        let cfg = ReserveConfig::default();
        let mut first = opening(1, 1);
        if let Record::SessionOpening { network, .. } = &mut first {
            *network = Some(Box::new(crate::network::NetworkGrant {
                label: "app".into(),
                app: crate::network::AppId(1),
                installation: crate::network::InstallationId(2),
                repositories: Vec::new(),
            }));
        }
        let mut l = Ledger::default();
        let base = l.held(&cfg, 0);
        l.account(&cfg, &first, Some(InstanceNo(1)));
        let launch = cfg.launch() + cfg.record();
        let held = base + cfg.session() + launch - cfg.charge(&first);
        assert_eq!(l.held(&cfg, 0), held);
        l.account(
            &cfg,
            &Record::SessionCleanup {
                session: SessionId(1),
                instance: InstanceNo(1),
            },
            Some(InstanceNo(1)),
        );
        let second = opening(1, 2);
        l.account(&cfg, &second, Some(InstanceNo(2)));
        assert_eq!(
            l.held(&cfg, 0),
            base + cfg.session() + launch - cfg.charge(&second)
        );
        l.account(
            &cfg,
            &Record::SessionAbandoned {
                session: SessionId(1),
                marker_dir: None,
            },
            Some(InstanceNo(2)),
        );
        // Nothing of the grant is left behind.
        assert!(l.networked.is_empty());
        // Another session is allowed what every launch is.
        let other = opening(2, 1);
        let before = l.held(&cfg, 0);
        l.account(&cfg, &other, Some(InstanceNo(1)));
        assert_eq!(
            l.held(&cfg, 0),
            before + cfg.session() + cfg.launch() - cfg.charge(&other)
        );
    }

    #[test]
    fn an_abandoned_session_keeps_exactly_one_record() {
        let cfg = ReserveConfig::default();
        let mut l = Ledger::default();
        l.account(&cfg, &opening(1, 1), Some(InstanceNo(1)));
        l.account(
            &cfg,
            &Record::SessionAbandoned {
                session: SessionId(1),
                marker_dir: None,
            },
            Some(InstanceNo(1)),
        );
        assert_eq!(l.held(&cfg, 0), cfg.abandoned_keeps() + 2 * cfg.start(0));
        // A later record about it is paid from free space, not by what it kept.
        let revoked = Record::GrantRevoked {
            session: SessionId(1),
            expired: false,
            policy: crate::ids::PolicyRevision(2),
        };
        assert_eq!(l.payer(&revoked, None), Payer::Admission);
    }

    #[test]
    fn an_abandoned_sessions_marker_removal_draws_on_what_it_kept_and_releases_it() {
        let cfg = ReserveConfig::default();
        let mut l = Ledger::default();
        l.account(&cfg, &opening(1, 1), Some(InstanceNo(1)));
        l.account(
            &cfg,
            &Record::SessionAbandoned {
                session: SessionId(1),
                marker_dir: None,
            },
            Some(InstanceNo(1)),
        );
        l.account(
            &cfg,
            &Record::SessionCleanup {
                session: SessionId(1),
                instance: InstanceNo(1),
            },
            Some(InstanceNo(1)),
        );
        assert_eq!(l.held(&cfg, 0), 2 * cfg.start(0));
        assert_eq!(l.overdrawn(), 0);
    }

    #[test]
    fn a_closed_session_whose_clean_up_failed_keeps_one_record_for_it() {
        let cfg = ReserveConfig::default();
        let mut l = Ledger::default();
        l.account(&cfg, &opening(1, 1), Some(InstanceNo(1)));
        l.account(
            &cfg,
            &Record::SessionClosed {
                session: SessionId(1),
            },
            Some(InstanceNo(1)),
        );
        assert_eq!(l.held(&cfg, 0), cfg.record() + 2 * cfg.start(0));
        l.account(
            &cfg,
            &Record::SessionCleanup {
                session: SessionId(1),
                instance: InstanceNo(1),
            },
            Some(InstanceNo(1)),
        );
        assert_eq!(l.held(&cfg, 0), 2 * cfg.start(0));
        assert_eq!(l.overdrawn(), 0);
    }

    #[test]
    fn starts_are_held_for_each_live_session() {
        let cfg = ReserveConfig::default();
        assert!(cfg.start(2) > cfg.start(1));
        let l = Ledger::default();
        assert_eq!(l.held(&cfg, 3), cfg.further_starts * cfg.start(3));
    }
}
