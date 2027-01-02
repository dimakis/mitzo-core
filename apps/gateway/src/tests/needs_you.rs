//! The Needs-you list through the gateway: the index follows the kernel's
//! log and subscription, a device reads it as of a cursor it has seen, a
//! source that cannot be read says so with its name and keeps its last
//! items, and the index dropped (or stored ahead of the log) is rebuilt to
//! the same list.
//!
//! The approval comes from a turn and its harness's shell call in Agent
//! mode, its answer from `op.approve`, and its expiry from the kernel's
//! clock: [`TestRig::approval_waiting`], [`TestRig::answer`] and
//! [`TestRig::expire`].

use mitzo_client_events::{Cursor, Position};

use super::backends::{SECRET_ARGS, SECRET_PROMPT};
use super::*;
use crate::needs_you::{
    self, DismissStore, GATEWAY, Health, IndexStore, KERNEL, NeedsYou, Stored, View,
};
use crate::push::{NoPush, Notice, Push, Recorded, RecordingPush};

fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut r = Request::get(path);
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::empty()).unwrap()
}

/// The Needs-you index and its routes, on either kernel.
pub(super) trait NeedsYouRig: TestRig {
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
        let d = self.diags().clone();
        tokio::spawn(needs_you::follow(
            index,
            self.app().kernel.clone(),
            store,
            push,
            Arc::new(move |x| d.lock().unwrap().push(x)),
        ))
    }

    async fn needs_you(&self, cookie: &str, after: Option<Position>) -> (StatusCode, Value) {
        let path = match after {
            Some(p) => format!("/api/needs-you?after={p}"),
            None => "/api/needs-you".to_owned(),
        };
        let (s, _, b) = self.call(get(&path, Some(cookie))).await;
        (s, b)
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
            self.app().needs_you.clone(),
            self.app().dismissals.clone(),
            Arc::new(|_| {}),
        )
        .await;
        self.follow(self.app().needs_you.clone(), Arc::new(IndexStore::memory()))
    }
}

impl<R: TestRig> NeedsYouRig for R {}

fn view(body: &Value) -> View {
    serde_json::from_value(body["needs_you"].clone()).unwrap()
}

pub(super) async fn caught_up(index: &NeedsYou, at: Position) -> Arc<View> {
    let v = index.view_after(Cursor::At(at), WAIT).await;
    assert_eq!(v.kernel_cursor(), Cursor::At(at), "caught up: {v:?}");
    v
}

/// Ask and Agent in turn: each a change of mode, which the list ignores.
fn toggled(i: usize) -> Mode {
    if i.is_multiple_of(2) {
        Mode::Ask
    } else {
        Mode::Agent
    }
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

both!(the_list_follows_the_kernel_as_of_its_cursor);
async fn the_list_follows_the_kernel_as_of_its_cursor<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let _f = rig.follow(rig.app().needs_you.clone(), Arc::new(IndexStore::memory()));
    let w = rig.approval_waiting().await;
    let (s, b) = rig.needs_you(&cookie, Some(w.at)).await;
    assert_eq!(s, StatusCode::OK);
    let v = view(&b);
    assert_eq!(v.sources.len(), 2, "the kernel and the gateway");
    assert_eq!(v.sources[0].source, "kernel");
    assert_eq!(v.sources[0].health, Health::Ok);
    assert_eq!(v.kernel_cursor(), Cursor::At(w.at));
    assert_eq!(v.items.len(), 1);
    assert_eq!(v.items[0].id, w.waiting_item());
    assert_eq!(
        b["needs_you"]["items"][0]["resolve"][0]["command"]["method"],
        "op.approve"
    );

    // Answered: it leaves the list on the next event.
    let at = rig.answer(&w).await;
    let (_, b) = rig.needs_you(&cookie, Some(at)).await;
    let v = view(&b);
    assert_eq!(v.kernel_cursor(), Cursor::At(at));
    assert!(v.items.is_empty());
}

both!(two_devices_caught_up_show_the_same_list);
async fn two_devices_caught_up_show_the_same_list<R: TestRig>() {
    let rig = R::start(Setup::default());
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let _f = rig.follow(rig.app().needs_you.clone(), Arc::new(IndexStore::memory()));
    let at = rig.approval_waiting().await.at;
    let (_, a) = rig.needs_you(&phone, Some(at)).await;
    let (_, b) = rig.needs_you(&laptop, Some(at)).await;
    assert_eq!(a, b);
    assert_eq!(view(&a).items.len(), 1);
}

