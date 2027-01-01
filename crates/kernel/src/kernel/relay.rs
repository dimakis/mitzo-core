//! Section 4.3, rows B1 to B5, and step R1's resumed counts: the host side
//! of the relay's control channel (`mitzo-relay-control`).
//!
//! The relay asks before each forward and reports after it; the kernel
//! decides. A yes and its count are one step, and asks are taken one at a
//! time, so two asks can never spend the same remaining request. Counts are
//! kept in memory and written each time one reaches a multiple of the
//! configured interval N; after a start each resumes N past its last written
//! value, and that value is written before any ask is answered (step R1).
//!
//! [`RelayLink`] is one relay launch's [`RelayHost`]: it holds the session
//! and instance the launch was started for, because an ask names neither,
//! and serialises every call on the kernel's lock.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use mitzo_journal::Storage;
use mitzo_relay_control::{
    Answer, Ask, FinalReport, LocalReason, LocalRefusal, NoReason, Outcome, RelayHost, Report,
    UpstreamRefusal,
};

use super::{Diagnostic, Kernel};
use crate::admission::Refusal;
use crate::budget::{day_of, day_string};
use crate::ids::{InstanceNo, SessionId};
use crate::op::TurnState;
use crate::record::{Record, RefusalScope, StopCause, Unit, UpstreamReason};
use crate::state::{RefusalKind, SessionState};

/// The budget counts, in memory (section 4.3). Not durable: the log holds
/// the counts as last written, and step R1 resumes from them.
#[derive(Debug, Default)]
pub(crate) struct Counts {
    /// Step R1 has written the resumed counts in this epoch.
    resumed: bool,
    /// Each session's count.
    sessions: BTreeMap<SessionId, u64>,
    /// The accounting day's count.
    day: u64,
    /// What each relay launch has sent, for its protocol.
    launches: BTreeMap<(SessionId, InstanceNo), Launch>,
    /// Row B3: outcomes counted in memory only, by kind.
    outcomes: BTreeMap<&'static str, u64>,
}

impl Counts {
    /// Section 3.10: after a rotation no session of the old generation can
    /// ask again; the day's count is kept, as it is carried.
    pub(crate) fn forget_sessions(&mut self) {
        self.sessions.clear();
        self.launches.clear();
    }

    /// A session's count.
    pub(crate) fn session(&self, sid: SessionId) -> u64 {
        self.sessions.get(&sid).copied().unwrap_or(0)
    }
}

/// One relay launch's channel state.
#[derive(Debug, Default)]
struct Launch {
    /// The highest ask ID seen, for diagnostics.
    last_ask: u64,
    /// Asks answered yes whose report has not come.
    unreported: BTreeSet<u64>,
    /// The final report came; nothing follows it.
    finished: bool,
}

/// A session state in which its launch allowance is live.
fn live_state(state: &SessionState) -> bool {
    matches!(
        state,
        SessionState::Opening | SessionState::Open | SessionState::Stopping
    )
}

/// The time, in milliseconds since the Unix epoch, for a [`RelayLink`]'s
/// calls: the kernel reads no clock of its own.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// One relay launch's host (`RelayHost`), over a kernel shared behind a
/// mutex. The application makes one for each launch it starts, with the
/// session and instance it starts it for, and gives it to that relay.
pub struct RelayLink<S: Storage> {
    kernel: Arc<Mutex<Kernel<S>>>,
    session: SessionId,
    instance: InstanceNo,
    clock: Clock,
}

impl<S: Storage> std::fmt::Debug for RelayLink<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayLink")
            .field("session", &self.session)
            .field("instance", &self.instance)
            .finish_non_exhaustive()
    }
}

impl<S: Storage> RelayLink<S> {
    /// The host for the relay of `session`'s launch `instance`.
    pub fn new(
        kernel: Arc<Mutex<Kernel<S>>>,
        session: SessionId,
        instance: InstanceNo,
        clock: Clock,
    ) -> Self {
        Self {
            kernel,
            session,
            instance,
            clock,
        }
    }

