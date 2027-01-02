//! Push delivery through the Apple Push Notification service (APNs), to the
//! phone shell (application spec, sections 4.10 and 5.3).
//!
//! [`ApnsPush`] implements [`Push`]: a call queues a job and returns; one
//! task delivers the jobs in order to every registered device
//! ([`Logins::push_devices`]). Authentication is token-based: a provider
//! token (a JWT signed with ES256) made from the owner's signing key, which
//! he downloads from Apple and places in a file only he can read. The key is
//! read once at start-up and never leaves the gateway.
//!
//! - **notify** sends an alert: the item's kind as the title, the chat's
//!   name as the body, and the item's key and client route as data. Its
//!   collapse ID is derived from the key, so a repeat replaces the shown
//!   notification. A waiting approval's alert also lets the phone fetch the
//!   request before it is shown ([`APPROVAL_CATEGORY`]); the request itself
//!   is never sent through Apple.
//! - **withdraw** sends a background push carrying only the key, which the
//!   shell uses to remove the delivered notification, and, with a badge, a
//!   second push that only sets the icon's count. A background push may be
//!   delayed or dropped by the phone; the shell also clears what it shows
//!   when the client opens.
//!
//! A device the service calls unregistered is forgotten. Every other failure
//! is a diagnostic with stage `push_deliver` and a stable code; none reaches
//! the caller.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use mitzo_crypto_provider::digest::sha256;
use mitzo_crypto_provider::sign::Es256Key;
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use crate::logins::{Logins, PushDevice};
use crate::needs_you::ItemKind;
use crate::push::{Notice, Push};
use crate::{Diagnostic, DiagnosticSink};

/// How many jobs may wait. Past it a call is dropped and reported.
const QUEUE: usize = 256;

/// How long a provider token is used. Apple accepts one for an hour and
/// refuses a new one more often than every twenty minutes.
const TOKEN_LIFETIME_S: u64 = 50 * 60;

/// How long APNs keeps an alert for a phone that is offline.
const ALERT_KEPT_S: u64 = 24 * 60 * 60;

/// How long APNs keeps a withdrawal or a count.
const WITHDRAW_KEPT_S: u64 = 60 * 60;

/// The most bytes of an APNs answer read.
const ANSWER_MAX: usize = 4096;

/// The longest a new connection (TCP, TLS, HTTP/2) may take to be ready.
const CONNECT_LIMIT: Duration = Duration::from_secs(20);

/// The longest one request may take, from readiness to the answer's end.
const SEND_LIMIT: Duration = Duration::from_secs(30);

/// Which APNs the shell's build is registered with: `development` for a
/// build installed from Xcode, `production` for TestFlight and the App Store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Environment {
    /// `api.sandbox.push.apple.com`.
    Development,
    /// `api.push.apple.com`.
    Production,
}

impl Environment {
    /// The service's host.
    pub fn host(self) -> &'static str {
        match self {
            Self::Development => "api.sandbox.push.apple.com",
            Self::Production => "api.push.apple.com",
        }
    }
}

/// The owner's APNs signing key, with its key ID and team ID.
pub struct ProviderKey {
    pair: Es256Key,
    key_id: String,
    team_id: String,
}

impl std::fmt::Debug for ProviderKey {
    /// The key itself is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderKey")
            .field("key_id", &self.key_id)
            .field("team_id", &self.team_id)
            .finish_non_exhaustive()
    }
}

fn apple_id(what: &str, v: &str) -> Result<String, String> {
    if v.len() == 10
        && v.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        Ok(v.to_owned())
    } else {
        Err(format!(
            "push.apns.{what} is ten capital letters and digits, as Apple shows it"
        ))
    }
}

/// The PEM lines around a PKCS #8 key. Written in parts so that no secret
/// scanner takes this source for a key.
pub const PEM_BEGIN: &str = concat!("-----BEGIN ", "PRIVATE ", "KEY-----");
/// See [`PEM_BEGIN`].
pub const PEM_END: &str = concat!("-----END ", "PRIVATE ", "KEY-----");

