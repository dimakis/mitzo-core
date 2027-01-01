//! Section 4.7.1, rows W1 and W1a: a session's relay holds a write, and the
//! kernel records it as one operation or refuses it, over a stub relay.
//!
//! Each test names the judge's scenario it mirrors. A scenario's steps that
//! decide, reject or release a write (`op.awaiting_approval`, an approval's
//! answer, `relay release`) are left out: rows W2 to W7 are not built, and a
//! held write stays `proposed`. Where a scenario makes room by rejecting a
//! write, the test says what it does instead.

mod common;

use std::collections::BTreeMap;

use common::{
    INSTALLATION, REPO_READ, REPO_REDUCED, REPO_WRITE, Rig, receipt, with_network as add_network,
};
use mitzo_journal::sim::SimStorage;
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::network::{DEFAULT_PROTECTED_REF, Renewal, RepositoryId};
use mitzo_kernel::op::{
    CancelCause, DenyReason, EffectClass, OpId, OpKind, OpState, TurnEndReason, TurnState,
};
use mitzo_kernel::ports::{Account, ContainOutcome};
use mitzo_kernel::record::{Digest, Mode, Record, StopCause};
use mitzo_kernel::state::SessionState;
use mitzo_kernel::{Config, Refusal};
use mitzo_relay_control::write::{
    BoundBody, BoundCommand, BoundTarget, Hold, HoldAnswer, HoldRefusal, ShownText, WireBinding,
    WriteClass,
};
use mitzo_relay_control::{Answer, Ask, FinalReport, NoReason, Route};
use serde_json::json;

const MIB: u64 = 1 << 20;
const HOUR: u64 = 3_600_000;

const HELD: HoldAnswer = HoldAnswer::Held;

fn no(reason: HoldRefusal) -> HoldAnswer {
    HoldAnswer::Refused(reason)
}

/// A kernel whose sessions are given the test network's grant and open in
/// `mode`, with its configuration changed by `f`.
fn rig(mode: Mode, f: impl FnOnce(&mut Config)) -> Rig {
    let mut rig = Rig::start_with_config(SimStorage::new(), |c| {
        add_network(c);
        f(c);
    });
    rig.backend.script(|s| {
        s.accounts
            .insert(common::APP_LABEL.to_owned(), Account::usable("github-app"));
    });
    rig.open_mode = mode;
    rig
}

/// As the judge's `start`: an open session, ready, with a running turn.
fn start(rig: &mut Rig) -> SessionId {
    let s = rig.open_ready();
    rig.turn(s, "go");
    s
}

/// A stub of one launch's relay: it holds requests numbered from 1.
struct Relay {
    session: SessionId,
    instance: InstanceNo,
    next: u64,
}

impl Relay {
    fn of(rig: &Rig, session: SessionId) -> Self {
        Self {
            session,
            instance: rig.instance(session),
            next: 0,
        }
    }

    /// The binding of this launch's next request: a push of one new branch.
    fn push_binding(&mut self, size: u64) -> WireBinding {
        self.next += 1;
        WireBinding {
            body: BoundBody {
                length: size,
                sha256: "0a".repeat(32),
            },
            commands: Some(vec![create("topic")]),
            document: None,
            headers: BTreeMap::from([("Git-Protocol".to_owned(), "version=2".to_owned())]),
            host: "github.com".to_owned(),
            installation: INSTALLATION.0,
            launch: self.instance.0,
            method: "POST".to_owned(),
            operation: None,
            path: "/octo/write.git/git-receive-pack".to_owned(),
            repository: REPO_WRITE.0,
            request: self.next,
            targets: None,
        }
    }

    /// As [`push_binding`](Self::push_binding), for a comment.
    fn comment_binding(&mut self, size: u64) -> WireBinding {
        WireBinding {
            commands: None,
            document: Some("0b".repeat(32)),
            host: "api.github.com".to_owned(),
            operation: Some("comment".to_owned()),
            path: "/graphql".to_owned(),
            targets: Some(vec![BoundTarget {
                author: Some("agent".to_owned()),
                kind: "pull_request".to_owned(),
                number: 9,
                repository: REPO_WRITE.0,
            }]),
            ..self.push_binding(size)
        }
    }

