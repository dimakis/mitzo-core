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
//! | The store is near its bound | `storage_near_bound` | `storage.threshold` | A later threshold, or the owner's "Not needed" |
//! | The self-test failed | `self_test_failed` | `kernel.self_test {passed: false}` | `kernel.self_test {passed: true}` |
//!
//! The recovery hold is computed as the kernel computes it (`crates/kernel`,
//! `at_risk`), from what the log shows. Two things the log does not show,
//! stated so a reviewer can check them: whether a Mitzo tool's result was
//! returned to the harness or only recorded (case (d), row 12) is not
//! visible, so only a late reconciliation and a turn that did not complete
//! count for it; and the kernel's classification of a sub-agent start is not
//! on the wire, so it is recognised by Claude Code's tool names.
//!
//! Interpretations the kernel note leaves open: nothing in the log shows the
//! store's bound raised, and a rotation frees nothing (section 3.10), so a
//! storage threshold stands until a later one or the owner's dismissal; and
//! a refused model credential or a reached usage limit stands until the
//! session launches again or a turn completes, which shows the model
//! answering.
//!
//! A refused model credential names the account the session's launch used,
//! from `relay.credential_issued`, so that the owner knows where to sign in
//! again. It is resolved by a new launch: on the same account once he has
//! signed in again there, or on another account with a fresh context
//! (application spec, section 4.9).
//!
//! An ended session raises only its unknown outcomes: a close does not wait
//! for a Mitzo tool at its provider (rows 12 and 13), and the owner still
//! acknowledges it (row 19).

use std::collections::{BTreeMap, BTreeSet};

use mitzo_client_events::event::{
    BudgetRefusal, CredentialProfile, EffectClass, Locality, Mode, OpKind, Outcome, RevokeCause,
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
    /// Sessions that ended with nothing left that could raise an item: only
    /// their IDs are kept, so that a later event about one is ignored.
    #[serde(default)]
    ended: BTreeSet<SessionId>,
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
    /// The model account of its newest launch, by its label.
    account: Option<String>,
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
            account: None,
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
    /// It has a result: completed or failed, on time or by a late
    /// reconciliation (row 18).
    Result {
        failed: bool,
        reconciled: bool,
    },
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
}

