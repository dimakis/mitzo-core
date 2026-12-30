//! Revision 23 (section 3.6, step 6): what a revocation and a policy change
//! name. A busy session cannot keep the owner from taking authority away.
//!
//! Each command here is written, as bytes, before the session moves, and
//! arrives after it: that is the race.

mod common;

use common::{Rig, receipt};
use mitzo_kernel::ids::SessionId;
use mitzo_kernel::op::TurnState;
use mitzo_kernel::record::Mode;
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Answer, Caller, Refusal};
use serde_json::{Value, json};

fn revoke(s: SessionId) -> Value {
    json!({"method": "session.revoke", "session": s})
}

/// A change of mode, naming the policy revision of the session as it is now.
fn mode(rig: &Rig, s: SessionId, mode: Mode) -> Value {
    json!({"method": "session.set_mode", "session": s,
        "expect_policy": rig.session(s).policy, "mode": mode})
}

/// A change of the overrides, naming the policy revision as it is now.
fn overrides(rig: &Rig, s: SessionId, tools: &[&str]) -> Value {
    json!({"method": "session.set_overrides", "session": s,
        "expect_policy": rig.session(s).policy, "tools": tools})
}

fn arrives(rig: &mut Rig, raw: &[u8]) -> Result<Answer, Refusal> {
    let now = rig.now;
    rig.kernel.command(&Caller::Owner, raw, now)
}

#[test]
fn a_revocation_written_before_a_turn_starts_is_admitted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let (raw, before) = (rig.raw("revoke", revoke(s)), rig.rev(s));
    let t = rig.turn(s, "work");
    assert_ne!(rig.rev(s), before, "the turn moved the session revision");

    receipt(arrives(&mut rig, &raw));
    assert!(rig.session(s).revoked);
    // Row S4, at once, with row T7 for the turn that was running.
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    assert!(matches!(rig.turn_state(t), TurnState::Ended { .. }));
}

#[test]
fn a_revocation_written_before_a_turn_ends_is_admitted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "work");
    let (raw, before) = (rig.raw("revoke", revoke(s)), rig.rev(s));
    rig.turn_result(s, t, false);
    assert_ne!(rig.rev(s), before, "the turn moved the session revision");

    receipt(arrives(&mut rig, &raw));
    assert!(rig.session(s).revoked);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
    // The next turn is not admitted.
    let next = json!({"method": "turn.submit", "session": s,
        "expect": rig.rev(s), "prompt": "more"});
    assert!(rig.send(next).is_err());
}

#[test]
fn a_revocation_sent_again_is_never_stale() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let raw = rig.raw("revoke", revoke(s));
    let first = receipt(arrives(&mut rig, &raw));
    assert_eq!(arrives(&mut rig, &raw), Ok(Answer::Duplicate(first)));
    // Another one changes nothing and writes nothing, whatever moved.
    let steps = rig.events.steps().len();
    assert_eq!(rig.send(revoke(s)), Ok(Answer::NoEffect));
    assert_eq!(rig.events.steps().len(), steps);
}

#[test]
fn a_change_to_ask_written_before_a_turn_starts_is_admitted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    assert_eq!(rig.session(s).mode, Mode::Auto);
    let (raw, before) = (mode(&rig, s, Mode::Ask), rig.rev(s));
    let raw = rig.raw("ask", raw);
    rig.turn(s, "work");
    assert_ne!(rig.rev(s), before, "the turn moved the session revision");

    receipt(arrives(&mut rig, &raw));
    assert_eq!(rig.session(s).mode, Mode::Ask);
}

#[test]
fn a_change_to_ask_written_before_a_turn_ends_is_admitted() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let t = rig.turn(s, "work");
    let (raw, before) = (mode(&rig, s, Mode::Ask), rig.rev(s));
    let raw = rig.raw("ask", raw);
    rig.turn_result(s, t, false);
    assert_ne!(rig.rev(s), before, "the turn moved the session revision");

    receipt(arrives(&mut rig, &raw));
    assert_eq!(rig.session(s).mode, Mode::Ask);
}

