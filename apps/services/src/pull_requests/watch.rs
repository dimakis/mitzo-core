//! The pull-request watch (application spec, sections 5.1 to 5.3; slice 25):
//! it keeps the last reading of each pull request in the repositories that
//! sessions work in, and wakes the session a pull request is of when something
//! about it changed.
//!
//! It works in rounds ([`Watch::round`]), and a round is made of these steps:
//!
//! 1. **What is watched**: a repository, exactly while the working copy of a
//!    session that is not closed is of it. Which copies those are, the gateway
//!    knows ([`Copies`]). While that is not known, the last known answer
//!    stands.
//! 2. **Reading GitHub**: each repository's list about once a minute, and the
//!    pull requests that the list shows to be changed, that left the list, or
//!    whose checks may have ended. When GitHub cannot be read, the last
//!    reading stays, with its time and the reason. A limit that GitHub sets
//!    pauses every read until it ends, and is stored, so a restart keeps to it.
//! 3. **Whose a pull request is**: the session that pushed the commit at its
//!    head, by the application's own record of pushes ([`Pushes`]). The working
//!    copy is never asked: nothing outside a sandbox may read it (kernel spec,
//!    section 4.6), and the agent can write all of it.
//! 4. **Waking it**: what the session was not told yet (`news.rs`) is one
//!    wake. It is stored before it is handed over ([`Wakes`]), and from then on
//!    it is handed over again, unchanged, until there is an answer. So a
//!    change makes one wake, also when this process is killed at any moment.
//!
//! An error from a round says that the store did not answer. Everything that
//! has to outlast it is in the store, so the watch begins again from there.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use mitzo_client_transport::ids::{GeneralId, SessionId};

use super::github::{Failure, Github, Listed, OpenPull, Read};
use super::store::{Pull, Tracked, Trouble, Wake, Watched};
use super::{Mergeable, Outcome, PullState, Reading, Repository, news};
use crate::feed::Status;
use crate::store::Store;
use crate::{Diagnostic, DiagnosticSink};

/// How often a repository's list is read.
const LIST_EVERY: Duration = Duration::from_secs(60);

/// How old the reading of a session's pull request may get.
const OWNED_EVERY: Duration = Duration::from_secs(2 * 60);

/// How old any other reading may get.
const OTHER_EVERY: Duration = Duration::from_secs(10 * 60);

/// The wait after GitHub refused the credential.
const REFUSED_WAIT: Duration = Duration::from_secs(5 * 60);

/// The wait after a repository could not be read for a reason of its own.
const REPOSITORY_WAIT: Duration = Duration::from_secs(10 * 60);

/// The time between two rounds.
const ROUND_EVERY: Duration = Duration::from_secs(15);

/// The working copy of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingCopy {
    /// The session.
    pub session: SessionId,
    /// What it is a copy of. Never taken from the copy itself, which the
    /// agent can write.
    pub repository: Repository,
}

/// A push that GitHub accepted from a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Push {
    /// The session.
    pub session: SessionId,
    /// The branch, without `refs/heads/`.
    pub branch: String,
    /// The commit it put there.
    pub commit: String,
}

/// An answer on its way.
pub type Later<'a, T> = Pin<Box<dyn Future<Output = Result<T, String>> + Send + 'a>>;

/// Where the watch learns of the sessions' working copies.
pub trait Copies: Send + Sync {
    /// The working copy of every session that is not closed. An error says
    /// that they are not known now, and not that there are none.
    fn open(&self) -> Later<'_, Vec<WorkingCopy>>;
}

/// Where the watch learns which session pushed what. Every push passes
/// through the kernel's relay, which records it: the answer comes from that
/// record, and never from a session or its working copy.
pub trait Pushes: Send + Sync {
    /// The pushes of sessions to `repository`, the oldest first. An error
    /// says that they are not known now, and not that there are none.
    fn to<'a>(&'a self, repository: &'a Repository) -> Later<'a, Vec<Push>>;
}

/// Where a wake is handed over.
pub trait Wakes: Send + Sync {
    /// Whether one can be handed over now. While not, the watch keeps it and
    /// adds what is new.
    fn ready(&self) -> bool;

