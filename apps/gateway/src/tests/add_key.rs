//! Slice 24 (docs/app.md section 9): adding an API key from a signed-in
//! device, through the gateway's route against the real kernel, which keeps
//! its accounts in files as the daemon does. No model is called, and every
//! key here is made up as the test runs.
//!
//! The gateway reaches the kernel through a [`Wire`], which counts the keys
//! that are sent and can hold or lose the answer to one.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use mitzo_client_transport::account::AddKeyParams;
use mitzo_kernel::ports::{Account, Manifest};
use mitzo_kernel::record::Digest as KDigest;
use mitzo_kerneld::custodian::FileCustodian;
use mitzo_kerneld::daemon::system_clock;

use super::backends::{Gateway, HARNESS, Kerneld, MODEL, kernel_config};
use super::*;
use crate::add_key::AddKeys;
use crate::kernel::{AddKeyError, Connector, GatewayCode, Status};
use crate::key_tries::KeyTries;
use crate::logins::{Check, token_digest};
use crate::push::{Notice, Recorded, RecordingPush};
use crate::secret_form::FORM_HEADER;

const PATH: &str = "/api/accounts/add-key";
const KIND: &str = "anthropic-api-key";

/// A key in the form of an Anthropic one, made up now.
fn made_up_key() -> String {
    let mut raw = [0u8; 30];
    mitzo_crypto_provider::rand::fill(&mut raw).unwrap();
    format!("sk-ant-api03-{}", URL_SAFE_NO_PAD.encode(raw))
}

/// The gateway's connections to the kernel: what of them a test controls.
#[derive(Default)]
struct Wire {
    /// How many keys the gateway sent.
    sent: AtomicU64,
    /// While set, the answer to a key is not passed on.
    hold: AtomicBool,
    /// If set, the kernel's answer to a key is lost: its connection closes
    /// instead.
    lose: AtomicBool,
}

impl Wire {
    fn sent(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }

    /// Passes on each line that `from` says to `to` for as long as `each`
    /// agrees, and then closes both.
    fn pass(
        from: UnixStream,
        mut to: UnixStream,
        mut each: impl FnMut(&[u8]) -> bool + Send + 'static,
    ) {
        std::thread::spawn(move || {
            let mut from = BufReader::new(from);
            let mut line = Vec::new();
            while let Ok(n) = from.read_until(b'\n', &mut line) {
                if n == 0 || !each(&line) || to.write_all(&line).is_err() {
                    break;
                }
                line.clear();
            }
            for s in [from.get_ref(), &to] {
                // It may be closed already.
                let _ = s.shutdown(Shutdown::Both);
            }
        });
    }

    fn connector(self: &Arc<Self>, k: &Kerneld) -> Connector {
        let (server, wire) = (k.daemon.server().clone(), self.clone());
        Arc::new(move || {
            let (gateway, near) = UnixStream::pair()?;
            let (far, kernel) = UnixStream::pair()?;
            server.attach(kernel)?;
            // The ID of the request that holds the key. The gateway's
            // subscription is on this connection too, so what the kernel
            // says next need not be the answer to the key.
            let asked = Arc::new(Mutex::new(None));
            let (w, a) = (wire.clone(), asked.clone());
            Self::pass(near.try_clone()?, far.try_clone()?, move |line| {
                if holds(line, b"account.add_key") {
                    *a.lock().unwrap() = id_of(line);
                    w.sent.fetch_add(1, Ordering::SeqCst);
                }
                true
            });
            let w = wire.clone();
            Self::pass(far, near, move |line| {
                let id = id_of(line);
                if id.is_none() || *asked.lock().unwrap() != id {
                    return true;
                }
                while w.hold.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                !w.lose.load(Ordering::SeqCst)
            });
            Ok(gateway)
        })
    }
}

/// The ID of a request or an answer. A notification has none.
fn id_of(line: &[u8]) -> Option<Value> {
    let message: Value = serde_json::from_slice(line).ok()?;
    message.get("id").cloned()
}

/// Whether `all` has `part` in it.
fn holds(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
}

