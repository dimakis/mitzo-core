//! Rows S8, S2 (a waiting turn), T4a, T7, the content limit, and the steer
//! rows T9, T9a, T9b, T10 and T10a, with step R5 for steers, input framing
//! (rule `INPUT-ID`) and origins (rule `ORIGIN`), to kernel note revision 20.

mod common;

use common::{ACCOUNT_B, HARNESS, Rig, SERVICE, manifest_with, provider, receipt};
use mitzo_kernel::fake::BackendCall;
use mitzo_kernel::ids::{InstanceNo, ProviderName, SessionId, TurnId};
use mitzo_kernel::op::{
    DiscardCause, Origin, SteerState, TurnCancelCause, TurnEndReason, TurnState,
};
use mitzo_kernel::ports::{
    Capabilities, ContainOutcome, Dest, HarnessAction, HarnessEvent, ProviderMsg,
};
use mitzo_kernel::record::{ContentKind, Digest, StartKind, StopCause};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Record, Refusal};
use serde_json::json;

/// A kernel whose manifest declares steering on.
fn steering() -> Rig {
    Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        let m = manifest_with(Capabilities {
            interrupt_stops_tools: true,
            steering: true,
            resume_across_accounts: false,
        });
        c.manifests.insert(HARNESS.to_owned(), m);
    })
}

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

fn steer_cmd(rig: &Rig, s: SessionId, t: TurnId, text: &str) -> serde_json::Value {
    json!({"method": "turn.steer", "session": s, "turn": t, "instance": rig.instance(s), "text": text})
}

/// Admit a steer and return its ID.
fn steer(rig: &mut Rig, s: SessionId, t: TurnId, text: &str) -> TurnId {
    receipt(rig.send(steer_cmd(rig, s, t, text)));
    last_steer(rig)
}

fn last_steer(rig: &Rig) -> TurnId {
    records(rig)
        .iter()
        .rev()
        .find_map(|r| match r {
            Record::TurnSteer { steer, .. } => Some(*steer),
            _ => None,
        })
        .expect("a steer")
}

fn steer_state(rig: &Rig, st: TurnId) -> SteerState {
    rig.kernel.state().steers[&st].state
}

/// Stop-only restart then a clean containment: quiesced.
fn quiesce(rig: &mut Rig, s: SessionId) {
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    let i = rig.instance(s);
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Quiesced, rig.now)
        .unwrap();
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
}

fn submit(rig: &mut Rig, s: SessionId, body: serde_json::Value) -> Result<Answer, Refusal> {
    let mut cmd = json!({"method": "turn.submit", "session": s, "expect": rig.rev(s)});
    for (k, v) in body.as_object().unwrap() {
        cmd[k] = v.clone();
    }
    rig.send(cmd)
}

fn frames_of(rig: &Rig, input: TurnId) -> Vec<String> {
    rig.harness_sent()
        .into_iter()
        .find_map(|a| match a {
            HarnessAction::Prompt { input: i, frames } if i == input => Some(frames),
            HarnessAction::Steer { steer, frames } if steer == input => Some(frames),
            _ => None,
        })
        .expect("written")
}

fn decoded(frames: &[String]) -> Vec<(String, String)> {
    frames
        .iter()
        .map(|f| {
            let open = f.split('\n').next().unwrap();
            let id = open
                .split("id=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            let origin = open
                .split("origin=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            (id.to_owned(), origin.to_owned())
        })
        .collect()
}

// ---- Row S8 -------------------------------------------------------------------

/// Section 4: every launch hands the backend the grant's write roots, the
/// first and the one a reopen (row S8) makes, so containment and policy
/// agree on what the session may write.
#[test]
fn every_launch_hands_the_backend_the_grants_write_roots() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let grant = rig.session(s).write_roots.clone();
    assert!(!grant.is_empty(), "the open names write roots");
    quiesce(&mut rig, s);
    receipt(submit(&mut rig, s, json!({"prompt": "again"})));
    let roots = rig.backend.launch_roots();
    assert_eq!(
        roots,
        vec![(s, InstanceNo(1), grant.clone()), (s, InstanceNo(2), grant)]
    );
}

/// Section 4.6: every launch hands the backend the digest the open named,
/// so a reopened session has the instructions it started with.
#[test]
fn every_launch_hands_the_backend_the_opens_instructions_digest() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let digest = Digest::of(b"instructions");
    assert_eq!(rig.session(s).instructions, digest, "as the open named it");
    quiesce(&mut rig, s);
    receipt(submit(&mut rig, s, json!({"prompt": "again"})));
    assert_eq!(
        rig.backend.launch_instructions(),
        vec![(s, InstanceNo(1), digest), (s, InstanceNo(2), digest)]
    );
}