    /// Hands a wake over. The same one again has no second effect, and an
    /// error leaves open whether it was accepted.
    fn hand_over<'a>(&'a self, wake: &'a Wake) -> Later<'a, Handed>;
}

/// What became of a wake that was handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handed {
    /// It will be delivered once.
    Accepted,
    /// It was refused, for this reason, and nothing of it was kept.
    Refused(&'static str),
}

/// Something that keeps the watch from its work.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Problem {
    /// A stable code.
    pub code: String,
    /// What went wrong. It reads the same as long as the problem is the same.
    pub detail: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

/// What GitHub last said of a repository's open pull requests.
#[derive(Default)]
struct List {
    etag: Option<String>,
    open: BTreeMap<u64, OpenPull>,
}

/// The parts the watch is made of. Cheap to clone.
#[derive(Clone)]
pub struct Parts {
    /// The reader of GitHub.
    pub github: Github,
    /// The sessions' working copies.
    pub copies: Arc<dyn Copies>,
    /// What the sessions pushed.
    pub pushes: Arc<dyn Pushes>,
    /// Where wakes go.
    pub wakes: Arc<dyn Wakes>,
}

impl std::fmt::Debug for Parts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parts")
            .field("github", &self.github)
            .finish_non_exhaustive()
    }
}

/// The watch, and what it remembers between rounds. All of that can be lost.
pub struct Watch {
    parts: Parts,
    store: Store,
    /// The working copies, as they were last known.
    copies: Option<Vec<WorkingCopy>>,
    lists: BTreeMap<Repository, List>,
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch")
            .field("parts", &self.parts)
            .field("copies", &self.copies)
            .finish_non_exhaustive()
    }
}

impl Watch {
    /// The watch, going on from what is in `store`.
    pub fn new(parts: Parts, store: Store) -> Self {
        Watch {
            parts,
            store,
            copies: None,
            lists: BTreeMap::new(),
        }
    }

    /// Does what is due at `now`, and says what is in its way.
    pub async fn round(&mut self, now: SystemTime) -> Result<Vec<Problem>, String> {
        let mut problems = Vec::new();
        match self.parts.copies.open().await {
            Ok(copies) => self.copies = Some(copies),
            Err(detail) => problems.push(Problem {
                code: "working_copies_unknown".into(),
                detail,
            }),
        }
        let Some(copies) = self.copies.clone() else {
            // Nothing says what to watch, nor what to stop watching.
            return Ok(problems);
        };
        let mut all = self.store.pull_requests().await?;
        let named: BTreeSet<Repository> = copies.iter().map(|c| c.repository.clone()).collect();
        if !all.iter().map(|w| &w.repository).eq(&named) {
            self.store.watch_repositories(&named).await?;
            self.lists
                .retain(|repository, _| named.contains(repository));
            all = self.store.pull_requests().await?;
        }
        if self.read_due(&all, now).await? {
            all = self.store.pull_requests().await?;
        }
        for w in &all {
            problems.extend(w.failure.as_ref().map(|failure| Problem {
                code: failure.code.clone(),
                detail: format!("{}: {}", w.repository, failure.detail),
            }));
            problems.extend(w.pulls.iter().filter_map(|(number, pull)| {
                let why = pull.failure.as_ref()?;
                Some(Problem {
                    code: "pull_request_unreadable".into(),
                    detail: format!("{}#{number}: {why}", w.repository),
                })
            }));
        }
        self.tell(&all, &copies, &mut problems).await?;
        Ok(problems)
    }

