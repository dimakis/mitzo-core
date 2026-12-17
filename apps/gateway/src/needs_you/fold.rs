//! The kernel rows of Needs you, as a pure fold of the kernel's events
//! (application spec, section 4.2; kernel design note, section 3.12, "What
//! needs the owner").
//!
//! [`Fold::apply`] takes the log's events in order and [`Fold::items`] gives
//! the list as of the last one. Nothing else goes in: the same events give
//! the same list, which is what lets the index be dropped and rebuilt.
//!
//! One kind of item for each row of the kernel's table:
//!
//! | Row | Kind | Raised by | Cleared by |
//! |---|---|---|---|
//! | An approval is waiting | `approval_waiting` | `op.awaiting_approval` | The operation's next record |
//! | An approval expired unseen | `approval_expired` | `op.denied {expired}` | The session closing |
//! | An outcome is unknown | `outcome_unknown` | `op.outcome_unknown` | `op.unknown_acknowledged`, `op.reconciled` |
//! | A recovery hold | `recovery_hold` | An effectful operation at risk (section 5) | `session.recovery_released` covering it |
//! | Could not be shown quiesced | `session_unavailable` | `session.unavailable` | The session's next lifecycle record |
//! | Cannot take a turn | `cannot_take_turn` | `grant.revoked` | The session closing, or a close requested |
//! | Credential, usage limit or budget | `model_access` | `budget.refused {session_budget}`, `relay.upstream_refused` | A budget above what is spent; for the others a new launch or a completed turn |
//! | The daily cap is reached | `daily_cap` | `budget.refused {daily_cap}` | `budget.day`, or `budget.cap` above the day's count or removed |
//! | The store is near its bound | `storage_near_bound` | `storage.threshold` | `store.rotated` |
//! | The self-test failed | `self_test_failed` | `kernel.self_test {passed: false}` | `kernel.self_test {passed: true}` |
//!
//! Interpretations the kernel note leaves open, stated so a reviewer can
//! check them: the recovery hold's case (d), a Mitzo tool result recorded
//! and never delivered, is not visible in the log and is not computed; a
//! storage threshold is taken as standing until a rotation; and a refused
//! model credential or a reached usage limit stands until the session
//! launches again or a turn completes, which shows the model answering.

use std::collections::BTreeMap;