#[test]
fn row_s8_a_submit_reopens_a_quiesced_session_with_resume_and_the_turn_waits() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    receipt(submit(&mut rig, s, json!({"prompt": "again"})));
    let sess = rig.session(s);
    assert_eq!(sess.state, SessionState::Opening);
    assert_eq!(sess.instance, InstanceNo(2));
    let launched = sess.launch_start.expect("launched");
    assert_eq!(launched.start, StartKind::Resume);
    let t = sess.turn.unwrap();
    assert_eq!(rig.turn_state(t), TurnState::Waiting);
    assert!(
        rig.backend
            .calls()
            .contains(&BackendCall::Launch(s, InstanceNo(2)))
    );
    assert!(
        rig.harness_sent().is_empty(),
        "nothing before the handshake"
    );
    // Row S2: the handshake starts the waiting turn and writes its prompt.
    rig.ready(s, InstanceNo(2));
    assert_eq!(rig.turn_state(t), TurnState::Running);
    let frames = frames_of(&rig, t);
    assert_eq!(decoded(&frames), vec![(t.to_string(), "owner".into())]);
}

#[test]
fn row_s8_fresh_with_a_seed_delivers_two_frames_each_under_its_own_origin() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.serve_seat(s);
    quiesce(&mut rig, s);
    // Decision D2: the service supplies the seed; the owner submits.
    receipt(rig.send_as(
        &Caller::Service(ProviderName::new(SERVICE)),
        json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "start": "fresh", "seed": "you are the reviewer"}),
    ));
    rig.random.queue(&[0x5eed]);
    receipt(submit(&mut rig, s, json!({"prompt": "review this"})));
    let t = rig.session(s).turn.unwrap();
    // The value is drawn at the input's last part, the submit; the seed
    // has no identifier of its own.
    assert_eq!(t, TurnId(0x5eed));
    assert_eq!(rig.session(s).launch_start.unwrap().start, StartKind::Fresh);
    assert!(
        rig.session(s).pending.is_empty(),
        "session.opening empties it"
    );
    rig.ready(s, InstanceNo(2));
    let frames = frames_of(&rig, t);
    assert_eq!(
        decoded(&frames),
        vec![
            (t.to_string(), format!("service:{SERVICE}")),
            (t.to_string(), "owner".into()),
        ]
    );
    assert!(frames[0].contains("you are the reviewer"));
    assert!(frames[1].contains("review this"));
}

#[test]
fn row_s8_a_refused_submit_leaves_the_configuration_unchanged() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rig.rev(s), "account": ACCOUNT_B}),
    ));
    let before = rig.session(s).pending;
    let steps = rig.events.steps().len();
    // `resume` with a changed account.
    assert_eq!(
        submit(&mut rig, s, json!({"prompt": "x", "start": "resume"})),
        Err(Refusal::Unsupported)
    );
    assert_eq!(rig.session(s).pending, before);
    assert_eq!(rig.events.steps().len(), steps);
    // An account change alone launches fresh under it, with no seed.
    receipt(submit(&mut rig, s, json!({"prompt": "x"})));
    let l = rig.session(s).launch_start.unwrap();
    assert_eq!(
        (l.start, l.seed, l.account.as_str()),
        (StartKind::Fresh, None, ACCOUNT_B)
    );
    assert_eq!(rig.session(s).account, ACCOUNT_B);
}

#[test]
fn row_s8_markers_not_removed_refuse_the_submit() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.backend.script(|f| f.cleanup_fails = true);
    quiesce(&mut rig, s);
    assert_eq!(
        submit(&mut rig, s, json!({"prompt": "x"})),
        Err(Refusal::Markers)
    );
    assert_eq!(rig.session(s).state, SessionState::Quiesced);
    // The removal is tried again at the next submit.
    rig.backend.script(|f| f.cleanup_fails = false);
    receipt(submit(&mut rig, s, json!({"prompt": "x"})));
    assert_eq!(rig.session(s).state, SessionState::Opening);
}

#[test]
fn row_s8_refuses_by_the_code_table() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    receipt(rig.send(json!({"method": "session.revoke", "session": s, "expect": rig.rev(s)})));
    assert_eq!(
        submit(&mut rig, s, json!({"prompt": "x"})),
        Err(Refusal::Revoked)
    );
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    let huge = "x".repeat(2 << 20);
    assert_eq!(
        submit(
            &mut rig,
            s,
            json!({"prompt": "x", "start": "fresh", "seed": huge})
        ),
        Err(Refusal::Limit)
    );
}

// ---- Rows T4a and T7 for a waiting turn -------------------------------------------

#[test]
fn row_t4a_a_waiting_turn_is_cancelled_and_nothing_is_sent() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    receipt(submit(&mut rig, s, json!({"prompt": "x"})));
    let t = rig.session(s).turn.unwrap();
    receipt(rig.cancel(s, t));
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    // The launch goes on, and the session opens with no turn.
    rig.ready(s, InstanceNo(2));
    assert_eq!(rig.session(s).state, SessionState::Open);
    assert_eq!(rig.session(s).turn, None);
    assert!(rig.harness_sent().is_empty());
}

#[test]
fn row_t7_a_waiting_turn_ends_when_the_launch_stops() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    receipt(submit(&mut rig, s, json!({"prompt": "x"})));
    let t = rig.session(s).turn.unwrap();
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

#[test]
fn input_id_a_crash_before_the_handshake_replays_the_recorded_value_never_drawing_again() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    quiesce(&mut rig, s);
    rig.random.queue(&[0xfeed]);
    receipt(submit(&mut rig, s, json!({"prompt": "x"})));
    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.random.draws(), 0, "replay never draws");
    let t = TurnId(0xfeed);
    assert!(rig.session(s).used_ids.contains(&t));
    // Step R5: a waiting turn that never started ends.
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::KernelRestart
        }
    );
}

