//! Section 3.2's operation rows, the send gate (section 3.9) and the turn
//! rows T1 to T8, each test named for its row.

mod common;

use common::{
    APPROVAL_EXPIRY, CANCEL_DEADLINE, NATIVE_DEADLINE, PROVIDER_DEADLINE, Rig, provider, receipt,
};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{SessionId, TurnId};
use mitzo_kernel::op::{
    CancelCause, DenyReason, OpState, QueryAnswer, TurnCancelCause, TurnEndReason, TurnState,
    UnknownReason,
};
use mitzo_kernel::ports::{
    DenyCode, Dest, HarnessAction, HarnessEvent, ProviderAction, ProviderMsg,
};
use mitzo_kernel::record::{Mode, Record};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Refusal};
use serde_json::json;

/// An open session with the provider connected and a running turn.
fn ready() -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "do it");
    (rig, s, t)
}

fn cancelled(reason: CancelCause) -> OpState {
    OpState::Cancelled { reason }
}

// ---- Rows 1, 1a and 1b ---------------------------------------------------

#[test]
fn row_1_a_native_proposal_is_recorded_and_row_4_allows_it() {
    let (mut rig, s, t) = ready();
    // Row T1: the prompt is written as one frame under the turn's
    // identifier (section 3.5, the origin rule).
    let id = mitzo_harness::InputId::new(t.to_string()).unwrap();
    let frames = mitzo_harness::frame::render(
        &id,
        &[mitzo_harness::InputPart {
            origin: mitzo_harness::Origin::Owner,
            text: "do it".into(),
        }],
    )
    .unwrap();
    assert!(
        rig.harness_sent()
            .contains(&HarnessAction::Prompt { input: t, frames })
    );
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert_eq!(rig.allows("c1"), 1);
    let kinds = rig.kinds();
    let p = kinds.iter().position(|k| k == "op.proposed").unwrap();
    assert_eq!(kinds[p + 1], "op.dispatching");
}

#[test]
fn row_1a_denies_with_a_stable_reason_and_records_nothing() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // No running turn.
    rig.hook(s, "c1", "Bash");
    // A tool the manifest does not name.
    rig.turn(s, "x");
    rig.hook(s, "c2", "mcp__other__thing");
    assert!(rig.kernel.state().ops.is_empty());
    let reasons: Vec<DenyCode> = rig
        .harness_sent()
        .into_iter()
        .filter_map(|a| match a {
            HarnessAction::Answer { reason, .. } => reason,
            _ => None,
        })
        .collect();
    assert_eq!(reasons, [DenyCode::NoRunningTurn, DenyCode::UnknownTool]);
}

#[test]
fn row_1a_limit_on_pending_approvals() {
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    for i in 0..4 {
        rig.hook(s, &format!("c{i}"), "Bash");
    }
    rig.hook(s, "c4", "Bash");
    assert!(rig.kernel.state().proposals.len() == 4);
    assert!(rig.harness_sent().contains(&HarnessAction::Answer {
        tool_call: "c4".into(),
        report: mitzo_kernel::op::ReportKind::Hook,
        allow: false,
        reason: Some(DenyCode::Limit),
    }));
}

#[test]
fn row_1a_a_message_from_an_old_instance_is_not_accepted() {
    let (mut rig, s, _) = ready();
    let old = rig.instance(s);
    let stale = mitzo_kernel::ids::InstanceNo(old.0 + 1);
    rig.kernel
        .harness(
            s,
            stale,
            HarnessEvent::Hook {
                tool_call: "c1".into(),
                tool: mitzo_kernel::ids::ToolName::new("Bash"),
                args: json!({}),
            },
            rig.now,
        )
        .unwrap();
    assert!(rig.kernel.state().ops.is_empty());
    assert!(
        rig.kernel
            .diagnostics()
            .iter()
            .any(|d| d.code == "stale_instance")
    );
}

#[test]
fn row_1b_the_permission_request_after_the_hook_gets_the_same_allow() {
    let (mut rig, s, _) = ready();
    rig.hook(s, "c1", "Bash");
    rig.permission(s, "c1", "Bash");
    assert_eq!(rig.allows("c1"), 2);
    assert_eq!(rig.kernel.state().ops.len(), 1);
    // A second report of a kind already seen is denied and counted.
    rig.hook(s, "c1", "Bash");
    assert_eq!(rig.denies("c1"), 1);
}

#[test]
fn row_1b_a_report_waiting_on_an_approval_gets_the_approvals_answer() {
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    rig.permission(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    assert_eq!(rig.allows("c1"), 0);
    receipt(rig.approve(s, op));
    assert_eq!(rig.allows("c1"), 2);
}

#[test]
fn row_1b_a_contradicting_report_is_a_protocol_violation() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    rig.ev(
        s,
        HarnessEvent::Permission {
            tool_call: "c1".into(),
            tool: mitzo_kernel::ids::ToolName::new("Bash"),
            args: json!({"cmd": "rm -rf"}),
        },
    );
    // Row 26.
    assert_eq!(
        rig.op_state(op),
        OpState::OutcomeUnknown {
            reason: UnknownReason::ProtocolViolation
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(
        rig.kinds()
            .contains(&"adapter.protocol_violation".to_owned())
    );
}

#[test]
fn section_2_hook_and_permission_for_a_mitzo_tool_are_allowed_and_create_no_operation() {
    let (mut rig, s, _) = ready();
    rig.hook(s, "k1", "search");
    rig.permission(s, "k1", "search");
    assert!(rig.kernel.state().ops.is_empty());
    assert_eq!(rig.allows("k1"), 2);
    // The in-band call is the proposal.
    rig.inband(s, "k1", "search");
    let op = rig.op(s, "k1");
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert!(matches!(
        rig.provider_sent().last(),
        Some(ProviderAction::Invoke { session, deadline, .. })
            if *session == s && *deadline == rig.now + PROVIDER_DEADLINE
    ));
}

// ---- Rows 2 to 11 ----------------------------------------------------------

#[test]
fn row_2_a_policy_deny_is_recorded_and_answered() {
    let (mut rig, s, _) = ready();
    // `POL-N-edit-outside`: an edit with no path inside the write roots.
    rig.hook(s, "c1", "Edit");
    let op = rig.op(s, "c1");
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Policy
        }
    );
    assert_eq!(rig.denies("c1"), 1);
}

