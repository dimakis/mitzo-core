//! The GitHub profile's API grammar: what `gh` 2.104 sends to
//! `api.github.com` to read pull requests, checks and run logs.
//!
//! Default deny, and recorded, not guessed: `tests/gh_capture.rs` runs the
//! pinned `gh` against a stub, and `tests/gh_profile.rs` checks that this
//! grammar is exactly what that run recorded (`tests/fixtures/`).
//!
//! - **REST**: `GET` of a listed route ([`ROUTES`]) with its listed query
//!   parameters. The repository is in the path, by name, or by number in
//!   the next-page links GitHub gives.
//! - **GraphQL**: a document is recognised by the SHA-256 of its text
//!   ([`DOCUMENTS`]) and never parsed. Each lists the variables it may
//!   carry and which of them name the repository. A document that names a
//!   pull request by node ID does not say which repository that is in, so
//!   the relay asks GitHub first ([`RESOLVE_NODE`]).
//! - **Writes** are refused with `writes_not_enabled` until the relay holds
//!   effects (kernel note §4.7.1). Whether a refused document was a write is
//!   only a label: an unlisted document never passes.
//!
//! So `gh pr view --json` and `gh pr list --json` are refused: `gh` writes a
//! new document for every choice of fields. The refusal names the commands
//! that do pass, for the same pull request or list ([`use_instead`]).

use crate::http::RequestHead;
use crate::log::Outcome;
use crate::policy;
use serde_json::Value;

/// The API's host.
pub const API_HOST: &str = "api.github.com";

/// Largest GraphQL request body.
pub const MAX_API_BODY: usize = 256 * 1024;

/// The request headers forwarded to the API. Every other header is dropped,
/// and the relay sets its own `user-agent` and `authorization`.
pub const API_HEADERS: &[&str] = &[
    "accept",
    "content-type",
    "graphql-features",
    "x-github-api-version",
];

/// Longest text accepted for one query parameter or path segment.
const MAX_TEXT: usize = 255;

/// The relay's own question, before it forwards a document that names a pull
/// request by node ID: which repository is it in?
pub(crate) const RESOLVE_NODE: &str = "query RepositoryOfNode($id: ID!) { node(id: $id) { __typename ... on PullRequest { repository { databaseId } } } }";

/// How a request names the repository it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// By owner and name.
    Name(String, String),
    /// By the repository's number.
    Number(u64),
    /// By a pull request's node ID, which the relay has to resolve.
    Node(String),
    /// None: a question about the API's schema, which reads no repository.
    Schema,
}

/// A request the grammar allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ApiRead {
    /// For the access log.
    pub label: &'static str,
    pub target: Target,
    /// Whether GitHub answers it with a redirect to a listed host.
    pub redirects: bool,
}

/// One segment of a route's path, after the repository.
#[derive(Clone, Copy, Debug)]
enum Seg {
    Is(&'static str),
    /// A decimal number.
    Number,
    /// A workflow's file name, or a branch, tag or commit.
    Name,
}

struct Route {
    label: &'static str,
    path: &'static [Seg],
    query: &'static [&'static str],
    redirects: bool,
}

const fn route(label: &'static str, path: &'static [Seg], query: &'static [&'static str]) -> Route {
    Route {
        label,
        path,
        query,
        redirects: false,
    }
}

/// A route GitHub answers by redirecting to a download host.
const fn download(label: &'static str, path: &'static [Seg]) -> Route {
    Route {
        label,
        path,
        query: &[],
        redirects: true,
    }
}

const PAGES: &[&str] = &["page", "per_page"];
const PULLS: &[&str] = &["base", "head", "page", "per_page", "state"];
const RUN: &[&str] = &["exclude_pull_requests"];
const RUNS: &[&str] = &[
    "actor",
    "branch",
    "created",
    "event",
    "exclude_pull_requests",
    "head_sha",
    "page",
    "per_page",
    "status",
];