impl ProviderKey {
    /// The key from Apple's `.p8` file (PEM, PKCS #8, P-256).
    pub fn from_pem(pem: &str, key_id: &str, team_id: &str) -> Result<Self, String> {
        let body: String = pem
            .lines()
            .map(str::trim)
            .skip_while(|l| *l != PEM_BEGIN)
            .skip(1)
            .take_while(|l| *l != PEM_END)
            .collect();
        if body.is_empty() {
            return Err("push.apns.key_file holds no PRIVATE KEY block".into());
        }
        let der = STANDARD
            .decode(body)
            .map_err(|_| "push.apns.key_file: the key is not base64".to_owned())?;
        let pair = Es256Key::from_pkcs8(&der)
            .map_err(|e| format!("push.apns.key_file is not a P-256 signing key: {e}"))?;
        Ok(Self {
            pair,
            key_id: apple_id("key_id", key_id)?,
            team_id: apple_id("team_id", team_id)?,
        })
    }

    /// A provider token issued at `iat` (seconds since the Unix epoch).
    pub fn token(&self, iat: u64) -> Result<String, String> {
        let header =
            URL_SAFE_NO_PAD.encode(json!({"alg": "ES256", "kid": self.key_id}).to_string());
        let claims = URL_SAFE_NO_PAD.encode(json!({"iss": self.team_id, "iat": iat}).to_string());
        let input = format!("{header}.{claims}");
        let sig = self
            .pair
            .sign(input.as_bytes())
            .map_err(|_| "signing the provider token failed".to_owned())?;
        Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig)))
    }

    /// The public key, for tests that check a token's signature.
    #[cfg(test)]
    fn public_key(&self) -> Vec<u8> {
        self.pair.public_key()
    }
}

/// The checked `push` section of `gateway.json`.
#[derive(Debug)]
pub struct ApnsConfig {
    /// The signing key.
    pub key: ProviderKey,
    /// The shell's bundle ID, which APNs calls the topic.
    pub topic: String,
    /// Which APNs.
    pub environment: Environment,
}

/// Whether `topic` has the shape of a bundle ID.
pub fn is_topic(topic: &str) -> bool {
    !topic.is_empty()
        && topic.len() <= 155
        && topic.contains('.')
        && topic
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// One request to APNs, for one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The device token.
    pub device: String,
    /// `alert` or `background`.
    pub push_type: &'static str,
    /// 10 (now) or 5 (when convenient).
    pub priority: u8,
    /// Replaces a shown notification with the same ID.
    pub collapse_id: Option<String>,
    /// How long APNs keeps it for an offline phone, in seconds.
    pub kept_s: u64,
    /// The JSON payload.
    pub body: String,
}

/// The title shown for an item's kind. Never content.
pub fn title(kind: &str) -> String {
    match kind {
        "approval_waiting" => "Approval waiting".into(),
        "api_key_added" => "API key added".into(),
        "api_key_may_be_added" => "API key may have been added".into(),
        other => {
            let words = other.replace('_', " ");
            let mut c = words.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => "Needs you".into(),
            }
        }
    }
}

/// The collapse ID for a key: APNs allows 64 bytes, and a key may be longer.
pub fn collapse_id(key: &str) -> String {
    sha256(key.as_bytes())
        .iter()
        .take(16)
        .flat_map(|b| [b >> 4, b & 0x0f])
        .filter_map(|n| char::from_digit(u32::from(n), 16))
        .collect()
}

/// The notification category of a waiting approval. The phone shell
/// registers it, with its own view.
pub const APPROVAL_CATEGORY: &str = "approval";

