//! Section 3.11's version 1 policy table, cell by cell; named-tool overrides
//! (`POL-override`); section 5's recovery hold (row 3a, the release of row 6
//! and a late result reopening it); and opening a session from inside
//! another (section 3.5, rules `OPEN-*`), to kernel note revision 20.

mod common;

use common::{PROVIDER_DEADLINE, Rig, WORKSPACE, open_config, provider, receipt};
use mitzo_kernel::ids::{SessionId, ToolName, TurnId};
use mitzo_kernel::op::{DenyReason, OpId, OpState};
use mitzo_kernel::ports::{HarnessEvent, ProviderMsg};
use mitzo_kernel::record::{Admitted, Digest, Mode, Opener};
use mitzo_kernel::{Answer, Caller, Record, Refusal};
use serde_json::{Value, json};

/// An open session in `mode`, with the provider connected and a running
/// turn.
fn ready(mode: Mode) -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::new();
    rig.open_mode = mode;
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "go");
    (rig, s, t)
}

fn hook(rig: &mut Rig, s: SessionId, call: &str, tool: &str, args: Value) {
    rig.ev(
        s,
        HarnessEvent::Hook {
            tool_call: call.into(),
            tool: ToolName::new(tool),
            args,
        },
    );
}

fn inband(rig: &mut Rig, s: SessionId, call: &str, tool: &str, args: Value) {
    rig.ev(
        s,
        HarnessEvent::InBand {
            call: call.into(),
            tool: ToolName::new(tool),
            args,
        },
    );
}

/// What policy decided, read from the operation's state after rows 1 to 5.
#[derive(Debug, PartialEq, Eq)]
enum Said {
    Allow,
    Ask,
    Deny,
}

fn said(rig: &Rig, op: OpId) -> Said {
    match rig.op_state(op) {
        OpState::Dispatching => Said::Allow,
        OpState::AwaitingApproval => Said::Ask,
        OpState::Denied {
            reason: DenyReason::Policy,
        } => Said::Deny,
        other => panic!("not decided by policy: {other:?}"),
    }
}

/// One call of each class of the test table. `name` is the class, with an
/// optional `_N` suffix to make another call of it.
fn call(rig: &mut Rig, s: SessionId, name: &str) -> OpId {
    let c = name;
    match name.trim_end_matches(|ch: char| ch.is_ascii_digit() || ch == '_') {
        "n_read" => hook(rig, s, c, "Read", json!({"file_path": "/etc/hosts"})),
        "n_edit_inside" => hook(
            rig,
            s,
            c,
            "Edit",
            json!({"file_path": format!("{WORKSPACE}/src/main.rs")}),
        ),
        "n_edit_outside" => hook(rig, s, c, "Edit", json!({"file_path": "/etc/hosts"})),
        "n_shell" => hook(rig, s, c, "Bash", json!({"command": "ls"})),
        "n_subagent" => hook(rig, s, c, "Task", json!({"prompt": "look"})),
        "k_read_only" => inband(rig, s, c, "search", json!({"q": "x"})),
        "k_effectful" => inband(rig, s, c, "post", json!({"text": "hi"})),
        "k_always_asks" => inband(rig, s, c, "publish", json!({"text": "hi"})),
        "k_until_allowed" => inband(rig, s, c, "mail", json!({"text": "hi"})),
        _ => unreachable!(),
    }
    rig.op(s, c)
}

/// Make a call and read what policy decided.
fn decide(rig: &mut Rig, s: SessionId, name: &str) -> Said {
    let op = call(rig, s, name);
    said(rig, op)
}

macro_rules! cell {
    ($($name:ident: $class:literal, $mode:ident => $said:ident;)*) => {$(
        #[test]
        fn $name() {
            let (mut rig, s, _) = ready(Mode::$mode);
            let op = call(&mut rig, s, $class);
            assert_eq!(said(&rig, op), Said::$said);
        }
    )*};
}

// Section 3.11, one test per cell: class by mode.
cell! {
    pol_n_read_in_ask_allows: "n_read", Ask => Allow;
    pol_n_read_in_agent_allows: "n_read", Agent => Allow;
    pol_n_read_in_auto_allows: "n_read", Auto => Allow;
    pol_n_edit_inside_in_ask_asks: "n_edit_inside", Ask => Ask;
    pol_n_edit_inside_in_agent_allows: "n_edit_inside", Agent => Allow;
    pol_n_edit_inside_in_auto_allows: "n_edit_inside", Auto => Allow;
    pol_n_edit_outside_in_ask_denies: "n_edit_outside", Ask => Deny;
    pol_n_edit_outside_in_agent_denies: "n_edit_outside", Agent => Deny;
    pol_n_edit_outside_in_auto_denies: "n_edit_outside", Auto => Deny;
    pol_n_shell_in_ask_asks: "n_shell", Ask => Ask;
    pol_n_shell_in_agent_asks: "n_shell", Agent => Ask;
    pol_n_shell_in_auto_allows: "n_shell", Auto => Allow;
    pol_n_subagent_in_ask_allows: "n_subagent", Ask => Allow;
    pol_n_subagent_in_agent_allows: "n_subagent", Agent => Allow;
    pol_n_subagent_in_auto_allows: "n_subagent", Auto => Allow;
    pol_k_read_only_in_ask_allows: "k_read_only", Ask => Allow;
    pol_k_read_only_in_agent_allows: "k_read_only", Agent => Allow;
    pol_k_read_only_in_auto_allows: "k_read_only", Auto => Allow;
    pol_k_effectful_in_ask_asks: "k_effectful", Ask => Ask;
    pol_k_effectful_in_agent_asks: "k_effectful", Agent => Ask;
    pol_k_effectful_in_auto_allows: "k_effectful", Auto => Allow;
    pol_k_always_asks_in_ask_asks: "k_always_asks", Ask => Ask;
    pol_k_always_asks_in_agent_asks: "k_always_asks", Agent => Ask;
    pol_k_always_asks_in_auto_asks: "k_always_asks", Auto => Ask;
    pol_k_asks_until_allowed_in_ask_asks: "k_until_allowed", Ask => Ask;
    pol_k_asks_until_allowed_in_agent_asks: "k_until_allowed", Agent => Ask;
    pol_k_asks_until_allowed_in_auto_asks: "k_until_allowed", Auto => Ask;
}

