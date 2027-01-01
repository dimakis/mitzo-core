//! The reader of pull requests, against a stub of GitHub. Nothing here
//! connects to GitHub.

use std::collections::VecDeque;
use std::time::SystemTime;

use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::pull_requests::{
    ANSWER_MAX, AT_ONCE, Answer, Answering, Check, Credential, Failure, Github, Listed, Mergeable,
    OpenPull, Outcome, PullState, Reading, Repository, Request, Review, Thread, Transport, Verdict,
    exchange, limited_until,
};

mod content;
pub(super) mod watch;

/// Answers with what it was given, in order, and keeps what it was asked.
#[derive(Default)]
struct Stub {
    answers: Mutex<VecDeque<Result<Answer, String>>>,
    asked: Mutex<Vec<(Request, String)>>,
}

impl Transport for Stub {
    fn send<'a>(&'a self, request: &'a Request, credential: &'a str) -> Answering<'a> {
        self.asked
            .lock()
            .expect("asked")
            .push((request.clone(), credential.to_owned()));
        let answer = self
            .answers
            .lock()
            .expect("answers")
            .pop_front()
            .expect("a request the test has no answer for");
        Box::pin(async move { answer })
    }
}

impl Stub {
    fn requests(&self) -> Vec<Request> {
        let asked = self.asked.lock().expect("asked");
        asked.iter().map(|(request, _)| request.clone()).collect()
    }

    fn queries(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .map(|request| match request {
                Request::Query(document) => document,
                other => panic!("not a query: {other:?}"),
            })
            .collect()
    }
}

/// A reader of these answers. The directory holds its credential.
struct Rig {
    github: Github,
    stub: Arc<Stub>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(answers: impl IntoIterator<Item = Result<Answer, String>>) -> Rig {
        let dir = tempfile::tempdir().expect("tempdir");
        let stub = Arc::new(Stub {
            answers: Mutex::new(answers.into_iter().collect()),
            asked: Mutex::default(),
        });
        let rig = Rig {
            github: Github::new(
                stub.clone(),
                Credential::at(dir.path().join("github-credential")),
            ),
            stub,
            dir,
        };
        rig.credential("first");
        rig
    }

    fn credential(&self, text: &str) {
        let path = self.dir.path().join("github-credential");
        std::fs::write(&path, text).expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("mode");
    }

    /// Reads these pull requests, which has to be possible for each.
    async fn readings(&self, numbers: &[u64]) -> Vec<Reading> {
        let read = self.github.read(&repository(), &set(numbers)).await;
        assert_eq!(read.stopped, None);
        assert!(read.pulls.keys().eq(set(numbers).iter()));
        read.pulls
            .into_values()
            .map(|reading| reading.expect("a whole reading"))
            .collect()
    }

    /// Why this pull request could not be read.
    async fn why_not(&self, number: u64) -> String {
        let mut read = self.github.read(&repository(), &set(&[number])).await;
        assert_eq!(read.stopped, None);
        let reading = read.pulls.remove(&number).expect("an answer for it");
        reading.expect_err("no reading")
    }
}

fn repository() -> Repository {
    "example/project".parse().expect("a repository")
}

fn set(numbers: &[u64]) -> BTreeSet<u64> {
    numbers.iter().copied().collect()
}

/// A commit's ID, made of one digit.
fn commit(digit: char) -> String {
    digit.to_string().repeat(40)
}

fn answer(status: u16, headers: &[(&str, &str)], body: &Value) -> Answer {
    Answer {
        status,
        headers: headers
            .iter()
            .map(|(name, value)| {
                (
                    HeaderName::from_bytes(name.as_bytes()).expect("a header's name"),
                    HeaderValue::from_str(value).expect("a header's value"),
                )
            })
            .collect::<HeaderMap>(),
        body: Bytes::from(body.to_string()),
    }
}

/// The answer to a query for these pull requests.
fn answered(pulls: &[(u64, Value)]) -> Result<Answer, String> {
    let pulls: serde_json::Map<String, Value> = pulls
        .iter()
        .map(|(number, pull)| (format!("p{number}"), pull.clone()))
        .collect();
    Ok(answer(200, &[], &json!({"data": {"repository": pulls}})))
}

fn page(nodes: Value, next: Option<&str>) -> Value {
    json!({"pageInfo": {"hasNextPage": next.is_some(), "endCursor": next}, "nodes": nodes})
}

fn commits(head: &str, contexts: Value) -> Value {
    json!({"nodes": [{"commit": {"oid": head, "statusCheckRollup": {"contexts": contexts}}}]})
}

