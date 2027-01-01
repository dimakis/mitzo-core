//! Answering a waiting approval from the phone's notification
//! ([`crate::phone_answers`]): the request whole, both answers for every kind
//! of approval the kernel raises, and an answer that is stale, repeated, too
//! late or cannot be sent.

use std::sync::atomic::AtomicBool;

use mitzo_client_events::event::{OpKind, OpRef};
use mitzo_client_events::{Cursor, OperationId, TurnId};
use mitzo_kernel::ports::ProviderMsg;

use super::backends::{ALWAYS_ASKS, MITZO_TOOL, OPENS_SESSION, SECRET_ARGS, awaiting};
use super::needs_you::{NeedsYouRig, caught_up};
use super::*;
use crate::logins::token_digest;
use crate::needs_you::{Fold, Health, IndexStore};
use crate::phone_answers::PART_MAX;

/// The phone's two secrets.
const READS: &str = "the-phones-reading-secret";
const ANSWERS: &str = "the-phones-answering-secret";

fn hex(secret: &str) -> String {
    token_digest(secret)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A phone's request, with one of its secrets.
fn phone(path: &str, secret: &str, body: &Value) -> Request<Body> {
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {secret}"))
        .body(Body::from(body.to_string()))
        .unwrap()
}

trait PhoneRig: NeedsYouRig {
    /// A phone signed in, with push and its two secrets: its cookie.
    async fn phone(&self) -> String {
        let cookie = self.sign_in().await;
        let body = json!({
            "token": "ab".repeat(32),
            "reads_sha256": hex(READS),
            "answers_sha256": hex(ANSWERS),
        });
        let (s, _, b) = self
            .call(push_device("POST", Some(&cookie), Some(body)))
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        cookie
    }

    /// The phone, and the gateway's index running.
    async fn phone_and_index(&self) -> tokio::task::JoinHandle<()> {
        self.phone().await;
        self.follow(self.app().needs_you.clone(), Arc::new(IndexStore::memory()))
    }

    async fn part(&self, item: &str, from: usize) -> (StatusCode, Value) {
        let body = json!({"item": item, "from": from});
        let (s, _, b) = self.call(phone("/api/phone/request", READS, &body)).await;
        (s, b)
    }

    /// What the phone shows of a request that came in one part.
    async fn shown(&self, w: &Waiting) -> Value {
        caught_up(&self.app().needs_you, w.at).await;
        let (s, b) = self.part(&w.waiting_item(), 0).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        assert_eq!(b["waiting"], true, "{b}");
        assert_eq!(b["next"], Value::Null, "{b}");
        b
    }

    /// The outcome of `answer` to what was `shown`.
    async fn reply(&self, shown: &Value, answer: &str) -> String {
        let body = json!({"request": shown["request"], "answer": answer});
        let (s, _, b) = self.call(phone("/api/phone/answer", ANSWERS, &body)).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["outcome"].as_str().unwrap().to_owned()
    }

    /// Whether the kernel has the answer: on the real one, from its log; on
    /// the fake, which decides nothing, from what it was handed.
    fn has(&self, w: &Waiting, answer: &str) -> bool {
        if let Some(commands) = self.received() {
            let method = format!("op.{answer}");
            return commands.iter().any(|c| {
                let v = serde_json::to_value(&c.command).unwrap();
                v["method"] == method && v["session"] == w.session && v["op"] == w.op
            });
        }
        in_session(&self.log(), &w.session)
            .iter()
            .any(|e| match &e.event {
                Event::OpDispatching(d) => {
                    answer == "approve" && d.op.as_str() == w.op && d.approval.is_some()
                }
                Event::OpDenied(d) => {
                    answer == "reject"
                        && d.op.as_str() == w.op
                        && d.reason == mitzo_client_events::event::DenyReason::Approver
                }
                _ => false,
            })
    }
}

impl<R: TestRig> PhoneRig for R {}

/// Every kind of approval the kernel raises for one call, with the mode it
/// asks in, and the text the phone shows. The recovery hold, which adds
/// earlier calls to any of them, has its own test.
fn kinds() -> Vec<(Mode, OpKind, &'static str, Value, &'static str)> {
    let mitzo = json!({"item": "a1", "title": "Ship it"});
    let by_name = "item: a1\ntitle: Ship it";
    vec![
        (
            Mode::Agent,
            OpKind::Native,
            "Bash",
            json!({"command": "make\nmake install", "description": "Builds it"}),
            "make\n  make install\nAgent's reason: Builds it",
        ),
        (
            Mode::Ask,
            OpKind::Native,
            "Write",
            json!({"file_path": "/workspace/a.txt", "content": "one\ntwo"}),
            "File: /workspace/a.txt\nContent:\n  one\n  two",
        ),
        (
            Mode::Agent,
            OpKind::Kernel,
            MITZO_TOOL,
            mitzo.clone(),
            by_name,
        ),
        (
            Mode::Auto,
            OpKind::Kernel,
            ALWAYS_ASKS,
            mitzo.clone(),
            by_name,
        ),
        (Mode::Auto, OpKind::Kernel, OPENS_SESSION, mitzo, by_name),
    ]
}

both!(every_kind_of_approval_is_approved_once_and_rejected_once);
async fn every_kind_of_approval_is_approved_once_and_rejected_once<R: TestRig>() {
    for (mode, kind, tool, args, text) in kinds() {
        // The real kernel's store has room for a few sessions' turns.
        let rig = R::start(Setup::default());
        let _f = rig.phone_and_index().await;
        for (answer, outcome) in [("approve", "approved"), ("reject", "rejected")] {
            let w = rig.call_waiting(mode, kind, tool, args.clone()).await;
            let shown = rig.shown(&w).await;
            assert_eq!(shown["title"], format!("Approve {tool}?"));
            assert_eq!(shown["text"], text, "{tool}");
            assert_eq!(shown["length"], text.len());
            assert!(shown["expires_at"].as_u64().is_some());
            assert!(!rig.has(&w, answer));
            assert_eq!(rig.reply(&shown, answer).await, outcome, "{tool}");
            assert!(rig.has(&w, answer), "{tool} {answer}");
        }
    }
}

both!(an_approval_with_a_recovery_hold_shows_every_call_it_releases);
async fn an_approval_with_a_recovery_hold_shows_every_call_it_releases<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _f = rig.phone_and_index().await;
    for (answer, outcome) in [("approve", "approved"), ("reject", "rejected")] {
        let w = rig
            .held_waiting("git push", "make\nEarlier call 1 of 1")
            .await;
        let shown = rig.shown(&w).await;
        assert_eq!(
            shown["text"],
            "make\n  Earlier call 1 of 1\n\n\
             Approving this also clears the warning on the earlier calls below. \
             Each may have run only in part.\n\n\
             Earlier call 1 of 1: Bash, failed\ngit push"
        );
        assert_eq!(rig.reply(&shown, answer).await, outcome);
        assert!(rig.has(&w, answer));
        if rig.received().is_none() {
            let released = in_session(&rig.log(), &w.session)
                .iter()
                .any(|e| matches!(e.event, Event::SessionRecoveryReleased(_)));
            assert_eq!(released, answer == "approve");
        }
    }
}

