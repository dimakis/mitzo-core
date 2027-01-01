//! The GraphQL queries the reader asks, and what it makes of the answers.
//!
//! Each pull request is asked for under a name of its own (`p12`), so that
//! one GitHub cannot answer does not take the others with it. A value this
//! code does not know is an error for that pull request, never a guess.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::github::is_commit;
use super::{Check, Mergeable, Outcome, PullState, Reading, Repository, Review, Thread, Verdict};

/// The query for the first part of each of these pull requests.
pub(super) fn first(repository: &Repository, numbers: &[u64]) -> String {
    let start = Some(Place::Start);
    asked(repository, numbers, |number| {
        format!(
            "title state isDraft isCrossRepository updatedAt mergeable \
             headRefName headRefOid baseRefName baseRefOid \
             author{{login}} mergeCommit{{oid}} \
             reviews(last:20,states:[APPROVED,CHANGES_REQUESTED])\
             {{nodes{{id state author{{login}} commit{{oid}}}}}} {} {}",
            checks(number, start.as_ref()),
            threads(start.as_ref()),
        )
    })
}

/// A document that asks for `fields` of each pull request.
fn asked(repository: &Repository, numbers: &[u64], fields: impl Fn(u64) -> String) -> String {
    // A repository's names hold no character that needs an escape.
    let mut document = format!(
        "query{{repository(owner:\"{}\",name:\"{}\"){{",
        repository.owner(),
        repository.name()
    );
    for &number in numbers {
        // Writing to a string does not fail.
        let _ = write!(
            document,
            "{}:pullRequest(number:{number}){{{}}} ",
            alias(number),
            fields(number)
        );
    }
    document.push_str("}}");
    document
}

/// What a pull request is called in a query.
fn alias(number: u64) -> String {
    format!("p{number}")
}

/// Where in a long list to read on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Start,
    After(String),
}

impl Place {
    fn argument(&self) -> String {
        match self {
            Place::Start => String::new(),
            // A JSON string is a GraphQL string.
            Place::After(cursor) => format!(",after:{}", Value::from(cursor.as_str())),
        }
    }
}

fn checks(number: u64, place: Option<&Place>) -> String {
    let Some(place) = place else {
        return String::new();
    };
    let after = place.argument();
    format!(
        "commits(last:1){{nodes{{commit{{oid statusCheckRollup{{contexts(first:100{after})\
         {{pageInfo{{hasNextPage endCursor}} nodes{{__typename \
         ...on CheckRun{{id name status conclusion startedAt \
         isRequired(pullRequestNumber:{number}) checkSuite{{id app{{id}}}}}} \
         ...on StatusContext{{id context state isRequired(pullRequestNumber:{number})}}\
         }}}}}}}}}}}}"
    )
}

fn threads(place: Option<&Place>) -> String {
    let Some(place) = place else {
        return String::new();
    };
    let after = place.argument();
    format!(
        "reviewThreads(first:100{after}){{pageInfo{{hasNextPage endCursor}} \
         nodes{{id isResolved comments(first:1){{nodes{{author{{login}}}}}}}}}}"
    )
}

/// An answer to a query, taken apart.
pub(super) struct Answers {
    pulls: Map<String, Value>,
    /// What GitHub said of the pull requests it could not answer whole.
    errors: BTreeMap<String, String>,
}

/// Why a query has no answer at all.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NoAnswer {
    Limited,
    NotVisible,
    Unexpected(String),
}

#[derive(Deserialize)]
struct Envelope {
    data: Option<Data>,
    #[serde(default)]
    errors: Vec<ErrorSaid>,
}

#[derive(Deserialize)]
struct Data {
    repository: Option<Map<String, Value>>,
}

#[derive(Deserialize)]
struct ErrorSaid {
    #[serde(rename = "type")]
    kind: Option<String>,
    path: Option<Vec<Value>>,
    message: String,
}

