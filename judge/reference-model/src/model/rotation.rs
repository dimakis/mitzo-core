//! Rotating the log (section 3.10), and the part of the day's request budget
//! (section 4.3) that a rotation has to carry.
//!
//! A rotation starts a new generation of the log. What the new generation
//! does not carry is not in the kernel's state any more, so the model drops
//! it: a scenario that then restarts the kernel sees what was carried and
//! nothing else.

use std::collections::BTreeSet;

use super::{Effect, Model, OpState, SessionState, Step};
use crate::fault::Fault;
use crate::reserve::{Allowance, Owner};

/// A day of the judge's clock, in milliseconds. The clock starts at a
/// midnight in the installation's time zone.
const DAY: u64 = 86_400_000;

/// The installation's request budget for the day (section 4.3).
#[derive(Debug, Clone, Default)]
pub(super) struct DayBudget {
    /// The daily cap, if the owner has set one.
    cap: Option<u64>,
    /// The accounting day, once a request has been charged: midnights since
    /// the judge's clock started.
    day: Option<u64>,
    /// Requests charged to that day.
    count: u64,
    /// The count last written.
    written: u64,
}

/// The judge's labels for things whose records are in an earlier generation.
/// The kernel tells them by the identifier itself: an operation's ID names
/// its generation.
#[derive(Debug, Clone, Default)]
pub(super) struct Earlier {
    sessions: BTreeSet<String>,
    inputs: BTreeSet<String>,
    calls: BTreeSet<String>,
}

impl Model {
    // ----- the rotation ---------------------------------------------------

    /// The daemon-local rotation command. `old_generation` says that it
    /// names a generation before the current one.
    pub fn rotate(&mut self, old_generation: bool) -> Effect {
        self.call(|m| {
            let busy = m.rotation_busy();
            if busy && m.has(Fault::RotationBusyBeforeStale) {
                return Some("busy".to_owned());
            }
            if old_generation && !m.has(Fault::RotationIgnoresGeneration) {
                return Some("stale".to_owned());
            }
            if busy {
                return Some("busy".to_owned());
            }
            if m.has(Fault::RotationNeedsFreeSpace) && !m.fits(1) {
                return Some("capacity".to_owned());
            }
            m.hand_off();
            Some("ok".to_owned())
        })
    }

    /// Whether something would be stranded: a session not `closed` or
    /// `abandoned`, an operation not terminal, or a closed session whose
    /// markers are not recorded removed. An all-sessions grant would be the
    /// fourth; the model has none yet.
    fn rotation_busy(&self) -> bool {
        let session = self.sessions.values().any(|x| match x.state {
            SessionState::Abandoned => false,
            SessionState::Closed => {
                !x.markers_removed && !self.has(Fault::RotationForgetsOwedMarkers)
            }
            _ => !self.has(Fault::RotationWithLiveSession),
        });
        let op = self.ops.iter().any(|o| match o.state {
            OpState::Proposed | OpState::Awaiting | OpState::Dispatching => {
                !self.has(Fault::RotationStrandsOperation)
            }
            OpState::Unknown => !self.has(Fault::RotationStrandsUnknown),
            _ => false,
        });
        session || op
    }