// ---- The content limit -------------------------------------------------------

#[test]
fn content_limit_output_over_the_limit_cancels_the_turn_and_it_ends_limit() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    rig.ev(
        s,
        HarnessEvent::Content {
            kind: ContentKind::Output,
            text: "a".repeat(600 * 1024),
        },
    );
    assert_eq!(rig.turn_state(t), TurnState::Running);
    rig.ev(
        s,
        HarnessEvent::Content {
            kind: ContentKind::Output,
            text: "b".repeat(600 * 1024),
        },
    );
    assert!(matches!(
        rig.turn_state(t),
        TurnState::Cancelling {
            cause: TurnCancelCause::Limit,
            ..
        }
    ));
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Limit
        }
    );
    assert_eq!(rig.session(s).state, SessionState::Open);
}

// Sections 3.10 and 3.12 (`turn.content`): tool calls, tool results, usage
// and compaction count against the content limit too. Every content record
// is counted at the size the reserve charges for it, so the limit also
// bounds each record's overhead (CEN-2D0E09F43E38).

const LIMIT: u64 = 1 << 20;

/// What the kernel charges for `record`: `record_size` of its encoded
/// length plus this owner's step framing.
fn charge(record: &Record) -> u64 {
    let cfg = mitzo_kernel::reserve::ReserveConfig {
        step_framing: mitzo_kernel::Step::framing(&mitzo_kernel::ids::OwnerId::new(common::OWNER)),
        ..Default::default()
    };
    cfg.charge(record)
}

fn output(s: SessionId, t: TurnId, kind: ContentKind, text: &str) -> Record {
    Record::ContentOutput {
        session: s,
        turn: t,
        kind,
        text: text.to_owned(),
    }
}

/// A running turn whose content is at least `room` and less than `room`
/// plus one alignment step short of the limit.
fn turn_with_room(room: u64) -> (Rig, SessionId, TurnId) {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let used = rig.kernel.state().turns[&t].content;
    let target = LIMIT - room;
    let at = |len: usize| used + charge(&output(s, t, ContentKind::Output, &"a".repeat(len)));
    let mut len = (target - used) as usize;
    len -= (at(len) - target) as usize;
    while at(len) > target {
        len -= 1;
    }
    rig.ev(
        s,
        HarnessEvent::Content {
            kind: ContentKind::Output,
            text: "a".repeat(len),
        },
    );
    let content = rig.kernel.state().turns[&t].content;
    assert!(
        content <= LIMIT - room && content + 16 > LIMIT - room,
        "{content}"
    );
    (rig, s, t)
}

fn tool_result(rig: &mut Rig, s: SessionId, call: &str, size: u64) {
    rig.ev(
        s,
        HarnessEvent::ToolResult {
            tool_call: call.into(),
            is_error: false,
            content: "r".repeat(size as usize),
        },
    );
}

fn cancelled_for_limit(rig: &Rig, t: TurnId) -> bool {
    matches!(
        rig.turn_state(t),
        TurnState::Cancelling {
            cause: TurnCancelCause::Limit,
            ..
        }
    )
}

#[test]
fn content_limit_a_tool_result_over_the_limit_ends_the_turn_limit() {
    let (mut rig, s, t) = turn_with_room(4_000);
    rig.hook(s, "c1", "Bash");
    let op = rig.op(s, "c1");
    assert_eq!(rig.turn_state(t), TurnState::Running);
    tool_result(&mut rig, s, "c1", 4_000);
    // The result is recorded, and the turn is cancelled for the limit.
    assert_eq!(rig.op_state(op), mitzo_kernel::op::OpState::Completed);
    assert!(cancelled_for_limit(&rig, t));
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Limit
        }
    );
}

#[test]
fn content_limit_a_tool_result_within_the_limit_does_not() {
    let (mut rig, s, t) = turn_with_room(4_000);
    rig.hook(s, "c1", "Bash");
    tool_result(&mut rig, s, "c1", 1_000);
    assert!(rig.kernel.state().turns[&t].content <= LIMIT);
    assert_eq!(rig.turn_state(t), TurnState::Running);
}

#[test]
fn content_limit_usage_over_the_limit_ends_the_turn_limit() {
    let (mut rig, s, t) = turn_with_room(100);
    let before = rig.events.steps().len();
    rig.ev(
        s,
        HarnessEvent::Content {
            kind: ContentKind::Usage,
            text: "u".repeat(101),
        },
    );
    assert!(cancelled_for_limit(&rig, t));
    // Content past the limit is not recorded.
    let recorded = rig.events.steps()[before..]
        .iter()
        .flat_map(|(_, st)| st.records.clone())
        .any(|r| matches!(r, Record::ContentOutput { .. }));
    assert!(!recorded);
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Limit
        }
    );
}

