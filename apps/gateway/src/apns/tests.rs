//! APNs delivery without Apple: the provider token checked against its own
//! public key, the payloads and answers, the deliverer over a fake
//! transport and the in-memory store, and the HTTP/2 request over an
//! in-memory connection to an `h2` server.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mitzo_crypto_provider::sign::{generate_es256_pkcs8, verify_es256};
use serde_json::{Value, json};

use super::*;
use crate::logins::memory::MemoryLogins;

const KEY_ID: &str = "ABC123DEFG";
const TEAM_ID: &str = "TEAM123456";

fn pem() -> String {
    let der = generate_es256_pkcs8().unwrap();
    let b64 = STANDARD.encode(&der);
    let lines: Vec<&str> = b64
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!("{PEM_BEGIN}\n{}\n{PEM_END}\n", lines.join("\n"))
}

fn key() -> ProviderKey {
    ProviderKey::from_pem(&pem(), KEY_ID, TEAM_ID).unwrap()
}

fn part(token: &str, i: usize) -> Value {
    let p = token.split('.').nth(i).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).unwrap()).unwrap()
}

#[test]
fn the_provider_token_is_es256_signed_by_the_key() {
    let k = key();
    let t = k.token(1_700_000_000).unwrap();
    assert_eq!(part(&t, 0), json!({"alg": "ES256", "kid": KEY_ID}));
    assert_eq!(
        part(&t, 1),
        json!({"iss": TEAM_ID, "iat": 1_700_000_000u64})
    );
    let (input, sig) = t.rsplit_once('.').unwrap();
    let sig = URL_SAFE_NO_PAD.decode(sig).unwrap();
    assert_eq!(sig.len(), 64, "ES256 is r and s, 32 bytes each");
    assert!(
        verify_es256(&k.public_key(), input.as_bytes(), &sig),
        "the signature verifies"
    );
}

#[test]
fn a_bad_key_file_or_id_is_refused_and_the_key_is_never_shown() {
    assert!(ProviderKey::from_pem("nothing here", KEY_ID, TEAM_ID).is_err());
    let not_a_key = format!("{PEM_BEGIN}\nAAAA\n{PEM_END}\n");
    assert!(ProviderKey::from_pem(&not_a_key, KEY_ID, TEAM_ID).is_err());
    assert!(ProviderKey::from_pem(&pem(), "abc", TEAM_ID).is_err());
    assert!(ProviderKey::from_pem(&pem(), KEY_ID, "team123456").is_err());
    let shown = format!("{:?}", key());
    assert!(
        shown.contains(KEY_ID) && !shown.contains("PRIVATE"),
        "{shown}"
    );
}

fn notice(key: &str, badge: Option<u32>) -> Notice {
    Notice {
        key: key.into(),
        kind: "approval_waiting".into(),
        chat: "Chat 7".into(),
        path: "/needs-you?item=approval_waiting%3A7".into(),
        badge,
    }
}

const DEV_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DEV_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn a_notice_is_an_alert_with_no_content_and_a_collapse_id() {
    let n = notice("approval_waiting:7:g1.1", Some(3));
    let r = requests(&Job::Notify(n.clone()), DEV_A);
    assert_eq!(r.len(), 1);
    let r = &r[0];
    assert_eq!(
        (r.device.as_str(), r.push_type, r.priority),
        (DEV_A, "alert", 10)
    );
    assert_eq!(r.collapse_id.as_deref(), Some(collapse_id(&n.key).as_str()));
    assert_eq!(collapse_id(&n.key).len(), 32);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        body,
        json!({
            "aps": {
                "alert": {"title": "Approval waiting", "body": "Chat 7"},
                "sound": "default",
                "thread-id": "needs-you",
                "badge": 3,
                "mutable-content": 1,
                "category": "approval",
            },
            "key": "approval_waiting:7:g1.1",
            "path": "/needs-you?item=approval_waiting%3A7",
        })
    );
    // Only a waiting approval is fetched and answered there.
    for kind in crate::needs_you::ItemKind::ALL {
        let n = Notice {
            kind: kind.as_str().into(),
            ..n.clone()
        };
        let body: Value = serde_json::from_str(&requests(&Job::Notify(n), DEV_A)[0].body).unwrap();
        let waiting = *kind == crate::needs_you::ItemKind::ApprovalWaiting;
        assert_eq!(body["aps"]["category"] == "approval", waiting, "{kind:?}");
        assert_eq!(body["aps"]["mutable-content"] == 1, waiting, "{kind:?}");
    }
}