/// Every file under `dir`, with what is in it.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let kind = e.file_type().unwrap();
        if kind.is_dir() {
            out.extend(files(&e.path()));
        } else if kind.is_file() {
            out.insert(e.path(), std::fs::read(e.path()).unwrap());
        }
    }
    out
}

struct Rig {
    // First, so that the gateway stops before the kernel.
    gw: Gateway,
    k: Kerneld,
    wire: Arc<Wire>,
    push: Arc<RecordingPush>,
    /// Every diagnostic of the gateway and of the kernel, and every answer
    /// a device got.
    said: Arc<Mutex<Vec<String>>>,
}

impl Front for Rig {
    fn app(&self) -> &Arc<App> {
        &self.gw.app
    }
}

impl Rig {
    /// The kernel with its accounts in files, and none yet.
    fn new() -> Self {
        Self::start(Some(FileCustodian::system))
    }

    fn start(custodian: Option<fn(&Path) -> FileCustodian>) -> Self {
        let mut kernel = kernel_config();
        let old = &kernel.manifests[HARNESS];
        let manifest = Manifest::new(
            KDigest::of(b"manifest"),
            BTreeMap::from([(KIND.to_owned(), BTreeSet::from([MODEL.to_owned()]))]),
            old.capabilities(),
            old.tools().clone(),
            600_000,
        );
        kernel.manifests.insert(HARNESS.to_owned(), manifest);
        if custodian.is_some() {
            kernel.accounts.clear();
        }
        let said = Arc::new(Mutex::new(Vec::new()));
        let (a, b) = (said.clone(), said.clone());
        let k = Kerneld::start_with(
            HubConfig::default(),
            system_clock(),
            kernel,
            custodian,
            Arc::new(move |d| a.lock().unwrap().push(format!("{d:?}"))),
        );
        let wire = Arc::new(Wire::default());
        // Longer than a slow disk takes to save a key.
        let timing = Timing {
            deadline: WAIT,
            ..TIMING
        };
        let diag: DiagnosticSink = Arc::new(move |d| b.lock().unwrap().push(format!("{d:?}")));
        let mut gw = Gateway::over(&k, wire.connector(&k), timing, false, diag);
        let push = Arc::new(RecordingPush::new());
        Arc::get_mut(&mut gw.app)
            .expect("nothing else has the application yet")
            .add_keys = AddKeys::new(Arc::new(KeyTries::memory()), push.clone());
        Self {
            gw,
            k,
            wire,
            push,
            said,
        }
    }

    async fn sign_in_as(&self, device: &str) -> String {
        let body = json!({"passphrase": PASSPHRASE, "device": device});
        let (s, h, _) = self.call(post("/api/sign-in", None, body)).await;
        assert_eq!(s, StatusCode::OK);
        let cookie = h[header::SET_COOKIE].to_str().unwrap();
        cookie.split(';').next().unwrap().to_owned()
    }

    fn login(&self, cookie: &str) -> i64 {
        match self.gw.memory().check(cookie.split_once('=').unwrap().1) {
            Check::Live(l) => l.id,
            other => panic!("{other:?}"),
        }
    }

    /// A request, its answer noted.
    async fn ask(&self, req: Request<Body>) -> (StatusCode, Value) {
        let (s, h, b) = self.call(req).await;
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(h[header::X_FRAME_OPTIONS], "DENY");
        self.said.lock().unwrap().push(format!("{h:?} {b}"));
        (s, b)
    }

    async fn get(&self, cookie: &str, path: &str) -> (StatusCode, Value) {
        let req = Request::get(path).header(header::COOKIE, cookie);
        self.ask(req.body(Body::empty()).unwrap()).await
    }

    /// The token of a new form.
    async fn form(&self, cookie: &str) -> String {
        let (s, b) = self.get(cookie, PATH).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["form"].as_str().unwrap().to_owned()
    }

    /// Submits `body` as the page does.
    async fn add(&self, cookie: &str, body: Value) -> (StatusCode, Value) {
        let form = self.form(cookie).await;
        self.ask(submit(cookie, &form, body.to_string())).await
    }

    async fn tries(&self, cookie: &str) -> Vec<Value> {
        let (s, b) = self.get(cookie, "/api/accounts/key-tries").await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["tries"].as_array().unwrap().clone()
    }

