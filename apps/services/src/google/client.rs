//! Asking Google in the owner's name: the sign-in, the token it is renewed
//! for, and what each answer means.

use std::collections::BTreeSet;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;
use url::form_urlencoded;

use crate::config::read_secret;
use crate::sha256_hex;

/// Where each permission's name begins.
const AUTH: &str = "https://www.googleapis.com/auth/";

/// What the sign-in may also allow: to know whose it is. The program that
/// makes it always asks for these.
const WHO: &[&str] = &[
    "openid",
    "https://www.googleapis.com/auth/userinfo.email",
    "https://www.googleapis.com/auth/userinfo.profile",
];

/// How long before its end a token is renewed.
const EARLY: Duration = Duration::from_secs(60);

/// A part of Google Workspace, each with a permission of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// The calendar's events.
    Calendar,
}

impl Service {
    const ALL: [Service; 1] = [Service::Calendar];

    /// The permission that reads it and does nothing else.
    fn scope(self) -> &'static str {
        match self {
            Service::Calendar => "calendar.events.readonly",
        }
    }

    fn host(self) -> &'static str {
        match self {
            Service::Calendar => "www.googleapis.com",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Service::Calendar => "the calendar",
        }
    }
}

/// One request to Google. There are these two, and neither changes anything
/// of the owner's.
#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    /// `GET` of a path.
    Get {
        /// Google's host for it.
        host: &'static str,
        /// The path and its query.
        path: String,
        /// The token that lets it.
        token: String,
    },
    /// Renews the sign-in: gives a token for it.
    Renew {
        /// The sign-in, as a form.
        form: String,
    },
}

impl fmt::Debug for Request {
    /// Neither the token nor the sign-in, and nothing of what is looked for.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Request::Get { .. } => "Get",
            Request::Renew { .. } => "Renew",
        })
    }
}

/// What Google answered.
#[derive(Debug, Clone)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// The body, whole.
    pub body: Bytes,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoAnswer {
    /// It is longer than is read.
    TooLarge,
    /// Google could not be reached, or did not finish. The reason has nothing
    /// of the request in it.
    Unreachable(String),
}

/// An answer on its way, or why there is none.
pub type Answering<'a> = Pin<Box<dyn Future<Output = Result<Answer, NoAnswer>> + Send + 'a>>;

/// How a request reaches Google: [`super::Https`], or a stub in a test.
pub trait Transport: Send + Sync {
    /// Sends one request.
    fn send<'a>(&'a self, request: &'a Request) -> Answering<'a>;
}

/// Why Google gave nothing that can be used. None of these says that there is
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// There is no sign-in that can be used: its file is missing or wrong.
    NotSignedIn(String),
    /// Google does not take the sign-in any more, and its word for why.
    SignedOut(String),
    /// The sign-in allows these, which nothing here needs.
    TooBroad(String),
    /// The sign-in does not allow reading this.
    NotGranted(Service),
    /// Google refuses this read, and its word for why.
    Refused(String),
    /// There is no such thing, or the owner cannot see it. Google does not
    /// say which.
    NotFound,
    /// Google wants fewer requests.
    Limited,
    /// It is longer than is read.
    TooLarge,
    /// Google cannot be reached, or has a failure of its own.
    Unreachable(String),
    /// Google answered something this code does not understand.
    Unexpected(String),
}

