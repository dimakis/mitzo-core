//! Adding an API key from a signed-in device: `account.add_key`
//! (docs/harnesses.md, section 5.8; kernel note revision 24, section 4.3,
//! rule `ENROL-key`).
//!
//! | Request | What it does |
//! |---|---|
//! | `GET /api/accounts/add-key` | `{"form": TOKEN}`: this login's leave to send one form |
//! | `POST /api/accounts/add-key` `{label, kind, models, value}` | Hands the key to the kernel, once |
//! | `GET /api/accounts/key-tries` | `{"tries": […]}`: the record of tries ([`crate::key_tries`]) |
//! | `POST /api/accounts/key-tries/seen` `{ids}` | The owner has seen these on this device |
//!
//! **This route is the only way to the call.** It takes no command, and no
//! command, message or service route reaches it.
//!
//! - **Only the owner's own page.** The login is checked here. The request
//!   must carry this origin (one with no `Origin` is refused, unlike on the
//!   other routes) and a one-use token, in a header, that only a page of
//!   this origin can have read. No page of ours can be framed.
//! - **The key is nowhere else.** The body is read into one buffer that is
//!   cleared, and what is made of it is cleared when dropped. No answer,
//!   diagnostic or record has any of it, and a name that looks like the key
//!   is refused and not recorded. What is not cleared: the HTTP and TLS
//!   libraries' own buffers, until they are used again.
//! - **Once.** Nothing here sends a key again. A request whose token was
//!   used already is answered that its outcome is not known.
//! - **Every try is recorded**, before the key is sent; if it cannot be,
//!   nothing is sent. The owner's other devices are told of each one that
//!   saved a key, or may have. The device's going away meanwhile stops none
//!   of this.
//!
//! Answers: `200 {"result": {"ready": …, "credential": ID}}`; `{"refused":
//! {code, member}}`, the kernel's own refusal, with 400 (`invalid`), 403
//! (`forbidden`), 409 (`label_in_use`) or 503 (`store_failed`,
//! `store_unknown`); or a gateway refusal. Of those only `outcome_unknown`
//! leaves it open whether the key was saved.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::BodyExt;
use mitzo_client_transport::account::{
    AddKeyParams, AddKeyRefusal, AddKeyRefusalCode, AddKeyResult, ApiKeyKind, Member,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::{Zeroize, Zeroizing};

use crate::http::{App, is_json, json_body, json_response, refusal, same_origin, signed_in};
use crate::kernel::{AddKeyError, GatewayCode};
use crate::key_tries::{Answer, KeyTries};
use crate::logins::{Login, token_digest};
use crate::push::{NoPush, Notice, Push};

/// The header a form's token is sent in. A page of another origin cannot
/// set it: the browser asks first, and nothing here says yes.
pub const FORM_HEADER: &str = "x-mitzo-form";

/// How long a form's token can be used, and is known to have been used.
const FORM_LIFETIME: Duration = Duration::from_secs(120);

/// The most form tokens kept; past it the oldest goes.
const FORMS_MAX: usize = 256;

/// The longest request body, in bytes: a key, its name and its models.
const BODY_MAX: usize = 64 * 1024;

/// How many characters of the key in the name make the name one.
const KEY_LIKE: usize = 8;

/// The most tries one request marks as seen.
const SEEN_MAX: usize = 200;

/// What this route keeps.
pub struct AddKeys {
    /// The record of tries.
    pub tries: Arc<KeyTries>,
    /// Where the other devices' notices go.
    pub push: Arc<dyn Push>,
    forms: Mutex<HashMap<[u8; 32], Form>>,
    /// The login whose device added an account, or may have: every other
    /// device's stream then says that there is something to read.
    told: broadcast::Sender<i64>,
}

impl std::fmt::Debug for AddKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddKeys").finish_non_exhaustive()
    }
}

struct Form {
    login: i64,
    made: Instant,
    used: bool,
}