/// What one job sends to one device.
pub fn requests(job: &Job, device: &str) -> Vec<Request> {
    match job {
        Job::Notify(n) | Job::NotifyOthers(n, _) => {
            let mut aps = json!({
                "alert": {"title": title(&n.kind), "body": n.chat},
                "sound": "default",
                "thread-id": "needs-you",
            });
            if let Some(b) = n.badge {
                aps["badge"] = json!(b);
            }
            if n.kind == ItemKind::ApprovalWaiting.as_str() {
                // The shell's extension runs first, and fetches the request
                // from the gateway itself (`crate::phone_answers`).
                aps["mutable-content"] = json!(1);
                aps["category"] = json!(APPROVAL_CATEGORY);
            }
            vec![Request {
                device: device.to_owned(),
                push_type: "alert",
                priority: 10,
                collapse_id: Some(collapse_id(&n.key)),
                kept_s: ALERT_KEPT_S,
                body: json!({"aps": aps, "key": n.key, "path": n.path}).to_string(),
            }]
        }
        Job::Withdraw(key, badge) => {
            // A background push may carry no alert, sound or badge, so the
            // count goes in its own push.
            let mut out = vec![Request {
                device: device.to_owned(),
                push_type: "background",
                priority: 5,
                collapse_id: None,
                kept_s: WITHDRAW_KEPT_S,
                body: json!({"aps": {"content-available": 1}, "withdraw": key}).to_string(),
            }];
            if let Some(b) = badge {
                out.push(badge_request(device, *b));
            }
            out
        }
        Job::Badge(count) => vec![badge_request(device, *count)],
    }
}

/// A push that only sets the icon's count. APNs takes a badge only on an
/// alert push; with no alert and no sound, the phone shows nothing else.
fn badge_request(device: &str, count: u32) -> Request {
    Request {
        device: device.to_owned(),
        push_type: "alert",
        priority: 10,
        // The newest count replaces any count still waiting.
        collapse_id: Some("needs-you-count".into()),
        kept_s: WITHDRAW_KEPT_S,
        body: json!({"aps": {"badge": count}}).to_string(),
    }
}

/// What APNs said to one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 200.
    Accepted,
    /// 410: the device has unregistered: forget it. A 400 `BadDeviceToken`
    /// or `DeviceTokenNotForTopic` is not this: it is also what a wrong
    /// `environment` or `topic` in the gateway's own configuration produces,
    /// so it is [`Outcome::Refused`] and no device is forgotten.
    Unregistered,
    /// The provider token was refused: make a new one and try once more.
    ProviderToken,
    /// Anything else: the status and Apple's reason.
    Refused(u16, String),
}

/// Classifies APNs's answer.
pub fn classify(status: u16, body: &[u8]) -> Outcome {
    let reason = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["reason"].as_str().map(str::to_owned))
        .unwrap_or_default();
    match (status, reason.as_str()) {
        (200, _) => Outcome::Accepted,
        (410, _) => Outcome::Unregistered,
        (403, "ExpiredProviderToken") | (403, "InvalidProviderToken") => Outcome::ProviderToken,
        _ => Outcome::Refused(status, reason),
    }
}

/// What to check for a refusal that usually means the gateway's own
/// configuration does not match the shell's build.
pub fn refusal_hint(reason: &str) -> &'static str {
    match reason {
        "BadDeviceToken" => {
            " (check push.apns.environment: development for a shell run from Xcode, production for TestFlight or the App Store)"
        }
        "DeviceTokenNotForTopic" | "TopicDisallowed" => {
            " (check push.apns.topic: it must be the shell's bundle ID)"
        }
        "InvalidProviderToken" | "provider token refused twice" => {
            " (check push.apns.key_id, team_id and the key file)"
        }
        _ => "",
    }
}

/// A boxed future, for the transport's one method.
pub type SendFuture<'a> = Pin<Box<dyn Future<Output = Result<(u16, Vec<u8>), String>> + Send + 'a>>;

/// Sends one request to APNs and returns its status and body.
pub trait Transport: Send + Sync {
    /// Sends `req` with the provider token `auth`. An `Err` is a failure to
    /// reach the service or to read its answer.
    fn send<'a>(&'a self, auth: &'a str, req: &'a Request) -> SendFuture<'a>;
}

/// HTTP/2 over TLS to APNs, one connection, reopened when it fails.
pub struct Http2 {
    host: &'static str,
    topic: String,
    tls: tokio_rustls::TlsConnector,
    connection: AsyncMutex<Option<h2::client::SendRequest<Bytes>>>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for Http2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http2")
            .field("host", &self.host)
            .field("topic", &self.topic)
            .finish_non_exhaustive()
    }
}

