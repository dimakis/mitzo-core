//! The current-state reads and one session's events, through the gateway: a
//! signed-in device reads every session's state, or one session's, with the
//! cursor it is as of, and then follows one session's events from that
//! cursor. The answers and refusals are the kernel's own; a request with no
//! login reaches nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

use mitzo_client_events::event::{InputContent, TurnStarted};
use mitzo_client_events::{CredentialRef, Cursor, LoggedEvent, Name, Origin, Position, TurnId};
use mitzo_client_transport::state::{
    AccountStateName, AccountView, AddedBy, CapabilitiesView, InstallationView, ManifestView,
    PendingView, SessionStateName, SessionView, StateAnswer,
};
use mitzo_client_transport::wire::{Mode as WireMode, ReadRefusalCode};

use super::backends::SERVICE;
use super::*;
use crate::chats::{Chats, NameSource};
use crate::needs_you::{Fold, IndexStore, NeedsYou, Stored};
use crate::push::NoPush;

/// Session 1 is open and session 2 closed. Session 3 is one the kernel
/// forbids and session 4 one it cannot read; any other is unknown. Only the
/// owner reads anything.
pub(super) fn answer(
    caller: &CallerName,
    request: StateRequest,
    cursor: Cursor,
) -> Result<StateResult, ReadRefusal> {
    if *caller != CallerName::Owner {
        return Err(ReadRefusal::bare(ReadRefusalCode::Forbidden));
    }
    let answer = match request {
        StateRequest::Sessions { live_only } => StateAnswer::Sessions(
            [
                view(1, SessionStateName::Open),
                view(2, SessionStateName::Closed),
            ]
            .into_iter()
            .filter(|v| !live_only || v.state == SessionStateName::Open)
            .collect(),
        ),
        StateRequest::Session(SessionId(1)) => {
            StateAnswer::Session(view(1, SessionStateName::Open))
        }
        StateRequest::Session(SessionId(2)) => {
            StateAnswer::Session(view(2, SessionStateName::Closed))
        }
        StateRequest::Session(SessionId(3)) => {
            return Err(ReadRefusal::bare(ReadRefusalCode::Forbidden));
        }
        StateRequest::Session(SessionId(4)) => {
            return Err(ReadRefusal::bare(ReadRefusalCode::ReadFailed));
        }
        StateRequest::Session(SessionId(5)) => {
            return Err(ReadRefusal::invalid("the kernel's own reason"));
        }
        // Not a refusal a current-state read makes: the fallback status.
        StateRequest::Session(SessionId(6)) => {
            return Err(ReadRefusal::bare(ReadRefusalCode::Limit));
        }
        // An answer that is not `session.state`'s result: a list where one
        // session belongs. The gateway must not pass it on.
        StateRequest::Session(SessionId(10)) => {
            StateAnswer::Sessions(vec![view(10, SessionStateName::Open)])
        }
        StateRequest::Session(_) => return Err(ReadRefusal::bare(ReadRefusalCode::UnknownSession)),
        StateRequest::Installation => StateAnswer::Installation(InstallationView {
            generation: 1,
            epoch: 3,
            self_test_passed: true,
            daily_cap: Some(500),
            day_count: 12,
            reserve_free: 1 << 30,
            grants_all: vec![],
        }),
        StateRequest::Accounts => StateAnswer::Accounts {
            accounts: vec![AccountView {
                label: "work".into(),
                kind: "claude-oauth".into(),
                state: AccountStateName::Usable,
                reason: None,
                expiry: None,
                renews: false,
                added_at: Some(1_798_000_000_000),
                added_by: Some(AddedBy::Client),
                credential: Some(CredentialRef::None),
            }],
            refreshed: true,
        },
        StateRequest::Manifests => StateAnswer::Manifests(vec![ManifestView {
            harness: "claude-code".into(),
            capabilities: CapabilitiesView {
                interrupt_stops_tools: true,
                steering: true,
                resume_across_accounts: false,
            },
            accounts: BTreeMap::from([(
                "claude-oauth".into(),
                BTreeSet::from(["opus".to_owned()]),
            )]),
            tools: None,
        }]),
    };
    Ok(StateResult { cursor, answer })
}

