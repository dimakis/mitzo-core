//! The Needs-you list through the gateway: the index follows the kernel's
//! log and subscription, a device reads it as of a cursor it has seen, a
//! source that cannot be read says so with its name and keeps its last
//! items, and the index dropped (or stored ahead of the log) is rebuilt to
//! the same list.

use mitzo_client_events::event::{
    ArgumentsContent, DenyReason, DispatchTarget, EffectClass, InputContent, OpAwaitingApproval,
    OpDenied, OpDispatching, OpKind, OpProposed, TurnStarted,
};
use mitzo_client_events::{ApprovalId, Cursor, OperationId, Origin, Position, TurnId};

use super::*;
use crate::needs_you::{
    self, DismissStore, GATEWAY, Health, IndexStore, KERNEL, NeedsYou, Stored, View,
};
use crate::push::{NoPush, Notice, Push, Recorded, RecordingPush};

/// The test approval's prompt and arguments: content, which no notice and
/// no list item may carry.
const SECRET_PROMPT: &str = "list the files in the private folder";
const SECRET_ARGS: &str = "ls private-folder";

fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut r = Request::get(path);
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::empty()).unwrap()
}

fn sid() -> EvSessionId {
    EvSessionId::new("7").unwrap()
}

impl Rig {
    /// Starts an index over `store`, publishing to `index`.
    fn follow(&self, index: Arc<NeedsYou>, store: Arc<IndexStore>) -> tokio::task::JoinHandle<()> {
        self.follow_with(index, store, Arc::new(NoPush))
    }

    /// Starts an index that notifies through `push`.
    fn follow_with(
        &self,
        index: Arc<NeedsYou>,
        store: Arc<IndexStore>,
        push: Arc<dyn Push>,
    ) -> tokio::task::JoinHandle<()> {
        let d = self.diags.clone();
        tokio::spawn(needs_you::follow(
            index,
            self.app.kernel.clone(),
            store,
            push,
            Arc::new(move |x| d.lock().unwrap().push(x)),
        ))
    }

    fn step(&self, events: Vec<Event>) -> Position {
        let out = self
            .source
            .commit(
                &self.hub,
                events.into_iter().map(|e| (Some(sid()), e)).collect(),
            )
            .unwrap();
        out.last().unwrap().position
    }

    /// Session 7 opens, a turn starts, and operation g1.1 waits for
    /// approval 3. The last event's cursor.
    fn approval_waiting(&self) -> Position {
        self.open_session("7");
        let turn = TurnId::new(format!("{:032x}", 1)).unwrap();
        self.step(vec![Event::TurnStarted(TurnStarted {
            turn: turn.clone(),
            origin: Origin::Owner,
            from_steer: None,
            input_digest: digest(3),
            content: Some(InputContent {
                prompt: SECRET_PROMPT.into(),
                seed: None,
            }),
        })]);
        self.step(vec![Event::OpProposed(OpProposed {
            op: op(),
            turn,
            instance: 1,
            tool_call_id: "call-1".into(),
            tool: "Bash".into(),
            kind: OpKind::Native,
            class: EffectClass::Effectful,
            policy_revision: 1,
            arguments_digest: digest(4),
            content: Some(ArgumentsContent {
                arguments: json!({ "command": SECRET_ARGS }),
            }),
        })]);
        self.step(vec![Event::OpAwaitingApproval(OpAwaitingApproval {
            op: op(),
            approval: ApprovalId::new("3").unwrap(),
            expires_at: 9_999_999_999_999,
            shown: vec![],
        })])
    }

    async fn needs_you(&self, cookie: &str, after: Option<Position>) -> (StatusCode, Value) {
        let path = match after {
            Some(p) => format!("/api/needs-you?after={p}"),
            None => "/api/needs-you".to_owned(),
        };
        let (s, _, b) = self.call(get(&path, Some(cookie))).await;
        (s, b)
    }
}

fn op() -> OperationId {
    OperationId::new("g1.1").unwrap()
}

fn view(body: &Value) -> View {
    serde_json::from_value(body["needs_you"].clone()).unwrap()
}

