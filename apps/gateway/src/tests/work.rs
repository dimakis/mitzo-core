//! The pass-through to the work-item service, against a stub service on
//! loopback: only a signed-in device's requests, for the closed list of
//! operations, reach it, with the gateway's credential and the body
//! unchanged; its answer comes back unchanged; and a service that cannot be
//! reached, loses an answer or answers something that is not JSON is refused
//! in the gateway's own words.

use std::sync::Mutex as StdMutex;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::work_items::WorkItems;

const WORK_SECRET: &str = "work-secret";

/// One request the stub service received.
#[derive(Debug, Clone)]
struct Received {
    path: String,
    token: Option<String>,
    cookie: bool,
    body: Value,
}

/// What the stub does with a request for an operation.
#[derive(Clone, Copy)]
enum Answer {
    /// This status and JSON body.
    Json(u16, &'static str),
    /// This status and a body that is not JSON.
    Text(u16, &'static str),
    /// Reads the request, then closes the connection without answering.
    Drop,
}

struct StubService {
    addr: std::net::SocketAddr,
    received: Arc<StdMutex<Vec<Received>>>,
}

/// Reads one HTTP/1.1 request: its head, then `Content-Length` bytes.
async fn read_request(s: &mut tokio::net::TcpStream) -> Option<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = s.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8(buf[..head_end].to_vec()).ok()?;
    let len: usize = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buf.len() < head_end + len {
        let n = s.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Some((head, buf[head_end..head_end + len].to_vec()))
}

fn header_of(head: &str, name: &str) -> Option<String> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case(name)
            .then(|| v.trim().to_owned())
    })
}