    fn hold(&self, rig: &mut Rig, hold: &Hold) -> HoldAnswer {
        rig.kernel
            .relay_hold(self.session, self.instance, hold, rig.now)
    }

    /// Hold a push of `size` bytes that creates one branch.
    fn push(&mut self, rig: &mut Rig, size: u64) -> HoldAnswer {
        let binding = self.push_binding(size);
        self.hold(rig, &hold_of(WriteClass::Push, &binding))
    }

    /// Hold a push that creates `n` branches.
    fn push_of(&mut self, rig: &mut Rig, n: usize) -> HoldAnswer {
        let mut binding = self.push_binding(1);
        binding.commands = Some((1..=n).map(|i| create(&format!("b{i:02}"))).collect());
        self.hold(rig, &hold_of(WriteClass::Push, &binding))
    }

    /// Hold a comment of `size` bytes on the agent's own pull request.
    fn comment(&mut self, rig: &mut Rig, size: u64) -> HoldAnswer {
        let binding = self.comment_binding(size);
        self.hold(rig, &hold_of(WriteClass::PrWrite, &binding))
    }

    /// Hold a push to another repository.
    fn push_to(&mut self, rig: &mut Rig, repository: RepositoryId) -> HoldAnswer {
        let mut binding = self.push_binding(1);
        binding.repository = repository.0;
        self.hold(rig, &hold_of(WriteClass::Push, &binding))
    }

    /// Hold a comment in another repository.
    fn comment_in(&mut self, rig: &mut Rig, repository: RepositoryId) -> HoldAnswer {
        let mut binding = self.comment_binding(1);
        binding.repository = repository.0;
        for target in binding.targets.iter_mut().flatten() {
            target.repository = repository.0;
        }
        self.hold(rig, &hold_of(WriteClass::PrWrite, &binding))
    }

    /// The operation of the request held last.
    fn op(&self, rig: &Rig) -> Option<OpId> {
        rig.kernel
            .state()
            .writes
            .get(&(self.session, self.instance, self.next))
            .copied()
    }

    /// A model request, as the same relay asks for it.
    fn ask(&self, rig: &mut Rig, id: u64) -> Answer {
        let ask = Ask::request(id, Route::Messages);
        rig.kernel
            .relay_ask(self.session, self.instance, &ask, rig.now)
    }
}

/// The command that creates a branch.
fn create(branch: &str) -> BoundCommand {
    BoundCommand {
        new: "1".repeat(40),
        old: "0".repeat(40),
        name: format!("refs/heads/{branch}"),
    }
}

fn hold_of(class: WriteClass, binding: &WireBinding) -> Hold {
    Hold {
        id: binding.request,
        class,
        binding: binding.canonical(),
        shown: ShownText::default(),
    }
}

/// The number of durable steps so far, as the judge's `observe.log` marks a
/// place in the log.
fn mark(rig: &Rig) -> usize {
    rig.events.steps().len()
}

/// Each step's records since a mark.
fn since(rig: &Rig, mark: usize) -> Vec<Vec<Record>> {
    rig.events
        .steps()
        .into_iter()
        .skip(mark)
        .map(|(_, step)| step.records)
        .collect()
}

/// How often row W1a refused for this reason.
fn refusals(rig: &Rig, reason: HoldRefusal) -> u64 {
    rig.kernel
        .diagnostic_counts()
        .get(&("row_w1a", reason.code()))
        .copied()
        .unwrap_or(0)
}

/// The writes the kernel has as operations, of any session.
fn writes(rig: &Rig) -> usize {
    rig.kernel.state().writes.len()
}

fn held_bytes(rig: &Rig) -> u64 {
    rig.kernel
        .state()
        .ops
        .values()
        .map(|o| o.held_bytes())
        .sum()
}