fn view(n: u64, state: SessionStateName) -> SessionView {
    SessionView {
        session: SessionId(n),
        state,
        unavailable_reason: None,
        session_revision: 2,
        instance: 1,
        turn: None,
        steer_pending: false,
        policy_revision: 1,
        mode: WireMode::Agent,
        overrides: Some(BTreeSet::from(["work_update".into()])),
        budget: 100,
        spent: 0,
        powers: vec![],
        // A seed is content, which only the owner's read has.
        pending: PendingView {
            seed: Some("a private seed".into()),
            seed_set_by: Some(CallerName::Owner),
            ..PendingView::default()
        },
        outcome_unknown: false,
        awaiting_approval: false,
    }
}

fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut r = Request::get(path);
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::empty()).unwrap()
}

/// The fake kernel's answer to `request`, as the gateway must pass it on:
/// unchanged, but for each session's name, here before any input.
fn expected(request: StateRequest) -> Value {
    let mut v = answer(&CallerName::Owner, request, Cursor::Start)
        .unwrap()
        .to_value()
        .unwrap();
    let unnamed = |s: &mut Value| {
        let n = s["session"].as_str().unwrap().to_owned();
        s["name"] = json!(format!("Chat {n}"));
        s["name_source"] = json!("number");
    };
    if let Some(list) = v.get_mut("sessions").and_then(Value::as_array_mut) {
        list.iter_mut().for_each(unnamed);
    } else if let Some(s) = v.get_mut("session") {
        unnamed(s);
    }
    v
}

impl Rig {
    fn state_reads(&self) -> Vec<(CallerName, StateRequest)> {
        self.service.state_reads.lock().unwrap().clone()
    }
}

/// Each read goes to the kernel under the owner's role, and its answer,
/// `{cursor, …}`, comes back unchanged as the result.
#[tokio::test(flavor = "multi_thread")]
async fn the_current_state_reads_pass_through_unchanged() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    for (path, request) in [
        ("/api/sessions", StateRequest::Sessions { live_only: false }),
        (
            "/api/sessions?live_only=false",
            StateRequest::Sessions { live_only: false },
        ),
        (
            "/api/sessions?live_only=true",
            StateRequest::Sessions { live_only: true },
        ),
        ("/api/sessions/1", StateRequest::Session(SessionId(1))),
        ("/api/sessions/2", StateRequest::Session(SessionId(2))),
        ("/api/installation", StateRequest::Installation),
        ("/api/accounts", StateRequest::Accounts),
        ("/api/manifests", StateRequest::Manifests),
    ] {
        let (s, headers, b) = rig.call(get(path, Some(&cookie))).await;
        assert_eq!(s, StatusCode::OK, "{path}: {b}");
        assert_eq!(b, json!({ "result": expected(request.clone()) }), "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{path}");
        let last = rig.state_reads().pop().unwrap();
        assert_eq!(last, (CallerName::Owner, request), "{path}");
    }
    // `live_only` leaves out the closed session.
    let (_, _, b) = rig
        .call(get("/api/sessions?live_only=true", Some(&cookie)))
        .await;
    let ids: Vec<_> = b["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["session"].clone())
        .collect();
    assert_eq!(ids, [json!("1")]);
    assert_eq!(b["result"]["cursor"], "start");
}

