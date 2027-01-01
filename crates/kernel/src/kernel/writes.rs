//! Section 4.7.1, rows W1 and W1a: a session's relay holds a write, and the
//! kernel records it as one operation of that session or refuses it.
//!
//! A write held here stays `proposed`. Its decision, its release and what
//! its relay reports after that (rows W2 to W7) are not built, and no frame of
//! the control channel carries a [`Hold`] yet, so no running relay can reach
//! this. What ends every operation ends a held write too: a stop of its
//! session (row 10) and a kernel start (step R2, row W8).

use mitzo_journal::Storage;
use mitzo_relay_control::write::{Hold, HoldAnswer, HoldRefusal, WireBinding};
use serde_json::json;

use super::{Diagnostic, Kernel};
use crate::admission::Refusal;
use crate::ids::{InstanceNo, SessionId, ToolName};
use crate::network::{InstallationId, RepositoryId};
use crate::op::{EffectClass, OpId, OpKind, OpState};
use crate::policy::decide_write;
use crate::record::{Digest, Record, WriteProposal};
use crate::state::SessionState;

/// An hour, over which a session's writes are counted (section 4.7.2).
const HOUR_MS: u64 = 3_600_000;

/// How long before its expiry a credential is taken to have expired (section
/// 4.7.4).
const JUDGED_EARLY_MS: u64 = 60_000;

impl<S: Storage> Kernel<S> {
    /// Rows W1 and W1a: the relay of `session`'s launch `instance` holds a
    /// write, its body frozen and its client still connected.
    pub fn relay_hold(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        hold: &Hold,
        now: u64,
    ) -> HoldAnswer {
        match self.hold_write(session, instance, hold, now) {
            Ok(()) => HoldAnswer::Held,
            Err(reason) => {
                // Row W1a: nothing is recorded, and it is counted by reason.
                self.diagnose(Diagnostic {
                    stage: "row_w1a",
                    code: reason.code(),
                    session: Some(session),
                    detail: format!("request {}", hold.id),
                });
                HoldAnswer::Refused(reason)
            }
        }
    }

    /// Row W1, or the first reason of row W1a that applies, in its order.
    fn hold_write(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        hold: &Hold,
        now: u64,
    ) -> Result<(), HoldRefusal> {
        // Rule `CLOCK-first`. A kernel that is failing takes nothing.
        if self.live().is_err() || self.clock_for_relay(now).is_err() {
            return Err(HoldRefusal::GateClosed);
        }
        if !self.current_launch(session, instance, "hold") || !self.launch_live(session, "hold") {
            return Err(HoldRefusal::GateClosed);
        }
        if self.relay_finished(session, instance) {
            self.relay_diagnostic(session, "hold_after_finish", hold.id.to_string());
            return Err(HoldRefusal::GateClosed);
        }
        let binding = match self.read_binding(session, instance, hold) {
            Ok(binding) => binding,
            // As for an ask outside the channel's protocol: the relay has
            // failed, and its session stops (row S4).
            Err(why) => {
                self.relay_broke_protocol(session, why, now);
                return Err(HoldRefusal::GateClosed);
            }
        };
        if !self.gate_open(session) {
            return Err(HoldRefusal::GateClosed);
        }
        let Some(s) = self.state.sessions.get(&session) else {
            return Err(HoldRefusal::GateClosed);
        };
        if s.state != SessionState::Open {
            return Err(HoldRefusal::GateClosed);
        }
        let mode = s.mode;
        let github_expiry = s.github_expiry;
        let in_scope = s.network.as_ref().is_some_and(|grant| {
            grant.installation == InstallationId(binding.installation)
                && grant.may_write(RepositoryId(binding.repository))
        });

        let proposed = self.proposed_write(session, instance, hold, &binding);
        if self.over_body_caps(session, hold, &binding)
            || proposed.encoded_len() > proposed.bound(&self.cfg.reserve)
        {
            return Err(HoldRefusal::TooLarge);
        }
        if self.over_write_limits(session, hold, mode, now) {
            return Err(HoldRefusal::Limit);
        }
        let held: u64 = self.state.ops.values().map(|o| o.held_bytes()).sum();
        if held.saturating_add(binding.body.length) > self.cfg.writes.held_installation
            || !self.fits(std::slice::from_ref(&proposed), 0)
        {
            return Err(HoldRefusal::Capacity);
        }
        // A launch that was issued no GitHub credential has none to send a
        // write with, so it is refused as one that has expired.
        if github_expiry.is_none_or(|at| now.saturating_add(JUDGED_EARLY_MS) >= at) {
            return Err(HoldRefusal::CredentialExpired);
        }
        if !in_scope {
            return Err(HoldRefusal::OutOfScope);
        }
        match self.commit(vec![proposed], now) {
            Ok(_) => Ok(()),
            Err(Refusal::Capacity) => Err(HoldRefusal::Capacity),
            Err(e) => {
                self.relay_diagnostic(session, "hold_not_recorded", format!("{e:?}"));
                Err(HoldRefusal::GateClosed)
            }
        }
    }