// ---- Row W1 ----------------------------------------------------------------

/// Mirrors `w1-write-belongs-to-its-session`.
#[test]
fn w1_a_write_belongs_to_its_session_whether_or_not_a_turn_is_running() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let t = rig.session(s).turn.expect("a turn");
    let mut relay = Relay::of(&rig, s);
    let grant = rig.session(s).network.expect("a grant").digest();

    let before = mark(&rig);
    let first = relay.push_binding(700);
    assert_eq!(
        relay.hold(&mut rig, &hold_of(WriteClass::Push, &first)),
        HELD
    );
    let w1 = relay.op(&rig).expect("an operation");
    let steps = since(&rig, before);
    assert_eq!(steps.len(), 1, "{steps:?}");
    let [
        Record::OpProposed {
            op,
            session,
            instance,
            turn,
            op_kind,
            tool,
            tool_call,
            class,
            held,
            write: Some(write),
            ..
        },
    ] = steps[0].as_slice()
    else {
        panic!("one proposal: {steps:?}")
    };
    assert_eq!((*op, *session, *instance), (w1, s, relay.instance));
    assert_eq!(*turn, Some(t), "the running turn, as information");
    assert_eq!(*op_kind, OpKind::R);
    assert_eq!(tool.0, "R-push");
    assert_eq!(tool_call, "");
    assert_eq!(*class, EffectClass::Effectful);
    assert_eq!(*held, Some(true), "the recovery hold counts it");
    assert_eq!(write.class, WriteClass::Push);
    assert_eq!(write.request, first.request);
    assert_eq!(write.repository, REPO_WRITE);
    assert_eq!(write.installation, INSTALLATION);
    assert_eq!(write.grant, grant);
    assert_eq!(write.body_len, 700);
    // The binding is stored as it came, with the digest a release names.
    assert_eq!(write.binding, first.canonical());
    assert_eq!(
        write.binding_digest,
        Digest::of(first.canonical().as_bytes())
    );

    // Its turn ends, and the write is left as it was: it belongs to no turn.
    rig.turn_result(s, t, false);
    assert_eq!(
        rig.turn_state(t),
        TurnState::Ended {
            reason: TurnEndReason::Completed
        }
    );
    assert_eq!(rig.op_state(w1), OpState::Proposed);
    assert_eq!(rig.kernel.state().ops[&w1].turn, None);

    // No turn runs now, and none is needed.
    let before = mark(&rig);
    assert_eq!(relay.comment(&mut rig, 20), HELD);
    let steps = since(&rig, before);
    assert!(
        matches!(
            steps.as_slice(),
            [records] if matches!(
                records.as_slice(),
                [Record::OpProposed { turn: None, op_kind: OpKind::R, tool, .. }]
                    if tool.0 == "R-pr-write"
            )
        ),
        "{steps:?}"
    );
}

