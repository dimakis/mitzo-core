//! The owner's messages and stops through the gateway's routes: a signed-in
//! device posts a message under its own ID and the kernel receives it once,
//! as a turn, with the text unchanged; the change reaches the device's
//! event stream as an `outbox` event; a stop records its hold and lifts.
//! And while the database is down, a device that was signed in still stops a
//! session, and does nothing else. The deliverer's rules are shown in
//! `tests/deliver.rs`.

use super::backends::turn_of;
use super::*;
use mitzo_client_events::LoggedEvent;

use crate::kernel::Status;
use crate::logins::{LATELY_MS, PgLogins};
use crate::outbox::PgOutbox;
use crate::outbox::memory::MemoryOutbox;

fn list(cookie: &str, session: &str) -> Request<Body> {
    Request::get(format!("/api/messages?session={session}"))
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap()
}

/// The next `outbox` event whose message has `state`.
async fn next_message(stream: &mut Stream, state: &str) -> Value {
    loop {
        let e = stream.next().await.expect("the stream is open");
        if e.event != "outbox" {
            continue;
        }
        let v: Value = serde_json::from_str(&e.data).unwrap();
        if v["message"]["state"] == state {
            return v["message"].clone();
        }
    }
}

both!(a_message_needs_a_login_and_goes_once_as_a_turn);
async fn a_message_needs_a_login_and_goes_once_as_a_turn<R: TestRig>() {
    let rig = R::start(Setup {
        deliverer: true,
        ..Setup::default()
    });
    let one = rig.open_session().await;
    let body = json!({"id": "m1", "session": one, "text": "hello"});
    let (s, _, b) = rig.call(post("/api/messages", None, body.clone())).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(gateway_code(&b), "not_signed_in");

    let cookie = rig.sign_in().await;
    let mut stream = rig.events(Some(&cookie), "head", None).await;
    let (s, _, b) = rig
        .call(post("/api/messages", Some(&cookie), body.clone()))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["message"]["id"], "m1");
    assert_eq!(b["message"]["session"], one.as_str());
    let sent = next_message(&mut stream, "sent").await;
    assert_eq!(sent["outcome"], "turn");

    // The device's outbox sends it again: nothing more reaches the kernel.
    let (s, _, _) = rig.call(post("/api/messages", Some(&cookie), body)).await;
    assert_eq!(s, StatusCode::OK);
    match rig.received() {
        // The fake shows the one command it was handed, and its ID.
        Some(received) => {
            assert_eq!(received.len(), 1);
            assert_eq!(
                received[0].id.as_str(),
                "gw.m1.1",
                "under the gateway's reserved prefix"
            );
            match &received[0].command {
                Command::SubmitTurn {
                    session, prompt, ..
                } => {
                    assert_eq!(session.0.to_string(), one);
                    assert_eq!(prompt, "hello");
                }
                c => panic!("{c:?}"),
            }
        }
        // The real kernel's log shows the one turn it started, and its text.
        None => {
            let log = rig.log();
            let prompts: Vec<&str> = in_session(&log, &one)
                .into_iter()
                .filter_map(|e| match &e.event {
                    Event::TurnStarted(t) => t.content.as_ref().map(|c| c.prompt.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(prompts, ["hello"]);
        }
    }

    let other = json!({"id": "m1", "session": one, "text": "changed"});
    let (s, _, b) = rig.call(post("/api/messages", Some(&cookie), other)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(gateway_code(&b), "id_reused");

    let (s, _, b) = rig.call(list(&cookie, &one)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b,
        json!({"messages": [], "holds": []}),
        "a sent message is finished"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_requests_are_refused_and_reach_nothing() {
    let rig = Rig::with_deliverer();
    let cookie = rig.sign_in().await;
    for body in [
        json!({"id": "m1", "session": "01", "text": "x"}),
        json!({"id": "bad id", "session": "1", "text": "x"}),
        json!({"id": "m1", "session": "1", "text": ""}),
        json!({"id": "m1", "session": "1", "text": "x", "extra": 1}),
    ] {
        let (s, _, b) = rig.call(post("/api/messages", Some(&cookie), body)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(gateway_code(&b), "bad_request");
    }
    // The gateway's own command IDs are reserved.
    let (s, b) = rig.command(Some(&cookie), &close_cmd("gw.m1.1", 1)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(gateway_code(&b), "bad_request");
    let (s, _, b) = rig
        .call(post(
            "/api/messages/nope/take-back",
            Some(&cookie),
            json!({}),
        ))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(gateway_code(&b), "unknown_message");
    assert!(rig.service.received().is_empty());
}

both!(a_stop_records_its_hold_and_the_hold_lifts);
async fn a_stop_records_its_hold_and_the_hold_lifts<R: TestRig>() {
    let rig = R::start(Setup {
        deliverer: true,
        ..Setup::default()
    });
    let one = rig.open_session().await;
    let cookie = rig.sign_in().await;
    let stop = json!({"id": "s1", "session": one, "commands": []});
    let (s, _, b) = rig.call(post("/api/stop", Some(&cookie), stop)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["hold"]["session"], one.as_str());
    assert_eq!(b["hold"]["stop"], "s1");
    assert_eq!(b["hold"]["recorded"], true);
    let (_, _, b) = rig.call(list(&cookie, &one)).await;
    assert_eq!(b["holds"].as_array().unwrap().len(), 1);
    let (s, _, _) = rig
        .call(post(
            &format!("/api/holds/{one}/lift"),
            Some(&cookie),
            json!({}),
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, _, b) = rig.call(list(&cookie, &one)).await;
    assert_eq!(b["holds"], json!([]));
}

both!(without_a_deliverer_the_routes_say_the_store_is_unavailable);
async fn without_a_deliverer_the_routes_say_the_store_is_unavailable<R: TestRig>() {
    let rig = R::start(Setup::default());
    let cookie = rig.sign_in().await;
    let body = json!({"id": "m1", "session": "1", "text": "hello"});
    let (s, _, b) = rig.call(post("/api/messages", Some(&cookie), body)).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(gateway_code(&b), "store_unavailable");
}

// ----- Stopping while the database is down -----

/// A stop of `session` that cancels `turn`, as a device makes it.
async fn cancelling(rig: &impl Front, session: &str, turn: &LoggedEvent) -> Value {
    let mut status = rig.app().kernel.status();
    let connected = status
        .wait_for(|s| matches!(s, Status::Connected { .. }))
        .await
        .unwrap()
        .clone();
    let Status::Connected { owner, generation } = connected else {
        unreachable!()
    };
    let cancel = CommandParams {
        id: "stop-1.cancel".parse().unwrap(),
        owner: owner.parse().unwrap(),
        generation,
        command: Command::CancelTurn {
            session: session.parse().unwrap(),
            turn: turn_of(turn).as_str().parse().unwrap(),
        },
    };
    json!({"id": "stop-1", "session": session, "commands": [cancel]})
}

async fn stop(rig: &impl Front, cookie: Option<&str>, body: &Value) -> (StatusCode, Value) {
    let (s, _, b) = rig.call(post("/api/stop", cookie, body.clone())).await;
    (s, b)
}

/// An empty stop: what it is answered says whether the device may make one.
fn empty_stop() -> Value {
    json!({"id": "s1", "session": "1", "commands": []})
}

/// Every route that needs a login or a phone's secret, but the stop.
const OTHER_ROUTES: &[(&str, &str)] = &[
    ("POST", "/api/sign-out"),
    ("GET", "/api/me"),
    ("POST", "/api/command"),
    ("GET", "/api/events?after=head"),
    ("POST", "/api/work/list"),
    ("GET", "/api/sessions"),
    ("GET", "/api/sessions/1"),
    ("GET", "/api/sessions/1/turns"),
    ("GET", "/api/installation"),
    ("GET", "/api/accounts"),
    ("GET", "/api/accounts/add-key"),
    ("POST", "/api/accounts/add-key"),
    ("GET", "/api/accounts/key-tries"),
    ("POST", "/api/accounts/key-tries/seen"),
    ("GET", "/api/manifests"),
    ("GET", "/api/messages"),
    ("POST", "/api/messages"),
    ("POST", "/api/messages/m1/take-back"),
    ("POST", "/api/messages/m1/send"),
    ("GET", "/api/reactions?session=1"),
    ("POST", "/api/reactions"),
    ("POST", "/api/holds/1/lift"),
    ("GET", "/api/repositories"),
    ("POST", "/api/working-copies"),
    ("GET", "/api/knowledge"),
    ("POST", "/api/instructions"),
    ("GET", "/api/instructions/none"),
    ("GET", "/api/profiles"),
    ("GET", "/api/profiles/p/revisions"),
    ("POST", "/api/profiles/save"),
    ("POST", "/api/profiles/retire"),
    ("POST", "/api/push/device"),
    ("DELETE", "/api/push/device"),
    ("POST", "/api/phone/request"),
    ("POST", "/api/phone/answer"),
    ("GET", "/api/devices"),
    ("POST", "/api/devices/remove"),
    ("POST", "/api/devices/renew"),
    ("GET", "/api/needs-you"),
    ("POST", "/api/needs-you/dismiss"),
];

/// None of them answers a device while the database is down.
async fn every_other_route_is_refused(rig: &impl Front, cookie: &str) {
    for (method, path) in OTHER_ROUTES {
        let req = Request::builder()
            .method(*method)
            .uri(*path)
            .header(header::COOKIE, cookie)
            .header(header::AUTHORIZATION, "Bearer a-phones-secret")
            .header(header::HOST, "gateway.example")
            .header(header::ORIGIN, "https://gateway.example")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (s, _, b) = rig.call(req).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable"),
            "{method} {path}"
        );
    }
}

both!(with_the_database_down_a_signed_in_device_stops_a_turn_and_nothing_else);
async fn with_the_database_down_a_signed_in_device_stops_a_turn_and_nothing_else<R: TestRig>() {
    let outbox = Arc::new(MemoryOutbox::default());
    let rig = R::start(Setup {
        deliverer: true,
        outbox: outbox.clone(),
        ..Setup::default()
    });
    let one = rig.open_session().await;
    let turn = rig.turn(&one, "a long task").await;
    let cookie = rig.sign_in().await;
    let (s, _, _) = rig.call(get_devices(Some(&cookie))).await;
    assert_eq!(s, StatusCode::OK);

    outbox.set_down(true);
    rig.memory().set_down(true);
    every_other_route_is_refused(&rig, &cookie).await;
    let body = cancelling(&rig, &one, &turn).await;
    let (s, b) = stop(&rig, Some(&cookie), &body).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["hold"]["recorded"], false);
    assert_eq!(b["hold"]["commands"][0]["answer"]["answer"], "result");
    // The kernel has the cancel.
    match rig.received() {
        Some(received) => assert_eq!(
            serde_json::to_value(received).unwrap(),
            body["commands"],
            "the one command, as the device made it"
        ),
        None => assert!(
            in_session(&rig.log(), &one)
                .iter()
                .any(|e| matches!(&e.event, Event::TurnCancelling(c) if c.turn == turn_of(&turn)))
        ),
    }
    // It was reported, without the token.
    let token = cookie.split_once('=').unwrap().1;
    let diags = rig.diags().lock().unwrap().clone();
    assert!(
        diags
            .iter()
            .any(|d| d.stage == "login_check" && d.detail.contains("may stop a session"))
    );
    assert!(diags.iter().all(|d| !d.detail.contains(token)));

    // The database returns: the hold reaches it, and the store decides again.
    outbox.set_down(false);
    rig.memory().set_down(false);
    let deadline = tokio::time::Instant::now() + WAIT;
    while outbox.holds().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "never recorded");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.memory().sign_out(rig.login_of(&cookie).id);
    let (s, b) = stop(&rig, Some(&cookie), &body).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::UNAUTHORIZED, "not_signed_in")
    );
}

/// What a stop by `cookie` is answered with the database down.
async fn stopping_while_down(rig: &Rig, cookie: Option<&str>) -> (StatusCode, String) {
    rig.memory().set_down(true);
    let (s, b) = stop(rig, cookie, &empty_stop()).await;
    rig.memory().set_down(false);
    let code = b["gateway"]["code"].as_str().unwrap_or_default().to_owned();
    (s, code)
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_database_down_only_a_login_it_lately_said_is_live_stops_a_session() {
    let rig = Rig::with_deliverer();
    let refused = (
        StatusCode::SERVICE_UNAVAILABLE,
        "store_unavailable".to_owned(),
    );
    let allowed = (StatusCode::OK, String::new());
    let (phone, laptop, tablet) = (
        rig.sign_in().await,
        rig.sign_in().await,
        rig.sign_in().await,
    );
    let seen = async |cookie: &str| {
        let (s, _, _) = rig.call(get_devices(Some(cookie))).await;
        assert_eq!(s, StatusCode::OK);
    };
    // One the store has not been asked about yet, as after a restart of the
    // gateway; one nobody was given; and none.
    assert_eq!(stopping_while_down(&rig, Some(&phone)).await, refused);
    let forged = stopping_while_down(&rig, Some("mitzo_login=forged")).await;
    assert_eq!(forged, refused);
    assert_eq!(
        stopping_while_down(&rig, None).await,
        (StatusCode::UNAUTHORIZED, "not_signed_in".to_owned())
    );
    for cookie in [&phone, &laptop, &tablet] {
        seen(cookie).await;
        assert_eq!(stopping_while_down(&rig, Some(cookie)).await, allowed);
    }

    // Signed out, and removed by another device, just before.
    let id = rig.login_of(&laptop).id;
    let sign_out = post("/api/sign-out", Some(&phone), json!({}));
    assert_eq!(rig.call(sign_out).await.0, StatusCode::OK);
    let remove = post("/api/devices/remove", Some(&tablet), json!({"id": id}));
    assert_eq!(rig.call(remove).await.0, StatusCode::OK);
    assert_eq!(stopping_while_down(&rig, Some(&phone)).await, refused);
    assert_eq!(stopping_while_down(&rig, Some(&laptop)).await, refused);
    assert_eq!(stopping_while_down(&rig, Some(&tablet)).await, allowed);

    // Not asked about for too long.
    let pass = |ms| rig.memory().now_ms.fetch_add(ms, Ordering::SeqCst);
    seen(&tablet).await;
    pass(LATELY_MS - 1);
    assert_eq!(stopping_while_down(&rig, Some(&tablet)).await, allowed);
    pass(1);
    assert_eq!(stopping_while_down(&rig, Some(&tablet)).await, refused);

    // Expired since it was asked about, which is less than that ago.
    let left = rig.login_of(&tablet).expires_at_ms - rig.memory().now_ms.load(Ordering::SeqCst);
    pass(left - 1);
    seen(&tablet).await;
    assert_eq!(stopping_while_down(&rig, Some(&tablet)).await, allowed);
    pass(1);
    assert_eq!(stopping_while_down(&rig, Some(&tablet)).await, refused);
}

/// A sign-out the database fails to answer may have been carried out, so the
/// login is not accepted for a stop after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_whose_answer_is_lost_still_ends_the_stop() {
    let rig = Rig::with_deliverer();
    let phone = rig.sign_in().await;
    let id = rig.login_of(&phone).id;
    rig.memory().set_down(true);
    assert!(rig.app.logins.sign_out(id).await.is_err());
    let (s, b) = stop(&rig, Some(&phone), &empty_stop()).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    );
}

/// An open event stream asks about its login again and again, so a phone
/// that only watches can still stop once the database goes: also after an
/// outage so long that the login was dropped, and when it was dropped for
/// any other reason while the store still has it.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_stream_keeps_its_login_known() {
    let rig = Rig::with_deliverer();
    let (phone, laptop) = (rig.sign_in().await, rig.sign_in().await);
    let _stream = rig.events(Some(&phone), "head", None).await;
    let pass = || rig.memory().now_ms.fetch_add(LATELY_MS, Ordering::SeqCst);
    let known = async || {
        let token = phone.split_once('=').unwrap().1;
        let deadline = tokio::time::Instant::now() + WAIT;
        while rig.app.logins.lately_live(token).is_none() {
            assert!(tokio::time::Instant::now() < deadline, "never asked again");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    pass();
    known().await;

    // A long outage, after which another device is the first to be checked.
    rig.memory().set_down(true);
    pass();
    rig.memory().set_down(false);
    assert_eq!(rig.call(get_devices(Some(&laptop))).await.0, StatusCode::OK);
    known().await;

    // A sign-out that never reached the store: the login is forgotten, and
    // is live.
    rig.memory().set_down(true);
    let id = rig.login_of(&phone).id;
    assert!(rig.app.logins.sign_out(id).await.is_err());
    rig.memory().set_down(false);
    known().await;
}

/// A database that takes a request and never answers is as good as down.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_database_does_not_hold_up_the_login_check_of_a_stop() {
    let rig = Rig::with_deliverer();
    let phone = rig.sign_in().await;
    rig.call(get_devices(Some(&phone))).await;
    rig.memory().set_hung(true);
    let body = empty_stop();
    let (s, b) = tokio::time::timeout(WAIT, stop(&rig, Some(&phone), &body))
        .await
        .expect("the check has a deadline");
    assert_eq!(s, StatusCode::OK, "{b}");
}

/// Passes connections on to the test database until it is aborted, which
/// closes them all and refuses more, as a stopped server does.
async fn database_that_can_stop(url: &str) -> (String, tokio::task::JoinHandle<()>) {
    let kept = |kv: &&str| !kv.starts_with("host=") && !kv.starts_with("port=");
    let value = |key| url.split_whitespace().find_map(|kv| kv.strip_prefix(key));
    let server = format!(
        "{}:{}",
        value("host=").expect("the test database is host=NAME …"),
        value("port=").unwrap_or("5432")
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let rest: Vec<&str> = url.split_whitespace().filter(kept).collect();
    let through = format!("host=127.0.0.1 port={port} {}", rest.join(" "));
    let passing = tokio::spawn(async move {
        let mut open = tokio::task::JoinSet::new();
        while let Ok((mut ours, _)) = listener.accept().await {
            let mut theirs = tokio::net::TcpStream::connect(&server).await.unwrap();
            open.spawn(async move { tokio::io::copy_bidirectional(&mut ours, &mut theirs).await });
        }
    });
    (through, passing)
}

/// The same with PostgreSQL, whose connections are cut and refused.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
async fn with_postgresql_gone_a_signed_in_device_stops_a_turn_and_nothing_else() {
    let _one = crate::logins::pg_serial().lock().await;
    // A fresh schema.
    drop(crate::logins::pg_tests::store().await);
    let url = std::env::var("MITZO_GATEWAY_TEST_DATABASE").unwrap();
    let (url, server) = database_that_can_stop(&url).await;
    let diag: DiagnosticSink = Arc::new(|_| {});
    let rig = Rig::build(
        OWNER_SECRET,
        HubConfig::default(),
        Logins::Postgres(PgLogins::new(url.clone(), diag.clone())),
        Some(Outbox::Postgres(PgOutbox::new(url.clone(), diag.clone()))),
    );
    let one = TestRig::open_session(&rig).await;
    let turn = rig.turn(&one, "a long task").await;
    let (phone, laptop) = (rig.sign_in().await, rig.sign_in().await);
    for cookie in [&phone, &laptop] {
        let (s, _, _) = rig.call(get_devices(Some(cookie))).await;
        assert_eq!(s, StatusCode::OK);
    }
    let sign_out = post("/api/sign-out", Some(&laptop), json!({}));
    assert_eq!(rig.call(sign_out).await.0, StatusCode::OK);

    server.abort();
    let _ = server.await;
    every_other_route_is_refused(&rig, &phone).await;
    let body = cancelling(&rig, &one, &turn).await;
    let (s, b) = stop(&rig, Some(&laptop), &body).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    );
    assert!(rig.service.received().is_empty());
    let (s, b) = stop(&rig, Some(&phone), &body).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["hold"]["recorded"], false);
    assert_eq!(
        serde_json::to_value(rig.service.received()).unwrap(),
        body["commands"]
    );
}