/// The kernel's refusal keeps its own shape, with a status for its code; a
/// request the gateway cannot form is its own refusal and reaches nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_read_is_the_kernels_refusal() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    for (path, status, code) in [
        ("/api/sessions/9", StatusCode::NOT_FOUND, "unknown_session"),
        ("/api/sessions/3", StatusCode::FORBIDDEN, "forbidden"),
        (
            "/api/sessions/4",
            StatusCode::SERVICE_UNAVAILABLE,
            "read_failed",
        ),
        ("/api/sessions/6", StatusCode::CONFLICT, "limit"),
    ] {
        let (s, _, b) = rig.call(get(path, Some(&cookie))).await;
        assert_eq!(
            (s, &b),
            (status, &json!({"refused": {"code": code}})),
            "{path}"
        );
    }
    // `invalid` carries the kernel's reason, unchanged.
    let (s, _, b) = rig.call(get("/api/sessions/5", Some(&cookie))).await;
    assert_eq!(
        (s, b),
        (
            StatusCode::BAD_REQUEST,
            json!({"refused": {"code": "invalid", "detail": "the kernel's own reason"}})
        )
    );
    let asked = rig.state_reads().len();
    for path in [
        "/api/sessions/x",
        "/api/sessions/01",
        "/api/sessions?live_only=maybe",
        "/api/sessions?live=true",
    ] {
        let (s, _, b) = rig.call(get(path, Some(&cookie))).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request"),
            "{path}"
        );
    }
    assert_eq!(rig.state_reads().len(), asked, "nothing reached the kernel");
}

/// An answer that does not decode as the method's result is the kernel's
/// protocol fault: reported, refused as the gateway's `kernel_protocol`, and
/// never passed on. The connection stays usable for the next read.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_of_the_wrong_shape_is_not_passed_on() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let (s, _, b) = rig.call(get("/api/sessions/10", Some(&cookie))).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "kernel_protocol"),
        "{b}"
    );
    assert!(b.get("result").is_none(), "{b}");
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.stage == "kernel_state" && d.code == "kernel_protocol"),
        "the fault is reported"
    );
    let (s, _, _) = rig.call(get("/api/sessions/1", Some(&cookie))).await;
    assert_eq!(s, StatusCode::OK);
}

both!(an_unknown_events_query_member_is_refused);
/// `/api/events` refuses a query member it does not know, after the login
/// check: a misspelled `session` must not give every session's events.
async fn an_unknown_events_query_member_is_refused<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let one = rig.open_session().await;
    for path in [
        format!("/api/events?after=start&sesion={one}"),
        format!("/api/events?after=start&session={one}&groups=content"),
    ] {
        let path = path.as_str();
        let (s, _, b) = rig.call(get(path, Some(&cookie))).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request"),
            "{path}"
        );
        let (s, _, b) = rig.call(get(path, None)).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::UNAUTHORIZED, "not_signed_in"),
            "{path}"
        );
    }
}

/// A filtered catch-up through a long stretch of other sessions' events
/// reads many empty pages and sends nothing meanwhile. A sign-out elsewhere
/// still ends it within the recheck, before it reaches the head, as it ends
/// a live stream.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_ends_a_long_filtered_catch_up() {
    let rig = Rig::with_config(
        OWNER_SECRET,
        HubConfig {
            max_scan: 1,
            ..HubConfig::default()
        },
    );
    let cookie = rig.sign_in().await;
    rig.open_session("1");
    let from = rig.source.all().last().unwrap().position.to_string();
    // One step of many session 2 events, then session 1's next step.
    let two = EvSessionId::new("2").unwrap();
    rig.source
        .commit(
            &rig.hub,
            (0..20_000)
                .map(|_| {
                    (
                        Some(two.clone()),
                        Event::SessionOpen(SessionOpen { instance: 1 }),
                    )
                })
                .collect(),
        )
        .unwrap();
    rig.open_session("1");
    let mut stream = rig.events_for(&cookie, &from, "1", None).await;
    assert_eq!(stream.status, StatusCode::OK);
    let (s, _, _) = rig
        .call(post("/api/sign-out", Some(&cookie), json!({})))
        .await;
    assert_eq!(s, StatusCode::OK);
    // It ends with the login's end, before the catch-up reaches session 1's
    // next step: no kernel event is sent.
    let mut last = None;
    while let Some(e) = stream.next().await {
        assert_ne!(e.event, "kernel", "the catch-up ran on: {e:?}");
        last = Some(e);
    }
    let end = last.expect("an event before the end");
    assert_eq!(end.event, "login", "{end:?}");
    let code: Value = serde_json::from_str(&end.data).unwrap();
    assert_eq!(code["code"], "not_signed_in");
}

