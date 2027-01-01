//! The fold against scripted logs: one fixture for each row of the kernel's
//! table of what needs the owner, each giving exactly one item with the
//! command that resolves it; what clears each; the recovery hold's cases;
//! and a fold stored part-way and continued giving the same list.

use mitzo_client_events::event::{
    BudgetCount, BudgetDay, BudgetRefusal, BudgetRefused, BudgetSession, BudgetUnit,
    CredentialProfile, DenyReason, DispatchTarget, EffectClass, Empty, Event, GrantRevoked,
    KernelSelfTest, Locality, Mode, OpAwaitingApproval, OpDenied, OpDispatching, OpFailed, OpKind,
    OpOutcomeUnknown, OpProposed, OpRef, RelayCredentialIssued, RelayUpstreamRefused, ResultMeta,
    RevokeCause, SessionModeChanged, SessionOpen, SessionOpening, SessionRecoveryReleased,
    SessionUnavailable, StartKind, StorageThreshold, TurnEndReason, TurnEnded, TurnStarted,
    UnavailableReason, UnknownReason, UpstreamRefusal,
};
use mitzo_client_events::fake::FakeSource;
use mitzo_client_events::{
    ApprovalId, Day, Digest, OperationId, Origin, Principal, SessionId, TurnId,
};
use mitzo_client_transport::wire::Command;
use serde_json::{Value, json};

use super::fold::{Earlier, Fold, Item, ItemGroup, ItemKind, Resolve};

fn digest(b: u8) -> Digest {
    Digest::new(format!("sha256:{}", format!("{b:02x}").repeat(32))).unwrap()
}

fn sid(s: u32) -> SessionId {
    SessionId::new(s.to_string()).unwrap()
}

fn turn(n: u32) -> TurnId {
    TurnId::new(format!("{n:032x}")).unwrap()
}

fn op(n: u32) -> OperationId {
    OperationId::new(format!("g1.{n}")).unwrap()
}

/// A scripted log over the event interface's in-memory source.
struct Log {
    src: FakeSource,
}

impl Log {
    fn new() -> Self {
        Self {
            src: FakeSource::new(1, 1_000_000),
        }
    }

    fn session(&self, s: u32, events: Vec<Event>) {
        self.src.advance_clock(1_000);
        self.src
            .append(events.into_iter().map(|e| (Some(sid(s)), e)).collect())
            .unwrap();
    }

    fn installation(&self, e: Event) {
        self.src.advance_clock(1_000);
        self.src.append(vec![(None, e)]).unwrap();
    }

    /// Session `s` opened in agent mode, with turn `t` running.
    fn open(&self, s: u32, t: u32) {
        self.session(
            s,
            vec![
                Event::SessionOpening(SessionOpening {
                    instance: 1,
                    backend: "macos-local".into(),
                    manifest_digest: digest(1),
                    launch_digest: digest(2),
                    instructions_digest: None,
                    mode: Mode::Agent,
                    overrides: vec![],
                    opened_by: Principal::Owner,
                    opened_for: None,
                    start_kind: StartKind::Resume,
                }),
                Event::SessionOpen(SessionOpen { instance: 1 }),
            ],
        );
        self.session(
            s,
            vec![Event::TurnStarted(TurnStarted {
                turn: turn(t),
                origin: Origin::Owner,
                from_steer: None,
                input_digest: digest(3),
                content: None,
            })],
        );
    }

    fn propose(&self, s: u32, t: u32, o: u32, class: EffectClass) {
        self.propose_as(s, t, o, "Bash", OpKind::Native, class);
    }

    fn propose_as(&self, s: u32, t: u32, o: u32, tool: &str, kind: OpKind, class: EffectClass) {
        self.session(
            s,
            vec![Event::OpProposed(OpProposed {
                op: op(o),
                turn: Some(turn(t)),
                instance: 1,
                tool_call_id: Some(format!("call-{o}")),
                tool: tool.into(),
                kind,
                class,
                policy_revision: 1,
                arguments_digest: digest(4),
                binding_digest: None,
                content: None,
            })],
        );
    }