/// What the owner is shown, the class and the binding are all in the
/// canonical operation's digest (section 4.7.3).
#[test]
fn w1_the_digest_covers_the_binding_the_class_and_the_text_shown() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = rig.open_ready();
    let mut relay = Relay::of(&rig, s);
    let shown = |body: &str| ShownText {
        body: Some(body.to_owned()),
        title: None,
    };
    // The same request but for one thing each time.
    let base = relay.comment_binding(20);
    let mut digests = Vec::new();
    for (class, text, size) in [
        (WriteClass::PrWrite, "yes", 20),
        (WriteClass::PrWrite, "no", 20),
        (WriteClass::PrOther, "yes", 20),
        (WriteClass::PrWrite, "yes", 21),
    ] {
        let mut binding = base.clone();
        binding.body.length = size;
        // A launch takes one request number once, so each is another
        // session's first.
        let other = rig.open_ready();
        let of_other = Relay::of(&rig, other);
        assert_eq!(of_other.instance, relay.instance);
        let hold = Hold {
            shown: shown(text),
            ..hold_of(class, &binding)
        };
        assert_eq!(of_other.hold(&mut rig, &hold), HELD);
        let op = rig.kernel.state().writes[&(other, of_other.instance, base.request)];
        let (digest, args) = rig
            .events
            .steps()
            .into_iter()
            .flat_map(|(_, step)| step.records)
            .find_map(|r| match r {
                Record::OpProposed {
                    op: o,
                    digest,
                    args,
                    ..
                } if o == op => Some((digest, args)),
                _ => None,
            })
            .expect("its proposal");
        assert_eq!(args, json!({"body": text, "title": null}));
        digests.push(digest);
    }
    for (i, a) in digests.iter().enumerate() {
        for b in &digests[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

/// Mirrors `w1-write-spends-no-request`, without its two releases.
#[test]
fn w1_a_write_spends_nothing_of_the_daily_cap() {
    let mut rig = rig(Mode::Auto, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    receipt(rig.send(json!({"method": "budget.set_cap", "value": 1})));
    assert_eq!(relay.push(&mut rig, 1), HELD);
    assert_eq!(rig.kernel.session_count(s), 0);
    assert_eq!(relay.ask(&mut rig, 101), Answer::Yes);
    assert_eq!(
        relay.ask(&mut rig, 102),
        Answer::No(NoReason::DailyCap),
        "the write did not spend it, and the first request did"
    );
    assert_eq!(relay.push(&mut rig, 1), HELD);
}

/// The relay cannot make two operations of one request: a repeat is outside
/// its protocol.
#[test]
fn w1_a_request_is_one_operation() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let hold = hold_of(WriteClass::Push, &relay.push_binding(1));
    assert_eq!(relay.hold(&mut rig, &hold), HELD);
    assert_eq!(
        relay.hold(&mut rig, &hold),
        no(HoldRefusal::GateClosed),
        "a repeat is no second operation"
    );
    assert_eq!(writes(&rig), 1);
    assert_eq!(rig.session(s).state, SessionState::Stopping);
}

// ---- Row W1a ---------------------------------------------------------------

/// Mirrors `w1a-gate-closed`.
#[test]
fn w1a_gate_closed_before_the_launch_is_ready_and_after_a_revocation() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = rig.open();
    let mut relay = Relay::of(&rig, s);
    let before = mark(&rig);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::GateClosed));
    assert!(since(&rig, before).is_empty());

    rig.ready(s, relay.instance);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));

    let before = mark(&rig);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::GateClosed));
    assert!(since(&rig, before).is_empty());
    assert_eq!(relay.op(&rig), None, "it makes no operation");
    assert_eq!(refusals(&rig, HoldRefusal::GateClosed), 2);
}

/// Mirrors `w1a-one-write-too-large`.
#[test]
fn w1a_one_push_is_at_most_128_mib_and_32_commands_and_one_api_write_256_kib() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let before = mark(&rig);
    assert_eq!(
        relay.push(&mut rig, 128 * MIB + 1),
        no(HoldRefusal::TooLarge)
    );
    assert_eq!(relay.push_of(&mut rig, 33), no(HoldRefusal::TooLarge));
    assert_eq!(
        relay.comment(&mut rig, 256 * 1024 + 1),
        no(HoldRefusal::TooLarge)
    );
    assert!(since(&rig, before).is_empty());
    assert_eq!(refusals(&rig, HoldRefusal::TooLarge), 3);

    assert_eq!(relay.push(&mut rig, 128 * MIB), HELD);
    assert_eq!(relay.push_of(&mut rig, 32), HELD);
    assert_eq!(relay.comment(&mut rig, 256 * 1024), HELD);
}

/// Mirrors `w1a-held-bodies-of-a-session`, but for the room its rejected
/// write gives back: a write cannot be rejected yet.
#[test]
fn w1a_the_held_bodies_of_a_session_are_at_most_512_mib() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let other = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    for _ in 0..4 {
        assert_eq!(relay.push(&mut rig, 128 * MIB), HELD);
    }
    assert_eq!(held_bytes(&rig), 512 * MIB);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::TooLarge));
    // The cap is each session's own.
    let mut of_other = Relay::of(&rig, other);
    assert_eq!(of_other.push(&mut rig, 1), HELD);
}