both!(the_same_answer_twice_has_one_effect_and_one_outcome);
async fn the_same_answer_twice_has_one_effect_and_one_outcome<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _f = rig.phone_and_index().await;
    for (answer, outcome) in [("approve", "approved"), ("reject", "rejected")] {
        let w = rig.approval_waiting().await;
        let shown = rig.shown(&w).await;
        assert_eq!(rig.reply(&shown, answer).await, outcome);
        let log = rig.log();
        if rig.received().is_none() {
            caught_up(&rig.app().needs_you, log.last().unwrap().position).await;
        }
        assert_eq!(
            rig.reply(&shown, answer).await,
            outcome,
            "the first outcome"
        );
        assert_eq!(rig.log().len(), log.len(), "nothing more was written");
        if let Some(commands) = rig.received() {
            let [.., a, b] = &commands[..] else {
                panic!("{commands:?}")
            };
            assert_eq!(a, b, "the same command, with the same ID");
        }
    }
}

// An answer that is not about what waits now is refused, and nothing is
// sent: another approval, other arguments, or another text than the one the
// gateway would show.
both!(an_answer_to_another_request_than_the_one_shown_is_refused);
async fn an_answer_to_another_request_than_the_one_shown_is_refused<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _f = rig.phone_and_index().await;
    let w = rig.held_waiting("git push", "make").await;
    let shown = rig.shown(&w).await;
    let other = format!("sha256:{}", "0f".repeat(32));
    let edits: [fn(&mut Value, &str); 5] = [
        |r, _| r["approval"] = json!("99"),
        |r, o| r["text"] = json!(o),
        |r, o| r["asked"]["arguments"] = json!(o),
        |r, o| r["earlier"][0]["arguments"] = json!(o),
        |r, _| r["earlier"] = json!([]),
    ];
    for edit in edits {
        let mut shown = shown.clone();
        edit(&mut shown["request"], &other);
        for answer in ["approve", "reject"] {
            assert_eq!(rig.reply(&shown, answer).await, "changed", "{shown}");
            assert!(!rig.has(&w, answer));
        }
    }
    assert_eq!(rig.reply(&shown, "approve").await, "approved", "it waited");
}

