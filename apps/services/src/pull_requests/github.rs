//! What the reader asks GitHub, and what each answer means.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use axum::http::{HeaderMap, header};
use serde::Deserialize;

use super::query::{self, Answers, NoAnswer, Partial};
use super::{Answer, Reading, Repository, Request, Transport};
use crate::config::read_secret;

/// How many pull requests one query asks for. GitHub gives a query a few
/// seconds, and each of these can have a hundred checks.
pub(crate) const AT_ONCE: usize = 10;

/// How many pages of one list are read before it counts as too long.
const PAGES: usize = 10;

/// The shortest wait after GitHub sets a limit, which is what it asks for when
/// it does not say how long.
const WAIT_MIN: Duration = Duration::from_secs(60);

/// The longest: GitHub counts requests by the hour.
const WAIT_MAX: Duration = Duration::from_secs(60 * 60);

/// Where the credential is. The file is read for every request, so a
/// credential that is renewed there is used at once.
#[derive(Debug, Clone)]
pub struct Credential(PathBuf);

impl Credential {
    /// The credential in this file, which only its owner may read or write.
    pub fn at(path: PathBuf) -> Self {
        Credential(path)
    }
}

/// Why GitHub gave no answer that can be used. None of these says anything of
/// a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The credential's file cannot be used.
    NoCredential(String),
    /// GitHub does not know the credential, or it has ended.
    Refused,
    /// The credential can do more than read: GitHub names these scopes. It
    /// names them for some kinds of credential only, so what another kind can
    /// do is for whoever makes it to see to.
    CanWrite(String),
    /// GitHub asks for no more requests until then.
    Limited {
        /// When it can be asked again.
        until: SystemTime,
    },
    /// The credential may not read this.
    NotAllowed(String),
    /// The repository does not exist, or the credential does not reach it.
    /// GitHub does not say which.
    NotVisible,
    /// There is no such commit or file, or GitHub does not send it.
    NoContent(String),
    /// A list is longer than is read.
    TooLong,
    /// GitHub cannot be reached, or has a failure of its own.
    Unavailable(String),
    /// GitHub answered something this code does not understand.
    Unexpected(String),
}

impl Failure {
    /// A stable code for it.
    pub fn code(&self) -> &'static str {
        match self {
            Failure::NoCredential(_) => "github_no_credential",
            Failure::Refused => "github_credential_refused",
            Failure::CanWrite(_) => "github_credential_can_write",
            Failure::Limited { .. } => "github_limited",
            Failure::NotAllowed(_) => "github_not_allowed",
            Failure::NotVisible => "github_repository_not_visible",
            Failure::NoContent(_) => "github_no_content",
            Failure::TooLong => "github_list_too_long",
            Failure::Unavailable(_) => "github_unavailable",
            Failure::Unexpected(_) => "github_unexpected",
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::NoCredential(why) => write!(f, "the credential for github: {why}"),
            Failure::Refused => f.write_str("github refused the credential"),
            Failure::CanWrite(scopes) => write!(
                f,
                "the credential can do more than read ({scopes}); use one that cannot"
            ),
            Failure::Limited { until } => {
                let left = until
                    .duration_since(SystemTime::now())
                    .unwrap_or_default()
                    .as_secs();
                write!(f, "github asks for a pause of {left} more seconds")
            }
            Failure::NotAllowed(why) => write!(f, "the credential may not read this: {why}"),
            Failure::NotVisible => {
                f.write_str("the repository does not exist, or the credential does not reach it")
            }
            Failure::NoContent(why) => f.write_str(why),
            Failure::TooLong => write!(f, "the list is longer than {PAGES} pages"),
            Failure::Unavailable(why) => write!(f, "github is unavailable: {why}"),
            Failure::Unexpected(why) => write!(f, "github answered something unexpected: {why}"),
        }
    }
}

/// An open pull request, as the list of them has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPull {
    /// Its branch.
    pub branch: String,
    /// The commit at its head.
    pub head: String,
    /// Whether its branch is in another repository.
    pub fork: bool,
    /// When it last changed, as GitHub writes it. A check that ends does not
    /// change it.
    pub updated_at: String,
}

/// The open pull requests of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listed {
    /// They are what they were when the caller's tag was given out.
    Unchanged,
    /// All of them, by number.
    Pulls {
        /// The pull requests. One that closes while a list of more than a
        /// page is read can hide another, so one that is missing has to be
        /// read ([`Github::read`]) before it counts as closed.
        pulls: BTreeMap<u64, OpenPull>,
        /// The tag to ask with the next time. None if the list is longer than
        /// a page: the tag is of the first page only.
        etag: Option<String>,
    },
}