    /// Write the new generation's first records as one durable step, and keep
    /// only what they carry.
    fn hand_off(&mut self) {
        let next = if self.has(Fault::SessionIdNotCarried) {
            1
        } else {
            self.next_session_id
        };
        let mut budget = self.day_budget.clone();
        if self.has(Fault::CapNotCarried) {
            budget.cap = None;
        }
        if self.has(Fault::DayCountNotCarried) {
            budget.day = None;
            budget.count = 0;
        }
        if self.has(Fault::CarriedDayIsToday) && budget.day.is_some() {
            budget.day = Some(self.now / DAY);
        }
        if self.has(Fault::RotationAddsAllowance) {
            budget.count += self.cfg.count_every;
        }
        budget.written = budget.count;
        let forget_carried = self.has(Fault::CarriedOnlyOnce);
        let kept: BTreeSet<String> = self
            .sessions
            .iter()
            .filter(|(_, x)| x.state == SessionState::Abandoned && !x.markers_removed)
            .filter(|(_, x)| !(x.carried && forget_carried))
            .filter(|_| !self.has(Fault::AbandonedNotCarried))
            .map(|(s, _)| s.clone())
            .collect();

        let previous = if self.has(Fault::RotatedDigestWrong) {
            "other"
        } else {
            "last"
        };
        let first = vec![format!(
            "store.rotated generation={} previous={previous}",
            self.generation + 1
        )];
        let unused = self.session_ids.iter().all(|id| *id < next);
        let mut carried: Step = vec![
            format!(
                "store.carried_epoch epoch={} next_session_id={}",
                self.epoch,
                if unused { "unused" } else { "used" }
            ),
            format!(
                "store.carried_budget cap={} day={} count={}",
                budget.cap.map_or("none".to_owned(), |v| v.to_string()),
                budget.day.map_or("none".to_owned(), |v| v.to_string()),
                budget.count
            ),
        ];
        let port = if self.has(Fault::CarriedWithoutPort) {
            "none"
        } else {
            "same"
        };
        for s in &kept {
            carried.push(format!(
                "store.carried_abandoned {s} markers=same boot=same port={port}"
            ));
        }
        let start = self.events.len();
        if self.has(Fault::CarriedInOwnStep) {
            self.commit(first);
            self.commit(carried);
        } else {
            let mut step = first;
            step.append(&mut carried);
            self.commit(step);
        }
        if self.storage.latched && !self.storage.capture_pending {
            // Before the rename the old generation is the only authority.
            return;
        }

        if self.has(Fault::RotationStoresReceipt) {
            self.receipts.push("store.rotate with nothing".to_owned());
        }
        self.generation += 1;
        self.events_of.rotated(start);
        self.next_session_id = next;
        self.day_budget = budget;
        if self.has(Fault::EpochNotCarried) {
            self.epoch_in_log = 0;
        }
        // Not carried: a command from before names the old generation, which
        // refuses it by itself.
        self.admitted.clear();
        for op in std::mem::take(&mut self.ops) {
            self.earlier.calls.insert(op.call);
        }
        let turns = std::mem::take(&mut self.turns);
        let steers = std::mem::take(&mut self.steers);
        self.earlier.inputs.extend(turns.into_keys());
        self.earlier.inputs.extend(steers.into_keys());
        for (s, mut sess) in std::mem::take(&mut self.sessions) {
            if kept.contains(&s) {
                sess.carried = true;
                sess.turn = None;
                // Lineage is not carried.
                sess.opened_for = None;
                self.sessions.insert(s, sess);
            } else {
                self.earlier.sessions.insert(s);
            }
        }
    }

    /// The store generation in force.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether a call label names an operation of an earlier generation.
    pub fn earlier_call(&self, call: &str) -> bool {
        self.earlier.calls.contains(call)
    }

    /// Whether a session label is or was in use, for the adapter: a new
    /// session never takes one.
    pub fn used_session(&self, s: &str) -> bool {
        self.sessions.contains_key(s) || self.earlier.sessions.contains(s)
    }

    /// Whether an input label names a turn or a steer of an earlier
    /// generation.
    pub(super) fn earlier_input(&self, label: &str) -> bool {
        self.earlier.inputs.contains(label)
    }

    /// A message about an operation of an earlier generation is dropped and
    /// counted; it is not a violation. Returns whether it was one.
    pub(super) fn drop_earlier(&mut self, call: &str) -> bool {
        if !self.earlier_call(call) || self.has(Fault::EarlierGenerationIsViolation) {
            return false;
        }
        self.count("earlier_generation");
        true
    }