    /// Runs rounds until `stop` is set or the store fails. A stop is answered
    /// within a `tick`, also in the middle of a round: what that round had not
    /// stored is done again.
    pub fn run(
        &mut self,
        handle: &tokio::runtime::Handle,
        stop: &AtomicBool,
        status: &Mutex<Status>,
        diag: &DiagnosticSink,
        tick: Duration,
    ) -> Result<(), String> {
        let mut reported = BTreeSet::new();
        while !stop.load(Ordering::Relaxed) {
            let round = until_stopped(self.round(SystemTime::now()), stop, tick);
            let Some(problems) = handle.block_on(round) else {
                break;
            };
            let problems: BTreeSet<Problem> = problems?.into_iter().collect();
            for new in problems.difference(&reported) {
                diag(Diagnostic {
                    stage: "pull_request_watch",
                    code: "pull_request_watch_hindered",
                    detail: new.to_string(),
                });
            }
            status
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .last_error = problems.first().map(Problem::to_string);
            reported = problems;
            let next = Instant::now() + ROUND_EVERY;
            while !stop.load(Ordering::Relaxed) && Instant::now() < next {
                std::thread::sleep(tick);
            }
        }
        Ok(())
    }

    /// Reads from GitHub what is due, and says whether anything was stored.
    async fn read_due(&mut self, all: &[Watched], now: SystemTime) -> Result<bool, String> {
        let pause = all
            .iter()
            .filter_map(|w| w.failure.as_ref())
            .find(|f| is_for_all(&f.code) && f.retry_at > now);
        if let Some(pause) = pause {
            return self.pause(all, pause, now).await;
        }
        let mut due: Vec<&Watched> = all.iter().filter(|w| is_due(w, now)).collect();
        // The one that has waited longest goes first, so that a limit does
        // not always stop at the same one.
        due.sort_by_key(|w| w.checked_at);
        for watched in &due {
            if let Some(failure) = self.read(watched, now).await?
                && is_for_all(&failure.code)
            {
                self.pause(all, &failure, now).await?;
                break;
            }
        }
        Ok(!due.is_empty())
    }

    /// Records for every repository why none is read until the failure's time
    /// has come. Says whether anything was stored.
    async fn pause(
        &self,
        all: &[Watched],
        failure: &Trouble,
        now: SystemTime,
    ) -> Result<bool, String> {
        let mut stored = false;
        for w in all {
            let before = w.failure.as_ref();
            if before.is_some_and(|f| f.code == failure.code && f.retry_at == failure.retry_at) {
                continue;
            }
            let failure = Trouble {
                since: before.map_or(now, |f| f.since),
                ..failure.clone()
            };
            self.store
                .record_check(&w.repository, BTreeMap::new(), Some(&failure), now)
                .await?;
            stored = true;
        }
        Ok(stored)
    }

    /// Reads one repository, and stores what came of it. Gives the failure if
    /// not all of it could be read.
    async fn read(
        &mut self,
        watched: &Watched,
        now: SystemTime,
    ) -> Result<Option<Trouble>, String> {
        let repository = &watched.repository;
        let list = self.lists.entry(repository.clone()).or_default();
        let listed = self.parts.github.open(repository, list.etag.as_deref());
        let read = match listed.await {
            Err(failure) => Read {
                stopped: Some(failure),
                ..Read::default()
            },
            Ok(listed) => {
                if let Listed::Pulls { pulls, etag } = listed {
                    *list = List { etag, open: pulls };
                }
                let wanted = wanted(watched, &list.open, now);
                self.parts.github.read(repository, &wanted).await
            }
        };
        let failure = read.stopped.map(|f| {
            let since = watched.failure.as_ref().map_or(now, |f| f.since);
            trouble(&f, since, now)
        });
        self.store
            .record_check(repository, read.pulls, failure.as_ref(), now)
            .await?;
        Ok(failure)
    }

