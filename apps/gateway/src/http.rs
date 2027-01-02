//! The gateway's HTTP interface: plain requests up, one event stream down
//! (application spec, section 3.3).
//!
//! | Request | What it does |
//! |---|---|
//! | `POST /api/sign-in` `{passphrase, device}` | A new login for this device, in an `HttpOnly` cookie |
//! | `POST /api/sign-out` | Ends this device's login. Nothing else changes. |
//! | `GET /api/me` | This device's login and the kernel connection's status: `{device, expires_at, kernel, services?}`. `services` is the name a chat's open grants `deliver` to (`serves`), and is there only when a services process is configured |
//! | `POST /api/command` | A command envelope, forwarded unchanged; the kernel's answer |
//! | `GET /api/events?after=CURSOR` | The kernel's events after `CURSOR` (`start`, `head` or a cursor), as server-sent events |
//! | `POST /api/work/{operation}` | Passed through to the work-item service (see [`work_items`]) |
//! | `GET /api/events?after=CURSOR&session=ID` | The same, for session `ID`'s events only |
//! | `GET /api/sessions` | `sessions.list`: every session's current state and its cursor; `?live_only=true` leaves out closed and abandoned ones. Each session also carries `name`, `name_source` and, once the owner has written, `last_input_at` ([`crate::chats`]), as of the cursor or later; `index_behind` if the gateway's index has not reached it |
//! | `GET /api/sessions/ID` | `session.state`: session `ID`'s current state and its cursor, with the same three members |
//! | `GET /api/sessions/ID/turns` | Where session `ID`'s turns start, from the gateway's index ([`crate::chats::TurnStart`]): `{"cursor", "turns": [{"at", "after", "turn"}]}`, oldest first, as of the index's `cursor` or later. A device opens a long chat at its end by reading the session's events after a late turn's `after`, and pages backwards with the earlier ones. A session with no input yet, or one the index has not reached, has none: read it from the start |
//! | `GET /api/installation` | `installation.state` |
//! | `GET /api/accounts` | `accounts.list` |
//! | `GET /api/manifests` | `manifests.list` |
//! | `GET`, `POST /api/accounts/add-key`, `GET /api/accounts/key-tries`, `POST /api/accounts/key-tries/seen` | Adding an API key, and the record of tries ([`crate::add_key`]) |
//! | `POST /api/messages` `{id, session, text}` | The owner's message, sent as a turn or a steer when the session can take it ([`crate::deliver`]); the same `id` again changes nothing |
//! | `GET /api/messages?session=ID` | The messages not finished, and the holds |
//! | `POST /api/messages/ID/take-back` | Takes back a message certainly not handed over (not one kept as `unsettled`) |
//! | `POST /api/messages/ID/send` | Sends a message kept back by a stop, or refused |
//! | `GET /api/reactions?session=ID`, `POST /api/reactions` `{id, session, turn, at, level, tags?, why?}` | The owner's reactions to agents' messages ([`crate::reactions`]) |
//! | `POST /api/stop` `{id, session, commands}` | One recorded stop: the hold, then its cancel or restart, forwarded as made |
//! | `POST /api/holds/ID/lift` | Lifts session `ID`'s hold |
//! | `GET /api/repositories` | `{repositories: [{name}]}`: the repositories a chat can have a working copy of |
//! | `POST /api/working-copies` `{repository, request}` | A new working copy of `repository` for one open, `{repository, path}`; the same `request` again gets the same copy ([`crate::working_copies`]) |
//! | `GET /api/knowledge` | `{revision}`: the owner's published knowledge that a chat opened now would be told, or `knowledge_unavailable` with `why` |
//! | `POST /api/instructions` `{working_copy, knowledge}` | What a chat about to open is told, `{digest, text, parts}` ([`crate::instructions`]). `knowledge` is `latest`, or `none` if the owner chose to open without it. The open names the digest |
//! | `GET /api/instructions/DIGEST` | The same, for a chat that was opened with `DIGEST` |
//! | `GET /api/profiles` | The owner's agent profiles ([`crate::profiles`]), the oldest first, each with its newest revision: `{profiles: [{id, retired, latest: {revision, saved_at, device, definition, imported}}]}`. `imported` is there only when true |
//! | `GET /api/profiles/ID/revisions?before=N` | `{revisions: […]}`: profile `ID`'s revisions, the newest first, 20 at most. `before` reads on from there; revision 1 is the last |
//! | `POST /api/profiles/save` `{id, from, request, definition, imported}` | The profile's next revision, edited from revision `from`, or a new profile if that is 0: `{profile}`. The same `request` again makes no second one |
//! | `POST /api/profiles/retire` `{id, retired}` | Takes a profile out of a new chat's choices, or brings it back: `{profile}` |
//! | `POST /api/push/device` `{token, reads_sha256?, answers_sha256?}` | This device's APNs token: notifications go to it until it signs out. With it, both or neither, the SHA-256 (64 hexadecimal digits) of its two notification secrets; registering without them ends them |
//! | `DELETE /api/push/device` | Ends this device's push, and its notification secrets. Its login is unchanged. |
//! | `POST /api/phone/request` `{item, from?}` | A waiting approval whole, for the phone's notification ([`crate::phone_answers`]). Takes the phone's reading secret, and no login |
//! | `POST /api/phone/answer` `{request, answer}` | Approves it once or rejects it: `{"outcome": …}`. Takes the phone's answering secret, and no login |
//! | `GET /api/devices` | Every device's login, live or expired: `{"devices": [{id, device, expires_at, state, push, this}]}`, oldest first, `this` marking the asking device |
//! | `POST /api/devices/remove` `{id}` | Ends that device's login and its push, and no other. Once gone, removing it again changes nothing. Removing the asking device signs it out |
//! | `POST /api/devices/renew` `{passphrase}` | The asking device's live login lasts the configured hours from now, same token; the passphrase is checked under the sign-in throttle. An expired login signs in again |
//! | `GET /api/needs-you?after=CURSOR` | The Needs-you list (`needs_you` module): `{"needs_you": {sources, items}}`. With `after`, it answers once the kernel source has read past `CURSOR` (or cannot be read), waiting [`NEEDS_YOU_WAIT`] at most |
//! | `POST /api/needs-you/dismiss` `{id}` | "Not needed": dismisses a finished item for every device, once |
//!
//! Every request but sign-in needs a live login; the two `phone` requests
//! need a secret that lasts as long as one. The store is asked each time.
//! While it does not answer, each is refused `store_unavailable`, but for
//! `POST /api/stop` from a device whose login the store lately said is live
//! ([`crate::logins::LATELY_MS`]). Answers:
//!
//! - `200 {"result": …}`: the kernel's command result, or its current-state
//!   read's result (`{cursor, …}`), in its own shape.
//! - `200 {…}`: the other routes' answers, as above.
//! - `409 {"refused": …}`: the kernel's command refusal, in its own shape.
//! - `{"refused": …}`: the kernel's refusal of a current-state read, in its
//!   own shape, with 400 (`invalid`), 403 (`forbidden`), 404
//!   (`unknown_session`), 503 (`read_failed`), or otherwise 409.
//! - `{"gateway": {"code": …}}`: the gateway's own refusal (see
//!   [`GatewayCode`]), with 400, 401, 403, 404, 409, 429 or 503.
//!   `invalid_profile` also has `why`, the name of the field, and
//!   `knowledge_unavailable` has one, the code of the reason.
//! - `200 {"message": …}`, `{"hold": …}` or `{"messages": […], "holds":
//!   […]}`: the gateway's record of the owner's messages and holds.
//!
//! A current-state read's `cursor` is where a device starts its event stream
//! to miss nothing since the answer: `GET /api/events?after=CURSOR`, with
//! `&session=ID` for one session.
//!
//! The event stream sends `kernel` events (`id` is the event's cursor, `data`
//! the kernel's event), `status` events (the gateway's connection to the
//! kernel), `outbox` events (`{"message": …}` or `{"hold": {session,
//! hold}}`: a change to the owner's messages or holds, with no `id`; a
//! device lists them on connecting and keeps each message's highest `rev`),
//! `accounts` events (`{}`, with no `id`, on a stream of every session's
//! events: another device added an API key, or may have; a device reads
//! `GET /api/accounts/key-tries` then, and on connecting),
//! and ends after a `refused` event (the kernel's read refusal) or a
//! `login` event (this device's login ended). A reconnecting browser sends
//! `Last-Event-ID`, which takes the place of `after`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use mitzo_client_events::{
    After, Cursor, Filter, LoggedEvent, Position, SessionId as EventSessionId,
};
use mitzo_client_transport::ids::SessionId;
use mitzo_client_transport::state::{
    AccountsListResult, InstallationStateResult, ManifestsListResult, NoParams, SessionStateParams,
    SessionStateResult, SessionsListParams, SessionsListResult, method,
};
use mitzo_client_transport::wire::{
    Admitted, Command, CommandParams, CommandResult, ReadParams, ReadRefusal, ReadRefusalCode,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Semaphore, broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::add_key::{self, AddKeys};
use crate::client_files::{ClientFiles, security_headers};
use crate::deliver::{Deliverer, Update, now_ms, reserved_command_id};
use crate::instructions::{self, Texts};
use crate::kernel::{CommandError, GatewayCode, Kernel, Live, ReadError, code_str};
use crate::logins::{
    Check, DEVICE_MAX, Login, Logins, PhoneDigests, StoreError, is_push_token, token_digest,
};
use crate::needs_you::{DismissStore, Dismissable, NeedsYou};
use crate::outbox::{bounded, decimal};
use crate::passphrase::PassphraseHash;
use crate::phone_answers;
use crate::profiles::{self, Profiles};
use crate::reactions::{self, Reactions};
use crate::work_items::{self, WorkItems};
use crate::working_copies::{CopyError, WorkingCopies};
use crate::{Diagnostic, DiagnosticSink};

/// The login cookie's name.
pub const COOKIE: &str = "mitzo_login";

/// The most events one catch-up read asks for.
const READ_PAGE: u64 = 500;

/// The longest request body, in bytes.
const MAX_BODY: usize = 1 << 20;

/// The gateway's shared state.
pub struct App {
    /// The kernel.
    pub kernel: Kernel,
    /// The login store.
    pub logins: Logins,
    /// The owner's passphrase.
    pub passphrase: PassphraseHash,
    /// How long a login lasts.
    pub login_hours: u32,
    /// How often an open event stream checks that its login is still live
    /// (a sign-out elsewhere ends it within this).
    pub recheck: Duration,
    /// How long a sessions read waits for the chats index to reach the
    /// kernel's answer before refusing it `index_behind`.
    pub index_wait: Duration,
    /// Diagnostics.
    pub diag: DiagnosticSink,
    /// The built client, when the gateway serves it.
    pub client: Option<ClientFiles>,
    /// The work-item service, when one is configured.
    pub work_items: Option<WorkItems>,
    /// The services process's name at the kernel, when one is configured.
    pub service_name: Option<&'static str>,
    /// The owner's waiting messages and his stops' holds. Without it the
    /// message and stop routes answer `store_unavailable`.
    pub deliverer: Option<Deliverer>,
    /// The repositories a chat can have a working copy of, when configured.
    pub working_copies: Option<WorkingCopies>,
    /// What chats are told when they open.
    pub instructions: Texts,
    /// The owner's agent profiles.
    pub profiles: Profiles,
    /// One working copy is made at a time.
    copying: tokio::sync::Mutex<()>,
    /// The Needs-you index, kept by [`crate::needs_you::follow`].
    pub needs_you: Arc<NeedsYou>,
    /// The owner's dismissals of finished Needs-you items.
    pub dismissals: Arc<DismissStore>,
    /// Adding an API key: its record and its notices.
    pub add_keys: AddKeys,
    /// The owner's reactions to agents' messages. They go nowhere else.
    pub reactions: Reactions,
    throttle: Mutex<HashMap<Option<IpAddr>, Throttle>>,
    sign_in: Semaphore,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("kernel", &self.kernel)
            .field("logins", &self.logins)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct Throttle {
    failures: u32,
    until: Option<Instant>,
}

impl App {
    /// The gateway's state.
    pub fn new(
        kernel: Kernel,
        logins: Logins,
        passphrase: PassphraseHash,
        login_hours: u32,
        diag: DiagnosticSink,
    ) -> Self {
        Self {
            kernel,
            logins,
            passphrase,
            login_hours,
            recheck: Duration::from_secs(30),
            index_wait: NEEDS_YOU_WAIT,
            diag,
            client: None,
            work_items: None,
            service_name: None,
            deliverer: None,
            working_copies: None,
            instructions: Texts::memory(None),
            profiles: Profiles::memory(),
            copying: tokio::sync::Mutex::new(()),
            needs_you: Arc::new(NeedsYou::new()),
            dismissals: Arc::new(DismissStore::memory()),
            add_keys: AddKeys::default(),
            reactions: Reactions::memory(),
            throttle: Mutex::new(HashMap::new()),
            sign_in: Semaphore::new(1),
        }
    }

    pub(crate) fn report(&self, stage: &'static str, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage,
            code,
            detail,
        });
    }
}