#[test]
fn content_limit_usage_and_compaction_under_the_limit_are_recorded_and_counted() {
    let (mut rig, s, t) = turn_with_room(4_000);
    let before = rig.kernel.state().turns[&t].content;
    for kind in [ContentKind::Usage, ContentKind::Compaction] {
        rig.ev(
            s,
            HarnessEvent::Content {
                kind,
                text: "u".repeat(50),
            },
        );
    }
    let counted = charge(&output(s, t, ContentKind::Usage, &"u".repeat(50)))
        + charge(&output(s, t, ContentKind::Compaction, &"u".repeat(50)));
    assert_eq!(rig.kernel.state().turns[&t].content, before + counted);
    assert_eq!(rig.turn_state(t), TurnState::Running);
    let kinds: Vec<ContentKind> = rig
        .events
        .steps()
        .iter()
        .flat_map(|(_, st)| st.records.clone())
        .filter_map(|r| match r {
            Record::ContentOutput { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ContentKind::Output,
            ContentKind::Usage,
            ContentKind::Compaction
        ]
    );
}

#[test]
fn content_limit_a_tool_call_over_the_limit_is_cancelled_with_its_turn() {
    let (mut rig, s, t) = turn_with_room(100);
    rig.ev(
        s,
        HarnessEvent::Hook {
            tool_call: "big".into(),
            tool: mitzo_kernel::ids::ToolName::new("Bash"),
            args: json!({"cmd": "z".repeat(200)}),
        },
    );
    let op = rig.op(s, "big");
    // Row 10 cancels the proposal in the cancel's step; policy never
    // decides it, and the report is answered deny.
    assert!(matches!(
        rig.op_state(op),
        mitzo_kernel::op::OpState::Cancelled { .. }
    ));
    assert!(cancelled_for_limit(&rig, t));
    assert_eq!(rig.allows("big"), 0);
    assert_eq!(rig.denies("big"), 1);
}

/// CEN-2D0E09F43E38 and CEN-578052E9A932: a stream of many empty and
/// small content events cannot overdraw the reserve. Each record is counted
/// at its charged size, so the stream reaches the limit, the turn ends
/// `limit`, and nothing is charged beyond the turn's allowance.
#[test]
fn content_limit_many_empty_and_small_content_events_never_overdraw_the_reserve() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.reserve.content_limit = 16 * 1024;
    });
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let mut events = 0;
    while rig.turn_state(t) == TurnState::Running {
        let text = if events % 2 == 0 {
            String::new()
        } else {
            "a".into()
        };
        rig.ev(
            s,
            HarnessEvent::Content {
                kind: ContentKind::Output,
                text,
            },
        );
        events += 1;
        assert!(events < 10_000, "the limit never bounded the stream");
        assert_eq!(rig.kernel.state().ledger.overdrawn(), 0, "after {events}");
    }
    assert!(cancelled_for_limit(&rig, t));
    assert!(rig.kernel.state().turns[&t].content <= 16 * 1024);
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Limit
        }
    );
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- Row T9 and its refusals --------------------------------------------------

#[test]
fn row_t9_a_steer_is_accepted_written_and_framed_under_its_own_identifier() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "also do y");
    assert_eq!(steer_state(&rig, st), SteerState::Written);
    let frames = frames_of(&rig, st);
    assert_eq!(decoded(&frames), vec![(st.to_string(), "owner".into())]);
    // Rule `STEER-one`: one pending steer at a time.
    assert_eq!(
        rig.send(steer_cmd(&rig, s, t, "and z")),
        Err(Refusal::SteerPending)
    );
}

#[test]
fn row_t9_refusals_unsupported_stale_no_running_turn_and_limit() {
    // Steering off in the manifest.
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    assert_eq!(
        rig.send(steer_cmd(&rig, s, t, "y")),
        Err(Refusal::Unsupported)
    );

    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    // Another instance, or another turn: stale.
    assert_eq!(
        rig.send(
            json!({"method": "turn.steer", "session": s, "turn": t, "instance": 9, "text": "y"})
        ),
        Err(Refusal::Stale)
    );
    assert_eq!(
        rig.send(json!({"method": "turn.steer", "session": s, "turn": TurnId(42), "instance": 1, "text": "y"})),
        Err(Refusal::Stale)
    );
    // The steer limit (rule `LIM-steers`): three per turn here.
    for i in 0..3 {
        let st = steer(&mut rig, s, t, &format!("s{i}"));
        rig.ev(s, HarnessEvent::InputQueued { input: st });
        rig.ev(s, HarnessEvent::InputCompleted { input: st });
        assert_eq!(steer_state(&rig, st), SteerState::Taken);
    }
    assert_eq!(rig.send(steer_cmd(&rig, s, t, "s3")), Err(Refusal::Limit));
    // A cancelling turn has no running turn.
    receipt(rig.cancel(s, t));
    assert_eq!(
        rig.send(steer_cmd(&rig, s, t, "late")),
        Err(Refusal::NoRunningTurn)
    );
}