#[test]
fn rows_3_and_6_ask_then_approve_dispatches() {
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    assert_eq!(rig.invokes(), 0);
    receipt(rig.approve(s, op));
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert_eq!(rig.invokes(), 1);
}

#[test]
fn row_5_a_disconnected_provider_is_provider_unavailable() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.turn(s, "x");
    rig.inband(s, "k1", "search");
    let op = rig.op(s, "k1");
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::ProviderUnavailable
        }
    );
    assert_eq!(rig.denies("k1"), 1);
}

#[test]
fn row_7_an_approval_is_revalidated_at_its_answer() {
    // Under the version 1 table no mode or override change turns an asked
    // operation into a deny (see r21 question), so row 7 is reached by
    // another failed revalidation: the provider has gone.
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.provider_msg(ProviderMsg::Lost).expect("lost");
    receipt(rig.approve(s, op));
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::ProviderUnavailable
        }
    );
    assert_eq!(rig.invokes(), 0);
}

#[test]
fn row_8_a_rejection_denies() {
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    let a = rig.approval(op);
    receipt(rig.send(json!({"method": "op.reject", "session": s, "op": op, "approval": a})));
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Approver
        }
    );
}

#[test]
fn row_9_an_approval_expires_and_stays_listable() {
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    let t0 = rig.now;
    rig.at(t0 + APPROVAL_EXPIRY - 1);
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    rig.at(t0 + APPROVAL_EXPIRY);
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
    // What was asked stays readable, from the log: a finished operation's
    // arguments are not kept in memory (revision 24).
    let asked = rig.events.steps().into_iter().find_map(|(_, st)| {
        st.records.into_iter().find_map(|r| match r {
            mitzo_kernel::Record::OpProposed { op: o, args, .. } if o == op => Some(args),
            _ => None,
        })
    });
    assert_eq!(asked, Some(json!({"cmd": "c1"})));
}

/// Sections 3.8 and 4.6: the configured expiry is capped at the hold the
/// manifest's admission showed to work. Configured longer than the hold, an
/// approval still expires at the hold.
#[test]
fn row_9_the_expiry_is_capped_at_the_manifests_admitted_hold() {
    const HOLD: u64 = APPROVAL_EXPIRY / 4;
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.manifests.insert(
            common::HARNESS.to_owned(),
            mitzo_kernel::ports::Manifest::new(
                common::manifest(),
                std::collections::BTreeMap::from([(
                    common::ACCOUNT_KIND.to_owned(),
                    [common::MODEL.to_owned()].into(),
                )]),
                mitzo_kernel::ports::Capabilities {
                    interrupt_stops_tools: true,
                    ..Default::default()
                },
                common::tools(),
                HOLD,
            ),
        );
    });
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "do it");
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    let t0 = rig.now;
    rig.at(t0 + HOLD - 1);
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    rig.at(t0 + HOLD);
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
}

/// A hold longer than the configured expiry does not lengthen it: the
/// expiry is the policy value, and the hold only caps it.
#[test]
fn row_9_a_longer_hold_does_not_lengthen_the_configured_expiry() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.manifests.insert(
            common::HARNESS.to_owned(),
            mitzo_kernel::ports::Manifest::new(
                common::manifest(),
                std::collections::BTreeMap::from([(
                    common::ACCOUNT_KIND.to_owned(),
                    [common::MODEL.to_owned()].into(),
                )]),
                mitzo_kernel::ports::Capabilities {
                    interrupt_stops_tools: true,
                    ..Default::default()
                },
                common::tools(),
                APPROVAL_EXPIRY * 10,
            ),
        );
    });
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "do it");
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    let t0 = rig.now;
    rig.at(t0 + APPROVAL_EXPIRY - 1);
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    rig.at(t0 + APPROVAL_EXPIRY);
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
}

/// A kernel whose shell has its own expiry, `bash_ms`, and whose manifest's
/// admitted hold is `hold_ms`; every other tool keeps the default.
fn per_tool(bash_ms: u64, hold_ms: u64) -> Rig {
    Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.approval_expiry_by_tool =
            std::collections::BTreeMap::from([(mitzo_kernel::ids::ToolName::new("Bash"), bash_ms)]);
        c.manifests.insert(
            common::HARNESS.to_owned(),
            mitzo_kernel::ports::Manifest::new(
                common::manifest(),
                std::collections::BTreeMap::from([(
                    common::ACCOUNT_KIND.to_owned(),
                    [common::MODEL.to_owned()].into(),
                )]),
                mitzo_kernel::ports::Capabilities {
                    interrupt_stops_tools: true,
                    ..Default::default()
                },
                common::tools(),
                hold_ms,
            ),
        );
    })
}