/// Mirrors `w1a-held-bodies-of-the-installation`.
#[test]
fn w1a_over_the_cap_on_all_held_bodies_is_a_refusal_for_capacity() {
    let mut rig = rig(Mode::Agent, |c| c.writes.held_installation = 1000);
    let s = start(&mut rig);
    let other = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let mut of_other = Relay::of(&rig, other);
    assert_eq!(relay.push(&mut rig, 600), HELD);
    assert_eq!(of_other.push(&mut rig, 401), no(HoldRefusal::Capacity));
    assert_eq!(of_other.push(&mut rig, 400), HELD);

    // A stop ends the write, and its body no longer counts.
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    assert_eq!(held_bytes(&rig), 400);
    assert_eq!(of_other.push(&mut rig, 600), HELD);
}

/// Mirrors `w1a-operations-in-flight`. Its harness steps are the same; the
/// denial of the second tool call is the existing row 1a.
#[test]
fn w1a_writes_and_tool_calls_count_together_against_operations_in_flight() {
    let mut rig = rig(Mode::Agent, |c| c.max_in_flight = 2);
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    rig.hook(s, "c1", "Bash");
    let c1 = rig.op(s, "c1");
    assert_eq!(rig.op_state(c1), OpState::AwaitingApproval);

    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::Limit));
    rig.hook(s, "c2", "Read");
    assert_eq!(rig.denies("c2"), 1, "the write counts for a tool call too");

    let a = rig.approval(c1);
    receipt(rig.send(json!({"method": "op.reject", "session": s, "op": c1, "approval": a})));
    assert_eq!(relay.push(&mut rig, 1), HELD);
}

/// Section 3.8's limit on pending approvals holds for a write that would be
/// asked, and only for one.
#[test]
fn w1a_pending_approvals_limit_only_a_write_that_would_ask() {
    let mut rig = rig(Mode::Auto, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    for call in ["p1", "p2", "p3", "p4"] {
        rig.inband(s, call, "publish");
        let op = rig.op(s, call);
        assert_eq!(rig.op_state(op), OpState::AwaitingApproval);
    }
    // In Auto a push that deletes a branch still asks; one that creates a
    // branch does not.
    let mut binding = relay.push_binding(1);
    binding.commands = Some(vec![BoundCommand {
        new: "0".repeat(40),
        old: "1".repeat(40),
        name: "refs/heads/topic".to_owned(),
    }]);
    assert_eq!(
        relay.hold(&mut rig, &hold_of(WriteClass::PushDelete, &binding)),
        no(HoldRefusal::Limit)
    );
    assert_eq!(relay.push(&mut rig, 1), HELD);
}

/// Mirrors `w1a-writes-per-hour`, with writes still held where the scenario
/// rejects them. The step of a ref the grammar refuses never reaches the
/// kernel.
#[test]
fn w1a_a_session_makes_so_many_writes_in_an_hour() {
    let mut rig = rig(Mode::Agent, |c| c.writes.per_hour = 2);
    rig.backend.script(|s| s.token_expiry = Some(10 * HOUR));
    let s = start(&mut rig);
    let other = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let first = rig.now;
    assert_eq!(relay.push(&mut rig, 1), HELD);
    rig.at(first + HOUR / 2);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::Limit));
    let mut of_other = Relay::of(&rig, other);
    assert_eq!(of_other.push(&mut rig, 1), HELD, "each session has its own");

    // The hour slides, and a refused write was none of its writes.
    rig.at(first + HOUR - 1);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::Limit));
    rig.at(first + HOUR);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::Limit));
}