/// The gateway's routes.
pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/api/sign-in", post(sign_in))
        .route("/api/sign-out", post(sign_out))
        .route("/api/me", get(me))
        .route("/api/command", post(command))
        .route("/api/events", get(events))
        .route("/api/work/{*op}", post(work_items::forward))
        .route("/api/sessions", get(sessions_list))
        .route("/api/sessions/{session}", get(session_state))
        .route("/api/sessions/{session}/turns", get(session_turns))
        .route("/api/installation", get(installation_state))
        .route("/api/accounts", get(accounts_list))
        .route(
            "/api/accounts/add-key",
            get(add_key::form).post(add_key::add),
        )
        .route("/api/accounts/key-tries", get(add_key::tries))
        .route("/api/accounts/key-tries/seen", post(add_key::seen))
        .route("/api/manifests", get(manifests_list))
        .route("/api/messages", get(messages_list).post(message_post))
        .route("/api/messages/{id}/take-back", post(message_take_back))
        .route("/api/messages/{id}/send", post(message_send))
        .route(
            "/api/reactions",
            get(reactions::list).post(reactions::react),
        )
        .route("/api/stop", post(stop))
        .route("/api/holds/{session}/lift", post(hold_lift))
        .route("/api/repositories", get(repositories))
        .route("/api/working-copies", post(working_copy))
        .route("/api/knowledge", get(instructions::knowledge))
        .route("/api/instructions", post(instructions::prepare))
        .route("/api/instructions/{digest}", get(instructions::read))
        .route("/api/profiles", get(profiles::list))
        .route("/api/profiles/{id}/revisions", get(profiles::revisions))
        .route("/api/profiles/save", post(profiles::save))
        .route("/api/profiles/retire", post(profiles::retire))
        .route(
            "/api/push/device",
            post(push_register).delete(push_unregister),
        )
        .route("/api/phone/request", post(phone_answers::request))
        .route("/api/phone/answer", post(phone_answers::answer))
        .route("/api/devices", get(devices_list))
        .route("/api/devices/remove", post(device_remove))
        .route("/api/devices/renew", post(device_renew))
        .route("/api/needs-you", get(needs_you))
        .route("/api/needs-you/dismiss", post(dismiss_needs_you))
        .fallback(client_file)
        .layer(axum::middleware::map_response(with_security_headers))
        .with_state(app)
}