/// Section 3.8 (note section 14.22): a tool's own expiry replaces the
/// default for that tool only. In Agent the shell and an effectful Mitzo
/// tool both ask; the shell expires at its value, the other at the default.
#[test]
fn row_9_a_tools_own_expiry_replaces_the_default_for_that_tool() {
    const BASH: u64 = APPROVAL_EXPIRY / 3;
    let mut rig = per_tool(BASH, APPROVAL_EXPIRY * 10);
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "do it");
    rig.set_mode(s, Mode::Agent);
    let t0 = rig.now;
    rig.hook(s, "c1", "Bash");
    rig.inband(s, "c2", "post");
    let (bash, post) = (rig.op(s, "c1"), rig.op(s, "c2"));
    rig.at(t0 + BASH - 1);
    assert_eq!(rig.op_state(bash), OpState::AwaitingApproval);
    rig.at(t0 + BASH);
    assert_eq!(
        rig.op_state(bash),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
    assert_eq!(rig.op_state(post), OpState::AwaitingApproval);
    rig.at(t0 + APPROVAL_EXPIRY - 1);
    assert_eq!(rig.op_state(post), OpState::AwaitingApproval);
    rig.at(t0 + APPROVAL_EXPIRY);
    assert_eq!(
        rig.op_state(post),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
}

/// A tool's own expiry is capped at the admitted hold, like the default.
#[test]
fn row_9_a_tools_own_expiry_is_capped_at_the_hold() {
    const HOLD: u64 = APPROVAL_EXPIRY / 2;
    let mut rig = per_tool(APPROVAL_EXPIRY * 10, HOLD);
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "do it");
    rig.set_mode(s, Mode::Agent);
    let t0 = rig.now;
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    rig.at(t0 + HOLD - 1);
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    rig.at(t0 + HOLD);
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
}

/// A per-tool expiry naming a tool no admitted manifest has is refused
/// before the log is read (section 3.8).
#[test]
fn a_per_tool_expiry_for_an_unknown_tool_is_refused_at_the_start() {
    let (backend, handle) = mitzo_kernel::fake::FakeBackend::new();
    let (transport, _) = mitzo_kernel::fake::FakeTransport::new();
    let mut cfg = common::config(common::ROOMY);
    cfg.approval_expiry_by_tool =
        std::collections::BTreeMap::from([(mitzo_kernel::ids::ToolName::new("Bsah"), 1_000)]);
    let started = mitzo_kernel::Kernel::start(
        mitzo_journal::sim::SimStorage::new(),
        mitzo_kernel::log::DataDirLock::simulated(),
        mitzo_journal::FailStop::isolated(),
        cfg,
        mitzo_kernel::Ports {
            backend: Box::new(backend),
            observer: Box::new(mitzo_kernel::fake::Recorder::default()),
            transport: Box::new(transport),
            random: Box::new(mitzo_kernel::fake::FakeRandom::default()),
            custodian: Box::new(handle.custodian()),
        },
        1_000,
    );
    match started {
        Err(mitzo_kernel::StartError::Config(why)) => assert!(why.contains("Bsah"), "{why}"),
        Err(e) => panic!("refused for another reason: {e}"),
        Ok(_) => panic!("a start with an unknown tool's expiry was admitted"),
    }
}

#[test]
fn row_10_a_withdrawal_or_a_cancel_cancels_a_pending_approval() {
    let (mut rig, s, t) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    rig.hook(s, "c2", "Bash");
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "c1".into(),
        },
    );
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        cancelled(CancelCause::Withdrawn)
    );
    receipt(rig.cancel(s, t));
    assert_eq!(
        rig.op_state(rig.op(s, "c2")),
        cancelled(CancelCause::TurnCancelled)
    );
}

#[test]
fn row_11_a_late_or_mismatched_answer_is_stale_and_writes_nothing() {
    let (mut rig, s, _) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    let a = rig.approval(op);
    let steps = rig.events.steps().len();
    let wrong =
        rig.send(json!({"method": "op.approve", "session": s, "op": op, "approval": a + 7}));
    assert_eq!(wrong, Err(Refusal::Stale));
    assert_eq!(rig.events.steps().len(), steps);
    // Rule `CLOCK-first` (revision 20): an answer after the expiry time meets
    // row 9's record, written before it is judged, and is stale.
    rig.now += APPROVAL_EXPIRY;
    assert_eq!(rig.approve(s, op), Err(Refusal::Stale));
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::Expired
        }
    );
    assert_eq!(rig.events.steps().len(), steps + 1, "only row 9's record");
    assert_eq!(rig.allows("c1"), 0);
    rig.at(rig.now);
    let late = rig.send(json!({"method": "op.reject", "session": s, "op": op, "approval": a}));
    assert_eq!(late, Err(Refusal::Stale));
}

// ---- Rows 12 to 14, 18 and 28: Mitzo tools at a provider -----------------

#[test]
fn row_12_a_result_is_recorded_and_returned_on_the_in_band_call() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "search");
    let op = rig.op(s, "k1");
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "found".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::Completed);
    assert!(rig.harness_sent().contains(&HarnessAction::InBandResult {
        call: "k1".into(),
        ok: true,
        content: "found".into(),
        truncated: false,
    }));
}

#[test]
fn row_12_a_result_is_bounded_and_marked_cut() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "search");
    let op = rig.op(s, "k1");
    let big = "x".repeat(200 * 1024);
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: big,
        not_applied: false,
    })
    .unwrap();
    assert!(rig.harness_sent().iter().any(|a| matches!(
        a,
        HarnessAction::InBandResult { truncated: true, content, .. } if content.len() == 64 * 1024
    )));
}

#[test]
fn row_13_the_deadline_makes_a_sent_invoke_unknown_and_row_18_reconciles_it() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.at(rig.now + PROVIDER_DEADLINE);
    assert_eq!(
        rig.op_state(op),
        OpState::OutcomeUnknown {
            reason: UnknownReason::Timeout
        }
    );
    assert!(
        rig.harness_sent()
            .contains(&HarnessAction::InBandUnknown { call: "k1".into() })
    );
    // Row 18: a late result from the named provider.
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: false,
        content: "late".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::Failed);
    assert!(rig.kinds().contains(&"op.reconciled".to_owned()));
}