impl Failure {
    /// A stable code for it.
    pub fn code(&self) -> &'static str {
        match self {
            Failure::NotSignedIn(_) => "google_not_signed_in",
            Failure::SignedOut(_) => "google_signed_out",
            Failure::TooBroad(_) => "google_sign_in_too_broad",
            Failure::NotGranted(_) => "google_not_granted",
            Failure::Refused(_) => "google_refused",
            Failure::NotFound => "google_not_found",
            Failure::Limited => "google_limited",
            Failure::TooLarge => "google_too_large",
            Failure::Unreachable(_) => "google_unreachable",
            Failure::Unexpected(_) => "google_unexpected",
        }
    }

    /// What the agent is told: what is wrong, and who can do something.
    pub fn told(&self) -> String {
        match self {
            Failure::NotSignedIn(_) => "Nothing was read: this app is not signed in to Google. \
                                        The owner has to sign in."
                .into(),
            Failure::SignedOut(_) => "Nothing was read: Google does not accept the owner's \
                                      sign-in any more. The owner has to sign in again."
                .into(),
            Failure::TooBroad(_) => "Nothing was read: the owner's Google sign-in allows more \
                                     than reading, so it is not used. The owner has to sign in \
                                     again, for reading only."
                .into(),
            Failure::NotGranted(service) => format!(
                "Nothing was read: the owner's Google sign-in does not allow reading {}. The \
                 owner has to sign in again and allow it.",
                service.name()
            ),
            Failure::Refused(why) => format!("Google refused this read ({why})."),
            Failure::NotFound => {
                "Google has nothing by that ID, or the owner cannot see it.".into()
            }
            Failure::Limited => {
                "Google wants fewer requests. Wait a minute before the next one.".into()
            }
            Failure::TooLarge => "This is too long to read here.".into(),
            Failure::Unreachable(_) => {
                "Google could not be reached, so nothing was read. Try again later.".into()
            }
            Failure::Unexpected(_) => {
                "Google's answer was not understood, so nothing can be said of what is there."
                    .into()
            }
        }
    }

    /// What the operator should know of it, if anything. It has nothing of
    /// what was read or looked for.
    pub(super) fn for_the_operator(&self) -> Option<String> {
        match self {
            Failure::NotFound | Failure::Limited | Failure::TooLarge => None,
            Failure::NotGranted(service) => {
                Some(format!("the sign-in lacks {AUTH}{}", service.scope()))
            }
            Failure::NotSignedIn(why)
            | Failure::SignedOut(why)
            | Failure::TooBroad(why)
            | Failure::Refused(why)
            | Failure::Unreachable(why)
            | Failure::Unexpected(why) => Some(why.clone()),
        }
    }
}

impl From<NoAnswer> for Failure {
    fn from(none: NoAnswer) -> Self {
        match none {
            NoAnswer::TooLarge => Failure::TooLarge,
            NoAnswer::Unreachable(why) => Failure::Unreachable(why),
        }
    }
}

/// The sign-in's file, in the form Google's own programs give it.
#[derive(Deserialize)]
struct SignIn {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

/// What a sign-in was renewed for.
struct Token {
    access: String,
    scopes: BTreeSet<String>,
    /// When it is too near its end to be used.
    until: Instant,
    /// The digest of the file it is from.
    of: String,
}

/// Google, asked in the owner's name.
pub struct Client {
    transport: Arc<dyn Transport>,
    /// The sign-in's file. It is read for every request, so that a new
    /// sign-in is used at once, and one that is removed at once is not.
    sign_in: PathBuf,
    /// Held while it is renewed, so that it is renewed once.
    token: Mutex<Option<Token>>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("sign_in", &self.sign_in)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Google over `transport`, with the sign-in in the file `sign_in`, which
    /// only its owner may read. Nothing is asked yet.
    pub fn new(transport: Arc<dyn Transport>, sign_in: PathBuf) -> Self {
        Client {
            transport,
            sign_in,
            token: Mutex::default(),
        }
    }

    /// The body of the answer to a `GET` of `path` at `service`.
    pub(super) async fn get(&self, service: Service, path: &str) -> Result<Bytes, Failure> {
        let mut tried = None;
        loop {
            let token = self.token(service, tried.as_deref()).await?;
            let request = Request::Get {
                host: service.host(),
                path: path.to_owned(),
                token: token.clone(),
            };
            let answer = self.transport.send(&request).await?;
            match answer.status {
                200 => return Ok(answer.body),
                // A token can end before its time: once, another is asked for.
                401 if tried.is_none() => tried = Some(token),
                401 => return Err(Failure::SignedOut("a new token is refused".into())),
                _ => return Err(failure(&answer)),
            }
        }
    }

    /// A token that may read `service`, and is not `refused`.
    async fn token(&self, service: Service, refused: Option<&str>) -> Result<String, Failure> {
        let text = read_secret(&self.sign_in).map_err(Failure::NotSignedIn)?;
        let of = sha256_hex(text.as_bytes());
        let mut kept = self.token.lock().await;
        let good = kept.take_if(|t| {
            t.of == of && Instant::now() < t.until && Some(t.access.as_str()) != refused
        });
        let token = match good {
            Some(token) => token,
            None => self.renewed(&text, of).await?,
        };
        let token = kept.insert(token);
        if token.scopes.contains(&format!("{AUTH}{}", service.scope())) {
            Ok(token.access.clone())
        } else {
            Err(Failure::NotGranted(service))
        }
    }