both!(only_what_waits_has_a_request);
async fn only_what_waits_has_a_request<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _f = rig.phone_and_index().await;
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    assert_eq!(shown["text"], SECRET_ARGS);
    for (item, from) in [
        (w.waiting_item(), 9_999),
        (w.waiting_item(), SECRET_ARGS.len()),
    ] {
        let (s, b) = rig.part(&item, from).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request")
        );
    }
    let at = rig.answer(&w).await;
    caught_up(&rig.app().needs_you, at).await;
    for item in [
        &w.waiting_item(),
        &w.expired_item(),
        "approval_waiting:9:g1.1",
    ] {
        let (s, b) = rig.part(item, 0).await;
        assert_eq!((s, b), (StatusCode::OK, json!({"waiting": false})));
    }
}

// While the list is behind the log, as when it is built again after a
// restart, it cannot say that nothing waits, and no answer is compared with
// it: an approval it has not reached is neither denied to the phone nor
// decided. Once it has caught up, the same answer works.
both!(while_the_list_catches_up_nothing_is_said_or_decided);
async fn while_the_list_catches_up_nothing_is_said_or_decided<R: TestRig>() {
    let rig = R::start(Setup {
        short_index_wait: true,
        ..Setup::default()
    });
    rig.phone().await;
    let index = &rig.app().needs_you;
    let follow = || rig.follow(index.clone(), Arc::new(IndexStore::memory()));
    let first = follow();
    let w = rig.held_waiting("git push", "make").await;
    let shown = rig.shown(&w).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    // One page of the log, as a rebuild publishes it: healthy, and not at
    // the end.
    let log = rig.log();
    let early = Cursor::At(log[0].position);
    index.publish(early, &Fold::default(), Health::Ok, None);
    assert_eq!(index.view().kernel_cursor(), early);

    let (s, b) = rig.part(&w.waiting_item(), 0).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "index_behind")
    );
    // Nor does an answer pass that leaves out what it would release.
    let mut unseen = shown.clone();
    unseen["request"]["earlier"] = json!([]);
    for answer in ["approve", "reject"] {
        assert_eq!(rig.reply(&shown, answer).await, "not_sent");
        assert_eq!(rig.reply(&unseen, answer).await, "not_sent");
        assert!(!rig.has(&w, answer));
    }
    assert_eq!(rig.log().len(), log.len(), "nothing was written");

    let _f = follow();
    caught_up(index, w.at).await;
    assert_eq!(rig.reply(&unseen, "approve").await, "changed");
    assert_eq!(rig.reply(&shown, "approve").await, "approved");
}

