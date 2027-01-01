//! The owner's Google sign-in, which `gws` keeps, and the token that a command
//! is given of it.
//!
//! **A command never opens the saved sign-in itself.** `gws` 0.18.1 deletes it
//! when a command cannot decrypt it, as with a locked keychain, and the owner
//! would have to sign in again. `gws auth export` only reads it. So this
//! process exports it, renews it at Google for a token that lasts about an
//! hour, and gives the command that token, with which `gws` looks for no
//! sign-in.
//!
//! The sign-in is in this process's memory for that one request. It is in no
//! file, no diagnostic and no answer. The token is kept until shortly before
//! its end, so a sign-in the owner takes away can be used for that long.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;
use url::form_urlencoded;

use super::program::{self, NotRun};

/// How long `gws` may take to export the sign-in, and Google to renew it.
const EXPORT_WITHIN: Duration = Duration::from_secs(10);
const RENEW_WITHIN: Duration = Duration::from_secs(10);

/// How long before its end a token is not given out any more: longer than a
/// command may take.
const EARLY: Duration = Duration::from_secs(120);

/// The longest a token is kept, whatever Google says.
const KEPT_MAX: Duration = Duration::from_secs(60 * 60);

/// What Google answered to a renewal.
pub(crate) struct Renewed {
    /// The HTTP status.
    pub(crate) status: u16,
    /// The body, whole.
    pub(crate) body: Bytes,
}

/// A renewal on its way, or why there is no answer.
pub(crate) type Renewing<'a> = Pin<Box<dyn Future<Output = Result<Renewed, String>> + Send + 'a>>;

/// How a renewal reaches Google: [`super::https::Https`], or a stub in a test.
pub(crate) trait Renews: Send + Sync {
    /// Sends the form of one. The error has nothing of it.
    fn renew(&self, form: String) -> Renewing<'_>;
}

/// Why there is no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoToken {
    /// `gws` cannot be started.
    Missing(String),
    /// `gws` does not get at the sign-in it has.
    Locked(String),
    /// `gws` has none.
    NotSignedIn,
    /// Google does not take it any more, and its word for why.
    SignedOut(String),
    /// Google cannot be reached, or has a failure of its own.
    Unreachable(String),
    /// Something this code does not understand.
    Unexpected(String),
}

impl NoToken {
    /// A stable code for it.
    pub(super) fn code(&self) -> &'static str {
        match self {
            NoToken::Missing(_) => "gws_missing",
            NoToken::Locked(_) => "gws_locked",
            NoToken::NotSignedIn => "gws_not_signed_in",
            NoToken::SignedOut(_) => "gws_signed_out",
            NoToken::Unreachable(_) => "gws_google_unreachable",
            NoToken::Unexpected(_) => "gws_unexpected",
        }
    }

    /// What the agent is told: what is wrong, and who can do something.
    pub(super) fn told(&self) -> &'static str {
        match self {
            NoToken::Missing(_) => {
                "Nothing was done: the gws program cannot be started on the owner's Mac. The \
                 owner has to install it, or correct its path in this app's configuration. This \
                 app's log has the reason."
            }
            NoToken::Locked(_) => {
                "Nothing was done: gws could not open the owner's saved Google sign-in. The \
                 Mac's keychain may be locked. The owner has to unlock the Mac, and if that does \
                 not help, sign in again with gws auth login."
            }
            NoToken::NotSignedIn => {
                "Nothing was done: gws is not signed in to Google. The owner has to sign in with \
                 gws auth login on the Mac."
            }
            NoToken::SignedOut(_) => {
                "Nothing was done: Google does not accept the owner's sign-in any more. The \
                 owner has to sign in again with gws auth login on the Mac."
            }
            NoToken::Unreachable(_) => {
                "Nothing was done: Google's sign-in service could not be reached. Try again later."
            }
            NoToken::Unexpected(_) => {
                "Nothing was done: the answer about the owner's Google sign-in was not \
                 understood. The owner can find the reason in this app's log."
            }
        }
    }

    /// What the operator should know of it. It has nothing of the sign-in.
    pub(super) fn detail(&self) -> String {
        match self {
            NoToken::NotSignedIn => "gws has no sign-in".into(),
            NoToken::Missing(why)
            | NoToken::Locked(why)
            | NoToken::SignedOut(why)
            | NoToken::Unreachable(why)
            | NoToken::Unexpected(why) => why.clone(),
        }
    }
}

