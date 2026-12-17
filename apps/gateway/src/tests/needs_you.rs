//! The Needs-you list through the gateway: the index follows the kernel's
//! log and subscription, a device reads it as of a cursor it has seen, a
//! source that cannot be read says so with its name and keeps its last
//! items, and the index dropped (or stored ahead of the log) is rebuilt to
//! the same list.

use mitzo_client_events::event::{
    DispatchTarget, EffectClass, OpAwaitingApproval, OpDispatching, OpKind, OpProposed, TurnStarted,
};
use mitzo_client_events::{ApprovalId, Cursor, OperationId, Origin, Position, TurnId};

use super::*;
use crate::needs_you::{self, Health, IndexStore, NeedsYou, Stored, View};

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
        let d = self.diags.clone();
        tokio::spawn(needs_you::follow(
            index,
            self.app.kernel.clone(),
            store,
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
            content: None,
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
            content: None,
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
    assert_eq!(v.sources.len(), 1);
    assert_eq!(v.sources[0].source, "kernel");
    assert_eq!(v.sources[0].health, Health::Ok);
    assert_eq!(v.sources[0].cursor, Cursor::At(at));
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
    assert_eq!(v.sources[0].cursor, Cursor::At(at), "as of its own cursor");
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