both!(a_source_that_cannot_be_read_says_so_and_keeps_its_last_items);
async fn a_source_that_cannot_be_read_says_so_and_keeps_its_last_items<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let _f = rig.follow(rig.app().needs_you.clone(), Arc::new(IndexStore::memory()));
    let at = rig.approval_waiting().await.at;
    caught_up(&rig.app().needs_you, at).await;
    rig.stop_kernel();
    let mut rx = rig.app().needs_you.watch();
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

both!(dropping_the_index_and_rebuilding_gives_the_same_list);
async fn dropping_the_index_and_rebuilding_gives_the_same_list<R: TestRig>() {
    let rig = R::start(Setup::default());
    let store = Arc::new(IndexStore::memory());
    let first = Arc::new(NeedsYou::new());
    let f = rig.follow(first.clone(), store.clone());
    let at = rig.approval_waiting().await.at;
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

both!(an_index_stored_ahead_of_the_log_is_rebuilt);
async fn an_index_stored_ahead_of_the_log_is_rebuilt<R: TestRig>() {
    let rig = R::start(Setup::default());
    let at = rig.approval_waiting().await.at;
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
        rig.diags()
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.code == "index_rebuilt"),
        "the rebuild is reported"
    );
}

// ----- "Not needed": the owner's dismissals, the gateway's own source -----

both!(not_needed_dismisses_an_expired_approval_for_every_device_once);
async fn not_needed_dismisses_an_expired_approval_for_every_device_once<R: TestRig>() {
    let rig = R::start(Setup::default());
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let _f = rig.start_needs_you().await;
    let w = rig.approval_waiting().await;
    caught_up(&rig.app().needs_you, w.at).await;
    // Still waiting on the owner: it is resolved, not dismissed.
    let (s, b) = rig.dismiss(&phone, &w.waiting_item()).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(gateway_code(&b), "bad_request");

    let expired = w.expired_item();
    let at = rig.expire(&w).await;
    let (_, b) = rig.needs_you(&phone, Some(at)).await;
    let v = view(&b);
    assert_eq!(v.items.len(), 1);
    assert_eq!(v.items[0].id, expired);
    assert_eq!(v.source(GATEWAY).unwrap().cursor, "start");
    assert_eq!(v.source(GATEWAY).unwrap().health, Health::Ok);

    let (s, _) = rig.dismiss(&phone, &expired).await;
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
    let (s, _) = rig.dismiss(&laptop, &expired).await;
    assert_eq!(s, StatusCode::OK);
    let (_, b) = rig.needs_you(&laptop, Some(at)).await;
    assert_eq!(view(&b).source(GATEWAY).unwrap().cursor, "d1");
    // A request without a login dismisses nothing.
    let (s, _, _) = rig
        .call(post(
            "/api/needs-you/dismiss",
            None,
            json!({ "id": expired }),
        ))
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

both!(a_dismissal_outlasts_a_gateway_restart);
async fn a_dismissal_outlasts_a_gateway_restart<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let _f = rig.start_needs_you().await;
    let w = rig.approval_waiting().await;
    let at = rig.expire(&w).await;
    caught_up(&rig.app().needs_you, at).await;
    assert_eq!(
        rig.dismiss(&cookie, &w.expired_item()).await.0,
        StatusCode::OK
    );
    // A new gateway over the same stores.
    let index = Arc::new(NeedsYou::new());
    needs_you::load_dismissals(
        index.clone(),
        rig.app().dismissals.clone(),
        Arc::new(|_| {}),
    )
    .await;
    let _g = rig.follow(index.clone(), Arc::new(IndexStore::memory()));
    let v = caught_up(&index, at).await;
    assert!(v.items.is_empty());
    assert_eq!(v.source(KERNEL).unwrap().health, Health::Ok);
}