both!(with_the_kernel_out_of_reach_nothing_is_decided);
async fn with_the_kernel_out_of_reach_nothing_is_decided<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _f = rig.phone_and_index().await;
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    rig.stop_kernel();
    for answer in ["approve", "reject"] {
        assert_eq!(rig.reply(&shown, answer).await, "not_sent");
    }
    let (s, b) = rig.part(&w.waiting_item(), 0).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "kernel_unreachable")
    );
}

// ----- What only the real kernel decides -----

/// Too late: the answer says what became of the approval, whether or not the
/// gateway's list has caught up with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_answer_says_the_approval_was_answered() {
    let rig = RealRig::start(Setup::default());
    let _f = rig.phone_and_index().await;
    // Answered from here, the other way.
    for (first, outcome, then) in [
        ("approve", "approved", "reject"),
        ("reject", "rejected", "approve"),
    ] {
        let w = rig.approval_waiting().await;
        let shown = rig.shown(&w).await;
        assert_eq!(rig.reply(&shown, first).await, outcome);
        assert_eq!(rig.reply(&shown, then).await, "answered");
        assert!(rig.has(&w, first) && !rig.has(&w, then));
    }
    // Answered in the application.
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    let at = rig.answer(&w).await;
    assert_eq!(rig.reply(&shown, "approve").await, "answered");
    caught_up(&rig.app().needs_you, at).await;
    assert_eq!(rig.reply(&shown, "reject").await, "answered");
}

/// And so it does when nobody answered in time: its turn was cancelled, or
/// it expired.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_answer_says_the_approval_ended_unanswered() {
    let rig = RealRig::start(Setup::default());
    let _f = rig.phone_and_index().await;
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    rig.cancel_turn(&w.session);
    for answer in ["approve", "reject"] {
        assert_eq!(rig.reply(&shown, answer).await, "not_waiting");
        assert!(!rig.has(&w, answer));
    }
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    let at = rig.expire(&w).await;
    for answer in ["approve", "reject"] {
        assert_eq!(rig.reply(&shown, answer).await, "expired");
        assert!(!rig.has(&w, answer));
    }
    caught_up(&rig.app().needs_you, at).await;
    assert_eq!(rig.reply(&shown, "approve").await, "expired");
    // No longer on the list, and not what the log holds either.
    let mut forged = shown.clone();
    forged["request"]["asked"]["arguments"] = json!(format!("sha256:{}", "0f".repeat(32)));
    assert_eq!(rig.reply(&forged, "approve").await, "changed");
}

/// The kernel takes an approval and, in the same step, refuses to run the
/// call: the phone does not say that it was approved.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_the_kernel_then_refuses_to_run_is_not_called_approved() {
    let rig = RealRig::start(Setup::default());
    let _f = rig.phone_and_index().await;
    let w = rig
        .call_waiting(Mode::Agent, OpKind::Kernel, MITZO_TOOL, json!({"a": 1}))
        .await;
    let shown = rig.shown(&w).await;
    rig.provider(ProviderMsg::Lost);
    assert_eq!(rig.reply(&shown, "approve").await, "refused");
    assert!(!rig.has(&w, "approve"));
    assert_eq!(rig.reply(&shown, "approve").await, "refused", "once more");
}

// ----- What only the fake can be made to do -----

/// A reply that is lost is asked for once more, with the same command: one
/// effect, and its outcome. Lost again, the phone is told that it is not
/// known.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_reply_is_asked_for_once_more_and_then_not_known() {
    let rig = Rig::new();
    let _f = rig.phone_and_index().await;
    let hold = || {
        let (release, held) = std::sync::mpsc::channel();
        *rig.service.hold.lock().unwrap() = Some(held);
        release
    };
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    let first = hold();
    assert_eq!(rig.reply(&shown, "approve").await, "approved");
    first.send(()).unwrap();
    let sent = rig.service.received();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);

    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    let first = hold();
    let done = AtomicBool::new(false);
    let (outcome, second) = tokio::join!(
        async {
            let outcome = rig.reply(&shown, "reject").await;
            done.store(true, Ordering::SeqCst);
            outcome
        },
        async {
            // The reply to the command sent again is lost too.
            while rig.service.received().len() < 3 {
                assert!(!done.load(Ordering::SeqCst), "answered with no command");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            hold()
        }
    );
    assert_eq!(outcome, "unknown");
    first.send(()).unwrap();
    second.send(()).unwrap();
}