    /// Renews the sign-in `text`, whose digest is `of`.
    async fn renewed(&self, text: &str, of: String) -> Result<Token, Failure> {
        // The parser's own words could quote the file.
        let sign_in: SignIn = serde_json::from_str(text).map_err(|e| {
            let at = self.sign_in.display();
            Failure::NotSignedIn(format!("{at} is no sign-in (at column {})", e.column()))
        })?;
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &sign_in.client_id)
            .append_pair("client_secret", &sign_in.client_secret)
            .append_pair("refresh_token", &sign_in.refresh_token)
            .append_pair("grant_type", "refresh_token")
            .finish();
        let asked = Instant::now();
        let answer = self.transport.send(&Request::Renew { form }).await?;
        match answer.status {
            200 => {}
            400 | 401 | 403 => {
                #[derive(Deserialize)]
                struct Said {
                    error: String,
                }
                let why = serde_json::from_slice::<Said>(&answer.body)
                    .map_or_else(|_| "no reason".to_owned(), |said| word(&said.error));
                return Err(Failure::SignedOut(why));
            }
            _ => return Err(failure(&answer)),
        }
        #[derive(Deserialize)]
        struct Given {
            access_token: String,
            expires_in: u64,
            scope: String,
        }
        // Without its scopes nobody can say that it only reads.
        let given: Given = serde_json::from_slice(&answer.body).map_err(|e| {
            Failure::Unexpected(format!("the renewed sign-in (at column {})", e.column()))
        })?;
        let scopes: BTreeSet<String> = given.scope.split_whitespace().map(str::to_owned).collect();
        let more: Vec<String> = scopes
            .iter()
            .filter(|scope| !is_needed(scope))
            .map(|scope| clip(scope))
            .collect();
        if !more.is_empty() {
            return Err(Failure::TooBroad(format!(
                "the sign-in also allows {}",
                more.join(", ")
            )));
        }
        let lasts = Duration::from_secs(given.expires_in).saturating_sub(EARLY);
        Ok(Token {
            access: given.access_token,
            scopes,
            // One that is said to last for ever is renewed within the day.
            until: asked + lasts.min(Duration::from_secs(24 * 60 * 60)),
            of,
        })
    }
}

/// Whether the reads here need the permission `scope`.
fn is_needed(scope: &str) -> bool {
    WHO.contains(&scope)
        || scope
            .strip_prefix(AUTH)
            .is_some_and(|name| Service::ALL.iter().any(|s| s.scope() == name))
}

/// `pairs` as the query of a path, behind `path`.
pub(super) fn with_query(path: &str, pairs: &[(&str, &str)]) -> String {
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    format!("{path}?{query}")
}

/// What an answer that is an error means.
fn failure(answer: &Answer) -> Failure {
    let why = reason(&answer.body);
    match (answer.status, why.as_str()) {
        (404 | 410, _) => Failure::NotFound,
        (429, _)
        | (
            403,
            "rateLimitExceeded"
            | "userRateLimitExceeded"
            | "dailyLimitExceeded"
            | "quotaExceeded"
            | "RATE_LIMIT_EXCEEDED",
        ) => Failure::Limited,
        (403, "exportSizeLimitExceeded") => Failure::TooLarge,
        (400..=499, _) => Failure::Refused(why),
        (500..=599, _) => Failure::Unreachable(format!("it answered {}", answer.status)),
        (status, _) => Failure::Unexpected(format!("it answered {status}")),
    }
}

/// Google's word for what went wrong. Its sentence for it is left out, because
/// that can repeat what was asked.
fn reason(body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Body {
        error: Said,
    }
    #[derive(Deserialize)]
    struct Said {
        #[serde(default)]
        errors: Vec<One>,
        status: Option<String>,
    }
    #[derive(Deserialize)]
    struct One {
        reason: Option<String>,
    }
    let said = serde_json::from_slice::<Body>(body).ok().map(|b| b.error);
    said.and_then(|said| {
        let first = said.errors.into_iter().find_map(|one| one.reason);
        first.or(said.status)
    })
    .map_or_else(|| "no reason".to_owned(), |why| word(&why))
}

/// A word of Google's for the operator and the agent: letters, digits and
/// `_`, and not long.
fn word(text: &str) -> String {
    let plain = !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if plain && text.len() <= 60 {
        text.to_owned()
    } else {
        "a reason that is no word".to_owned()
    }
}

/// A permission's name, as it goes into a diagnostic.
fn clip(scope: &str) -> String {
    super::one_line(scope, 100)
}