#[test]
fn row_t9a_a_steer_is_taken_only_on_positive_evidence() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "y");
    // Completed without a report that it was queued: counted, not taken.
    rig.ev(s, HarnessEvent::InputCompleted { input: st });
    assert_eq!(steer_state(&rig, st), SteerState::Written);
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    rig.ev(s, HarnessEvent::InputCompleted { input: st });
    assert_eq!(steer_state(&rig, st), SteerState::Taken);
    rig.turn_result(s, t, false);
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn row_t9b_a_refused_steer_is_discarded_the_instance_stays_and_a_second_is_admitted() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "y");
    rig.ev(s, HarnessEvent::InputRefused { input: st });
    assert_eq!(
        steer_state(&rig, st),
        SteerState::Discarded {
            cause: DiscardCause::Refused
        }
    );
    let second = steer(&mut rig, s, t, "z");
    assert_eq!(steer_state(&rig, second), SteerState::Written);
    // A late refusal for a steer with an outcome is dropped and counted.
    rig.ev(s, HarnessEvent::InputRefused { input: st });
    assert_eq!(rig.session(s).state, SessionState::Open);
}

#[test]
fn row_t9_a_steer_still_queued_when_its_turn_ends_is_not_delivered() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    rig.full(Dest::Harness, true);
    let st = steer(&mut rig, s, t, "y");
    assert_eq!(steer_state(&rig, st), SteerState::Accepted);
    rig.turn_result(s, t, false);
    assert_eq!(steer_state(&rig, st), SteerState::NotDelivered);
    rig.full(Dest::Harness, false);
    rig.kernel.transport_ready(s, &Dest::Harness).unwrap();
    assert!(
        !rig.harness_sent()
            .iter()
            .any(|a| matches!(a, HarnessAction::Steer { .. }))
    );
    assert_eq!(rig.session(s).state, SessionState::Open);
}

// ---- Rows T10 and T10a ----------------------------------------------------------

#[test]
fn row_t10_a_queued_steer_left_over_becomes_the_next_turn_in_the_same_step() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "next");
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    rig.turn_result(s, t, false);
    assert_eq!(steer_state(&rig, st), SteerState::BecameTurn);
    assert_eq!(rig.session(s).turn, Some(st), "its ID is the steer's");
    assert_eq!(rig.turn_state(st), TurnState::Running);
    let (_, last) = rig.events.steps().pop().unwrap();
    // Section 3.12: the turn it becomes carries the steer's digest.
    assert!(last.records.iter().any(|r| matches!(
        r,
        Record::TurnStarted { turn, digest, from_steer: true, .. }
            if *turn == st && *digest == mitzo_kernel::record::Digest::of(b"next")
    )));
    assert!(
        last.records
            .iter()
            .any(|r| matches!(r, Record::TurnEnded { .. }))
    );
    assert!(
        last.records
            .iter()
            .any(|r| matches!(r, Record::SteerBecameTurn { .. }))
    );
    // Row T10a holds when the instance reports it started and announces it.
    rig.ev(s, HarnessEvent::InputStarted { input: st });
    rig.ev(s, HarnessEvent::TurnAnnounced);
    rig.at(rig.now + 10_000);
    assert_eq!(rig.session(s).state, SessionState::Open);
    rig.turn_result(s, st, false);
    assert_eq!(rig.session(s).turn, None);
}

#[test]
fn row_t10a_a_steers_turn_not_started_within_the_deadline_stops_the_instance() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "next");
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    rig.turn_result(s, t, false);
    rig.at(rig.now + 2_000);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(
        rig.turn_state(st),
        TurnState::Ended {
            reason: TurnEndReason::Failed
        }
    );
}

#[test]
fn row_t10a_a_turn_announced_for_another_input_stops_the_instance() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    rig.ev(s, HarnessEvent::InputStarted { input: TurnId(77) });
    rig.ev(s, HarnessEvent::TurnAnnounced);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    let _ = t;
}

#[test]
fn row_t10_a_steer_becomes_a_turn_the_store_reaches_its_bound_and_a_cancel_succeeds() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        let m = manifest_with(Capabilities {
            interrupt_stops_tools: true,
            steering: true,
            resume_across_accounts: false,
        });
        c.manifests.insert(HARNESS.to_owned(), m);
        c.capacity = 3 << 20;
    });
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "next");
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    rig.turn_result(s, t, false);
    assert_eq!(rig.session(s).turn, Some(st));
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": n})) {
            Ok(Answer::Admitted(_)) => n += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 100_000, "the store never filled");
    }
    receipt(rig.cancel(s, st));
    assert!(matches!(rig.turn_state(st), TurnState::Cancelling { .. }));
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

// ---- The steer table: the instance is ended ----------------------------------------

#[test]
fn a_cancel_that_leaves_a_steer_queued_ends_the_instance() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "y");
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    receipt(rig.cancel(s, t));
    rig.turn_result(s, t, true);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(records(&rig).contains(&Record::SessionStopping {
        session: s,
        cause: StopCause::SteerUnresolved
    }));
    assert_eq!(
        steer_state(&rig, st),
        SteerState::Discarded {
            cause: DiscardCause::LeftOver
        }
    );
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Cancelled
        }
    );
}

#[test]
fn a_left_over_steer_never_reported_queued_ends_the_instance() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "y");
    rig.turn_result(s, t, false);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(
        steer_state(&rig, st),
        SteerState::Discarded {
            cause: DiscardCause::LeftOver
        }
    );
}