/// The kernel does not take the answer, for a reason that may pass: nothing
/// was decided, and the same answer works later. Only a failed write leaves
/// it unknown, because the record may be on the disk all the same.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_the_kernel_does_not_take_has_decided_nothing() {
    let rig = Rig::new();
    let _f = rig.phone_and_index().await;
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    for (code, outcome) in [
        (CommandRefusalCode::Busy, "not_sent"),
        (CommandRefusalCode::Capacity, "not_sent"),
        (CommandRefusalCode::Reservation, "not_sent"),
        (CommandRefusalCode::IdentifierUnavailable, "not_sent"),
        // The log shows that it still waits.
        (CommandRefusalCode::Stale, "not_sent"),
        (CommandRefusalCode::Mismatch, "not_sent"),
        (CommandRefusalCode::StorageFailed, "unknown"),
    ] {
        *rig.service.refuse.lock().unwrap() = Some(code);
        assert_eq!(
            rig.reply(&shown, "approve").await,
            outcome,
            "{}",
            code.code()
        );
    }
    assert_eq!(rig.reply(&shown, "approve").await, "approved");
}

/// What the phone showed is no longer how things stand: more is known of an
/// earlier call that the approval releases. It is shown again first.
#[tokio::test(flavor = "multi_thread")]
async fn an_earlier_call_that_changed_since_is_shown_again_before_an_answer() {
    let rig = Rig::new();
    let _f = rig.phone_and_index().await;
    let mut w = rig.held_waiting("git push", "make").await;
    let before = rig.shown(&w).await;
    w.at = rig.commit(
        &w.session,
        vec![Event::OpInterrupted(OpRef {
            op: OperationId::new("g1.1").unwrap(),
        })],
    );
    let after = rig.shown(&w).await;
    assert!(
        after["text"]
            .as_str()
            .unwrap()
            .ends_with("Earlier call 1 of 1: Bash, interrupted\ngit push"),
        "{after}"
    );
    assert_eq!(rig.reply(&before, "approve").await, "changed");
    assert!(rig.service.received().is_empty());
    assert_eq!(rig.reply(&after, "approve").await, "approved");
}

/// Nothing is shortened: a request longer than one part comes in several,
/// and only the last carries what an answer needs.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_request_comes_whole_in_parts_and_is_answered_after_the_last() {
    let rig = Rig::new();
    let _f = rig.phone_and_index().await;
    let command = format!("echo {}; the end", "é".repeat(PART_MAX));
    let w = rig
        .call_waiting(
            Mode::Agent,
            OpKind::Native,
            "Bash",
            json!({ "command": command }),
        )
        .await;
    caught_up(&rig.app().needs_you, w.at).await;
    let mut text = String::new();
    let mut parts = Vec::new();
    let mut from = Some(0);
    while let Some(at) = from {
        let (s, b) = rig.part(&w.waiting_item(), at).await;
        assert_eq!(s, StatusCode::OK, "{}", b["gateway"]);
        text.push_str(b["text"].as_str().unwrap());
        from = b["next"].as_u64().map(|n| usize::try_from(n).unwrap());
        assert_eq!(b["length"], command.len());
        assert_eq!(b["digest"], format!("sha256:{}", hex(&command)));
        assert_eq!(b.get("request").is_some(), from.is_none());
        parts.push(b);
    }
    assert_eq!(parts.len(), 3);
    assert!(text == command, "every character, in order");
    assert_eq!(
        rig.reply(parts.last().unwrap(), "approve").await,
        "approved"
    );
}