    /// A push held by the session's relay, while turn `t` runs if one does.
    fn hold(&self, s: u32, t: Option<u32>, o: u32) {
        self.session(
            s,
            vec![Event::OpProposed(OpProposed {
                op: op(o),
                turn: t.map(turn),
                instance: 1,
                tool_call_id: None,
                tool: "R-push".into(),
                kind: OpKind::Relay,
                class: EffectClass::Effectful,
                policy_revision: 1,
                arguments_digest: digest(4),
                binding_digest: Some(digest(5)),
                content: None,
            })],
        );
    }

    fn unknown(&self, s: u32, o: u32, reason: UnknownReason, locality: Locality) {
        self.session(
            s,
            vec![Event::OpOutcomeUnknown(OpOutcomeUnknown {
                op: op(o),
                reason,
                locality,
            })],
        );
    }

    fn awaiting(&self, s: u32, o: u32, a: u32) {
        self.session(
            s,
            vec![Event::OpAwaitingApproval(OpAwaitingApproval {
                op: op(o),
                approval: ApprovalId::new(a.to_string()).unwrap(),
                expires_at: 9_000_000,
                shown: vec![],
            })],
        );
    }

    fn dispatching(&self, s: u32, o: u32) {
        self.session(
            s,
            vec![Event::OpDispatching(OpDispatching {
                op: op(o),
                policy_revision: 1,
                target: DispatchTarget::Instance(1),
                approval: None,
                deadline: None,
            })],
        );
    }

    fn turn_ended(&self, s: u32, t: u32, reason: TurnEndReason) {
        self.session(
            s,
            vec![Event::TurnEnded(TurnEnded {
                turn: turn(t),
                reason,
            })],
        );
    }

    fn fold(&self) -> Fold {
        let mut f = Fold::default();
        for e in self.src.all() {
            f.apply(&e);
        }
        f
    }

    fn items(&self) -> Vec<Item> {
        self.fold().items()
    }
}

/// Session 1 with one effectful operation waiting for approval 5.
fn approval_waiting() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.awaiting(1, 1, 5);
    l
}

/// The same approval, expired by the kernel. The turn goes on.
fn approval_expired() -> Log {
    let l = approval_waiting();
    l.session(
        1,
        vec![Event::OpDenied(OpDenied {
            op: op(1),
            reason: DenyReason::Expired,
            rule: None,
        })],
    );
    l
}

/// A read-only operation whose outcome is unknown: no recovery hold.
fn outcome_unknown() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::ReadOnly);
    l.dispatching(1, 1);
    l.session(
        1,
        vec![Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(1),
            reason: UnknownReason::NoResult,
            locality: Locality::Local,
        })],
    );
    l
}

/// An effectful operation still dispatching when its turn was cancelled:
/// case (c) of the hold.
fn recovery_hold() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    l
}

fn session_unavailable() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Completed);
    l.session(
        1,
        vec![Event::SessionUnavailable(SessionUnavailable {
            reason: UnavailableReason::NotQuiesced,
            marker_dir: "markers/1".into(),
        })],
    );
    l
}

fn cannot_take_turn() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Completed);
    l.session(
        1,
        vec![Event::GrantRevoked(GrantRevoked {
            cause: RevokeCause::Expiry,
        })],
    );
    l
}

fn model_access() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.session(
        1,
        vec![Event::RelayUpstreamRefused(RelayUpstreamRefused {
            reason: UpstreamRefusal::CredentialRefused,
            resets_at: None,
        })],
    );
    l
}

fn daily_cap() -> Log {
    let l = Log::new();
    l.open(1, 1);
    l.session(
        1,
        vec![Event::BudgetRefused(BudgetRefused {
            reason: BudgetRefusal::DailyCap,
        })],
    );
    l
}

fn storage_near_bound() -> Log {
    let l = Log::new();
    l.installation(Event::StorageThreshold(StorageThreshold { percent: 90 }));
    l
}