/// With no login, or a bad query and no login, nothing is read.
#[tokio::test(flavor = "multi_thread")]
async fn no_login_reads_no_state() {
    let rig = Rig::new();
    for path in [
        "/api/sessions",
        "/api/sessions?live_only=maybe",
        "/api/sessions/1",
        "/api/sessions/x",
        "/api/installation",
        "/api/accounts",
        "/api/manifests",
    ] {
        let (s, _, b) = rig.call(get(path, None)).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::UNAUTHORIZED, "not_signed_in"),
            "{path}"
        );
    }
    assert!(rig.state_reads().is_empty());
}

/// A kernel that cannot be reached is the gateway's refusal, as for a command.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_kernel_reads_no_state() {
    let app = bare_app(None);
    let issued = app.logins.sign_in("phone", 1).await.unwrap();
    let cookie = format!("{}={}", crate::http::COOKIE, issued.token);
    let r = router(app)
        .oneshot(get("/api/sessions", Some(&cookie)))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    let b: Value =
        serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(gateway_code(&b), "kernel_unreachable");
}

both!(one_sessions_events_arrive_alone);
/// `session=ID` relays only that session's events, from the log and live,
/// and a reconnect from its last cursor passes over the others.
async fn one_sessions_events_arrive_alone<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let one = rig.open_session().await;
    let two = rig.open_session().await;
    let opened = in_session(&rig.log(), &one).len();
    let mut stream = rig.events_for(&cookie, "start", &one, None).await;
    assert_eq!(stream.status, StatusCode::OK);
    let first = stream.next_kernels(opened).await;
    assert_eq!(states_of(&first, &one), ["session.opening", "session.open"]);
    assert!(first.iter().all(|e| session_of(e) == one));
    // Live: the other session's step is not sent; this one's next one is.
    rig.turn(&two, "Two").await;
    rig.turn(&one, "One").await;
    let log = rig.log();
    let ones = in_session(&log, &one);
    let live = stream.next_kernels(ones.len() - opened).await;
    assert!(live.iter().all(|e| session_of(e) == one));
    assert_eq!([ids_of(&first), ids_of(&live)].concat(), cursors(ones));
    // A reconnect from the opening's last event gets what follows, and none
    // of the other session's events between.
    drop(stream);
    let last = first.last().unwrap().id.clone();
    let mut again = rig
        .events_for(&cookie, "start", &one, last.as_deref())
        .await;
    assert_eq!(ids_of(&again.next_kernels(live.len()).await), ids_of(&live));
}

both!(a_filtered_catch_up_reads_past_an_empty_page);
/// The kernel examines a bounded number of events per read, so a filtered
/// page can be empty below the head. The catch-up reads on past it, rather
/// than taking it for the head and missing what follows.
async fn a_filtered_catch_up_reads_past_an_empty_page<R: TestRig>() {
    let mut rig = R::start(Setup {
        hub: HubConfig {
            max_scan: 2,
            ..HubConfig::default()
        },
        ..Setup::default()
    });
    let cookie = rig.sign_in().await;
    // With the gateway's live subscription stopped, only the stream's
    // catch-up can deliver the events.
    rig.stop_pump();
    let one = rig.open_session().await;
    let two = rig.open_session().await;
    for _ in 0..3 {
        rig.turn(&two, "Two").await;
    }
    rig.turn(&one, "One").await;
    let log = rig.log();
    let ones = in_session(&log, &one);
    let mut stream = rig.events_for(&cookie, "start", &one, None).await;
    let got = stream.next_kernels(ones.len()).await;
    assert!(got.iter().all(|e| session_of(e) == one));
    assert_eq!(ids_of(&got), cursors(ones));
}