#[test]
fn the_instance_exiting_with_a_written_steer_discards_it_in_the_stops_step() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "y");
    rig.ev(s, HarnessEvent::Exited);
    assert_eq!(
        steer_state(&rig, st),
        SteerState::Discarded {
            cause: DiscardCause::Stopped
        }
    );
}

// ---- Step R5 for steers ---------------------------------------------------------

#[test]
fn step_r5_a_steer_recorded_and_not_written_is_delivery_unknown_and_never_sent_again() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    rig.full(Dest::Harness, true);
    let st = steer(&mut rig, s, t, "y");
    let rig = rig.restart().expect("restarts");
    assert_eq!(steer_state(&rig, st), SteerState::DeliveryUnknown);
    assert!(
        !rig.harness_sent()
            .iter()
            .any(|a| matches!(a, HarnessAction::Steer { .. }))
    );

    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "y");
    let rig = rig.restart().expect("restarts");
    assert_eq!(
        steer_state(&rig, st),
        SteerState::Discarded {
            cause: DiscardCause::KernelRestart
        }
    );
}

// ---- Rule `ORIGIN` ------------------------------------------------------------------

/// A steering kernel where the owner granted the provider and a second
/// provider, `other`, `deliver` in session 2 (revision 21); session 1 holds a
/// `post` operation dispatched to the provider; session 2 has a running turn.
fn provider_steering() -> (Rig, SessionId, SessionId, TurnId, mitzo_kernel::op::OpId) {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        let m = manifest_with(Capabilities {
            interrupt_stops_tools: true,
            steering: true,
            resume_across_accounts: false,
        });
        c.manifests.insert(HARNESS.to_owned(), m);
        c.providers.insert(ProviderName::new("other"));
    });
    let a = rig.open_ready();
    rig.connect();
    rig.turn(a, "x");
    rig.inband(a, "k1", "post");
    let op = rig.op(a, "k1");
    let b = rig.open_ready();
    assert_eq!(b, SessionId(2));
    for name in [common::PROVIDER, "other"] {
        receipt(rig.serve(b, name, true, false));
    }
    let tb = rig.turn(b, "y");
    (rig, a, b, tb, op)
}

fn provider_steer(
    rig: &mut Rig,
    caller: &Caller,
    s: SessionId,
    t: TurnId,
    op: Option<mitzo_kernel::op::OpId>,
) -> Result<Answer, Refusal> {
    let mut cmd = steer_cmd(rig, s, t, "from a");
    if let Some(op) = op {
        cmd["operation"] = serde_json::to_value(op).unwrap();
    }
    rig.send_as(caller, cmd)
}

/// Section 3.5: a provider's steer naming an operation it serves takes that
/// operation's session as its origin, in flight and once completed.
#[test]
fn origin_a_providers_steer_names_its_operation_and_takes_that_sessions_origin() {
    let (mut rig, a, b, tb, op) = provider_steering();
    let provider = Caller::Provider(provider());
    // In flight.
    receipt(provider_steer(&mut rig, &provider, b, tb, Some(op)));
    let st = last_steer(&rig);
    assert_eq!(
        rig.kernel.state().steers[&st].origin,
        Origin::Agent { session: a }
    );
    let frames = frames_of(&rig, st);
    assert_eq!(decoded(&frames)[0].1, format!("agent:{a}"));
    // Completed: "a completed operation is enough". The first steer is
    // taken once the harness reports it.
    rig.ev(b, HarnessEvent::InputQueued { input: st });
    rig.ev(b, HarnessEvent::InputCompleted { input: st });
    rig.provider_msg(ProviderMsg::Result {
        op,
        ok: true,
        content: "done".into(),
        not_applied: false,
    })
    .unwrap();
    receipt(provider_steer(&mut rig, &provider, b, tb, Some(op)));
    let st2 = last_steer(&rig);
    assert_ne!(st2, st);
    assert_eq!(
        rig.kernel.state().steers[&st2].origin,
        Origin::Agent { session: a }
    );
}

/// The refusals, each `forbidden` with nothing written: no operation
/// (CEN-70AD0E9806F9); another provider's, an unknown, another
/// generation's or a denied operation (CEN-96E8F4CD2C14); and a session the
/// configuration does not name for the provider (CEN-023027B309E8, see r21
/// question).
#[test]
fn origin_a_providers_steer_that_does_not_check_is_forbidden() {
    let (mut rig, a, b, tb, op) = provider_steering();
    let provider = Caller::Provider(provider());
    let other = Caller::Provider(ProviderName::new("other"));
    let unknown = mitzo_kernel::op::OpId {
        generation: op.generation,
        n: op.n + 100,
    };
    let older = mitzo_kernel::op::OpId {
        generation: op.generation + 1,
        n: op.n,
    };
    rig.provider_msg(ProviderMsg::Lost).unwrap();
    rig.inband(a, "k2", "post");
    let denied = rig.op(a, "k2");
    assert!(matches!(
        rig.op_state(denied),
        mitzo_kernel::op::OpState::Denied { .. }
    ));
    let c = rig.open_ready();
    let tc = rig.turn(c, "z");
    let steps = rig.events.steps().len();
    for (caller, s, t, op, what) in [
        (&provider, b, tb, None, "no operation"),
        (&other, b, tb, Some(op), "another provider's"),
        (&provider, b, tb, Some(unknown), "unknown"),
        (&provider, b, tb, Some(older), "another generation's"),
        (&provider, b, tb, Some(denied), "denied"),
        (
            &provider,
            c,
            tc,
            Some(op),
            "a session not configured for it",
        ),
    ] {
        assert_eq!(
            provider_steer(&mut rig, caller, s, t, op),
            Err(Refusal::Forbidden),
            "{what}"
        );
    }
    assert_eq!(rig.events.steps().len(), steps);
    assert!(rig.kernel.state().steers.is_empty());
}