fn self_test_failed() -> Log {
    let l = Log::new();
    l.installation(Event::KernelSelfTest(KernelSelfTest {
        passed: false,
        failures: vec!["membership check".into()],
        unbound_ports: vec![],
    }));
    l
}

/// Every row's fixture, with its kind, in the kernel table's order.
fn fixtures() -> Vec<(ItemKind, Log)> {
    vec![
        (ItemKind::ApprovalWaiting, approval_waiting()),
        (ItemKind::ApprovalExpired, approval_expired()),
        (ItemKind::OutcomeUnknown, outcome_unknown()),
        (ItemKind::RecoveryHold, recovery_hold()),
        (ItemKind::SessionUnavailable, session_unavailable()),
        (ItemKind::CannotTakeTurn, cannot_take_turn()),
        (ItemKind::ModelAccess, model_access()),
        (ItemKind::DailyCap, daily_cap()),
        (ItemKind::StorageNearBound, storage_near_bound()),
        (ItemKind::SelfTestFailed, self_test_failed()),
    ]
}

/// A command as the owner would send it: the members the item `needs` are
/// given a value.
fn completed(command: &Value, needs: &[String]) -> Value {
    let mut c = command.clone();
    for n in needs {
        c[n] = match n.as_str() {
            "value" => json!(500),
            "account" => json!("other"),
            other => panic!("{other} is not a member an owner chooses here"),
        };
    }
    c
}

#[test]
fn each_row_of_the_kernel_table_gives_exactly_one_item_with_its_command() {
    let fixtures = fixtures();
    let kinds: Vec<ItemKind> = fixtures.iter().map(|(k, _)| *k).collect();
    assert_eq!(kinds, ItemKind::ALL, "one fixture for each row, in order");
    for (kind, log) in fixtures {
        let items = log.items();
        assert_eq!(items.len(), 1, "{kind:?}: {items:#?}");
        let item = &items[0];
        assert_eq!(item.kind, kind);
        assert_eq!(item.group, kind.group());
        assert!(!item.resolve.is_empty(), "{kind:?} says how it resolves");
        for r in &item.resolve {
            if let Resolve::Command { command, needs } = r {
                let c = completed(command, needs);
                let decoded: Result<Command, _> = serde_json::from_value(c.clone());
                assert!(
                    decoded.is_ok(),
                    "{kind:?}: {c} is a kernel command: {decoded:?}"
                );
            }
        }
        // A session's item names the revision a session command expects.
        if let Some(s) = &item.session {
            assert_eq!(s, &sid(1));
            let latest = log
                .src
                .all()
                .iter()
                .rev()
                .find_map(|e| e.session_revision)
                .unwrap();
            assert_eq!(item.session_revision, Some(latest), "{kind:?}");
        }
    }
}

#[test]
fn the_approval_item_carries_what_the_card_needs_and_no_content() {
    let item = &approval_waiting().items()[0];
    assert_eq!(item.id, "approval_waiting:1:g1.1");
    assert_eq!(item.reason, "awaiting_approval");
    assert_eq!(item.mode, Some(Mode::Agent));
    assert_eq!(item.detail["approval"], "5");
    assert_eq!(item.detail["tool"], "Bash");
    assert_eq!(item.detail["expires_at"], 9_000_000);
    let Resolve::Command { command, .. } = &item.resolve[0] else {
        panic!("approve first");
    };
    assert_eq!(
        command,
        &json!({"method": "op.approve", "session": "1", "op": "g1.1", "approval": "5"})
    );
    assert!(!serde_json::to_string(item).unwrap().contains("arguments"));
}

#[test]
fn an_answered_approval_leaves_the_list() {
    let l = approval_waiting();
    l.dispatching(1, 1);
    assert!(l.items().is_empty());
    let l = approval_waiting();
    l.session(
        1,
        vec![Event::OpDenied(OpDenied {
            op: op(1),
            reason: DenyReason::Approver,
            rule: None,
        })],
    );
    assert!(l.items().is_empty());
}