    /// A command that names a generation before the current one: `stale`
    /// (section 3.6, step 6), or `None` where a planted bug lets it through.
    pub fn old_generation(&mut self) -> Option<Effect> {
        if self.has(Fault::CommandIgnoresGeneration) {
            return None;
        }
        Some(self.call(|_| Some("stale".to_owned())))
    }

    /// Draw the next session ID, and say whether no session of this
    /// installation had it before.
    pub(super) fn draw_session_id(&mut self) -> bool {
        let id = self.next_session_id;
        self.next_session_id += 1;
        self.session_ids.insert(id)
    }

    /// Whether the session's ID was new when it was opened.
    pub fn session_id_new(&self, s: &str) -> Option<bool> {
        self.sessions.get(s).map(|x| x.id_new)
    }

    // ----- the day's budget (section 4.3) ---------------------------------

    /// The owner sets, changes or removes the daily cap (row B5).
    pub fn set_cap(&mut self, cap: Option<u64>) -> Effect {
        self.call(|m| {
            if let Some(answer) = m.received() {
                return Some(answer);
            }
            if m.day_budget.cap == cap {
                return Some("no_effect".to_owned());
            }
            if let Err(code) = m.admit_paid("budget.cap") {
                return Some(code);
            }
            m.day_budget.cap = cap;
            let value = cap.map_or("none".to_owned(), |v| v.to_string());
            m.commit(vec![format!("budget.cap value={value} unit=requests")]);
            Some("ok".to_owned())
        })
    }

    /// A session's relay asks to forward one request (rows B1, B2 and B4).
    /// The model has the installation's half only: the day and its cap. A
    /// session's own budget, its count and the record of a refusal come with
    /// `B1` to `B5`.
    pub fn relay_ask(&mut self, s: &str) -> Effect {
        self.call(|m| {
            if !m
                .session(s)
                .is_some_and(|x| x.state == SessionState::Open && x.gate_open)
                && !m.has(Fault::RelayForwardsAfterGateCloses)
            {
                return Some("no gate_closed".to_owned());
            }
            // Row B4: the accounting day only moves forward.
            let today = m.now / DAY;
            let new_day = m.day_budget.day.is_none_or(|day| today > day);
            let count = if new_day { 0 } else { m.day_budget.count };
            if m.day_budget.cap.is_some_and(|cap| count >= cap) {
                return Some("no daily_cap".to_owned());
            }
            let due = (count + 1) % m.cfg.count_every == 0;
            let allowance = Allowance::count(due, new_day);
            if !m.fits(allowance.units(&m.cfg)) {
                return Some("no capacity".to_owned());
            }
            m.ledger.pay(Owner::Count, allowance);
            let mut step = Vec::new();
            if new_day {
                step.push(format!(
                    "budget.day day={today} previous={}",
                    m.day_budget.count
                ));
                m.day_budget.day = Some(today);
                m.day_budget.written = 0;
            }
            m.day_budget.count = count + 1;
            if due {
                step.push(format!("budget.day_count day={today} count={}", count + 1));
                m.day_budget.written = count + 1;
            }
            m.commit(step);
            Some("yes".to_owned())
        })
    }

    /// A planted bug: a relay's write is charged to the day like a model
    /// request.
    pub(super) fn spend_request(&mut self) {
        self.day_budget.day = Some(self.now / DAY);
        self.day_budget.count += 1;
    }

    /// Step R1: the day's count resumes at its last written value plus N,
    /// and that value is written before any request is answered.
    pub(super) fn resume_day_count(&mut self) {
        if self.day_budget.day.is_none() {
            return;
        }
        let carried = self.generation > 1 && self.day_budget.count == self.day_budget.written;
        let extra = if carried && self.has(Fault::CarriedCountNoAllowance) {
            0
        } else {
            self.cfg.count_every
        };
        self.day_budget.count = self.day_budget.written + extra;
        self.day_budget.written = self.day_budget.count;
    }
}