    /// Each try's answer, newest first.
    async fn answers(&self, cookie: &str) -> Vec<String> {
        let tries = self.tries(cookie).await;
        tries
            .iter()
            .map(|t| t["answer"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The accounts' names, as the kernel lists them.
    async fn accounts(&self, cookie: &str) -> Vec<String> {
        let (s, b) = self.get(cookie, "/api/accounts").await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let l = b["result"]["accounts"].as_array().unwrap().iter();
        l.map(|a| a["label"].as_str().unwrap().to_owned()).collect()
    }

    /// The account's file.
    fn saved(&self, label: &str) -> PathBuf {
        self.k.dir.path().join(format!("accounts/{label}.json"))
    }
}

/// The page's own submit.
fn submit(cookie: &str, form: &str, body: String) -> Request<Body> {
    Request::post(PATH)
        .header(header::HOST, "gateway.example")
        .header(header::ORIGIN, "https://gateway.example")
        .header("sec-fetch-site", "same-origin")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie)
        .header(FORM_HEADER, form)
        .body(Body::from(body))
        .unwrap()
}

fn key_form(label: &str, value: &str) -> Value {
    json!({"label": label, "kind": KIND, "value": value})
}

/// A key is added with one request, which the kernel's custodian keeps as
/// added by a client. The try is recorded, and the owner's other devices are
/// told: by a notification, on their open stream, and in what they read next,
/// until the owner has seen it there.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_added_and_the_other_devices_are_told() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in_as("laptop").await;
    let mut on_phone = rig.events(Some(&phone), "start", None).await;
    let mut on_laptop = rig.events(Some(&laptop), "start", None).await;
    // Both streams are open.
    on_phone.next().await.unwrap();
    on_laptop.next().await.unwrap();

    let (s, b) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!(rig.wire.sent(), 1);
    let (_, l) = rig.get(&laptop, "/api/accounts").await;
    let a = &l["result"]["accounts"][0];
    // The answer names the credential that the accounts read shows.
    let id = &a["credential"];
    assert!(id.is_string(), "{a}");
    assert_eq!(
        (s, b),
        (
            StatusCode::OK,
            json!({"result": {"ready": true, "credential": id}})
        )
    );
    assert_eq!(
        (&a["label"], &a["kind"], &a["state"], &a["added_by"]),
        (
            &json!("work"),
            &json!(KIND),
            &json!("usable"),
            &json!("client")
        )
    );

    let t = &rig.tries(&laptop).await[0];
    let id = t["id"].as_i64().unwrap();
    assert!(t["at"].is_i64());
    assert_eq!(
        *t,
        json!({
            "id": id, "at": t["at"], "device": "phone", "this": false, "label": "work",
            "kind": KIND, "answer": "added", "unseen": true,
        })
    );
    let here = &rig.tries(&phone).await[0];
    assert_eq!(
        (&here["this"], &here["unseen"]),
        (&json!(true), &json!(false))
    );
    let notice = Notice {
        key: format!("account_key:{id}"),
        kind: "api_key_added".into(),
        chat: "work, from phone".into(),
        path: "/accounts".into(),
        badge: None,
    };
    assert_eq!(
        rig.push.calls(),
        [Recorded::NotifyOthers(notice, rig.login(&phone))]
    );
    loop {
        let e = on_laptop.next().await.expect("the stream is open");
        if e.event == "accounts" {
            assert_eq!((e.data.as_str(), e.id), ("{}", None));
            break;
        }
    }

    let seen = post(
        "/api/accounts/key-tries/seen",
        Some(&laptop),
        json!({"ids": [id]}),
    );
    assert_eq!(rig.ask(seen).await.0, StatusCode::OK);
    assert_eq!(rig.tries(&laptop).await[0]["unseen"], false);

    // The device it was added on is not told of its own.
    let (s, _) = rig
        .ask(post("/api/sign-out", Some(&phone), json!({})))
        .await;
    assert_eq!(s, StatusCode::OK);
    while let Some(e) = on_phone.next().await {
        assert_ne!(e.event, "accounts");
    }
}

/// Only a page of this origin, on a device that is signed in, with its
/// login's own unused token, gets a key as far as the kernel.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_owners_own_submit_reaches_the_kernel() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in_as("laptop").await;
    let gone = rig.sign_in_as("old").await;
    let old_form = rig.form(&gone).await;
    rig.gw.memory().expire(rig.login(&gone));
    let body = key_form("work", &made_up_key()).to_string();
    let form = rig.form(&phone).await;
    let good = || submit(&phone, &form, body.clone());
    let with = |name: &'static str, value: Option<&str>| {
        let mut r = good();
        r.headers_mut().remove(name);
        if let Some(v) = value {
            r.headers_mut().insert(name, v.parse().unwrap());
        }
        r
    };
    let theirs = rig.form(&laptop).await;
    let refused = [
        (with("cookie", None), "not_signed_in"),
        (with("cookie", Some("mitzo_login=forged")), "not_signed_in"),
        (submit(&gone, &old_form, body.clone()), "login_expired"),
        (with("origin", None), "forbidden_origin"),
        (with("origin", Some("null")), "forbidden_origin"),
        (
            with("origin", Some("https://elsewhere.example")),
            "forbidden_origin",
        ),
        (
            with("sec-fetch-site", Some("cross-site")),
            "forbidden_origin",
        ),
        (
            with("sec-fetch-site", Some("same-site")),
            "forbidden_origin",
        ),
        (with("sec-fetch-site", Some("none")), "forbidden_origin"),
        (with(FORM_HEADER, None), "forbidden_origin"),
        (with(FORM_HEADER, Some("made-up")), "forbidden_origin"),
        (with(FORM_HEADER, Some(&theirs)), "forbidden_origin"),
        // What a form of another page can send without asking first.
        (with("content-type", Some("text/plain")), "bad_request"),
    ];
    for (req, code) in refused {
        let what = format!("{:?}", req.headers());
        let (s, b) = rig.ask(req).await;
        assert!(s.is_client_error(), "{what}");
        assert_eq!(gateway_code(&b), code, "{what}");
    }
    // Nor does a page elsewhere get a token to send.
    for (name, value) in [
        ("sec-fetch-site", "cross-site"),
        ("origin", "https://elsewhere.example"),
    ] {
        let req = Request::get(PATH)
            .header(header::HOST, "gateway.example")
            .header(header::COOKIE, &phone)
            .header(name, value);
        let (_, b) = rig.ask(req.body(Body::empty()).unwrap()).await;
        assert_eq!(gateway_code(&b), "forbidden_origin", "{name}");
    }
    let (s, _, _) = rig
        .call(Request::get(PATH).body(Body::empty()).unwrap())
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // The gateway's other ways to the kernel do not carry the call.
    let as_command = json!({"id": "c1", "owner": "owner", "generation": 1,
        "command": {"type": "account.add_key", "label": "work", "kind": KIND, "value": "x"}});
    let (_, b) = rig
        .ask(post("/api/command", Some(&phone), as_command))
        .await;
    assert_eq!(gateway_code(&b), "bad_request");

    assert_eq!(rig.wire.sent(), 0);
    assert!(rig.tries(&phone).await.is_empty());
    assert!(rig.accounts(&phone).await.is_empty());

    // The refusals did not use the form up. Sent twice, it adds the key
    // once, and the repeat does not say that nothing was saved.
    let (s, b) = rig.ask(good()).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let (s, b) = rig.ask(good()).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "outcome_unknown")
    );
    assert_eq!(rig.wire.sent(), 1);
}