/// The REST routes, all `GET`, after `/repos/{owner}/{repo}/`.
const ROUTES: &[Route] = {
    use Seg::{Is, Name, Number};
    &[
        route("api:pulls", &[Is("pulls")], PULLS),
        route("api:pull", &[Is("pulls"), Number], &[]),
        route(
            "api:pull-comments",
            &[Is("pulls"), Number, Is("comments")],
            PAGES,
        ),
        route(
            "api:pull-reviews",
            &[Is("pulls"), Number, Is("reviews")],
            PAGES,
        ),
        route("api:pull-files", &[Is("pulls"), Number, Is("files")], PAGES),
        route(
            "api:pull-commits",
            &[Is("pulls"), Number, Is("commits")],
            PAGES,
        ),
        route(
            "api:issue-comments",
            &[Is("issues"), Number, Is("comments")],
            PAGES,
        ),
        route(
            "api:check-runs",
            &[Is("commits"), Name, Is("check-runs")],
            PAGES,
        ),
        route(
            "api:commit-status",
            &[Is("commits"), Name, Is("status")],
            PAGES,
        ),
        route(
            "api:annotations",
            &[Is("check-runs"), Number, Is("annotations")],
            PAGES,
        ),
        route("api:workflows", &[Is("actions"), Is("workflows")], PAGES),
        route("api:workflow", &[Is("actions"), Is("workflows"), Name], &[]),
        route(
            "api:workflow-runs",
            &[Is("actions"), Is("workflows"), Number, Is("runs")],
            RUNS,
        ),
        route("api:runs", &[Is("actions"), Is("runs")], RUNS),
        route("api:run", &[Is("actions"), Is("runs"), Number], RUN),
        route(
            "api:run-attempt",
            &[Is("actions"), Is("runs"), Number, Is("attempts"), Number],
            RUN,
        ),
        route(
            "api:run-jobs",
            &[Is("actions"), Is("runs"), Number, Is("jobs")],
            PAGES,
        ),
        route(
            "api:run-attempt-jobs",
            &[
                Is("actions"),
                Is("runs"),
                Number,
                Is("attempts"),
                Number,
                Is("jobs"),
            ],
            PAGES,
        ),
        route(
            "api:run-artifacts",
            &[Is("actions"), Is("runs"), Number, Is("artifacts")],
            PAGES,
        ),
        route("api:job", &[Is("actions"), Is("jobs"), Number], &[]),
        download(
            "api:run-log",
            &[Is("actions"), Is("runs"), Number, Is("logs")],
        ),
        download(
            "api:run-attempt-log",
            &[
                Is("actions"),
                Is("runs"),
                Number,
                Is("attempts"),
                Number,
                Is("logs"),
            ],
        ),
        download(
            "api:job-log",
            &[Is("actions"), Is("jobs"), Number, Is("logs")],
        ),
    ]
};

/// What a GraphQL variable holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Var {
    /// The repository's owner. Required.
    Owner,
    /// The repository's name. Required.
    Repo,
    /// A pull request's node ID. Required.
    Node,
    Number,
    /// Text, or null.
    Text,
    /// A list of pull-request states, or null.
    States,
}

/// A GraphQL document `gh` sends.
struct Document {
    label: &'static str,
    /// SHA-256 of the document's text, in hexadecimal.
    sha256: &'static str,
    variables: &'static [(&'static str, Var)],
}

const BY_NUMBER: &[(&str, Var)] = &[
    ("owner", Var::Owner),
    ("repo", Var::Repo),
    ("pr_number", Var::Number),
];
const BY_BRANCH: &[(&str, Var)] = &[
    ("owner", Var::Owner),
    ("repo", Var::Repo),
    ("headRefName", Var::Text),
    ("states", Var::States),
];
const PROJECT_ITEMS: &[(&str, Var)] = &[
    ("owner", Var::Owner),
    ("name", Var::Repo),
    ("number", Var::Number),
    ("endCursor", Var::Text),
];
const NODE_PAGE: &[(&str, Var)] = &[("id", Var::Node), ("endCursor", Var::Text)];
const LIST: &[(&str, Var)] = &[
    ("owner", Var::Owner),
    ("repo", Var::Repo),
    ("limit", Var::Number),
    ("endCursor", Var::Text),
    ("baseBranch", Var::Text),
    ("headBranch", Var::Text),
    ("state", Var::States),
];
const RUN_PULL: &[(&str, Var)] = &[
    ("owner", Var::Owner),
    ("repo", Var::Repo),
    ("headRefName", Var::Text),
];