/// What a request's form token is.
#[derive(Debug, PartialEq, Eq)]
enum Taken {
    /// This login's, and unused until now.
    Now,
    /// This login's, and used before: the request is a repeat.
    Before,
    /// Absent, unknown, too old, or another login's.
    No,
}

impl AddKeys {
    /// With `tries` as the record and `push` for the notices.
    pub fn new(tries: Arc<KeyTries>, push: Arc<dyn Push>) -> Self {
        Self {
            tries,
            push,
            forms: Mutex::default(),
            told: broadcast::channel(16).0,
        }
    }

    /// The logins whose devices add an account from now on.
    pub(crate) fn told(&self) -> broadcast::Receiver<i64> {
        self.told.subscribe()
    }

    fn forms(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], Form>> {
        let mut forms = self.forms.lock().unwrap_or_else(PoisonError::into_inner);
        forms.retain(|_, f| f.made.elapsed() < FORM_LIFETIME);
        forms
    }

    /// A token for one form from `login`; `None` if the system's random
    /// source failed.
    fn form(&self, login: i64) -> Option<String> {
        let mut raw = [0u8; 32];
        mitzo_crypto_provider::rand::fill(&mut raw).ok()?;
        let token = URL_SAFE_NO_PAD.encode(raw);
        let mut forms = self.forms();
        if forms.len() >= FORMS_MAX
            && let Some(oldest) = forms.iter().min_by_key(|(_, f)| f.made).map(|(k, _)| *k)
        {
            forms.remove(&oldest);
        }
        let form = Form {
            login,
            made: Instant::now(),
            used: false,
        };
        forms.insert(token_digest(&token), form);
        Some(token)
    }

    fn take_form(&self, headers: &HeaderMap, login: i64) -> Taken {
        let Some(token) = headers.get(FORM_HEADER).and_then(|v| v.to_str().ok()) else {
            return Taken::No;
        };
        match self.forms().get_mut(&token_digest(token)) {
            Some(f) if f.login == login => {
                if std::mem::replace(&mut f.used, true) {
                    Taken::Before
                } else {
                    Taken::Now
                }
            }
            _ => Taken::No,
        }
    }
}

impl Default for AddKeys {
    /// Its record in memory, and no notifications.
    fn default() -> Self {
        Self::new(Arc::new(KeyTries::memory()), Arc::new(NoPush))
    }
}

/// Refuses a request that a page of this origin did not make. A browser says
/// where a request came from in `Origin` on every `POST`, and a newer one in
/// `Sec-Fetch-Site` on every request.
fn own_page(app: &App, headers: &HeaderMap, uri: &Uri, post: bool) -> Result<(), Response> {
    let site = headers.get("sec-fetch-site");
    if site.is_none_or(|v| v == "same-origin")
        && (!post || headers.contains_key(header::ORIGIN))
        && same_origin(headers, uri).is_ok()
    {
        return Ok(());
    }
    Err(not_ours(app, "it did not come from a page of this origin"))
}

fn not_ours(app: &App, why: &str) -> Response {
    app.report(
        "add_key",
        "forbidden_origin",
        format!("a request to add a key was refused: {why}"),
    );
    refusal(GatewayCode::ForbiddenOrigin)
}

