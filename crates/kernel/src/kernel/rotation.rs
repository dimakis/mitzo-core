//! Section 3.10: rotating the log to a new generation, with the closed
//! carried list, and steps R0 and R1 over it.
//!
//! A rotation is for a log that has grown too long to read at every start.
//! It is allowed only when every session is closed or abandoned and every
//! operation is terminal (`ROT-allowed`). The handoff is one rename, through
//! the journal's `Store::rotate`: the old generation is flushed and never
//! written again, not even during the rotation, so a rotation works at the
//! store's bound. The new generation's first records are the carried list
//! (`ROT-carried`), and nothing else is carried (`ROT-not-carried`):
//! command deduplication is not, because every command names its
//! generation and one for the old generation is `stale`.

use mitzo_journal::Storage;
use mitzo_journal::format::FILE_HEADER_LEN;

use super::{Diagnostic, Kernel};
use crate::admission::{Answer, Refusal};
use crate::ids::CommandId;
use crate::record::{Admitted, Digest, Receipt, Record, Step, Unit};
use crate::state::{SessionState, State};

impl<S: Storage> Kernel<S> {
    /// The owner's rotation (section 3.10). Interim, see r21 question:
    /// the note names no command and no refusal code for a rotation that is
    /// not allowed; it is refused `busy`. Nothing is written in the old
    /// generation, so no receipt is stored: a retry names the old generation
    /// and is `stale`.
    pub(super) fn rotate_store(
        &mut self,
        command: &CommandId,
        now: u64,
    ) -> Result<Answer, Refusal> {
        // `ROT-allowed`: every session closed or abandoned, and every
        // operation terminal: nothing dispatching at a provider, and nothing
        // `outcome_unknown` that the owner has not acknowledged. Interim,
        // see r21 question: a closed session whose markers are not recorded
        // removed is owed a clean-up that the carried list does not carry,
        // so it blocks a rotation too.
        let sessions_done = self.state.sessions.values().all(|s| match s.state {
            SessionState::Abandoned => true,
            SessionState::Closed => s.cleaned,
            _ => false,
        });
        let ops_done = self.state.ops.values().all(|o| o.state.is_terminal());
        // Revision 21 (section 3.5; `ROT-allowed`): no all-sessions grant is
        // live, so nothing about one needs carrying.
        let no_grant_all = self.state.grant_all.is_empty();
        if !sessions_done || !ops_done || !no_grant_all {
            return Err(Refusal::Busy);
        }
        let carried = self.carried_list(now);
        // The carried records, and the reserve the new generation will hold
        // from its first record (further starts, and what each carried
        // abandoned session keeps), must fit its capacity.
        let mut scratch = State::new(self.cfg.owner.clone());
        let mut size = FILE_HEADER_LEN;
        let first = self.log.next_position().0;
        for (i, step) in carried.iter().enumerate() {
            scratch.apply_step(
                &self.cfg.reserve,
                crate::ids::Position(first + i as u64),
                step,
            );
            size += mitzo_journal::record_size(step.encode().len() as u64);
        }
        let held = scratch.ledger.held(&self.cfg.reserve, 0);
        if size.saturating_add(held) > self.cfg.capacity {
            return Err(Refusal::Capacity);
        }
        let (_, start) = match self.log.rotate(&carried, self.cfg.capacity) {
            Ok(x) => x,
            Err(crate::log::RotateError::Capacity(why)) => {
                self.diagnose(Diagnostic {
                    stage: "rotation",
                    code: "capacity",
                    session: None,
                    detail: why,
                });
                return Err(Refusal::Capacity);
            }
            Err(crate::log::RotateError::Storage(why)) => {
                self.fail_stop(why);
                return Err(Refusal::StorageFailed);
            }
        };
        // Step R0 over the new generation, as a start would read it: the
        // state is the carried records', and nothing else.
        let self_test = self.state.self_test;
        let mut state = State::new(self.cfg.owner.clone());
        for (i, step) in carried.iter().enumerate() {
            state.apply_step(
                &self.cfg.reserve,
                crate::ids::Position(start.0 + i as u64),
                step,
            );
        }
        // The self-test's result holds for this epoch; it is recorded in the
        // old generation and is not carried, and the next start runs it again.
        state.self_test = self_test;
        // Section 3.7: one violation record for each provider in an epoch.
        // The epoch continues across the rotation, so its violations do too
        // (CEN-43138A4F408C).
        state.provider_violations = self
            .state
            .provider_violations
            .iter()
            .filter(|(_, epoch)| *epoch == self.epoch)
            .cloned()
            .collect();
        self.state = state;
        self.forget_generation();
        for (i, step) in carried.iter().enumerate() {
            self.observer
                .durable(crate::ids::Position(start.0 + i as u64), step);
        }
        Ok(Answer::Admitted(Receipt {
            command: command.clone(),
            at: start,
            admitted: Admitted::Applied,
        }))
    }

    /// `ROT-carried`: the closed list, written as the new generation's
    /// first records, one step each.
    fn carried_list(&self, now: u64) -> Vec<Step> {
        let mut records = vec![
            Record::StoreRotated {
                generation: self.log.generation().0 + 1,
                previous_digest: self.log.last_digest().unwrap_or(Digest([0; 32])),
            },
            Record::CarriedEpoch {
                epoch: self.epoch,
                next_session: self.state.next_session(),
            },
        ];
        for s in self.state.sessions.values() {
            if s.state == SessionState::Abandoned && !s.cleaned {
                records.push(Record::CarriedAbandoned {
                    session: s.id,
                    instance: s.instance,
                    launch: s.launch.clone(),
                    revision: s.revision,
                    policy: s.policy,
                });
            }
        }
        records.push(Record::CarriedBudget {
            cap: self.state.daily_cap,
            day: self.state.day.map(crate::budget::day_string),
            day_count: if self.state.day.is_some() {
                self.day_count()
            } else {
                0
            },
            unit: Unit::Requests,
        });
        records
            .into_iter()
            .map(|r| Step {
                owner: self.cfg.owner.clone(),
                epoch: self.epoch,
                at: now,
                command: self.command_id.clone(),
                records: vec![r],
            })
            .collect()
    }

    /// What the kernel keeps in memory about the old generation: every
    /// session in it is closed or abandoned and every operation terminal, so
    /// none of it is needed again.
    fn forget_generation(&mut self) {
        self.answered.clear();
        self.gates.clear();
        self.waiters.clear();
        self.allowed.clear();
        self.seen.clear();
        self.inband_open.clear();
        self.steer_queued.clear();
        self.last_started.clear();
        self.started_inputs.clear();
        self.sent_on.clear();
        self.budget.forget_sessions();
    }
}