/// What the kernel refuses comes back as its refusal. A name that is taken
/// leaves the account under it alone, and a provider's address is not taken
/// from a device.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_is_the_kernels_and_changes_nothing() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in_as("laptop").await;
    let key = made_up_key();
    assert_eq!(
        rig.add(&phone, key_form("work", &key)).await.0,
        StatusCode::OK
    );
    let before = std::fs::read(rig.saved("work")).unwrap();
    let told = rig.push.calls().len();

    let (s, b) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(b, json!({"refused": {"code": "label_in_use"}}));
    assert_eq!(std::fs::read(rig.saved("work")).unwrap(), before);

    let mut openai = key_form("other", &made_up_key());
    openai["kind"] = json!("openai-api-key");
    let mut address = key_form("other", &made_up_key());
    address["base_url"] = json!("https://elsewhere.example");
    let mut subscription = key_form("other", &made_up_key());
    subscription["kind"] = json!("anthropic-oauth");
    let mut pasted = key_form("other", &key);
    pasted["label"] = json!(key);
    let mut half = key_form("other", &key);
    half["label"] = json!(key[20..40].trim_start_matches('.'));
    for (body, member) in [
        (openai, Some("value")),
        (address, None),
        (subscription, Some("kind")),
        (key_form("a name", &key), Some("label")),
        (key_form("other", ""), Some("value")),
        (pasted, Some("label")),
        (half, Some("label")),
        (key_form("Sk-of-mine", &key), Some("label")),
    ] {
        let (s, b) = rig.add(&phone, body).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{member:?}");
        assert_eq!(b["refused"]["code"], "invalid", "{member:?}");
        assert_eq!(b["refused"]["member"].as_str(), member);
    }
    assert_eq!(rig.accounts(&phone).await, ["work"]);

    // Each is in the record, with only what was a name or a kind.
    let tries = rig.tries(&laptop).await;
    let kept: Vec<_> = tries
        .iter()
        .rev()
        .map(|t| {
            (
                t["label"].as_str(),
                t["kind"].as_str(),
                t["answer"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kept,
        [
            (Some("work"), Some(KIND), "added"),
            (Some("work"), Some(KIND), "label_in_use"),
            (Some("other"), Some("openai-api-key"), "invalid"),
            (None, Some(KIND), "invalid"),
            (Some("other"), None, "invalid"),
            (None, Some(KIND), "invalid"),
            (Some("other"), Some(KIND), "invalid"),
            (None, Some(KIND), "invalid"),
            (None, Some(KIND), "invalid"),
            (None, Some(KIND), "invalid"),
        ]
    );
    // A refused try saved nothing, so there is nothing to tell.
    assert_eq!(rig.push.calls().len(), told);
}

/// The kernel saves the key and its answer is lost: the gateway says that
/// the outcome is unknown, never sends the key again, and tells the other
/// devices that it may have been added.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_is_unknown_and_the_key_is_not_sent_again() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    rig.wire.lose.store(true, Ordering::SeqCst);
    let (s, b) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "outcome_unknown")
    );
    assert_eq!(rig.wire.sent(), 1);
    assert_eq!(rig.answers(&phone).await, ["no_answer"]);
    match &rig.push.calls()[..] {
        [Recorded::NotifyOthers(n, _)] => assert_eq!(n.kind, "api_key_may_be_added"),
        other => panic!("{other:?}"),
    }
    // The owner reads the accounts, and it is there.
    assert_eq!(rig.accounts(&phone).await, ["work"]);

    // Trying again is safe: the name is taken, and the first key stays.
    rig.wire.lose.store(false, Ordering::SeqCst);
    let before = std::fs::read(rig.saved("work")).unwrap();
    let (s, _) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(std::fs::read(rig.saved("work")).unwrap(), before);
}