impl Http2 {
    /// A transport to `environment`'s APNs for `topic`. Connects on first
    /// use; the server is verified against the public web roots.
    pub fn new(
        environment: Environment,
        topic: &str,
        diag: DiagnosticSink,
    ) -> Result<Self, String> {
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
            mitzo_crypto_provider::tls_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("push tls: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec()];
        Ok(Self {
            host: environment.host(),
            topic: topic.to_owned(),
            tls: tokio_rustls::TlsConnector::from(Arc::new(config)),
            connection: AsyncMutex::new(None),
            diag,
        })
    }

    async fn connect(&self) -> Result<h2::client::SendRequest<Bytes>, String> {
        let tcp = tokio::time::timeout(
            Duration::from_secs(10),
            tokio::net::TcpStream::connect((self.host, 443)),
        )
        .await
        .map_err(|_| format!("connecting to {} timed out", self.host))?
        .map_err(|e| format!("connecting to {}: {e}", self.host))?;
        let name = rustls::pki_types::ServerName::try_from(self.host)
            .map_err(|e| format!("{}: {e}", self.host))?;
        let tls = self
            .tls
            .connect(name, tcp)
            .await
            .map_err(|e| format!("tls with {}: {e}", self.host))?;
        if tls.get_ref().1.alpn_protocol() != Some(&b"h2"[..]) {
            return Err(format!("{} did not agree to HTTP/2", self.host));
        }
        handshake(tls, self.diag.clone()).await
    }

    /// A connection ready for a request, the open one or a new one, within
    /// [`CONNECT_LIMIT`]: TCP, TLS, the HTTP/2 handshake and readiness
    /// together. A stalled peer cannot hold the one delivering task.
    async fn ready(&self) -> Result<h2::client::SendRequest<Bytes>, String> {
        let mut slot = self.connection.lock().await;
        let open = async {
            if let Some(s) = slot.take()
                && let Ok(s) = s.ready().await
            {
                return Ok(s);
            }
            self.connect().await
        };
        let s = tokio::time::timeout(CONNECT_LIMIT, open)
            .await
            .map_err(|_| format!("connecting to {} took over {CONNECT_LIMIT:?}", self.host))??;
        *slot = Some(s.clone());
        Ok(s)
    }
}

impl Transport for Http2 {
    fn send<'a>(&'a self, auth: &'a str, req: &'a Request) -> SendFuture<'a> {
        Box::pin(async move {
            let s = self.ready().await?;
            match send_on(s, self.host, &self.topic, auth, req, SEND_LIMIT).await {
                Ok(answer) => Ok(answer),
                Err(first) => {
                    // The connection may have closed between uses, or hung:
                    // once more on a new one.
                    *self.connection.lock().await = None;
                    let s = self.ready().await.map_err(|e| format!("{first}; {e}"))?;
                    send_on(s, self.host, &self.topic, auth, req, SEND_LIMIT).await
                }
            }
        })
    }
}

/// The HTTP/2 handshake over `io`; the connection runs on its own task.
pub async fn handshake<T>(
    io: T,
    diag: DiagnosticSink,
) -> Result<h2::client::SendRequest<Bytes>, String>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (send, connection) = h2::client::handshake(io)
        .await
        .map_err(|e| format!("http/2 handshake: {e}"))?;
    tokio::spawn(async move {
        if let Err(e) = connection.await
            && !e.is_go_away()
        {
            diag(Diagnostic {
                stage: "push_connection",
                code: "apns_connection_closed",
                detail: e.to_string(),
            });
        }
    });
    Ok(send)
}

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sends `req` on an HTTP/2 connection and reads the answer, all of it
/// (readiness, the request, the answer and its body) within `limit`.
pub async fn send_on(
    send: h2::client::SendRequest<Bytes>,
    host: &str,
    topic: &str,
    auth: &str,
    req: &Request,
    limit: Duration,
) -> Result<(u16, Vec<u8>), String> {
    tokio::time::timeout(limit, exchange(send, host, topic, auth, req))
        .await
        .map_err(|_| format!("APNs did not answer within {limit:?}"))?
}