async fn caught_up(index: &NeedsYou, at: Position) -> Arc<View> {
    let v = index.view_after(Cursor::At(at), WAIT).await;
    assert_eq!(v.kernel_cursor(), Cursor::At(at), "caught up: {v:?}");
    v
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_needs_a_login() {
    let rig = Rig::new();
    let (s, _, b) = rig.call(get("/api/needs-you", None)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(gateway_code(&b), "not_signed_in");
    let cookie = rig.sign_in().await;
    let (s, _, b) = rig
        .call(get("/api/needs-you?after=nonsense", Some(&cookie)))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(gateway_code(&b), "bad_request");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_follows_the_kernel_as_of_its_cursor() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let _f = rig.follow(rig.app.needs_you.clone(), Arc::new(IndexStore::memory()));
    let at = rig.approval_waiting();
    let (s, b) = rig.needs_you(&cookie, Some(at)).await;
    assert_eq!(s, StatusCode::OK);
    let v = view(&b);
    assert_eq!(v.sources.len(), 2, "the kernel and the gateway");
    assert_eq!(v.sources[0].source, "kernel");
    assert_eq!(v.sources[0].health, Health::Ok);
    assert_eq!(v.kernel_cursor(), Cursor::At(at));
    assert_eq!(v.items.len(), 1);
    assert_eq!(v.items[0].id, "approval_waiting:7:g1.1");
    assert_eq!(
        b["needs_you"]["items"][0]["resolve"][0]["command"]["method"],
        "op.approve"
    );

    // Answered: it leaves the list on the next event.
    let at = rig.step(vec![Event::OpDispatching(OpDispatching {
        op: op(),
        policy_revision: 1,
        target: DispatchTarget::Instance(1),
        approval: Some(ApprovalId::new("3").unwrap()),
        deadline: None,
    })]);
    let (_, b) = rig.needs_you(&cookie, Some(at)).await;
    let v = view(&b);
    assert_eq!(v.kernel_cursor(), Cursor::At(at));
    assert!(v.items.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_caught_up_show_the_same_list() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let _f = rig.follow(rig.app.needs_you.clone(), Arc::new(IndexStore::memory()));
    let at = rig.approval_waiting();
    let (_, a) = rig.needs_you(&phone, Some(at)).await;
    let (_, b) = rig.needs_you(&laptop, Some(at)).await;
    assert_eq!(a, b);
    assert_eq!(view(&a).items.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_cannot_be_read_says_so_and_keeps_its_last_items() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let _f = rig.follow(rig.app.needs_you.clone(), Arc::new(IndexStore::memory()));
    let at = rig.approval_waiting();
    caught_up(&rig.app.needs_you, at).await;
    rig.server.shutdown(Duration::from_millis(100));
    let mut rx = rig.app.needs_you.watch();
    tokio::time::timeout(
        WAIT,
        rx.wait_for(|v| v.sources[0].health == Health::CouldntCheck),
    )
    .await
    .expect("the index notices")
    .unwrap();
    let (s, b) = rig.needs_you(&cookie, None).await;
    assert_eq!(s, StatusCode::OK);
    let v = view(&b);
    assert_eq!(v.sources[0].source, "kernel");
    assert_eq!(v.sources[0].health, Health::CouldntCheck);
    assert!(v.sources[0].code.is_some());
    assert_eq!(v.kernel_cursor(), Cursor::At(at), "as of its own cursor");
    assert_eq!(v.items.len(), 1, "the last items stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_index_and_rebuilding_gives_the_same_list() {
    let rig = Rig::new();
    let store = Arc::new(IndexStore::memory());
    let first = Arc::new(NeedsYou::new());
    let f = rig.follow(first.clone(), store.clone());
    let at = rig.approval_waiting();
    let before = caught_up(&first, at).await;
    f.abort();
    let _ = f.await;
    let stored = store.load().await.unwrap().expect("stored with its cursor");
    assert_eq!(stored.cursor, Cursor::At(at));

    // A restart with the index kept resumes from its cursor.
    let kept = Arc::new(NeedsYou::new());
    let f = rig.follow(kept.clone(), store.clone());
    assert_eq!(caught_up(&kept, at).await.items, before.items);
    f.abort();
    let _ = f.await;

    // Dropped: rebuilt from the log, to the same list.
    store.drop_index().await.unwrap();
    assert!(store.load().await.unwrap().is_none());
    let rebuilt = Arc::new(NeedsYou::new());
    let _f = rig.follow(rebuilt.clone(), store.clone());
    let after = caught_up(&rebuilt, at).await;
    assert_eq!(*after, *before);
    assert_eq!(store.load().await.unwrap().unwrap(), stored);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_stored_ahead_of_the_log_is_rebuilt() {
    let rig = Rig::new();
    let at = rig.approval_waiting();
    let store = Arc::new(IndexStore::memory());
    store
        .save(&Stored {
            cursor: Cursor::At(Position::new(at.seq + 100, 0)),
            fold: needs_you::Fold::default(),
            chats: crate::chats::Chats::default(),
        })
        .await
        .unwrap();
    let index = Arc::new(NeedsYou::new());
    let mut rx = index.watch();
    let _f = rig.follow(index.clone(), store);
    let v = tokio::time::timeout(
        WAIT,
        rx.wait_for(|v| v.sources[0].health == Health::Ok && v.kernel_cursor() == Cursor::At(at)),
    )
    .await
    .expect("rebuilt to the log's head")
    .unwrap()
    .clone();
    assert_eq!(v.items.len(), 1);
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.code == "index_rebuilt"),
        "the rebuild is reported"
    );
}

// ----- "Not needed": the owner's dismissals, the gateway's own source -----

impl Rig {
    /// The approval of [`Rig::approval_waiting`] expires.
    fn expire(&self) -> Position {
        self.step(vec![Event::OpDenied(OpDenied {
            op: op(),
            reason: DenyReason::Expired,
            rule: None,
        })])
    }

    async fn dismiss(&self, cookie: &str, id: &str) -> (StatusCode, Value) {
        let (s, _, b) = self
            .call(post(
                "/api/needs-you/dismiss",
                Some(cookie),
                json!({ "id": id }),
            ))
            .await;
        (s, b)
    }

    /// The index and the dismissals, as the gateway starts them.
    async fn start_needs_you(&self) -> tokio::task::JoinHandle<()> {
        needs_you::load_dismissals(
            self.app.needs_you.clone(),
            self.app.dismissals.clone(),
            Arc::new(|_| {}),
        )
        .await;
        self.follow(self.app.needs_you.clone(), Arc::new(IndexStore::memory()))
    }
}

const EXPIRED: &str = "approval_expired:7:g1.1";

#[tokio::test(flavor = "multi_thread")]
async fn not_needed_dismisses_an_expired_approval_for_every_device_once() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let _f = rig.start_needs_you().await;
    let at = rig.approval_waiting();
    caught_up(&rig.app.needs_you, at).await;
    // Still waiting on the owner: it is resolved, not dismissed.
    let (s, b) = rig.dismiss(&phone, "approval_waiting:7:g1.1").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(gateway_code(&b), "bad_request");

    let at = rig.expire();
    let (_, b) = rig.needs_you(&phone, Some(at)).await;
    let v = view(&b);
    assert_eq!(v.items.len(), 1);
    assert_eq!(v.items[0].id, EXPIRED);
    assert_eq!(v.source(GATEWAY).unwrap().cursor, "start");
    assert_eq!(v.source(GATEWAY).unwrap().health, Health::Ok);

    let (s, _) = rig.dismiss(&phone, EXPIRED).await;
    assert_eq!(s, StatusCode::OK);
    for cookie in [&phone, &laptop] {
        let (_, b) = rig.needs_you(cookie, Some(at)).await;
        let v = view(&b);
        assert!(v.items.is_empty(), "gone for every device");
        assert_eq!(v.source(GATEWAY).unwrap().cursor, "d1");
        assert_eq!(
            v.kernel_cursor(),
            Cursor::At(at),
            "each source as of its own cursor"
        );
    }
    // Again: nothing changes.
    let (s, _) = rig.dismiss(&laptop, EXPIRED).await;
    assert_eq!(s, StatusCode::OK);
    let (_, b) = rig.needs_you(&laptop, Some(at)).await;
    assert_eq!(view(&b).source(GATEWAY).unwrap().cursor, "d1");
    // A request without a login dismisses nothing.
    let (s, _, _) = rig
        .call(post(
            "/api/needs-you/dismiss",
            None,
            json!({ "id": EXPIRED }),
        ))
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dismissal_outlasts_a_gateway_restart() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let _f = rig.start_needs_you().await;
    rig.approval_waiting();
    let at = rig.expire();
    caught_up(&rig.app.needs_you, at).await;
    assert_eq!(rig.dismiss(&cookie, EXPIRED).await.0, StatusCode::OK);
    // A new gateway over the same stores.
    let index = Arc::new(NeedsYou::new());
    needs_you::load_dismissals(index.clone(), rig.app.dismissals.clone(), Arc::new(|_| {})).await;
    let _g = rig.follow(index.clone(), Arc::new(IndexStore::memory()));
    let v = caught_up(&index, at).await;
    assert!(v.items.is_empty());
    assert_eq!(v.source(KERNEL).unwrap().health, Health::Ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn dismissals_that_cannot_be_stored_or_read_say_so_and_hide_nothing() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let _f = rig.follow(rig.app.needs_you.clone(), Arc::new(IndexStore::memory()));
    rig.approval_waiting();
    let at = rig.expire();
    caught_up(&rig.app.needs_you, at).await;
    let DismissStore::Memory { fail, .. } = &*rig.app.dismissals else {
        unreachable!("the rig's store is in memory")
    };
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    // Not read yet: the gateway source says so.
    let loader = tokio::spawn(needs_you::load_dismissals(
        rig.app.needs_you.clone(),
        rig.app.dismissals.clone(),
        Arc::new(|_| {}),
    ));
    let mut rx = rig.app.needs_you.watch();
    tokio::time::timeout(
        WAIT,
        rx.wait_for(|v| v.source(GATEWAY).unwrap().code.as_deref() == Some("store_unavailable")),
    )
    .await
    .expect("the loader reports")
    .unwrap();
    let (s, b) = rig.dismiss(&cookie, EXPIRED).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(gateway_code(&b), "store_unavailable");
    let (_, b) = rig.needs_you(&cookie, Some(at)).await;
    let v = view(&b);
    assert_eq!(v.items.len(), 1, "nothing hidden");
    assert_eq!(v.source(GATEWAY).unwrap().health, Health::CouldntCheck);
    loader.abort();
}

/// Centaur CEN-8CC85B35FCE9: two dismissals at once never move the gateway
/// source's cursor back, and a load read before a dismissal never drops it.
#[test]
fn dismissals_never_move_the_cursor_back_or_drop_one_made_during_a_load() {
    let index = NeedsYou::new();
    index.dismissed("approval_expired:1:g1.1", 6);
    index.dismissed("approval_expired:1:g1.2", 5);
    assert_eq!(index.view().source(GATEWAY).unwrap().cursor, "d6");
    // A load whose query ran before "g1.1" was dismissed.
    index.dismissals_loaded(
        ["approval_expired:1:g1.2".to_owned()].into_iter().collect(),
        Some(5),
    );
    assert_eq!(index.view().source(GATEWAY).unwrap().cursor, "d6");
    assert_eq!(
        index.dismissable("approval_expired:1:g1.1"),
        needs_you::Dismissable::Already
    );
}

/// Centaur CEN-5739BF3E5E65: a read that fails while the kernel stays
/// connected and quiet is tried again on a timer.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_read_is_tried_again_while_the_kernel_stays_connected() {
    let rig = Rig::new();
    let at = rig.approval_waiting();
    rig.source
        .fail_reads(Some(mitzo_client_events::SourceError {
            stage: "log_read",
            detail: "test".into(),
        }));
    let index = Arc::new(NeedsYou::new());
    let _f = rig.follow(index.clone(), Arc::new(IndexStore::memory()));
    let mut rx = index.watch();
    tokio::time::timeout(
        WAIT,
        rx.wait_for(|v| {
            v.source(KERNEL).is_some_and(|s| {
                s.health == Health::CouldntCheck
                    && s.code.as_deref() != Some(needs_you::NOT_STARTED)
            })
        }),
    )
    .await
    .expect("the failure is shown")
    .unwrap();
    // Nothing else happens: no status change, no live event.
    rig.source.fail_reads(None);
    let v = tokio::time::timeout(
        WAIT,
        rx.wait_for(|v| {
            v.source(KERNEL).unwrap().health == Health::Ok && v.kernel_cursor() == Cursor::At(at)
        }),
    )
    .await
    .expect("read again on the timer")
    .unwrap()
    .clone();
    assert_eq!(v.items.len(), 1);
}

/// Centaur CEN-96533EC27E33: a batch that changes nothing listed is not a
/// write of the whole index; one that changes the list is.
#[tokio::test(flavor = "multi_thread")]
async fn the_index_is_written_when_the_list_changes_not_on_every_batch() {
    let rig = Rig::new();
    let store = Arc::new(IndexStore::memory());
    let index = Arc::new(NeedsYou::new());
    let _f = rig.follow(index.clone(), store.clone());
    rig.open_session("7");
    // Caught up first: from here on, events arrive live.
    caught_up(&index, rig.source.all().last().unwrap().position).await;
    let mut last = Position::new(0, 0);
    for _ in 0..5 {
        last = rig.step(vec![Event::SessionModeChanged(
            mitzo_client_events::event::SessionModeChanged {
                mode: Mode::Agent,
                policy_revision: 2,
            },
        )]);
    }
    caught_up(&index, last).await;
    let written = store.load().await.unwrap().map(|s| s.cursor);
    assert_ne!(
        written,
        Some(Cursor::At(last)),
        "quiet batches are not written"
    );
    let at = rig.approval_waiting();
    caught_up(&index, at).await;
    tokio::time::timeout(WAIT, async {
        while store.load().await.unwrap().map(|s| s.cursor) != Some(Cursor::At(at)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a change to the list is written with its cursor");
}

// ----- Notifications (slice 14) -----

const WAITING: &str = "approval_waiting:7:g1.1";

fn approval_notice() -> Notice {
    Notice {
        key: WAITING.into(),
        kind: "approval_waiting".into(),
        chat: "Chat 7".into(),
        path: "/needs-you?item=approval_waiting%3A7%3Ag1.1".into(),
        badge: None,
    }
}

/// What a push has been asked since the last call: its notices and
/// withdrawals in order, and the last count it was given, waiting until
/// `done` holds of them (or [`WAIT`] passes). The follower notifies just
/// after it publishes, so a test waits for the calls themselves.
async fn calls_until(
    push: &RecordingPush,
    done: impl Fn(&[Recorded], Option<u32>) -> bool,
) -> (Vec<Recorded>, Option<u32>) {
    let mut calls = Vec::new();
    let mut badge = None;
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        for c in push.take() {
            match c {
                Recorded::Badge(n) => badge = Some(n),
                other => calls.push(other),
            }
        }
        if done(&calls, badge) || tokio::time::Instant::now() > deadline {
            return (calls, badge);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Whatever comes within a short while, for asserting that nothing does.
async fn calls_settled(push: &RecordingPush) -> (Vec<Recorded>, Option<u32>) {
    tokio::time::sleep(Duration::from_millis(100)).await;
    calls_until(push, |_, _| true).await
}

fn answered() -> Event {
    Event::OpDispatching(OpDispatching {
        op: op(),
        policy_revision: 1,
        target: DispatchTarget::Instance(1),
        approval: Some(ApprovalId::new("3").unwrap()),
        deadline: None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_that_starts_waiting_is_notified_once_and_answering_withdraws_it() {
    let rig = Rig::new();
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app.needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    let at = rig.approval_waiting();
    caught_up(&rig.app.needs_you, at).await;
    let (calls, badge) = calls_until(&push, |c, b| !c.is_empty() && b == Some(1)).await;
    assert_eq!(calls, [Recorded::Notify(approval_notice())]);
    assert_eq!(badge, Some(1), "the icon shows the list's count");
    // Other events in the session notify nothing more.
    let at = rig.step(vec![Event::SessionModeChanged(
        mitzo_client_events::event::SessionModeChanged {
            mode: Mode::Agent,
            policy_revision: 2,
        },
    )]);
    caught_up(&rig.app.needs_you, at).await;
    assert_eq!(calls_settled(&push).await, (vec![], None));
    // Answered, here or on another device: withdrawn, and the count follows.
    caught_up(&rig.app.needs_you, rig.step(vec![answered()])).await;
    let (calls, badge) = calls_until(&push, |c, b| !c.is_empty() && b.is_some()).await;
    assert_eq!(calls, [Recorded::Withdraw(WAITING.into(), None)]);
    assert_eq!(badge, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_carries_its_type_and_chat_and_no_content() {
    let rig = Rig::new();
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app.needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    let at = rig.approval_waiting();
    caught_up(&rig.app.needs_you, at).await;
    let (calls, _) = calls_until(&push, |c, _| !c.is_empty()).await;
    let [Recorded::Notify(n)] = calls.as_slice() else {
        panic!("one notice: {calls:?}");
    };
    assert_eq!(n.kind, "approval_waiting");
    assert_eq!(n.chat, "Chat 7");
    let all = format!("{n:?}");
    for secret in [SECRET_PROMPT, SECRET_ARGS, "private-folder"] {
        assert!(!all.contains(secret), "{all} carries content");
    }
    // Nor does the list.
    let listed = serde_json::to_string(&*rig.app.needs_you.view()).unwrap();
    assert!(!listed.contains("private-folder"), "{listed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_approval_withdraws_its_notice() {
    let rig = Rig::new();
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app.needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    caught_up(&rig.app.needs_you, rig.approval_waiting()).await;
    // The notice and its count both, before the expiry is read: the count
    // can otherwise land in the next window (Centaur CEN-78564805AF9D).
    calls_until(&push, |c, b| !c.is_empty() && b == Some(1)).await;
    caught_up(&rig.app.needs_you, rig.expire()).await;
    // The expired item is listed instead: one item, nothing new notified,
    // and the count unchanged.
    let (calls, badge) = calls_until(&push, |c, _| !c.is_empty()).await;
    assert_eq!(calls, [Recorded::Withdraw(WAITING.into(), None)]);
    assert_eq!(badge, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gateway_restart_does_not_notify_again() {
    let rig = Rig::new();
    let store = Arc::new(IndexStore::memory());
    let first = Arc::new(NeedsYou::new());
    let push = Arc::new(RecordingPush::new());
    let f = rig.follow_with(first.clone(), store.clone(), push.clone());
    let at = rig.approval_waiting();
    caught_up(&first, at).await;
    assert_eq!(calls_until(&push, |c, _| !c.is_empty()).await.0.len(), 1);
    f.abort();
    let _ = f.await;
    // Restarted over the stored index: the approval was notified already.
    let again = Arc::new(NeedsYou::new());
    let _g = rig.follow_with(again.clone(), store, push.clone());
    caught_up(&again, at).await;
    assert!(calls_settled(&push).await.0.is_empty());
    caught_up(&again, rig.step(vec![answered()])).await;
    let (calls, _) = calls_until(&push, |c, _| !c.is_empty()).await;
    assert_eq!(calls, [Recorded::Withdraw(WAITING.into(), None)]);
}

/// Centaur CEN-F801E01CFD09: a catch-up's pages are points in the past. An
/// approval that waited across a page boundary and was answered before the
/// head is never notified, nor withdrawn.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_catch_up_notifies_nothing_answered_before_the_head() {
    let rig = Rig::new();
    rig.approval_waiting();
    // More than one read page of other events while it waited.
    for _ in 0..600 {
        rig.step(vec![Event::SessionModeChanged(
            mitzo_client_events::event::SessionModeChanged {
                mode: Mode::Agent,
                policy_revision: 2,
            },
        )]);
    }
    let at = rig.step(vec![answered()]);
    let push = Arc::new(RecordingPush::new());
    let index = Arc::new(NeedsYou::new());
    let _f = rig.follow_with(index.clone(), Arc::new(IndexStore::memory()), push.clone());
    caught_up(&index, at).await;
    let (calls, badge) = calls_until(&push, |_, b| b.is_some()).await;
    assert!(calls.is_empty(), "nothing stale is pushed: {calls:?}");
    assert_eq!(badge, Some(0), "the count, once caught up");
}

/// Centaur CEN-0A03D10F3584: the icon's count follows the list's, whatever
/// changes it: here a "Not needed" dismissal, which notifies nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_count_follows_a_dismissal() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    needs_you::load_dismissals(
        rig.app.needs_you.clone(),
        rig.app.dismissals.clone(),
        Arc::new(|_| {}),
    )
    .await;
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app.needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    rig.approval_waiting();
    let at = rig.expire();
    caught_up(&rig.app.needs_you, at).await;
    // Settled before the dismissal (Centaur CEN-E0BC33E9368C). Whether the
    // follower read both events in one batch (nothing notified) or apart
    // (notified, then withdrawn just after the publish `caught_up` saw),
    // every notice is withdrawn and the count is the expired item's.
    let settled = |c: &[Recorded]| {
        let notified = c
            .iter()
            .filter(|r| matches!(r, Recorded::Notify(_)))
            .count();
        let withdrawn = c
            .iter()
            .filter(|r| matches!(r, Recorded::Withdraw(..)))
            .count();
        notified == withdrawn
    };
    let (calls, badge) = calls_until(&push, |c, b| settled(c) && b == Some(1)).await;
    assert!(settled(&calls), "every notice withdrawn: {calls:?}");
    assert_eq!(badge, Some(1));
    assert_eq!(rig.dismiss(&cookie, EXPIRED).await.0, StatusCode::OK);
    let (calls, badge) = calls_until(&push, |_, b| b.is_some()).await;
    assert!(calls.is_empty());
    assert_eq!(badge, Some(0));
}