both!(dismissals_that_cannot_be_stored_or_read_say_so_and_hide_nothing);
async fn dismissals_that_cannot_be_stored_or_read_say_so_and_hide_nothing<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let _f = rig.follow(rig.app().needs_you.clone(), Arc::new(IndexStore::memory()));
    let w = rig.approval_waiting().await;
    let at = rig.expire(&w).await;
    caught_up(&rig.app().needs_you, at).await;
    let DismissStore::Memory { fail, .. } = &*rig.app().dismissals else {
        unreachable!("the rig's store is in memory")
    };
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    // Not read yet: the gateway source says so.
    let loader = tokio::spawn(needs_you::load_dismissals(
        rig.app().needs_you.clone(),
        rig.app().dismissals.clone(),
        Arc::new(|_| {}),
    ));
    let mut rx = rig.app().needs_you.watch();
    tokio::time::timeout(
        WAIT,
        rx.wait_for(|v| v.source(GATEWAY).unwrap().code.as_deref() == Some("store_unavailable")),
    )
    .await
    .expect("the loader reports")
    .unwrap();
    let (s, b) = rig.dismiss(&cookie, &w.expired_item()).await;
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
    let at = rig.approval_waiting().await.at;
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

both!(the_index_is_written_when_the_list_changes_not_on_every_batch);
/// Centaur CEN-96533EC27E33: a batch that changes nothing listed is not a
/// write of the whole index; one that changes the list is.
async fn the_index_is_written_when_the_list_changes_not_on_every_batch<R: TestRig>() {
    let rig = R::start(Setup::default());
    let store = Arc::new(IndexStore::memory());
    let index = Arc::new(NeedsYou::new());
    let _f = rig.follow(index.clone(), store.clone());
    let session = rig.open_session().await;
    // Caught up first: from here on, events arrive live.
    caught_up(&index, rig.log().last().unwrap().position).await;
    let mut last = Position::new(0, 0);
    for i in 0..5 {
        last = rig.set_mode(&session, toggled(i)).await;
    }
    caught_up(&index, last).await;
    let written = store.load().await.unwrap().map(|s| s.cursor);
    assert_ne!(
        written,
        Some(Cursor::At(last)),
        "quiet batches are not written"
    );
    let at = rig.approval_waiting().await.at;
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

fn approval_notice(w: &Waiting) -> Notice {
    Notice {
        key: w.waiting_item(),
        kind: "approval_waiting".into(),
        chat: format!("Chat {}", w.session),
        path: format!("/needs-you?item=approval_waiting%3A{}%3Ag1.1", w.session),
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

both!(an_approval_that_starts_waiting_is_notified_once_and_answering_withdraws_it);
async fn an_approval_that_starts_waiting_is_notified_once_and_answering_withdraws_it<R: TestRig>() {
    let rig = R::start(Setup::default());
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    let w = rig.approval_waiting().await;
    caught_up(&rig.app().needs_you, w.at).await;
    let (calls, badge) = calls_until(&push, |c, b| !c.is_empty() && b == Some(1)).await;
    assert_eq!(calls, [Recorded::Notify(approval_notice(&w))]);
    assert_eq!(badge, Some(1), "the icon shows the list's count");
    // Other events in the session notify nothing more.
    let at = rig.set_mode(&w.session, Mode::Ask).await;
    caught_up(&rig.app().needs_you, at).await;
    assert_eq!(calls_settled(&push).await, (vec![], None));
    // Answered, here or on another device: withdrawn, and the count follows.
    caught_up(&rig.app().needs_you, rig.answer(&w).await).await;
    let (calls, badge) = calls_until(&push, |c, b| !c.is_empty() && b.is_some()).await;
    assert_eq!(calls, [Recorded::Withdraw(w.waiting_item(), None)]);
    assert_eq!(badge, Some(0));
}

both!(a_notice_carries_its_type_and_chat_and_no_content);
async fn a_notice_carries_its_type_and_chat_and_no_content<R: TestRig>() {
    let rig = R::start(Setup::default());
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    let w = rig.approval_waiting().await;
    caught_up(&rig.app().needs_you, w.at).await;
    let (calls, _) = calls_until(&push, |c, _| !c.is_empty()).await;
    let [Recorded::Notify(n)] = calls.as_slice() else {
        panic!("one notice: {calls:?}");
    };
    assert_eq!(n.kind, "approval_waiting");
    assert_eq!(n.chat, format!("Chat {}", w.session));
    let all = format!("{n:?}");
    for secret in [SECRET_PROMPT, SECRET_ARGS, "private-folder"] {
        assert!(!all.contains(secret), "{all} carries content");
    }
    // Nor does the list.
    let listed = serde_json::to_string(&*rig.app().needs_you.view()).unwrap();
    assert!(!listed.contains("private-folder"), "{listed}");
}

both!(an_expired_approval_withdraws_its_notice);
async fn an_expired_approval_withdraws_its_notice<R: TestRig>() {
    let rig = R::start(Setup::default());
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    let w = rig.approval_waiting().await;
    caught_up(&rig.app().needs_you, w.at).await;
    // The notice and its count both, before the expiry is read: the count
    // can otherwise land in the next window (Centaur CEN-78564805AF9D).
    calls_until(&push, |c, b| !c.is_empty() && b == Some(1)).await;
    caught_up(&rig.app().needs_you, rig.expire(&w).await).await;
    // The expired item is listed instead: one item, nothing new notified,
    // and the count unchanged.
    let (calls, badge) = calls_until(&push, |c, _| !c.is_empty()).await;
    assert_eq!(calls, [Recorded::Withdraw(w.waiting_item(), None)]);
    assert_eq!(badge, None);
}

both!(a_gateway_restart_does_not_notify_again);
async fn a_gateway_restart_does_not_notify_again<R: TestRig>() {
    let rig = R::start(Setup::default());
    let store = Arc::new(IndexStore::memory());
    let first = Arc::new(NeedsYou::new());
    let push = Arc::new(RecordingPush::new());
    let f = rig.follow_with(first.clone(), store.clone(), push.clone());
    let w = rig.approval_waiting().await;
    caught_up(&first, w.at).await;
    assert_eq!(calls_until(&push, |c, _| !c.is_empty()).await.0.len(), 1);
    f.abort();
    let _ = f.await;
    // Restarted over the stored index: the approval was notified already.
    let again = Arc::new(NeedsYou::new());
    let _g = rig.follow_with(again.clone(), store, push.clone());
    caught_up(&again, w.at).await;
    assert!(calls_settled(&push).await.0.is_empty());
    caught_up(&again, rig.answer(&w).await).await;
    let (calls, _) = calls_until(&push, |c, _| !c.is_empty()).await;
    assert_eq!(calls, [Recorded::Withdraw(w.waiting_item(), None)]);
}

both!(a_long_catch_up_notifies_nothing_answered_before_the_head);
/// Centaur CEN-F801E01CFD09: a catch-up's pages are points in the past. An
/// approval that waited across a page boundary and was answered before the
/// head is never notified, nor withdrawn.
async fn a_long_catch_up_notifies_nothing_answered_before_the_head<R: TestRig>() {
    let rig = R::start(Setup::default());
    let w = rig.approval_waiting().await;
    // More than one read page of other events while it waited.
    for i in 0..600 {
        rig.set_mode(&w.session, toggled(i)).await;
    }
    let at = rig.answer(&w).await;
    let push = Arc::new(RecordingPush::new());
    let index = Arc::new(NeedsYou::new());
    let _f = rig.follow_with(index.clone(), Arc::new(IndexStore::memory()), push.clone());
    caught_up(&index, at).await;
    let (calls, badge) = calls_until(&push, |_, b| b.is_some()).await;
    assert!(calls.is_empty(), "nothing stale is pushed: {calls:?}");
    assert_eq!(badge, Some(0), "the count, once caught up");
}

both!(the_count_follows_a_dismissal);
/// Centaur CEN-0A03D10F3584: the icon's count follows the list's, whatever
/// changes it: here a "Not needed" dismissal, which notifies nothing.
async fn the_count_follows_a_dismissal<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    needs_you::load_dismissals(
        rig.app().needs_you.clone(),
        rig.app().dismissals.clone(),
        Arc::new(|_| {}),
    )
    .await;
    let push = Arc::new(RecordingPush::new());
    let _f = rig.follow_with(
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
        push.clone(),
    );
    let w = rig.approval_waiting().await;
    let at = rig.expire(&w).await;
    caught_up(&rig.app().needs_you, at).await;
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
    assert_eq!(
        rig.dismiss(&cookie, &w.expired_item()).await.0,
        StatusCode::OK
    );
    let (calls, badge) = calls_until(&push, |_, b| b.is_some()).await;
    assert!(calls.is_empty());
    assert_eq!(badge, Some(0));
}