#[test]
fn an_expired_approval_stays_listed_after_its_turn_ends() {
    let l = approval_expired();
    l.turn_ended(1, 1, TurnEndReason::Completed);
    let items = l.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ItemKind::ApprovalExpired);
    assert_eq!(items[0].group, ItemGroup::Decision);
    assert_eq!(
        items[0].resolve,
        vec![
            Resolve::Application {
                action: "ask_again".into()
            },
            Resolve::Application {
                action: "not_needed".into()
            },
        ]
    );
}

#[test]
fn an_acknowledged_effectful_outcome_becomes_a_hold_until_released() {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.session(
        1,
        vec![Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(1),
            reason: UnknownReason::HarnessLost,
            locality: Locality::Local,
        })],
    );
    let kinds = |l: &Log| l.items().iter().map(|i| i.kind).collect::<Vec<_>>();
    assert_eq!(
        kinds(&l),
        vec![ItemKind::OutcomeUnknown, ItemKind::RecoveryHold]
    );
    l.session(1, vec![Event::OpUnknownAcknowledged(OpRef { op: op(1) })]);
    assert_eq!(kinds(&l), vec![ItemKind::RecoveryHold]);
    // The next effectful approval releases everything up to its position.
    let up_to = l.src.all().last().unwrap().position;
    l.session(
        1,
        vec![Event::SessionRecoveryReleased(SessionRecoveryReleased {
            op: op(2),
            up_to,
        })],
    );
    assert!(l.items().is_empty());
}

/// Approving releases every earlier operation at risk, and the kernel's
/// record names only as many as fit: the gateway finds the rest in the log,
/// so that none is released unseen. One already released, or one that came
/// to be at risk after the approval was raised, is not among them.
#[test]
fn an_approval_is_about_every_operation_it_releases() {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    let released = l.src.all().last().unwrap().position;
    l.session(
        1,
        vec![Event::SessionRecoveryReleased(SessionRecoveryReleased {
            op: op(9),
            up_to: released,
        })],
    );
    for o in [2, 3] {
        l.propose(1, o, o, EffectClass::Effectful);
        l.dispatching(1, o);
        l.turn_ended(1, o, TurnEndReason::Cancelled);
    }
    l.propose(1, 4, 4, EffectClass::Effectful);
    l.session(
        1,
        vec![Event::OpAwaitingApproval(OpAwaitingApproval {
            op: op(4),
            approval: ApprovalId::new("5").unwrap(),
            expires_at: 9_000_000,
            shown: vec![op(3)],
        })],
    );
    let asked = |l: &Log| {
        l.items()
            .into_iter()
            .find(|i| i.kind == ItemKind::ApprovalWaiting)
            .and_then(|i| i.asked)
            .expect("an approval waits")
    };
    let of = |l: &Log, n: u32| {
        l.src
            .all()
            .iter()
            .find(|e| matches!(&e.event, Event::OpProposed(p) if p.op == op(n)))
            .map(|e| e.position)
    };
    let a = asked(&l);
    assert_eq!((a.op, Some(a.proposed)), (op(4), of(&l, 4)));
    assert_eq!(a.expires_at, 9_000_000);
    let earlier = |n| Earlier {
        op: op(n),
        proposed: of(&l, n),
        state: "still running",
    };
    assert_eq!(a.earlier, [earlier(2), earlier(3)]);
    // An ordinary approval is about its own operation only.
    assert!(asked(&approval_waiting()).earlier.is_empty());
}

#[test]
fn a_late_failure_reopens_a_released_hold() {
    let l = recovery_hold();
    let up_to = l.src.all().last().unwrap().position;
    l.session(
        1,
        vec![Event::SessionRecoveryReleased(SessionRecoveryReleased {
            op: op(9),
            up_to,
        })],
    );
    assert!(l.items().is_empty());
    l.session(
        1,
        vec![Event::OpFailed(OpFailed {
            op: op(1),
            not_applied: false,
            result: ResultMeta {
                digest: digest(5),
                length: 1,
                truncated: false,
            },
            content: None,
        })],
    );
    let items = l.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ItemKind::RecoveryHold);
    assert_eq!(items[0].detail, json!({"ops": ["g1.1"]}));
}