/// Why the check is kept: a policy change can loosen permissions, and one
/// answered `no_effect` stores no receipt that would catch its retry.
#[test]
fn a_delayed_auto_does_not_undo_a_later_ask() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let auto = mode(&rig, s, Mode::Auto);
    let auto = rig.raw("auto", auto);
    assert_eq!(arrives(&mut rig, &auto), Ok(Answer::NoEffect));

    receipt({
        let ask = mode(&rig, s, Mode::Ask);
        rig.send(ask)
    });
    let steps = rig.events.steps().len();
    assert_eq!(arrives(&mut rig, &auto), Err(Refusal::Stale));
    assert_eq!(rig.session(s).mode, Mode::Ask);
    assert_eq!(rig.events.steps().len(), steps, "a refusal writes nothing");
}

#[test]
fn an_override_change_is_fenced_the_same_way() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let search = overrides(&rig, s, &["search"]);
    let search = rig.raw("search", search);
    // A turn does not make it stale.
    let t = rig.turn(s, "work");
    let first = receipt(arrives(&mut rig, &search));
    assert_eq!(rig.session(s).overrides.len(), 1);
    rig.turn_result(s, t, false);

    // The owner takes it back. The first command was admitted, so its retry
    // gets its receipt; the same change under a new ID, still naming the old
    // policy revision, is refused.
    let old = rig.session(s).policy;
    let none = overrides(&rig, s, &[]);
    receipt(rig.send(none));
    assert_eq!(arrives(&mut rig, &search), Ok(Answer::Duplicate(first)));
    let again = json!({"method": "session.set_overrides", "session": s,
        "expect_policy": old, "tools": ["search"]});
    assert_eq!(rig.send(again), Err(Refusal::Stale));
    assert!(rig.session(s).overrides.is_empty());
}

/// The limit that remains: the mode and the overrides share one policy
/// revision, so either change makes one written before it stale.
#[test]
fn another_policy_change_first_still_makes_one_stale() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let ask = mode(&rig, s, Mode::Ask);
    let ask = rig.raw("ask", ask);
    let search = overrides(&rig, s, &["search"]);
    receipt(rig.send(search));
    assert_eq!(arrives(&mut rig, &ask), Err(Refusal::Stale));
    // Read again and sent again, it works.
    let ask = mode(&rig, s, Mode::Ask);
    receipt(rig.send(ask));
    assert_eq!(rig.session(s).mode, Mode::Ask);
}

/// Step 2: none of the three carries the session revision any more, and a
/// policy change must name the policy revision. An older client is refused
/// `invalid`; its session revision is never read as a policy revision.
#[test]
fn the_old_members_are_invalid() {
    let mut rig = Rig::new();
    let s = rig.open_ready();
    let (rev, policy) = (rig.rev(s), rig.session(s).policy);
    for cmd in [
        json!({"method": "session.revoke", "session": s, "expect": rev}),
        json!({"method": "session.revoke", "session": s, "expect_policy": policy}),
        json!({"method": "session.set_mode", "session": s, "mode": "ask"}),
        json!({"method": "session.set_mode", "session": s, "expect": rev, "mode": "ask"}),
        json!({"method": "session.set_mode", "session": s, "expect": rev,
            "expect_policy": policy, "mode": "ask"}),
        json!({"method": "session.set_mode", "session": s, "expect_policy": null, "mode": "ask"}),
        json!({"method": "session.set_overrides", "session": s, "tools": []}),
        json!({"method": "session.set_overrides", "session": s, "expect": rev, "tools": []}),
    ] {
        assert_eq!(rig.send(cmd.clone()), Err(Refusal::Invalid), "{cmd}");
    }
    assert!(!rig.session(s).revoked);
    assert_eq!(rig.session(s).mode, Mode::Auto);
}