/// The read documents of `gh` 2.104.
const DOCUMENTS: &[Document] = &[
    // `gh pr view N`
    Document {
        label: "api:gql-pull",
        sha256: "fee2da6d4ef63c7d179f117d2416487661dd993d5d7122f1b0b83d33729c912f",
        variables: BY_NUMBER,
    },
    // `gh pr checks N`
    Document {
        label: "api:gql-pull-for-checks",
        sha256: "530b3b22e0b40a83966dc890e8eaaac931a04bf7863c2ee55f9441bc5e65ae8c",
        variables: BY_NUMBER,
    },
    // `gh pr diff N`
    Document {
        label: "api:gql-pull-for-diff",
        sha256: "6e06425431c4e91e05b6efff42a1ed42ea0862fbb8301f0639da706d66305d74",
        variables: BY_NUMBER,
    },
    // The same three for the current branch.
    Document {
        label: "api:gql-branch-pull",
        sha256: "997c452735971caac78880ea7882a70eed9a344fd8a1ffa0d3860664eb0863f2",
        variables: BY_BRANCH,
    },
    Document {
        label: "api:gql-branch-pull-for-checks",
        sha256: "f426ae66bf227d6e8677427d032599ae96e553e9c0b29b35194877015843946b",
        variables: BY_BRANCH,
    },
    Document {
        label: "api:gql-branch-pull-for-diff",
        sha256: "a35b9825851397038742eed0df78fc98fa3be8baead949027ca2d8002f577bba",
        variables: BY_BRANCH,
    },
    // The rest of `gh pr view`: projects, then the pages after the first.
    Document {
        label: "api:gql-project-items",
        sha256: "699a348b871307b4cf5d51134eb4fed3b1991e67fef56cbd3563852db35d7182",
        variables: PROJECT_ITEMS,
    },
    Document {
        label: "api:gql-pull-comments",
        sha256: "e662567aaf559cd4bbb241a2db943385d0fb014c7160d8a52951983eb827446e",
        variables: NODE_PAGE,
    },
    Document {
        label: "api:gql-pull-reviews",
        sha256: "94cc3fe519cb1a44fba04af04f660b550b2a48bc4984786f4a50811d445efa72",
        variables: NODE_PAGE,
    },
    Document {
        label: "api:gql-pull-more-checks",
        sha256: "77feda6832224594eb049dfc6f421dc790b8e68a8dccd9548d2ae286c81c7bac",
        variables: NODE_PAGE,
    },
    // `gh pr checks`, and what it asks of the schema first.
    Document {
        label: "api:gql-checks",
        sha256: "5adc8c847d08993551b5535abd2d6b57df1216532889f3c3143f9ad51e9d40ac",
        variables: NODE_PAGE,
    },
    Document {
        label: "api:gql-pull-fields",
        sha256: "72ae53293863d3e0659cdd849e103339ed56013dd4560970ce20955a44c088c1",
        variables: &[],
    },
    Document {
        label: "api:gql-run-fields",
        sha256: "fcdfd2dd47d63c1fd881926e11261a5d711d9ac598c2443d33d7f4387060cbe7",
        variables: &[],
    },
    // `gh pr list`
    Document {
        label: "api:gql-pull-list",
        sha256: "24162b0a7510c49b4b2c1d7bf1d8be660d497348dd015d483855685787c28f83",
        variables: LIST,
    },
    // `gh run view`: the run's pull request.
    Document {
        label: "api:gql-run-pull",
        sha256: "dbfa15dda6222e6fe33c73bcedbe95a03ba5907c49885a174eb7886ef5fc44df",
        variables: RUN_PULL,
    },
];

/// The log's name for every route and document, for the test that each was
/// recorded.
pub fn profile_labels() -> Vec<&'static str> {
    let routes = ROUTES.iter().map(|r| r.label);
    routes.chain(DOCUMENTS.iter().map(|d| d.label)).collect()
}

fn text_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_TEXT
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn number(s: &str) -> Option<u64> {
    // No sign, no leading zero: one spelling for each number.
    let plain = s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0');
    plain.then(|| s.parse().ok()).flatten()
}

/// Whether a query parameter's value is one its name can have.
fn parameter_ok(name: &str, value: &str) -> bool {
    match name {
        "page" | "per_page" => number(value).is_some(),
        "exclude_pull_requests" => value == "true",
        _ => {
            let mut bytes = value.bytes();
            if value.is_empty() || value.len() > MAX_TEXT {
                return false;
            }
            while let Some(b) = bytes.next() {
                let ok = match b {
                    b'%' => [bytes.next(), bytes.next()]
                        .iter()
                        .all(|h| h.is_some_and(|h| h.is_ascii_hexdigit())),
                    _ => b.is_ascii_alphanumeric() || b"._~-+*:".contains(&b),
                };
                if !ok {
                    return false;
                }
            }
            true
        }
    }
}