    /// Works out for each pull request whose it is and what that session was
    /// not told, and hands the wakes over.
    async fn tell(
        &self,
        all: &[Watched],
        copies: &[WorkingCopy],
        problems: &mut Vec<Problem>,
    ) -> Result<(), String> {
        let mut ready = self.parts.wakes.ready();
        for Watched {
            repository, pulls, ..
        } in all
        {
            let sessions: BTreeSet<SessionId> = copies
                .iter()
                .filter(|c| c.repository == *repository)
                .map(|c| c.session)
                .collect();
            let (pushes, known) = match self.parts.pushes.to(repository).await {
                Ok(pushes) => (pushes, true),
                Err(detail) => {
                    // Each pull request stays with the session it was of.
                    problems.push(Problem {
                        code: "pushes_unknown".into(),
                        detail: format!("{repository}: {detail}"),
                    });
                    (Vec::new(), false)
                }
            };
            for (&number, pull) in pulls {
                let Some((reading, _)) = &pull.reading else {
                    continue;
                };
                let mut tracked = pull.tracked.clone();
                if !tracked.wake.as_ref().is_some_and(|w| w.attempted) {
                    tracked.owner = owner(&sessions, &pushes, reading, tracked.owner);
                    tracked.wake = wake(repository, reading, &mut tracked)?;
                    // One that is nobody's because the pushes are not known may
                    // still be somebody's, who is then told that it ended.
                    let settled = known || tracked.owner.is_some();
                    if reading.state != PullState::Open && tracked.wake.is_none() && settled {
                        self.store.forget_pull(repository, number).await?;
                        continue;
                    }
                    if tracked != pull.tracked {
                        self.store.track(repository, number, &tracked).await?;
                    }
                }
                if ready && tracked.wake.is_some() {
                    ready = self
                        .hand_over(repository, number, tracked, problems)
                        .await?;
                }
            }
        }
        Ok(())
    }

    /// Hands over the wake in `tracked`. Says whether another can be handed
    /// over in this round.
    async fn hand_over(
        &self,
        repository: &Repository,
        number: u64,
        mut tracked: Tracked,
        problems: &mut Vec<Problem>,
    ) -> Result<bool, String> {
        let Some(mut wake) = tracked.wake.take() else {
            return Ok(true);
        };
        if !wake.attempted {
            // Stored first: after this it may have been handed over.
            wake.attempted = true;
            let attempted = Tracked {
                wake: Some(wake.clone()),
                ..tracked.clone()
            };
            self.store.track(repository, number, &attempted).await?;
        }
        let problem = |code: &str, detail: &str| Problem {
            code: code.into(),
            detail: format!("the wake for {repository}#{number}: {detail}"),
        };
        match self.parts.wakes.hand_over(&wake).await {
            Ok(Handed::Accepted) => tracked.told.extend(wake.facts),
            // What it said was not told, so the next round makes another.
            Ok(Handed::Refused(why)) => problems.push(problem("wake_refused", why)),
            Err(e) => {
                problems.push(problem("wake_unanswered", &e));
                return Ok(false);
            }
        }
        self.store.track(repository, number, &tracked).await?;
        Ok(true)
    }
}

/// Whether a failure with this code would meet every repository.
fn is_for_all(code: &str) -> bool {
    matches!(
        code,
        "github_limited"
            | "github_no_credential"
            | "github_credential_refused"
            | "github_credential_can_write"
    )
}

/// A failure as it is stored, with the time to ask again.
fn trouble(failure: &Failure, since: SystemTime, now: SystemTime) -> Trouble {
    let retry_at = match failure {
        Failure::Limited { until } => *until,
        Failure::NoCredential(_) | Failure::Refused | Failure::CanWrite(_) => now + REFUSED_WAIT,
        Failure::NotAllowed(_) | Failure::NotVisible | Failure::NoContent(_) | Failure::TooLong => {
            now + REPOSITORY_WAIT
        }
        Failure::Unavailable(_) | Failure::Unexpected(_) => now + LIST_EVERY,
    };
    let detail = match failure {
        // How long is in `retry_at`, and the failure's own words count down.
        Failure::Limited { .. } => "github set a limit on requests".to_owned(),
        other => other.to_string(),
    };
    Trouble {
        code: failure.code().to_owned(),
        detail,
        since,
        retry_at,
    }
}

/// Whether `every` has passed since `then`. A clock that was set back counts
/// as if it had.
fn passed(then: SystemTime, every: Duration, now: SystemTime) -> bool {
    now.duration_since(then).map_or(true, |age| age >= every)
}

fn is_due(watched: &Watched, now: SystemTime) -> bool {
    match (&watched.failure, watched.checked_at) {
        (Some(failure), _) => now >= failure.retry_at,
        (None, Some(at)) => passed(at, LIST_EVERY, now),
        (None, None) => true,
    }
}