/// The device goes away while the kernel is asked. The try still gets its
/// answer in the record, and the other devices are told.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_goes_away_leaves_a_whole_record() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let form = rig.form(&phone).await;
    rig.wire.hold.store(true, Ordering::SeqCst);
    let body = key_form("work", &made_up_key()).to_string();
    let asking = tokio::spawn(router(rig.gw.app.clone()).oneshot(submit(&phone, &form, body)));
    let soon = tokio::time::Instant::now() + WAIT;
    let in_time = async || {
        assert!(tokio::time::Instant::now() < soon);
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    while rig.wire.sent() == 0 {
        in_time().await;
    }
    assert_eq!(rig.answers(&phone).await, ["asked"]);
    asking.abort();
    assert!(asking.await.unwrap_err().is_cancelled());
    assert!(rig.push.calls().is_empty());

    rig.wire.hold.store(false, Ordering::SeqCst);
    while rig.push.calls().is_empty() {
        in_time().await;
    }
    assert_eq!(rig.answers(&phone).await, ["added"]);
}

/// A key is not sent when its try cannot be recorded, or when the kernel
/// cannot be reached; and the answer says so, which leaves nothing open.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_not_sent_is_said_to_be() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    rig.gw.app.add_keys.tries.set_unavailable(true);
    let (s, b) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    );
    let (_, b) = rig.get(&phone, "/api/accounts/key-tries").await;
    assert_eq!(gateway_code(&b), "store_unavailable");
    assert_eq!(rig.wire.sent(), 0);

    rig.gw.app.add_keys.tries.set_unavailable(false);
    let server = rig.k.daemon.server();
    server.shutdown(Duration::from_millis(100));
    // The wire passes the end of the connection on a moment later. A key
    // that is sent before the gateway has noticed is on its way, and what
    // became of it is not known.
    let mut status = rig.gw.app.kernel.status();
    let gone = status.wait_for(|s| matches!(s, Status::Unreachable { .. }));
    let noticed = tokio::time::timeout(WAIT, gone).await;
    noticed.expect("the gateway notices").unwrap();
    let (s, b) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "kernel_unreachable")
    );
    assert_eq!(rig.wire.sent(), 0);
    assert_eq!(rig.answers(&phone).await, ["not_sent"]);
    assert!(rig.push.calls().is_empty());
}