/// An open pull request with one check that passed, as GitHub answers it.
fn pull(head: &str) -> Value {
    json!({
        "title": "A change",
        "state": "OPEN",
        "isDraft": false,
        "isCrossRepository": false,
        "updatedAt": "2026-01-02T03:04:05Z",
        "mergeable": "MERGEABLE",
        "headRefName": "a-branch",
        "headRefOid": head,
        "baseRefName": "main",
        "baseRefOid": commit('b'),
        "author": {"login": "author"},
        "mergeCommit": null,
        "reviews": {"nodes": []},
        "commits": commits(head, page(json!([run("build", "SUCCESS")]), None)),
        "reviewThreads": page(json!([]), None),
    })
}

/// A check run that ended like this, in the first suite.
fn run(name: &str, conclusion: &str) -> Value {
    json!({
        "__typename": "CheckRun",
        "id": format!("{name}-{conclusion}"),
        "name": name,
        "status": "COMPLETED",
        "conclusion": conclusion,
        "startedAt": "2026-01-02T03:00:00Z",
        "isRequired": true,
        "checkSuite": {"id": "suite-1", "app": {"id": "app"}},
    })
}

fn status(name: &str, state: &str) -> Value {
    json!({
        "__typename": "StatusContext",
        "id": format!("{name}-{state}"),
        "context": name,
        "state": state,
        "isRequired": false,
    })
}

/// `value` with one member changed.
fn with(mut value: Value, pointer: &str, to: Value) -> Value {
    *value.pointer_mut(pointer).expect("a member") = to;
    value
}

fn open_pull(number: u64, head: &str, head_repository: Value) -> Value {
    json!({
        "number": number,
        "updated_at": "2026-01-02T03:04:05Z",
        "head": {"ref": "a-branch", "sha": head, "repo": head_repository},
        "base": {"ref": "main", "sha": commit('b'), "repo": {"id": 1}},
    })
}