#[test]
fn a_failure_in_a_completed_turn_is_not_at_risk_and_a_read_only_one_never_is() {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.session(
        1,
        vec![Event::OpFailed(OpFailed {
            op: op(1),
            not_applied: false,
            result: ResultMeta {
                digest: digest(5),
                length: 1,
                truncated: false,
            },
            content: None,
        })],
    );
    l.turn_ended(1, 1, TurnEndReason::Completed);
    assert!(l.items().is_empty());

    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::ReadOnly);
    l.dispatching(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    assert!(l.items().is_empty());
}

#[test]
fn what_clears_each_session_row() {
    // Containment retried: the session opens again.
    let l = session_unavailable();
    l.open(1, 2);
    assert!(l.items().is_empty());
    // A revoked session that is closing needs nothing more.
    let l = cannot_take_turn();
    l.session(1, vec![Event::SessionCloseRequested(Default::default())]);
    assert!(l.items().is_empty());
    // A refused credential clears on a completed turn.
    let l = model_access();
    l.turn_ended(1, 1, TurnEndReason::Completed);
    assert!(l.items().is_empty());
    // A spent budget clears when it is raised above what is spent.
    let l = Log::new();
    l.open(1, 1);
    let count = |n| {
        Event::BudgetCount(BudgetCount {
            day: Day::new("2026-12-17").unwrap(),
            unit: BudgetUnit::Requests,
            session_count: n,
            day_count: n,
        })
    };
    l.session(1, vec![count(10)]);
    l.session(
        1,
        vec![Event::BudgetRefused(BudgetRefused {
            reason: BudgetRefusal::SessionBudget,
        })],
    );
    assert_eq!(l.items()[0].reason, "session_budget");
    l.session(
        1,
        vec![Event::BudgetSession(BudgetSession {
            value: 10,
            unit: BudgetUnit::Requests,
        })],
    );
    assert_eq!(
        l.items().len(),
        1,
        "a budget no higher than spent is still spent"
    );
    l.session(
        1,
        vec![Event::BudgetSession(BudgetSession {
            value: 20,
            unit: BudgetUnit::Requests,
        })],
    );
    assert!(l.items().is_empty());
}