/// Mirrors `w1a-credential-expired`, without its release.
#[test]
fn w1a_a_write_is_refused_from_a_minute_before_the_credential_expires() {
    let mut rig = rig(Mode::Auto, |_| {});
    let expiry = 600_000;
    rig.backend.script(|s| s.token_expiry = Some(expiry));
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    rig.at(expiry - 60_001);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    rig.at(expiry - 60_000);
    let before = mark(&rig);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::CredentialExpired));
    assert!(since(&rig, before).is_empty());
}

/// A relay waits on the answer to a hold, so a renewal of its tokens that is
/// due waits for the next tick, as for its other calls (`tests/renewal.rs`).
#[test]
fn a_renewal_that_is_due_does_not_run_inside_a_hold() {
    let mut rig = rig(Mode::Auto, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let due = HOUR - Renewal::default().lead_ms;
    rig.now = due;
    assert_eq!(relay.push(&mut rig, 1), HELD);
    assert!(rig.backend.reenrolled().is_empty());
    rig.at(due);
    assert_eq!(rig.backend.reenrolled().len(), 1);
}

/// A session with no network grant was issued no GitHub credential, so its
/// relay has none to send a write with.
#[test]
fn w1a_a_session_without_a_grant_can_make_no_write() {
    let mut rig = Rig::new();
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let before = mark(&rig);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::CredentialExpired));
    assert!(since(&rig, before).is_empty());
}

/// Mirrors `w1a-out-of-scope`, and the write part of
/// `grant-write-needs-a-check-record`: a repository the grant reads, one
/// whose check record does not count, and one it does not name.
#[test]
fn w1a_a_write_outside_what_the_grant_lets_it_write_is_out_of_scope() {
    let mut rig = rig(Mode::Auto, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let before = mark(&rig);
    for repository in [REPO_READ, REPO_REDUCED, RepositoryId(999)] {
        assert_eq!(
            relay.push_to(&mut rig, repository),
            no(HoldRefusal::OutOfScope)
        );
        assert_eq!(
            relay.comment_in(&mut rig, repository),
            no(HoldRefusal::OutOfScope)
        );
    }
    // Nor does a write through another installation fall within the grant.
    let mut binding = relay.push_binding(1);
    binding.installation += 1;
    assert_eq!(
        relay.hold(&mut rig, &hold_of(WriteClass::Push, &binding)),
        no(HoldRefusal::OutOfScope)
    );
    assert!(since(&rig, before).is_empty());
    assert_eq!(refusals(&rig, HoldRefusal::OutOfScope), 7);
    assert_eq!(relay.push(&mut rig, 1), HELD);
}

/// Mirrors `w1a-reasons-in-order`, and goes on to the two reasons the
/// scenario does not reach.
#[test]
fn w1a_the_first_reason_that_applies_is_given() {
    let mut rig = rig(Mode::Agent, |c| {
        c.writes.per_hour = 1;
        c.capacity = 768 * 1024;
        c.reserve.content_limit = 8 * 1024;
    });
    let expiry = 600_000;
    rig.backend.script(|s| s.token_expiry = Some(expiry));
    let s = start(&mut rig);
    let other = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    let mut of_other = Relay::of(&rig, other);
    assert_eq!(relay.push(&mut rig, 1), HELD);

    // `credential_expired` before `out_of_scope`.
    rig.at(expiry);
    assert_eq!(
        of_other.push_to(&mut rig, REPO_READ),
        no(HoldRefusal::CredentialExpired)
    );

    // Fill the store.
    let mut n = 1u64;
    loop {
        match rig.send(json!({"method": "budget.set_cap", "value": 1_000_000 + n})) {
            Ok(_) => n += 1,
            Err(Refusal::Capacity) => break,
            other => panic!("{other:?}"),
        }
        assert!(n < 20_000, "the store never filled");
    }
    let before = mark(&rig);
    assert_eq!(
        relay.push(&mut rig, 128 * MIB + 1),
        no(HoldRefusal::TooLarge)
    );
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::Limit));
    // `capacity` before the credential that has expired.
    assert_eq!(of_other.push(&mut rig, 1), no(HoldRefusal::Capacity));
    assert!(since(&rig, before).is_empty());
    assert_eq!(rig.kernel.state().ledger.overdrawn(), 0);
}