#[test]
fn row_2_records_the_rule_that_denied() {
    let (mut rig, s, _) = ready(Mode::Auto);
    let op = call(&mut rig, s, "n_edit_outside");
    let rule = rig.events.steps().iter().find_map(|(_, st)| {
        st.records.iter().find_map(|r| match r {
            Record::OpDenied { op: o, rule, .. } if *o == op => rule.clone(),
            _ => None,
        })
    });
    assert_eq!(rule.as_deref(), Some("POL-N-edit-outside"));
}

/// An Agent-mode session whose backend named `work_dir` (followed by the
/// session) as its working directory, with the provider connected and a
/// running turn.
fn ready_with_work_dir(work_dir: Option<&str>) -> (Rig, SessionId) {
    let mut rig = Rig::new();
    rig.backend
        .script(|s| s.work_dir = work_dir.map(str::to_owned));
    rig.open_mode = Mode::Agent;
    let s = rig.open_ready();
    rig.connect();
    rig.turn(s, "go");
    (rig, s)
}

/// Sections 3.11 and 4: the session's own working directory is a write
/// root in every mode, beside the grant's, and nothing wider is.
#[test]
fn the_sessions_own_work_dir_is_a_write_root_and_nothing_wider() {
    let (mut rig, s) = ready_with_work_dir(Some("/sessions"));
    let work = format!("/sessions/{s}");
    let edit = |rig: &mut Rig, call: &str, path: String| {
        hook(rig, s, call, "Edit", json!({ "file_path": path }));
        said(rig, rig.op(s, call))
    };
    assert_eq!(
        edit(&mut rig, "in", format!("{work}/reply.json")),
        Said::Allow
    );
    assert_eq!(
        edit(&mut rig, "beside", format!("{work}-other/x")),
        Said::Deny
    );
    assert_eq!(edit(&mut rig, "above", "/sessions/x".into()), Said::Deny);
    assert_eq!(edit(&mut rig, "climb", format!("{work}/../x")), Said::Deny);
    // The grant's own write roots still apply.
    assert_eq!(
        edit(&mut rig, "grant", format!("{WORKSPACE}/src/main.rs")),
        Said::Allow
    );

    // A backend that names no working directory widens nothing.
    let (mut rig, s) = ready_with_work_dir(None);
    hook(
        &mut rig,
        s,
        "none",
        "Edit",
        json!({"file_path": format!("/sessions/{s}/reply.json")}),
    );
    assert_eq!(said(&rig, rig.op(s, "none")), Said::Deny);
}

#[test]
fn an_edit_path_that_climbs_out_of_the_write_roots_is_outside() {
    let (mut rig, s, _) = ready(Mode::Auto);
    hook(
        &mut rig,
        s,
        "c1",
        "Edit",
        json!({"file_path": format!("{WORKSPACE}/../other/x")}),
    );
    assert_eq!(said(&rig, rig.op(s, "c1")), Said::Deny);
}

#[test]
fn row_1a_a_tool_the_manifest_does_not_classify_is_unknown_tool() {
    let (mut rig, s, _) = ready(Mode::Auto);
    hook(&mut rig, s, "c1", "WebFetch", json!({}));
    assert!(rig.kernel.state().proposals.is_empty());
    assert_eq!(rig.denies("c1"), 1);
}

// ---- Named-tool overrides (section 3.11, decision V10) --------------------

#[test]
fn pol_override_allows_a_named_mitzo_tool_in_every_mode() {
    for mode in [Mode::Ask, Mode::Agent] {
        let mut rig = Rig::new();
        let mut cfg = open_config();
        cfg["mode"] = json!(mode);
        cfg["overrides"] = json!(["post"]);
        let r = receipt(rig.send(json!({"method": "session.open", "config": cfg})));
        let Admitted::Opened { session: s } = r.admitted else {
            panic!("opened")
        };
        rig.ready(s, mitzo_kernel::ids::InstanceNo(1));
        rig.connect();
        rig.turn(s, "go");
        let op = call(&mut rig, s, "k_effectful");
        assert_eq!(said(&rig, op), Said::Allow, "{mode:?}");
        // Allow-only: it allows nothing else.
        let shell = call(&mut rig, s, "n_shell");
        assert_eq!(said(&rig, shell), Said::Ask, "{mode:?}");
    }
}

#[test]
fn pol_override_of_a_native_or_always_asks_or_unknown_tool_is_refused_at_open() {
    for tool in ["Bash", "Read", "publish", "open_session", "nonesuch"] {
        let mut rig = Rig::new();
        let mut cfg = open_config();
        cfg["overrides"] = json!([tool]);
        assert_eq!(
            rig.send(json!({"method": "session.open", "config": cfg})),
            Err(Refusal::Invalid),
            "{tool}"
        );
        assert!(rig.kernel.state().sessions.is_empty());
    }
}