#[test]
fn row_13_an_invalid_provider_message_is_unknown_violation_once_and_dropped() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    rig.inband(s, "k2", "post");
    let (a, b) = (rig.op(s, "k1"), rig.op(s, "k2"));
    rig.provider_msg(ProviderMsg::Invalid {
        op: None,
        detail: "garbage".into(),
    })
    .unwrap();
    for op in [a, b] {
        assert_eq!(
            rig.op_state(op),
            OpState::OutcomeUnknown {
                reason: UnknownReason::ProviderProtocol
            }
        );
    }
    assert_eq!(rig.transport.dropped(), vec![(provider(), common::CONN)]);
    rig.connect();
    rig.provider_msg(ProviderMsg::Invalid {
        op: None,
        detail: "again".into(),
    })
    .unwrap();
    let violations = rig
        .kinds()
        .iter()
        .filter(|k| *k == "provider.protocol_violation")
        .count();
    assert_eq!(violations, 1, "once for a provider in an epoch");
}

/// Rows 12, 13 and 18: `not_applied` goes with a failure only. A success that
/// carries it is an invalid message, for the operation it names and no other.
#[test]
fn row_13_a_success_said_to_be_not_applied_is_an_invalid_message() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    rig.inband(s, "k2", "post");
    let (a, b) = (rig.op(s, "k1"), rig.op(s, "k2"));
    let contradiction = |op| ProviderMsg::Result {
        op,
        ok: true,
        content: "done".into(),
        not_applied: true,
    };
    rig.provider_msg(contradiction(a)).unwrap();
    let unknown = OpState::OutcomeUnknown {
        reason: UnknownReason::ProviderProtocol,
    };
    assert_eq!(rig.op_state(a), unknown);
    assert_eq!(rig.op_state(b), OpState::Dispatching);
    assert!(
        rig.kinds()
            .contains(&"provider.protocol_violation".to_owned())
    );
    assert_eq!(rig.transport.dropped(), vec![(provider(), common::CONN)]);
    // Row 18: it does not reconcile an unknown outcome either.
    rig.connect();
    rig.provider_msg(contradiction(a)).unwrap();
    assert_eq!(rig.op_state(a), unknown);
    assert!(!rig.kinds().contains(&"op.reconciled".to_owned()));
}

#[test]
fn row_14_a_cancel_follows_the_invoke_and_the_operation_stays_dispatching() {
    let (mut rig, s, t) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    receipt(rig.cancel(s, t));
    let sent = rig.provider_sent();
    let i = sent
        .iter()
        .position(|a| matches!(a, ProviderAction::Invoke { .. }))
        .unwrap();
    assert_eq!(sent[i + 1], ProviderAction::Cancel { op });
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    // Row 12 ends it, whatever the turn did.
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::Completed);
}

#[test]
fn row_14_a_withdrawn_in_band_call_is_cancelled_and_its_result_only_recorded() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "k1".into(),
        },
    );
    assert!(rig.provider_sent().contains(&ProviderAction::Cancel { op }));
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::Completed);
    assert!(
        !rig.harness_sent()
            .iter()
            .any(|a| matches!(a, HarnessAction::InBandResult { .. }))
    );
}

#[test]
fn row_14_closing_the_gate_never_waits_for_a_provider_that_stopped_reading() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.full(Dest::Provider(provider()), true);
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(
        rig.kernel
            .diagnostics()
            .iter()
            .any(|d| d.code == "cancel_dropped")
    );
    assert_eq!(rig.op_state(op), OpState::Dispatching);
}

#[test]
fn row_28_after_a_restart_the_provider_is_asked_and_answers_are_bounded() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    let mut rig = rig.restart().expect("restarts");
    // Step R4.
    assert_eq!(
        rig.op_state(op),
        OpState::OutcomeUnknown {
            reason: UnknownReason::KernelRestart
        }
    );
    rig.connect();
    assert_eq!(rig.provider_sent(), vec![ProviderAction::Query { op }]);
    for _ in 0..5 {
        rig.provider_msg(ProviderMsg::QueryAnswer {
            op,
            answer: QueryAnswer::StillRunning,
        })
        .unwrap();
    }
    let answers = rig
        .kinds()
        .iter()
        .filter(|k| *k == "op.query_answer")
        .count();
    assert_eq!(answers, 3, "at most the configured number");
    assert_eq!(rig.kernel.state().ops[&op].queries, 3);
    // Row 18 still reconciles it.
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "it ran".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::Completed);
    let _ = s;
}

#[test]
fn row_28_still_running_is_asked_again_at_the_next_connection_not_on_a_timer() {
    let (mut rig, s, _) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.at(rig.now + PROVIDER_DEADLINE);
    rig.transport.clear();
    rig.provider_msg(ProviderMsg::QueryAnswer {
        op,
        answer: QueryAnswer::StillRunning,
    })
    .unwrap();
    rig.at(rig.now + 60_000);
    assert_eq!(rig.provider_sent(), vec![], "no timer");
    rig.connect();
    assert_eq!(rig.provider_sent(), vec![ProviderAction::Query { op }]);
}

// ---- Rows 15 to 17 and 19 to 27, 30: native tools --------------------------

#[test]
fn row_15_a_result_completes_or_fails() {
    let (mut rig, s, _) = ready();
    rig.hook(s, "c1", "Bash");
    rig.hook(s, "c2", "Bash");
    rig.tool_result(s, "c1", false);
    rig.tool_result(s, "c2", true);
    assert_eq!(rig.op_state(rig.op(s, "c1")), OpState::Completed);
    assert_eq!(rig.op_state(rig.op(s, "c2")), OpState::Failed);
}