/// The connection still looks open, and what is written to it fails. The
/// kernel never has the whole line, so it has saved nothing.
#[test]
fn a_key_that_could_not_be_written_was_not_sent() {
    let (ours, kernel) = UnixStream::pair().unwrap();
    let cut = ours.try_clone().unwrap();
    let answers = std::thread::spawn(move || {
        let mut kernel = BufReader::new(kernel);
        let mut line = Vec::new();
        kernel.read_until(b'\n', &mut line).unwrap();
        // From here on the gateway can read and cannot write.
        cut.shutdown(Shutdown::Write).unwrap();
        let result = json!({"caller": "owner", "owner": "o", "generation": 1});
        let answer = json!({"jsonrpc": "2.0", "id": id_of(&line), "result": result});
        writeln!(kernel.get_mut(), "{answer}").unwrap();
        // Kept, so that the connection stays open.
        kernel
    });
    let once = Mutex::new(Some(ours));
    let connect: Connector = Arc::new(move || Ok(once.lock().unwrap().take().unwrap()));
    let gateway = Kernel::with_timing(connect, OWNER_SECRET.into(), Arc::new(|_| {}), TIMING);
    let key = AddKeyParams::decode(key_form("work", &made_up_key())).unwrap();
    assert_eq!(
        gateway.add_key(&key).unwrap_err(),
        AddKeyError::NotSent(GatewayCode::KernelUnreachable)
    );
    drop(answers.join().unwrap());
}

/// Saved and not usable yet is an answer, not a refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_saved_key_that_is_not_ready_is_said_to_be_saved() {
    let rig = Rig::start(None);
    rig.k.backend.script(|sc| {
        sc.accounts.insert("old".into(), Account::usable(KIND));
        sc.status_fails = true;
    });
    let phone = rig.sign_in().await;
    let (s, b) = rig.add(&phone, key_form("work", &made_up_key())).await;
    assert_eq!((s, &b["result"]["ready"]), (StatusCode::OK, &json!(false)));
    assert!(b["result"]["credential"].is_string(), "{b}");
    assert_eq!(rig.answers(&phone).await, ["added_not_ready"]);
}