/// Mirrors `w1a-relay-of-an-earlier-launch`, without its release.
#[test]
fn w1a_only_the_relay_of_the_current_launch_may_have_a_write_held() {
    let mut rig = rig(Mode::Auto, |_| {});
    let s = start(&mut rig);
    let t = rig.session(s).turn.expect("a turn");
    let mut first = Relay::of(&rig, s);
    receipt(rig.send(json!({"method": "session.restart", "session": s, "expect": rig.rev(s)})));
    rig.turn_result(s, t, true);
    rig.kernel
        .containment_returned(s, first.instance, ContainOutcome::Quiesced, rig.now)
        .expect("quiesced");
    rig.turn(s, "again");
    let mut second = Relay::of(&rig, s);
    assert_ne!(first.instance, second.instance);
    rig.ready(s, second.instance);

    let before = mark(&rig);
    assert_eq!(first.push(&mut rig, 1), no(HoldRefusal::GateClosed));
    assert!(since(&rig, before).is_empty());
    assert_eq!(
        rig.session(s).state,
        SessionState::Open,
        "a late report of an ended launch does not stop the session"
    );
    assert_eq!(second.push(&mut rig, 1), HELD);
}

/// Nothing follows a relay's final report.
#[test]
fn w1a_a_relay_that_has_finished_holds_nothing() {
    let mut rig = rig(Mode::Auto, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    rig.kernel
        .relay_finish(s, relay.instance, &FinalReport::default(), rig.now);
    let before = mark(&rig);
    assert_eq!(relay.push(&mut rig, 1), no(HoldRefusal::GateClosed));
    assert!(since(&rig, before).is_empty());
}

// ---- A relay outside its protocol ------------------------------------------

/// A hold that no working relay sends is no write to refuse: the relay has
/// failed, its session stops, and nothing is proposed.
#[test]
fn a_hold_outside_the_protocol_stops_its_session() {
    type Break = fn(&mut Hold, WireBinding);
    fn command(binding: &mut WireBinding) -> &mut BoundCommand {
        &mut binding.commands.as_mut().expect("a push")[0]
    }
    fn comment_on(mut b: WireBinding, repository: RepositoryId) -> WireBinding {
        b.commands = None;
        b.operation = Some("comment".to_owned());
        b.targets = Some(vec![BoundTarget {
            author: Some("agent".to_owned()),
            kind: "pull_request".to_owned(),
            number: 9,
            repository: repository.0,
        }]);
        b
    }
    let broken: [(&str, Break); 12] = [
        ("not JSON", |h, _| h.binding = "{".to_owned()),
        ("not canonical", |h, _| h.binding.push(' ')),
        ("another request", |h, _| h.id += 1),
        ("another launch", |h, mut b| {
            b.launch += 1;
            h.binding = b.canonical();
        }),
        ("a push called a comment", |h, _| {
            h.class = WriteClass::PrWrite;
        }),
        ("a push of nothing", |h, mut b| {
            b.commands = Some(Vec::new());
            h.binding = b.canonical();
        }),
        // In Auto a plain push is not asked about and these always are, so
        // the kernel takes a push's class from its commands.
        ("a deletion called a push", |h, mut b| {
            let c = command(&mut b);
            (c.old, c.new) = ("1".repeat(40), "0".repeat(40));
            h.binding = b.canonical();
        }),
        ("a tag called a push", |h, mut b| {
            command(&mut b).name = "refs/tags/v1".to_owned();
            h.binding = b.canonical();
        }),
        ("a tag called a deletion", |h, mut b| {
            command(&mut b).name = "refs/tags/v1".to_owned();
            h.binding = b.canonical();
            h.class = WriteClass::PushDelete;
        }),
        ("a push to a protected ref", |h, mut b| {
            command(&mut b).name = DEFAULT_PROTECTED_REF.to_owned();
            h.binding = b.canonical();
        }),
        // Bound to the repository the grant writes, and aimed elsewhere.
        ("a comment in a repository it reads", |h, b| {
            h.binding = comment_on(b, REPO_READ).canonical();
            h.class = WriteClass::PrWrite;
        }),
        ("a comment outside the grant", |h, b| {
            h.binding = comment_on(b, RepositoryId(999)).canonical();
            h.class = WriteClass::PrWrite;
        }),
    ];
    for (what, change) in broken {
        let mut rig = rig(Mode::Auto, |_| {});
        let s = start(&mut rig);
        let mut relay = Relay::of(&rig, s);
        let binding = relay.push_binding(1);
        let mut hold = hold_of(WriteClass::Push, &binding);
        change(&mut hold, binding);
        let before = mark(&rig);
        assert_eq!(
            relay.hold(&mut rig, &hold),
            no(HoldRefusal::GateClosed),
            "{what}"
        );
        assert_eq!(writes(&rig), 0, "{what}");
        assert_eq!(rig.session(s).state, SessionState::Stopping, "{what}");
        let stopped = since(&rig, before).into_iter().flatten().any(|r| {
            matches!(
                r,
                Record::SessionStopping {
                    cause: StopCause::RelayFailed,
                    ..
                }
            )
        });
        assert!(stopped, "{what}");
    }
}

// ---- What already ends a held write ----------------------------------------

/// Mirrors the owner's half of `w2b-revocation-is-a-stop`. Its other half, a
/// grant that expires, is the same stop from the clock.
#[test]
fn a_stop_of_its_session_ends_a_held_write() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    let w1 = relay.op(&rig).expect("an operation");
    let before = mark(&rig);
    receipt(rig.send(json!({"method": "session.revoke", "session": s})));
    let steps = since(&rig, before);
    assert!(
        steps.iter().any(|records| {
            records.iter().any(|r| {
                matches!(
                    r,
                    Record::OpCancelled {
                        op,
                        reason: CancelCause::SessionStopped,
                        ..
                    } if *op == w1
                )
            }) && records.iter().any(|r| {
                matches!(
                    r,
                    Record::SessionStopping {
                        cause: StopCause::Revoked,
                        ..
                    }
                )
            })
        }),
        "in the step that stops the session: {steps:?}"
    );
    assert_eq!(held_bytes(&rig), 0);
}