#[test]
fn row_16_an_error_after_a_cancel_is_interrupted_and_row_t5_keeps_the_session_open() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    receipt(rig.cancel(s, t));
    assert!(
        rig.harness_sent()
            .contains(&HarnessAction::Interrupt { turn: t })
    );
    rig.tool_result(s, "c1", true);
    assert_eq!(rig.op_state(rig.op(s, "c1")), OpState::Interrupted);
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn row_16a_and_t6_no_result_by_the_cancel_deadline_stops_the_session() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    receipt(rig.cancel(s, t));
    rig.at(rig.now + CANCEL_DEADLINE);
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::NoResult
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn row_17_a_turn_that_ends_without_a_native_result_stops_the_session() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    rig.turn_result(s, t, false);
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::NoResult
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(
        rig.kinds()
            .contains(&"adapter.protocol_violation".to_owned())
    );
}

#[test]
fn row_19_an_unknown_outcome_blocks_the_next_turn_until_acknowledged() {
    let (mut rig, s, t) = ready();
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.at(rig.now + PROVIDER_DEADLINE);
    rig.turn_result(s, t, false);
    let rev = rig.rev(s);
    assert_eq!(
        rig.send(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "next"})),
        Err(Refusal::OutcomeUnknown)
    );
    receipt(rig.send(json!({"method": "op.acknowledge", "session": s, "op": op})));
    assert_eq!(rig.op_state(op), OpState::UnknownAcknowledged);
    assert_eq!(
        rig.send(json!({"method": "op.acknowledge", "session": s, "op": op})),
        Ok(Answer::NoEffect)
    );
    rig.turn(s, "next");
    // Row 27: acknowledged is final; a late result is dropped and counted.
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "late".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), OpState::UnknownAcknowledged);
}

#[test]
fn row_20_an_identical_repeat_is_nothing_and_a_contradiction_stops_the_session() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    rig.tool_result(s, "c1", false);
    let steps = rig.events.steps().len();
    rig.tool_result(s, "c1", false);
    assert_eq!(rig.events.steps().len(), steps);
    // Revision 20: a harness instance that contradicts its own recorded
    // result breaks the protocol; the session stops (section 3.7; row S4).
    rig.tool_result(s, "c1", true);
    let n = rig
        .kinds()
        .iter()
        .filter(|k| *k == "adapter.protocol_violation")
        .count();
    assert_eq!(n, 1);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
    assert_eq!(rig.op_state(rig.op(s, "c1")), OpState::Completed);
}

#[test]
fn row_20a_an_error_echo_of_a_refusal_is_expected_and_a_success_stops() {
    let (mut rig, s, _) = ready();
    rig.hook(s, "c1", "Edit");
    rig.tool_result(s, "c1", true);
    assert_eq!(rig.session(s).state, SessionState::Open);
    rig.hook(s, "c2", "Edit");
    rig.tool_result(s, "c2", false);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn rows_20b_and_21_withdrawals_after_the_fact_are_counted() {
    let (mut rig, s, _) = ready();
    rig.hook(s, "c1", "Bash");
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "c1".into(),
        },
    );
    assert_eq!(rig.op_state(rig.op(s, "c1")), OpState::Dispatching);
    rig.tool_result(s, "c1", false);
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "c1".into(),
        },
    );
    assert_eq!(rig.op_state(rig.op(s, "c1")), OpState::Completed);
    let counted = rig
        .kernel
        .diagnostics()
        .iter()
        .filter(|d| d.code == "withdraw_counted")
        .count();
    assert_eq!(counted, 2);
}

#[test]
fn row_22_a_lost_instance_makes_native_work_unknown() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    rig.ev(s, HarnessEvent::Exited);
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::HarnessLost
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn row_23_the_native_deadline_cancels_the_turn_and_pauses_for_approvals() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    rig.set_mode(s, Mode::Agent);
    let t0 = rig.now;
    rig.at(t0 + 1_000);
    rig.inband(s, "k1", "post");
    // Paused while an approval is open.
    rig.at(t0 + NATIVE_DEADLINE + 5_000);
    assert_eq!(rig.turn_state(t), TurnState::Running);
    let op = rig.op(s, "k1");
    receipt(rig.approve(s, op));
    // 1 000 ms ran before the pause; the rest runs out now.
    rig.at(rig.now + NATIVE_DEADLINE - 1_000);
    assert!(matches!(
        rig.turn_state(t),
        TurnState::Cancelling {
            cause: TurnCancelCause::OpDeadline,
            ..
        }
    ));
}

#[test]
fn row_23_a_sub_agent_start_has_no_native_deadline() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "a1", "Task");
    rig.at(rig.now + 10 * NATIVE_DEADLINE);
    assert_eq!(rig.turn_state(t), TurnState::Running);
}

#[test]
fn row_24_a_revocation_makes_native_work_unknown_and_nothing_is_sent_after() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::Revoked
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    // Section 3.4: nothing leaves after the revocation's receipt.
    let sent = rig.transport.sent().len();
    rig.kernel
        .transport_ready(s, &Dest::Harness)
        .expect("ready");
    rig.hook(s, "c2", "Bash");
    rig.at(rig.now + 100_000);
    assert_eq!(rig.transport.sent().len(), sent);
}

#[test]
fn row_25_close_cancels_the_turn_then_stops_and_closes() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    assert!(matches!(
        rig.turn_state(t),
        TurnState::Cancelling {
            cause: TurnCancelCause::Close,
            ..
        }
    ));
    rig.tool_result(s, "c1", true);
    rig.turn_result(s, t, true);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    let i = rig.instance(s);
    rig.kernel
        .containment_returned(s, i, mitzo_kernel::ports::ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Closed);
}

#[test]
fn row_26_an_invalid_harness_message_stops_the_session() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    rig.ev(
        s,
        HarnessEvent::Invalid {
            detail: "???".into(),
        },
    );
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::ProtocolViolation
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
}