/// `GET /api/accounts/add-key`.
pub(crate) async fn form(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    if let Err(r) = own_page(&app, &headers, &uri, false) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    match app.add_keys.form(login.id) {
        Some(token) => json_response(StatusCode::OK, json!({ "form": token })),
        None => {
            app.report(
                "add_key",
                "store_unavailable",
                "the system's random source failed".into(),
            );
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

/// `POST /api/accounts/add-key`.
pub(crate) async fn add(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(r) = own_page(&app, &headers, &uri, true) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    if !is_json(&headers) {
        return refusal(GatewayCode::BadRequest);
    }
    match app.add_keys.take_form(&headers, login.id) {
        Taken::Now => {}
        Taken::Before => return refusal(GatewayCode::OutcomeUnknown),
        Taken::No => return not_ours(&app, "it had no token of its login's"),
    }
    let asked = Asked::read(body).await;
    // In a task of its own, which finishes when the device goes away: the
    // answer is recorded and the other devices are told all the same.
    match tokio::spawn(add_once(app.clone(), login, asked)).await {
        Ok(r) => r,
        Err(_) => {
            app.report("add_key", "outcome_unknown", "the task failed".into());
            refusal(GatewayCode::OutcomeUnknown)
        }
    }
}

/// A form as read: what of it can be recorded, and what to send.
struct Asked {
    label: Option<String>,
    kind: Option<&'static str>,
    params: Result<AddKeyParams, AddKeyRefusal>,
}

impl Asked {
    async fn read(body: Body) -> Self {
        // What the JSON reader says of a body it cannot read may quote it,
        // so nothing of that is kept.
        let form: Option<Value> = read_body(body)
            .await
            .and_then(|b| serde_json::from_slice(&b).ok());
        Self::of(form.unwrap_or_default())
    }

    fn of(form: Value) -> Self {
        let text = |name: &str| Zeroizing::new(form[name].as_str().unwrap_or_default().to_owned());
        let (label, value) = (text("label"), text("value"));
        let kind = ApiKeyKind::ALL
            .into_iter()
            .map(ApiKeyKind::as_str)
            .find(|k| form["kind"] == *k);
        let mut params = AddKeyParams::decode(form);
        if is_key_like(&label, &value) {
            params = Err(AddKeyRefusal::invalid(Some(Member::Label)));
        }
        // The label is checked first, so it is a name if a later member is
        // at fault, and may be anything if it is, or if none is named.
        let named = match &params {
            Ok(_) => true,
            Err(r) => matches!(
                r.member,
                Some(Member::Kind | Member::Models | Member::Value)
            ),
        };
        Self {
            label: named.then(|| label.to_string()),
            kind,
            params,
        }
    }
}

/// Whether what was typed as the name is the key, or a part of it. It may be,
/// so nothing here copies it.
fn is_key_like(label: &str, value: &str) -> bool {
    label
        .get(..3)
        .is_some_and(|p| p.eq_ignore_ascii_case("sk-"))
        || (label.len() >= KEY_LIKE && value.contains(label))
        || (value.len() >= KEY_LIKE && label.contains(value))
}

/// The body, in one buffer that never grows and is cleared; `None` if it is
/// too long or did not arrive.
async fn read_body(mut body: Body) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::with_capacity(BODY_MAX));
    while let Some(frame) = body.frame().await {
        let Ok(chunk) = frame.ok()?.into_data() else {
            continue;
        };
        let fits = out.len() + chunk.len() <= BODY_MAX;
        if fits {
            out.extend_from_slice(&chunk);
        }
        // Cleared too, where the HTTP library shares its buffer no longer.
        if let Ok(mut chunk) = chunk.try_into_mut() {
            chunk.as_mut().zeroize();
        }
        if !fits {
            return None;
        }
    }
    Some(out)
}

/// Records the try, sends the key once, records the answer and tells the
/// other devices.
async fn add_once(app: Arc<App>, login: Login, asked: Asked) -> Response {
    let Asked {
        label,
        kind,
        params,
    } = asked;
    let label = label.as_deref();
    let tries = &app.add_keys.tries;
    let unrecorded = |e: crate::key_tries::TryError| {
        app.report("add_key_record", "store_unavailable", e.to_string());
    };
    let params = match params {
        Ok(p) => p,
        Err(r) => {
            let recorded = tries.record(&login, label, kind, Answer::Invalid).await;
            recorded.map_or_else(unrecorded, |_| ());
            return refused(&r);
        }
    };
    let id = match tries.record(&login, label, kind, Answer::Asked).await {
        Ok(id) => id,
        // A key is not sent without its record.
        Err(e) => {
            unrecorded(e);
            return refusal(GatewayCode::StoreUnavailable);
        }
    };

    let kernel = app.kernel.clone();
    let sent = tokio::task::spawn_blocking(move || kernel.add_key(&params))
        .await
        .unwrap_or(Err(AddKeyError::Unknown));
    let (answer, response) = answer_of(&sent);
    // Unrecorded, it stays `asked`, which reads as an answer that was lost.
    let recorded = tries.answered(id, answer).await;
    recorded.unwrap_or_else(unrecorded);
    if answer.may_be_saved() {
        tell_others(&app, &login, id, label, answer);
    }
    response
}

/// The answer to record, and the one to give.
fn answer_of(sent: &Result<AddKeyResult, AddKeyError>) -> (Answer, Response) {
    match sent {
        Ok(r) => (
            if r.ready {
                Answer::Added
            } else {
                Answer::AddedNotReady
            },
            json_response(StatusCode::OK, json!({ "result": r })),
        ),
        Err(AddKeyError::Refused(r)) => (
            match r.code {
                AddKeyRefusalCode::Invalid => Answer::Invalid,
                AddKeyRefusalCode::Forbidden => Answer::Forbidden,
                AddKeyRefusalCode::LabelInUse => Answer::LabelInUse,
                AddKeyRefusalCode::StoreFailed => Answer::StoreFailed,
                AddKeyRefusalCode::StoreUnknown => Answer::StoreUnknown,
            },
            refused(r),
        ),
        Err(AddKeyError::NotSent(code)) => (Answer::NotSent, refusal(*code)),
        Err(AddKeyError::Unknown) => (Answer::NoAnswer, refusal(GatewayCode::OutcomeUnknown)),
    }
}

fn refused(r: &AddKeyRefusal) -> Response {
    let status = match r.code {
        AddKeyRefusalCode::Invalid => StatusCode::BAD_REQUEST,
        AddKeyRefusalCode::Forbidden => StatusCode::FORBIDDEN,
        AddKeyRefusalCode::LabelInUse => StatusCode::CONFLICT,
        AddKeyRefusalCode::StoreFailed | AddKeyRefusalCode::StoreUnknown => {
            StatusCode::SERVICE_UNAVAILABLE
        }
    };
    json_response(status, json!({ "refused": r }))
}

/// Tells every device but `login`'s that there is a new account, or may be:
/// a notification where the device has them, and its open stream.
fn tell_others(app: &App, login: &Login, id: i64, label: Option<&str>, answer: Answer) {
    let kind = match answer {
        Answer::Added | Answer::AddedNotReady => "api_key_added",
        _ => "api_key_may_be_added",
    };
    let notice = Notice {
        key: format!("account_key:{id}"),
        kind: kind.into(),
        chat: format!("{}, from {}", label.unwrap_or("An account"), login.device),
        path: "/accounts".into(),
        badge: None,
    };
    app.add_keys.push.notify_others(notice, login.id);
    // An error means that no stream is open: each device reads the record
    // when it next connects.
    let _ = app.add_keys.told.send(login.id);
}

/// `GET /api/accounts/key-tries`.
pub(crate) async fn tries(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    match app.add_keys.tries.list(login.id).await {
        Ok(tries) => json_response(StatusCode::OK, json!({ "tries": tries })),
        Err(e) => {
            app.report("key_tries_read", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    ids: Vec<i64>,
}

/// `POST /api/accounts/key-tries/seen`.
pub(crate) async fn seen(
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
    let ids = match json_body::<Seen>(&headers, &body) {
        Some(Seen { ids }) if ids.len() <= SEEN_MAX => ids,
        _ => return refusal(GatewayCode::BadRequest),
    };
    match app.add_keys.tries.seen(login.id, &ids).await {
        Ok(()) => json_response(StatusCode::OK, json!({})),
        Err(e) => {
            app.report("key_tries_seen", "store_unavailable", e.to_string());
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}