/// The part of row W8 that holds already (`w8-restart-settles-every-write`
/// and `w8-restart-deletes-held-bodies`, for a write that was never
/// decided): a start denies it, and its body no longer counts.
#[test]
fn a_restart_denies_a_held_write() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.push(&mut rig, 1000), HELD);
    let w1 = relay.op(&rig).expect("an operation");
    let before = rig.kernel.state().ops[&w1].clone();

    let rig = rig.restart().expect("restarts");
    let after = &rig.kernel.state().ops[&w1];
    assert_eq!(
        after.state,
        OpState::Denied {
            reason: DenyReason::KernelRestart
        }
    );
    // The log alone gives back what the kernel held of it.
    assert_eq!(after.write, before.write);
    assert_eq!(after.turn, None);
    assert_eq!(relay.op(&rig), Some(w1));
    assert_eq!(held_bytes(&rig), 0);
}

/// Mirrors the cancel in `w2a-turn-leaves-a-queued-release`, for a write
/// that is still held: a cancel of the turn it was made in leaves it.
#[test]
fn a_cancel_of_the_turn_leaves_a_held_write() {
    let mut rig = rig(Mode::Agent, |_| {});
    let s = start(&mut rig);
    let t = rig.session(s).turn.expect("a turn");
    let mut relay = Relay::of(&rig, s);
    assert_eq!(relay.push(&mut rig, 1), HELD);
    let w1 = relay.op(&rig).expect("an operation");
    receipt(rig.cancel(s, t));
    rig.turn_result(s, t, true);
    assert!(matches!(rig.turn_state(t), TurnState::Ended { .. }));
    assert_eq!(rig.op_state(w1), OpState::Proposed);
}