#[test]
fn pol_override_of_a_native_or_always_asks_tool_is_refused_at_set_overrides() {
    let (mut rig, s, _) = ready(Mode::Agent);
    let policy = rig.session(s).policy;
    for tool in ["Bash", "publish", "open_session"] {
        assert_eq!(
            rig.send(
                json!({"method": "session.set_overrides", "session": s, "expect_policy": policy,
                "tools": [tool]})
            ),
            Err(Refusal::Invalid),
            "{tool}"
        );
    }
    assert_eq!(rig.session(s).policy, policy);
    assert!(rig.session(s).overrides.is_empty());
}

#[test]
fn an_override_change_is_recorded_and_a_pending_approval_is_revalidated_under_it() {
    let (mut rig, s, _) = ready(Mode::Agent);
    let op = call(&mut rig, s, "k_effectful");
    assert_eq!(said(&rig, op), Said::Ask);
    let policy = rig.session(s).policy;
    receipt(rig.send(
        json!({"method": "session.set_overrides", "session": s, "expect_policy": policy,
        "tools": ["post"]}),
    ));
    let changed = rig.events.steps().last().unwrap().1.records.clone();
    let policy = rig.session(s).policy;
    assert!(changed.iter().any(|r| matches!(r,
        Record::OverridesChanged { tools, policy: p, .. }
            if tools.contains(&ToolName::new("post")) && *p == policy)));
    // An approval already pending stays pending (section 3.11).
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    // Row 6: revalidated under the new policy revision.
    receipt(rig.approve(s, op));
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert_eq!(rig.kernel.state().ops[&op].policy, policy);
    // A new call is allowed by the override.
    let next = call(&mut rig, s, "k_effectful_2");
    assert_eq!(said(&rig, next), Said::Allow);
}

/// The owner's command that makes `tools` the whole override list.
fn set_overrides(rig: &mut Rig, s: SessionId, tools: &[&str]) {
    let policy = rig.session(s).policy;
    receipt(rig.send(
        json!({"method": "session.set_overrides", "session": s, "expect_policy": policy,
        "tools": tools}),
    ));
}

/// Revision 33: a tool that asks until it is allowed asks, in every mode,
/// until the owner names it on the session's grant, runs there without
/// asking, and asks again once it is taken back.
#[test]
fn r33_a_tool_that_asks_until_allowed_follows_the_sessions_overrides() {
    for mode in [Mode::Ask, Mode::Agent, Mode::Auto] {
        let (mut rig, s, _) = ready(mode);
        let first = call(&mut rig, s, "k_until_allowed");
        assert_eq!(said(&rig, first), Said::Ask, "{mode:?}");
        // An approval is for its one call: the next one asks.
        receipt(rig.approve(s, first));
        assert_eq!(rig.op_state(first), OpState::Dispatching);
        let waiting = call(&mut rig, s, "k_until_allowed_2");
        assert_eq!(said(&rig, waiting), Said::Ask, "{mode:?}");

        // Allowed in this session. The approval already pending still waits
        // for its answer, and the next call does not ask.
        set_overrides(&mut rig, s, &["mail"]);
        assert_eq!(rig.op_state(waiting), OpState::AwaitingApproval);
        receipt(rig.approve(s, waiting));
        assert_eq!(rig.op_state(waiting), OpState::Dispatching);
        assert_eq!(
            decide(&mut rig, s, "k_until_allowed_3"),
            Said::Allow,
            "{mode:?}"
        );
        // It is allow-only: a tool that always asks still does.
        assert_eq!(decide(&mut rig, s, "k_always_asks"), Said::Ask, "{mode:?}");

        // Taken back.
        set_overrides(&mut rig, s, &[]);
        assert_eq!(
            decide(&mut rig, s, "k_until_allowed_4"),
            Said::Ask,
            "{mode:?}"
        );
    }
}

/// Revision 33: the permission is the one session's. It lasts through a
/// restart and a change of mode, and a session opened later starts without.
#[test]
fn r33_the_permission_is_the_sessions_own_and_lasts_as_long_as_it() {
    let (mut rig, s, t) = ready(Mode::Ask);
    set_overrides(&mut rig, s, &["mail"]);
    rig.set_mode(s, Mode::Auto);
    let op = call(&mut rig, s, "k_until_allowed");
    assert_eq!(said(&rig, op), Said::Allow);
    // It ends before the restart: a call whose outcome is not known asks by
    // the recovery rule, whatever is allowed.
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "sent".into(),
        not_applied: false,
    })
    .expect("result");
    rig.turn_result(s, t, false);

    let other = rig.open_ready();
    rig.turn(other, "go");
    assert!(rig.session(other).overrides.is_empty());
    assert_eq!(decide(&mut rig, other, "k_until_allowed"), Said::Ask);

    let mut rig = rig.restart().expect("restarts");
    assert!(rig.session(s).overrides.contains(&ToolName::new("mail")));
    assert!(rig.session(other).overrides.is_empty());
    rig.connect();
    for (s, expected) in [(s, Said::Allow), (other, Said::Ask)] {
        rig.turn(s, "resume");
        let i = rig.instance(s);
        rig.ready(s, i);
        assert_eq!(decide(&mut rig, s, "k_until_allowed_2"), expected);
    }
}

// ---- A mode change with an approval pending (section 3.9; rows 6 and 7) ---

