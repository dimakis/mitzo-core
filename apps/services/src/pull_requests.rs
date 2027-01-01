//! Pull requests, as GitHub has them (application spec, section 5.2; slice
//! 25).
//!
//! There are two parts. The reader asks GitHub. The watch ([`Watch`]) keeps
//! each pull request's last reading, and wakes the session it is of when
//! something about it changed. It runs as the named service `pr-watch`
//! ([`Worker`]), and the gateway says which working copies the sessions have
//! ([`Gateway`]). **It wakes nobody yet**: the kernel's events do not show
//! pushes, and nothing delivers a wake.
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

mod github;
mod https;
mod news;
mod query;
mod reading;
mod store;
mod watch;
mod worker;

pub use github::{Credential, Failure, Github, Listed, OpenPull, Read};
pub use https::Https;
pub use reading::{Check, Mergeable, Outcome, PullState, Reading, Review, Thread, Verdict};
pub use store::{Pull, Tracked, Trouble, Wake, Watched};
pub use watch::{Copies, Handed, Later, Parts, Problem, Push, Pushes, Wakes, Watch, WorkingCopy};
pub use worker::{Gateway, NoPushes, NotYet, Worker, service_name};

pub(crate) use store::MemoryPulls;

#[cfg(test)]
pub(crate) use github::{AT_ONCE, limited_until};
#[cfg(test)]
pub(crate) use https::{ANSWER_MAX, exchange};

use std::future::Future;
use std::pin::Pin;

use axum::body::Bytes;
use axum::http::HeaderMap;

pub use crate::channel::wire::Repository;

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