#[test]
fn row_30_a_relay_failure_makes_native_work_unknown() {
    let (mut rig, s, _) = ready();
    rig.hook(s, "c1", "Bash");
    rig.kernel.relay_failed(s, rig.now).unwrap();
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        OpState::OutcomeUnknown {
            reason: UnknownReason::SessionStopped
        }
    );
}

// ---- Row 29: queued or sent, one choice --------------------------------------

#[test]
fn row_29_a_provider_that_stopped_reading_past_the_deadline_is_not_sent_never_unknown() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Provider(provider()), true);
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.at(rig.now + PROVIDER_DEADLINE);
    assert_eq!(rig.op_state(op), cancelled(CancelCause::Deadline));
    assert!(rig.kinds().iter().all(|k| k != "op.outcome_unknown"));
    // The provider reads again: the invoke never leaves.
    rig.full(Dest::Provider(provider()), false);
    rig.kernel
        .transport_ready(s, &Dest::Provider(provider()))
        .unwrap();
    assert_eq!(rig.invokes(), 0);
    assert!(rig.harness_sent().contains(&HarnessAction::InBandNotRun {
        call: "k1".into(),
        reason: DenyCode::Cancelled
    }));
}

#[test]
fn row_29_an_allow_queued_at_a_cancel_never_leaves() {
    let (mut rig, s, t) = ready();
    rig.full(Dest::Harness, true);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    receipt(rig.cancel(s, t));
    assert_eq!(rig.op_state(op), cancelled(CancelCause::TurnCancelled));
    rig.full(Dest::Harness, false);
    rig.kernel.transport_ready(s, &Dest::Harness).unwrap();
    assert_eq!(rig.allows("c1"), 0);
    // The deny goes before the interrupt.
    let sent = rig.harness_sent();
    let deny = sent
        .iter()
        .position(|a| matches!(a, HarnessAction::Answer { allow: false, .. }))
        .unwrap();
    let int = sent
        .iter()
        .position(|a| matches!(a, HarnessAction::Interrupt { .. }))
        .unwrap();
    assert!(deny < int);
}

#[test]
fn row_29_a_withdrawal_while_queued_is_not_sent() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Harness, true);
    rig.hook(s, "c1", "Bash");
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "c1".into(),
        },
    );
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        cancelled(CancelCause::Withdrawn)
    );
}

#[test]
fn row_29_a_lost_provider_connection_takes_back_a_queued_invoke() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Provider(provider()), true);
    rig.inband(s, "k1", "post");
    rig.provider_msg(ProviderMsg::Lost).unwrap();
    assert_eq!(
        rig.op_state(rig.op(s, "k1")),
        cancelled(CancelCause::ProviderDisconnected)
    );
}

#[test]
fn row_29_the_end_of_a_turn_takes_back_a_queued_allow_and_row_t2_completes() {
    let (mut rig, s, t) = ready();
    rig.full(Dest::Harness, true);
    rig.hook(s, "c1", "Bash");
    rig.turn_result(s, t, false);
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        cancelled(CancelCause::TurnEnded)
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Completed
        }
    );
}

#[test]
fn row_29_closing_the_gate_takes_back_a_queued_invoke() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Provider(provider()), true);
    rig.inband(s, "k1", "post");
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    assert_eq!(
        rig.op_state(rig.op(s, "k1")),
        cancelled(CancelCause::GateClosed)
    );
    rig.full(Dest::Provider(provider()), false);
    rig.kernel
        .transport_ready(s, &Dest::Provider(provider()))
        .unwrap();
    assert_eq!(rig.invokes(), 0);
}