async fn with_security_headers(mut r: Response) -> Response {
    security_headers(&mut r);
    r
}

/// The built client's files, or 404 when the gateway serves none.
async fn client_file(State(app): State<Arc<App>>, method: Method, uri: Uri) -> Response {
    match &app.client {
        Some(files) => files.serve(&method, &uri),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(crate) fn status_for(code: GatewayCode) -> StatusCode {
    match code {
        GatewayCode::NotSignedIn | GatewayCode::LoginExpired | GatewayCode::SignInRefused => {
            StatusCode::UNAUTHORIZED
        }
        GatewayCode::BadRequest | GatewayCode::InvalidProfile => StatusCode::BAD_REQUEST,
        GatewayCode::UnknownRepository
        | GatewayCode::UnknownProfile
        | GatewayCode::UnknownAccount
        | GatewayCode::UnknownModel => StatusCode::NOT_FOUND,
        GatewayCode::ForbiddenOrigin => StatusCode::FORBIDDEN,
        GatewayCode::SignInThrottled => StatusCode::TOO_MANY_REQUESTS,
        GatewayCode::UnknownMessage | GatewayCode::UnknownInstructions => StatusCode::NOT_FOUND,
        GatewayCode::IdReused
        | GatewayCode::NotWaiting
        | GatewayCode::KnowledgeUnavailable
        | GatewayCode::InstructionsTooLong
        | GatewayCode::ProfileExists
        | GatewayCode::ProfileChanged => StatusCode::CONFLICT,
        GatewayCode::StoreUnavailable
        | GatewayCode::KernelUnreachable
        | GatewayCode::KernelCredentialRefused
        | GatewayCode::KernelWrongRole
        | GatewayCode::KernelProtocol
        | GatewayCode::OutcomeUnknown
        | GatewayCode::WorkItemsUnavailable
        | GatewayCode::WorkingCopyFailed
        | GatewayCode::InstructionsFailed
        | GatewayCode::IndexBehind => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// A gateway refusal.
pub fn refusal(code: GatewayCode) -> Response {
    let mut r = (
        status_for(code),
        axum::Json(json!({"gateway": {"code": code_str(code)}})),
    )
        .into_response();
    no_store(&mut r);
    r
}

fn no_store(r: &mut Response) {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

pub(crate) fn json_response(status: StatusCode, body: serde_json::Value) -> Response {
    let mut r = (status, axum::Json(body)).into_response();
    no_store(&mut r);
    r
}

fn cookie_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v)
}

/// The request's live login, or the refusal to send.
pub(crate) async fn signed_in(app: &App, headers: &HeaderMap) -> Result<Login, Response> {
    let Some(token) = cookie_token(headers) else {
        return Err(refusal(GatewayCode::NotSignedIn));
    };
    admitted(app, app.logins.check(token).await)
}

/// The same, for stopping a session and for nothing else: a stop does not
/// depend on the database (application spec, section 3.5). The store is asked
/// first, as for every request. Only if it fails to answer, or has not within
/// the deadline of the other store calls a stop makes, is a login accepted
/// that it lately said is live ([`Logins::lately_live`]).
async fn signed_in_to_stop(app: &App, headers: &HeaderMap) -> Result<Login, Response> {
    let Some(token) = cookie_token(headers) else {
        return Err(refusal(GatewayCode::NotSignedIn));
    };
    let checked = bounded("check", app.logins.check(token)).await;
    if let Err(e) = &checked
        && let Some(login) = app.logins.lately_live(token)
    {
        app.report(
            "login_check",
            "store_unavailable",
            format!("{e}; login {} may stop a session meanwhile", login.id),
        );
        return Ok(login);
    }
    admitted(app, checked)
}

fn admitted(app: &App, checked: Result<Check, StoreError>) -> Result<Login, Response> {
    match checked {
        Ok(Check::Live(l)) => Ok(l),
        Ok(Check::Expired) => Err(refusal(GatewayCode::LoginExpired)),
        Ok(Check::Unknown) => Err(refusal(GatewayCode::NotSignedIn)),
        Err(e) => {
            app.report("login_check", "store_unavailable", e.to_string());
            Err(refusal(GatewayCode::StoreUnavailable))
        }
    }
}

/// A browser's request from another origin is refused. A request with no
/// `Origin` (not a browser's cross-origin request) is allowed; the cookie is
/// `SameSite=Strict` besides.
///
/// The request's own host is its `Host` header, or, over HTTP/2 (which a
/// phone's browser uses with TLS), its `:authority`, which arrives in the URI
/// with no `Host` header.
pub(crate) fn same_origin(headers: &HeaderMap, uri: &Uri) -> Result<(), Response> {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return Ok(());
    };
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .or_else(|| uri.authority().map(|a| a.as_str()));
    let origin_host = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, rest)| rest);
    match (origin_host, host) {
        (Some(o), Some(h)) if o.eq_ignore_ascii_case(h) => Ok(()),
        _ => Err(refusal(GatewayCode::ForbiddenOrigin)),
    }
}

/// Whether the request says that its body is JSON.
pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().map(str::trim) == Some("application/json"))
}

pub(crate) fn json_body<T: for<'de> Deserialize<'de>>(
    headers: &HeaderMap,
    body: &Bytes,
) -> Option<T> {
    if !is_json(headers) || body.len() > MAX_BODY {
        return None;
    }
    serde_json::from_slice(body).ok()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignIn {
    passphrase: String,
    device: String,
}

fn login_cookie(token: &str, max_age_s: i64) -> HeaderValue {
    let v =
        format!("{COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={max_age_s}");
    HeaderValue::from_str(&v).expect("a token is base64url")
}

/// The most peers whose wrong passphrases are remembered. Past it, peers
/// whose wait has run out are forgotten first.
const THROTTLE_PEERS: usize = 1024;

impl App {
    /// Whether `peer` must wait before another attempt.
    fn throttled(&self, peer: Option<IpAddr>) -> bool {
        let t = self.throttle.lock().unwrap_or_else(PoisonError::into_inner);
        t.get(&peer)
            .is_some_and(|t| t.until.is_some_and(|u| Instant::now() < u))
    }

    /// Records an attempt's outcome for `peer` alone: a wrong passphrase from
    /// one device never locks out another.
    fn attempted(&self, peer: Option<IpAddr>, ok: bool) {
        let mut map = self.throttle.lock().unwrap_or_else(PoisonError::into_inner);
        if ok {
            map.remove(&peer);
            return;
        }
        if map.len() >= THROTTLE_PEERS && !map.contains_key(&peer) {
            let now = Instant::now();
            map.retain(|_, t| t.until.is_some_and(|u| now < u));
            if map.len() >= THROTTLE_PEERS {
                // Every remembered peer is still waiting: forget the one
                // whose wait ends first.
                if let Some(k) = map.iter().min_by_key(|(_, t)| t.until).map(|(k, _)| *k) {
                    map.remove(&k);
                }
            }
        }
        let t = map.entry(peer).or_default();
        t.failures = t.failures.saturating_add(1);
        let wait = 1u64 << t.failures.min(8);
        t.until = Some(Instant::now() + Duration::from_secs(wait.min(300)));
    }
}

/// Checks the owner's passphrase, one attempt at a time and with a growing
/// wait for a peer after each wrong one it sends. On success, the permit
/// held for the rest of the attempt; otherwise the refusal to send.
async fn passphrase_proved<'a>(
    app: &'a App,
    peer: Option<IpAddr>,
    passphrase: String,
    stage: &'static str,
) -> Result<tokio::sync::SemaphorePermit<'a>, Response> {
    let Ok(permit) = app.sign_in.acquire().await else {
        return Err(refusal(GatewayCode::SignInThrottled));
    };
    if app.throttled(peer) {
        return Err(refusal(GatewayCode::SignInThrottled));
    }
    let hash = app.passphrase.clone();
    let ok = match tokio::task::spawn_blocking(move || hash.verify(&passphrase)).await {
        Ok(ok) => ok,
        Err(e) => {
            app.report(stage, "verify_task_failed", e.to_string());
            return Err(refusal(GatewayCode::SignInRefused));
        }
    };
    app.attempted(peer, ok);
    if !ok {
        app.report(stage, "sign_in_refused", "a wrong passphrase".into());
        return Err(refusal(GatewayCode::SignInRefused));
    }
    Ok(permit)
}