#[test]
fn rows_6_and_7_a_mode_change_with_an_approval_pending() {
    // Row 6: the approval is revalidated under the new mode and dispatches
    // under its policy revision.
    let (mut rig, s, _) = ready(Mode::Agent);
    let op = call(&mut rig, s, "n_shell");
    assert_eq!(said(&rig, op), Said::Ask);
    rig.set_mode(s, Mode::Auto);
    let policy = rig.session(s).policy;
    assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    receipt(rig.approve(s, op));
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert_eq!(rig.kernel.state().ops[&op].policy, policy);

    // Row 7: the same change, and revalidation fails at the answer. Under
    // the version 1 table no mode change turns an ask into a deny (see r21
    // question), so it fails on the provider, and nothing is released.
    let (mut rig, s, _) = ready(Mode::Agent);
    let op = call(&mut rig, s, "k_effectful");
    rig.set_mode(s, Mode::Ask);
    rig.provider_msg(ProviderMsg::Lost).expect("lost");
    receipt(rig.approve(s, op));
    assert_eq!(
        rig.op_state(op),
        OpState::Denied {
            reason: DenyReason::ProviderUnavailable
        }
    );
    assert_eq!(rig.session(s).released_up_to, None);
}

// ---- Section 5: the recovery hold ---------------------------------------

/// The at-risk operations the newest approval of `op` showed.
fn shown(rig: &Rig, op: OpId) -> Vec<OpId> {
    rig.kernel.state().ops[&op].shown.clone()
}

#[test]
fn hold_case_a_a_native_operation_interrupted_by_a_cancel() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let bash = call(&mut rig, s, "n_shell");
    assert_eq!(said(&rig, bash), Said::Allow);
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    assert_eq!(rig.op_state(bash), OpState::Interrupted);
    rig.turn_result(s, t, true);
    rig.turn(s, "again");
    // Row 3a: in Auto, an effectful proposal is asked, with the at-risk
    // operation shown.
    hook(&mut rig, s, "next", "Bash", json!({"command": "ls"}));
    let next = rig.op(s, "next");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![bash]);
    // Read-only operations and a sub-agent start are not held.
    assert_eq!(decide(&mut rig, s, "n_read"), Said::Allow);
    assert_eq!(decide(&mut rig, s, "n_subagent"), Said::Allow);
    assert_eq!(decide(&mut rig, s, "k_read_only"), Said::Allow);
}

#[test]
fn hold_case_a_an_unknown_outcome_and_its_acknowledgement() {
    let (mut rig, s, _) = ready(Mode::Auto);
    let post = call(&mut rig, s, "k_effectful");
    rig.at(rig.now + PROVIDER_DEADLINE);
    assert!(matches!(rig.op_state(post), OpState::OutcomeUnknown { .. }));
    let next = call(&mut rig, s, "n_shell");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![post]);
    // Row 19 moves its at-risk position; it is still at risk.
    receipt(rig.send(json!({"method": "op.acknowledge", "session": s, "op": post})));
    assert_eq!(rig.op_state(post), OpState::UnknownAcknowledged);
    let after = call(&mut rig, s, "n_edit_inside");
    assert_eq!(said(&rig, after), Said::Ask);
    assert_eq!(shown(&rig, after), vec![post]);
}

#[test]
fn hold_case_b_failed_in_a_turn_that_did_not_complete() {
    // Failed in a turn that then completed: ordinary, not at risk.
    let (mut rig, s, t) = ready(Mode::Auto);
    let bash = call(&mut rig, s, "n_shell");
    rig.tool_result(s, "n_shell", true);
    assert_eq!(rig.op_state(bash), OpState::Failed);
    rig.turn_result(s, t, false);
    rig.turn(s, "again");
    assert_eq!(decide(&mut rig, s, "n_edit_inside"), Said::Allow);

    // Failed, and its turn was cancelled: at risk from the turn's end.
    let (mut rig, s, t) = ready(Mode::Auto);
    let bash = call(&mut rig, s, "n_shell");
    rig.tool_result(s, "n_shell", true);
    receipt(rig.cancel(s, t));
    rig.turn_result(s, t, true);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "n_edit_inside");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![bash]);
}

#[test]
fn hold_case_c_a_mitzo_operation_still_at_its_provider_after_its_turn_completed() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let post = call(&mut rig, s, "k_effectful");
    assert_eq!(rig.invokes(), 1);
    // Claude Code gave up on the in-band call; the turn completes while the
    // provider is still working.
    rig.turn_result(s, t, false);
    assert_eq!(rig.op_state(post), OpState::Dispatching);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "k_effectful_2");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![post]);
}