#[test]
fn a_withdrawal_is_a_background_push_and_the_count_its_own() {
    let r = requests(&Job::Withdraw("k".into(), None), DEV_A);
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].push_type, r[0].priority), ("background", 5));
    assert_eq!(
        serde_json::from_str::<Value>(&r[0].body).unwrap(),
        json!({"aps": {"content-available": 1}, "withdraw": "k"})
    );
    let r = requests(&Job::Withdraw("k".into(), Some(0)), DEV_A);
    assert_eq!(r.len(), 2);
    assert_eq!(r[1].push_type, "alert");
    assert_eq!(
        serde_json::from_str::<Value>(&r[1].body).unwrap(),
        json!({"aps": {"badge": 0}})
    );
    // The count alone: one push, nothing but the badge.
    let r = requests(&Job::Badge(4), DEV_A);
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].push_type, r[0].priority), ("alert", 10));
    assert_eq!(r[0].collapse_id.as_deref(), Some("needs-you-count"));
    assert_eq!(
        serde_json::from_str::<Value>(&r[0].body).unwrap(),
        json!({"aps": {"badge": 4}})
    );
}

#[test]
fn titles_name_the_kind() {
    assert_eq!(title("approval_waiting"), "Approval waiting");
    assert_eq!(title("push_test"), "Push test");
    assert_eq!(title("api_key_added"), "API key added");
    assert_eq!(title("api_key_may_be_added"), "API key may have been added");
    assert_eq!(title(""), "Needs you");
}

#[test]
fn answers_are_classified() {
    assert_eq!(classify(200, b""), Outcome::Accepted);
    assert_eq!(
        classify(410, br#"{"reason":"Unregistered"}"#),
        Outcome::Unregistered
    );
    // Also what a wrong environment or topic produces: refused, not
    // unregistered, so no device is forgotten for a configuration error.
    assert_eq!(
        classify(400, br#"{"reason":"BadDeviceToken"}"#),
        Outcome::Refused(400, "BadDeviceToken".into())
    );
    assert_eq!(
        classify(400, br#"{"reason":"DeviceTokenNotForTopic"}"#),
        Outcome::Refused(400, "DeviceTokenNotForTopic".into())
    );
    assert!(refusal_hint("BadDeviceToken").contains("push.apns.environment"));
    assert!(refusal_hint("DeviceTokenNotForTopic").contains("push.apns.topic"));
    assert_eq!(refusal_hint("TooManyRequests"), "");
    assert_eq!(
        classify(403, br#"{"reason":"ExpiredProviderToken"}"#),
        Outcome::ProviderToken
    );
    assert_eq!(
        classify(429, br#"{"reason":"TooManyRequests"}"#),
        Outcome::Refused(429, "TooManyRequests".into())
    );
    assert_eq!(
        classify(500, b"not json"),
        Outcome::Refused(500, String::new())
    );
}

#[test]
fn a_topic_is_a_bundle_id() {
    assert!(is_topic("dev.mitzo.core"));
    assert!(!is_topic("mitzo"));
    assert!(!is_topic("dev.mitzo core"));
    assert!(!is_topic(""));
}

/// What the transport answers: a status and a body, or a failure to reach.
type Answer = Result<(u16, Vec<u8>), String>;

/// A transport that answers from a list and records what it was sent.
#[derive(Default)]
struct Fake {
    answers: Mutex<VecDeque<Answer>>,
    seen: Mutex<Vec<(String, Request)>>,
    sent: Option<tokio::sync::mpsc::UnboundedSender<Request>>,
}

impl Fake {
    fn answering(answers: Vec<Result<(u16, &str), &str>>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(
                answers
                    .into_iter()
                    .map(|a| {
                        a.map(|(s, b)| (s, b.as_bytes().to_vec()))
                            .map_err(str::to_owned)
                    })
                    .collect(),
            ),
            ..Self::default()
        })
    }

    fn seen(&self) -> Vec<(String, Request)> {
        self.seen.lock().unwrap().clone()
    }
}

impl Transport for Fake {
    fn send<'a>(&'a self, auth: &'a str, req: &'a Request) -> SendFuture<'a> {
        self.seen
            .lock()
            .unwrap()
            .push((auth.to_owned(), req.clone()));
        if let Some(tx) = &self.sent {
            let _ = tx.send(req.clone());
        }
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok((200, Vec::new())));
        Box::pin(async move { answer })
    }
}

type Diags = Arc<Mutex<Vec<Diagnostic>>>;

fn sink() -> (DiagnosticSink, Diags) {
    let diags: Diags = Arc::new(Mutex::new(Vec::new()));
    let d = diags.clone();
    (Arc::new(move |x| d.lock().unwrap().push(x)), diags)
}

async fn devices(tokens: &[&str]) -> Arc<Logins> {
    let logins = Logins::Memory(MemoryLogins::default());
    for t in tokens {
        let id = logins.sign_in("phone", 24).await.unwrap().login.id;
        assert!(logins.register_push(id, t, None).await.unwrap());
    }
    Arc::new(logins)
}