/// Whether a query string carries only `allowed` parameters, each once.
fn query_ok(query: Option<&str>, allowed: &[&str]) -> bool {
    let Some(query) = query else { return true };
    let mut seen = Vec::new();
    query.split('&').all(|pair| {
        let Some((name, value)) = pair.split_once('=') else {
            return false;
        };
        let fresh = !seen.contains(&name);
        seen.push(name);
        fresh && allowed.contains(&name) && parameter_ok(name, value)
    })
}

/// Classify a REST request, or say why it is refused.
pub(crate) fn classify_rest(method: &str, target: &str) -> Result<ApiRead, Outcome> {
    match method {
        "GET" => {}
        "POST" | "PUT" | "PATCH" | "DELETE" => return Err(Outcome::WritesNotEnabled),
        _ => return Err(Outcome::NotAllowlisted),
    }
    let refused = Err(Outcome::NotAllowlisted);
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let (repository, rest) = match parts.as_slice() {
        ["repos", owner, name, rest @ ..] if text_ok(owner) && text_ok(name) => {
            (Target::Name(owner.to_string(), name.to_string()), rest)
        }
        ["repositories", id, rest @ ..] => match number(id) {
            Some(id) => (Target::Number(id), rest),
            None => return refused,
        },
        _ => return refused,
    };
    let found = ROUTES.iter().find(|r| {
        r.path.len() == rest.len()
            && r.path.iter().zip(rest).all(|(seg, part)| match seg {
                Seg::Is(s) => s == part,
                Seg::Number => number(part).is_some(),
                Seg::Name => text_ok(part),
            })
    });
    match found {
        Some(r) if query_ok(query, r.query) => Ok(ApiRead {
            label: r.label,
            target: repository,
            redirects: r.redirects,
        }),
        _ => refused,
    }
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether the request declares one plain JSON body, so that GitHub reads
/// the body as the relay does.
pub(crate) fn json_body(head: &RequestHead) -> bool {
    let types: Vec<&str> = head.all("content-type").collect();
    matches!(
        types.as_slice(),
        ["application/json" | "application/json; charset=utf-8"]
    )
}

/// Classify a GraphQL request's body, or say why it is refused.
pub(crate) fn classify_graphql(body: &[u8]) -> Result<ApiRead, Outcome> {
    // A repeated key could give GitHub another document or repository than
    // the one checked here.
    let Some(Value::Object(top)) = policy::parse_strict(body) else {
        return Err(Outcome::BadRequest);
    };
    if top.keys().any(|k| k != "query" && k != "variables") {
        return Err(Outcome::FieldNotAllowed);
    }
    let Some(text) = top.get("query").and_then(Value::as_str) else {
        return Err(Outcome::BadRequest);
    };
    let digest = hex(&mitzo_crypto_provider::digest::sha256(text.as_bytes()));
    let Some(document) = DOCUMENTS.iter().find(|d| d.sha256 == digest) else {
        return Err(if text.trim_start().starts_with("mutation") {
            Outcome::WritesNotEnabled
        } else {
            Outcome::NotAllowlisted
        });
    };
    let empty = serde_json::Map::new();
    let variables = match top.get("variables") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(v)) => v,
        Some(_) => return Err(Outcome::BadRequest),
    };
    let kind = |name: &str| {
        let mut listed = document.variables.iter();
        listed.find(|(n, _)| *n == name).map(|(_, k)| *k)
    };
    for (name, value) in variables {
        let ok = match kind(name) {
            None => false,
            Some(Var::Owner | Var::Repo) => value.as_str().is_some_and(text_ok),
            Some(Var::Node) => value.is_string(),
            Some(Var::Number) => value.is_u64(),
            Some(Var::Text) => value.is_string() || value.is_null(),
            Some(Var::States) => match value {
                Value::Null => true,
                Value::Array(states) => states
                    .iter()
                    .all(|s| matches!(s.as_str(), Some("OPEN" | "CLOSED" | "MERGED"))),
                _ => false,
            },
        };
        if !ok {
            return Err(Outcome::ValueNotAllowed);
        }
    }
    let value = |wanted: Var| {
        let (name, _) = document.variables.iter().find(|(_, k)| *k == wanted)?;
        variables.get(*name)?.as_str().map(str::to_string)
    };
    let listed = |wanted: Var| document.variables.iter().any(|(_, k)| *k == wanted);
    let target = if document.variables.is_empty() {
        Some(Target::Schema)
    } else if listed(Var::Node) {
        value(Var::Node).map(Target::Node)
    } else {
        value(Var::Owner)
            .zip(value(Var::Repo))
            .map(|(owner, repo)| Target::Name(owner, repo))
    };
    match target {
        Some(target) => Ok(ApiRead {
            label: document.label,
            target,
            redirects: false,
        }),
        None => Err(Outcome::ValueNotAllowed),
    }
}