#[test]
fn row_29_a_result_before_its_action_was_sent_is_a_violation_by_its_sender() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Provider(provider()), true);
    rig.inband(s, "k1", "post");
    let op = rig.op(s, "k1");
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "?".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(op), cancelled(CancelCause::ResultBeforeSend));
    // One durable step holds the violation and the cancellation.
    let steps = rig.events.steps();
    let step: Vec<&Record> = steps
        .iter()
        .map(|(_, st)| &st.records)
        .find(|r| {
            r.iter()
                .any(|r| matches!(r, Record::ProviderViolation { .. }))
        })
        .expect("a violation record")
        .iter()
        .collect();
    assert!(
        step.iter().any(|r| matches!(
            r,
            Record::OpCancelled {
                op: o,
                not_sent: true,
                ..
            } if *o == op
        )),
        "{step:?}"
    );
    // Section 3.7: its sender's connection is dropped.
    assert_eq!(rig.transport.dropped(), vec![(provider(), common::CONN)]);
    // From the harness, it also stops the session.
    rig.full(Dest::Harness, true);
    rig.hook(s, "c1", "Bash");
    rig.tool_result(s, "c1", false);
    assert_eq!(
        rig.op_state(rig.op(s, "c1")),
        cancelled(CancelCause::ResultBeforeSend)
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

/// Row 29 and section 3.7: the drop is a lost connection for the provider's
/// other queued invokes. None of them leaves on the connection being
/// dropped, nor on the next one.
#[test]
fn row_29_a_result_before_send_takes_back_the_providers_other_queued_invokes() {
    let (mut rig, s, _) = ready();
    rig.full(Dest::Provider(provider()), true);
    rig.inband(s, "k1", "post");
    rig.inband(s, "k2", "post");
    let (a, b) = (rig.op(s, "k1"), rig.op(s, "k2"));
    // The destination has room again by the time the result is read.
    rig.full(Dest::Provider(provider()), false);
    rig.provider_msg(ProviderMsg::Result {
        op: a,
        ok: true,
        content: "?".into(),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(a), cancelled(CancelCause::ResultBeforeSend));
    assert_eq!(
        rig.op_state(b),
        cancelled(CancelCause::ProviderDisconnected)
    );
    rig.connect();
    rig.kernel
        .transport_ready(s, &Dest::Provider(provider()))
        .unwrap();
    assert_eq!(rig.invokes(), 0);
    let not_run = rig
        .harness_sent()
        .iter()
        .filter(|a| matches!(a, HarnessAction::InBandNotRun { .. }))
        .count();
    assert_eq!(not_run, 2, "both calls are answered: not run");
}

// ---- Turn rows -------------------------------------------------------------

#[test]
fn row_t1_guards() {
    let mut rig = Rig::new();
    let s = rig.open();
    let rev = rig.rev(s);
    assert_eq!(
        rig.send(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "x"})),
        Err(Refusal::Busy),
        "opening"
    );
    rig.ready(s, rig.instance(s));
    rig.turn(s, "x");
    let rev = rig.rev(s);
    assert_eq!(
        rig.send(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": "y"})),
        Err(Refusal::Busy),
        "a turn exists"
    );
    let huge = "x".repeat(2 << 20);
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let rev = rig.rev(s);
    assert_eq!(
        rig.send(json!({"method": "turn.submit", "session": s, "expect": rev, "prompt": huge})),
        Err(Refusal::Limit)
    );
}

#[test]
fn row_t3_an_error_result_fails_the_turn() {
    let (mut rig, s, t) = ready();
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
    assert_eq!(rig.session(s).turn, None);
}

#[test]
fn row_t8_a_cancel_with_nothing_to_cancel_is_no_effect_and_a_later_turn_makes_it_stale() {
    let (mut rig, s, t) = ready();
    rig.turn_result(s, t, false);
    let raw = rig.raw(
        "cancel-old",
        json!({"method": "turn.cancel", "session": s, "turn": t}),
    );
    assert_eq!(
        rig.kernel
            .command(&mitzo_kernel::Caller::Owner, &raw, rig.now),
        Ok(Answer::NoEffect)
    );
    let t2 = rig.turn(s, "again");
    assert_ne!(t, t2);
    assert_eq!(
        rig.kernel
            .command(&mitzo_kernel::Caller::Owner, &raw, rig.now),
        Err(Refusal::Stale)
    );
    assert_eq!(rig.turn_state(t2), TurnState::Running);
}

#[test]
fn row_t7_a_revocation_while_cancelling_keeps_the_cancels_reason() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    receipt(rig.cancel(s, t));
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
}

#[test]
fn a_restart_while_a_turn_is_cancelling_waits_for_it() {
    let (mut rig, s, t) = ready();
    receipt(rig.cancel(s, t));
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Open);
    rig.turn_result(s, t, true);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Stop(s, rig.instance(s)))
    );
}

// ---- Section 3.12 ------------------------------------------------------------

