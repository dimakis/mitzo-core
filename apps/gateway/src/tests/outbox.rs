//! The owner's messages and stops through the gateway's routes: a signed-in
//! device posts a message under its own ID and the kernel receives it once,
//! as a turn, with the text unchanged; the change reaches the device's
//! event stream as an `outbox` event; a stop records its hold and lifts.
//! The deliverer's rules are shown in `tests/deliver.rs`.

use super::*;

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

#[tokio::test(flavor = "multi_thread")]
async fn a_message_needs_a_login_and_goes_once_as_a_turn() {
    let rig = Rig::with_deliverer();
    let body = json!({"id": "m1", "session": "1", "text": "hello"});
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
    assert_eq!(b["message"]["session"], "1");
    let sent = next_message(&mut stream, "sent").await;
    assert_eq!(sent["outcome"], "turn");

    // The device's outbox sends it again: nothing more reaches the kernel.
    let (s, _, _) = rig.call(post("/api/messages", Some(&cookie), body)).await;
    assert_eq!(s, StatusCode::OK);
    let received = rig.service.received();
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
            assert_eq!(*session, SessionId(1));
            assert_eq!(prompt, "hello");
        }
        c => panic!("{c:?}"),
    }

    let other = json!({"id": "m1", "session": "1", "text": "changed"});
    let (s, _, b) = rig.call(post("/api/messages", Some(&cookie), other)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(gateway_code(&b), "id_reused");

    let (s, _, b) = rig.call(list(&cookie, "1")).await;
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

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_records_its_hold_and_the_hold_lifts() {
    let rig = Rig::with_deliverer();
    let cookie = rig.sign_in().await;
    let stop = json!({"id": "s1", "session": "1", "commands": []});
    let (s, _, b) = rig.call(post("/api/stop", Some(&cookie), stop)).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["hold"]["session"], "1");
    assert_eq!(b["hold"]["stop"], "s1");
    assert_eq!(b["hold"]["recorded"], true);
    let (_, _, b) = rig.call(list(&cookie, "1")).await;
    assert_eq!(b["holds"].as_array().unwrap().len(), 1);
    let (s, _, _) = rig
        .call(post("/api/holds/1/lift", Some(&cookie), json!({})))
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, _, b) = rig.call(list(&cookie, "1")).await;
    assert_eq!(b["holds"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_deliverer_the_routes_say_the_store_is_unavailable() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let body = json!({"id": "m1", "session": "1", "text": "hello"});
    let (s, _, b) = rig.call(post("/api/messages", Some(&cookie), body)).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(gateway_code(&b), "store_unavailable");
}