#[test]
fn the_steer_allowance_is_given_back_at_each_outcome() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let held = rig.kernel.held();
    let st = steer(&mut rig, s, t, "y");
    assert!(rig.kernel.held() > held);
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    rig.ev(s, HarnessEvent::InputCompleted { input: st });
    assert_eq!(rig.kernel.held(), held);
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
    let _ = ACCOUNT_B;
}

/// CEN-33821031E77C, and revision 21 (E1): a service's steer goes only to a
/// session where it holds `deliver`; another session's is `forbidden`, with
/// nothing written.
#[test]
fn origin_a_services_steer_goes_only_to_a_session_where_it_holds_deliver() {
    let mut rig = steering();
    let named = rig.open_ready();
    rig.serve_seat(named);
    let tn = rig.turn(named, "x");
    let other = rig.open_ready();
    let to = rig.turn(other, "y");
    let service = Caller::Service(ProviderName::new(SERVICE));
    let steps = rig.events.steps().len();
    assert_eq!(
        rig.send_as(&service, steer_cmd(&rig, other, to, "from the seat")),
        Err(Refusal::Forbidden)
    );
    assert_eq!(rig.events.steps().len(), steps);
    receipt(rig.send_as(&service, steer_cmd(&rig, named, tn, "from the seat")));
    let st = last_steer(&rig);
    assert_eq!(
        rig.kernel.state().steers[&st].origin,
        Origin::Service {
            name: ProviderName::new(SERVICE)
        }
    );
}

/// CEN-C65A3205285A: a service's or a provider's steer to a session it may
/// not reach is `forbidden` at step 3, whether or not the session exists and
/// whatever turn or instance it names; only a reachable session's turn is
/// judged (`stale`).
#[test]
fn step_3_a_steer_to_an_unreachable_session_is_forbidden_before_it_is_judged() {
    let mut rig = steering();
    let named = rig.open_ready();
    rig.serve_seat(named);
    let tn = rig.turn(named, "x");
    let other = rig.open_ready();
    let to = rig.turn(other, "y");
    let service = Caller::Service(ProviderName::new(SERVICE));
    let provider = Caller::Provider(provider());
    let stranger = TurnId(0xdead_beef);
    let mut missing = steer_cmd(&rig, other, to, "hi");
    missing["session"] = json!(99);
    let cases = [
        (steer_cmd(&rig, other, to, "hi"), "exists, its running turn"),
        (
            steer_cmd(&rig, other, stranger, "hi"),
            "exists, another turn",
        ),
        (missing, "does not exist"),
    ];
    let steps = rig.events.steps().len();
    for (cmd, what) in cases {
        for caller in [&service, &provider] {
            assert_eq!(
                rig.send_as(caller, cmd.clone()),
                Err(Refusal::Forbidden),
                "{caller:?}: {what}"
            );
        }
    }
    assert_eq!(rig.events.steps().len(), steps);
    // A reachable session naming a turn that is not its own: `stale`.
    assert_eq!(
        rig.send_as(&service, steer_cmd(&rig, named, stranger, "hi")),
        Err(Refusal::Stale)
    );
    let _ = tn;
}

/// CEN-578052E9A932: at row T10, if the store cannot pay for the new turn's
/// allowance, the instance is ended (`steer_unresolved`) instead, and the
/// steer is discarded as left over.
#[test]
fn row_t10_a_steers_turn_that_cannot_be_paid_for_ends_the_instance() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        let m = manifest_with(Capabilities {
            interrupt_stops_tools: true,
            steering: true,
            resume_across_accounts: false,
        });
        c.manifests.insert(HARNESS.to_owned(), m);
        c.capacity = 3 << 20;
    });
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let st = steer(&mut rig, s, t, "next");
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    // The old turn spends much of its allowance on output, so what its end
    // gives back is less than a whole turn's allowance; then fill the store.
    rig.ev(
        s,
        HarnessEvent::Content {
            kind: ContentKind::Output,
            text: "a".repeat(512 * 1024),
        },
    );
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": n})) {
            Ok(Answer::Admitted(_)) => n += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 100_000, "the store never filled");
    }
    rig.turn_result(s, t, false);
    assert!(records(&rig).contains(&Record::SessionStopping {
        session: s,
        cause: StopCause::SteerUnresolved
    }));
    assert_eq!(
        steer_state(&rig, st),
        SteerState::Discarded {
            cause: DiscardCause::LeftOver
        }
    );
    assert!(!rig.kernel.state().turns.contains_key(&st));
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