#[test]
fn hold_case_d_a_mitzo_result_recorded_and_never_delivered() {
    let (mut rig, s, _) = ready(Mode::Auto);
    let post = call(&mut rig, s, "k_effectful");
    // The harness cancels its in-band call (row 14); the provider's result
    // is then recorded only (row 12).
    rig.ev(
        s,
        HarnessEvent::Withdraw {
            tool_call: "k_effectful".into(),
        },
    );
    rig.provider_msg(ProviderMsg::Result {
        op: post,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .expect("result");
    assert_eq!(rig.op_state(post), OpState::Completed);
    let next = call(&mut rig, s, "n_shell");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![post]);
}

// ---- Revision 21, R24: a failure recorded `not_applied` ------------------

/// A Mitzo operation's failure, with or without the provider's no-apply
/// record.
fn failure(op: OpId, not_applied: bool) -> ProviderMsg {
    ProviderMsg::Result {
        op,
        ok: false,
        content: "failed".into(),
        not_applied,
    }
}

#[test]
fn r24_a_not_applied_failure_in_a_cancelled_turn_is_not_at_risk_after_recovery() {
    // The history section 5 names: a `not_applied` failure in a turn that
    // was cancelled, then a recovery from the log, with no ask raised for
    // the hold. The same history without the flag asks (case (b)).
    for not_applied in [false, true] {
        let (mut rig, s, t) = ready(Mode::Auto);
        let post = call(&mut rig, s, "k_effectful");
        rig.provider_msg(failure(post, not_applied))
            .expect("result");
        assert_eq!(rig.op_state(post), OpState::Failed);
        receipt(rig.cancel(s, t));
        rig.turn_result(s, t, true);
        let mut rig = rig.restart().expect("restarts");
        assert_eq!(rig.kernel.state().ops[&post].not_applied, not_applied);
        rig.turn(s, "resume");
        let i = rig.instance(s);
        rig.ready(s, i);
        let next = call(&mut rig, s, "n_shell");
        if not_applied {
            assert_eq!(said(&rig, next), Said::Allow);
        } else {
            assert_eq!(said(&rig, next), Said::Ask);
            assert_eq!(shown(&rig, next), vec![post]);
        }
    }
}

#[test]
fn r24_an_unknown_outcome_reconciled_not_applied_is_not_at_risk() {
    // The other history: an operation that became `outcome_unknown`, then
    // was reconciled `failed` with `not_applied` by row 18. Without the
    // flag the reconciled failure is still at risk (case (d)).
    for not_applied in [false, true] {
        let (mut rig, s, _) = ready(Mode::Auto);
        let post = call(&mut rig, s, "k_effectful");
        rig.at(rig.now + PROVIDER_DEADLINE);
        assert!(matches!(rig.op_state(post), OpState::OutcomeUnknown { .. }));
        rig.provider_msg(failure(post, not_applied))
            .expect("result");
        assert_eq!(rig.op_state(post), OpState::Failed);
        assert!(rig.kernel.state().ops[&post].reconciled);
        let next = call(&mut rig, s, "n_shell");
        if not_applied {
            assert_eq!(said(&rig, next), Said::Allow);
        } else {
            assert_eq!(said(&rig, next), Said::Ask);
            assert_eq!(shown(&rig, next), vec![post]);
        }
    }
}

#[test]
fn a_returned_result_in_a_completed_turn_is_not_at_risk() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let post = call(&mut rig, s, "k_effectful");
    rig.provider_msg(ProviderMsg::Result {
        op: post,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .expect("result");
    rig.turn_result(s, t, false);
    rig.turn(s, "again");
    assert_eq!(decide(&mut rig, s, "n_shell"), Said::Allow);
}

#[test]
fn row_6_writes_the_release_in_the_dispatch_step() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let bash = call(&mut rig, s, "n_shell");
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    rig.turn_result(s, t, true);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "n_edit_inside");
    assert_eq!(shown(&rig, next), vec![bash]);
    let raised_at = rig.kernel.state().ops[&next].approval_at.expect("raised");
    receipt(rig.approve(s, next));
    let (_, step) = rig.events.steps().pop().unwrap();
    let dispatch = step
        .records
        .iter()
        .position(|r| matches!(r, Record::OpDispatching { op, .. } if *op == next));
    let release = step.records.iter().position(|r| {
        matches!(r, Record::RecoveryReleased { op, up_to, .. }
            if *op == next && *up_to == raised_at)
    });
    assert!(
        dispatch.is_some() && release.is_some(),
        "{:?}",
        step.records
    );
    // One approval releases what it showed; the session has no hold now.
    assert_eq!(decide(&mut rig, s, "n_shell_2"), Said::Allow);
    assert_eq!(rig.session(s).released_up_to, Some(raised_at));
}

#[test]
fn a_rejected_or_expired_approval_releases_nothing() {
    let (mut rig, s, t) = ready(Mode::Auto);
    call(&mut rig, s, "n_shell");
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    rig.turn_result(s, t, true);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "n_edit_inside");
    let a = rig.approval(next);
    receipt(rig.send(json!({"method": "op.reject", "session": s, "op": next, "approval": a})));
    assert_eq!(rig.session(s).released_up_to, None);
    assert_eq!(decide(&mut rig, s, "n_shell_2"), Said::Ask);
}

#[test]
fn a_late_failure_reopens_the_hold() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let post = call(&mut rig, s, "k_effectful");
    // The turn is cancelled while the provider is working: at risk from the
    // turn's end (case (c)).
    receipt(rig.cancel(s, t));
    rig.turn_result(s, t, true);
    assert_eq!(rig.op_state(post), OpState::Dispatching);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "n_shell");
    assert_eq!(shown(&rig, next), vec![post]);
    receipt(rig.approve(s, next));
    assert_eq!(decide(&mut rig, s, "n_shell_2"), Said::Allow);
    // The provider then fails it: that record moves its at-risk position
    // past the release, so the session has a hold again (case (b)).
    rig.provider_msg(ProviderMsg::Result {
        op: post,
        ok: false,
        content: "half done".into(),
        not_applied: false,
    })
    .expect("result");
    assert_eq!(rig.op_state(post), OpState::Failed);
    let again = call(&mut rig, s, "n_shell_3");
    assert_eq!(said(&rig, again), Said::Ask);
    assert_eq!(shown(&rig, again), vec![post]);
}