/// What was read of some pull requests.
#[derive(Debug, Default)]
pub struct Read {
    /// Each that GitHub answered for: what it is like, or why that could not
    /// be read whole.
    pub pulls: BTreeMap<u64, Result<Reading, String>>,
    /// Why the others, which are not in `pulls`, were not read.
    pub stopped: Option<Failure>,
}

/// GitHub, for reading pull requests.
#[derive(Clone)]
pub struct Github {
    transport: Arc<dyn Transport>,
    credential: Credential,
}

impl fmt::Debug for Github {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Github")
            .field("credential", &self.credential)
            .finish_non_exhaustive()
    }
}

impl Github {
    /// A reader over `transport`. Nothing is asked yet.
    pub fn new(transport: Arc<dyn Transport>, credential: Credential) -> Self {
        Github {
            transport,
            credential,
        }
    }

    /// The repository's open pull requests. `etag` is the tag that came with
    /// the list the caller has.
    pub async fn open(
        &self,
        repository: &Repository,
        etag: Option<&str>,
    ) -> Result<Listed, Failure> {
        let mut pulls = BTreeMap::new();
        for page in 1..=PAGES {
            let request = Request::Get {
                path: format!("/repos/{repository}/pulls?state=open&per_page=100&page={page}"),
                etag: etag.filter(|_| page == 1).map(str::to_owned),
            };
            let answer = self.ask(&request).await?;
            if answer.status == 304 && page == 1 && etag.is_some() {
                return Ok(Listed::Unchanged);
            }
            if answer.status != 200 {
                return Err(unexpected_status(&answer));
            }
            let said: Vec<PullSaid> = serde_json::from_slice(&answer.body)
                .map_err(|e| Failure::Unexpected(format!("the open pull requests: {e}")))?;
            for pull in said {
                let (number, pull) = pull.checked()?;
                pulls.insert(number, pull);
            }
            if !goes_on(&answer.headers) {
                let etag = text(&answer.headers, header::ETAG.as_str())
                    .filter(|_| page == 1)
                    .map(str::to_owned);
                return Ok(Listed::Pulls { pulls, etag });
            }
        }
        Err(Failure::TooLong)
    }

    /// What these pull requests are like. It stops at the first failure that
    /// is not about one pull request, and keeps what it had read.
    pub async fn read(&self, repository: &Repository, numbers: &BTreeSet<u64>) -> Read {
        let numbers: Vec<u64> = numbers.iter().copied().collect();
        let mut read = Read::default();
        for some in numbers.chunks(AT_ONCE) {
            if let Err(failure) = self.read_some(repository, some, &mut read.pulls).await {
                read.stopped = Some(failure);
                break;
            }
        }
        read
    }

    async fn read_some(
        &self,
        repository: &Repository,
        numbers: &[u64],
        into: &mut BTreeMap<u64, Result<Reading, String>>,
    ) -> Result<(), Failure> {
        let mut answers = self.query(query::first(repository, numbers)).await?;
        for &number in numbers {
            let reading = match Partial::begin(&mut answers, number) {
                Ok(partial) => self.read_rest(repository, partial).await?,
                Err(why) => Err(why),
            };
            into.insert(number, reading.map_err(|why| shortened(&why)));
        }
        Ok(())
    }

    /// Reads on, for a pull request with more checks or threads than one
    /// answer holds.
    async fn read_rest(
        &self,
        repository: &Repository,
        mut partial: Partial,
    ) -> Result<Result<Reading, String>, Failure> {
        for _ in 1..PAGES {
            let Some(next) = partial.next(repository) else {
                break;
            };
            let mut answers = self.query(next).await?;
            if let Err(why) = partial.add(&mut answers) {
                return Ok(Err(why));
            }
        }
        Ok(match partial.next(repository) {
            None => Ok(partial.finish()),
            Some(_) => Err(format!(
                "its checks or review threads are more than {PAGES} pages"
            )),
        })
    }

    async fn query(&self, document: String) -> Result<Answers, Failure> {
        let answer = self.ask(&Request::Query(document)).await?;
        if answer.status != 200 {
            return Err(unexpected_status(&answer));
        }
        Answers::of(&answer.body).map_err(|none| match none {
            NoAnswer::Limited => Failure::Limited {
                until: wait(&answer.headers, SystemTime::now()),
            },
            NoAnswer::NotVisible => Failure::NotVisible,
            NoAnswer::Unexpected(why) => Failure::Unexpected(shortened(&why)),
        })
    }