    /// The kernel, locked. A poisoned lock means a call panicked while
    /// holding it, perhaps between a commit and the in-memory updates that
    /// follow it, so memory may no longer match the log (CEN-AB49964E4CB5).
    /// The kernel then fail-stops (section 3.10): every gate closes, every
    /// process ends, clients are told, and every later call is answered no
    /// and records nothing. A restart replays the log. Interim, see r21
    /// question: the note's only fail-stop is storage's, so a panic is
    /// reported as one, with its own diagnostic.
    fn kernel(&self) -> MutexGuard<'_, Kernel<S>> {
        match self.kernel.lock() {
            Ok(k) => k,
            Err(poisoned) => {
                let mut k = poisoned.into_inner();
                if k.failed.is_none() {
                    k.diagnose(Diagnostic {
                        stage: "relay",
                        code: "lock_poisoned",
                        session: Some(self.session),
                        detail: format!("instance {}", self.instance),
                    });
                    k.fail_stop("a call panicked while holding the kernel's lock".to_owned());
                }
                k
            }
        }
    }
}

impl<S: Storage> RelayHost for RelayLink<S>
where
    Kernel<S>: Send,
{
    fn ask(&self, ask: &Ask) -> Answer {
        let now = (self.clock)();
        self.kernel()
            .relay_ask(self.session, self.instance, ask, now)
    }

    fn report(&self, report: &Report) {
        let now = (self.clock)();
        self.kernel()
            .relay_report(self.session, self.instance, report, now);
    }

    fn refused_locally(&self, refusal: &LocalRefusal) {
        let now = (self.clock)();
        self.kernel()
            .relay_refused_locally(self.session, self.instance, refusal, now);
    }

    fn finish(&self, last: &FinalReport) {
        let now = (self.clock)();
        self.kernel()
            .relay_finish(self.session, self.instance, last, now);
    }
}

impl<S: Storage> Kernel<S> {
    /// Step R1: resume each budget count, the day's and each session's that
    /// is neither closed nor abandoned, at its last written value plus N,
    /// and write the resumed values before any ask is answered. The start's
    /// share of the reserve pays for them (section 3.10).
    ///
    /// No accounting day means no ask was ever answered yes (the first yes
    /// writes the day, row B4), so there is nothing to resume.
    pub(super) fn resume_counts(&mut self, now: u64) -> Result<(), Refusal> {
        let n = self.cfg.budget_interval.max(1);
        let Some(day) = self.state.day else {
            self.budget.resumed = true;
            return Ok(());
        };
        let day_s = day_string(day);
        let day_count = self.state.day_written + n;
        // The day's count is kernel-internal (`budget.day_count`); each
        // session's is its own `budget.count`, a client event.
        let mut records = vec![Record::BudgetDayCount {
            day: day_s.clone(),
            day_count,
            unit: Unit::Requests,
        }];
        let mut sessions = BTreeMap::new();
        for s in self.state.sessions.values().filter(|s| !s.state.is_final()) {
            let count = s.count_written + n;
            sessions.insert(s.id, count);
            records.push(Record::BudgetCount {
                session: s.id,
                day: day_s.clone(),
                session_count: count,
                day_count,
                unit: Unit::Requests,
                resumed: true,
            });
        }
        self.commit(records, now)?;
        self.budget.day = day_count;
        self.budget.sessions = sessions;
        self.budget.resumed = true;
        Ok(())
    }

    /// Rows S1 and S8 (section 4.3): whether the day's count is under the
    /// cap, if one is set, on the day `now` falls on.
    pub(super) fn cap_has_room(&self, now: u64) -> bool {
        let (_, _, count) = self.accounting_day(now);
        self.state.daily_cap.is_none_or(|cap| count < cap)
    }

    /// Row B4: the accounting day as of `now`, whether it moves, and its
    /// count. The day only moves forward: a clock set back keeps the
    /// recorded day and its count.
    fn accounting_day(&self, now: u64) -> (i64, bool, u64) {
        let today = day_of(now, self.cfg.utc_offset_minutes);
        match self.state.day {
            Some(d) if today <= d => (d, false, self.budget.day),
            _ => (today, true, 0),
        }
    }