#[test]
fn a_policy_deny_is_never_turned_into_an_ask_by_the_hold() {
    let (mut rig, s, t) = ready(Mode::Auto);
    call(&mut rig, s, "n_shell");
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    rig.turn_result(s, t, true);
    rig.turn(s, "again");
    let edit = call(&mut rig, s, "n_edit_outside");
    assert_eq!(said(&rig, edit), Said::Deny);
    assert!(shown(&rig, edit).is_empty());
}

#[test]
fn an_override_allow_is_still_turned_into_an_ask_by_the_hold() {
    let mut rig = Rig::new();
    let mut cfg = open_config();
    cfg["mode"] = json!("ask");
    cfg["overrides"] = json!(["post"]);
    let r = receipt(rig.send(json!({"method": "session.open", "config": cfg})));
    let Admitted::Opened { session: s } = r.admitted else {
        panic!("opened")
    };
    rig.ready(s, mitzo_kernel::ids::InstanceNo(1));
    rig.connect();
    let t = rig.turn(s, "go");
    let first = call(&mut rig, s, "k_effectful");
    receipt(rig.cancel(s, t));
    rig.turn_result(s, t, true);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "k_effectful_2");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![first]);
}

/// Revision 33: a call whose outcome is not known makes the next one ask,
/// in a session where the tool is allowed as in any other.
#[test]
fn r33_after_an_unknown_outcome_an_allowed_tool_asks() {
    let (mut rig, s, _) = ready(Mode::Auto);
    set_overrides(&mut rig, s, &["mail"]);
    let sent = call(&mut rig, s, "k_until_allowed");
    assert_eq!(said(&rig, sent), Said::Allow);
    rig.at(rig.now + PROVIDER_DEADLINE);
    assert!(matches!(rig.op_state(sent), OpState::OutcomeUnknown { .. }));
    let next = call(&mut rig, s, "k_until_allowed_2");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![sent]);
}

#[test]
fn the_hold_needs_no_recovery_step_it_is_recomputed_from_the_log() {
    // A hold, with no release: the same after a restart.
    let (mut rig, s, t) = ready(Mode::Auto);
    let bash = call(&mut rig, s, "n_shell");
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    rig.turn_result(s, t, true);
    assert_eq!(rig.kernel.uncovered(s), vec![bash]);
    let mut rig = rig.restart().expect("restarts");
    assert_eq!(rig.kernel.uncovered(s), vec![bash]);
    assert_eq!(rig.session(s).released_up_to, None);

    // A hold that an approval released: still released after a restart.
    rig = Rig::new();
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "go");
    call(&mut rig, s, "n_shell");
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    rig.turn_result(s, t, true);
    let t2 = rig.turn(s, "again");
    let next = call(&mut rig, s, "n_edit_inside");
    receipt(rig.approve(s, next));
    rig.tool_result(s, "n_edit_inside", false);
    rig.turn_result(s, t2, false);
    assert!(rig.kernel.uncovered(s).is_empty());
    let released = rig.session(s).released_up_to;
    let rig = rig.restart().expect("restarts");
    assert!(rig.kernel.uncovered(s).is_empty());
    assert_eq!(rig.session(s).released_up_to, released);
}

// ---- Opening a session from inside another (section 3.5, rules 1 to 5) ---

/// A parent session whose `open_session` call was approved and dispatched
/// to the provider, with the child's configuration as its arguments.
fn approved_open(mode: Mode) -> (Rig, SessionId, OpId, Value) {
    let (mut rig, s, _) = ready(mode);
    let child = open_config();
    let op = {
        inband(&mut rig, s, "open1", "open_session", child.clone());
        rig.op(s, "open1")
    };
    // Rule 2 (`OPEN-always-asks`): it asks in every mode.
    assert_eq!(said(&rig, op), Said::Ask);
    receipt(rig.approve(s, op));
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    (rig, s, op, child)
}

fn provider_open(rig: &mut Rig, config: &Value, op: Option<OpId>) -> Result<Answer, Refusal> {
    let mut cmd = json!({"method": "session.open", "config": config});
    if let Some(op) = op {
        cmd["opened_for"] = json!(op);
    }
    rig.send_as(&Caller::Provider(provider()), cmd)
}

#[test]
fn open_one_child_one_approval_opens_exactly_one_child() {
    let (mut rig, _, op, child) = approved_open(Mode::Auto);
    let first = receipt(provider_open(&mut rig, &child, Some(op)));
    let Admitted::Opened { session: c } = first.admitted else {
        panic!("opened")
    };
    // `session.opening` records the opener and the operation.
    assert_eq!(
        rig.session(c).opener,
        Opener::Provider {
            name: provider(),
            operation: op
        }
    );
    // A repeat with the same configuration returns the same child, whatever
    // its command ID, and writes nothing.
    let steps = rig.events.steps().len();
    assert_eq!(
        provider_open(&mut rig, &child, Some(op)),
        Ok(Answer::Duplicate(first.clone()))
    );
    assert_eq!(rig.events.steps().len(), steps);
    // A different configuration is refused `not_approved`.
    let mut other = child.clone();
    other["budget"] = json!(7);
    assert_eq!(
        provider_open(&mut rig, &other, Some(op)),
        Err(Refusal::NotApproved)
    );
    assert_eq!(rig.kernel.state().sessions.len(), 2);
}

#[test]
fn open_config_a_configuration_unlike_the_approved_one_is_not_approved() {
    let (mut rig, _, op, child) = approved_open(Mode::Agent);
    let mut other = child;
    other["mode"] = json!("ask");
    assert_eq!(
        provider_open(&mut rig, &other, Some(op)),
        Err(Refusal::NotApproved)
    );
    assert_eq!(rig.kernel.state().sessions.len(), 1);
}