/// CEN-8D5E8EB26285: a steer's content is counted once, against the turn it
/// becomes (row T10), and not against the turn it steered.
#[test]
fn row_t10_a_steers_content_counts_against_the_turn_it_becomes() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let before = rig.kernel.state().turns[&t].content;
    let st = steer(&mut rig, s, t, "the next thing to do");
    assert_eq!(rig.kernel.state().turns[&t].content, before);
    let counted = rig.kernel.state().steers[&st].content;
    assert!(counted > 0);
    rig.ev(s, HarnessEvent::InputQueued { input: st });
    rig.turn_result(s, t, false);
    assert_eq!(rig.session(s).turn, Some(st));
    assert_eq!(rig.kernel.state().turns[&st].content, counted);
}

/// CEN-BC41050A7E7E: the inputs remembered as started are the session's
/// own turn and pending steers, forgotten when they end; an input the
/// session does not have is a message outside the protocol.
#[test]
fn row_t10a_started_inputs_stay_bounded_and_an_unknown_one_is_a_violation() {
    let mut rig = steering();
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    for _ in 0..50 {
        rig.ev(s, HarnessEvent::InputStarted { input: t });
    }
    assert_eq!(rig.kernel.started_inputs(), 1);
    rig.turn_result(s, t, false);
    assert_eq!(rig.kernel.started_inputs(), 0);
    let t2 = rig.turn(s, "y");
    rig.ev(s, HarnessEvent::InputStarted { input: t2 });
    assert_eq!(rig.kernel.started_inputs(), 1);
    rig.ev(
        s,
        HarnessEvent::InputStarted {
            input: TurnId(0x1234),
        },
    );
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert_eq!(rig.kernel.started_inputs(), 0);
}

/// CEN-829E4729C914: a taken steer's text becomes part of its turn's input
/// and counts against that turn's content limit (row T9a); taken steers that
/// pass it cancel the turn (`content_limit`), and it ends `limit`.
#[test]
fn row_t9a_taken_steers_count_against_their_turn_and_passing_the_limit_ends_it() {
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        let m = manifest_with(Capabilities {
            interrupt_stops_tools: true,
            steering: true,
            resume_across_accounts: false,
        });
        c.manifests.insert(HARNESS.to_owned(), m);
        c.reserve.content_limit = 8 * 1024;
    });
    let s = rig.open_ready();
    let t = rig.turn(s, "x");
    let text = "s".repeat(3 * 1024);
    for i in 0..3 {
        let before = rig.kernel.state().turns[&t].content;
        let st = steer(&mut rig, s, t, &text);
        // Admitted: counted against no turn yet.
        assert_eq!(rig.kernel.state().turns[&t].content, before, "steer {i}");
        rig.ev(s, HarnessEvent::InputQueued { input: st });
        rig.ev(s, HarnessEvent::InputCompleted { input: st });
        assert_eq!(steer_state(&rig, st), SteerState::Taken);
        if rig.turn_state(t) != TurnState::Running {
            break;
        }
        assert_eq!(
            rig.kernel.state().turns[&t].content,
            before + rig.kernel.state().steers[&st].content
        );
    }
    assert!(matches!(
        rig.turn_state(t),
        TurnState::Cancelling {
            cause: TurnCancelCause::Limit,
            ..
        }
    ));
    rig.turn_result(s, t, true);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Limit
        }
    );
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

/// CEN-5BBCAAB7FFC6: a restart's seed is bounded as row S8 counts it, at
/// its record's charged size with room for the smallest prompt. A seed the
/// restart accepts never makes a minimal submit refuse `limit`; one too
/// large is refused at the restart.
#[test]
fn a_restarts_seed_is_bounded_as_the_reopen_counts_it() {
    const SMALL: u64 = 8 * 1024;
    let mut rig = Rig::start_with_config(mitzo_journal::sim::SimStorage::new(), |c| {
        c.reserve.content_limit = SMALL;
    });
    let s = rig.open_ready();
    let seed_of = |len: usize| "q".repeat(len);
    let counted = |len: usize| {
        let text = seed_of(len);
        charge(&Record::ContentSeed {
            session: s,
            digest: mitzo_kernel::record::Digest::of(text.as_bytes()),
            text,
        }) + charge(&Record::ContentInput {
            session: s,
            turn: TurnId(0),
            text: String::new(),
        })
    };
    let mut len = SMALL as usize;
    while counted(len) > SMALL {
        len -= 1;
    }
    // One byte more needs more room than the limit leaves.
    let mut over = len + 1;
    while counted(over) <= SMALL {
        over += 1;
    }
    assert_eq!(
        rig.send(
            json!({"method": "session.restart", "session": s, "expect": rig.rev(s),
            "start": "fresh", "seed": seed_of(over)})
        ),
        Err(Refusal::Limit)
    );
    receipt(rig.send(
        json!({"method": "session.restart", "session": s, "expect": rig.rev(s),
        "start": "fresh", "seed": seed_of(len)}),
    ));
    let i = rig.instance(s);
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Quiesced, rig.now)
        .unwrap();
    receipt(submit(&mut rig, s, json!({"prompt": ""})));
    assert!(rig.session(s).turn.is_some());
}
