//! Pull requests, as GitHub has them (application spec, section 5.2; slice
//! 25).
//!
//! There are two parts. The reader asks GitHub. The watch ([`Watch`]) keeps
//! each pull request's last reading, and wakes the session it is of when
//! something about it changed. **Nothing starts the watch yet**: the gateway
//! does not say which working copies the sessions have, and nothing delivers
//! a wake.
//!
//! Of the reader:
//!
//! - **It can only read.** A [`Request`] is a `GET` or a GraphQL query, and
//!   there is no way to write another. The credential is one of its own, and
//!   one that GitHub says can write is refused ([`Failure::CanWrite`]).
//! - **It asks for little.** The list of a repository's open pull requests is
//!   a conditional read, which does not count against GitHub's limit while
//!   the list is unchanged ([`Github::open`]). What one pull request is like
//!   is read for several at a time, in one query ([`Github::read`]).
//! - **A failure is never an empty answer.** A pull request that could not be
//!   read whole is named with the reason, and has no reading. A limit that
//!   GitHub sets says until when to wait ([`Failure::Limited`]).
//! - **What a commit changed, and a file in it**, are read at that exact
//!   commit ([`Github::diff`], [`Github::file`]), for the flow runner.

mod content;
mod github;
mod https;
mod news;
mod pushes;
mod query;
mod reading;
mod store;
mod watch;

pub use github::{Credential, Failure, Github, Listed, OpenPull, Read};
pub use https::Https;
pub use reading::{Check, Mergeable, Outcome, PullState, Reading, Review, Thread, Verdict};
pub use store::{Pull, Tracked, Trouble, Wake, Watched};
pub use watch::{Copies, Handed, Later, Parts, Problem, Wakes, Watch, WorkingCopy};

pub(crate) use store::MemoryPulls;

#[cfg(test)]
pub(crate) use github::{AT_ONCE, limited_until};
#[cfg(test)]
pub(crate) use https::{ANSWER_MAX, exchange};
#[cfg(test)]
pub(crate) use pushes::{LOG_MAX, last_pushes};

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;

use axum::body::Bytes;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};

/// A repository on GitHub, as `owner/name`. GitHub ignores the case of both,
/// so they are kept in lower case.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    /// The account it belongs to.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Its name there.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

impl FromStr for Repository {
    type Err = String;

    /// Only the characters GitHub gives a name, so one is safe in a path and
    /// in a query.
    fn from_str(s: &str) -> Result<Self, String> {
        let plain = |part: &str, more: &[u8]| {
            (1..=100).contains(&part.len())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
        };
        match s.split_once('/') {
            Some((owner, name))
                if plain(owner, b"-_") && plain(name, b"-_.") && !matches!(name, "." | "..") =>
            {
                Ok(Repository {
                    owner: owner.to_ascii_lowercase(),
                    name: name.to_ascii_lowercase(),
                })
            }
            _ => Err(format!("{s:?} is not a repository, as owner/name")),
        }
    }
}

impl TryFrom<String> for Repository {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        s.parse()
    }
}

impl From<Repository> for String {
    fn from(r: Repository) -> String {
        r.to_string()
    }
}

/// One read of GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// `GET` of a path.
    Get {
        /// The path and its query.
        path: String,
        /// The tag of the answer the caller has. GitHub answers 304 if that
        /// is still the answer.
        etag: Option<String>,
    },
    /// `GET` of a path, as a diff.
    Diff {
        /// The path.
        path: String,
    },
    /// A GraphQL query: the whole document. It is always made by this module,
    /// and is never a mutation.
    Query(String),
}

/// What GitHub answered.
#[derive(Debug, Clone)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// The headers.
    pub headers: HeaderMap,
    /// The body, whole.
    pub body: Bytes,
}

/// An answer on its way, or why there is none.
pub type Answering<'a> = Pin<Box<dyn Future<Output = Result<Answer, String>> + Send + 'a>>;

/// How a request reaches GitHub: [`Https`], or a stub in a test.
pub trait Transport: Send + Sync {
    /// Sends one request with this credential. It answers within a bounded
    /// time, and an error never has the credential in it.
    fn send<'a>(&'a self, request: &'a Request, credential: &'a str) -> Answering<'a>;
}