    /// Rows B1, B2 and B4: a relay of `session`'s launch `instance` asks to
    /// forward one request.
    pub fn relay_ask(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        ask: &Ask,
        now: u64,
    ) -> Answer {
        // Rule `CLOCK-first`: due deadlines and expiries apply first. A
        // kernel that is failing answers nothing but no.
        if self.live().is_err() || self.clock_for_relay(now).is_err() {
            return Answer::No(NoReason::GateClosed);
        }
        if !self.current_launch(session, instance, "ask") || !self.launch_live(session, "ask") {
            return Answer::No(NoReason::GateClosed);
        }
        let launch = self.budget.launches.entry((session, instance)).or_default();
        if launch.finished {
            self.relay_diagnostic(session, "ask_after_finish", ask.id.to_string());
            return Answer::No(NoReason::GateClosed);
        }
        // The channel's protocol: one request, and a nonzero ID that is not
        // that of a yes still unreported. Anything else is the relay's
        // protocol violation: the relay has failed, and the session stops
        // (row S4). Interim, see r21 question: the note names the relay's
        // failure as a stop cause and gives no row for a malformed ask; and
        // since the channel's calls may come from several threads, an ID
        // below the newest is not taken as a violation, only one in flight.
        if !ask.is_valid() || launch.unreported.contains(&ask.id) {
            self.relay_broke_protocol(session, "invalid ask", now);
            return Answer::No(NoReason::GateClosed);
        }
        launch.last_ask = launch.last_ask.max(ask.id);
        let Some(s) = self.state.sessions.get(&session) else {
            return Answer::No(NoReason::GateClosed);
        };
        let budget = s.budget;
        let open = s.state == SessionState::Open && self.gate_open(session);
        let (day, rolls, day_count) = self.accounting_day(now);
        let count = self.budget.session(session);
        // Row B1's guard, in its order; row B2 names the first that fails.
        // Interim, see r21 question: before step R1 has written the resumed
        // counts no relay can be running, and the answer is `gate_closed`.
        let failed = if !self.budget.resumed || !open {
            Some(NoReason::GateClosed)
        } else if count >= budget {
            Some(NoReason::SessionBudget)
        } else if self.state.daily_cap.is_some_and(|cap| day_count >= cap) {
            Some(NoReason::DailyCap)
        } else {
            None
        };
        if let Some(reason) = failed {
            return self.refuse(session, instance, reason, now);
        }
        // Rows B1 and B4: the count moves in this step; a count due at a
        // multiple of N, and a new day's record, are written in it.
        let n = self.cfg.budget_interval.max(1);
        let (count, day_count) = (count + 1, day_count + 1);
        let mut records = Vec::new();
        if rolls {
            records.push(Record::BudgetDay {
                day: day_string(day),
                previous_count: if self.state.day.is_some() {
                    self.budget.day
                } else {
                    0
                },
                unit: Unit::Requests,
            });
        }
        if count.is_multiple_of(n) || day_count.is_multiple_of(n) {
            records.push(Record::BudgetCount {
                session,
                day: day_string(day),
                session_count: count,
                day_count,
                unit: Unit::Requests,
                resumed: false,
            });
        }
        if !records.is_empty() {
            // Section 3.10: paid for when due; if it cannot be, row B2.
            if !self.fits(&records, 0) {
                return self.refuse(session, instance, NoReason::Capacity, now);
            }
            match self.commit(records, now) {
                Ok(_) => {}
                Err(Refusal::Capacity) => {
                    return self.refuse(session, instance, NoReason::Capacity, now);
                }
                Err(_) => return Answer::No(NoReason::GateClosed),
            }
        }
        self.budget.sessions.insert(session, count);
        self.budget.day = day_count;
        self.budget
            .launches
            .entry((session, instance))
            .or_default()
            .unreported
            .insert(ask.id);
        Answer::Yes
    }

    /// Row B3: what became of a request answered yes. Only a refusal of the
    /// credential is recorded; every other outcome is counted in memory,
    /// and a request not forwarded is not refunded.
    pub fn relay_report(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        report: &Report,
        now: u64,
    ) {
        if self.live().is_err() || self.clock_for_relay(now).is_err() {
            return;
        }
        if !self.current_launch(session, instance, "report") || !self.launch_live(session, "report")
        {
            return;
        }
        let launch = self.budget.launches.entry((session, instance)).or_default();
        // Exactly one report for each yes, for one request. Interim, see
        // r21 question: anything else is treated as the relay's protocol
        // violation, as a malformed ask is.
        let valid = report.unit == mitzo_relay_control::Unit::Requests
            && report.amount == 1
            && launch.unreported.remove(&report.id);
        if !valid {
            self.relay_broke_protocol(session, "report for no yes", now);
            return;
        }
        let kind = match report.outcome {
            Outcome::UpstreamRefused {
                reason, reset_at, ..
            } => {
                let reason = match reason {
                    UpstreamRefusal::CredentialRefused => UpstreamReason::CredentialRefused,
                    UpstreamRefusal::PermissionRefused => UpstreamReason::PermissionRefused,
                    UpstreamRefusal::LimitReached => UpstreamReason::LimitReached,
                };
                self.upstream(session, instance, reason, reset_at, true, now);
                "upstream_refused"
            }
            Outcome::Completed { .. } => "completed",
            Outcome::UpstreamError { .. } => "upstream_error",
            Outcome::UpstreamTimeout => "upstream_timeout",
            Outcome::ClientGone => "client_gone",
            Outcome::ResponseTooLarge => "response_too_large",
            Outcome::NotForwarded { .. } => "not_forwarded",
        };
        *self.budget.outcomes.entry(kind).or_default() += 1;
    }