/// Native tools that start a sub-agent. The kernel's `ToolSpec::held`
/// leaves a sub-agent start out of the recovery hold (section 5), and the
/// log records it as an ordinary effectful native call, so the gateway
/// recognises it by name: Claude Code's names, from its admission profile
/// (`crates/admission`, `ToolFunction::SubAgent`). The client wire does not
/// yet carry the kernel's classification; when it does, this list goes.
const SUBAGENT_TOOLS: &[&str] = &["Agent", "Task"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct OpFold {
    /// Its turn. A write's is the turn that was running, if one was, as
    /// information only: a write belongs to its session (section 4.7.1).
    turn: Option<TurnId>,
    tool: String,
    kind: OpKind,
    class: EffectClass,
    /// Counted by the recovery hold: effectful, and not a sub-agent start.
    held: bool,
    state: OpState,
    /// The provider's durable no-apply record (rows 12 and 18; R24): never
    /// at risk.
    not_applied: bool,
    /// Its `op.proposed`, which holds its arguments.
    proposed: Position,
    /// The record that last changed its state.
    changed: Mark,
    /// How its turn ended, and where, once it has. Never set for a write,
    /// which outlives the turn it was made in.
    turn_end: Option<(TurnEndReason, Mark)>,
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

    /// The later of two marks.
    fn later(self, other: Mark) -> Mark {
        if other.cursor > self.cursor {
            other
        } else {
            self
        }
    }
}

impl OpFold {
    /// A write to GitHub, held by its session's relay.
    fn is_write(&self) -> bool {
        self.kind == OpKind::Relay
    }

    /// Its at-risk position (section 5), from what the log shows. For a tool
    /// call it is computed as the kernel computes it (`crates/kernel`,
    /// `at_risk`).
    ///
    /// - (a) interrupted, outcome unknown or acknowledged: that record;
    /// - (b) failed, and its turn ended in any way but `completed`: the later
    ///   of the failure and the turn's end;
    /// - (c) still dispatching when its turn ended: the turn's end;
    /// - (d) a Mitzo tool's result reconciled late: that record; otherwise,
    ///   if its turn ended in any way but `completed`, the later of the
    ///   result and the turn's end. A result recorded and never returned to
    ///   the harness (row 12, "record only") is not visible in the log, so it
    ///   is not counted here.
    ///
    /// A write belongs to no turn, so (c) and (d) never apply to it, and (b)
    /// applies whenever it failed (section 4.7.1). The kernel's `at_risk`
    /// still reads the turn of a write that has one. It has to follow this
    /// rule from the change that lets it dispatch a write; before that, no
    /// write can be at risk.
    fn at_risk(&self) -> Option<Mark> {
        if !self.held || self.not_applied {
            return None;
        }
        let not_completed = self
            .turn_end
            .filter(|(reason, _)| *reason != TurnEndReason::Completed)
            .map(|(_, m)| m);
        match self.state {
            OpState::Interrupted | OpState::Unknown { .. } | OpState::Acknowledged => {
                Some(self.changed)
            }
            OpState::Dispatching => self.turn_end.map(|(_, m)| m),
            OpState::Result { failed, .. } if self.is_write() => failed.then_some(self.changed),
            OpState::Result { failed, reconciled } => {
                let b = failed
                    .then_some(not_completed)
                    .flatten()
                    .map(|m| m.later(self.changed));
                let d = if self.kind != OpKind::Kernel {
                    None
                } else if reconciled {
                    Some(self.changed)
                } else {
                    not_completed.map(|m| m.later(self.changed))
                };
                match (b, d) {
                    (Some(x), Some(y)) => Some(x.later(y)),
                    (x, None) => x,
                    (None, y) => y,
                }
            }
            _ => None,
        }
    }

    /// Whether a release up to `released` leaves it at risk.
    fn holds(&self, released: Option<Position>) -> bool {
        self.at_risk()
            .is_some_and(|m| released.is_none_or(|r| m.cursor > r))
    }

    /// Whether nothing can raise an item from it again, given `released`:
    /// its turn has ended (a write waits for none), its state is final, and
    /// no release leaves it at risk.
    fn finished(&self, released: Option<Position>) -> bool {
        (self.turn_end.is_some() || self.is_write())
            && matches!(
                self.state,
                OpState::Result { .. }
                    | OpState::Denied
                    | OpState::Cancelled
                    | OpState::Interrupted
                    | OpState::Acknowledged
            )
            && !self.holds(released)
    }

    /// Whether it can still raise an item after its session has ended: an
    /// outcome that is unknown, or a Mitzo tool still at its provider, which
    /// a close does not wait for and which can still end unknown (rows 12
    /// and 13). A write still dispatching is kept too: its relay's final
    /// report can leave its outcome unknown (row W6).
    fn outlives_session(&self) -> bool {
        matches!(self.state, OpState::Unknown { .. })
            || (self.kind != OpKind::Native && self.state == OpState::Dispatching)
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
    /// For a waiting approval: what the answer is about, for the gateway's
    /// own use ([`crate::phone_answers`]). Not sent to a device.
    #[serde(skip)]
    pub asked: Option<Asked>,
}

/// What an answer to a waiting approval is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The operation.
    pub op: OperationId,
    /// The approval.
    pub approval: ApprovalId,
    /// When it expires, in milliseconds since the Unix epoch.
    pub expires_at: u64,
    /// Where its `op.proposed` is.
    pub proposed: Position,
    /// The earlier operations whose warning approving it also clears (row
    /// 3a), in log order: the ones the approval names, and any other the
    /// log shows at risk up to it, because the release reaches them all.
    /// The kernel names only as many as fit its record.
    pub earlier: Vec<Earlier>,
}

/// An earlier operation that an approval also releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earlier {
    /// The operation.
    pub op: OperationId,
    /// Where its `op.proposed` is; `None` if this index does not have it.
    pub proposed: Option<Position>,
    /// Its state now, in words for the owner.
    pub state: &'static str,
}

impl OpState {
    /// For an operation at risk, what the owner is told of it.
    fn in_words(&self) -> &'static str {
        match self {
            Self::Dispatching => "still running",
            Self::Interrupted => "interrupted",
            Self::Unknown { .. } => "not known whether it ran",
            Self::Acknowledged => "not known whether it ran, which you have acknowledged",
            Self::Result { failed: true, .. } => "failed",
            Self::Result { failed: false, .. } => "finished, but its turn did not",
            // None of these is at risk.
            Self::Proposed
            | Self::Awaiting { .. }
            | Self::Denied
            | Self::Expired { .. }
            | Self::Cancelled => "not run",
        }
    }
}