/// A request the log cannot give whole is said to be so, with the reason,
/// and has no answer on the phone.
#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_shown_whole_says_so_and_has_no_answer() {
    let rig = Rig::new();
    let _f = rig.phone_and_index().await;
    let turn = TurnId::from_bits(1);
    let call = |n: u32, content: bool| {
        let mut e = super::backends::proposed(
            n,
            turn.clone(),
            OpKind::Native,
            "Bash",
            json!({"command": "ls"}),
        );
        if !content {
            e.strip_content();
        }
        e
    };
    for (session, events, why) in [
        (
            "1",
            vec![call(1, false), awaiting("g1.1", &[])],
            "content_missing",
        ),
        (
            "2",
            vec![call(1, true), awaiting("g1.1", &["g1.9"])],
            "earlier_missing",
        ),
    ] {
        Rig::open_session(&rig, session);
        let w = Waiting {
            session: session.into(),
            op: "g1.1".into(),
            at: rig.commit(session, events),
        };
        let shown = rig.shown(&w).await;
        assert_eq!(shown["cannot_show"], why);
        assert_eq!(shown["text"], "");
        assert_eq!(shown.get("request"), None);
        assert!(rig.diags.lock().unwrap().iter().any(|d| d.code == why));
    }
}

/// A write to GitHub has no text here yet. So an approval that is of one, or
/// that also releases one, has nothing to answer with, and an answer made up
/// for it is not sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_to_github_has_no_answer_on_the_phone_yet() {
    let rig = Rig::new();
    let _f = rig.phone_and_index().await;
    let call = rig.approval_waiting().await;
    let call = rig.shown(&call).await;
    let digest = format!("sha256:{}", "0a".repeat(32));
    let write: Event = serde_json::from_value(json!({
        "type": "op.proposed",
        "data": {
            "op": "g1.1",
            "instance": 1,
            "tool": "R-push",
            "kind": "relay",
            "class": "effectful",
            "policy_revision": 1,
            "arguments_digest": digest,
            "binding_digest": digest,
            "content": {
                "arguments": {"body": null, "title": null},
                "write": {
                    "repository": {"id": 101, "owner": "octo", "name": "app"},
                    "body_bytes": 512,
                    "request": {"push": {"commands": [
                        {"ref": "refs/heads/a", "new": "1".repeat(40)},
                    ]}},
                },
            },
        },
    }))
    .expect("a write");
    let bash = super::backends::proposed(
        2,
        TurnId::from_bits(1),
        OpKind::Native,
        "Bash",
        json!({"command": "ls"}),
    );
    for (session, op, events) in [
        ("8", "g1.1", vec![write.clone(), awaiting("g1.1", &[])]),
        ("9", "g1.2", vec![write, bash, awaiting("g1.2", &["g1.1"])]),
    ] {
        Rig::open_session(&rig, session);
        let w = Waiting {
            session: session.into(),
            op: op.into(),
            at: rig.commit(session, events),
        };
        let shown = rig.shown(&w).await;
        assert_eq!(shown["cannot_show"], "kind_not_supported");
        assert_eq!(shown["text"], "");
        assert_eq!(shown.get("request"), None);
        let mut made_up = call.clone();
        made_up["request"]["session"] = json!(session);
        made_up["request"]["asked"]["op"] = json!(op);
        for answer in ["approve", "reject"] {
            assert_eq!(rig.reply(&made_up, answer).await, "changed");
        }
    }
    assert!(rig.service.received().is_empty());
}

// ----- The secrets -----