fn codes(d: &Diags) -> Vec<&'static str> {
    d.lock().unwrap().iter().map(|x| x.code).collect()
}

#[tokio::test]
async fn an_unregistered_device_is_forgotten_and_the_other_served() {
    let store = devices(&[DEV_A, DEV_B]).await;
    let fake = Fake::answering(vec![
        Ok((200, "")),
        Ok((410, r#"{"reason":"Unregistered"}"#)),
    ]);
    let (diag, diags) = sink();
    let mut d = Deliverer::new(key(), fake.clone(), store.clone(), diag);
    let done = d.deliver(&Job::Notify(notice("k", None))).await;
    assert_eq!(
        done,
        Delivered {
            devices: 2,
            accepted: 1,
            unregistered: 1,
            failed: 0,
            store_unavailable: false,
        }
    );
    let left: Vec<String> = store
        .push_devices()
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.token)
        .collect();
    assert_eq!(left, [DEV_A]);
    assert_eq!(codes(&diags), ["device_unregistered"]);
    let detail = &diags.lock().unwrap()[0].detail;
    assert!(
        !detail.contains(DEV_B),
        "a device token is not reported: {detail}"
    );
}

/// What was done on one device is told to the others, and not to it.
#[tokio::test]
async fn a_notice_for_the_others_leaves_out_the_device_it_was_done_on() {
    let store = devices(&[DEV_A, DEV_B]).await;
    let fake = Fake::answering(vec![Ok((200, ""))]);
    let (diag, _) = sink();
    let here = store.push_devices().await.unwrap();
    let here = here.iter().find(|d| d.token == DEV_A).unwrap().login_id;
    let mut d = Deliverer::new(key(), fake.clone(), store, diag);
    let done = d.deliver(&Job::NotifyOthers(notice("k", None), here)).await;
    assert_eq!((done.devices, done.accepted), (1, 1));
    let sent: Vec<String> = fake.seen().into_iter().map(|(_, r)| r.device).collect();
    assert_eq!(sent, [DEV_B]);
}

static CLOCK: AtomicU64 = AtomicU64::new(1_000_000);

fn clock() -> u64 {
    CLOCK.load(Ordering::SeqCst)
}

#[tokio::test]
async fn the_provider_token_is_reused_renewed_with_age_and_once_on_refusal() {
    let store = devices(&[DEV_A]).await;
    let fake = Fake::answering(vec![
        Ok((200, "")),
        Ok((200, "")),
        Ok((403, r#"{"reason":"ExpiredProviderToken"}"#)),
        Ok((200, "")),
        Ok((403, r#"{"reason":"InvalidProviderToken"}"#)),
        Ok((403, r#"{"reason":"InvalidProviderToken"}"#)),
    ]);
    let (diag, diags) = sink();
    let mut d = Deliverer::new(key(), fake.clone(), store, diag).with_clock(clock);
    let job = Job::Notify(notice("k", None));
    d.deliver(&job).await;
    d.deliver(&job).await;
    CLOCK.fetch_add(TOKEN_LIFETIME_S, Ordering::SeqCst);
    // Refused once: a new token, and the same request again.
    assert_eq!(d.deliver(&job).await.accepted, 1);
    // Refused twice: reported, not retried a third time.
    assert_eq!(d.deliver(&job).await.failed, 1);
    let auths: Vec<String> = fake.seen().into_iter().map(|(a, _)| a).collect();
    assert_eq!(auths.len(), 6);
    assert_eq!(auths[0], auths[1], "a young token is reused");
    assert_ne!(auths[1], auths[2], "an old one is replaced");
    assert_ne!(auths[2], auths[3], "a refused one is replaced");
    assert_eq!(part(&auths[2], 1)["iat"], json!(clock()));
    assert_eq!(codes(&diags), ["apns_refused"]);
}

#[tokio::test]
async fn an_unreachable_service_is_reported_and_no_device_is_forgotten() {
    let store = devices(&[DEV_A]).await;
    let fake = Fake::answering(vec![Err("connecting to apns: refused")]);
    let (diag, diags) = sink();
    let mut d = Deliverer::new(key(), fake, store.clone(), diag);
    let done = d.deliver(&Job::Withdraw("k".into(), Some(1))).await;
    assert_eq!((done.accepted, done.failed), (1, 1));
    assert_eq!(codes(&diags), ["apns_unreachable"]);
    assert_eq!(store.push_devices().await.unwrap().len(), 1);
}

#[tokio::test]
async fn no_devices_sends_nothing() {
    let fake = Fake::answering(vec![]);
    let (diag, diags) = sink();
    let mut d = Deliverer::new(key(), fake.clone(), devices(&[]).await, diag);
    assert_eq!(
        d.deliver(&Job::Notify(notice("k", None))).await,
        Delivered::default()
    );
    assert!(fake.seen().is_empty() && diags.lock().unwrap().is_empty());
}

#[tokio::test]
async fn calls_return_at_once_and_are_delivered_in_order() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let fake = Arc::new(Fake {
        sent: Some(tx),
        ..Fake::default()
    });
    let (diag, _) = sink();
    let push = ApnsPush::start(Deliverer::new(key(), fake, devices(&[DEV_A]).await, diag));
    let push: &dyn Push = &push;
    push.notify(notice("one", Some(1)));
    push.withdraw("one", None);
    let first = rx.recv().await.unwrap();
    let second = rx.recv().await.unwrap();
    assert_eq!((first.push_type, second.push_type), ("alert", "background"));
    assert!(second.body.contains(r#""withdraw":"one""#));
}

#[tokio::test]
async fn the_request_goes_out_over_http2_as_apns_expects() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(async move {
        let mut conn = h2::server::handshake(server_io).await.unwrap();
        let (request, mut respond) = conn.accept().await.unwrap().unwrap();
        // The connection is driven by accepting, until the client closes.
        tokio::spawn(async move { while let Some(Ok(_)) = conn.accept().await {} });
        let (parts, mut body) = request.into_parts();
        let mut got = Vec::new();
        while let Some(chunk) = body.data().await {
            let chunk = chunk.unwrap();
            let _ = body.flow_control().release_capacity(chunk.len());
            got.extend_from_slice(&chunk);
        }
        let answer = http::Response::builder().status(400).body(()).unwrap();
        let mut stream = respond.send_response(answer, false).unwrap();
        stream
            .send_data(Bytes::from_static(br#"{"reason":"BadDeviceToken"}"#), true)
            .unwrap();
        (parts, got)
    });
    let (diag, _) = sink();
    let send = handshake(client_io, diag).await.unwrap();
    let req = requests(&Job::Notify(notice("k", Some(2))), DEV_A).remove(0);
    let (status, body) = send_on(
        send,
        "api.sandbox.push.apple.com",
        "dev.mitzo.core",
        "jwt",
        &req,
        Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(
        classify(status, &body),
        Outcome::Refused(400, "BadDeviceToken".into())
    );
    let (parts, got) = server.await.unwrap();
    assert_eq!(parts.method, http::Method::POST);
    assert_eq!(parts.uri.path(), format!("/3/device/{DEV_A}"));
    let h = |n: &str| parts.headers[n].to_str().unwrap().to_owned();
    assert_eq!(h("authorization"), "bearer jwt");
    assert_eq!(h("apns-topic"), "dev.mitzo.core");
    assert_eq!(h("apns-push-type"), "alert");
    assert_eq!(h("apns-priority"), "10");
    assert_eq!(h("apns-collapse-id"), collapse_id("k"));
    assert!(h("apns-expiration").parse::<u64>().unwrap() > now_s());
    assert_eq!(String::from_utf8(got).unwrap(), req.body);
}

#[tokio::test]
async fn a_peer_that_never_answers_is_cut_off_at_the_limit() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let mut conn = h2::server::handshake(server_io).await.unwrap();
        // Takes requests and never answers them.
        let mut held = Vec::new();
        while let Some(Ok(r)) = conn.accept().await {
            held.push(r);
        }
    });
    let (diag, _) = sink();
    let send = handshake(client_io, diag).await.unwrap();
    let req = requests(&Job::Notify(notice("k", None)), DEV_A).remove(0);
    let started = std::time::Instant::now();
    let err = send_on(
        send,
        "api.sandbox.push.apple.com",
        "dev.mitzo.core",
        "jwt",
        &req,
        Duration::from_millis(200),
    )
    .await
    .unwrap_err();
    assert!(err.contains("did not answer"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn an_unreadable_store_is_told_apart_from_no_devices() {
    // A PostgreSQL store with nowhere to connect.
    let store = Arc::new(Logins::Postgres(crate::logins::PgLogins::new(
        "host=/nonexistent-socket-dir dbname=none user=none connect_timeout=1",
        Arc::new(|_| {}),
    )));
    let fake = Fake::answering(vec![]);
    let (diag, diags) = sink();
    let mut d = Deliverer::new(key(), fake.clone(), store, diag);
    let done = d.deliver(&Job::Notify(notice("k", None))).await;
    assert!(done.store_unavailable);
    assert_eq!((done.devices, done.failed), (0, 0));
    assert_eq!(codes(&diags), ["store_unavailable"]);
    assert!(fake.seen().is_empty());
}