impl Answers {
    pub(super) fn of(body: &[u8]) -> Result<Answers, NoAnswer> {
        let envelope: Envelope = serde_json::from_slice(body)
            .map_err(|e| NoAnswer::Unexpected(format!("the answer to a query: {e}")))?;
        let limit =
            |e: &ErrorSaid| matches!(e.kind.as_deref(), Some("RATE_LIMITED" | "RATE_LIMIT"));
        if envelope.errors.iter().any(limit) {
            return Err(NoAnswer::Limited);
        }
        let mut errors = BTreeMap::new();
        for error in envelope.errors {
            let path = error.path.unwrap_or_default();
            match (path.first().and_then(Value::as_str), path.get(1)) {
                (Some("repository"), Some(Value::String(pull))) => {
                    errors.entry(pull.clone()).or_insert(error.message);
                }
                (Some("repository"), None) if error.kind.as_deref() == Some("NOT_FOUND") => {
                    return Err(NoAnswer::NotVisible);
                }
                // It is about no pull request, so it may be about any.
                _ => return Err(NoAnswer::Unexpected(error.message)),
            }
        }
        let pulls = envelope
            .data
            .and_then(|d| d.repository)
            .ok_or_else(|| NoAnswer::Unexpected("an answer without the repository".into()))?;
        Ok(Answers { pulls, errors })
    }