/// After keys that were added, refused, pasted in the wrong place, cut
/// short, sent with too much, and added with the answer lost, no key, and no
/// part or digest of one, is in anything the gateway or the kernel said,
/// answered, notified or kept, but for the custodian's own file of each
/// account.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_in_its_custodians_file_and_nowhere_else() {
    let rig = Rig::new();
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in_as("laptop").await;
    let mut stream = rig.events(Some(&laptop), "start", None).await;
    let mut keys = Vec::new();
    let mut key = || {
        keys.push(made_up_key());
        keys.last().unwrap().clone()
    };

    let kept = key();
    let lost = key();
    let (s, _) = rig.add(&phone, key_form("kept", &kept)).await;
    assert_eq!(s, StatusCode::OK);
    rig.wire.lose.store(true, Ordering::SeqCst);
    let (s, _) = rig.add(&phone, key_form("lost", &lost)).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    rig.wire.lose.store(false, Ordering::SeqCst);

    let mut refused = vec![key_form("kept", &key()).to_string()];
    let mut form = |member: &str| {
        let mut f = key_form("x", &key());
        f[member] = json!(key());
        f.to_string()
    };
    refused.extend(["label", "kind", "models", "base_url", "value"].map(&mut form));
    // The key in the name and nowhere else, and as the name of a member.
    refused.push(json!({"label": key(), "kind": KIND, "value": ""}).to_string());
    refused.push(json!({key(): 1}).to_string());
    refused.push(json!(key()).to_string());
    refused.push(format!(
        r#"{{"label":"x","kind":"{KIND}","value":"{}"#,
        key()
    ));
    refused.push(key());
    refused.push(key_form("x", &format!("{}\n", key())).to_string());
    refused.push(key_form("x", &format!("{}{}", key(), "a".repeat(70_000))).to_string());
    let mut added = 2;
    for body in refused {
        let form = rig.form(&phone).await;
        let (s, b) = rig.ask(submit(&phone, &form, body)).await;
        // One of them is a good form with only its key in it.
        added += usize::from(s == StatusCode::OK);
        assert!(s == StatusCode::OK || b["refused"].is_object(), "{b}");
    }
    assert_eq!(added, 3);
    // Sent where a command goes, and to the wrong page of this one.
    let command = json!({"type": "account.add_key", "value": key()});
    let (_, b) = rig.ask(post("/api/command", Some(&phone), command)).await;
    assert_eq!(gateway_code(&b), "bad_request");
    let no_form = submit(&phone, "none", key_form("x", &key()).to_string());
    rig.ask(no_form).await;

    // What each device reads after.
    for cookie in [&phone, &laptop] {
        rig.tries(cookie).await;
        rig.accounts(cookie).await;
    }
    let mut heard = String::new();
    for _ in 0..3 {
        while let Some(e) = stream.next().await {
            heard.push_str(&format!("{e:?}"));
            if e.event == "accounts" {
                break;
            }
        }
    }

    let said = rig.said.lock().unwrap().join("\n");
    assert!(said.contains("the connection closed before the answer"));
    let stored = format!("{:?}", rig.gw.app.add_keys.tries);
    assert!(stored.contains("kept"), "the record is what is searched");
    let mut places: Vec<(String, Vec<u8>)> = vec![
        ("what was said and answered".into(), said.into_bytes()),
        ("the stream".into(), heard.into_bytes()),
        ("the record".into(), stored.into_bytes()),
        (
            "the notifications".into(),
            format!("{:?}", rig.push.calls()).into_bytes(),
        ),
        ("the log".into(), serde_json::to_vec(&rig.k.log()).unwrap()),
    ];
    let mut own = 0;
    for (path, bytes) in files(rig.k.dir.path()) {
        if path.parent() == Some(&rig.k.dir.path().join("accounts")) {
            own += keys.iter().filter(|k| holds(&bytes, k.as_bytes())).count();
        } else {
            places.push((path.display().to_string(), bytes));
        }
    }
    assert_eq!(own, 3, "each added key is in a file of its own");
    // Every 8 characters of the part that is only one key's, and the start
    // of its digest in each form.
    let mut marks: BTreeMap<usize, HashSet<Vec<u8>>> = BTreeMap::new();
    for k in &keys {
        let own = &k.as_bytes()["sk-ant-api03-".len()..];
        let parts = own.windows(8).map(<[u8]>::to_vec);
        marks.entry(8).or_default().extend(parts);
        let sum = token_digest(k);
        let hex: String = sum.iter().map(|b| format!("{b:02x}")).collect();
        let of = [hex, STANDARD.encode(sum), URL_SAFE_NO_PAD.encode(sum)];
        let starts = of.map(|d| d.as_bytes()[..20].to_vec());
        marks.entry(20).or_default().extend(starts);
    }
    for (place, bytes) in &places {
        for (len, marks) in &marks {
            let found = bytes.windows(*len).find(|w| marks.contains(*w));
            assert!(found.is_none(), "{place} has a part of a key or its digest");
        }
    }
}