async fn sign_in(
    State(app): State<Arc<App>>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let peer = peer.map(|axum::Extension(axum::extract::ConnectInfo(a))| a.ip());
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let Some(req) = json_body::<SignIn>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let device = req.device.trim().to_owned();
    if device.is_empty() || device.chars().count() > DEVICE_MAX {
        return refusal(GatewayCode::BadRequest);
    }
    let _permit = match passphrase_proved(&app, peer, req.passphrase, "sign_in").await {
        Ok(p) => p,
        Err(r) => return r,
    };
    match app.logins.sign_in(&device, app.login_hours).await {
        Ok(issued) => {
            let mut r = json_response(
                StatusCode::OK,
                json!({"device": issued.login.device, "expires_at": issued.login.expires_at_ms}),
            );
            r.headers_mut().insert(
                header::SET_COOKIE,
                login_cookie(&issued.token, i64::from(app.login_hours) * 3600),
            );
            r
        }
        Err(e) => {
            app.report("sign_in", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

async fn sign_out(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if let Err(e) = app.logins.sign_out(login.id).await {
        app.report("sign_out", "store_unavailable", e.to_string());
        return refusal(GatewayCode::StoreUnavailable);
    }
    let mut r = json_response(StatusCode::OK, json!({}));
    r.headers_mut()
        .insert(header::SET_COOKIE, login_cookie("", 0));
    r
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PushDeviceBody {
    token: String,
    #[serde(default)]
    reads_sha256: Option<String>,
    #[serde(default)]
    answers_sha256: Option<String>,
}

impl PushDeviceBody {
    /// The digests of the phone's notification secrets, if it sent them:
    /// both or neither, and not the same one twice.
    fn secrets(&self) -> Result<Option<PhoneDigests>, GatewayCode> {
        let (reads, answers) = match (&self.reads_sha256, &self.answers_sha256) {
            (None, None) => return Ok(None),
            (Some(r), Some(a)) => (sha256_hex(r), sha256_hex(a)),
            _ => return Err(GatewayCode::BadRequest),
        };
        match (reads, answers) {
            (Some(reads), Some(answers)) if reads != answers => {
                Ok(Some(PhoneDigests { reads, answers }))
            }
            _ => Err(GatewayCode::BadRequest),
        }
    }
}

/// A SHA-256 digest from its 64 lowercase hexadecimal digits.
fn sha256_hex(s: &str) -> Option<[u8; 32]> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut out = [0; 32];
    if s.len() != 2 * out.len() {
        return None;
    }
    for (o, pair) in out.iter_mut().zip(s.as_bytes().chunks_exact(2)) {
        *o = (digit(pair[0])? << 4) | digit(pair[1])?;
    }
    Some(out)
}

async fn push_register(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let Some(req) = json_body::<PushDeviceBody>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let token = req.token.to_ascii_lowercase();
    if !is_push_token(&token) {
        return refusal(GatewayCode::BadRequest);
    }
    let secrets = match req.secrets() {
        Ok(s) => s,
        Err(code) => return refusal(code),
    };
    match app.logins.register_push(login.id, &token, secrets).await {
        Ok(true) => json_response(StatusCode::OK, json!({})),
        // Signed out between the login check and the store.
        Ok(false) => refusal(GatewayCode::NotSignedIn),
        Err(e) => {
            app.report("push_register", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

async fn push_unregister(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if let Err(e) = app.logins.unregister_push(login.id).await {
        app.report("push_unregister", "store_unavailable", e.to_string());
        return refusal(GatewayCode::StoreUnavailable);
    }
    json_response(StatusCode::OK, json!({}))
}

/// `GET /api/devices`: every device's login, live or expired, oldest first,
/// with the asking device marked `this` (docs/app.md section 3.8, slice 2).
async fn devices_list(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    match app.logins.devices().await {
        Ok(rows) => {
            let devices: Vec<serde_json::Value> = rows
                .iter()
                .map(|d| {
                    let state = if d.live { "live" } else { "expired" };
                    json!({
                        "id": d.id,
                        "device": d.device,
                        "expires_at": d.expires_at_ms,
                        "state": state,
                        "push": d.push,
                        "this": d.id == login.id,
                    })
                })
                .collect();
            json_response(StatusCode::OK, json!({ "devices": devices }))
        }
        Err(e) => {
            app.report("devices_list", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveDevice {
    id: i64,
}

/// `POST /api/devices/remove {id}`: ends that device's login, and its push
/// with it, and no other. Removing a device already gone changes nothing,
/// so the same request sent twice has one effect. Removing the asking
/// device is signing it out.
async fn device_remove(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let Some(req) = json_body::<RemoveDevice>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    if let Err(e) = app.logins.sign_out(req.id).await {
        app.report("device_remove", "store_unavailable", e.to_string());
        return refusal(GatewayCode::StoreUnavailable);
    }
    let mut r = json_response(StatusCode::OK, json!({}));
    if req.id == login.id {
        r.headers_mut()
            .insert(header::SET_COOKIE, login_cookie("", 0));
    }
    r
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenewLogin {
    passphrase: String,
}

/// `POST /api/devices/renew {passphrase}`: the asking device's live login
/// lasts the configured hours from now, with the same token. The passphrase
/// is asked again, under the sign-in throttle, so a login cannot extend
/// itself without the owner. An expired login is renewed by signing in.
async fn device_renew(
    State(app): State<Arc<App>>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<SocketAddr>>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let peer = peer.map(|axum::Extension(axum::extract::ConnectInfo(a))| a.ip());
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let Some(req) = json_body::<RenewLogin>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let _permit = match passphrase_proved(&app, peer, req.passphrase, "device_renew").await {
        Ok(p) => p,
        Err(r) => return r,
    };
    match app.logins.renew(login.id, app.login_hours).await {
        Ok(Some(renewed)) => {
            let mut r = json_response(
                StatusCode::OK,
                json!({"device": renewed.device, "expires_at": renewed.expires_at_ms}),
            );
            // The same token, for as long as the login now lasts.
            if let Some(token) = cookie_token(&headers) {
                r.headers_mut().insert(
                    header::SET_COOKIE,
                    login_cookie(token, i64::from(app.login_hours) * 3600),
                );
            }
            r
        }
        // Expired or removed between the check and the store.
        Ok(None) => refusal(GatewayCode::NotSignedIn),
        Err(e) => {
            app.report("device_renew", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let status = app.kernel.status().borrow().clone();
    let mut me = json!({
        "device": login.device,
        "expires_at": login.expires_at_ms,
        "kernel": status,
    });
    if let Some(name) = app.service_name {
        me["services"] = name.into();
    }
    json_response(StatusCode::OK, me)
}

async fn command(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Some(params) = json_body::<CommandParams>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    // The gateway's own commands use reserved prefixes, so a device's
    // command can never share an ID with one of them.
    if reserved_command_id(&params.id) {
        return refusal(GatewayCode::BadRequest);
    }
    let model = match &params.command {
        Command::SessionOpen { config, .. } => Some(config.model.clone()),
        _ => None,
    };
    let kernel = app.kernel.clone();
    let answer = match tokio::task::spawn_blocking(move || kernel.command(&params)).await {
        Ok(a) => a,
        Err(e) => {
            app.report("command", "outcome_unknown", e.to_string());
            return refusal(GatewayCode::OutcomeUnknown);
        }
    };
    if let (Some(model), Ok(result)) = (model, &answer) {
        note_model(&app, result, &model).await;
    }
    match answer {
        Ok(result) => json_response(StatusCode::OK, json!({ "result": result })),
        Err(CommandError::Refused(r)) => {
            json_response(StatusCode::CONFLICT, json!({ "refused": r }))
        }
        Err(CommandError::Gateway(code)) => refusal(code),
    }
}

/// Notes the model of the chat that `result` says was opened, which the
/// kernel's events do not: a reaction to one of its messages is kept with it.
/// The chat is open either way, so a store that cannot be used is reported
/// and no more.
async fn note_model(app: &App, result: &CommandResult, model: &str) {
    let (CommandResult::Admitted { receipt } | CommandResult::Duplicate { receipt }) = result
    else {
        return;
    };
    let Admitted::Opened { session } = receipt.admitted else {
        return;
    };
    let noted = match EventSessionId::new(session.to_string()) {
        Ok(s) => app.reactions.opened(&s, model).await,
        Err(e) => Err(reactions::ReactionsError(e.to_string())),
    };
    if let Err(e) = noted {
        app.report("chat_model", "store_unavailable", e.to_string());
    }
}

/// The deliverer, for a device already checked: same origin for a write,
/// and a live login.
async fn deliverer(
    app: &App,
    uri: &Uri,
    headers: &HeaderMap,
    write: bool,
) -> Result<Deliverer, Response> {
    if write {
        same_origin(headers, uri)?;
    }
    signed_in(app, headers).await?;
    app.deliverer
        .clone()
        .ok_or_else(|| refusal(GatewayCode::StoreUnavailable))
}

fn answered<T: Serialize>(key: &str, out: Result<T, GatewayCode>) -> Response {
    match out {
        Ok(v) => {
            let mut body = serde_json::Map::new();
            body.insert(key.to_owned(), json!(v));
            json_response(StatusCode::OK, serde_json::Value::Object(body))
        }
        Err(code) => refusal(code),
    }
}

async fn repositories(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let names: Vec<_> = app
        .working_copies
        .iter()
        .flat_map(WorkingCopies::names)
        .map(|name| json!({ "name": name }))
        .collect();
    json_response(StatusCode::OK, json!({ "repositories": names }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyRequest {
    repository: String,
    /// The device's identifier for this open: the same again after a lost
    /// answer gets the same copy.
    request: String,
}

/// A working copy for one open. The device names its path in the open's
/// `write_roots`; nothing here touches the copy again.
async fn working_copy(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Some(req) = json_body::<CopyRequest>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    if !crate::working_copies::valid_request(&req.request) {
        return refusal(GatewayCode::BadRequest);
    }
    if app.working_copies.is_none() {
        return refusal(GatewayCode::UnknownRepository);
    }
    // The copy is made in a task of its own, which finishes and cleans up
    // after itself, and reports its failures, even when the device goes
    // away mid-clone (the lost answer this route is built for). The device's
    // retry with the same request then finds the finished copy.
    let task = tokio::spawn(make_copy(app.clone(), req));
    let made = match task.await {
        Ok(made) => made,
        Err(e) => {
            app.report("working_copy", "working_copy_failed", e.to_string());
            return refusal(GatewayCode::WorkingCopyFailed);
        }
    };
    match made {
        Ok((repository, path)) => json_response(
            StatusCode::OK,
            json!({ "repository": repository, "path": path }),
        ),
        Err(CopyError::UnknownRepository) => refusal(GatewayCode::UnknownRepository),
        Err(CopyError::BadRequest) => refusal(GatewayCode::BadRequest),
        Err(CopyError::Failed { .. }) => refusal(GatewayCode::WorkingCopyFailed),
    }
}

/// Makes one working copy, one at a time, and reports what went wrong. Its
/// answer is the repository and the copy's path as text.
async fn make_copy(app: Arc<App>, req: CopyRequest) -> Result<(String, String), CopyError> {
    let Some(copies) = &app.working_copies else {
        return Err(CopyError::UnknownRepository);
    };
    let made = {
        let _one = app.copying.lock().await;
        copies.make(&req.repository, &req.request).await
    };
    match made {
        Ok(copy) => {
            if let Some(leftover) = copy.leftover {
                app.report("working_copy_cleanup", "staging_left", leftover);
            }
            match copy.path.to_str() {
                Some(path) => Ok((copy.repository, path.to_owned())),
                None => {
                    let detail = "the copy's path is not UTF-8".to_owned();
                    app.report("working_copy_place", "working_copy_failed", detail.clone());
                    Err(CopyError::Failed {
                        stage: "working_copy_place",
                        detail,
                    })
                }
            }
        }
        Err(CopyError::Failed { stage, detail }) => {
            app.report(stage, "working_copy_failed", detail.clone());
            Err(CopyError::Failed { stage, detail })
        }
        Err(e) => Err(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PostMessage {
    id: String,
    session: String,
    text: String,
}

/// `POST /api/messages`: the owner's message for a session, under the
/// device's ID for it.
async fn message_post(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let d = match deliverer(&app, &uri, &headers, true).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let Some(req) = json_body::<PostMessage>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let Some(session) = decimal::parse(&req.session) else {
        return refusal(GatewayCode::BadRequest);
    };
    answered("message", d.post(req.id, session, req.text).await)
}

/// `POST /api/messages/ID/take-back`.
async fn message_take_back(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    match deliverer(&app, &uri, &headers, true).await {
        Ok(d) => answered("message", d.take_back(id).await),
        Err(r) => r,
    }
}

/// `POST /api/messages/ID/send`: send a message kept back or refused.
async fn message_send(
    State(app): State<Arc<App>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    match deliverer(&app, &uri, &headers, true).await {
        Ok(d) => answered("message", d.send(id).await),
        Err(r) => r,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessagesQuery {
    session: Option<String>,
}

/// `GET /api/messages?session=ID`: the messages that are not finished, and
/// the holds.
async fn messages_list(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    q: Result<Query<MessagesQuery>, QueryRejection>,
) -> Response {
    let d = match deliverer(&app, &uri, &headers, false).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let Ok(Query(q)) = q else {
        return refusal(GatewayCode::BadRequest);
    };
    let session = match q.session.as_deref().map(decimal::parse) {
        None => None,
        Some(Some(s)) => Some(s),
        Some(None) => return refusal(GatewayCode::BadRequest),
    };
    match d.list(session).await {
        Ok(l) => json_response(StatusCode::OK, json!(l)),
        Err(code) => refusal(code),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopRequest {
    id: String,
    session: String,
    commands: Vec<CommandParams>,
}

/// `POST /api/stop`: one recorded stop: the hold, then the device's cancel
/// or restart, forwarded as made. It works while the database is down.
async fn stop(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in_to_stop(&app, &headers).await {
        return r;
    }
    let Some(d) = app.deliverer.clone() else {
        return refusal(GatewayCode::StoreUnavailable);
    };
    let Some(req) = json_body::<StopRequest>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let Some(session) = decimal::parse(&req.session) else {
        return refusal(GatewayCode::BadRequest);
    };
    answered("hold", d.stop(req.id, session, req.commands).await)
}

/// `POST /api/holds/ID/lift`.
async fn hold_lift(
    State(app): State<Arc<App>>,
    Path(session): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let d = match deliverer(&app, &uri, &headers, true).await {
        Ok(d) => d,
        Err(r) => return r,
    };
    let Some(session) = decimal::parse(&session) else {
        return refusal(GatewayCode::BadRequest);
    };
    match d.lift(session).await {
        Ok(()) => json_response(StatusCode::OK, json!({})),
        Err(code) => refusal(code),
    }
}

/// `/api/events`'s query. An unknown member is refused rather than ignored:
/// a misspelled `session` would otherwise give the device every session's
/// events as if they were one session's.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventsQuery {
    after: Option<String>,
    /// Only this session's events.
    session: Option<String>,
}

fn parse_after(s: &str) -> Option<After> {
    match s {
        "start" => Some(After::Start),
        "head" => Some(After::Head),
        c => Position::try_from(c.to_owned()).ok().map(After::Cursor),
    }
}

async fn events(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    q: Result<Query<EventsQuery>, QueryRejection>,
) -> Response {
    let Some(token) = cookie_token(&headers) else {
        return refusal(GatewayCode::NotSignedIn);
    };
    let login = match admitted(&app, app.logins.check(token).await) {
        Ok(l) => l,
        Err(r) => return r,
    };
    // After the login, as on every route: a request with none learns
    // nothing, not even that its query is wrong.
    let Ok(Query(q)) = q else {
        return refusal(GatewayCode::BadRequest);
    };
    let resume = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty());
    let Some(after) = resume.or(q.after.as_deref()).and_then(parse_after) else {
        return refusal(GatewayCode::BadRequest);
    };
    let filter = match q.session.as_deref().map(EventSessionId::new) {
        None => None,
        Some(Ok(session)) => Some(Filter {
            session: Some(session),
            groups: None,
        }),
        Some(Err(_)) => return refusal(GatewayCode::BadRequest),
    };
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(relay(app, login, token_digest(token), after, filter, tx));
    let mut r = Sse::new(ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
        .into_response();
    no_store(&mut r);
    r
}

type Tx = mpsc::Sender<Result<SseEvent, Infallible>>;

/// Sends one event. `false`: the device has gone.
async fn send(tx: &Tx, e: SseEvent) -> bool {
    tx.send(Ok(e)).await.is_ok()
}

fn is_after(after: &After, p: Position) -> bool {
    match after {
        After::Start => true,
        After::Cursor(c) => p > *c,
        // Resolved by the first read before any event is sent.
        After::Head => false,
    }
}

/// Whether `e` passes the device's filter.
fn wanted(filter: Option<&Filter>, e: &LoggedEvent) -> bool {
    filter.is_none_or(|f| f.matches(e))
}

/// One device's stream: from its cursor through the log, then live, with
/// only the events `filter` passes when it has one. It ends when the device
/// goes, its login ends, or the kernel refuses its read; and it changes
/// nothing at the kernel when it ends. `digest` is of the login's token, to
/// ask about the login again.
async fn relay(
    app: Arc<App>,
    login: Login,
    digest: [u8; 32],
    mut after: After,
    filter: Option<Filter>,
    tx: Tx,
) {
    let mut live = app.kernel.live();
    let mut status = app.kernel.status();
    let mut outbox = app.deliverer.as_ref().map(Deliverer::updates);
    // Only the stream of every session's events, which each device has one
    // of, says that another device added an account.
    let mut keys = filter.is_none().then(|| app.add_keys.told());
    let status_event = |s: &crate::kernel::Status| {
        SseEvent::default()
            .event("status")
            .data(serde_json::to_string(s).unwrap_or_default())
    };
    let first = status.borrow_and_update().clone();
    if !send(&tx, status_event(&first)).await {
        return;
    }
    // When the login expires, as last read: a renewal moves it, so each
    // recheck takes the store's expiry, and reaching it reads the login again
    // before the stream is ended.
    let mut until = expiry_instant(login.expires_at_ms);
    let mut recheck = tokio::time::interval(app.recheck);
    recheck.tick().await;
    let ended = |code: GatewayCode| {
        SseEvent::default()
            .event("login")
            .data(json!({"code": code_str(code)}).to_string())
    };
    'catch_up: loop {
        // From the device's cursor to the head of the log.
        loop {
            // A filtered catch-up can read many empty pages in a row, and
            // sends nothing while it does. So before each read, as the live
            // loop does while it waits: stop for a device that has gone, and
            // end the stream for a login that has expired or been signed out.
            if tx.is_closed() {
                return;
            }
            if tokio::time::Instant::now() >= until {
                match at_expiry(&app, digest).await {
                    Ok(later) => until = later,
                    Err(code) => {
                        let _ = send(&tx, ended(code)).await;
                        return;
                    }
                }
            }
            tokio::select! {
                biased;
                _ = recheck.tick() => match login_recheck(&app, digest).await {
                    Err(code) => {
                        let _ = send(&tx, ended(code)).await;
                        return;
                    }
                    Ok(Some(later)) => until = later,
                    Ok(None) => {}
                },
                () = std::future::ready(()) => {}
            }
            let params = ReadParams {
                after,
                filter: filter.clone(),
                limit: Some(READ_PAGE),
            };
            let kernel = app.kernel.clone();
            let read = tokio::task::spawn_blocking(move || kernel.read(&params)).await;
            match &read {
                Ok(Ok(page)) => {
                    for e in &page.events {
                        if !send(&tx, kernel_event(e)).await {
                            return;
                        }
                    }
                    let next = match &page.next {
                        Cursor::Start => After::Start,
                        Cursor::At(p) => After::Cursor(*p),
                    };
                    // A filtered page can be empty below the head: the
                    // kernel examines a bounded number of events per read
                    // and moves `next` past them. Only a page that reaches
                    // the head, or moves nowhere, ends the catch-up.
                    let done = page.next == page.head || (page.events.is_empty() && next == after);
                    after = next;
                    if done {
                        break;
                    }
                }
                Ok(Err(ReadError::Refused(r))) => {
                    let data = serde_json::to_string(&r).unwrap_or_default();
                    let _ = send(&tx, SseEvent::default().event("refused").data(data)).await;
                    return;
                }
                Ok(Err(ReadError::Gateway(_))) | Err(_) => {
                    if let Err(e) = &read {
                        app.report("stream_read", "read_task_failed", e.to_string());
                    }
                    // The kernel cannot be read now. Wait for the
                    // subscription to come back, then read again.
                    let s = status.borrow_and_update().clone();
                    if !send(&tx, status_event(&s)).await {
                        return;
                    }
                    tokio::select! {
                        () = tx.closed() => return,
                        () = tokio::time::sleep_until(until) => match at_expiry(&app, digest).await {
                            Ok(later) => until = later,
                            Err(code) => {
                                let _ = send(&tx, ended(code)).await;
                                return;
                            }
                        },
                        // A sign-out elsewhere ends the stream within
                        // `recheck`, kernel or no kernel.
                        _ = recheck.tick() => match login_recheck(&app, digest).await {
                            Err(code) => {
                                let _ = send(&tx, ended(code)).await;
                                return;
                            }
                            Ok(Some(later)) => until = later,
                            Ok(None) => {}
                        },
                        _ = live.recv() => {}
                        _ = status.changed() => {}
                        by = keys_recv(&mut keys) => {
                            if by != Some(login.id) && !send(&tx, accounts_event()).await {
                                return;
                            }
                        }
                        u = outbox_recv(&mut outbox) => {
                            if !relay_update(&tx, filter.as_ref(), &mut outbox, u).await {
                                return;
                            }
                        }
                    }
                    continue;
                }
            }
        }
        // Live, from the one subscription.
        loop {
            tokio::select! {
                () = tx.closed() => return,
                () = tokio::time::sleep_until(until) => match at_expiry(&app, digest).await {
                    Ok(later) => until = later,
                    Err(code) => {
                        let _ = send(&tx, ended(code)).await;
                        return;
                    }
                },
                _ = recheck.tick() => match login_recheck(&app, digest).await {
                    Err(code) => {
                        let _ = send(&tx, ended(code)).await;
                        return;
                    }
                    Ok(Some(later)) => until = later,
                    Ok(None) => {}
                },
                changed = status.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let s = status.borrow_and_update().clone();
                    if !send(&tx, status_event(&s)).await {
                        return;
                    }
                }
                by = keys_recv(&mut keys) => {
                    if by != Some(login.id) && !send(&tx, accounts_event()).await {
                        return;
                    }
                }
                u = outbox_recv(&mut outbox) => {
                    if !relay_update(&tx, filter.as_ref(), &mut outbox, u).await {
                        return;
                    }
                }
                msg = live.recv() => match msg {
                    Ok(Live::Events(events)) => {
                        // The one subscription carries every event; the
                        // filter is this device's. The cursor moves only
                        // past events sent: a read from it after a
                        // resubscription passes over the others again.
                        for e in events.iter() {
                            if is_after(&after, e.position) && wanted(filter.as_ref(), e) {
                                if !send(&tx, kernel_event(e)).await {
                                    return;
                                }
                                after = After::Cursor(e.position);
                            }
                        }
                    }
                    Ok(Live::Resubscribed) | Err(broadcast::error::RecvError::Lagged(_)) => {
                        continue 'catch_up;
                    }
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }
}

/// The login whose device next adds an account; `None` when this stream fell
/// behind and missed whose. Never, without a receiver.
async fn keys_recv(rx: &mut Option<broadcast::Receiver<i64>>) -> Option<i64> {
    match rx {
        Some(r) => match r.recv().await {
            Ok(login) => Some(login),
            Err(broadcast::error::RecvError::Lagged(_)) => None,
            // The gateway is stopping.
            Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

fn accounts_event() -> SseEvent {
    SseEvent::default().event("accounts").data("{}")
}

/// The next change to the owner's messages or holds; never, without a
/// deliverer.
async fn outbox_recv(
    rx: &mut Option<broadcast::Receiver<Update>>,
) -> Result<Update, broadcast::error::RecvError> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

/// Sends one change as an `outbox` event, if it passes the device's
/// filter. `false`: end the stream. A stream that fell behind the changes
/// ends, so the device reconnects and lists the messages again
/// (`GET /api/messages`) rather than miss one.
async fn relay_update(
    tx: &Tx,
    filter: Option<&Filter>,
    rx: &mut Option<broadcast::Receiver<Update>>,
    u: Result<Update, broadcast::error::RecvError>,
) -> bool {
    match u {
        Ok(u) => {
            let session = match &u {
                Update::Message(m) => m.session,
                Update::Hold { session, .. } => *session,
            };
            let wanted = filter
                .and_then(|f| f.session.as_ref())
                .is_none_or(|s| s.as_str() == session.to_string());
            if !wanted {
                return true;
            }
            let data = serde_json::to_string(&u).unwrap_or_default();
            send(tx, SseEvent::default().event("outbox").data(data)).await
        }
        Err(broadcast::error::RecvError::Lagged(_)) => false,
        Err(broadcast::error::RecvError::Closed) => {
            *rx = None;
            true
        }
    }
}

/// A stream's login, read again: `Err(code)` once it has ended; otherwise
/// the expiry it has now, when the store answered. A renewal
/// (`POST /api/devices/renew`) moves that expiry later. A store that cannot
/// be read is reported and keeps the stream (`Ok(None)`): the expiry it
/// last knew still ends it on time.
async fn login_recheck(
    app: &App,
    digest: [u8; 32],
) -> Result<Option<tokio::time::Instant>, GatewayCode> {
    match app.logins.check_digest(digest).await {
        Ok(Check::Live(l)) => Ok(Some(expiry_instant(l.expires_at_ms))),
        Ok(Check::Expired) => Err(GatewayCode::LoginExpired),
        Ok(Check::Unknown) => Err(GatewayCode::NotSignedIn),
        Err(e) => {
            app.report("stream_recheck", "store_unavailable", e.to_string());
            Ok(None)
        }
    }
}

/// At the expiry a stream last knew: the login's later expiry if it was
/// renewed meanwhile, or the code to end the stream with. A store that
/// cannot answer then ends it as expired, as the expiry said.
async fn at_expiry(app: &App, digest: [u8; 32]) -> Result<tokio::time::Instant, GatewayCode> {
    match login_recheck(app, digest).await {
        Ok(Some(until)) if until > tokio::time::Instant::now() => Ok(until),
        Ok(_) => Err(GatewayCode::LoginExpired),
        Err(code) => Err(code),
    }
}

fn kernel_event(e: &LoggedEvent) -> SseEvent {
    SseEvent::default()
        .event("kernel")
        .id(e.position.to_string())
        .data(serde_json::to_string(e).unwrap_or_default())
}

/// The monotonic instant of a wall-clock expiry.
fn expiry_instant(expires_at_ms: i64) -> tokio::time::Instant {
    let left = u64::try_from(expires_at_ms.saturating_sub(now_ms())).unwrap_or(0);
    tokio::time::Instant::now() + Duration::from_millis(left)
}

/// The HTTP status of a current-state read's refusal.
fn read_refusal_status(code: ReadRefusalCode) -> StatusCode {
    match code {
        ReadRefusalCode::Invalid => StatusCode::BAD_REQUEST,
        ReadRefusalCode::Forbidden => StatusCode::FORBIDDEN,
        ReadRefusalCode::UnknownSession => StatusCode::NOT_FOUND,
        ReadRefusalCode::ReadFailed => StatusCode::SERVICE_UNAVAILABLE,
        // Not refusals a current-state read makes; passed on as a refusal
        // of the request as it stands.
        ReadRefusalCode::CursorAhead | ReadRefusalCode::HistoryRotated | ReadRefusalCode::Limit => {
            StatusCode::CONFLICT
        }
    }
}

/// One current-state read for a device already signed in, made under the
/// owner's role. `T` is the method's result type: an answer that does not
/// decode as it is the kernel's protocol fault, and is not passed on.
async fn state_read<T, P>(app: Arc<App>, method: &'static str, params: P) -> Response
where
    T: DeserializeOwned + Serialize + Send + 'static,
    P: Serialize + Send + 'static,
{
    match state_answer::<T, P>(&app, method, params).await {
        Ok(result) => json_response(StatusCode::OK, json!({ "result": result })),
        Err(r) => r,
    }
}

/// The kernel's answer to one current-state read, or the response that
/// refuses it.
pub(crate) async fn state_answer<T, P>(
    app: &Arc<App>,
    method: &'static str,
    params: P,
) -> Result<T, Response>
where
    T: DeserializeOwned + Send + 'static,
    P: Serialize + Send + 'static,
{
    let kernel = app.kernel.clone();
    let answer = match tokio::task::spawn_blocking(move || kernel.state::<T>(method, &params)).await
    {
        Ok(a) => a,
        Err(e) => {
            app.report("state_read", "read_task_failed", e.to_string());
            return Err(refusal(GatewayCode::KernelUnreachable));
        }
    };
    answer.map_err(|e| match e {
        ReadError::Refused(r) => refused_read(&r),
        ReadError::Gateway(code) => refusal(code),
    })
}

/// A sessions answer with each session's name, where the name comes from
/// (`name_source`), when the owner last wrote (`last_input_at`, absent when
/// the owner never has), when it last had an input or a turn's end
/// (`last_activity_at`, absent when neither is known) and, for a service's
/// background run only, `run: {service}`, from the gateway's index (the
/// `chats` module). They
/// are as of the answer's `cursor` or later: the index is waited for, up to
/// [`App::index_wait`], and a gateway refusal (`index_behind`) answers if it
/// has not reached that cursor, never a name it cannot vouch for.
async fn with_chats(app: &App, cursor: Cursor, result: impl Serialize) -> Response {
    let Some(chats) = app.needs_you.chats_after(cursor, app.index_wait).await else {
        app.report(
            "sessions_names",
            "index_behind",
            format!("the index has not reached {}", String::from(cursor)),
        );
        return refusal(GatewayCode::IndexBehind);
    };
    let mut value = match serde_json::to_value(&result) {
        Ok(v) => v,
        Err(e) => {
            app.report("sessions_names", "encode_failed", e.to_string());
            return refusal(GatewayCode::KernelProtocol);
        }
    };
    // `sessions.list` answers `{cursor, sessions: [view]}`; `session.state`
    // answers `{cursor, session: view}`.
    let views: Vec<&mut serde_json::Value> = match &mut value {
        serde_json::Value::Object(m) => {
            if m.contains_key("sessions") {
                match m.get_mut("sessions") {
                    Some(serde_json::Value::Array(list)) => list.iter_mut().collect(),
                    _ => Vec::new(),
                }
            } else {
                m.get_mut("session").into_iter().collect()
            }
        }
        _ => Vec::new(),
    };
    for view in views {
        let Some(id) = view
            .get("session")
            .and_then(|s| s.as_str())
            .and_then(|s| EventSessionId::new(s).ok())
        else {
            continue;
        };
        let (name, source) = chats.name(&id);
        if let serde_json::Value::Object(v) = view {
            v.insert("name".into(), json!(name));
            v.insert("name_source".into(), json!(source));
            if let Some(at) = chats.last_input_at(&id) {
                v.insert("last_input_at".into(), json!(at));
            }
            if let Some(at) = chats.last_activity_at(&id) {
                v.insert("last_activity_at".into(), json!(at));
            }
            if let Some(service) = chats.run(&id) {
                v.insert("run".into(), json!({ "service": service }));
            }
        }
    }
    json_response(StatusCode::OK, json!({ "result": value }))
}

pub(crate) fn refused_read(r: &ReadRefusal) -> Response {
    json_response(read_refusal_status(r.code), json!({ "refused": r }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionsQuery {
    /// Leave out closed and abandoned sessions.
    live_only: Option<bool>,
}

async fn sessions_list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    q: Result<Query<SessionsQuery>, QueryRejection>,
) -> Response {
    // The login first: a request with none learns nothing, not even that
    // its query is wrong.
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Ok(Query(q)) = q else {
        return refusal(GatewayCode::BadRequest);
    };
    let params = SessionsListParams {
        live_only: q.live_only.unwrap_or(false),
    };
    match state_answer::<SessionsListResult, _>(&app, method::SESSIONS_LIST, params).await {
        Ok(result) => with_chats(&app, result.cursor, result).await,
        Err(r) => r,
    }
}

async fn session_state(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(session): Path<String>,
) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Ok(session) = session.parse::<SessionId>() else {
        return refusal(GatewayCode::BadRequest);
    };
    let params = SessionStateParams { session };
    match state_answer::<SessionStateResult, _>(&app, method::SESSION_STATE, params).await {
        Ok(result) => with_chats(&app, result.cursor, result).await,
        Err(r) => r,
    }
}

/// Where a session's turns start (`GET /api/sessions/ID/turns`), from the
/// gateway's index. No kernel read: the index answers as of its own cursor,
/// and a turn after that cursor only makes a device's last page longer.
async fn session_turns(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Path(session): Path<String>,
) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Ok(session) = EventSessionId::new(session) else {
        return refusal(GatewayCode::BadRequest);
    };
    // The cursor first: the chats are set before the view that carries it
    // is published, so they are at least as new as it.
    let cursor = app.needs_you.view().kernel_cursor();
    let chats = app.needs_you.chats();
    json_response(
        StatusCode::OK,
        json!({
            "cursor": String::from(cursor),
            "turns": chats.turns(&session),
        }),
    )
}

async fn installation_state(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    state_read::<InstallationStateResult, _>(app, method::INSTALLATION_STATE, NoParams {}).await
}

async fn accounts_list(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    state_read::<AccountsListResult, _>(app, method::ACCOUNTS_LIST, NoParams {}).await
}

async fn manifests_list(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    state_read::<ManifestsListResult, _>(app, method::MANIFESTS_LIST, NoParams {}).await
}

/// The longest a Needs-you read waits for its source to reach `after`.
pub const NEEDS_YOU_WAIT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NeedsYouQuery {
    /// Answer once the kernel source has read past this cursor: the newest
    /// kernel event the device has seen.
    after: Option<String>,
}

async fn needs_you(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    q: Result<Query<NeedsYouQuery>, QueryRejection>,
) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Ok(Query(q)) = q else {
        return refusal(GatewayCode::BadRequest);
    };
    let view = match q.after.as_deref() {
        None => app.needs_you.view(),
        Some("start") => app.needs_you.view(),
        Some(c) => match Position::try_from(c.to_owned()) {
            Ok(p) => {
                app.needs_you
                    .view_after(Cursor::At(p), NEEDS_YOU_WAIT)
                    .await
            }
            Err(_) => return refusal(GatewayCode::BadRequest),
        },
    };
    json_response(StatusCode::OK, json!({ "needs_you": &*view }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dismiss {
    /// The item's ID.
    id: String,
}

/// The longest item ID, in characters (the table's bound).
const ITEM_ID_MAX: usize = 400;

/// "Not needed": the owner dismisses a finished item, for every device.
/// Only an item that offers it can be dismissed (an approval that expired);
/// one still waiting on the owner is refused, and resolved instead. Sending
/// it again changes nothing.
async fn dismiss_needs_you(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Some(Dismiss { id }) = json_body::<Dismiss>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    if id.is_empty() || id.chars().count() > ITEM_ID_MAX {
        return refusal(GatewayCode::BadRequest);
    }
    match app.needs_you.dismissable(&id) {
        Dismissable::Already => return json_response(StatusCode::OK, json!({})),
        Dismissable::Yes => {}
        // Not listed as of the index's cursor: a finished kind may be
        // dismissed ahead of the index (it may be rebuilding); nothing else.
        Dismissable::NotListed if id.starts_with("approval_expired:") => {}
        Dismissable::NotListed | Dismissable::NotFinished => {
            return refusal(GatewayCode::BadRequest);
        }
    }
    match app.dismissals.dismiss(&id).await {
        Ok(seq) => {
            app.needs_you.dismissed(&id, seq);
            json_response(StatusCode::OK, json!({}))
        }
        Err(e) => {
            app.report("needs_you_dismiss", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}