    /// The hold's wire binding, if the hold is one a relay may send: a new
    /// request of this launch whose parts agree with each other.
    fn read_binding(
        &self,
        session: SessionId,
        instance: InstanceNo,
        hold: &Hold,
    ) -> Result<WireBinding, &'static str> {
        let binding = WireBinding::parse(&hold.binding).map_err(|e| e.code())?;
        if binding.request != hold.id || binding.launch != instance.0 {
            return Err("binding names another request");
        }
        // The policy reads the class, so a push's is not taken on trust.
        if !binding.allows(hold.class) {
            return Err("class does not fit the binding");
        }
        if self.on_protected_ref(session, &binding) {
            return Err("push to a protected ref");
        }
        if self
            .state
            .writes
            .contains_key(&(session, instance, hold.id))
        {
            return Err("request already held");
        }
        Ok(binding)
    }

    /// Whether a push has a command on a ref its grant protects. The relay
    /// refuses such a push and never holds it (`GRAM-protected-ref`).
    fn on_protected_ref(&self, session: SessionId, binding: &WireBinding) -> bool {
        let granted = self
            .state
            .sessions
            .get(&session)
            .and_then(|s| s.network.as_ref())
            .and_then(|grant| grant.repository(RepositoryId(binding.repository)));
        granted.is_some_and(|r| {
            let mut commands = binding.commands.iter().flatten();
            commands.any(|c| r.protected_refs.contains(&c.name))
        })
    }

    /// Row W1's record.
    fn proposed_write(
        &self,
        session: SessionId,
        instance: InstanceNo,
        hold: &Hold,
        binding: &WireBinding,
    ) -> Record {
        let s = &self.state.sessions[&session];
        // A session without a grant is refused before anything is recorded.
        let grant = s
            .network
            .as_ref()
            .map_or(Digest([0; 32]), |grant| grant.digest());
        let binding_digest = Digest::of(hold.binding.as_bytes());
        let class = hold.class.code();
        let args = json!({ "body": hold.shown.body, "title": hold.shown.title });
        // Section 4.7.3: the wire binding and the authority together.
        let canonical = json!({
            "binding": binding_digest,
            "class": class,
            "grant": grant,
            "installation": binding.installation,
            "policy": s.policy,
            "shown": args,
        });
        Record::OpProposed {
            op: OpId {
                generation: self.log.generation().0,
                n: self.state.next_op,
            },
            session,
            instance,
            turn: self.running_turn(session),
            op_kind: OpKind::R,
            tool: ToolName::new(class),
            tool_call: String::new(),
            args_digest: Digest::of(args.to_string().as_bytes()),
            args,
            digest: Digest::of(canonical.to_string().as_bytes()),
            class: EffectClass::Effectful,
            policy: s.policy,
            // Section 5: the recovery hold counts every write.
            held: Some(true),
            write: Some(Box::new(WriteProposal {
                class: hold.class,
                request: hold.id,
                repository: RepositoryId(binding.repository),
                installation: InstallationId(binding.installation),
                grant,
                body_len: binding.body.length,
                binding: hold.binding.clone(),
                binding_digest,
            })),
        }
    }

    /// The caps whose refusal is `too_large` (section 4.7.2): one body, the
    /// commands of one push, and all that the session's relay holds.
    fn over_body_caps(&self, session: SessionId, hold: &Hold, binding: &WireBinding) -> bool {
        let caps = &self.cfg.writes;
        let size = binding.body.length;
        let one = if hold.class.is_push() {
            caps.push_body
        } else {
            caps.api_body
        };
        let held: u64 = self
            .state
            .session_ops(session)
            .map(|o| o.held_bytes())
            .sum();
        size > one
            || binding.command_count() > caps.push_commands
            || held.saturating_add(size) > caps.held_session
    }

    /// The limits whose refusal is `limit` (sections 3.8 and 4.7.2): writes
    /// in the last hour, operations in flight, and, for a write that would be
    /// asked, pending approvals (as row 1a counts them).
    fn over_write_limits(
        &self,
        session: SessionId,
        hold: &Hold,
        mode: crate::record::Mode,
        now: u64,
    ) -> bool {
        let count = |wanted: &dyn Fn(&crate::state::Operation) -> bool| {
            self.state
                .session_ops(session)
                .filter(|o| wanted(o))
                .count()
        };
        // The hour slides: a write counts until an hour after it was
        // proposed, however it ended.
        let in_hour = count(&|o| {
            o.write
                .as_ref()
                .is_some_and(|w| w.proposed_at.saturating_add(HOUR_MS) > now)
        });
        let in_flight = count(&|o| !o.state.is_terminal());
        let pending = count(&|o| o.state == OpState::AwaitingApproval);
        let asks = decide_write(hold.class, mode).is_ask() || !self.uncovered(session).is_empty();
        in_hour >= self.cfg.writes.per_hour
            || in_flight >= self.cfg.max_in_flight
            || (asks && pending >= self.cfg.max_pending_approvals)
    }
}
