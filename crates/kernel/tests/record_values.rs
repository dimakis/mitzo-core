//! Section 3.12: the values a client is shown that the kernel records, so a
//! consumer never computes them: a session's marker directory (rows S6 and
//! S11), an input's digest, and an operation's class and argument digest.

mod common;

use common::{Rig, receipt};
use mitzo_kernel::ids::SessionId;
use mitzo_kernel::op::EffectClass;
use mitzo_kernel::ports::ContainOutcome;
use mitzo_kernel::record::{Digest, Record};
use mitzo_kernel::state::SessionState;
use serde_json::json;

fn records(rig: &Rig) -> Vec<Record> {
    rig.events
        .steps()
        .into_iter()
        .flat_map(|(_, st)| st.records)
        .collect()
}

fn marker_dir(s: SessionId) -> Option<String> {
    Some(format!("markers/{s}"))
}

#[test]
fn rows_s6_and_s11_name_the_sessions_marker_directory() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let i = rig.instance(s);
    receipt(rig.send(json!({"method": "session.close", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Unavailable("scan".into()), 0)
        .expect("unavailable");
    receipt(rig.send(json!({"method": "session.abandon", "session": s, "expect": rig.rev(s)})));
    assert_eq!(rig.session(s).state, SessionState::Abandoned);
    let named: Vec<(&str, Option<String>)> = records(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::SessionUnavailable { marker_dir, .. } => Some(("unavailable", marker_dir)),
            Record::SessionAbandoned { marker_dir, .. } => Some(("abandoned", marker_dir)),
            _ => None,
        })
        .collect();
    assert_eq!(
        named,
        vec![("unavailable", marker_dir(s)), ("abandoned", marker_dir(s))]
    );
}

#[test]
fn a_turn_records_its_inputs_digest_and_a_waiting_turn_keeps_it() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "first prompt");
    rig.turn_result(s, t, false);
    // Quiesce, so the next submit waits for a launch (row S8).
    let i = rig.instance(s);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.kernel
        .containment_returned(s, i, ContainOutcome::Quiesced, rig.now)
        .expect("quiesced");
    let waiting = rig.turn(s, "second prompt");
    let i2 = rig.instance(s);
    rig.ready(s, i2);
    let digests: Vec<(&str, Digest)> = records(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::TurnStarted { digest, .. } => Some(("started", digest)),
            Record::TurnWaiting { digest, .. } => Some(("waiting", digest)),
            _ => None,
        })
        .collect();
    let first = Digest::of(b"first prompt");
    let second = Digest::of(b"second prompt");
    assert_eq!(
        digests,
        vec![("started", first), ("waiting", second), ("started", second)]
    );
    assert_eq!(rig.kernel.state().turns[&waiting].digest, second);
}

#[test]
fn a_proposal_records_its_class_and_the_digest_of_its_arguments_alone() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    rig.turn(s, "go");
    rig.hook(s, "c1", "Read");
    rig.hook(s, "c2", "Bash");
    let proposed: Vec<(EffectClass, Digest, Digest)> = records(&rig)
        .into_iter()
        .filter_map(|r| match r {
            Record::OpProposed {
                class,
                args_digest,
                digest,
                ..
            } => Some((class, args_digest, digest)),
            _ => None,
        })
        .collect();
    assert_eq!(proposed.len(), 2);
    for ((class, args_digest, digest), (want, call)) in proposed.into_iter().zip([
        (EffectClass::ReadOnly, "c1"),
        (EffectClass::Effectful, "c2"),
    ]) {
        assert_eq!(class, want);
        assert_eq!(
            args_digest,
            Digest::of(json!({"cmd": call}).to_string().as_bytes())
        );
        assert_ne!(
            args_digest, digest,
            "the operation's digest covers its tool"
        );
    }
}