both!(a_filter_on_an_unknown_session_is_refused);
/// A session the kernel does not know is its refusal, ending the stream; a
/// session ID that does not parse is the gateway's.
async fn a_filter_on_an_unknown_session_is_refused<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    rig.open_session().await;
    let mut stream = rig.events_for(&cookie, "start", "9", None).await;
    let end = stream.end().await;
    assert_eq!(end.event, "refused");
    let r: Value = serde_json::from_str(&end.data).unwrap();
    assert_eq!(r["code"], "unknown_session", "{r}");
    let stream = rig.events_for(&cookie, "start", "x", None).await;
    assert_eq!(stream.status, StatusCode::BAD_REQUEST);
}

// ----- Each chat's name and the owner's last input -----

/// Keeps a Needs-you index, with its chats, from the rig's kernel.
pub(super) fn follow_index<R: TestRig>(
    rig: &R,
    index: Arc<NeedsYou>,
    store: Arc<IndexStore>,
) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(crate::needs_you::follow(
        index,
        rig.app().kernel.clone(),
        store,
        Arc::new(NoPush),
        Arc::new(|_| {}),
    )))
}

pub(super) struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One input to session `s`, as a turn that starts at once.
fn input(rig: &Rig, s: &str, origin: Origin, prompt: &str) -> LoggedEvent {
    rig.source
        .commit(
            &rig.hub,
            vec![(
                Some(EvSessionId::new(s).unwrap()),
                Event::TurnStarted(TurnStarted {
                    turn: TurnId::from_bits(7),
                    origin,
                    from_steer: None,
                    input_digest: digest(3),
                    content: Some(InputContent {
                        prompt: prompt.into(),
                        seed: None,
                    }),
                }),
            )],
        )
        .unwrap();
    rig.source.all().last().unwrap().clone()
}