/// Each secret does its one thing and nothing else, no login does either,
/// and both end with the login.
#[tokio::test(flavor = "multi_thread")]
async fn each_secret_does_one_thing_until_its_login_ends() {
    let rig = Rig::new();
    let _f = rig.follow(rig.app().needs_you.clone(), Arc::new(IndexStore::memory()));
    let cookie = rig.phone().await;
    let w = rig.approval_waiting().await;
    let shown = rig.shown(&w).await;
    let request = json!({"item": w.waiting_item()});
    let answer = json!({"request": shown["request"], "answer": "approve"});
    let refused = async |req: Request<Body>, code: &str| {
        let (s, _, b) = rig.call(req).await;
        assert_eq!((s, gateway_code(&b)), (StatusCode::UNAUTHORIZED, code));
    };
    let both_refused = async |reads: &str, answers: &str, code: &str| {
        refused(phone("/api/phone/request", reads, &request), code).await;
        refused(phone("/api/phone/answer", answers, &answer), code).await;
    };
    // Each other's, a login's own token, none, and one nobody registered.
    let token = cookie.split_once('=').unwrap().1;
    both_refused(ANSWERS, READS, "not_signed_in").await;
    both_refused(token, token, "not_signed_in").await;
    both_refused("", "", "not_signed_in").await;
    both_refused("other", "other", "not_signed_in").await;
    refused(
        post("/api/phone/request", Some(&cookie), request.clone()),
        "not_signed_in",
    )
    .await;
    refused(
        post("/api/phone/answer", Some(&cookie), answer.clone()),
        "not_signed_in",
    )
    .await;
    // Neither is a login, as a cookie or as a bearer.
    let command = serde_json::to_value(close_cmd("c1", 1)).unwrap();
    for secret in [READS, ANSWERS] {
        refused(
            post(
                "/api/command",
                Some(&format!("mitzo_login={secret}")),
                command.clone(),
            ),
            "not_signed_in",
        )
        .await;
        refused(phone("/api/command", secret, &command), "not_signed_in").await;
    }
    // From another origin, neither works.
    for (path, secret, body) in [
        ("/api/phone/request", READS, &request),
        ("/api/phone/answer", ANSWERS, &answer),
    ] {
        let mut req = phone(path, secret, body);
        req.headers_mut()
            .insert(header::ORIGIN, "https://elsewhere.example".parse().unwrap());
        req.headers_mut()
            .insert(header::HOST, "gateway.example".parse().unwrap());
        assert_eq!(rig.call(req).await.0, StatusCode::FORBIDDEN);
    }
    // The login expires; then push is turned off; then it is signed out.
    rig.memory().expire(rig.login_of(&cookie).id);
    both_refused(READS, ANSWERS, "login_expired").await;
    let cookie = rig.phone().await;
    assert_eq!(rig.part(&w.waiting_item(), 0).await.0, StatusCode::OK);
    rig.call(push_device("DELETE", Some(&cookie), None)).await;
    both_refused(READS, ANSWERS, "not_signed_in").await;
    let cookie = rig.phone().await;
    assert_eq!(rig.part(&w.waiting_item(), 0).await.0, StatusCode::OK);
    rig.call(post("/api/sign-out", Some(&cookie), json!({})))
        .await;
    both_refused(READS, ANSWERS, "not_signed_in").await;
    assert!(rig.service.received().is_empty(), "nothing was decided");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_registers_both_digests_or_neither() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let token = "ab".repeat(32);
    let (r, a) = (hex(READS), hex(ANSWERS));
    for bad in [
        json!({"token": token, "reads_sha256": r}),
        json!({"token": token, "answers_sha256": a}),
        json!({"token": token, "reads_sha256": r, "answers_sha256": r}),
        json!({"token": token, "reads_sha256": r.to_uppercase(), "answers_sha256": a}),
        json!({"token": token, "reads_sha256": r[1..], "answers_sha256": a}),
        json!({"token": token, "reads_sha256": READS, "answers_sha256": ANSWERS}),
    ] {
        let (s, _, b) = rig
            .call(push_device("POST", Some(&cookie), Some(bad)))
            .await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request")
        );
    }
    assert!(rig.memory().push_devices().is_empty());
}

/// The gateway's own command IDs cannot be used by a device, so an answer
/// from the phone never meets another command's receipt.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_cannot_use_the_id_of_a_phones_answer() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let (s, b) = rig
        .command(Some(&cookie), &close_cmd("phone.1.g1.1.3.approve", 1))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
    assert!(rig.service.received().is_empty());
}