/// What `gws auth export --unmasked` writes.
#[derive(Deserialize)]
struct Exported {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

struct Token {
    access: String,
    until: Instant,
}

/// The sign-in of the `gws` program at a path.
pub(super) struct SignIn {
    program: PathBuf,
    renews: Arc<dyn Renews>,
    /// Held while it is renewed, so that it is renewed once.
    token: Mutex<Option<Token>>,
}

impl SignIn {
    /// Nothing is run or asked yet.
    pub(super) fn new(program: PathBuf, renews: Arc<dyn Renews>) -> Self {
        SignIn {
            program,
            renews,
            token: Mutex::default(),
        }
    }

    pub(super) fn program(&self) -> &Path {
        &self.program
    }

    /// A token for one command.
    pub(super) async fn token(&self) -> Result<String, NoToken> {
        let mut kept = self.token.lock().await;
        let token = match kept.take_if(|token| Instant::now() < token.until) {
            Some(token) => token,
            None => self.renewed().await?,
        };
        Ok(kept.insert(token).access.clone())
    }

    /// Gives out `token` no more: Google did not take it.
    pub(super) async fn forget(&self, token: &str) {
        let mut kept = self.token.lock().await;
        kept.take_if(|kept| kept.access == token);
    }

    async fn renewed(&self) -> Result<Token, NoToken> {
        let sign_in = self.exported().await?;
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &sign_in.client_id)
            .append_pair("client_secret", &sign_in.client_secret)
            .append_pair("refresh_token", &sign_in.refresh_token)
            .append_pair("grant_type", "refresh_token")
            .finish();
        let asked = Instant::now();
        let answer = tokio::time::timeout(RENEW_WITHIN, self.renews.renew(form))
            .await
            .unwrap_or_else(|_| Err("no answer to the renewal in time".into()))
            .map_err(NoToken::Unreachable)?;
        match answer.status {
            200 => {}
            400 | 401 | 403 => return Err(NoToken::SignedOut(reason(&answer.body))),
            status @ (429 | 500..=599) => {
                return Err(NoToken::Unreachable(format!(
                    "the renewal is answered with {status}"
                )));
            }
            status => {
                return Err(NoToken::Unexpected(format!(
                    "the renewal is answered with {status}"
                )));
            }
        }
        #[derive(Deserialize)]
        struct Given {
            access_token: String,
            expires_in: u64,
        }
        // The parser's own words could quote the token.
        let given: Given = serde_json::from_slice(&answer.body).map_err(|e| {
            NoToken::Unexpected(format!(
                "the renewed sign-in is not understood at column {}",
                e.column()
            ))
        })?;
        let lasts = Duration::from_secs(given.expires_in).min(KEPT_MAX);
        Ok(Token {
            access: given.access_token,
            until: asked + lasts.saturating_sub(EARLY),
        })
    }

    async fn exported(&self) -> Result<Exported, NoToken> {
        // In the root directory no `.env` of anybody's is found, which `gws`
        // would load.
        let ran = program::run(
            &self.program,
            &["auth", "export", "--unmasked"],
            &[],
            Path::new("/"),
            EXPORT_WITHIN,
        )
        .await
        .map_err(|e| match e {
            NotRun::Missing(why) => NoToken::Missing(why),
            // It waits for the keychain.
            NotRun::Unfinished(why) => NoToken::Locked(format!("gws auth export: {why}")),
        })?;
        if ran.code == Some(0) {
            return serde_json::from_slice(&ran.output).map_err(|e| {
                NoToken::Unexpected(format!(
                    "what gws auth export gave is not understood at column {}",
                    e.column()
                ))
            });
        }
        // Its own sentence is not repeated, only told apart.
        let said = super::Refusal::of(&ran.output).map_or_else(String::new, |r| r.message);
        Err(if said.contains("No encrypted credentials") {
            NoToken::NotSignedIn
        } else if said.contains("decrypt") {
            NoToken::Locked("gws cannot decrypt its sign-in".into())
        } else {
            NoToken::Unexpected(format!("gws auth export ended with {:?}", ran.code))
        })
    }
}

/// Google's word for why a sign-in is not renewed.
fn reason(body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct Said {
        error: String,
    }
    let plain = |word: &String| {
        !word.is_empty()
            && word.len() <= 60
            && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    serde_json::from_slice::<Said>(body)
        .ok()
        .map(|said| said.error)
        .filter(plain)
        .unwrap_or_else(|| "no reason was given".into())
}