    /// Sends one request. The answer is one that GitHub gave to this
    /// credential, and no limit or failure of its own.
    pub(super) async fn ask(&self, request: &Request) -> Result<Answer, Failure> {
        let credential = read_secret(&self.credential.0).map_err(Failure::NoCredential)?;
        let answer = self
            .transport
            .send(request, &credential)
            .await
            .map_err(Failure::Unavailable)?;
        if answer.status == 401 {
            return Err(Failure::Refused);
        }
        if let Some(scopes) = writes(&answer.headers) {
            return Err(Failure::CanWrite(scopes));
        }
        if let Some(until) = limited_until(&answer, SystemTime::now()) {
            return Err(Failure::Limited { until });
        }
        match answer.status {
            403 => Err(Failure::NotAllowed(message(&answer))),
            404 => Err(Failure::NotVisible),
            500..=599 => Err(Failure::Unavailable(format!(
                "it answered {}",
                answer.status
            ))),
            _ => Ok(answer),
        }
    }
}

#[derive(Deserialize)]
struct PullSaid {
    number: u64,
    updated_at: String,
    head: Side,
    base: Side,
}

#[derive(Deserialize)]
struct Side {
    #[serde(rename = "ref")]
    branch: String,
    sha: String,
    /// None if the repository was deleted, which only another one can be.
    repo: Option<RepositorySaid>,
}

#[derive(Deserialize)]
struct RepositorySaid {
    id: u64,
}

impl PullSaid {
    fn checked(self) -> Result<(u64, OpenPull), Failure> {
        if !is_commit(&self.head.sha) {
            return Err(Failure::Unexpected(format!(
                "pull request {} has no commit as its head",
                self.number
            )));
        }
        let ids = (self.head.repo.map(|r| r.id), self.base.repo.map(|r| r.id));
        let pull = OpenPull {
            branch: self.head.branch,
            head: self.head.sha,
            fork: !matches!(ids, (Some(head), Some(base)) if head == base),
            updated_at: self.updated_at,
        };
        Ok((self.number, pull))
    }
}

/// Whether `s` is a commit's full ID.
pub(super) fn is_commit(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    text(headers, name)?.trim().parse().ok()
}

/// Whether a list has another page.
fn goes_on(headers: &HeaderMap) -> bool {
    text(headers, header::LINK.as_str()).is_some_and(|link| link.contains("rel=\"next\""))
}

/// The scopes of a credential that can do more than read, if it has any and
/// GitHub names them.
fn writes(headers: &HeaderMap) -> Option<String> {
    let scopes: Vec<&str> = text(headers, "x-oauth-scopes")?
        .split(',')
        .map(str::trim)
        .filter(|scope| !scope.is_empty() && !scope.starts_with("read:"))
        .collect();
    (!scopes.is_empty()).then(|| scopes.join(", "))
}

/// When GitHub can be asked again, if this answer is a limit it sets.
pub(crate) fn limited_until(answer: &Answer, now: SystemTime) -> Option<SystemTime> {
    let limit = match answer.status {
        429 => true,
        403 => {
            answer.headers.contains_key(header::RETRY_AFTER)
                || number(&answer.headers, "x-ratelimit-remaining") == Some(0)
                || message(answer).to_ascii_lowercase().contains("rate limit")
        }
        _ => false,
    };
    limit.then(|| wait(&answer.headers, now))
}

/// Until when to wait after a limit: as long as GitHub says, and between
/// [`WAIT_MIN`] and [`WAIT_MAX`].
fn wait(headers: &HeaderMap, now: SystemTime) -> SystemTime {
    let asked = number(headers, header::RETRY_AFTER.as_str()).map(Duration::from_secs);
    let reset = number(headers, "x-ratelimit-reset")
        .filter(|_| number(headers, "x-ratelimit-remaining") == Some(0))
        .and_then(|at| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(at)))
        .and_then(|at| at.duration_since(now).ok());
    now + asked
        .max(reset)
        .unwrap_or(WAIT_MIN)
        .clamp(WAIT_MIN, WAIT_MAX)
}

pub(super) fn unexpected_status(answer: &Answer) -> Failure {
    Failure::Unexpected(format!("status {}: {}", answer.status, message(answer)))
}

/// What GitHub says went wrong, in the body of an answer that is an error.
fn message(answer: &Answer) -> String {
    #[derive(Deserialize)]
    struct Said {
        message: String,
    }
    serde_json::from_slice::<Said>(&answer.body)
        .map_or_else(|_| "no message".to_owned(), |said| shortened(&said.message))
}

/// Text from GitHub, as it goes into a failure: one line, and not long.
fn shortened(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect()
}
