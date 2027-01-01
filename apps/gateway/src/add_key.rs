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
//! - **Only the owner's own page**, with a one-use token, and read into one
//!   buffer that is cleared ([`crate::secret_form`]).
//! - **The key is nowhere else.** What is made of the form is cleared when
//!   dropped. No answer, diagnostic or record has any of it, and a name that
//!   looks like the key is refused and not recorded.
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

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use mitzo_client_transport::account::{
    AddKeyParams, AddKeyRefusal, AddKeyRefusalCode, AddKeyResult, ApiKeyKind, Member,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

use crate::http::{App, json_body, json_response, refusal, same_origin, signed_in};
use crate::kernel::{AddKeyError, GatewayCode};
use crate::key_tries::{Answer, KeyTries};
use crate::logins::Login;
use crate::push::{NoPush, Notice, Push};
use crate::secret_form::{self, Forms};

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
    forms: Forms,
    /// The login whose device added an account, or may have: every other
    /// device's stream then says that there is something to read.
    told: broadcast::Sender<i64>,
}

impl std::fmt::Debug for AddKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddKeys").finish_non_exhaustive()
    }
}

impl AddKeys {
    /// With `tries` as the record and `push` for the notices.
    pub fn new(tries: Arc<KeyTries>, push: Arc<dyn Push>) -> Self {
        Self {
            tries,
            push,
            forms: Forms::new("add_key"),
            told: broadcast::channel(16).0,
        }
    }

    /// The logins whose devices add an account from now on.
    pub(crate) fn told(&self) -> broadcast::Receiver<i64> {
        self.told.subscribe()
    }
}

impl Default for AddKeys {
    /// Its record in memory, and no notifications.
    fn default() -> Self {
        Self::new(Arc::new(KeyTries::memory()), Arc::new(NoPush))
    }
}

/// `GET /api/accounts/add-key`.
pub(crate) async fn form(State(app): State<Arc<App>>, uri: Uri, headers: HeaderMap) -> Response {
    secret_form::give(&app, &app.add_keys.forms, &uri, &headers).await
}

/// `POST /api/accounts/add-key`.
pub(crate) async fn add(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let forms = &app.add_keys.forms;
    let (login, form) = match secret_form::take(&app, forms, &uri, &headers, body).await {
        Ok(taken) => taken,
        Err(r) => return r,
    };
    let asked = Asked::of(form.unwrap_or_default());
    secret_form::finish(&app, forms, add_once(app.clone(), login, asked)).await
}

/// A form as read: what of it can be recorded, and what to send.
struct Asked {
    label: Option<String>,
    kind: Option<&'static str>,
    params: Result<AddKeyParams, AddKeyRefusal>,
}

impl Asked {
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