/// The parts of a pull request that are not in its own REST answer: how the
/// document `gh` makes for `--json` asks for one, and the call that reads it.
const PARTS: &[(&str, &str)] = &[
    ("eviews(first", "pulls/{n}/reviews"),
    ("comments(first", "issues/{n}/comments"),
    ("files(first", "pulls/{n}/files"),
    ("commits(first", "pulls/{n}/commits"),
];

/// What to tell a client whose GraphQL document is not listed: the commands
/// that pass, spelled out for the pull request or the list it asked for.
/// This is only text. What is refused has been decided, and each command is
/// checked like any other request when it comes.
pub(crate) fn use_instead(body: &[u8]) -> String {
    let commands = commands_instead(body).unwrap_or_else(|| {
        vec![
            "gh api repos/OWNER/REPO/pulls/NUMBER".to_string(),
            "gh api 'repos/OWNER/REPO/pulls?state=open'".to_string(),
        ]
    });
    // Each on a line of its own: `gh` adds the address to the first line.
    format!(
        ". The relay takes only the GraphQL documents it lists, and `--json` makes a new one for each choice of fields. Use:\n  {}",
        commands.join("\n  ")
    )
}

fn commands_instead(body: &[u8]) -> Option<Vec<String>> {
    let v = policy::parse_strict(body)?;
    let document = v["query"].as_str()?;
    let variables = &v["variables"];
    let name = |key: &str| variables[key].as_str().filter(|s| text_ok(s));
    let (owner, repo) = (name("owner")?, name("repo")?);
    let branch = |key: &str| {
        let branch = variables[key].as_str().filter(|s| !s.is_empty())?;
        (branch.len() <= MAX_TEXT / 3).then(|| percent_encoded(branch))
    };
    let pulls = format!("repos/{owner}/{repo}/pulls");
    if document.contains("query PullRequestByNumber(") {
        let n = variables["pr_number"].as_u64()?;
        let mut commands = vec![format!("gh api {pulls}/{n}")];
        for (asked, path) in PARTS {
            if document.contains(asked) {
                let path = path.replace("{n}", &n.to_string());
                commands.push(format!("gh api --paginate repos/{owner}/{repo}/{path}"));
            }
        }
        if document.contains("statusCheckRollup") {
            commands.push(format!("gh pr checks {n} -R {owner}/{repo}"));
        }
        return Some(commands);
    }
    if document.contains("query PullRequestForBranch(") {
        let head = branch("headRefName")?;
        return Some(vec![format!(
            "gh api '{pulls}?state=all&head={owner}:{head}'"
        )]);
    }
    if document.contains("query PullRequestList(") {
        let states: Vec<&str> = variables["state"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        // REST has no state for merged: those are closed, with `merged_at`.
        let state = match (states.contains(&"OPEN"), states.len()) {
            (true, 1) => "open",
            (true, _) => "all",
            (false, _) => "closed",
        };
        let limit = variables["limit"].as_u64()?;
        let mut query = format!("state={state}&per_page={}", limit.clamp(1, 100));
        for (key, parameter) in [("baseBranch", "base="), ("headBranch", "head=")] {
            if variables[key].is_null() {
                continue;
            }
            query.push_str(&format!("&{parameter}"));
            if key == "headBranch" {
                query.push_str(&format!("{owner}:"));
            }
            query.push_str(&branch(key)?);
        }
        // `gh` asks for at most 100 at a time, however many it was told to get.
        let pages = if limit >= 100 { "--paginate " } else { "" };
        return Some(vec![format!("gh api {pages}'{pulls}?{query}'")]);
    }
    None
}

/// `text` as one query parameter's value.
fn percent_encoded(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._~-".contains(&b);
    text.bytes()
        .map(|b| match plain(b) {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
}

/// The repository's number in GitHub's answer to [`RESOLVE_NODE`]. `None`
/// if the node is not a pull request, or not one the credential can see.
pub(crate) fn resolved_repository(answer: &[u8]) -> Option<u64> {
    let v: Value = serde_json::from_slice(answer).ok()?;
    let node = &v["data"]["node"];
    (node["__typename"] == "PullRequest")
        .then(|| node["repository"]["databaseId"].as_u64())
        .flatten()
}