#[test]
fn rule_3_an_open_for_an_operation_not_approved_and_in_flight_is_not_approved() {
    // Still awaiting the owner's approval.
    let (mut rig, s, _) = ready(Mode::Auto);
    let child = open_config();
    inband(&mut rig, s, "open1", "open_session", child.clone());
    let pending = rig.op(s, "open1");
    assert_eq!(
        provider_open(&mut rig, &child, Some(pending)),
        Err(Refusal::NotApproved)
    );
    // An operation of a tool not marked "opens a session".
    inband(&mut rig, s, "p1", "post", child.clone());
    let post = rig.op(s, "p1");
    assert_eq!(rig.op_state(post), OpState::Dispatching);
    assert_eq!(
        provider_open(&mut rig, &child, Some(post)),
        Err(Refusal::NotApproved)
    );
    // No such operation.
    let none = OpId {
        generation: post.generation,
        n: 999,
    };
    assert_eq!(
        provider_open(&mut rig, &child, Some(none)),
        Err(Refusal::NotApproved)
    );
    // Finished: no longer in flight.
    let (mut rig, _, op, child) = approved_open(Mode::Auto);
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "gave up".into(),
        not_applied: false,
    })
    .expect("result");
    assert_eq!(
        provider_open(&mut rig, &child, Some(op)),
        Err(Refusal::NotApproved)
    );
}

#[test]
fn rule_4_a_provider_opens_only_for_an_operation_and_the_owner_never_names_one() {
    let (mut rig, _, op, child) = approved_open(Mode::Auto);
    assert_eq!(
        provider_open(&mut rig, &child, None),
        Err(Refusal::Forbidden)
    );
    assert_eq!(
        rig.send(json!({"method": "session.open", "config": child, "opened_for": op})),
        Err(Refusal::Invalid)
    );
    assert_eq!(
        rig.send_as(
            &Caller::Service(provider()),
            json!({"method": "session.open", "config": child, "opened_for": op})
        ),
        Err(Refusal::Forbidden)
    );
}

#[test]
fn rule_5_the_opening_operations_session_must_still_hold_its_grant() {
    let (mut rig, s, op, child) = approved_open(Mode::Auto);
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    // Row 14: the operation stays dispatching at its provider.
    assert_eq!(rig.op_state(op), OpState::Dispatching);
    assert_eq!(
        provider_open(&mut rig, &child, Some(op)),
        Err(Refusal::Revoked)
    );
    assert_eq!(rig.kernel.state().sessions.len(), 1);
}

#[test]
fn the_child_and_its_operation_survive_a_restart() {
    let (mut rig, _, op, child) = approved_open(Mode::Auto);
    let first = receipt(provider_open(&mut rig, &child, Some(op)));
    let mut rig = rig.restart().expect("restarts");
    // After a restart the operation is no longer in flight (step R4), but the
    // child it opened is still its child: a repeat gets the same receipt.
    assert_eq!(
        provider_open(&mut rig, &child, Some(op)),
        Ok(Answer::Duplicate(first))
    );
}

/// CEN-023027B309E8 on the provider-opened path (see r21 question): a
/// provider may put input, for the operation it serves, into the child it
/// opened for that operation, whose origin is the parent's session; a
/// session neither configured for it nor opened by it is `forbidden`.
#[test]
fn a_provider_may_put_input_only_into_a_child_it_opened_or_a_configured_session() {
    let (mut rig, parent, op, child_cfg) = approved_open(Mode::Auto);
    let r = receipt(provider_open(&mut rig, &child_cfg, Some(op)));
    let Admitted::Opened { session: child } = r.admitted else {
        panic!("opened")
    };
    rig.ready(child, mitzo_kernel::ids::InstanceNo(1));
    let provider = Caller::Provider(provider());
    let submit = |rig: &mut Rig, s: SessionId| {
        let rev = rig.rev(s);
        rig.send_as(
            &provider,
            json!({"method": "turn.submit", "session": s, "expect": rev,
                "prompt": "your task", "operation": op}),
        )
    };
    receipt(submit(&mut rig, child));
    let origin = rig.events.steps().iter().rev().find_map(|(_, st)| {
        st.records.iter().find_map(|r| match r {
            Record::TurnStarted {
                session, origin, ..
            } if *session == child => Some(origin.clone()),
            _ => None,
        })
    });
    assert_eq!(
        origin,
        Some(mitzo_kernel::op::Origin::Agent { session: parent })
    );
    let other = rig.open_ready();
    let steps = rig.events.steps().len();
    assert_eq!(submit(&mut rig, other), Err(Refusal::Forbidden));
    assert_eq!(rig.events.steps().len(), steps);
}

/// CEN-C65A3205285A on the provider-open path: the provider's authority for
/// an open is decided first, so an open that matches no operation it serves
/// is `not_approved` before any other state is told (here, that the harness
/// kind it names is not admitted, or that the account is not enrolled).
#[test]
fn a_providers_open_that_matches_no_operation_is_not_approved_before_anything_else() {
    let (mut rig, s, _) = ready(Mode::Auto);
    let child = open_config();
    inband(&mut rig, s, "open1", "open_session", child.clone());
    let pending = rig.op(s, "open1");
    for (field, value) in [("harness", "nonesuch"), ("account", "nobody")] {
        let mut cfg = child.clone();
        cfg[field] = json!(value);
        assert_eq!(
            provider_open(&mut rig, &cfg, Some(pending)),
            Err(Refusal::NotApproved),
            "{field}"
        );
    }
}