use mitzo_client_events::event::{
    BudgetRefusal, Cancellation, EffectClass, Locality, Mode, OpKind, Outcome, RevokeCause,
    TurnEndReason, UnavailableReason, UnknownReason, UpstreamRefusal,
};
use mitzo_client_events::{
    ApprovalId, Event, LoggedEvent, OperationId, Position, SessionId, TurnId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The fold's state. Serialised as the derived index's stored form.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fold {
    sessions: BTreeMap<SessionId, SessionFold>,
    installation: InstallationFold,
}

/// When and where something was raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Raised<T> {
    what: T,
    /// The kernel's clock at the raising record, in milliseconds.
    since: u64,
    /// The raising record.
    cursor: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Lifecycle {
    Live,
    Unavailable,
    Ended,
}

/// Why a session's model requests are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Access {
    Budget,
    Upstream {
        reason: UpstreamRefusal,
        resets_at: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SessionFold {
    revision: u64,
    mode: Option<Mode>,
    lifecycle: Lifecycle,
    unavailable: Option<Raised<UnavailableReason>>,
    close_requested: bool,
    revoked: Option<Raised<RevokeCause>>,
    access: Option<Raised<Access>>,
    budget: Option<u64>,
    spent: u64,
    released: Option<Position>,
    ops: BTreeMap<OperationId, OpFold>,
}

impl Default for SessionFold {
    fn default() -> Self {
        Self {
            revision: 0,
            mode: None,
            lifecycle: Lifecycle::Live,
            unavailable: None,
            close_requested: false,
            revoked: None,
            access: None,
            budget: None,
            spent: 0,
            released: None,
            ops: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum OpState {
    Proposed,
    Awaiting {
        approval: ApprovalId,
        expires_at: u64,
        shown: Vec<OperationId>,
        since: u64,
        cursor: Position,
    },
    Dispatching,
    Completed,
    Failed,
    Denied,
    Expired {
        since: u64,
        cursor: Position,
    },
    Cancelled,
    Interrupted,
    Unknown {
        reason: UnknownReason,
        locality: Locality,
        since: u64,
        cursor: Position,
    },
    Acknowledged,
    Reconciled {
        outcome: Outcome,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct OpFold {
    turn: TurnId,
    tool: String,
    kind: OpKind,
    class: EffectClass,
    state: OpState,
    /// How its turn ended, once it has.
    turn_end: Option<TurnEndReason>,
    /// Its failure record, for case (b) of the hold.
    failed_at: Option<Mark>,
    /// Its at-risk position (section 5), while it is at risk.
    risk_at: Option<Mark>,
}

/// A record's place and the kernel's clock at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    cursor: Position,
    since: u64,
}

impl Mark {
    fn raise<T>(self, what: T) -> Raised<T> {
        Raised {
            what,
            since: self.since,
            cursor: self.cursor,
        }
    }
}

impl OpFold {
    /// Whether a release up to `released` leaves it at risk.
    fn holds(&self, released: Option<Position>) -> bool {
        self.class == EffectClass::Effectful
            && self
                .risk_at
                .is_some_and(|m| released.is_none_or(|r| m.cursor > r))
    }

    /// Whether nothing can raise an item from it again, given `released`.
    fn finished(&self, released: Option<Position>) -> bool {
        if self.turn_end.is_none() {
            return false;
        }
        match &self.state {
            OpState::Completed
            | OpState::Denied
            | OpState::Cancelled
            | OpState::Reconciled {
                outcome: Outcome::Completed,
            } => true,
            OpState::Failed
            | OpState::Reconciled {
                outcome: Outcome::Failed,
            }
            | OpState::Interrupted
            | OpState::Acknowledged => !self.holds(released),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct InstallationFold {
    self_test: Option<Raised<Vec<String>>>,
    storage: Option<Raised<u8>>,
    daily_cap: Option<Raised<()>>,
    cap: Option<u64>,
    day_count: u64,
}

/// The two groups of the list, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemGroup {
    /// Blocking an agent.
    Blocking,
    /// The owner's decision; nothing is blocked.
    Decision,
}

/// What an item is: one for each row of the kernel's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// An approval is waiting.
    ApprovalWaiting,
    /// An approval expired unseen.
    ApprovalExpired,
    /// An outcome is unknown.
    OutcomeUnknown,
    /// A session has a recovery hold.
    RecoveryHold,
    /// A session could not be shown quiesced.
    SessionUnavailable,
    /// A session cannot take a turn.
    CannotTakeTurn,
    /// The model credential, the usage limit or the session's budget.
    ModelAccess,
    /// The installation's daily cap is reached.
    DailyCap,
    /// The store is near its bound.
    StorageNearBound,
    /// The self-test failed.
    SelfTestFailed,
}

impl ItemKind {
    /// Every kind, in the kernel table's order.
    pub const ALL: &'static [Self] = &[
        Self::ApprovalWaiting,
        Self::ApprovalExpired,
        Self::OutcomeUnknown,
        Self::RecoveryHold,
        Self::SessionUnavailable,
        Self::CannotTakeTurn,
        Self::ModelAccess,
        Self::DailyCap,
        Self::StorageNearBound,
        Self::SelfTestFailed,
    ];

    /// Its wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApprovalWaiting => "approval_waiting",
            Self::ApprovalExpired => "approval_expired",
            Self::OutcomeUnknown => "outcome_unknown",
            Self::RecoveryHold => "recovery_hold",
            Self::SessionUnavailable => "session_unavailable",
            Self::CannotTakeTurn => "cannot_take_turn",
            Self::ModelAccess => "model_access",
            Self::DailyCap => "daily_cap",
            Self::StorageNearBound => "storage_near_bound",
            Self::SelfTestFailed => "self_test_failed",
        }
    }

    /// Its group.
    pub fn group(self) -> ItemGroup {
        match self {
            Self::ApprovalExpired | Self::RecoveryHold | Self::StorageNearBound => {
                ItemGroup::Decision
            }
            _ => ItemGroup::Blocking,
        }
    }
}

/// One way to resolve an item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Resolve {
    /// A kernel command. `command` is the command's body as on the wire
    /// (`method` and its members), complete but for the members named in
    /// `needs`, which the owner chooses. The device gives it its envelope.
    Command {
        /// The command's body.
        command: Value,
        /// Members the owner chooses, such as a budget's `value`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        needs: Vec<String>,
    },
    /// Something the application does (section 4.3): `ask_again` submits
    /// one standard turn; `not_needed` dismisses the item.
    Application {
        /// What.
        action: String,
    },
    /// Nothing the owner can command: wait, or act outside the kernel.
    Outside {
        /// What.
        action: String,
        /// Until when, in milliseconds since the Unix epoch, for a wait.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<u64>,
    },
}

/// One item of the list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Stable for as long as the item stands.
    pub id: String,
    /// Which row of the kernel's table.
    pub kind: ItemKind,
    /// Which group of the list.
    pub group: ItemGroup,
    /// Why, from a closed list: the kernel's own reason where it gives one.
    pub reason: String,
    /// When it started waiting, by the kernel's clock, in milliseconds.
    pub since: u64,
    /// The record that raised it.
    pub cursor: Position,
    /// The session, for a session's item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The session's revision as of the index's cursor, which a session
    /// command names as `expect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_revision: Option<u64>,
    /// The session's mode as of the index's cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    /// What the kernel recorded about it, without content.
    pub detail: Value,
    /// The ways to resolve it, the first being the usual one.
    pub resolve: Vec<Resolve>,
}

fn command(body: Value) -> Resolve {
    Resolve::Command {
        command: body,
        needs: Vec::new(),
    }
}

fn command_needing(body: Value, needs: &[&str]) -> Resolve {
    Resolve::Command {
        command: body,
        needs: needs.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn outside(action: &str, until: Option<u64>) -> Resolve {
    Resolve::Outside {
        action: action.to_owned(),
        until,
    }
}

fn application(action: &str) -> Resolve {
    Resolve::Application {
        action: action.to_owned(),
    }
}

impl Fold {
    /// Applies the log's next event.
    pub fn apply(&mut self, e: &LoggedEvent) {
        let (at, pos) = (e.at, e.position);
        let mark = Mark {
            cursor: pos,
            since: at,
        };
        // Installation events.
        let inst = &mut self.installation;
        match &e.event {
            Event::KernelSelfTest(t) => {
                inst.self_test = (!t.passed).then(|| mark.raise(t.failures.clone()));
                return;
            }
            Event::StorageThreshold(t) => {
                inst.storage = Some(mark.raise(t.percent));
                return;
            }
            Event::StoreRotated(_) => {
                inst.storage = None;
                return;
            }
            Event::BudgetDay(_) => {
                inst.daily_cap = None;
                inst.day_count = 0;
                return;
            }
            Event::BudgetCap(c) => {
                inst.cap = c.value;
                if c.value.is_none_or(|v| v > inst.day_count) {
                    inst.daily_cap = None;
                }
                return;
            }
            _ => {}
        }
        let Some(sid) = &e.session else {
            return;
        };
        let s = self.sessions.entry(sid.clone()).or_default();
        if let Some(r) = e.session_revision {
            s.revision = r;
        }
        if s.lifecycle == Lifecycle::Ended {
            return;
        }
        match &e.event {
            Event::SessionOpening(o) => {
                s.lifecycle = Lifecycle::Live;
                s.unavailable = None;
                s.mode = Some(o.mode);
                if matches!(s.access.map(|a| a.what), Some(Access::Upstream { .. })) {
                    s.access = None;
                }
            }
            Event::SessionOpen(_) | Event::SessionStopping(_) | Event::SessionQuiesced(_) => {
                s.lifecycle = Lifecycle::Live;
                s.unavailable = None;
            }
            Event::SessionUnavailable(u) => {
                s.lifecycle = Lifecycle::Unavailable;
                s.unavailable = Some(mark.raise(u.reason));
            }
            Event::SessionClosed(_) | Event::SessionAbandoned(_) => {
                *s = SessionFold {
                    revision: s.revision,
                    lifecycle: Lifecycle::Ended,
                    ..SessionFold::default()
                };
            }
            Event::SessionCloseRequested(_) => s.close_requested = true,
            Event::SessionModeChanged(m) => s.mode = Some(m.mode),
            Event::GrantRevoked(g) => s.revoked = Some(mark.raise(g.cause)),
            Event::BudgetRefused(b) => match b.reason {
                BudgetRefusal::SessionBudget => s.access = Some(mark.raise(Access::Budget)),
                BudgetRefusal::DailyCap => {
                    if self.installation.daily_cap.is_none() {
                        self.installation.daily_cap = Some(mark.raise(()));
                    }
                }
                // Not the owner's: the session is stopping, or the store
                // could not pay for the step (the storage row covers that).
                BudgetRefusal::GateClosed | BudgetRefusal::Capacity => {}
            },
            Event::RelayUpstreamRefused(r) => {
                s.access = Some(mark.raise(Access::Upstream {
                    reason: r.reason,
                    resets_at: r.resets_at,
                }));
            }
            Event::BudgetCount(c) => {
                s.spent = c.session_count;
                self.installation.day_count = c.day_count;
            }
            Event::BudgetSession(b) => {
                s.budget = Some(b.value);
                if s.access.map(|a| a.what) == Some(Access::Budget) && b.value > s.spent {
                    s.access = None;
                }
            }
            Event::SessionRecoveryReleased(r) => {
                s.released = Some(s.released.map_or(r.up_to, |p| p.max(r.up_to)));
            }
            Event::TurnEnded(t) => {
                if t.reason == TurnEndReason::Completed
                    && matches!(s.access.map(|a| a.what), Some(Access::Upstream { .. }))
                {
                    s.access = None;
                }
                for op in s.ops.values_mut().filter(|o| o.turn == t.turn) {
                    op.turn_end = Some(t.reason);
                    match op.state {
                        // Case (c): still dispatching when its turn ended.
                        OpState::Dispatching => op.risk_at = Some(mark),
                        // Case (b): failed, and the turn did not complete.
                        OpState::Failed
                        | OpState::Reconciled {
                            outcome: Outcome::Failed,
                        } if t.reason != TurnEndReason::Completed => op.risk_at = op.failed_at,
                        _ => {}
                    }
                }
            }
            Event::OpProposed(p) => {
                s.ops.insert(
                    p.op.clone(),
                    OpFold {
                        turn: p.turn.clone(),
                        tool: p.tool.clone(),
                        kind: p.kind,
                        class: p.class,
                        state: OpState::Proposed,
                        turn_end: None,
                        failed_at: None,
                        risk_at: None,
                    },
                );
            }
            Event::OpAwaitingApproval(a) => set(s, &a.op, |o| {
                o.state = OpState::Awaiting {
                    approval: a.approval.clone(),
                    expires_at: a.expires_at,
                    shown: a.shown.clone(),
                    since: at,
                    cursor: pos,
                };
            }),
            Event::OpDispatching(d) => set(s, &d.op, |o| o.state = OpState::Dispatching),
            Event::OpCompleted(r) => set(s, &r.op, |o| {
                o.state = OpState::Completed;
                o.risk_at = None;
            }),
            Event::OpFailed(f) => set(s, &f.op, |o| failed(o, OpState::Failed, mark)),
            Event::OpDenied(d) => set(s, &d.op, |o| {
                o.state = if d.reason == mitzo_client_events::event::DenyReason::Expired {
                    OpState::Expired {
                        since: at,
                        cursor: pos,
                    }
                } else {
                    OpState::Denied
                };
            }),
            Event::OpCancelled(c) => set(s, &c.op, |o| {
                o.state = OpState::Cancelled;
                // A dispatch the send gate took back was never sent.
                if matches!(c.cancellation, Cancellation::NotSent(_)) {
                    o.risk_at = None;
                }
            }),
            Event::OpInterrupted(r) => set(s, &r.op, |o| {
                o.state = OpState::Interrupted;
                o.risk_at = Some(mark);
            }),
            Event::OpOutcomeUnknown(u) => set(s, &u.op, |o| {
                o.state = OpState::Unknown {
                    reason: u.reason,
                    locality: u.locality,
                    since: at,
                    cursor: pos,
                };
                o.risk_at = Some(mark);
            }),
            Event::OpUnknownAcknowledged(r) => set(s, &r.op, |o| {
                o.state = OpState::Acknowledged;
                o.risk_at = Some(mark);
            }),
            Event::OpReconciled(r) => set(s, &r.op, |o| match r.outcome {
                Outcome::Completed => {
                    o.state = OpState::Reconciled {
                        outcome: Outcome::Completed,
                    };
                    o.risk_at = None;
                }
                Outcome::Failed => failed(
                    o,
                    OpState::Reconciled {
                        outcome: Outcome::Failed,
                    },
                    mark,
                ),
            }),
            _ => {}
        }
        // Bounded: an operation that can raise nothing again is dropped.
        let released = s.released;
        s.ops.retain(|_, o| !o.finished(released));
    }

    /// The list as of the last event applied: blocking first, then the
    /// owner's decisions; within each, the longest waiting first.
    pub fn items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for (sid, s) in &self.sessions {
            session_items(sid, s, &mut out);
        }
        let inst = &self.installation;
        if let Some(r) = &inst.self_test {
            out.push(installation_item(
                ItemKind::SelfTestFailed,
                "failed",
                r.since,
                r.cursor,
                json!({"failures": r.what}),
                vec![outside("repair_self_test", None)],
            ));
        }
        if let Some(r) = &inst.storage {
            out.push(installation_item(
                ItemKind::StorageNearBound,
                "threshold",
                r.since,
                r.cursor,
                json!({"percent": r.what}),
                vec![outside("raise_storage_bound", None)],
            ));
        }
        if let Some(r) = &inst.daily_cap {
            out.push(installation_item(
                ItemKind::DailyCap,
                BudgetRefusal::DailyCap.as_str(),
                r.since,
                r.cursor,
                json!({"cap": inst.cap, "day_count": inst.day_count}),
                vec![
                    command_needing(json!({"method": "budget.set_cap"}), &["value"]),
                    outside("wait_for_next_day", None),
                ],
            ));
        }
        out.sort_by(|a, b| (a.group, a.since, &a.id).cmp(&(b.group, b.since, &b.id)));
        out
    }
}

fn set(s: &mut SessionFold, op: &OperationId, f: impl FnOnce(&mut OpFold)) {
    if let Some(o) = s.ops.get_mut(op) {
        f(o);
    }
}

fn failed(o: &mut OpFold, state: OpState, mark: Mark) {
    o.state = state;
    o.failed_at = Some(mark);
    o.risk_at = match o.turn_end {
        Some(r) if r != TurnEndReason::Completed => Some(mark),
        _ => None,
    };
}

fn installation_item(
    kind: ItemKind,
    reason: &str,
    since: u64,
    cursor: Position,
    detail: Value,
    resolve: Vec<Resolve>,
) -> Item {
    Item {
        id: kind.as_str().to_owned(),
        kind,
        group: kind.group(),
        reason: reason.to_owned(),
        since,
        cursor,
        session: None,
        session_revision: None,
        mode: None,
        detail,
        resolve,
    }
}

fn session_items(sid: &SessionId, s: &SessionFold, out: &mut Vec<Item>) {
    if s.lifecycle == Lifecycle::Ended {
        return;
    }
    let item = |kind: ItemKind,
                key: &str,
                reason: &str,
                since: u64,
                cursor: Position,
                detail: Value,
                resolve: Vec<Resolve>| Item {
        id: format!("{}:{sid}{key}", kind.as_str()),
        kind,
        group: kind.group(),
        reason: reason.to_owned(),
        since,
        cursor,
        session: Some(sid.clone()),
        session_revision: Some(s.revision),
        mode: s.mode,
        detail,
        resolve,
    };
    let session = sid.as_str();
    let expect = s.revision;
    for (op_id, o) in &s.ops {
        let key = format!(":{op_id}");
        let op = op_id.as_str();
        match &o.state {
            OpState::Awaiting {
                approval,
                expires_at,
                shown,
                since,
                cursor,
            } => {
                let a = approval.as_str();
                out.push(item(
                    ItemKind::ApprovalWaiting,
                    &key,
                    "awaiting_approval",
                    *since,
                    *cursor,
                    json!({
                        "op": op, "approval": a, "turn": o.turn, "tool": o.tool,
                        "op_kind": o.kind.as_str(), "class": o.class.as_str(),
                        "expires_at": expires_at, "shown": shown,
                    }),
                    vec![
                        command(json!({"method": "op.approve", "session": session, "op": op, "approval": a})),
                        command(json!({"method": "op.reject", "session": session, "op": op, "approval": a})),
                    ],
                ));
            }
            OpState::Expired { since, cursor } => out.push(item(
                ItemKind::ApprovalExpired,
                &key,
                "expired",
                *since,
                *cursor,
                json!({"op": op, "turn": o.turn, "tool": o.tool, "class": o.class.as_str()}),
                vec![application("ask_again"), application("not_needed")],
            )),
            OpState::Unknown {
                reason,
                locality,
                since,
                cursor,
            } => out.push(item(
                ItemKind::OutcomeUnknown,
                &key,
                reason.as_str(),
                *since,
                *cursor,
                json!({"op": op, "turn": o.turn, "tool": o.tool, "locality": locality.as_str()}),
                vec![command(
                    json!({"method": "op.acknowledge", "session": session, "op": op}),
                )],
            )),
            _ => {}
        }
    }
    let held: Vec<(&OperationId, Mark)> = s
        .ops
        .iter()
        .filter(|(_, o)| o.holds(s.released))
        .filter_map(|(id, o)| o.risk_at.map(|m| (id, m)))
        .collect();
    if let Some(first) = held.iter().map(|(_, m)| *m).min_by_key(|m| m.cursor) {
        let ops: Vec<&str> = held.iter().map(|(id, _)| id.as_str()).collect();
        out.push(item(
            ItemKind::RecoveryHold,
            "",
            "at_risk",
            first.since,
            first.cursor,
            json!({"ops": ops}),
            vec![outside("answer_next_effectful_approval", None)],
        ));
    }
    if let Some(r) = &s.unavailable {
        out.push(item(
            ItemKind::SessionUnavailable,
            "",
            r.what.as_str(),
            r.since,
            r.cursor,
            json!({}),
            vec![
                command(json!({"method": "session.retry_containment", "session": session, "expect": expect})),
                command(json!({"method": "session.abandon", "session": session, "expect": expect})),
            ],
        ));
    }
    if let Some(r) = &s.revoked
        && !s.close_requested
    {
        out.push(item(
            ItemKind::CannotTakeTurn,
            "",
            "revoked",
            r.since,
            r.cursor,
            json!({"cause": r.what.as_str()}),
            vec![command(
                json!({"method": "session.close", "session": session, "expect": expect}),
            )],
        ));
    }
    if let Some(r) = &s.access {
        let (reason, detail, resolve) = match r.what {
            Access::Budget => (
                BudgetRefusal::SessionBudget.as_str(),
                json!({"budget": s.budget, "spent": s.spent}),
                vec![command_needing(
                    json!({"method": "budget.set_session", "session": session, "expect": expect}),
                    &["value"],
                )],
            ),
            Access::Upstream { reason, resets_at } => {
                let restart = command(
                    json!({"method": "session.restart", "session": session, "expect": expect}),
                );
                let resolve = if reason == UpstreamRefusal::LimitReached {
                    vec![outside("wait_for_reset", resets_at), restart]
                } else {
                    vec![restart]
                };
                (reason.as_str(), json!({"resets_at": resets_at}), resolve)
            }
        };
        out.push(item(
            ItemKind::ModelAccess,
            "",
            reason,
            r.since,
            r.cursor,
            detail,
            resolve,
        ));
    }
}