impl StubService {
    /// A stub at `127.0.0.1:0` under `/svc`, answering `answer(operation)`.
    async fn start(answer: fn(&str) -> Answer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let received = Arc::new(StdMutex::new(Vec::new()));
        let rec = received.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                let rec = rec.clone();
                tokio::spawn(async move {
                    let Some((head, body)) = read_request(&mut s).await else {
                        return;
                    };
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split(' ').nth(1))
                        .unwrap_or_default()
                        .to_owned();
                    rec.lock().unwrap().push(Received {
                        path: path.clone(),
                        token: header_of(&head, "x-internal-token"),
                        cookie: header_of(&head, "cookie").is_some(),
                        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                    });
                    let op = path.strip_prefix("/svc/").unwrap_or(&path);
                    let (status, ctype, text) = match answer(op) {
                        Answer::Drop => return,
                        Answer::Json(s, t) => (s, "application/json", t),
                        Answer::Text(s, t) => (s, "text/plain", t),
                    };
                    let out = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                        text.len()
                    );
                    let _ = s.write_all(out.as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        Self { addr, received }
    }

    fn url(&self) -> String {
        format!("http://{}/svc/", self.addr)
    }

    fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

/// Today's service's answers, as the Work tab's stub has them.
fn todays(op: &str) -> Answer {
    match op {
        "items/get" => Answer::Json(200, r#"{"ok":true,"item":{"id":"s1","revision":"r1"}}"#),
        "items/update" => Answer::Json(
            409,
            r#"{"ok":false,"error":"Work item changed; read it again before updating"}"#,
        ),
        "items/edit" => Answer::Drop,
        "artifacts/read" => Answer::Text(200, "<html>not json</html>"),
        "artifacts/find" => Answer::Drop,
        _ => Answer::Json(404, r#"{"ok":false,"error":"Not found"}"#),
    }
}

fn rig_with(work: Option<WorkItems>) -> Rig {
    let mut rig = Rig::new();
    Arc::get_mut(&mut rig.app)
        .expect("the rig's app is not shared yet")
        .work_items = work;
    rig
}

async fn work(rig: &Rig, cookie: Option<&str>, op: &str, body: Value) -> (StatusCode, Value) {
    let (s, h, b) = rig
        .call(post(&format!("/api/work/{op}"), cookie, body))
        .await;
    assert_eq!(
        h.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    (s, b)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_in_read_passes_through_unchanged_with_the_gateways_credential() {
    let svc = StubService::start(todays).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let cookie = rig.sign_in().await;
    let (s, b) = work(&rig, Some(&cookie), "items/get", json!({"itemId": "s1"})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        b,
        json!({"ok": true, "item": {"id": "s1", "revision": "r1"}})
    );
    let got = svc.received();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, "/svc/items/get");
    assert_eq!(got[0].token.as_deref(), Some(WORK_SECRET));
    assert!(!got[0].cookie, "the device's cookie is not forwarded");
    assert_eq!(got[0].body, json!({"itemId": "s1"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_services_refusal_comes_back_with_its_status_and_words() {
    let svc = StubService::start(todays).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let cookie = rig.sign_in().await;
    let update =
        json!({"itemId": "s1", "requestId": "r", "expectedRevision": "a".repeat(64), "note": "n"});
    let (s, b) = work(&rig, Some(&cookie), "items/update", update.clone()).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        b["error"],
        "Work item changed; read it again before updating"
    );
    assert_eq!(svc.received()[0].body, update);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_login_or_from_another_origin_nothing_reaches_the_service() {
    let svc = StubService::start(todays).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let (s, b) = work(&rig, None, "items/get", json!({"itemId": "s1"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert_eq!(gateway_code(&b), "not_signed_in");

    let cookie = rig.sign_in().await;
    let req = Request::post("/api/work/items/get")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "mitzo.example")
        .header(header::ORIGIN, "https://elsewhere.example")
        .body(Body::from(r#"{"itemId":"s1"}"#))
        .unwrap();
    let (s, _, b) = rig.call(req).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(gateway_code(&b), "forbidden_origin");
    assert!(svc.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_closed_list_of_operations_and_a_json_object_are_forwarded() {
    let svc = StubService::start(todays).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let cookie = rig.sign_in().await;
    for op in [
        "items/delete",
        "items",
        "items/get/x",
        "artifacts/save",
        "..%2Fadmin",
    ] {
        let (s, b) = work(&rig, Some(&cookie), op, json!({})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{op}");
        assert_eq!(gateway_code(&b), "bad_request");
    }
    let (s, _) = work(&rig, Some(&cookie), "items/get", json!(["s1"])).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(svc.received().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_service_configured_or_none_listening_is_unavailable() {
    let rig = rig_with(None);
    let cookie = rig.sign_in().await;
    let (s, b) = work(&rig, Some(&cookie), "items/get", json!({"itemId": "s1"})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(gateway_code(&b), "work_items_unavailable");

    // A port nobody listens on.
    let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = gone.local_addr().unwrap();
    drop(gone);
    let rig = rig_with(Some(
        WorkItems::new(&format!("http://{addr}"), WORK_SECRET).unwrap(),
    ));
    let cookie = rig.sign_in().await;
    let (s, b) = work(&rig, Some(&cookie), "items/edit", json!({"itemId": "s1"})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    // Nothing was sent, so even a write is plainly unavailable.
    assert_eq!(gateway_code(&b), "work_items_unavailable");
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.stage == "work_items" && d.code == "unreachable")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_is_unknown_for_a_write_and_unavailable_for_a_read() {
    let svc = StubService::start(todays).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let cookie = rig.sign_in().await;
    let (s, b) = work(&rig, Some(&cookie), "items/edit", json!({"itemId": "s1"})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(gateway_code(&b), "outcome_unknown");
    let (_, b) = work(
        &rig,
        Some(&cookie),
        "artifacts/find",
        json!({"itemId": "s1"}),
    )
    .await;
    assert_eq!(gateway_code(&b), "work_items_unavailable");
    assert_eq!(svc.received().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_not_json_is_refused_and_reported() {
    let svc = StubService::start(todays).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let cookie = rig.sign_in().await;
    let (s, b) = work(&rig, Some(&cookie), "artifacts/read", json!({"id": "a"})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(gateway_code(&b), "work_items_unavailable");
    assert!(
        rig.diags
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.stage == "work_items" && d.code == "unreadable_answer")
    );
}

/// A service behind something that answers every request with a page that
/// is not JSON, after the service may have acted on it.
fn not_json(_: &str) -> Answer {
    Answer::Text(200, "<html>proxy error</html>")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_answered_with_something_not_json_is_unknown_not_unwritten() {
    let svc = StubService::start(not_json).await;
    let rig = rig_with(Some(WorkItems::new(&svc.url(), WORK_SECRET).unwrap()));
    let cookie = rig.sign_in().await;
    for op in ["items/edit", "items/update"] {
        let (s, b) = work(&rig, Some(&cookie), op, json!({"itemId": "s1"})).await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{op}");
        // It may have been applied: the device sends it again, unchanged.
        assert_eq!(gateway_code(&b), "outcome_unknown", "{op}");
    }
    for op in [
        "items/get",
        "items/list",
        "artifacts/find",
        "artifacts/read",
    ] {
        let (_, b) = work(&rig, Some(&cookie), op, json!({"itemId": "s1"})).await;
        assert_eq!(gateway_code(&b), "work_items_unavailable", "{op}");
    }
    assert_eq!(svc.received().len(), 6);
}
