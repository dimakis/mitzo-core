//! A form with a secret in it: what every route that takes one does before
//! it reads the secret, and how it reads it (docs/harnesses.md, section 5.8).
//! Today that is adding an API key ([`crate::add_key`]).
//!
//! - **Only the owner's own page.** The login is checked here. The request
//!   must carry this origin (one with no `Origin` is refused, unlike on the
//!   other routes) and a one-use token, in a header, that only a page of
//!   this origin can have read. No page of ours can be framed.
//! - **One buffer.** The body is read into one buffer that is cleared. What
//!   is not cleared: the HTTP and TLS libraries' own buffers, until they are
//!   used again.
//! - **Once.** A request whose token was used already is answered that its
//!   outcome is not known.
//! - **To its end.** What a route does with the form goes on when the device
//!   goes away meanwhile (`finish`).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::Response;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};

use crate::http::{App, is_json, json_response, refusal, same_origin, signed_in};
use crate::kernel::GatewayCode;
use crate::logins::{Login, token_digest};

/// The header a form's token is sent in. A page of another origin cannot
/// set it: the browser asks first, and nothing here says yes.
pub const FORM_HEADER: &str = "x-mitzo-form";

/// How long a form's token can be used, and is known to have been used.
const FORM_LIFETIME: Duration = Duration::from_secs(120);

/// The most form tokens kept; past it the oldest goes.
const FORMS_MAX: usize = 256;

/// The longest request body, in bytes: a secret, and what it is for.
const BODY_MAX: usize = 64 * 1024;

/// The forms one route has given out.
pub(crate) struct Forms {
    /// The route's name in diagnostics.
    stage: &'static str,
    given: Mutex<HashMap<[u8; 32], Form>>,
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

impl Forms {
    /// None given out yet, for the route that diagnostics call `stage`.
    pub(crate) fn new(stage: &'static str) -> Self {
        Self {
            stage,
            given: Mutex::default(),
        }
    }

    fn given(&self) -> std::sync::MutexGuard<'_, HashMap<[u8; 32], Form>> {
        let mut given = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        given.retain(|_, f| f.made.elapsed() < FORM_LIFETIME);
        given
    }

    /// A token for one form from `login`; `None` if the system's random
    /// source failed.
    fn give(&self, login: i64) -> Option<String> {
        let mut raw = [0u8; 32];
        mitzo_crypto_provider::rand::fill(&mut raw).ok()?;
        let token = URL_SAFE_NO_PAD.encode(raw);
        let mut given = self.given();
        if given.len() >= FORMS_MAX
            && let Some(oldest) = given.iter().min_by_key(|(_, f)| f.made).map(|(k, _)| *k)
        {
            given.remove(&oldest);
        }
        let form = Form {
            login,
            made: Instant::now(),
            used: false,
        };
        given.insert(token_digest(&token), form);
        Some(token)
    }

    fn take(&self, headers: &HeaderMap, login: i64) -> Taken {
        let Some(token) = headers.get(FORM_HEADER).and_then(|v| v.to_str().ok()) else {
            return Taken::No;
        };
        match self.given().get_mut(&token_digest(token)) {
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

/// Refuses a request that a page of this origin did not make. A browser says
/// where a request came from in `Origin` on every `POST`, and a newer one in
/// `Sec-Fetch-Site` on every request.
fn own_page(
    app: &App,
    stage: &'static str,
    headers: &HeaderMap,
    uri: &Uri,
    post: bool,
) -> Result<(), Response> {
    let site = headers.get("sec-fetch-site");
    if site.is_none_or(|v| v == "same-origin")
        && (!post || headers.contains_key(header::ORIGIN))
        && same_origin(headers, uri).is_ok()
    {
        return Ok(());
    }
    Err(not_ours(
        app,
        stage,
        "it did not come from a page of this origin",
    ))
}

fn not_ours(app: &App, stage: &'static str, why: &str) -> Response {
    app.report(
        stage,
        "forbidden_origin",
        format!("a request for a form with a secret was refused: {why}"),
    );
    refusal(GatewayCode::ForbiddenOrigin)
}

/// Answers a page of the owner's with leave to send one form: `{"form":
/// TOKEN}`.
pub(crate) async fn give(app: &App, forms: &Forms, uri: &Uri, headers: &HeaderMap) -> Response {
    if let Err(r) = own_page(app, forms.stage, headers, uri, false) {
        return r;
    }
    let login = match signed_in(app, headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    match forms.give(login.id) {
        Some(token) => json_response(StatusCode::OK, json!({ "form": token })),
        None => {
            app.report(
                forms.stage,
                "store_unavailable",
                "the system's random source failed".into(),
            );
            refusal(GatewayCode::StoreUnavailable)
        }
    }
}

/// A form that a page of the owner's sent, whose token is now used: whose it
/// is, and what it says. `None` if it is too long, did not arrive or is not
/// JSON; why is not kept, since what the JSON reader says of a body it cannot
/// read may quote it. Whoever takes the value clears it.
pub(crate) async fn take(
    app: &App,
    forms: &Forms,
    uri: &Uri,
    headers: &HeaderMap,
    body: Body,
) -> Result<(Login, Option<Value>), Response> {
    own_page(app, forms.stage, headers, uri, true)?;
    let login = signed_in(app, headers).await?;
    if !is_json(headers) {
        return Err(refusal(GatewayCode::BadRequest));
    }
    match forms.take(headers, login.id) {
        Taken::Now => {}
        Taken::Before => return Err(refusal(GatewayCode::OutcomeUnknown)),
        Taken::No => {
            return Err(not_ours(app, forms.stage, "it had no token of its login's"));
        }
    }
    let form = read_body(body)
        .await
        .and_then(|b| serde_json::from_slice(&b).ok());
    Ok((login, form))
}

/// Runs `work` in a task of its own, which finishes when the device goes
/// away: its answer is recorded and the other devices are told all the same.
pub(crate) async fn finish(
    app: &App,
    forms: &Forms,
    work: impl Future<Output = Response> + Send + 'static,
) -> Response {
    tokio::spawn(work).await.unwrap_or_else(|_| {
        app.report(forms.stage, "outcome_unknown", "the task failed".into());
        refusal(GatewayCode::OutcomeUnknown)
    })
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