    /// What GitHub said of one pull request, or why that is no answer. An
    /// answer with an error in it has a gap where the error was, so it is
    /// none.
    fn take<T: DeserializeOwned>(&mut self, number: u64) -> Result<T, String> {
        let alias = alias(number);
        if let Some(error) = self.errors.remove(&alias) {
            return Err(error);
        }
        match self.pulls.remove(&alias) {
            None | Some(Value::Null) => Err("github said nothing of it".into()),
            Some(said) => serde_json::from_value(said).map_err(|e| format!("its answer: {e}")),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct First {
    title: String,
    state: String,
    is_draft: bool,
    is_cross_repository: bool,
    updated_at: String,
    mergeable: String,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    base_ref_oid: String,
    author: Option<Account>,
    merge_commit: Option<Commit>,
    reviews: Nodes<ReviewSaid>,
    commits: Nodes<OnPull>,
    review_threads: Page<ThreadSaid>,
}

/// A further part of a pull request: only what was asked for is there.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct More {
    head_ref_oid: String,
    commits: Option<Nodes<OnPull>>,
    review_threads: Option<Page<ThreadSaid>>,
}

#[derive(Deserialize)]
struct Account {
    login: String,
}

#[derive(Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

impl PageInfo {
    fn next(self) -> Result<Option<Place>, String> {
        match (self.has_next_page, self.end_cursor) {
            (false, _) => Ok(None),
            (true, Some(cursor)) => Ok(Some(Place::After(cursor))),
            (true, None) => Err("a list goes on, and github does not say where".into()),
        }
    }
}

#[derive(Deserialize)]
struct ReviewSaid {
    id: String,
    state: String,
    author: Option<Account>,
    commit: Option<Commit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadSaid {
    id: String,
    is_resolved: bool,
    comments: Nodes<Comment>,
}

#[derive(Deserialize)]
struct Comment {
    author: Option<Account>,
}

#[derive(Deserialize)]
struct OnPull {
    commit: Head,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    oid: String,
    /// None if nothing has reported on the commit.
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Page<Context>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Context {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        id: String,
        name: String,
        status: String,
        conclusion: Option<String>,
        started_at: Option<String>,
        is_required: bool,
        check_suite: Suite,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        id: String,
        context: String,
        state: String,
        is_required: bool,
    },
}

#[derive(Deserialize)]
struct Suite {
    id: String,
    app: Option<App>,
}

#[derive(Deserialize)]
struct App {
    id: String,
}

/// A check as GitHub lists it: one that ran again can be there more than
/// once.
#[derive(Debug)]
struct Run {
    /// The app that made it. Empty for a commit status.
    app: String,
    /// The run of that app's checks that it is part of. Empty for a commit
    /// status.
    suite: String,
    /// When it began, which is not yet for the newest one of all.
    started: Option<String>,
    check: Check,
}

/// A pull request, as far as it has been read.
#[derive(Debug)]
pub(super) struct Partial {
    /// Without its checks.
    reading: Reading,
    runs: Vec<Run>,
    more_checks: Option<Place>,
    more_threads: Option<Place>,
}

impl Partial {
    /// From the answer to [`first`].
    pub(super) fn begin(answers: &mut Answers, number: u64) -> Result<Partial, String> {
        let said: First = answers.take(number)?;
        for commit in [&said.head_ref_oid, &said.base_ref_oid] {
            if !is_commit(commit) {
                return Err(format!("{commit:?} is not a commit"));
            }
        }
        let reviews = said
            .reviews
            .nodes
            .into_iter()
            .map(|r| {
                Ok(Review {
                    id: r.id,
                    verdict: match r.state.as_str() {
                        "APPROVED" => Verdict::Approved,
                        "CHANGES_REQUESTED" => Verdict::ChangesRequested,
                        other => return Err(format!("a review in state {other:?}")),
                    },
                    author: r.author.map(|a| a.login),
                    head: r.commit.map(|c| c.oid),
                })
            })
            .collect::<Result<_, String>>()?;
        let mut partial = Partial {
            reading: Reading {
                number,
                title: said.title,
                state: match said.state.as_str() {
                    "OPEN" => PullState::Open,
                    "MERGED" => PullState::Merged,
                    "CLOSED" => PullState::Closed,
                    other => return Err(format!("it is in state {other:?}")),
                },
                draft: said.is_draft,
                fork: said.is_cross_repository,
                author: said.author.map(|a| a.login),
                branch: said.head_ref_name,
                head: said.head_ref_oid,
                base_branch: said.base_ref_name,
                base: said.base_ref_oid,
                updated_at: said.updated_at,
                mergeable: match said.mergeable.as_str() {
                    "MERGEABLE" => Mergeable::Yes,
                    "CONFLICTING" => Mergeable::Conflict,
                    "UNKNOWN" => Mergeable::Unknown,
                    other => return Err(format!("its mergeable is {other:?}")),
                },
                merge_commit: said.merge_commit.map(|c| c.oid),
                checks: Vec::new(),
                reviews,
                threads: Vec::new(),
            },
            runs: Vec::new(),
            more_checks: None,
            more_threads: None,
        };
        partial.add_checks(said.commits)?;
        partial.add_threads(said.review_threads)?;
        Ok(partial)
    }

    /// The query for the next part of it, if there is more.
    pub(super) fn next(&self, repository: &Repository) -> Option<String> {
        if self.more_checks.is_none() && self.more_threads.is_none() {
            return None;
        }
        Some(asked(repository, &[self.reading.number], |number| {
            format!(
                "headRefOid {} {}",
                checks(number, self.more_checks.as_ref()),
                threads(self.more_threads.as_ref())
            )
        }))
    }

    /// Adds the answer to [`Partial::next`].
    pub(super) fn add(&mut self, answers: &mut Answers) -> Result<(), String> {
        let said: More = answers.take(self.reading.number)?;
        if said.head_ref_oid != self.reading.head {
            return Err(MOVED.into());
        }
        if self.more_checks.is_some() {
            let commits = said.commits.ok_or("the rest of its checks is missing")?;
            self.add_checks(commits)?;
        }
        if self.more_threads.is_some() {
            let page = said
                .review_threads
                .ok_or("the rest of its review threads is missing")?;
            self.add_threads(page)?;
        }
        Ok(())
    }

    fn add_checks(&mut self, commits: Nodes<OnPull>) -> Result<(), String> {
        let commit = commits
            .nodes
            .into_iter()
            .next()
            .ok_or("github lists no commit of it")?
            .commit;
        if commit.oid != self.reading.head {
            return Err(MOVED.into());
        }
        let Some(rollup) = commit.status_check_rollup else {
            // Nothing has reported on the commit. After a first page that said
            // there is more, that is a list cut short.
            return match self.more_checks {
                None => Ok(()),
                Some(_) => Err("the rest of its checks is missing".into()),
            };
        };
        self.more_checks = rollup.contexts.page_info.next()?;
        for context in rollup.contexts.nodes {
            self.runs.push(run(context)?);
        }
        Ok(())
    }

    fn add_threads(&mut self, page: Page<ThreadSaid>) -> Result<(), String> {
        self.more_threads = page.page_info.next()?;
        let open = page.nodes.into_iter().filter(|t| !t.is_resolved);
        self.reading.threads.extend(open.map(|t| {
            Thread {
                id: t.id,
                author: t
                    .comments
                    .nodes
                    .into_iter()
                    .next()
                    .and_then(|c| c.author)
                    .map(|a| a.login),
            }
        }));
        Ok(())
    }

    /// The reading, once [`Partial::next`] has nothing more to ask.
    pub(super) fn finish(mut self) -> Reading {
        self.reading.checks = settle(self.runs);
        self.reading
    }
}

/// Two parts are of different heads: what was read is of neither.
const MOVED: &str = "its head moved while it was read";

fn run(context: Context) -> Result<Run, String> {
    Ok(match context {
        Context::CheckRun {
            id,
            name,
            status,
            conclusion,
            started_at,
            is_required,
            check_suite,
        } => Run {
            app: check_suite.app.map(|a| a.id).unwrap_or_default(),
            suite: check_suite.id,
            started: started_at,
            check: Check {
                outcome: ended(&status, conclusion.as_deref())
                    .map_err(|what| format!("the check {name:?} is {what}"))?,
                id,
                name,
                required: is_required,
            },
        },
        Context::StatusContext {
            id,
            context,
            state,
            is_required,
        } => Run {
            app: String::new(),
            suite: String::new(),
            started: None,
            check: Check {
                outcome: match state.as_str() {
                    "SUCCESS" => Outcome::Passed,
                    "PENDING" | "EXPECTED" => Outcome::Pending,
                    "FAILURE" | "ERROR" => Outcome::Failed,
                    other => return Err(format!("the status {context:?} is {other:?}")),
                },
                id,
                name: context,
                required: is_required,
            },
        },
    })
}

fn ended(status: &str, conclusion: Option<&str>) -> Result<Outcome, String> {
    match (status, conclusion) {
        ("QUEUED" | "IN_PROGRESS" | "WAITING" | "PENDING" | "REQUESTED", _) => Ok(Outcome::Pending),
        ("COMPLETED", Some("SUCCESS" | "NEUTRAL" | "SKIPPED")) => Ok(Outcome::Passed),
        ("COMPLETED", Some("FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE")) => {
            Ok(Outcome::Failed)
        }
        ("COMPLETED", Some("CANCELLED" | "STALE")) => Ok(Outcome::Cancelled),
        (status, conclusion) => Err(format!("{status:?} with the conclusion {conclusion:?}")),
    }
}

/// Each check once.
///
/// - Of the runs of one check in one suite, one that was not cancelled counts
///   before one that was, and then the newest. Of two that are equally new,
///   the worse one counts.
/// - A cancelled run is left out if the same app ran a check of that name in
///   another suite and it was not cancelled: that one took its place.
/// - A failure in another suite stays. It is another workflow's check that
///   happens to have the same name.
fn settle(runs: Vec<Run>) -> Vec<Check> {
    let mut slots: BTreeMap<(String, String, String), Run> = BTreeMap::new();
    for run in runs {
        let slot = (run.app.clone(), run.suite.clone(), run.check.name.clone());
        match slots.get(&slot) {
            Some(had) if standing(had) >= standing(&run) => {}
            _ => {
                slots.insert(slot, run);
            }
        }
    }
    let stands: BTreeSet<(String, String)> = slots
        .values()
        .filter(|r| r.check.outcome != Outcome::Cancelled)
        .map(|r| (r.app.clone(), r.check.name.clone()))
        .collect();
    slots
        .into_values()
        .filter(|r| {
            r.check.outcome != Outcome::Cancelled
                || !stands.contains(&(r.app.clone(), r.check.name.clone()))
        })
        .map(|r| r.check)
        .collect()
}

/// How much a run counts beside another of the same check.
fn standing(run: &Run) -> (bool, bool, Option<&str>, Reverse<u8>) {
    (
        run.check.outcome != Outcome::Cancelled,
        // One that has not begun is newer than each that has.
        run.started.is_none(),
        // GitHub writes every time in UTC and the same form, so the later one
        // is the greater text.
        run.started.as_deref(),
        Reverse(match run.check.outcome {
            Outcome::Failed => 0,
            Outcome::Pending => 1,
            Outcome::Cancelled => 2,
            Outcome::Passed => 3,
        }),
    )
}