#[test]
fn section_3_12_with_no_client_the_turn_and_its_operations_go_on() {
    // The kernel has no "client disconnected" input (section 3.12): a client
    // that goes away is simply one that sends nothing. Here no command is
    // sent at all while the harness and the provider keep working and the
    // clock moves on, short of every deadline. Nothing is cancelled or
    // stopped, and the work ends as the harness and provider report it.
    let (mut rig, s, t) = ready();
    let commands_before = rig
        .events
        .steps()
        .iter()
        .filter(|(_, st)| {
            st.records
                .iter()
                .any(|r| matches!(r, mitzo_kernel::Record::CommandAdmitted { .. }))
        })
        .count();
    let steps_before = rig.events.steps().len();
    rig.hook(s, "c1", "Bash");
    rig.inband(s, "k1", "post");
    rig.at(rig.now + PROVIDER_DEADLINE - 1);
    rig.at(rig.now + 1_000.min(NATIVE_DEADLINE / 4));
    let (native, mitzo) = (rig.op(s, "c1"), rig.op(s, "k1"));
    assert_eq!(rig.op_state(native), OpState::Dispatching);
    assert_eq!(rig.turn_state(t), TurnState::Running);
    rig.tool_result(s, "c1", false);
    rig.provider_msg(ProviderMsg::Result {
        op: mitzo,
        ok: true,
        content: "posted".into(),
        not_applied: false,
    })
    .unwrap();
    rig.turn_result(s, t, false);
    // A client comes back and reads from its cursor: every event since is
    // there, none is a stop or a cancel, and none was a command.
    let steps = rig.events.steps();
    let since: Vec<&mitzo_kernel::Record> = steps[steps_before..]
        .iter()
        .flat_map(|(_, st)| st.records.iter())
        .collect();
    assert!(!since.iter().any(|r| matches!(
        r,
        mitzo_kernel::Record::SessionStopping { .. }
            | mitzo_kernel::Record::TurnCancelling { .. }
            | mitzo_kernel::Record::CommandAdmitted { .. }
    )));
    let commands_after = steps
        .iter()
        .filter(|(_, st)| {
            st.records
                .iter()
                .any(|r| matches!(r, mitzo_kernel::Record::CommandAdmitted { .. }))
        })
        .count();
    assert_eq!(commands_after, commands_before);
    assert_eq!(rig.op_state(native), OpState::Completed);
    assert_eq!(rig.op_state(mitzo), OpState::Completed);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Completed
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn section_3_12_the_owners_login_expiring_changes_no_session_and_the_approval_waits() {
    let (mut rig, s, t) = ready();
    rig.set_mode(s, Mode::Agent);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    // The login expires: the client is refused further commands.
    let a = rig.approval(op);
    assert_eq!(
        rig.send_as(
            &mitzo_kernel::Caller::Unauthenticated,
            json!({"method": "op.approve", "session": s, "op": op, "approval": a}),
        ),
        Err(Refusal::Unauthenticated)
    );
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    assert_eq!(rig.turn_state(t), TurnState::Running);
    assert_eq!(rig.session(s).state, SessionState::Open);
    // A new login: the same owner answers it.
    receipt(rig.approve(s, op));
    assert_eq!(rig.op_state(op), OpState::Dispatching);
}

#[test]
fn the_reserve_is_given_back_when_operations_and_turns_finish() {
    let (mut rig, s, t) = ready();
    let held = rig.kernel.held();
    rig.hook(s, "c1", "Bash");
    assert!(rig.kernel.held() > held);
    rig.tool_result(s, "c1", false);
    assert_eq!(rig.kernel.held(), held);
    rig.turn_result(s, t, false);
    assert!(rig.kernel.held() < held);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- Review of slice 2 -----------------------------------------------------

/// Content full of characters that JSON escapes: quotes, backslashes, line
/// breaks, and control characters that become six bytes each.
fn escapes(n: usize) -> String {
    "\"\\\n\u{1}\u{1b}[31m".repeat(n)
}

#[test]
fn review_a_result_full_of_escapes_is_recorded_bounded_by_its_encoded_size() {
    let (mut rig, s, t) = ready();
    rig.hook(s, "c1", "Bash");
    rig.ev(
        s,
        HarnessEvent::ToolResult {
            tool_call: "c1".into(),
            is_error: false,
            content: escapes(20_000),
        },
    );
    let native = rig.op(s, "c1");
    assert_eq!(rig.op_state(native), OpState::Completed);
    rig.inband(s, "k1", "post");
    let mitzo = rig.op(s, "k1");
    rig.provider_msg(ProviderMsg::Result {
        op: mitzo,
        ok: true,
        content: escapes(20_000),
        not_applied: false,
    })
    .unwrap();
    assert_eq!(rig.op_state(mitzo), OpState::Completed);
    for (_, st) in rig.events.steps() {
        for r in st.records {
            if let mitzo_kernel::Record::OpCompleted { result, .. } = r {
                let encoded = serde_json::to_string(&result.content).unwrap();
                assert!(encoded.len() as u64 - 2 <= 64 * 1024);
                assert!(result.truncated);
                assert_eq!(result.len, escapes(20_000).len() as u64);
            }
        }
    }
    rig.turn_result(s, t, false);
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn review_a_prompt_within_the_limit_raw_but_over_it_escaped_is_refused_limit() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // 400 000 raw bytes, 2 400 000 escaped: over the 1 MiB content limit.
    let prompt = "\u{1}".repeat(400_000);
    assert_eq!(
        rig.send(
            json!({"method": "turn.submit", "session": s, "expect": rig.rev(s), "prompt": prompt})
        ),
        Err(Refusal::Limit)
    );
    // Escape-heavy and within the limit once escaped: admitted and recorded.
    let prompt = escapes(10_000);
    rig.turn(s, &prompt);
}

#[test]
fn review_the_error_echo_of_a_row_1a_deny_or_a_mitzo_pre_allow_is_counted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    // Row 1a with no running turn, then Claude Code's error echo.
    rig.hook(s, "d1", "Bash");
    rig.tool_result(s, "d1", true);
    assert_eq!(rig.session(s).state, SessionState::Open);
    // A Mitzo tool's pre-allowed hook, under an ID the in-band call does not
    // share, and the kernel's own result coming back.
    let t = rig.turn(s, "x");
    rig.connect();
    rig.hook(s, "pre", "post");
    rig.tool_result(s, "pre", false);
    assert_eq!(rig.session(s).state, SessionState::Open);
    assert_eq!(
        rig.kernel
            .diagnostic_counts()
            .get(&("harness", "echo_of_answered_call")),
        Some(&2)
    );
    // A result that is not an error, for a call row 1a denied: the instance
    // ran what it was refused.
    rig.hook(s, "u1", "mcp__other__thing");
    rig.tool_result(s, "u1", false);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    let _ = t;
}

#[test]
fn review_diagnostics_are_bounded_in_number_and_size() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let n = mitzo_kernel::DIAGNOSTICS_BOUND + 500;
    for i in 0..n {
        rig.hook(s, &format!("{i}-{}", "x".repeat(10_000)), "Bash");
    }
    assert!(rig.kernel.diagnostics().len() <= mitzo_kernel::DIAGNOSTICS_BOUND);
    assert!(
        rig.kernel
            .diagnostics()
            .iter()
            .all(|d| d.detail.len() <= mitzo_kernel::REASON_BOUND)
    );
    assert_eq!(
        rig.kernel
            .diagnostic_counts()
            .get(&("row_1a", "no_running_turn")),
        Some(&(n as u64))
    );
}

#[test]
fn review_finished_operations_hold_no_memory() {
    let (mut rig, s, t) = ready();
    for i in 0..20 {
        let c = format!("c{i}");
        rig.hook(s, &c, "Bash");
        rig.permission(s, &c, "Bash");
        rig.tool_result(s, &c, i % 2 == 0);
        let k = format!("k{i}");
        rig.inband(s, &k, "post");
        let op = rig.op(s, &k);
        rig.provider_msg(ProviderMsg::Result {
            op,
            ok: true,
            content: "ok".into(),
            not_applied: false,
        })
        .unwrap();
    }
    assert_eq!(rig.kernel.tracked_operations(), 0);
    // Row 1b still denies a later report for a finished operation, and row
    // 20 still tells an identical repeat from a contradiction.
    rig.permission(s, "c1", "Bash");
    assert!(rig.denies("c1") >= 1);
    // An identical repeat is nothing.
    rig.tool_result(s, "c1", false);
    assert_eq!(rig.session(s).state, SessionState::Open);
    assert_eq!(rig.kernel.tracked_operations(), 0);
    // Revision 20: a contradiction of its own recorded result stops the
    // session, which needs nothing but the recorded digest.
    rig.tool_result(s, "c1", true);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    let _ = t;
}