async fn exchange(
    send: h2::client::SendRequest<Bytes>,
    host: &str,
    topic: &str,
    auth: &str,
    req: &Request,
) -> Result<(u16, Vec<u8>), String> {
    let mut send = send.ready().await.map_err(|e| format!("http/2: {e}"))?;
    let mut builder = http::Request::builder()
        .method(http::Method::POST)
        .uri(format!("https://{host}/3/device/{}", req.device))
        .header("authorization", format!("bearer {auth}"))
        .header("apns-topic", topic)
        .header("apns-push-type", req.push_type)
        .header("apns-priority", req.priority.to_string())
        .header("apns-expiration", (now_s() + req.kept_s).to_string())
        .header("content-type", "application/json");
    if let Some(c) = &req.collapse_id {
        builder = builder.header("apns-collapse-id", c);
    }
    let request = builder.body(()).map_err(|e| format!("request: {e}"))?;
    let (answer, mut stream) = send
        .send_request(request, false)
        .map_err(|e| format!("http/2 send: {e}"))?;
    stream
        .send_data(Bytes::from(req.body.clone()), true)
        .map_err(|e| format!("http/2 body: {e}"))?;
    let answer = answer.await.map_err(|e| format!("http/2 answer: {e}"))?;
    let status = answer.status().as_u16();
    let mut body = answer.into_body();
    let mut out = Vec::new();
    while let Some(chunk) = body.data().await {
        let chunk = chunk.map_err(|e| format!("http/2 answer body: {e}"))?;
        body.flow_control()
            .release_capacity(chunk.len())
            .map_err(|e| format!("http/2 flow control: {e}"))?;
        out.extend_from_slice(&chunk);
        if out.len() >= ANSWER_MAX {
            break;
        }
    }
    Ok((status, out))
}

/// One queued call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// [`Push::notify`].
    Notify(Notice),
    /// [`Push::notify_others`].
    NotifyOthers(Notice, i64),
    /// [`Push::withdraw`].
    Withdraw(String, Option<u32>),
    /// [`Push::badge`].
    Badge(u32),
}

/// What one job did, for the owner's `push-test` and for tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Delivered {
    /// Devices with push.
    pub devices: usize,
    /// Requests APNs accepted.
    pub accepted: usize,
    /// Devices forgotten because APNs called them unregistered.
    pub unregistered: usize,
    /// Requests that failed, each reported.
    pub failed: usize,
    /// The devices could not be read, so nothing was sent (reported).
    pub store_unavailable: bool,
}

/// Delivers jobs: the key, the provider token in use, the transport and the
/// devices.
pub struct Deliverer {
    key: ProviderKey,
    token: Option<(u64, String)>,
    transport: Arc<dyn Transport>,
    devices: Arc<Logins>,
    diag: DiagnosticSink,
    clock: fn() -> u64,
}