#[test]
fn a_repository_is_an_owner_and_a_name() {
    let given: Repository = "Example/Some.Project_1".parse().expect("a repository");
    assert_eq!(given.to_string(), "example/some.project_1");
    assert_eq!(given, "example/some.project_1".parse().expect("the same"));
    for bad in [
        "",
        "example",
        "/project",
        "example/",
        "example/..",
        "example/a/b",
        "example/a?b",
        "example/a\"b",
        "ex ample/project",
        "https://github.com/example/project",
    ] {
        assert!(bad.parse::<Repository>().is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn an_unchanged_list_is_asked_for_by_its_tag() {
    let head = commit('a');
    let rig = Rig::new([
        Ok(answer(
            200,
            &[("etag", "W/\"one\"")],
            &json!([
                open_pull(3, &head, json!({"id": 1})),
                open_pull(4, &head, json!({"id": 2})),
                // The repository it came from was deleted.
                open_pull(5, &head, Value::Null),
            ]),
        )),
        Ok(answer(304, &[], &Value::Null)),
    ]);
    let listed = rig.github.open(&repository(), None).await.expect("listed");
    let expected = |fork| OpenPull {
        branch: "a-branch".into(),
        head: head.clone(),
        fork,
        updated_at: "2026-01-02T03:04:05Z".into(),
    };
    assert_eq!(
        listed,
        Listed::Pulls {
            pulls: BTreeMap::from([
                (3, expected(false)),
                (4, expected(true)),
                (5, expected(true))
            ]),
            etag: Some("W/\"one\"".into()),
        }
    );
    let again = rig.github.open(&repository(), Some("W/\"one\"")).await;
    assert_eq!(again, Ok(Listed::Unchanged));
    let path = "/repos/example/project/pulls?state=open&per_page=100&page=1";
    assert_eq!(
        rig.stub.requests(),
        [None, Some("W/\"one\"".to_owned())].map(|etag| Request::Get {
            path: path.into(),
            etag,
        })
    );
}

#[tokio::test]
async fn a_list_of_two_pages_is_read_whole_and_has_no_tag() {
    let next = "<https://api.github.com/x?page=2>; rel=\"next\"";
    let rig = Rig::new([
        Ok(answer(
            200,
            &[("etag", "\"new\""), ("link", next)],
            &json!([open_pull(1, &commit('a'), json!({"id": 1}))]),
        )),
        Ok(answer(
            200,
            &[("etag", "\"second\""), ("link", "<x>; rel=\"prev\"")],
            &json!([open_pull(2, &commit('a'), json!({"id": 1}))]),
        )),
    ]);
    let listed = rig.github.open(&repository(), Some("\"old\"")).await;
    let Ok(Listed::Pulls { pulls, etag }) = listed else {
        panic!("{listed:?}");
    };
    assert!(pulls.keys().eq(&[1_u64, 2]));
    assert_eq!(etag, None);
    let tags: Vec<Option<String>> = rig
        .stub
        .requests()
        .into_iter()
        .map(|request| match request {
            Request::Get { etag, .. } => etag,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(tags, [Some("\"old\"".to_owned()), None]);
}

#[tokio::test]
async fn a_list_without_an_end_is_a_failure() {
    let endless = answer(200, &[("link", "<x>; rel=\"next\"")], &json!([]));
    let rig = Rig::new(vec![Ok(endless); 10]);
    let listed = rig.github.open(&repository(), None).await;
    assert_eq!(listed, Err(Failure::TooLong));
}

#[tokio::test]
async fn several_pull_requests_are_read_in_one_query() {
    let (one, two) = (commit('1'), commit('2'));
    let mut second = pull(&two);
    second["title"] = json!("Another \"change\"");
    second["state"] = json!("MERGED");
    second["isDraft"] = json!(true);
    second["isCrossRepository"] = json!(true);
    second["mergeable"] = json!("UNKNOWN");
    second["author"] = Value::Null;
    second["mergeCommit"] = json!({"oid": commit('c')});
    second["reviews"] = json!({"nodes": [
        {"id": "r1", "state": "CHANGES_REQUESTED", "author": {"login": "x"}, "commit": null},
        {"id": "r2", "state": "APPROVED", "author": null, "commit": {"oid": two}},
    ]});
    // Nothing has reported on it.
    second["commits"]["nodes"][0]["commit"]["statusCheckRollup"] = Value::Null;
    second["reviewThreads"] = page(
        json!([
            {"id": "t1", "isResolved": true, "comments": {"nodes": []}},
            {"id": "t2", "isResolved": false,
             "comments": {"nodes": [{"author": {"login": "x"}}]}},
            {"id": "t3", "isResolved": false, "comments": {"nodes": [{"author": null}]}},
        ]),
        None,
    );
    let rig = Rig::new([answered(&[(7, pull(&one)), (8, second)])]);
    let readings = rig.readings(&[8, 7]).await;
    assert_eq!(
        readings,
        [
            Reading {
                number: 7,
                title: "A change".into(),
                state: PullState::Open,
                draft: false,
                fork: false,
                author: Some("author".into()),
                branch: "a-branch".into(),
                head: one,
                base_branch: "main".into(),
                base: commit('b'),
                updated_at: "2026-01-02T03:04:05Z".into(),
                mergeable: Mergeable::Yes,
                merge_commit: None,
                checks: vec![Check {
                    id: "build-SUCCESS".into(),
                    name: "build".into(),
                    outcome: Outcome::Passed,
                    required: true,
                }],
                reviews: vec![],
                threads: vec![],
            },
            Reading {
                number: 8,
                title: "Another \"change\"".into(),
                state: PullState::Merged,
                draft: true,
                fork: true,
                author: None,
                branch: "a-branch".into(),
                head: two.clone(),
                base_branch: "main".into(),
                base: commit('b'),
                updated_at: "2026-01-02T03:04:05Z".into(),
                mergeable: Mergeable::Unknown,
                merge_commit: Some(commit('c')),
                checks: vec![],
                reviews: vec![
                    Review {
                        id: "r1".into(),
                        verdict: Verdict::ChangesRequested,
                        author: Some("x".into()),
                        head: None,
                    },
                    Review {
                        id: "r2".into(),
                        verdict: Verdict::Approved,
                        author: None,
                        head: Some(two),
                    },
                ],
                threads: vec![
                    Thread {
                        id: "t2".into(),
                        author: Some("x".into()),
                    },
                    Thread {
                        id: "t3".into(),
                        author: None,
                    },
                ],
            },
        ]
    );
    let queries = rig.stub.queries();
    assert_eq!(queries.len(), 1);
    for part in [
        "repository(owner:\"example\",name:\"project\")",
        "p7:pullRequest(number:7)",
        "p8:pullRequest(number:8)",
        "isRequired(pullRequestNumber:8)",
    ] {
        assert!(queries[0].contains(part), "{part} in {}", queries[0]);
    }
}

/// Every query is a query, and its brackets are in pairs.
fn well_formed(document: &str) {
    assert!(document.starts_with("query{repository("), "{document}");
    let mut open = Vec::new();
    let mut quoted = false;
    let mut chars = document.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                chars.next();
            }
            '"' => quoted = !quoted,
            _ if quoted => {}
            '{' | '(' | '[' => open.push(c),
            '}' => assert_eq!(open.pop(), Some('{'), "{document}"),
            ')' => assert_eq!(open.pop(), Some('('), "{document}"),
            ']' => assert_eq!(open.pop(), Some('['), "{document}"),
            _ => {}
        }
    }
    assert!(open.is_empty() && !quoted, "{document}");
}

#[tokio::test]
async fn the_rest_of_a_long_list_is_read_too() {
    let head = commit('a');
    let thread = |id: &str| json!({"id": id, "isResolved": false, "comments": {"nodes": []}});
    let mut first = pull(&head);
    first["commits"] = commits(&head, page(json!([run("one", "SUCCESS")]), Some("c\"1}")));
    first["reviewThreads"] = page(json!([thread("t1")]), Some("t-1"));
    let rig = Rig::new([
        answered(&[(7, first)]),
        answered(&[(
            7,
            json!({
                "headRefOid": head,
                "commits": commits(&head, page(json!([run("two", "FAILURE")]), Some("c-2"))),
                "reviewThreads": page(json!([thread("t2")]), None),
            }),
        )]),
        answered(&[(
            7,
            json!({
                "headRefOid": head,
                "commits": commits(&head, page(json!([run("three", "SUCCESS")]), None)),
            }),
        )]),
    ]);
    let reading = rig.readings(&[7]).await.remove(0);
    let names: BTreeSet<&str> = reading.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, BTreeSet::from(["one", "two", "three"]));
    let threads: Vec<&str> = reading.threads.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(threads, ["t1", "t2"]);

    let queries = rig.stub.queries();
    queries.iter().for_each(|q| well_formed(q));
    assert!(queries[1].contains(r#"contexts(first:100,after:"c\"1}")"#));
    assert!(queries[1].contains(r#"reviewThreads(first:100,after:"t-1")"#));
    assert!(queries[2].contains(r#"contexts(first:100,after:"c-2")"#));
    // That list had ended.
    assert!(!queries[2].contains("reviewThreads"));
}

#[tokio::test]
async fn a_list_that_was_not_read_to_its_end_is_no_reading() {
    let head = commit('a');
    let mut first = pull(&head);
    first["commits"] = commits(&head, page(json!([run("one", "SUCCESS")]), Some("c")));
    let more = json!({
        "headRefOid": head,
        "commits": commits(&head, page(json!([run("one", "SUCCESS")]), Some("c"))),
    });

    // It never ends.
    let mut answers = vec![answered(&[(7, first.clone())])];
    answers.extend(vec![answered(&[(7, more.clone())]); 9]);
    let why = Rig::new(answers).why_not(7).await;
    assert!(why.contains("more than 10 pages"), "{why}");

    // The head moves in between.
    let moved = with(more.clone(), "/headRefOid", json!(commit('d')));
    let why = Rig::new([answered(&[(7, first.clone())]), answered(&[(7, moved)])])
        .why_not(7)
        .await;
    assert!(why.contains("moved"), "{why}");

    // The rest is not there, or is said to be nothing at all.
    let nothing = with(
        more.clone(),
        "/commits/nodes/0/commit/statusCheckRollup",
        Value::Null,
    );
    for missing in [json!({"headRefOid": head}), nothing] {
        let why = Rig::new([answered(&[(7, first.clone())]), answered(&[(7, missing)])])
            .why_not(7)
            .await;
        assert!(why.contains("the rest of its checks is missing"), "{why}");
    }

    // GitHub says there is more, and not where.
    let lost = with(
        first,
        "/commits/nodes/0/commit/statusCheckRollup/contexts/pageInfo/endCursor",
        Value::Null,
    );
    let why = Rig::new([answered(&[(7, lost)])]).why_not(7).await;
    assert!(why.contains("does not say where"), "{why}");
}

#[tokio::test]
async fn checks_of_another_commit_are_no_reading() {
    let other = with(
        pull(&commit('a')),
        "/commits/nodes/0/commit/oid",
        json!(commit('d')),
    );
    let why = Rig::new([answered(&[(7, other)])]).why_not(7).await;
    assert!(why.contains("moved"), "{why}");
}

#[tokio::test]
async fn one_that_cannot_be_read_does_not_take_the_others_with_it() {
    let head = commit('a');
    // What a credential without the right to read checks would get: the
    // rollup is null, and only the error says that it is not empty.
    let hidden = with(
        pull(&head),
        "/commits/nodes/0/commit/statusCheckRollup",
        Value::Null,
    );
    let body = json!({
        "data": {"repository": {"p1": hidden, "p2": pull(&head), "p3": null}},
        "errors": [
            {"type": "FORBIDDEN", "message": "not\naccessible",
             "path": ["repository", "p1", "commits", "nodes", 0, "commit", "statusCheckRollup"]},
            {"type": "NOT_FOUND", "message": "no such pull request",
             "path": ["repository", "p3"]},
        ],
    });
    let rig = Rig::new([Ok(answer(200, &[], &body))]);
    let read = rig.github.read(&repository(), &set(&[1, 2, 3, 4])).await;
    assert_eq!(read.stopped, None);
    assert_eq!(read.pulls[&1], Err("not accessible".into()));
    assert!(read.pulls[&2].is_ok());
    assert_eq!(read.pulls[&3], Err("no such pull request".into()));
    assert_eq!(read.pulls[&4], Err("github said nothing of it".into()));
}

#[tokio::test]
async fn a_failure_keeps_what_was_read_before_it() {
    let numbers: Vec<u64> = (1..=AT_ONCE as u64 + 1).collect();
    let first: Vec<(u64, Value)> = numbers[..AT_ONCE]
        .iter()
        .map(|&number| (number, pull(&commit('a'))))
        .collect();
    let rig = Rig::new([answered(&first), Err("no route".into())]);
    let read = rig.github.read(&repository(), &set(&numbers)).await;
    assert_eq!(read.stopped, Some(Failure::Unavailable("no route".into())));
    assert!(read.pulls.keys().eq(&numbers[..AT_ONCE]));
    assert!(read.pulls.values().all(Result::is_ok));
    let queries = rig.stub.queries();
    assert_eq!(queries.len(), 2);
    queries.iter().for_each(|q| well_formed(q));
}

#[tokio::test]
async fn nothing_to_read_asks_nothing() {
    let rig = Rig::new([]);
    let read = rig.github.read(&repository(), &BTreeSet::new()).await;
    assert!(read.pulls.is_empty());
    assert_eq!(read.stopped, None);
    assert!(rig.stub.requests().is_empty());
}

/// The checks of a pull request for which GitHub lists these.
async fn checks_of(contexts: Value) -> Vec<(String, Outcome)> {
    let head = commit('a');
    let mut said = pull(&head);
    said["commits"] = commits(&head, page(contexts, None));
    let reading = Rig::new([answered(&[(7, said)])])
        .readings(&[7])
        .await
        .remove(0);
    reading
        .checks
        .into_iter()
        .map(|check| (check.id, check.outcome))
        .collect()
}

#[tokio::test]
async fn each_end_of_a_check_is_known() {
    for (conclusion, outcome) in [
        ("SUCCESS", Outcome::Passed),
        ("NEUTRAL", Outcome::Passed),
        ("SKIPPED", Outcome::Passed),
        ("FAILURE", Outcome::Failed),
        ("TIMED_OUT", Outcome::Failed),
        ("ACTION_REQUIRED", Outcome::Failed),
        ("STARTUP_FAILURE", Outcome::Failed),
        ("CANCELLED", Outcome::Cancelled),
        ("STALE", Outcome::Cancelled),
    ] {
        let checks = checks_of(json!([run("build", conclusion)])).await;
        assert_eq!(checks, [(format!("build-{conclusion}"), outcome)]);
    }
    for state in ["QUEUED", "IN_PROGRESS", "WAITING", "PENDING", "REQUESTED"] {
        let mut waiting = run("build", "");
        waiting["status"] = json!(state);
        waiting["conclusion"] = Value::Null;
        let checks = checks_of(json!([waiting])).await;
        assert_eq!(checks, [("build-".to_owned(), Outcome::Pending)], "{state}");
    }
    for (state, outcome) in [
        ("SUCCESS", Outcome::Passed),
        ("PENDING", Outcome::Pending),
        ("EXPECTED", Outcome::Pending),
        ("FAILURE", Outcome::Failed),
        ("ERROR", Outcome::Failed),
    ] {
        let checks = checks_of(json!([status("review", state)])).await;
        assert_eq!(checks, [(format!("review-{state}"), outcome)]);
    }
}

#[tokio::test]
async fn a_check_that_ran_again_counts_once() {
    let at = |mut value: Value, id: &str, started: Option<&str>| {
        value["id"] = json!(id);
        value["startedAt"] = json!(started);
        value
    };
    let in_suite = |mut value: Value, suite: &str| {
        value["checkSuite"]["id"] = json!(suite);
        value
    };
    let (early, late) = (Some("2026-01-02T03:00:00Z"), Some("2026-01-02T04:00:00Z"));
    let passed = || run("build", "SUCCESS");
    let failed = || run("build", "FAILURE");
    let cancelled = || run("build", "CANCELLED");
    let mut waiting = at(passed(), "new", None);
    waiting["status"] = json!("QUEUED");
    waiting["conclusion"] = Value::Null;
    for (what, contexts, expected) in [
        (
            "the newest counts",
            vec![at(failed(), "old", early), at(passed(), "new", late)],
            vec![("new", Outcome::Passed)],
        ),
        (
            "one that has not begun is the newest",
            vec![at(failed(), "old", late), waiting],
            vec![("new", Outcome::Pending)],
        ),
        (
            "a cancelled run does not replace one that ended",
            vec![at(failed(), "old", early), at(cancelled(), "new", late)],
            vec![("old", Outcome::Failed)],
        ),
        (
            "of two that are equally new the worse one counts",
            vec![at(failed(), "one", late), at(passed(), "two", late)],
            vec![("one", Outcome::Failed)],
        ),
        (
            "a cancelled run is replaced by another suite's",
            vec![
                at(cancelled(), "old", early),
                in_suite(at(passed(), "new", late), "suite-2"),
            ],
            vec![("new", Outcome::Passed)],
        ),
        (
            "a failure in another suite stays",
            vec![
                at(failed(), "old", early),
                in_suite(at(passed(), "new", late), "suite-2"),
            ],
            vec![("old", Outcome::Failed), ("new", Outcome::Passed)],
        ),
        (
            "a cancelled run that nothing replaced stays",
            vec![at(cancelled(), "old", early), run("lint", "SUCCESS")],
            vec![
                ("old", Outcome::Cancelled),
                ("lint-SUCCESS", Outcome::Passed),
            ],
        ),
    ] {
        let expected: Vec<(String, Outcome)> = expected
            .into_iter()
            .map(|(id, outcome)| (id.to_owned(), outcome))
            .collect();
        let mut reversed = contexts.clone();
        reversed.reverse();
        assert_eq!(checks_of(json!(contexts)).await, expected, "{what}");
        assert_eq!(checks_of(json!(reversed)).await, expected, "{what}");
    }
}

#[tokio::test]
async fn a_value_it_does_not_know_is_no_reading() {
    let first = "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0";
    for (pointer, to) in [
        ("/state", json!("PAUSED")),
        ("/mergeable", json!("PERHAPS")),
        ("/headRefOid", json!("main")),
        ("/title", Value::Null),
        ("/commits/nodes", json!([])),
        ("/reviewThreads", Value::Null),
        (
            "/reviews/nodes",
            json!([{"id": "r", "state": "PERHAPS", "author": null, "commit": null}]),
        ),
        (first, json!(run("build", "PERHAPS"))),
        (first, json!(status("review", "PERHAPS"))),
        (first, json!({"__typename": "Something"})),
        (first, Value::Null),
        (
            "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes/0/conclusion",
            Value::Null,
        ),
    ] {
        let said = with(pull(&commit('a')), pointer, to.clone());
        let read = Rig::new([answered(&[(7, said)])])
            .github
            .read(&repository(), &set(&[7]))
            .await;
        assert!(read.pulls[&7].is_err(), "{pointer} as {to}");
    }
}

#[test]
fn a_limit_says_until_when() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let wait = |status: u16, headers: &[(&str, &str)], message: &str| {
        limited_until(&answer(status, headers, &json!({"message": message})), now)
            .map(|until| until.duration_since(now).expect("later").as_secs())
    };
    let none_left = ("x-ratelimit-remaining", "0");
    assert_eq!(wait(429, &[], ""), Some(60));
    assert_eq!(wait(429, &[("retry-after", "90")], ""), Some(90));
    assert_eq!(wait(403, &[("retry-after", "5")], ""), Some(60));
    assert_eq!(
        wait(403, &[none_left, ("x-ratelimit-reset", "1000300")], ""),
        Some(300)
    );
    // The longer of the two.
    assert_eq!(
        wait(
            403,
            &[
                none_left,
                ("x-ratelimit-reset", "1000300"),
                ("retry-after", "400")
            ],
            ""
        ),
        Some(400)
    );
    // A time that has passed, and ones that no limit has.
    assert_eq!(
        wait(403, &[none_left, ("x-ratelimit-reset", "5")], ""),
        Some(60)
    );
    assert_eq!(
        wait(429, &[("retry-after", "18446744073709551615")], ""),
        Some(3600)
    );
    assert_eq!(
        wait(
            403,
            &[none_left, ("x-ratelimit-reset", "18446744073709551615")],
            ""
        ),
        Some(60)
    );
    assert_eq!(
        wait(403, &[], "You have exceeded a secondary rate limit."),
        Some(60)
    );
    // Not a limit.
    assert_eq!(
        wait(403, &[("x-ratelimit-remaining", "9")], "Forbidden"),
        None
    );
    assert_eq!(wait(200, &[none_left], ""), None);
}

#[tokio::test]
async fn a_limit_on_queries_is_a_limit() {
    for kind in ["RATE_LIMITED", "RATE_LIMIT"] {
        let body = json!({"errors": [{"type": kind, "message": "API rate limit exceeded"}]});
        let rig = Rig::new([Ok(answer(200, &[("retry-after", "120")], &body))]);
        let before = SystemTime::now();
        let read = rig.github.read(&repository(), &set(&[7])).await;
        assert!(read.pulls.is_empty());
        let Some(Failure::Limited { until }) = read.stopped else {
            panic!("{:?}", read.stopped);
        };
        assert!(until >= before + Duration::from_secs(120));
        assert!(until <= SystemTime::now() + Duration::from_secs(120));
    }
}

#[tokio::test]
async fn a_failure_is_never_an_empty_answer() {
    let said = json!({"message": "why"});
    for (given, code) in [
        (Err("no route".to_owned()), "github_unavailable"),
        (Ok(answer(401, &[], &said)), "github_credential_refused"),
        (Ok(answer(403, &[], &said)), "github_not_allowed"),
        (Ok(answer(404, &[], &said)), "github_repository_not_visible"),
        (Ok(answer(429, &[], &said)), "github_limited"),
        (Ok(answer(502, &[], &said)), "github_unavailable"),
        (Ok(answer(301, &[], &said)), "github_unexpected"),
        // It was not asked whether the list is unchanged.
        (Ok(answer(304, &[], &Value::Null)), "github_unexpected"),
        (Ok(answer(200, &[], &said)), "github_unexpected"),
        (Ok(answer(200, &[], &Value::Null)), "github_unexpected"),
        (
            Ok(answer(200, &[("x-oauth-scopes", "read:org, repo")], &said)),
            "github_credential_can_write",
        ),
    ] {
        let rig = Rig::new([given.clone(), given.clone()]);
        let listed = rig.github.open(&repository(), None).await;
        let failure = listed.expect_err("a failure");
        assert_eq!(failure.code(), code, "{given:?}: {failure}");
        let read = rig.github.read(&repository(), &set(&[7])).await;
        assert!(read.pulls.is_empty());
        let failure = read.stopped.expect("a failure");
        assert_eq!(failure.code(), code, "{given:?}: {failure}");
    }
}

#[tokio::test]
async fn a_query_that_failed_as_a_whole_is_a_failure() {
    for (body, code) in [
        (
            json!({"data": {"repository": null}, "errors": [
                {"type": "NOT_FOUND", "path": ["repository"], "message": "no such repository"}]}),
            "github_repository_not_visible",
        ),
        // It does not say which pull request it is about.
        (
            json!({"data": {"repository": {"p7": pull(&commit('a'))}},
                   "errors": [{"message": "Something went wrong"}]}),
            "github_unexpected",
        ),
        (json!({"data": null}), "github_unexpected"),
        (json!({"data": {"repository": null}}), "github_unexpected"),
    ] {
        let rig = Rig::new([Ok(answer(200, &[], &body))]);
        let read = rig.github.read(&repository(), &set(&[7])).await;
        assert!(read.pulls.is_empty(), "{body}");
        assert_eq!(read.stopped.expect("a failure").code(), code, "{body}");
    }
}

#[tokio::test]
async fn a_credential_that_can_write_is_not_used_further() {
    let listed = |scopes: &str| {
        Ok(answer(
            200,
            &[("x-oauth-scopes", scopes), ("etag", "\"x\"")],
            &json!([]),
        ))
    };
    let rig = Rig::new([listed("repo, read:org"), listed("read:org"), listed("")]);
    assert_eq!(
        rig.github.open(&repository(), None).await,
        Err(Failure::CanWrite("repo".into()))
    );
    for _ in 0..2 {
        assert!(rig.github.open(&repository(), None).await.is_ok());
    }
}

#[tokio::test]
async fn a_renewed_credential_is_used_at_once() {
    let empty = || Ok(answer(200, &[], &json!([])));
    let rig = Rig::new([empty(), empty()]);
    rig.github.open(&repository(), None).await.expect("listed");
    rig.credential("second\n");
    rig.github.open(&repository(), None).await.expect("listed");
    let used: Vec<String> = rig
        .stub
        .asked
        .lock()
        .expect("asked")
        .iter()
        .map(|(_, credential)| credential.clone())
        .collect();
    assert_eq!(used, ["first", "second"]);

    // Without one, nothing is asked.
    std::fs::remove_file(rig.dir.path().join("github-credential")).expect("remove");
    let failure = rig
        .github
        .open(&repository(), None)
        .await
        .expect_err("no credential");
    assert_eq!(failure.code(), "github_no_credential");
    assert_eq!(rig.stub.requests().len(), 2);
}

/// Sends `request` to a server that answers `reply`. Gives what the server
/// got, and what came of the answer.
async fn exchanged(request: Request, reply: Vec<u8>) -> (String, Result<Answer, String>) {
    let (ours, mut theirs) = tokio::io::duplex(1 << 16);
    // What a request ends with: a query has a body.
    let end: &[u8] = match &request {
        Request::Get { .. } | Request::Diff { .. } => b"\r\n\r\n",
        Request::Query(_) => b"}}\"}",
    };
    let server = tokio::spawn(async move {
        let mut got = Vec::new();
        let mut piece = [0_u8; 4096];
        while !got.ends_with(end) {
            let n = theirs.read(&mut piece).await.expect("read");
            assert_ne!(n, 0, "the request ended early");
            got.extend_from_slice(&piece[..n]);
        }
        // The client may have gone: an answer that is too long is not read.
        let _ = theirs.write_all(&reply).await;
        String::from_utf8(got).expect("text")
    });
    let answer = exchange(ours, &request, "a-credential").await;
    (server.await.expect("the server"), answer)
}

#[tokio::test]
async fn a_request_goes_out_as_http() {
    let reply = b"HTTP/1.1 200 OK\r\netag: \"x\"\r\ncontent-length: 2\r\n\r\n[]".to_vec();
    let get = Request::Get {
        path: "/repos/example/project/pulls?page=1".into(),
        etag: Some("W/\"old\"".into()),
    };
    let (got, answer) = exchanged(get, reply.clone()).await;
    let got = got.to_ascii_lowercase();
    assert!(
        got.starts_with("get /repos/example/project/pulls?page=1 http/1.1\r\n"),
        "{got}"
    );
    for line in [
        "host: api.github.com",
        "authorization: bearer a-credential",
        "accept: application/vnd.github+json",
        "if-none-match: w/\"old\"",
        "user-agent: mitzo-services",
    ] {
        assert!(got.contains(&format!("\r\n{line}\r\n")), "{line} in {got}");
    }
    let answer = answer.expect("an answer");
    assert_eq!(answer.status, 200);
    assert_eq!(answer.headers["etag"], "\"x\"");
    assert_eq!(answer.body, "[]");

    let diff = Request::Diff {
        path: "/repos/example/project/compare/a...b".into(),
    };
    let (got, _) = exchanged(diff, reply.clone()).await;
    assert!(
        got.starts_with("GET /repos/example/project/compare/a...b HTTP/1.1\r\n"),
        "{got}"
    );
    assert!(
        got.contains("\r\naccept: application/vnd.github.diff\r\n"),
        "{got}"
    );

    let (got, _) = exchanged(Request::Query("query{a{b}}".into()), reply).await;
    assert!(got.starts_with("POST /graphql HTTP/1.1\r\n"), "{got}");
    assert!(
        got.ends_with("\r\n\r\n{\"query\":\"query{a{b}}\"}"),
        "{got}"
    );
}

#[tokio::test]
async fn an_answer_that_cannot_be_used_is_an_error_without_the_credential() {
    let get = || Request::Get {
        path: "/x".into(),
        etag: None,
    };
    let mut too_long = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n",
        ANSWER_MAX + 1
    )
    .into_bytes();
    too_long.resize(too_long.len() + ANSWER_MAX + 1, b' ');
    for reply in [
        too_long,
        b"HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\n[]".to_vec(),
        b"something else\r\n\r\n".to_vec(),
        Vec::new(),
    ] {
        let (_, answer) = exchanged(get(), reply).await;
        let why = answer.expect_err("no answer");
        assert!(!why.contains("a-credential"), "{why}");
    }
    let (ours, _theirs) = tokio::io::duplex(64);
    let why = exchange(ours, &get(), "a\ncredential")
        .await
        .expect_err("a credential of two lines");
    assert!(
        !why.contains("credential\n") && !why.contains("a\n"),
        "{why}"
    );
}