// ---- Centaur's review of the policy slice ----------------------------------

/// CEN-135CAE813C8B, section 5 case (c) end to end: a Mitzo operation still
/// at its provider when its turn completes. The turn's end closes its
/// in-band call, so the late result is recorded and not returned (row 12),
/// and case (d) holds it.
#[test]
fn hold_case_c_then_d_a_late_result_after_the_turn_completed_is_recorded_not_returned() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let post = call(&mut rig, s, "k_effectful");
    rig.turn_result(s, t, false);
    assert_eq!(rig.op_state(post), OpState::Dispatching);
    rig.transport.clear();
    rig.provider_msg(ProviderMsg::Result {
        op: post,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .expect("result");
    assert_eq!(rig.op_state(post), OpState::Completed);
    let returned = records(&rig)
        .iter()
        .any(|r| matches!(r, Record::OpCompleted { op, returned: true, .. } if *op == post));
    assert!(!returned, "recorded only");
    assert!(
        !rig.harness_sent()
            .iter()
            .any(|a| matches!(a, mitzo_kernel::ports::HarnessAction::InBandResult { .. }))
    );
    // Still held: case (d), never delivered.
    assert_eq!(rig.kernel.uncovered(s), vec![post]);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "n_shell");
    assert_eq!(said(&rig, next), Said::Ask);
    assert_eq!(shown(&rig, next), vec![post]);
}

/// CEN-E6B67A39F6BF: with many at-risk operations the approval's record
/// still fits its bound: it shows the newest that fit and counts the rest,
/// and its release covers them all.
#[test]
fn a_hold_with_two_hundred_at_risk_operations_is_shown_bounded_and_released_whole() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.max_in_flight = 1_000;
        c.capacity = 64 << 20;
        c.reserve.result_bound = 1024;
    });
    let s = rig.open_ready();
    rig.connect();
    let t = rig.turn(s, "go");
    for i in 0..200 {
        rig.hook(s, &format!("c{i}"), "Bash");
    }
    receipt(rig.cancel(s, t));
    for i in 0..200 {
        rig.tool_result(s, &format!("c{i}"), true);
    }
    rig.turn_result(s, t, true);
    assert_eq!(rig.kernel.uncovered(s).len(), 200);
    rig.turn(s, "again");
    let next = call(&mut rig, s, "n_edit_inside");
    assert_eq!(said(&rig, next), Said::Ask);
    let record = records(&rig)
        .into_iter()
        .rev()
        .find(|r| matches!(r, Record::OpAwaitingApproval { op, .. } if *op == next))
        .expect("the approval is recorded");
    let Record::OpAwaitingApproval { shown, more, .. } = &record else {
        unreachable!()
    };
    assert!(!shown.is_empty() && *more > 0);
    assert_eq!(shown.len() as u64 + more, 200);
    // The newest are shown.
    let newest = *rig.kernel.uncovered(s).last().unwrap();
    assert_eq!(shown.last(), Some(&newest));
    assert!(record.encoded_len() <= mitzo_kernel::reserve::ReserveConfig::default().record_bound);
    receipt(rig.approve(s, next));
    assert!(rig.kernel.uncovered(s).is_empty());
}

/// CEN-61413530DDD7: the override list is checked against the session's
/// manifest only after the caller's authority, so a caller that may not
/// change overrides is told `forbidden` whether or not the session exists.
#[test]
fn an_override_change_from_a_caller_that_may_not_send_it_tells_nothing_about_the_session() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let service = Caller::Service(mitzo_kernel::ids::ProviderName::new(common::SERVICE));
    for session in [s.0, 99] {
        for tools in [json!(["post"]), json!(["Bash"])] {
            assert_eq!(
                rig.send_as(
                    &service,
                    json!({"method": "session.set_overrides", "session": session,
                        "expect_policy": 1, "tools": tools})
                ),
                Err(Refusal::Forbidden),
                "session {session}, {tools}"
            );
        }
    }
}

/// CEN-8B63E8F25210: an operation is classified by the manifest in force at
/// its proposal, as recorded on `op.proposed`. A later manifest that drops
/// its tool does not take it out of the hold.
#[test]
fn an_interrupted_operation_still_holds_after_a_new_manifest_drops_its_tool() {
    let (mut rig, s, t) = ready(Mode::Auto);
    let bash = call(&mut rig, s, "n_shell");
    receipt(rig.cancel(s, t));
    rig.tool_result(s, "n_shell", true);
    assert_eq!(rig.op_state(bash), OpState::Interrupted);
    rig.turn_result(s, t, true);
    assert_eq!(rig.kernel.uncovered(s), vec![bash]);
    let storage = rig.storage.clone();
    drop(rig);
    let rig = Rig::start_with_config(storage, |c| {
        let mut tools = common::tools();
        tools.remove(&ToolName::new("Bash"));
        let m = mitzo_kernel::ports::Manifest::new(
            Digest::of(b"another manifest"),
            std::collections::BTreeMap::from([(
                common::ACCOUNT_KIND.to_owned(),
                std::collections::BTreeSet::from([common::MODEL.to_owned()]),
            )]),
            mitzo_kernel::ports::Capabilities {
                interrupt_stops_tools: true,
                steering: false,
                resume_across_accounts: false,
            },
            tools,
            common::APPROVAL_EXPIRY,
        );
        c.manifests.insert(common::HARNESS.to_owned(), m);
    });
    assert_eq!(rig.kernel.uncovered(s), vec![bash]);
}

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}