impl std::fmt::Debug for Deliverer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deliverer")
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl Deliverer {
    /// A deliverer to the devices in `devices` through `transport`.
    pub fn new(
        key: ProviderKey,
        transport: Arc<dyn Transport>,
        devices: Arc<Logins>,
        diag: DiagnosticSink,
    ) -> Self {
        Self {
            key,
            token: None,
            transport,
            devices,
            diag,
            clock: now_s,
        }
    }

    /// The same, with a clock the test sets.
    #[cfg(test)]
    fn with_clock(mut self, clock: fn() -> u64) -> Self {
        self.clock = clock;
        self
    }

    fn report(&self, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage: "push_deliver",
            code,
            detail,
        });
    }

    /// The provider token: the one in use while it is young, else a new one.
    fn auth(&mut self, renew: bool) -> Result<String, String> {
        let now = (self.clock)();
        match &self.token {
            Some((iat, t)) if !renew && now.saturating_sub(*iat) < TOKEN_LIFETIME_S => {
                Ok(t.clone())
            }
            _ => {
                let t = self.key.token(now)?;
                self.token = Some((now, t.clone()));
                Ok(t)
            }
        }
    }

    /// Sends `job` to every device with push, less the one it leaves out.
    pub async fn deliver(&mut self, job: &Job) -> Delivered {
        let mut done = Delivered::default();
        let mut devices = match self.devices.push_devices().await {
            Ok(d) => d,
            Err(e) => {
                self.report("store_unavailable", e.to_string());
                done.store_unavailable = true;
                return done;
            }
        };
        if let Job::NotifyOthers(_, login) = job {
            devices.retain(|d| d.login_id != *login);
        }
        done.devices = devices.len();
        for device in devices {
            for req in requests(job, &device.token) {
                match self.send_one(&device, &req).await {
                    Some(Outcome::Accepted) => done.accepted += 1,
                    Some(Outcome::Unregistered) => {
                        done.unregistered += 1;
                        break;
                    }
                    _ => done.failed += 1,
                }
            }
        }
        done
    }

    async fn send_one(&mut self, device: &PushDevice, req: &Request) -> Option<Outcome> {
        let mut renewed = false;
        loop {
            let auth = match self.auth(renewed) {
                Ok(a) => a,
                Err(e) => {
                    self.report("provider_token", e);
                    return None;
                }
            };
            let outcome = match self.transport.send(&auth, req).await {
                Ok((status, body)) => classify(status, &body),
                Err(e) => {
                    self.report(
                        "apns_unreachable",
                        format!("login {}: {} push: {e}", device.login_id, req.push_type),
                    );
                    return None;
                }
            };
            match outcome {
                Outcome::ProviderToken if !renewed => renewed = true,
                Outcome::Unregistered => {
                    if let Err(e) = self.devices.forget_push_token(&device.token).await {
                        self.report("store_unavailable", e.to_string());
                    }
                    self.report(
                        "device_unregistered",
                        format!(
                            "login {}: APNs no longer knows its device; forgotten",
                            device.login_id
                        ),
                    );
                    return Some(outcome);
                }
                Outcome::Accepted => return Some(outcome),
                Outcome::ProviderToken | Outcome::Refused(..) => {
                    let (status, reason) = match &outcome {
                        Outcome::Refused(s, r) => (*s, r.clone()),
                        _ => (403, "provider token refused twice".to_owned()),
                    };
                    self.report(
                        "apns_refused",
                        format!(
                            "login {}: {} push: {status} {reason}{}",
                            device.login_id,
                            req.push_type,
                            refusal_hint(&reason)
                        ),
                    );
                    return Some(outcome);
                }
            }
        }
    }
}

/// [`Push`] through APNs: calls queue, one task delivers.
pub struct ApnsPush {
    jobs: mpsc::Sender<Job>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for ApnsPush {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApnsPush").finish_non_exhaustive()
    }
}

impl ApnsPush {
    /// Starts the delivering task. Must be called within a Tokio runtime.
    /// The task ends when this is dropped and its queue is empty.
    pub fn start(mut deliverer: Deliverer) -> Self {
        let (jobs, mut rx) = mpsc::channel::<Job>(QUEUE);
        let diag = deliverer.diag.clone();
        tokio::spawn(async move {
            while let Some(job) = rx.recv().await {
                deliverer.deliver(&job).await;
            }
        });
        Self { jobs, diag }
    }

    fn enqueue(&self, job: Job) {
        if let Err(e) = self.jobs.try_send(job) {
            let code = match e {
                mpsc::error::TrySendError::Full(_) => "queue_full",
                mpsc::error::TrySendError::Closed(_) => "queue_closed",
            };
            (self.diag)(Diagnostic {
                stage: "push_queue",
                code,
                detail: "a notification was dropped".into(),
            });
        }
    }
}

impl Push for ApnsPush {
    fn notify(&self, notice: Notice) {
        self.enqueue(Job::Notify(notice));
    }
    fn notify_others(&self, notice: Notice, login: i64) {
        self.enqueue(Job::NotifyOthers(notice, login));
    }
    fn withdraw(&self, key: &str, badge: Option<u32>) {
        self.enqueue(Job::Withdraw(key.to_owned(), badge));
    }
    fn badge(&self, count: u32) {
        self.enqueue(Job::Badge(count));
    }
}

#[cfg(test)]
mod tests;