/// Each reason a provider refuses a session's requests has its own steps:
/// signing in again only where that is what helps, and another account
/// always. The account is that of the newest launch.
#[test]
fn a_provider_refusal_names_its_account_and_offers_what_helps() {
    let issued = |label: &str, profile| {
        Event::RelayCredentialIssued(RelayCredentialIssued {
            label: label.into(),
            kind: "anthropic-oauth".into(),
            profile,
            expiry: None,
            reenrolment: false,
            credential: None,
        })
    };
    for (reason, outside) in [
        (UpstreamRefusal::CredentialRefused, Some("sign_in_again")),
        (UpstreamRefusal::CredentialExpired, Some("sign_in_again")),
        (UpstreamRefusal::PermissionRefused, None),
        (UpstreamRefusal::LimitReached, Some("wait_for_reset")),
    ] {
        let l = Log::new();
        l.open(1, 1);
        l.session(
            1,
            vec![
                issued("first", CredentialProfile::Model),
                issued("second", CredentialProfile::Model),
                Event::RelayUpstreamRefused(RelayUpstreamRefused {
                    reason,
                    resets_at: None,
                }),
            ],
        );
        let items = l.items();
        assert_eq!(items.len(), 1, "{items:#?}");
        let item = &items[0];
        assert_eq!(item.detail["account"], "second");
        let said: Vec<&str> = item
            .resolve
            .iter()
            .filter_map(|r| match r {
                Resolve::Outside { action, .. } => Some(action.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(said, Vec::from_iter(outside), "{reason:?}");
        let expect = item.session_revision;
        assert!(
            item.resolve.contains(&Resolve::Command {
                command: json!({
                    "method": "session.restart", "session": "1", "expect": expect, "start": "fresh",
                }),
                needs: vec!["account".into()],
            }),
            "{reason:?}: {item:#?}"
        );
    }
}

#[test]
fn what_clears_each_installation_row() {
    let l = daily_cap();
    l.installation(Event::BudgetDay(BudgetDay {
        day: Day::new("2026-12-18").unwrap(),
        previous_count: 100,
    }));
    assert!(l.items().is_empty());
    let l = self_test_failed();
    l.installation(Event::KernelSelfTest(KernelSelfTest {
        passed: true,
        failures: vec![],
        unbound_ports: vec![],
    }));
    assert!(l.items().is_empty());
}

#[test]
fn a_closed_session_has_nothing_waiting() {
    let l = approval_expired();
    l.session(1, vec![Event::SessionClosed(Default::default())]);
    assert!(l.items().is_empty());
    // Nothing after the close brings it back.
    l.session(1, vec![Event::SessionCleanedUp(Default::default())]);
    assert!(l.items().is_empty());
}

#[test]
fn blocking_items_come_first_and_the_longest_waiting_first_within_a_group() {
    let l = Log::new();
    l.installation(Event::StorageThreshold(StorageThreshold { percent: 80 }));
    l.open(2, 2);
    l.propose(2, 2, 7, EffectClass::Effectful);
    l.awaiting(2, 7, 1);
    l.open(1, 1);
    l.propose(1, 1, 8, EffectClass::Effectful);
    l.awaiting(1, 8, 2);
    let ids: Vec<String> = l.items().into_iter().map(|i| i.id).collect();
    assert_eq!(
        ids,
        vec![
            "approval_waiting:2:g1.7",
            "approval_waiting:1:g1.8",
            "storage_near_bound:c1.1.0"
        ]
    );
}

#[test]
fn the_mode_follows_a_mode_change() {
    let l = approval_waiting();
    l.session(
        1,
        vec![Event::SessionModeChanged(SessionModeChanged {
            mode: Mode::Auto,
            policy_revision: 2,
        })],
    );
    assert_eq!(l.items()[0].mode, Some(Mode::Auto));
}

#[test]
fn a_fold_stored_part_way_and_continued_gives_the_same_list() {
    // Every fixture's log, one after another, in one log.
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.awaiting(1, 1, 5);
    l.open(2, 2);
    l.propose(2, 2, 2, EffectClass::Effectful);
    l.dispatching(2, 2);
    l.turn_ended(2, 2, TurnEndReason::Cancelled);
    l.installation(Event::StorageThreshold(StorageThreshold { percent: 90 }));
    l.open(3, 3);
    l.session(
        3,
        vec![Event::GrantRevoked(GrantRevoked {
            cause: RevokeCause::Owner,
        })],
    );
    let all = l.src.all();
    let whole = l.fold();
    for cut in 0..=all.len() {
        let mut f = Fold::default();
        for e in &all[..cut] {
            f.apply(e);
        }
        let stored = serde_json::to_string(&f).unwrap();
        let mut resumed: Fold = serde_json::from_str(&stored).unwrap();
        for e in &all[cut..] {
            resumed.apply(e);
        }
        assert_eq!(resumed, whole, "cut at {cut}");
        assert_eq!(resumed.items(), whole.items());
    }
    assert_eq!(whole.items().len(), 4);
}

fn kinds(l: &Log) -> Vec<ItemKind> {
    l.items().iter().map(|i| i.kind).collect()
}

fn failed_result(o: u32, not_applied: bool) -> Event {
    Event::OpFailed(OpFailed {
        op: op(o),
        not_applied,
        result: ResultMeta {
            digest: digest(5),
            length: 1,
            truncated: false,
        },
        content: None,
    })
}

fn release(l: &Log, s: u32, o: u32) {
    let up_to = l.src.all().last().unwrap().position;
    l.session(
        s,
        vec![Event::SessionRecoveryReleased(SessionRecoveryReleased {
            op: op(o),
            up_to,
        })],
    );
}

/// Centaur CEN-EAE6983B5B01: a close does not wait for a Mitzo tool still at
/// its provider, which can still end unknown and needs acknowledging.
#[test]
fn an_outcome_that_becomes_unknown_after_its_session_closed_is_listed() {
    let l = Log::new();
    l.open(1, 1);
    l.propose_as(1, 1, 1, "save_note", OpKind::Kernel, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Completed);
    l.session(1, vec![Event::SessionClosed(Default::default())]);
    assert!(
        l.items().is_empty(),
        "nothing yet: the tool is still at its provider"
    );
    l.session(
        1,
        vec![Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(1),
            reason: UnknownReason::Timeout,
            locality: Locality::External,
        })],
    );
    assert_eq!(
        kinds(&l),
        [ItemKind::OutcomeUnknown],
        "and no hold for an ended session"
    );
    let Resolve::Command { command, .. } = &l.items()[0].resolve[0] else {
        panic!("acknowledge");
    };
    assert_eq!(command["method"], "op.acknowledge");
    l.session(1, vec![Event::OpUnknownAcknowledged(OpRef { op: op(1) })]);
    assert!(l.items().is_empty());
    // Nothing is left to raise: only its ID is kept, and later events of it
    // bring nothing back.
    let stored = serde_json::to_value(l.fold()).unwrap();
    assert_eq!(stored["sessions"], json!({}));
    l.session(1, vec![Event::SessionCleanedUp(Default::default())]);
    assert!(l.items().is_empty());
}

/// Centaur CEN-DA7446BDAA4A (1): a sub-agent start is not held (the
/// kernel's `ToolSpec::held`), so an interrupted one raises no hold.
#[test]
fn an_interrupted_sub_agent_start_is_not_a_hold() {
    let l = Log::new();
    l.open(1, 1);
    l.propose_as(1, 1, 1, "Agent", OpKind::Native, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.session(1, vec![Event::OpInterrupted(OpRef { op: op(1) })]);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    assert!(l.items().is_empty());
}

/// Centaur CEN-DA7446BDAA4A (2): a failure the provider never applied is
/// never at risk (R24).
#[test]
fn a_failure_never_applied_is_not_a_hold() {
    let l = Log::new();
    l.open(1, 1);
    l.propose_as(1, 1, 1, "save_note", OpKind::Kernel, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.session(1, vec![failed_result(1, true)]);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    assert!(l.items().is_empty());
}

/// Centaur CEN-DA7446BDAA4A (3): case (b)'s at-risk position is the later
/// of the failure and the turn's end, so a release between them covers
/// nothing.
#[test]
fn a_release_between_a_failure_and_its_turns_end_does_not_cover_it() {
    let l = Log::new();
    l.open(1, 1);
    l.propose(1, 1, 1, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.session(1, vec![failed_result(1, false)]);
    release(&l, 1, 9);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    assert_eq!(kinds(&l), [ItemKind::RecoveryHold]);
}

/// Centaur CEN-DA7446BDAA4A (4): a Mitzo tool's result reconciled late is
/// case (d): at risk from the reconciliation, past an earlier release.
#[test]
fn a_late_reconciliation_of_a_mitzo_tool_reopens_the_hold() {
    let l = Log::new();
    l.open(1, 1);
    l.propose_as(1, 1, 1, "save_note", OpKind::Kernel, EffectClass::Effectful);
    l.dispatching(1, 1);
    l.session(
        1,
        vec![Event::OpOutcomeUnknown(OpOutcomeUnknown {
            op: op(1),
            reason: UnknownReason::Timeout,
            locality: Locality::External,
        })],
    );
    release(&l, 1, 9);
    assert_eq!(kinds(&l), [ItemKind::OutcomeUnknown]);
    l.session(
        1,
        vec![Event::OpReconciled(
            mitzo_client_events::event::OpReconciled {
                op: op(1),
                outcome: mitzo_client_events::event::Outcome::Completed,
                late: true,
                not_applied: false,
                result: ResultMeta {
                    digest: digest(5),
                    length: 1,
                    truncated: false,
                },
                content: None,
            },
        )],
    );
    assert_eq!(kinds(&l), [ItemKind::RecoveryHold]);
}

/// Centaur CEN-7CBA8E6930F6: a rotation frees nothing (section 3.10), so the
/// warning stands; the owner dismisses it, and each threshold is its own
/// item.
#[test]
fn a_storage_warning_outlasts_a_rotation_and_each_threshold_is_its_own_item() {
    let l = storage_near_bound();
    let first = l.items()[0].id.clone();
    l.installation(Event::StoreRotated(
        mitzo_client_events::event::StoreRotated {
            generation: 2,
            previous_digest: digest(9),
        },
    ));
    let items = l.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, first);
    assert!(items[0].resolve.contains(&Resolve::Application {
        action: "not_needed".into()
    }));
    l.installation(Event::StorageThreshold(StorageThreshold { percent: 95 }));
    assert_ne!(l.items()[0].id, first, "a later threshold is a new item");
}

#[test]
fn every_item_kind_has_a_wire_name_and_a_group() {
    for k in ItemKind::ALL {
        let wire = serde_json::to_value(k).unwrap();
        assert_eq!(wire, json!(k.as_str()));
    }
}

// ----- Writes: an operation of its session, not of a turn -----

#[test]
fn a_write_waits_for_its_answer_with_or_without_a_turn() {
    for t in [None, Some(1)] {
        let l = Log::new();
        l.open(1, 1);
        l.hold(1, t, 1);
        l.awaiting(1, 1, 5);
        l.turn_ended(1, 1, TurnEndReason::Cancelled);
        let items = l.items();
        assert_eq!(items.len(), 1, "{t:?}");
        assert_eq!(items[0].kind, ItemKind::ApprovalWaiting);
        assert_eq!(items[0].detail["tool"], "R-push");
        assert_eq!(items[0].detail["op_kind"], "relay");
        assert_eq!(items[0].detail["turn"], json!(t.map(turn)));
    }
}

/// Case (c) of the hold is about a turn's operations: a write still on its way
/// when the turn ends is not at risk for that.
#[test]
fn a_turns_end_does_not_put_a_write_at_risk() {
    let l = Log::new();
    l.open(1, 1);
    l.hold(1, Some(1), 1);
    l.dispatching(1, 1);
    l.turn_ended(1, 1, TurnEndReason::Cancelled);
    assert!(kinds(&l).is_empty());
}

/// Case (b) for a write: it counts whenever it failed, unless it was never
/// applied, and whatever became of the turn.
#[test]
fn a_failed_write_is_at_risk_until_released() {
    for (not_applied, held) in [(false, true), (true, false)] {
        let l = Log::new();
        l.open(1, 1);
        l.hold(1, Some(1), 1);
        l.dispatching(1, 1);
        l.turn_ended(1, 1, TurnEndReason::Completed);
        l.session(1, vec![failed_result(1, not_applied)]);
        let want: &[ItemKind] = if held { &[ItemKind::RecoveryHold] } else { &[] };
        assert_eq!(kinds(&l), want);
        // Nothing can raise an item from it again once it is covered.
        if held {
            release(&l, 1, 1);
            assert!(kinds(&l).is_empty());
        }
        let stored = serde_json::to_value(l.fold()).unwrap();
        assert_eq!(stored["sessions"]["1"]["ops"], json!({}), "let go");
    }
}

/// Row W7: the owner acknowledges a write whose outcome is unknown, also after
/// its session has closed.
#[test]
fn a_writes_unknown_outcome_is_listed_until_acknowledged() {
    let l = Log::new();
    l.open(1, 1);
    l.hold(1, None, 1);
    l.dispatching(1, 1);
    l.session(1, vec![Event::SessionClosed(Empty {})]);
    l.unknown(1, 1, UnknownReason::SessionStopped, Locality::Remote);
    let items = l.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ItemKind::OutcomeUnknown);
    assert_eq!(items[0].detail["locality"], "remote");
    l.session(1, vec![Event::OpUnknownAcknowledged(OpRef { op: op(1) })]);
    assert!(l.items().is_empty());
}