    /// Row B3: the relay refused a request itself because the credential
    /// had expired. Recorded once in a launch, whatever turns follow.
    pub fn relay_refused_locally(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        refusal: &LocalRefusal,
        now: u64,
    ) {
        if self.live().is_err() || self.clock_for_relay(now).is_err() {
            return;
        }
        if !self.current_launch(session, instance, "refused_locally")
            || !self.launch_live(session, "refused_locally")
        {
            return;
        }
        match refusal.reason {
            LocalReason::CredentialExpired => {
                self.upstream(
                    session,
                    instance,
                    UpstreamReason::CredentialExpired,
                    None,
                    false,
                    now,
                );
            }
        }
    }

    /// The relay stopped. Its totals are diagnostics: the kernel's count is
    /// authoritative. Nothing follows it.
    pub fn relay_finish(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        last: &FinalReport,
        _now: u64,
    ) {
        // Validated as the other calls are (CEN-3B4935F84DA7): a stale or
        // ended launch gets no entry. A relay usually finishes after its
        // session has stopped, so an ended launch is not diagnosed.
        if self.current_launch(session, instance, "finish") && self.allowance_live(session) {
            let launch = self.budget.launches.entry((session, instance)).or_default();
            launch.finished = true;
            launch.unreported.clear();
        }
        if last.in_flight > 0 || last.unanswered > 0 || last.late_yes > 0 {
            self.relay_diagnostic(
                session,
                "relay_finished",
                format!(
                    "in_flight {}, unanswered {}, late_yes {}",
                    last.in_flight, last.unanswered, last.late_yes
                ),
            );
        }
    }