/// Which pull requests to read, now that `open` is the list of the open ones.
fn wanted(watched: &Watched, open: &BTreeMap<u64, OpenPull>, now: SystemTime) -> BTreeSet<u64> {
    let changed = |number: &u64, listed: &OpenPull| {
        let Some(pull) = watched.pulls.get(number) else {
            return true;
        };
        let Some((reading, at)) = &pull.reading else {
            return true;
        };
        pull.failure.is_some()
            || reading.state != PullState::Open
            || listed.head != reading.head
            // Both are GitHub's own form, which sorts by time.
            || listed.updated_at > reading.updated_at
            || passed(*at, pace(reading, &pull.tracked), now)
    };
    // One that is not in the list has most likely ended, and is asked about
    // until a reading says so.
    let gone = |number: &u64, pull: &Pull| {
        let ended = pull
            .reading
            .as_ref()
            .is_some_and(|(r, _)| r.state != PullState::Open);
        !open.contains_key(number) && !ended
    };
    let changed = open.iter().filter(|(n, listed)| changed(n, listed));
    let gone = watched.pulls.iter().filter(|(n, pull)| gone(n, pull));
    changed
        .map(|(n, _)| *n)
        .chain(gone.map(|(n, _)| *n))
        .collect()
}

/// How old a reading may get while the list shows no change. The end of a
/// check does not show there.
fn pace(reading: &Reading, tracked: &Tracked) -> Duration {
    let pending = reading.checks.iter().any(|c| c.outcome == Outcome::Pending);
    if tracked.owner.is_none() {
        OTHER_EVERY
    } else if pending || reading.mergeable == Mergeable::Unknown {
        LIST_EVERY
    } else {
        OWNED_EVERY
    }
}

/// Which of the open `sessions` a pull request is of: the one that pushed the
/// commit at its head, and the last of them if several did. If none did, it
/// stays with the one it was of (`before`), and a new one goes to the session
/// that pushed its branch last.
fn owner(
    sessions: &BTreeSet<SessionId>,
    pushes: &[Push],
    reading: &Reading,
    before: Option<SessionId>,
) -> Option<SessionId> {
    if reading.fork {
        // A branch of that name here is another branch.
        return None;
    }
    let mut latest = pushes
        .iter()
        .rev()
        .filter(|p| p.branch == reading.branch && sessions.contains(&p.session));
    let head = latest.clone().find(|p| p.commit == reading.head);
    head.map(|p| p.session)
        .or(before.filter(|b| sessions.contains(b)))
        .or_else(|| latest.next().map(|p| p.session))
}

/// The wake that waits for the session in `tracked`, if there is news for it.
fn wake(
    repository: &Repository,
    reading: &Reading,
    tracked: &mut Tracked,
) -> Result<Option<Wake>, String> {
    let news = news::news(reading, &mut tracked.told);
    let Some(session) = tracked.owner.filter(|_| !news.is_empty()) else {
        return Ok(None);
    };
    let key = match &tracked.wake {
        Some(waiting) => waiting.key.clone(),
        None => new_key()?,
    };
    Ok(Some(Wake {
        key,
        session,
        text: news::text(repository, reading, news.values()),
        facts: news.into_keys().collect(),
        attempted: false,
    }))
}

/// A key no wake had before.
fn new_key() -> Result<GeneralId, String> {
    let random: [u8; 16] =
        mitzo_crypto_provider::rand::array().map_err(|e| format!("draw a wake's key: {e}"))?;
    format!("pr-{:032x}", u128::from_be_bytes(random))
        .parse()
        .map_err(|e| format!("a wake's key: {e}"))
}

/// What `work` gives, or `None` if `stop` is set first.
async fn until_stopped<F: Future>(work: F, stop: &AtomicBool, tick: Duration) -> Option<F::Output> {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            done = &mut work => return Some(done),
            () = tokio::time::sleep(tick) => if stop.load(Ordering::Relaxed) {
                return None;
            },
        }
    }
}