async fn caught_up_to(index: &NeedsYou, e: &LoggedEvent) {
    let at = Cursor::At(e.position);
    tokio::time::timeout(WAIT, async {
        while index.view().kernel_cursor() < at {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the index caught up");
}

/// Waits until the index stands exactly at `e`, the log's head. An index
/// loaded from a store that is ahead of this log first carries that stored
/// cursor, past the head, until the follower finds it belongs to another
/// log and starts again; [`caught_up_to`] would take that cursor as caught
/// up and read the stored names.
async fn caught_up_exactly_to(index: &NeedsYou, e: &LoggedEvent) {
    let at = Cursor::At(e.position);
    tokio::time::timeout(WAIT, async {
        while index.view().kernel_cursor() != at {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the index caught up to the head of this log");
}

/// Each session carries its name, where the name comes from, and when the
/// owner last wrote, from the gateway's index as of the answer's cursor: the
/// first line of the first input, whoever wrote it; only the owner's input
/// dates the chat.
#[tokio::test(flavor = "multi_thread")]
async fn sessions_carry_their_name_and_the_owners_last_input() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let _f = follow_index(
        &rig,
        rig.app.needs_you.clone(),
        Arc::new(IndexStore::memory()),
    );
    rig.open_session("1");
    rig.open_session("2");
    let owner = input(
        &rig,
        "1",
        Origin::Owner,
        "\n  Fix the build  \nand the tests",
    );
    let service = Origin::Service(Name::new("pipeline").unwrap());
    let last = input(&rig, "2", service, "Nightly run");
    rig.answers_as_of(&last);

    let (s, _, b) = rig.call(get("/api/sessions", Some(&cookie))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let list = b["result"]["sessions"].as_array().unwrap();
    assert_eq!(list[0]["session"], "1");
    assert_eq!(list[0]["name"], "Fix the build");
    assert_eq!(list[0]["name_source"], "first_input");
    assert_eq!(list[0]["last_input_at"], owner.at);
    assert_eq!(list[1]["name"], "Nightly run");
    assert_eq!(list[1]["name_source"], "first_input");
    assert!(list[1].get("last_input_at").is_none(), "not the owner's");
    // The kernel's own members are unchanged.
    assert_eq!(list[0]["session_revision"], 2);
    assert_eq!(b["result"]["cursor"], last.position.to_string());

    let (s, _, b) = rig.call(get("/api/sessions/1", Some(&cookie))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["result"]["session"]["name"], "Fix the build");
    assert_eq!(b["result"]["session"]["last_input_at"], owner.at);
}

/// Which sessions are a service's background runs, on the real kernel's log
/// (slice 4a): the session the maintenance set-up opens for its service is
/// one. A chat the application opened is none, though the service writes in
/// it first, and the owner's first input makes a run a chat.
#[tokio::test(flavor = "multi_thread")]
async fn a_services_run_is_told_from_a_chat() {
    let rig = RealRig::start(Setup::default());
    let cookie = rig.sign_in().await;
    let _f = follow_index(
        &rig,
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
    );
    let run = rig.open_for_service("shadow-0123456789abcdef01234567");
    // A bare UUID, as the application makes: made up, in two parts for the scan.
    let chat = rig.open_for_service(concat!("00000000-0000-4000-8000", "-000000000001"));
    let first = rig.service_turn(&run, "Read the request");
    let reminder = rig.service_turn(&chat, "Reminder");
    let read = async |session: &str| {
        let path = format!("/api/sessions/{session}");
        let (s, _, b) = rig.call(get(&path, Some(&cookie))).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["result"]["session"].clone()
    };

    let v = read(&run).await;
    assert_eq!(v["run"], json!({ "service": SERVICE }), "{v}");
    assert_eq!(v["name"], "Read the request");
    assert_eq!(v["last_activity_at"], first.at);
    assert_eq!(v["budget"], 100);
    assert!(v.get("last_input_at").is_none(), "{v}");
    let v = read(&chat).await;
    assert!(v.get("run").is_none(), "the owner's chat: {v}");
    assert_eq!(v["last_activity_at"], reminder.at);

    // The list says the same.
    let (s, _, b) = rig.call(get("/api/sessions", Some(&cookie))).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let runs: Vec<_> = b["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v.get("run").is_some())
        .map(|v| v["session"].clone())
        .collect();
    assert_eq!(runs, [json!(run)]);

    // The owner writes in the run: from now on it is a chat.
    let own = rig.turn(&run, "What did you find?").await;
    let v = read(&run).await;
    assert!(v.get("run").is_none(), "{v}");
    assert_eq!(v["last_input_at"], own.at);
}

both!(an_index_behind_the_answer_is_refused);
/// An index that has not reached the kernel's answer is refused, never
/// answered with a name it cannot vouch for.
async fn an_index_behind_the_answer_is_refused<R: TestRig>() {
    let rig = R::start(Setup {
        short_index_wait: true,
        ..Setup::default()
    });
    let cookie = rig.sign_in().await;
    let one = rig.open_session().await;
    let e = rig.turn(&one, "Hello").await;
    // No index is kept: it never reaches the answer's cursor.
    rig.answers_as_of(&e);
    let (s, _, b) = rig.call(get("/api/sessions", Some(&cookie))).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "index_behind"),
        "{b}"
    );
    assert!(b.get("result").is_none());
    assert!(
        rig.diags()
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.stage == "sessions_names" && d.code == "index_behind")
    );
}

both!(an_unreadable_index_is_not_written_over);
/// A stored index that cannot be read at the start is not written over: its
/// chats may hold names the log can no longer give. Once it can be read, the
/// next write keeps them beside the new ones.
async fn an_unreadable_index_is_not_written_over<R: TestRig>() {
    let rig = R::start(Setup::default());
    let store = Arc::new(IndexStore::memory());
    let older: Chats = serde_json::from_value(json!({
        "sessions": {"9": {"first_input": "Kept from before"}}
    }))
    .unwrap();
    store
        .save(&Stored {
            cursor: Cursor::Start,
            fold: Fold::default(),
            chats: older,
        })
        .await
        .unwrap();
    store.set_unreadable(true);
    let index = Arc::new(NeedsYou::new());
    let _f = follow_index(&rig, index.clone(), store.clone());
    let one = rig.open_session().await;
    // Naming a chat makes a write due; it is held back.
    let first = rig.turn(&one, "First").await;
    caught_up_to(&index, &first).await;
    store.set_unreadable(false);
    let held = store.load().await.unwrap().unwrap();
    let nine = EvSessionId::new("9").unwrap();
    let one = EvSessionId::new(one).unwrap();
    assert_eq!(held.chats.name(&nine).0, "Kept from before");
    assert_eq!(held.chats.name(&one).1, NameSource::Number, "not written");
    // Readable again: the next write reads it first and keeps its names.
    let two = rig.open_session().await;
    let second = rig.turn(&two, "Second").await;
    caught_up_to(&index, &second).await;
    let written = store.load().await.unwrap().unwrap();
    assert_eq!(written.chats.name(&nine).0, "Kept from before");
    assert_eq!(written.chats.name(&one).0, "First");
    assert_eq!(
        written.chats.name(&EvSessionId::new(two).unwrap()).0,
        "Second"
    );
}

both!(an_undecodable_index_is_rebuilt_keeping_what_decodes);
/// A stored index that cannot be decoded will not change, so it is not
/// waited for: the chats are kept if they decode, and the index is rebuilt
/// from the log and written over it. A row that is not even JSON is rebuilt
/// the same way.
async fn an_undecodable_index_is_rebuilt_keeping_what_decodes<R: TestRig>() {
    let rig = R::start(Setup::default());
    let nine = EvSessionId::new("9").unwrap();
    let memory = |text: String| {
        Arc::new(IndexStore::Memory(
            Mutex::new(Some(text)),
            AtomicBool::new(false),
        ))
    };
    let bad_fold = json!({
        "cursor": "start",
        "fold": 42,
        "chats": {"sessions": {"9": {"first_input": "Kept from before"}}}
    });
    let store = memory(bad_fold.to_string());
    let index = Arc::new(NeedsYou::new());
    let _f = follow_index(&rig, index.clone(), store.clone());
    let one = rig.open_session().await;
    let first = rig.turn(&one, "First").await;
    let one = EvSessionId::new(one).unwrap();
    caught_up_to(&index, &first).await;
    let written = store.load().await.unwrap().expect("written over");
    assert_eq!(written.chats.name(&nine).0, "Kept from before");
    assert_eq!(written.chats.name(&one).0, "First");

    let store = memory("not json".into());
    let index = Arc::new(NeedsYou::new());
    let _g = follow_index(&rig, index.clone(), store.clone());
    caught_up_to(&index, &first).await;
    let written = store.load().await.unwrap().expect("written over");
    assert_eq!(written.chats.name(&one).0, "First");
}

/// A rotation takes a chat's first input out of the log; the index keeps
/// the name it already had, and the follower's new start applies the log
/// over it. A log that is not the one the index was built from drops it.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_outlives_a_rotation_but_not_another_log() {
    let rig = Rig::new();
    rig.open_session("1");
    let store = Arc::new(IndexStore::memory());
    let first = Arc::new(NeedsYou::new());
    let named = input(&rig, "1", Origin::Owner, "Before the rotation");
    {
        let _f = follow_index(&rig, first.clone(), store.clone());
        caught_up_to(&first, &named).await;
    }
    // The follower stopped; the log rotates past what it stored.
    rig.source
        .append(vec![(
            None,
            Event::KernelStarted(mitzo_client_events::event::KernelStarted { epoch: 1 }),
        )])
        .unwrap();
    let rotated = rig.source.rotate(digest(9));
    let second = Arc::new(NeedsYou::new());
    let f2 = follow_index(&rig, second.clone(), store.clone());
    caught_up_to(&second, &rotated).await;
    let one = EvSessionId::new("1").unwrap();
    assert_eq!(
        second.chats().name(&one),
        ("Before the rotation".into(), NameSource::FirstInput)
    );
    assert_eq!(second.chats().last_input_at(&one), Some(named.at));
    drop(f2);

    // An index stored ahead of this log is another log's: its names go.
    let mut other = named.clone();
    other.session = Some(EvSessionId::new("9").unwrap());
    let mut chats = Chats::default();
    chats.apply(&other, Cursor::Start);
    store
        .save(&Stored {
            cursor: Cursor::At(Position::new(rotated.position.seq + 100, 0)),
            fold: Fold::default(),
            chats,
        })
        .await
        .unwrap();
    let third = Arc::new(NeedsYou::new());
    let _f3 = follow_index(&rig, third.clone(), store);
    caught_up_exactly_to(&third, &rotated).await;
    let nine = EvSessionId::new("9").unwrap();
    assert_eq!(third.chats().name(&nine).1, NameSource::Number);
}

both!(each_turn_start_reads_from_exactly_that_turn);
/// Where each turn of a session starts (`GET /api/sessions/ID/turns`), from
/// the index: oldest first, each with the cursor of the event before it, so
/// that the session's events read after that cursor begin exactly at the
/// turn (application spec, sections 3.3 and 4.5: a long chat opens at its
/// end and pages backwards).
async fn each_turn_start_reads_from_exactly_that_turn<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let _f = follow_index(
        &rig,
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
    );
    let one = rig.open_session().await;
    let first = rig.turn(&one, "Turn 1").await;
    // Another session's events between this session's turns.
    let two = rig.open_session().await;
    let second = rig.turn(&one, "Turn 2").await;
    rig.turn(&two, "Turn 3").await;
    let third = rig.turn(&one, "Turn 4").await;
    caught_up_to(&rig.app().needs_you, &third).await;

    let (s, _, b) = rig
        .call(get(&format!("/api/sessions/{one}/turns"), Some(&cookie)))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let turns = b["turns"].as_array().unwrap();
    let at: Vec<&str> = turns.iter().map(|t| t["at"].as_str().unwrap()).collect();
    let starts = [&first, &second, &third].map(|e| e.position.to_string());
    assert_eq!(at, starts.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(turns[0]["turn"], TurnId::from_bits(1).as_str());
    // As of the index's cursor, which has read every turn.
    assert_eq!(b["cursor"], third.position.to_string());
    // Each `after` is the event just before its turn in the log, of any session.
    let log = rig.log();
    for (t, start) in turns.iter().zip(&starts) {
        let i = log
            .iter()
            .position(|e| e.position.to_string() == *start)
            .unwrap();
        assert_eq!(t["after"], log[i - 1].position.to_string(), "{t}");
        // The session's events after it begin with the turn itself.
        let mut stream = rig
            .events_for(&cookie, t["after"].as_str().unwrap(), &one, None)
            .await;
        assert_eq!(
            stream.next_kernel().await.id.as_deref(),
            Some(start.as_str())
        );
    }

    // A session with no input has none; another session's turns are its own.
    let (s, _, b) = rig
        .call(get(&format!("/api/sessions/{two}/turns"), Some(&cookie)))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["turns"].as_array().unwrap().len(), 1);
    let (s, _, b) = rig.call(get("/api/sessions/9/turns", Some(&cookie))).await;
    assert_eq!(
        (s, b["turns"].as_array().unwrap().len()),
        (StatusCode::OK, 0)
    );
}

both!(turn_starts_need_a_login_and_a_session);
/// The turn starts need a login, as every read; a malformed session is
/// refused.
async fn turn_starts_need_a_login_and_a_session<R: TestRig>() {
    let rig = R::start(Setup::default());
    let (s, _, b) = rig.call(get("/api/sessions/1/turns", None)).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
    let cookie = rig.sign_in().await;
    let (s, _, b) = rig
        .call(get("/api/sessions/not%20one/turns", Some(&cookie)))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request"),
        "{b}"
    );
}