/// What the approval of `op`, raised at `cursor`, is about.
fn asked(
    s: &SessionFold,
    op: &OperationId,
    approval: &ApprovalId,
    expires_at: u64,
    shown: &[OperationId],
    cursor: Position,
) -> Option<Asked> {
    let mut earlier: BTreeSet<&OperationId> = shown.iter().collect();
    if !shown.is_empty() {
        earlier.extend(
            s.ops
                .iter()
                .filter(|(_, o)| {
                    o.holds(s.released) && o.at_risk().is_some_and(|m| m.cursor <= cursor)
                })
                .map(|(id, _)| id),
        );
    }
    let mut earlier: Vec<Earlier> = earlier
        .into_iter()
        .map(|id| {
            let o = s.ops.get(id);
            Earlier {
                op: id.clone(),
                proposed: o.map(|o| o.proposed),
                state: o.map_or("not known", |o| o.state.in_words()),
            }
        })
        .collect();
    earlier.sort_by_key(|e| e.proposed);
    Some(Asked {
        op: op.clone(),
        approval: approval.clone(),
        expires_at,
        proposed: s.ops.get(op)?.proposed,
        earlier,
    })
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
            // A threshold stands until a later one replaces it. Nothing in
            // the log shows the bound raised, and a rotation frees nothing
            // (section 3.10), so the owner dismisses it ("Not needed") once
            // the bound is raised.
            Event::StorageThreshold(t) => {
                inst.storage = Some(mark.raise(t.percent));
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
        // A session that ended with nothing left to raise is gone for good.
        if self.ended.contains(sid) {
            return;
        }
        let s = self.sessions.entry(sid.clone()).or_default();
        if let Some(r) = e.session_revision {
            s.revision = r;
        }
        let live = s.lifecycle != Lifecycle::Ended;
        match &e.event {
            // After its session has ended only its operations move on: a
            // close does not wait for a Mitzo tool still at its provider,
            // which can still end unknown and need acknowledging.
            _ if !live && e.event.group() != mitzo_client_events::Group::Operation => {}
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
                let ops = std::mem::take(&mut s.ops)
                    .into_iter()
                    .filter(|(_, o)| o.outlives_session())
                    .collect();
                *s = SessionFold {
                    revision: s.revision,
                    lifecycle: Lifecycle::Ended,
                    ops,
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
            Event::RelayCredentialIssued(c) => {
                if c.profile == CredentialProfile::Model {
                    s.account = Some(c.label.clone());
                }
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
                let ended = |o: &&mut OpFold| !o.is_write() && o.turn.as_ref() == Some(&t.turn);
                for op in s.ops.values_mut().filter(ended) {
                    op.turn_end = Some((t.reason, mark));
                }
            }
            Event::OpProposed(p) => {
                let subagent =
                    p.kind == OpKind::Native && SUBAGENT_TOOLS.contains(&p.tool.as_str());
                s.ops.insert(
                    p.op.clone(),
                    OpFold {
                        turn: p.turn.clone(),
                        tool: p.tool.clone(),
                        kind: p.kind,
                        class: p.class,
                        held: p.class == EffectClass::Effectful && !subagent,
                        state: OpState::Proposed,
                        not_applied: false,
                        proposed: pos,
                        changed: mark,
                        turn_end: None,
                    },
                );
            }
            Event::OpAwaitingApproval(a) => set(s, &a.op, mark, |o| {
                o.state = OpState::Awaiting {
                    approval: a.approval.clone(),
                    expires_at: a.expires_at,
                    shown: a.shown.clone(),
                    since: at,
                    cursor: pos,
                };
            }),
            Event::OpDispatching(d) => set(s, &d.op, mark, |o| o.state = OpState::Dispatching),
            Event::OpCompleted(r) => set(s, &r.op, mark, |o| {
                o.state = OpState::Result {
                    failed: false,
                    reconciled: false,
                };
            }),
            Event::OpFailed(f) => set(s, &f.op, mark, |o| {
                o.state = OpState::Result {
                    failed: true,
                    reconciled: false,
                };
                o.not_applied = f.not_applied;
            }),
            Event::OpDenied(d) => set(s, &d.op, mark, |o| {
                o.state = if d.reason == mitzo_client_events::event::DenyReason::Expired {
                    OpState::Expired {
                        since: at,
                        cursor: pos,
                    }
                } else {
                    OpState::Denied
                };
            }),
            // Before dispatch, or taken back by the send gate before it left:
            // never sent either way.
            Event::OpCancelled(c) => set(s, &c.op, mark, |o| o.state = OpState::Cancelled),
            Event::OpInterrupted(r) => set(s, &r.op, mark, |o| o.state = OpState::Interrupted),
            Event::OpOutcomeUnknown(u) => set(s, &u.op, mark, |o| {
                o.state = OpState::Unknown {
                    reason: u.reason,
                    locality: u.locality,
                    since: at,
                    cursor: pos,
                };
            }),
            Event::OpUnknownAcknowledged(r) => {
                set(s, &r.op, mark, |o| o.state = OpState::Acknowledged);
            }
            Event::OpReconciled(r) => set(s, &r.op, mark, |o| {
                o.state = OpState::Result {
                    failed: r.outcome == Outcome::Failed,
                    reconciled: true,
                };
                o.not_applied = r.not_applied;
            }),
            _ => {}
        }
        // Bounded: an operation that can raise nothing again is dropped; so
        // is an ended session left with none, which only its ID remembers.
        let released = s.released;
        if s.lifecycle == Lifecycle::Ended {
            s.ops.retain(|_, o| o.outlives_session());
            if s.ops.is_empty() {
                self.sessions.remove(sid);
                self.ended.insert(sid.clone());
            }
        } else {
            s.ops.retain(|_, o| !o.finished(released));
        }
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
            // One item per threshold record, so that dismissing it after
            // raising the bound leaves a later threshold to be listed.
            let mut i = installation_item(
                ItemKind::StorageNearBound,
                "threshold",
                r.since,
                r.cursor,
                json!({"percent": r.what}),
                vec![
                    outside("raise_storage_bound", None),
                    application("not_needed"),
                ],
            );
            i.id = format!("{}:{}", ItemKind::StorageNearBound.as_str(), r.cursor);
            out.push(i);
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

fn set(s: &mut SessionFold, op: &OperationId, mark: Mark, f: impl FnOnce(&mut OpFold)) {
    if let Some(o) = s.ops.get_mut(op) {
        f(o);
        o.changed = mark;
    }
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
        asked: None,
    }
}

fn session_items(sid: &SessionId, s: &SessionFold, out: &mut Vec<Item>) {
    // An ended session raises only its unknown outcomes, which the owner
    // still acknowledges (row 19).
    let ended = s.lifecycle == Lifecycle::Ended;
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
        asked: None,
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
            } if !ended => {
                let a = approval.as_str();
                let mut waiting = item(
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
                        command(
                            json!({"method": "op.approve", "session": session, "op": op, "approval": a}),
                        ),
                        command(
                            json!({"method": "op.reject", "session": session, "op": op, "approval": a}),
                        ),
                    ],
                );
                waiting.asked = asked(s, op_id, approval, *expires_at, shown, *cursor);
                out.push(waiting);
            }
            OpState::Expired { since, cursor } if !ended => out.push(item(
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
    if ended {
        return;
    }
    let held: Vec<(&OperationId, Mark)> = s
        .ops
        .iter()
        .filter(|(_, o)| o.holds(s.released))
        .filter_map(|(id, o)| o.at_risk().map(|m| (id, m)))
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
                let mut resolve = match reason {
                    UpstreamRefusal::LimitReached => vec![outside("wait_for_reset", resets_at)],
                    UpstreamRefusal::CredentialRefused | UpstreamRefusal::CredentialExpired => {
                        vec![outside("sign_in_again", None)]
                    }
                    UpstreamRefusal::PermissionRefused => vec![],
                };
                resolve.push(command(
                    json!({"method": "session.restart", "session": session, "expect": expect}),
                ));
                resolve.push(command_needing(
                    json!({"method": "session.restart", "session": session, "expect": expect, "start": "fresh"}),
                    &["account"],
                ));
                let detail = json!({"resets_at": resets_at, "account": s.account});
                (reason.as_str(), detail, resolve)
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
