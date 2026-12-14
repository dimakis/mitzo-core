//! A session's send gate (section 2, "Send gate"; section 3.9; row 29).
//!
//! External actions leave a session only through its gate, and only after
//! the step that authorises them is durable. The gate keeps **one queue per
//! destination**: order is kept within a destination, and one destination
//! never waits for another.
//!
//! An action is **queued** until the gate hands it to the transport. Handing
//! over ([`Gate::pump`]) and taking back ([`Gate::take_back`]) are both done
//! here, by the kernel's one thread, so each action gets exactly one of the
//! two: once the transport has taken it, it has **left the gate** and counts
//! as sent; while it is queued it can be taken back and is then never sent.
//!
//! The gate is not durable. After a restart every dispatched operation is
//! unknown (steps R3 and R4), which is the safe reading of both.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ids::{SessionId, TurnId};
use crate::op::OpId;
use crate::ports::{Delivery, Dest, HarnessAction, Outbound, ProviderAction, Transport};

fn steer_of(action: &Outbound) -> Option<TurnId> {
    match action {
        Outbound::Harness(HarnessAction::Steer { steer, .. }) => Some(*steer),
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct Item {
    /// The operation whose dispatch this action is (an allow or an invoke).
    /// Other actions (denies, prompts, interrupts, cancels) carry `None`.
    dispatch: Option<OpId>,
    action: Outbound,
}

/// One session's gate.
#[derive(Debug, Clone, Default)]
pub struct Gate {
    open: bool,
    queues: BTreeMap<Dest, VecDeque<Item>>,
    /// Dispatch actions that have left the gate, by operation.
    left: BTreeSet<OpId>,
    /// Invokes that have left, by operation, with their provider.
    left_invokes: BTreeMap<OpId, Dest>,
    /// Row T9: steers that have left since the kernel last asked.
    steers_left: Vec<TurnId>,
}

/// What closing the gate did with the cancels it owed (row 14).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Closed {
    /// Cancels handed over as the gate's last act.
    pub cancels_sent: Vec<OpId>,
    /// Cancels the destination could not take at once: dropped and counted.
    pub cancels_dropped: Vec<OpId>,
}

impl Gate {
    /// Open the gate (row S2).
    pub fn open(&mut self) {
        self.open = true;
    }

    /// Whether it is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Queue an action. A closed gate takes nothing.
    pub fn push(&mut self, dest: Dest, dispatch: Option<OpId>, action: Outbound) {
        if !self.open {
            return;
        }
        self.queues
            .entry(dest)
            .or_default()
            .push_back(Item { dispatch, action });
    }

    /// Whether `op`'s dispatch action is still queued.
    pub fn queued(&self, op: OpId) -> bool {
        self.queues
            .values()
            .any(|q| q.iter().any(|i| i.dispatch == Some(op)))
    }

    /// Whether `op`'s dispatch action has left the gate.
    pub fn has_left(&self, op: OpId) -> bool {
        self.left.contains(&op)
    }

    /// Row 29: take `op`'s dispatch action back, if it is still queued.
    /// Returns whether it was. Called in the step that removes its reason.
    pub fn take_back(&mut self, op: OpId) -> bool {
        let mut found = false;
        for q in self.queues.values_mut() {
            let before = q.len();
            q.retain(|i| i.dispatch != Some(op));
            found |= q.len() != before;
        }
        found
    }

    /// Row T9: whether `steer` is still queued.
    pub fn steer_queued(&self, steer: TurnId) -> bool {
        self.queues
            .values()
            .any(|q| q.iter().any(|i| steer_of(&i.action) == Some(steer)))
    }

    /// Row T9: take a steer back, if it is still queued. Returns whether it
    /// was. Handing over and taking back are one choice, as for row 29.
    pub fn take_back_steer(&mut self, steer: TurnId) -> bool {
        let mut found = false;
        for q in self.queues.values_mut() {
            let before = q.len();
            q.retain(|i| steer_of(&i.action) != Some(steer));
            found |= q.len() != before;
        }
        found
    }

    /// Row T9: the steers that have left since the last call.
    pub fn take_left_steers(&mut self) -> Vec<TurnId> {
        std::mem::take(&mut self.steers_left)
    }

    /// Forget an operation that is finished: its cancel is no longer owed.
    pub fn finished(&mut self, op: OpId) {
        self.left_invokes.remove(&op);
    }

    /// How many operations the gate remembers as having left.
    pub fn tracked(&self) -> usize {
        self.left.len() + self.left_invokes.len()
    }

    /// Forget everything about an operation that has reached a terminal
    /// state. No row asks again whether its action left: rows 1b, 20, 20a
    /// and 27 decide by the recorded state and result.
    pub fn forget(&mut self, op: OpId) {
        self.left.remove(&op);
        self.left_invokes.remove(&op);
    }

    /// Hand queued actions to the transport, in order, until a destination
    /// cannot take more. Returns the dispatch actions that left.
    pub fn pump(
        &mut self,
        session: SessionId,
        transport: &mut dyn Transport,
        only: Option<&Dest>,
    ) -> Vec<OpId> {
        let mut gone = Vec::new();
        if !self.open {
            return gone;
        }
        for (dest, q) in self.queues.iter_mut() {
            if only.is_some_and(|d| d != dest) {
                continue;
            }
            while let Some(item) = q.front() {
                match transport.try_send(session, dest, &item.action) {
                    Delivery::Full => break,
                    Delivery::Sent => {
                        let Some(item) = q.pop_front() else { break };
                        // A cancel that left is no longer owed at close.
                        if let Outbound::Provider(ProviderAction::Cancel { op }) = &item.action {
                            self.left_invokes.remove(op);
                        }
                        if let Some(steer) = steer_of(&item.action) {
                            self.steers_left.push(steer);
                        }
                        if let Some(op) = item.dispatch {
                            self.left.insert(op);
                            if let Outbound::Provider(ProviderAction::Invoke { .. }) = item.action {
                                self.left_invokes.insert(op, dest.clone());
                            }
                            gone.push(op);
                        }
                    }
                }
            }
        }
        gone
    }

    /// Close the gate (section 3.9). Every queued action is taken back; the
    /// caller has already recorded row 29 for each dispatch among them. As
    /// its last act the gate tries once to send a cancel for each invoke
    /// that had left (row 14). Closing never waits: a cancel the destination
    /// cannot take at once is dropped and counted.
    pub fn close(&mut self, session: SessionId, transport: &mut dyn Transport) -> Closed {
        let mut closed = Closed::default();
        if !self.open {
            return closed;
        }
        self.queues.clear();
        for (op, dest) in std::mem::take(&mut self.left_invokes) {
            let cancel = Outbound::Provider(ProviderAction::Cancel { op });
            match transport.try_send(session, &dest, &cancel) {
                Delivery::Sent => closed.cancels_sent.push(op),
                Delivery::Full => closed.cancels_dropped.push(op),
            }
        }
        self.open = false;
        closed
    }

    /// Section 3.10, fail-stop: close and drop everything, sending nothing.
    pub fn drop_all(&mut self) {
        self.queues.clear();
        self.left_invokes.clear();
        self.open = false;
    }

    /// The dispatch operations still queued, for row 29.
    pub fn queued_dispatches(&self) -> Vec<OpId> {
        self.queues
            .values()
            .flat_map(|q| q.iter().filter_map(|i| i.dispatch))
            .collect()
    }

    /// The dispatch operations queued for one destination.
    pub fn queued_for(&self, dest: &Dest) -> Vec<OpId> {
        self.queues
            .get(dest)
            .map(|q| q.iter().filter_map(|i| i.dispatch).collect())
            .unwrap_or_default()
    }
}