    /// Row B3 outcomes counted in memory, by kind.
    pub fn relay_outcomes(&self) -> &BTreeMap<&'static str, u64> {
        &self.budget.outcomes
    }

    /// A session's budget count, in memory (section 4.3).
    pub fn session_count(&self, session: SessionId) -> u64 {
        self.budget.session(session)
    }

    /// The accounting day's count, in memory (section 4.3).
    pub fn day_count(&self) -> u64 {
        self.budget.day
    }

    /// Whether `instance` is `session`'s current launch. A relay of an
    /// earlier launch is answered and recorded for nothing. Interim, see
    /// r21 question: the note does not say what an earlier launch's relay
    /// is told; R1 and row S4 end it.
    pub(super) fn current_launch(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        what: &str,
    ) -> bool {
        let current = self
            .state
            .sessions
            .get(&session)
            .is_some_and(|s| s.instance == instance);
        if !current {
            self.relay_diagnostic(
                session,
                "stale_launch",
                format!("{what}, instance {instance}"),
            );
        }
        current
    }

    /// Whether `session`'s launch allowance is still live: it is opening,
    /// open or stopping. Once it is quiesced, unavailable, closed or
    /// abandoned, its launch's allowance is gone or held for clean-up, so a
    /// relay call is answered no and records nothing, and section 3.10's
    /// rule that a correct kernel never overdraws holds (CEN-BCFEE1802FF6).
    fn allowance_live(&self, session: SessionId) -> bool {
        self.state
            .sessions
            .get(&session)
            .is_some_and(|s| live_state(&s.state))
    }

    /// [`Self::allowance_live`], with a diagnostic when it is not.
    pub(super) fn launch_live(&mut self, session: SessionId, what: &str) -> bool {
        let live = self.allowance_live(session);
        if !live {
            self.relay_diagnostic(session, "launch_ended", what.to_owned());
        }
        live
    }

    /// Forget the channel state of every launch that is no longer its
    /// session's current, live one, after each durable step, so the
    /// kernel's tracking stays bounded by its live launches
    /// (CEN-3B4935F84DA7).
    pub(super) fn prune_launches(&mut self) {
        if self.budget.launches.is_empty() {
            return;
        }
        let sessions = &self.state.sessions;
        self.budget.launches.retain(|(sid, instance), _| {
            sessions
                .get(sid)
                .is_some_and(|s| s.instance == *instance && live_state(&s.state))
        });
    }

    /// Whether the relay of this launch has sent its final report, which
    /// nothing follows.
    pub(super) fn relay_finished(&self, session: SessionId, instance: InstanceNo) -> bool {
        self.budget
            .launches
            .get(&(session, instance))
            .is_some_and(|l| l.finished)
    }

    /// The number of relay launches whose channel state is kept.
    pub fn relay_launches(&self) -> usize {
        self.budget.launches.len()
    }

    /// Rows B2 and B3: what a refusal is deduplicated by. "Once for each
    /// reason in a turn" is decided by whether a turn is running.
    fn refusal_scope(&self, session: SessionId, instance: InstanceNo) -> RefusalScope {
        self.state
            .sessions
            .get(&session)
            .and_then(|s| s.turn)
            .filter(|t| {
                self.state
                    .turns
                    .get(t)
                    .is_some_and(|t| t.state == TurnState::Running)
            })
            .map_or(RefusalScope::Launch(instance), RefusalScope::Turn)
    }

    /// Row B2: answer no, recording the reason once in its scope. The
    /// record is paid for by the turn's or the launch's allowance.
    fn refuse(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        reason: NoReason,
        now: u64,
    ) -> Answer {
        let scope = self.refusal_scope(session, instance);
        let key = (session, scope, RefusalKind::Budget(reason.into()));
        if !self.state.refusals.contains(&key) {
            let turn = match scope {
                RefusalScope::Turn(t) => Some(t),
                RefusalScope::Launch(_) => None,
            };
            let record = Record::BudgetRefused {
                session,
                instance,
                turn,
                reason,
                unit: Unit::Requests,
            };
            if let Err(e) = self.commit(vec![record], now) {
                self.relay_diagnostic(session, "refusal_not_recorded", format!("{e:?}"));
            }
        }
        Answer::No(reason)
    }

    /// Row B3: record `relay.upstream_refused` once in its scope; by turn
    /// when `by_turn`, and otherwise once in the launch.
    fn upstream(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        reason: UpstreamReason,
        resets_at: Option<u64>,
        by_turn: bool,
        now: u64,
    ) {
        let scope = if by_turn {
            self.refusal_scope(session, instance)
        } else {
            RefusalScope::Launch(instance)
        };
        let key = (session, scope, RefusalKind::Upstream(reason));
        if self.state.refusals.contains(&key) {
            return;
        }
        let turn = match scope {
            RefusalScope::Turn(t) => Some(t),
            RefusalScope::Launch(_) => None,
        };
        let record = Record::UpstreamRefused {
            session,
            instance,
            turn,
            reason,
            resets_at: resets_at.filter(|_| reason == UpstreamReason::LimitReached),
        };
        if let Err(e) = self.commit(vec![record], now) {
            self.relay_diagnostic(session, "refusal_not_recorded", format!("{e:?}"));
        }
    }

    /// The relay broke its channel's protocol: it has failed, and its
    /// session stops (row S4, cause `relay_failed`).
    pub(super) fn relay_broke_protocol(&mut self, session: SessionId, detail: &str, now: u64) {
        self.relay_diagnostic(session, "relay_protocol", detail.to_owned());
        let stoppable = self
            .state
            .sessions
            .get(&session)
            .is_some_and(|s| matches!(s.state, SessionState::Open | SessionState::Opening));
        if stoppable
            && let Err(e) = self.stop_session(session, StopCause::RelayFailed, Vec::new(), now)
        {
            self.relay_diagnostic(session, "relay_stop_failed", format!("{e:?}"));
        }
    }

    pub(super) fn relay_diagnostic(
        &mut self,
        session: SessionId,
        code: &'static str,
        detail: String,
    ) {
        self.diagnose(Diagnostic {
            stage: "relay",
            code,
            session: Some(session),
            detail,
        });
    }
}
