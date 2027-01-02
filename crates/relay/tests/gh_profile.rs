//! The GitHub API profile (kernel note §4.7) against what `gh` 2.104 was
//! recorded sending, on every test run.
//!
//! `tests/gh_capture.rs` ran the pinned `gh` against a stub and recorded
//! every request in `tests/fixtures/gh-2.104.0.json`. These tests replay
//! them through the relay to the same stub, and check that:
//!
//! - **complete**: each recorded request is forwarded, with the relay's
//!   credential and only the listed headers;
//! - **tight**: every route and document of the profile was recorded;
//! - nothing else passes, and what is refused never reaches GitHub;
//! - a redirect is followed as a `GET` without the credential, for at most
//!   three hops, to listed hosts only.
//!
//! No real GitHub and no `gh`.

mod github;

use github::*;
use mitzo_relay::network::{
    GithubProfile, GrantedRepository, NetworkConfig, NetworkHandle, NetworkRelay, github_api,
};
use mitzo_relay::{
    AccessLog, AccessRecord, Clock, Credential, CredentialKind, Limits, MemoryLog, StandIn,
    Upstream,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const FIXTURE: &str = include_str!("fixtures/gh-2.104.0.json");
const TOKEN: &str = "ghs_relaytestinstallationtokenCCCC";
/// A listed redirect host the recorded commands do not use.
const ARCHIVE_HOST: &str = "codeload.github.com";
const UNLISTED_HOST: &str = "productionresultssa99.blob.core.windows.net";

fn fixture() -> Value {
    let v: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(v["gh_version"], "2.104.0");
    v
}

struct Relay {
    handle: NetworkHandle,
    stand_in: StandIn,
    log: Arc<MemoryLog>,
    stub: Stub,
}

struct FixedClock(SystemTime);

impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        self.0
    }
}

fn profile(stub: &Stub, redirect_hosts: &[&str]) -> GithubProfile {
    let at = |host: &str| Upstream::at_address(host, stub.addr, stub.roots.clone()).unwrap();
    GithubProfile {
        repositories: vec![GrantedRepository::new("Acme", "Widgets", REPOSITORY_ID)],
        credential: Credential::enrol(
            CredentialKind::GithubAppToken,
            TOKEN.as_bytes(),
            Some(SystemTime::now() + Duration::from_secs(3600)),
            SystemTime::now(),
        )
        .unwrap(),
        git: at("github.com"),
        api: at(API),
        redirects: redirect_hosts.iter().map(|h| at(h)).collect(),
    }
}

impl Relay {
    fn with(answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> Relay {
        Self::at(answer, SystemTime::now())
    }

    fn at(answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static, now: SystemTime) -> Relay {
        Self::within(answer, now, Limits::default())
    }

    fn within(
        answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static,
        now: SystemTime,
        limits: Limits,
    ) -> Relay {
        let listed = [RUN_LOG_HOST, JOB_LOG_HOST, ARCHIVE_HOST];
        let mut names = vec![API, "github.com", UNLISTED_HOST];
        names.extend(listed);
        let stub = Stub::upstream(&names, answer);
        let stand_in = StandIn::generate().unwrap();
        let log = Arc::new(MemoryLog::default());
        let mut config = NetworkConfig::new(
            "gh-test",
            stand_in.clone(),
            Some(profile(&stub, &listed)),
            None,
        );
        config.clock = Arc::new(FixedClock(now));
        config.limits = limits;
        let handle = NetworkRelay::bind(config, log.clone() as Arc<dyn AccessLog>)
            .unwrap()
            .spawn()
            .unwrap();
        Relay {
            handle,
            stand_in,
            log,
            stub,
        }
    }

    fn start() -> Relay {
        Self::with(github)
    }

    fn raw(&self, request: &[u8]) -> String {
        let target = format!("{API}:443");
        tunnel(
            self.handle.local_addr(),
            &self.stand_in,
            &target,
            API,
            request,
        )
    }

    fn get(&self, target: &str) -> String {
        self.raw(format!("GET {target} HTTP/1.1\r\nhost: {API}\r\n\r\n").as_bytes())
    }

    fn graphql_with(&self, headers: &str, body: &[u8]) -> String {
        let mut request = format!(
            "POST /graphql HTTP/1.1\r\nhost: {API}\r\n{headers}content-length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        request.extend_from_slice(body);
        self.raw(&request)
    }

    fn graphql(&self, body: &Value) -> String {
        self.graphql_with(
            "content-type: application/json\r\n",
            body.to_string().as_bytes(),
        )
    }

    /// The log once it holds `n` records, or after five seconds: a record is
    /// written after its response has gone.
    fn records(&self, n: usize) -> Vec<AccessRecord> {
        self.records_of(n, |_| true)
    }

    /// The records of the client's own requests, once there are `n`: without
    /// those of the relay's questions about a node.
    fn client_records(&self, n: usize) -> Vec<AccessRecord> {
        self.records_of(n, |r| r.path != "api:node-repository")
    }

    fn records_of(&self, n: usize, wanted: impl Fn(&AccessRecord) -> bool) -> Vec<AccessRecord> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut records = self.log.records();
            records.retain(&wanted);
            if records.len() >= n || Instant::now() >= deadline {
                return records;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Refused in the API's own shape, whose message `gh` prints.
fn refused(response: &str, status: u16, code: &str) -> bool {
    let Some((head, body)) = response.split_once("\r\n\r\n") else {
        return false;
    };
    let message: Value = serde_json::from_str(body).unwrap_or_default();
    head.starts_with(&format!("HTTP/1.1 {status} "))
        && message["message"]
            .as_str()
            .is_some_and(|m| m.starts_with(&format!("mitzo-relay refused the request: {code}")))
}

/// A recorded request as `gh` sent it: every header name it was seen with.
fn wire(recorded: &Value, names: &Value) -> Vec<u8> {
    let mut out = format!(
        "{} {} HTTP/1.1\r\nhost: {API}\r\n",
        recorded["method"].as_str().unwrap(),
        recorded["target"].as_str().unwrap()
    );
    let body = recorded["body"].as_str().unwrap();
    for name in names.as_array().unwrap() {
        let name = name.as_str().unwrap();
        let value = match (name, recorded["headers"][name].as_str()) {
            ("host" | "content-length", _) => continue,
            ("authorization", _) => "token session-stand-in",
            (_, Some(v)) => v,
            // The recording leaves out a listed header `gh` did not send.
            (n, None) if github_api::API_HEADERS.contains(&n) => continue,
            (_, None) => "recorded-name-only",
        };
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len()));
    out.into_bytes()
}

#[test]
fn every_recorded_request_passes_with_only_the_relays_credential() {
    let relay = Relay::start();
    let fixture = fixture();
    let requests = fixture["requests"].as_array().unwrap();
    assert!(requests.len() > 30);
    for r in requests {
        relay.stub.clear();
        let response = relay.raw(&wire(r, &fixture["header_names"]));
        assert!(response.starts_with("HTTP/1.1 200 "), "{r}\n{response}");
        let seen = relay.stub.seen();
        let sent: Vec<&Seen> = seen
            .iter()
            .filter(|s| s.host() == API && !s.body.windows(16).any(|w| w == b"RepositoryOfNode"))
            .collect();
        let [s] = sent.as_slice() else {
            panic!("{r}: {seen:?}")
        };
        // The same request, byte for byte where it matters.
        assert_eq!(s.method, r["method"]);
        assert_eq!(s.target, r["target"]);
        assert_eq!(s.body, r["body"].as_str().unwrap().as_bytes());
        for name in github_api::API_HEADERS {
            let want: Vec<&str> = r["headers"][name].as_str().into_iter().collect();
            assert_eq!(s.header(name), want, "{name}: {r}");
        }
        assert_eq!(s.header("authorization"), [format!("Bearer {TOKEN}")]);
        assert_eq!(s.header("user-agent"), ["mitzo-relay"]);
        // And nothing else the client said.
        let own = [
            "host",
            "user-agent",
            "authorization",
            "accept-encoding",
            "content-length",
            "connection",
        ];
        for (n, _) in &s.headers {
            assert!(
                own.contains(&n.as_str()) || github_api::API_HEADERS.contains(&n.as_str()),
                "{n}"
            );
        }
        assert!(!format!("{seen:?}").contains(relay.stand_in.expose()));
    }
}

#[test]
fn every_route_and_document_of_the_profile_was_recorded() {
    let relay = Relay::start();
    let fixture = fixture();
    let requests = fixture["requests"].as_array().unwrap();
    for r in requests {
        relay.raw(&wire(r, &fixture["header_names"]));
    }
    let used: BTreeSet<&str> = relay
        .client_records(requests.len())
        .iter()
        .map(|r| r.path)
        .collect();
    let listed = github_api::profile_labels();
    let unique: BTreeSet<&str> = listed.iter().copied().collect();
    assert_eq!(unique.len(), listed.len(), "a label names one thing");
    assert_eq!(used, unique);
    // Every recorded header is forwarded, or known to be dropped.
    let dropped = [
        "accept-encoding",
        "authorization",
        "content-length",
        "host",
        "time-zone",
        "user-agent",
        "x-gh-cache-ttl",
    ];
    for name in fixture["header_names"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        assert!(
            dropped.contains(&name) != github_api::API_HEADERS.contains(&name),
            "{name}"
        );
    }
}

/// The recorded variables of the document this command sent.
fn recorded_graphql(contains: &str) -> Value {
    let fixture = fixture();
    let mut requests = fixture["requests"].as_array().unwrap().iter();
    let found = requests
        .find(|r| r["body"].as_str().unwrap().contains(contains))
        .unwrap();
    serde_json::from_str(found["body"].as_str().unwrap()).unwrap()
}

#[test]
fn a_repository_outside_the_grant_is_refused_and_never_reached() {
    let relay = Relay::start();
    let fixture = fixture();
    let elsewhere = |s: &str| {
        s.replace("/acme/widgets/", "/acme/secret/")
            .replace("/repositories/1001/", "/repositories/1002/")
            .replace("\"widgets\"", "\"secret\"")
            .replace(PULL_NODE, OTHER_PULL_NODE)
            .replace(LONG_PULL_NODE, OTHER_PULL_NODE)
    };
    let mut refusals = 0;
    for r in fixture["requests"].as_array().unwrap() {
        let mut other = r.clone();
        for part in ["target", "body"] {
            other[part] = elsewhere(r[part].as_str().unwrap()).into();
        }
        if other == *r {
            // A question about the schema, which names no repository.
            assert!(r["body"].as_str().unwrap().contains("__type"), "{r}");
            continue;
        }
        let response = relay.raw(&wire(&other, &fixture["header_names"]));
        assert!(
            refused(&response, 403, "repository_not_granted"),
            "{other}\n{response}"
        );
        refusals += 1;
    }
    assert!(refusals > 30);
    // GitHub was asked only which repository a node is in.
    for s in relay.stub.seen() {
        let (document, variables) = s.graphql().unwrap();
        assert!(document.contains("RepositoryOfNode"), "{s:?}");
        assert_eq!(variables, json!({ "id": OTHER_PULL_NODE }));
    }
}

#[test]
fn a_node_whose_repository_cannot_be_told_is_refused() {
    let checks = recorded_graphql("isRequired(pullRequestId");
    let answers: Vec<(&str, Answer, u16, &str)> = vec![
        (
            "not visible to the credential",
            Answer::json(json!({ "data": { "node": null }, "errors": [{ "type": "NOT_FOUND" }] })),
            403,
            "repository_not_granted",
        ),
        (
            "another type of node",
            Answer::json(json!({ "data": { "node": { "__typename": "Issue",
                "repository": { "databaseId": REPOSITORY_ID } } } })),
            403,
            "repository_not_granted",
        ),
        (
            "no number",
            Answer::json(json!({ "data": { "node": { "__typename": "PullRequest",
                "repository": { "databaseId": null } } } })),
            403,
            "repository_not_granted",
        ),
        ("an error", Answer::status(500), 502, "upstream_error"),
        ("refused", Answer::status(401), 502, "upstream_error"),
        (
            "a redirect",
            Answer::redirect(302, &format!("https://{RUN_LOG_HOST}/x")),
            502,
            "upstream_error",
        ),
        (
            "too long an answer",
            Answer {
                body: vec![b' '; 100 * 1024],
                ..Answer::json(Value::Null)
            },
            502,
            "upstream_error",
        ),
    ];
    for (what, answer, status, code) in answers {
        let relay = Relay::with(move |_| answer.clone());
        let response = relay.graphql(&checks);
        assert!(refused(&response, status, code), "{what}: {response}");
        assert_eq!(relay.stub.seen().len(), 1, "{what}: only the question");
        let records = relay.records(2);
        assert_eq!(records.len(), 2, "{what}");
        assert_eq!(records[0].path, "api:node-repository");
    }
    // GitHub may send its answer in chunks.
    let relay = Relay::with(|s| {
        let mut a = github(s);
        a.headers
            .push(("transfer-encoding".into(), "chunked".into()));
        a
    });
    let response = relay.graphql(&checks);
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    assert_eq!(relay.stub.seen().len(), 2);
}

#[test]
fn an_unlisted_graphql_document_is_refused() {
    let relay = Relay::start();
    let good = recorded_graphql("number,headRefName,id}\\n");
    assert!(relay.graphql(&good).starts_with("HTTP/1.1 200 "));
    relay.stub.clear();
    let with = |key: &str, value: Value| {
        let mut b = good.clone();
        b[key] = value;
        b
    };
    let variable = |key: &str, value: Value| {
        let mut b = good.clone();
        b["variables"][key] = value;
        b
    };
    let text = good["query"].as_str().unwrap();
    let mut no_owner = good.clone();
    no_owner["variables"]
        .as_object_mut()
        .unwrap()
        .remove("owner");
    let cases: Vec<(&str, Value, u16, &str)> = vec![
        (
            "one more space",
            with("query", format!("{text} ").into()),
            403,
            "not_allowlisted",
        ),
        (
            "another field, as `gh pr view --json` makes",
            with("query", text.replace("headRefName", "title").into()),
            403,
            "not_allowlisted",
        ),
        (
            "a second query beside a listed one",
            with(
                "query",
                format!("{text} query Q {{ viewer {{ login }} }}").into(),
            ),
            403,
            "not_allowlisted",
        ),
        (
            "an anonymous query",
            json!({ "query": "{ viewer { login } }" }),
            403,
            "not_allowlisted",
        ),
        (
            "a mutation",
            json!({ "query": "mutation M($i: MergePullRequestInput!) { mergePullRequest(input: $i) { clientMutationId } }" }),
            403,
            "writes_not_enabled",
        ),
        (
            "a member that chooses another operation",
            with("operationName", "Q".into()),
            403,
            "field_not_allowed",
        ),
        (
            "a variable the document does not take",
            variable("extra", 1.into()),
            403,
            "value_not_allowed",
        ),
        ("no owner", no_owner, 403, "value_not_allowed"),
        (
            "an owner that is not a name",
            variable("owner", json!(["acme"])),
            403,
            "value_not_allowed",
        ),
        (
            "a number that is text",
            variable("pr_number", "7".into()),
            403,
            "value_not_allowed",
        ),
        ("a batch", json!([good]), 400, "bad_request"),
        (
            "no document",
            json!({ "variables": {} }),
            400,
            "bad_request",
        ),
        (
            "variables that are not an object",
            with("variables", json!([1])),
            400,
            "bad_request",
        ),
    ];
    for (what, body, status, code) in cases {
        let response = relay.graphql(&body);
        assert!(refused(&response, status, code), "{what}: {response}");
    }
    // Bodies GitHub could read another way than the relay does.
    let good = good.to_string();
    let twice = good.replacen('{', "{\"query\":\"{viewer{login}}\",", 1);
    let owner_twice = good.replacen("\"owner\":", "\"owner\":\"acme\",\"\\u006fwner\":", 1);
    let marked = [b"\xef\xbb\xbf", good.as_bytes()].concat();
    let json = "content-type: application/json\r\n";
    for (what, headers, body, status, code) in [
        (
            "a repeated member",
            json,
            twice.as_bytes(),
            400,
            "bad_request",
        ),
        (
            "a repeated variable",
            json,
            owner_twice.as_bytes(),
            400,
            "bad_request",
        ),
        ("a byte-order mark", json, &marked, 400, "bad_request"),
        (
            "not JSON",
            json,
            b"query={viewer{login}}",
            400,
            "bad_request",
        ),
        ("no content type", "", good.as_bytes(), 400, "bad_request"),
        (
            "another content type",
            "content-type: application/graphql\r\n",
            good.as_bytes(),
            400,
            "bad_request",
        ),
        (
            "a second content type",
            "content-type: application/json\r\ncontent-type: application/graphql\r\n",
            good.as_bytes(),
            400,
            "bad_request",
        ),
        (
            "a compressed body",
            "content-type: application/json\r\ncontent-encoding: gzip\r\n",
            good.as_bytes(),
            400,
            "bad_request",
        ),
        (
            "too long a body",
            json,
            &vec![b' '; github_api::MAX_API_BODY + 1],
            413,
            "request_too_large",
        ),
    ] {
        let response = relay.graphql_with(headers, body);
        assert!(refused(&response, status, code), "{what}: {response}");
    }
    assert!(relay.stub.seen().is_empty(), "{:?}", relay.stub.seen());
}

/// Send the rest of a request that has been refused already, then read the
/// answer: a client that sends everything before it reads anything.
fn send_rest(mut client: impl Read + Write, rest: &[u8]) -> String {
    for part in rest.chunks(16 * 1024) {
        client
            .write_all(part)
            .and_then(|()| client.flush())
            .expect("the relay still takes the request");
    }
    let mut out = Vec::new();
    client.read_to_end(&mut out).expect("a clean end");
    String::from_utf8_lossy(&out).to_string()
}

/// A refusal sent before the request was read reaches a client that is
/// still sending it.
#[test]
fn a_refusal_reaches_a_client_that_is_still_sending() {
    let relay = Relay::start();
    let addr = relay.handle.local_addr();
    let body = vec![b' '; github_api::MAX_API_BODY + 1];

    // Inside a tunnel: a body over the limit, refused from its length.
    let mut tls = open_tunnel(addr, &relay.stand_in, &format!("{API}:443"), API);
    let head = format!(
        "POST /graphql HTTP/1.1\r\nhost: {API}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    tls.write_all(head.as_bytes()).unwrap();
    tls.write_all(&body[..1024]).unwrap();
    tls.flush().unwrap();
    // A record is written once its refusal has gone.
    assert_eq!(relay.records(1).len(), 1);
    std::thread::sleep(Duration::from_millis(50));
    let response = send_rest(tls, &body[1024..]);
    assert!(
        refused(&response, 413, "request_too_large"),
        "in a tunnel: {response}"
    );

    // Before one: not a CONNECT.
    let mut plain = TcpStream::connect(addr).unwrap();
    let head = format!(
        "POST / HTTP/1.1\r\nhost: {API}\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    plain.write_all(head.as_bytes()).unwrap();
    assert_eq!(relay.records(2).len(), 2);
    std::thread::sleep(Duration::from_millis(50));
    let response = send_rest(plain, &body);
    assert!(
        response.starts_with("HTTP/1.1 405 "),
        "before a tunnel: {response}"
    );
    assert!(relay.stub.seen().is_empty());
}

/// A relay that serves one connection at a time.
fn single() -> Relay {
    let limits = Limits {
        max_connections: 1,
        ..Limits::default()
    };
    Relay::within(github, SystemTime::now(), limits)
}

/// A busy relay answers before it has read anything, and the client still
/// gets the answer.
#[test]
fn a_busy_refusal_reaches_a_client_that_is_still_sending() {
    let relay = single();
    let addr = relay.handle.local_addr();
    let mut held = TcpStream::connect(addr).unwrap();
    held.write_all(b"CONNECT ").unwrap();
    let mut second = TcpStream::connect(addr).unwrap();
    second.write_all(b"CONNECT ").unwrap();
    assert_eq!(relay.records(1).len(), 1);
    std::thread::sleep(Duration::from_millis(50));
    let response = send_rest(second, &vec![b'x'; 64 * 1024]);
    assert!(
        response.starts_with("HTTP/1.1 503 ") && response.contains("busy"),
        "{response}"
    );
}

/// Reading what a refused client still sends ends after a second, however
/// slowly it comes, so the client cannot keep its connection's place.
#[test]
fn a_refused_client_cannot_hold_its_place_by_sending_slowly() {
    let relay = single();
    let mut slow = TcpStream::connect(relay.handle.local_addr()).unwrap();
    slow.write_all(b"POST / HTTP/1.1\r\ncontent-length: 1000000\r\n\r\n")
        .unwrap();
    assert_eq!(relay.records(1).len(), 1);
    let refused_at = Instant::now();
    let sender = std::thread::spawn(move || {
        while refused_at.elapsed() < Duration::from_secs(8) {
            if slow.write_all(b"x").is_err() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    });
    assert!(sender.join().unwrap(), "the relay kept the connection");
    assert!(
        refused_at.elapsed() < Duration::from_secs(5),
        "{:?}",
        refused_at.elapsed()
    );
    // Its place is free again.
    let response = relay.get("/no-such-route");
    assert!(refused(&response, 403, "not_allowlisted"), "{response}");
}

/// The message of an API refusal.
fn message(response: &str) -> String {
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    body["message"].as_str().unwrap().to_string()
}

#[test]
fn a_refused_json_command_is_told_the_commands_that_pass() {
    let relay = Relay::start();
    let fixture = fixture();
    let recorded = fixture["refused"].as_array().unwrap();
    assert_eq!(recorded.len(), REFUSED.len());
    for (r, (args, _, instead)) in recorded.iter().zip(REFUSED) {
        assert_eq!(r["gh"], *args);
        relay.stub.clear();
        let response = relay.raw(&wire(&r["request"], &fixture["header_names"]));
        assert!(refused(&response, 403, "not_allowlisted"), "{response}");
        assert!(relay.stub.seen().is_empty(), "{args}");
        let message = message(&response);
        assert_eq!(named_commands(&message), *instead, "{args}: {message}");
        // Each passes as it is written: `gh api` sends the path unchanged.
        for command in *instead {
            let Some(call) = command.strip_prefix("gh api ") else {
                assert_eq!(*command, "gh pr checks 7 -R acme/widgets");
                continue;
            };
            let path = call.trim_start_matches("--paginate ").replace('\'', "");
            let response = relay.get(&format!("/{path}"));
            assert!(response.starts_with("HTTP/1.1 200 "), "{path}: {response}");
        }
    }
}

#[test]
fn a_refusal_repeats_nothing_a_command_should_not_hold() {
    let relay = Relay::start();
    let fixture = fixture();
    let recorded = |start: &str| {
        let mut all = fixture["refused"].as_array().unwrap().iter();
        let found = all.find(|r| r["gh"].as_str().unwrap().starts_with(start));
        let body = found.unwrap()["request"]["body"].as_str().unwrap();
        serde_json::from_str::<Value>(body).unwrap()
    };
    let general = [
        "gh api repos/OWNER/REPO/pulls/NUMBER",
        "gh api 'repos/OWNER/REPO/pulls?state=open'",
    ];
    let told = |body: &Value| {
        let response = relay.graphql(body);
        assert!(refused(&response, 403, "not_allowlisted"), "{response}");
        message(&response)
    };
    // Another document, or a value that is no name or number.
    let viewer = json!({ "query": "{ viewer { login } }" });
    assert_eq!(named_commands(&told(&viewer)), general);
    for (start, variable, value) in [
        ("pr view 7", "owner", json!("acme; rm -rf x")),
        ("pr view 7", "repo", json!("widgets\n  gh repo delete")),
        ("pr view 7", "pr_number", json!("7; x")),
        ("pr view --json", "headRefName", json!("x".repeat(300))),
        ("pr list", "limit", json!("30' x")),
        ("pr list", "baseBranch", json!(["main"])),
    ] {
        let mut body = recorded(start);
        body["variables"][variable] = value;
        assert_eq!(named_commands(&told(&body)), general, "{variable}");
    }
    // A branch name is encoded, so it cannot end the quotes or the line.
    let mut body = recorded("pr view --json");
    body["variables"]["headRefName"] = "a' b\n  $(c)&d".into();
    assert_eq!(
        named_commands(&told(&body)),
        ["gh api 'repos/acme/widgets/pulls?state=all&head=acme:a%27%20b%0A%20%20%24%28c%29%26d'"]
    );
    assert!(relay.stub.seen().is_empty());
}

#[test]
fn only_the_listed_rest_reads_pass() {
    let relay = Relay::start();
    for target in [
        "/",
        "/user",
        "/repos/acme/widgets",
        "/repos/acme/widgets/",
        "/repos/acme/widgets/pulls/",
        "/repos/acme/widgets/pulls?sort=created",
        "/repos/acme/widgets/pulls/7/",
        "/repos/acme/widgets/pulls/07",
        "/repos/acme/widgets/pulls/+7",
        "/repos/acme/widgets/pulls/7/merge",
        "/repos/acme/widgets/pulls/%37",
        "/repos/acme/widgets/../secret/pulls/7",
        "/repos/acme/widgets/commits/../check-runs",
        "/repos/acme/widgets/commits/a%2Fb/check-runs",
        "/repos/acme/widgets/actions/secrets",
        "/repos/acme/widgets/actions/variables",
        "/repos/acme/widgets/rulesets",
        "/repos/acme/widgets/contents/README",
        "/repos/acme/widgets/tarball/main",
        "/repositories/0/pulls/7",
        "/search/issues?q=repo:acme/widgets",
        "/orgs/acme/repos",
        "/graphql",
        "/graphql?query=x",
        "/repos/acme/widgets/pulls/7?per_page=100",
        "/repos/acme/widgets/actions/runs?q=x",
        "/repos/acme/widgets/actions/runs?page=1&page=2",
        "/repos/acme/widgets/actions/runs?page=-1",
        "/repos/acme/widgets/actions/runs?page",
        "/repos/acme/widgets/actions/runs?",
        "/repos/acme/widgets/actions/runs?branch=",
        "/repos/acme/widgets/actions/runs?branch=%2",
        "/repos/acme/widgets/actions/runs?branch=a/b",
        "/repos/acme/widgets/actions/runs?exclude_pull_requests=false",
        "/repos/acme/widgets/actions/runs/7001/logs?x=1",
    ] {
        let response = relay.get(target);
        assert!(
            refused(&response, 403, "not_allowlisted"),
            "{target}: {response}"
        );
    }
    // Every write, whether or not its route is one that reads.
    for (method, target) in [
        ("POST", "/repos/acme/widgets/issues/7/comments"),
        ("PATCH", "/repos/acme/widgets/pulls/7"),
        ("PUT", "/repos/acme/widgets/pulls/7/merge"),
        ("DELETE", "/repos/acme/widgets/actions/runs/7001/logs"),
        ("POST", "/repos/acme/secret/pulls"),
        ("POST", "/graphql?x=1"),
    ] {
        let response = relay.raw(
            format!("{method} {target} HTTP/1.1\r\nhost: {API}\r\ncontent-length: 0\r\n\r\n")
                .as_bytes(),
        );
        assert!(
            refused(&response, 403, "writes_not_enabled"),
            "{method} {target}: {response}"
        );
    }
    let pull = "/repos/acme/widgets/pulls/7";
    for (request, status, code) in [
        (
            format!("HEAD {pull} HTTP/1.1\r\nhost: {API}\r\n\r\n"),
            403,
            "not_allowlisted",
        ),
        (
            format!("GET {pull} HTTP/1.1\r\nhost: {API}\r\ncontent-length: 2\r\n\r\n{{}}"),
            413,
            "request_too_large",
        ),
    ] {
        let response = relay.raw(request.as_bytes());
        assert!(refused(&response, status, code), "{request}: {response}");
    }
    assert!(relay.stub.seen().is_empty(), "{:?}", relay.stub.seen());
    // An override header is dropped, not obeyed.
    let response = relay.raw(
        format!("GET {pull} HTTP/1.1\r\nhost: {API}\r\nx-http-method-override: DELETE\r\n\r\n")
            .as_bytes(),
    );
    assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
    assert!(
        relay.stub.seen()[0]
            .header("x-http-method-override")
            .is_empty()
    );
}

#[test]
fn the_connect_target_the_tls_name_and_the_host_must_agree() {
    let relay = Relay::start();
    let go = |connect: &str, sni: &str, host: &str| {
        let request = format!("GET /repos/acme/widgets/pulls/7 HTTP/1.1\r\nhost: {host}\r\n\r\n");
        tunnel(
            relay.handle.local_addr(),
            &relay.stand_in,
            &format!("{connect}:443"),
            sni,
            request.as_bytes(),
        )
    };
    let git = "github.com";
    for (connect, sni, host) in [
        (git, API, API),
        (API, git, API),
        (API, API, git),
        (git, git, API),
        (API, git, git),
        (API, API, RUN_LOG_HOST),
    ] {
        let response = go(connect, sni, host);
        assert!(
            response.starts_with("HTTP/1.1 421 ") && response.contains("host_mismatch"),
            "{connect} {sni} {host}: {response}"
        );
    }
    assert!(relay.stub.seen().is_empty());
    assert!(go(API, API, API).starts_with("HTTP/1.1 200 "));
    assert_eq!(relay.stub.seen().len(), 1);
}

/// A stub whose log route starts a chain of redirects: hop `n` of `to`.
fn chain(status: u16, to: Vec<String>) -> Relay {
    Relay::with(move |s| {
        let hop = match s.host() {
            API => 0,
            _ => s.path().trim_start_matches("/hop").parse().unwrap_or(0),
        };
        match to.get(hop) {
            Some(next) => Answer::redirect(status, next),
            None => github(s),
        }
    })
}

const RUN_LOG: &str = "/repos/acme/widgets/actions/runs/7001/logs";

#[test]
fn a_redirect_is_followed_as_a_get_without_the_credential() {
    for status in [301, 302, 303, 307, 308] {
        let relay = chain(
            status,
            vec![format!("https://{JOB_LOG_HOST}/hop1?sig=a%2Fb")],
        );
        let response = relay.raw(
            format!(
                "GET {RUN_LOG} HTTP/1.1\r\nhost: {API}\r\nauthorization: token mine\r\naccept: a/b\r\nx-github-api-version: 1\r\ncookie: c=1\r\n\r\n"
            )
            .as_bytes(),
        );
        // The client sees one answer, from the place the log is.
        assert!(response.starts_with("HTTP/1.1 200 "), "{response}");
        assert!(response.ends_with(JOB_LOG), "{response}");
        let seen = relay.stub.seen();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].host(), JOB_LOG_HOST);
        assert_eq!(seen[1].method, "GET");
        assert_eq!(seen[1].target, "/hop1?sig=a%2Fb");
        assert!(seen[1].body.is_empty());
        let names: Vec<&str> = seen[1].headers.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "host",
                "user-agent",
                "accept",
                "accept-encoding",
                "connection"
            ]
        );
        assert_eq!(seen[1].header("accept"), ["*/*"]);
        assert!(!format!("{:?}", seen[1]).contains(TOKEN));
    }
}

#[test]
fn a_redirect_is_followed_for_at_most_three_hops_to_listed_hosts_only() {
    let hop = |host: &str, n: usize| format!("https://{host}/hop{n}");
    let three = vec![
        hop(RUN_LOG_HOST, 1),
        hop(ARCHIVE_HOST, 2),
        hop(JOB_LOG_HOST, 3),
    ];
    let mut four = three.clone();
    four.push(hop(JOB_LOG_HOST, 4));
    let relay = chain(302, three);
    assert!(relay.get(RUN_LOG).starts_with("HTTP/1.1 200 "));
    assert_eq!(relay.stub.seen().len(), 4);

    let refusals: Vec<(&str, u16, Vec<String>, usize)> = vec![
        ("a fourth hop", 302, four, 4),
        ("an unlisted host", 302, vec![hop(UNLISTED_HOST, 1)], 1),
        (
            "an unlisted host on the second hop",
            302,
            vec![hop(RUN_LOG_HOST, 1), hop("evil.example.com", 2)],
            2,
        ),
        (
            "the API again, as for a renamed repository",
            301,
            vec![format!("https://{API}/repositories/1002/pulls/7")],
            1,
        ),
        ("github.com", 302, vec![hop("github.com", 1)], 1),
        (
            "plain HTTP",
            302,
            vec![format!("http://{RUN_LOG_HOST}/hop1")],
            1,
        ),
        (
            "another port",
            302,
            vec![format!("https://{RUN_LOG_HOST}:8443/hop1")],
            1,
        ),
        (
            "a listed host as a user name",
            302,
            vec![format!("https://{RUN_LOG_HOST}@evil.example.com/hop1")],
            1,
        ),
        ("a relative address", 302, vec!["/hop1".into()], 1),
        (
            "a status that is no redirect",
            304,
            vec![hop(RUN_LOG_HOST, 1)],
            1,
        ),
    ];
    for (what, status, to, reached) in refusals {
        let relay = chain(status, to);
        let response = relay.get(RUN_LOG);
        assert!(
            refused(&response, 502, "upstream_redirect_refused"),
            "{what}: {response}"
        );
        assert_eq!(relay.stub.seen().len(), reached, "{what}");
        let records = relay.records(1);
        assert_eq!(records[0].upstream_status, Some(status), "{what}");
    }

    // No address, or two.
    for headers in [
        vec![],
        vec![
            ("location".to_string(), hop(RUN_LOG_HOST, 1)),
            ("location".to_string(), hop(ARCHIVE_HOST, 1)),
        ],
    ] {
        let relay = Relay::with(move |_| Answer {
            headers: headers.clone(),
            ..Answer::redirect(302, "")
        });
        let response = relay.get(RUN_LOG);
        assert!(
            refused(&response, 502, "upstream_redirect_refused"),
            "{response}"
        );
        assert_eq!(relay.stub.seen().len(), 1);
    }
}

#[test]
fn only_a_log_route_follows_a_redirect() {
    let relay = Relay::with(|_| Answer::redirect(302, &format!("https://{RUN_LOG_HOST}/x")));
    let response = relay.get("/repos/acme/widgets/pulls/7");
    assert!(
        refused(&response, 502, "upstream_redirect_refused"),
        "{response}"
    );
    let response = relay.graphql(&recorded_graphql("query PullRequestList("));
    assert!(
        refused(&response, 502, "upstream_redirect_refused"),
        "{response}"
    );
    assert!(relay.stub.seen().iter().all(|s| s.host() == API));
}

#[test]
fn a_redirect_host_must_prove_its_name() {
    // The stub's certificate does not name the listed host it stands for.
    let stub = Stub::upstream(&[API, "github.com"], github);
    let stand_in = StandIn::generate().unwrap();
    let config = NetworkConfig::new(
        "gh-test",
        stand_in.clone(),
        Some(profile(&stub, &[RUN_LOG_HOST])),
        None,
    );
    let handle = NetworkRelay::bind(config, Arc::new(MemoryLog::default()))
        .unwrap()
        .spawn()
        .unwrap();
    let request = format!("GET {RUN_LOG} HTTP/1.1\r\nhost: {API}\r\n\r\n");
    let response = tunnel(
        handle.local_addr(),
        &stand_in,
        &format!("{API}:443"),
        API,
        request.as_bytes(),
    );
    assert!(refused(&response, 502, "upstream_error"), "{response}");
    assert_eq!(stub.seen().len(), 1);
}

#[test]
fn an_expired_credential_is_never_sent() {
    let relay = Relay::at(github, SystemTime::now());
    assert!(
        relay
            .get("/repos/acme/widgets/pulls/7")
            .starts_with("HTTP/1.1 200 ")
    );
    let stub = Stub::upstream(&[API, "github.com"], github);
    let stand_in = StandIn::generate().unwrap();
    let mut config =
        NetworkConfig::new("gh-test", stand_in.clone(), Some(profile(&stub, &[])), None);
    let clock = Arc::new(LaterClock(std::sync::Mutex::new(SystemTime::now())));
    config.clock = clock.clone();
    let handle = NetworkRelay::bind(config, Arc::new(MemoryLog::default()))
        .unwrap()
        .spawn()
        .unwrap();
    *clock.0.lock().unwrap() += Duration::from_secs(7200);
    let checks = recorded_graphql("isRequired(pullRequestId").to_string();
    for request in [
        format!("GET /repos/acme/widgets/pulls/7 HTTP/1.1\r\nhost: {API}\r\n\r\n"),
        // Nor for the relay's own question.
        format!(
            "POST /graphql HTTP/1.1\r\nhost: {API}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{checks}",
            checks.len()
        ),
    ] {
        let target = format!("{API}:443");
        let response = tunnel(
            handle.local_addr(),
            &stand_in,
            &target,
            API,
            request.as_bytes(),
        );
        assert!(refused(&response, 503, "credential_expired"), "{response}");
    }
    assert!(stub.seen().is_empty());
}

struct LaterClock(std::sync::Mutex<SystemTime>);

impl Clock for LaterClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

#[test]
fn the_access_log_holds_no_query_body_or_signed_address() {
    let relay = Relay::start();
    relay.get("/repos/acme/widgets/actions/runs?branch=private-branch");
    relay.get(RUN_LOG);
    relay.graphql(&recorded_graphql("isRequired(pullRequestId"));
    // The last request also asked which repository its node is in.
    let records = relay.records(4);
    let text: String = records
        .iter()
        .map(|r| r.to_json("gh-test").to_string())
        .collect();
    let paths: BTreeSet<&str> = records.iter().map(|r| r.path).collect();
    let want = [
        "api:gql-checks",
        "api:node-repository",
        "api:run-log",
        "api:runs",
    ];
    assert_eq!(paths, BTreeSet::from(want));
    for secret in [
        TOKEN,
        relay.stand_in.expose(),
        "private-branch",
        "sig=",
        RUN_LOG_HOST,
        "acme",
        "PR_",
    ] {
        assert!(!text.contains(secret), "{secret}: {text}");
    }
}

#[test]
fn a_relay_takes_only_github_as_its_upstreams() {
    let stub = Stub::upstream(&[API], github);
    let bind = |p: GithubProfile| {
        let config = NetworkConfig::new("gh-test", StandIn::generate().unwrap(), Some(p), None);
        NetworkRelay::bind(config, Arc::new(MemoryLog::default()))
            .map(drop)
            .map_err(|e| e.to_string())
    };
    let error = |e: &str| Err(e.to_string());
    assert_eq!(bind(profile(&stub, &[RUN_LOG_HOST])), Ok(()));
    assert_eq!(
        bind(profile(&stub, &[RUN_LOG_HOST, UNLISTED_HOST])),
        error("redirect_host_not_listed")
    );
    let mut p = profile(&stub, &[]);
    p.api = p.git.clone();
    assert_eq!(bind(p), error("upstream_not_github"));
    let mut p = profile(&stub, &[]);
    p.repositories[0].id = 0;
    assert_eq!(bind(p), error("repositories_invalid"));
    // The real one: every listed host is accepted.
    let p = profile(&stub, &[]);
    let real = GithubProfile::public(p.repositories, p.credential).unwrap();
    assert_eq!(real.redirects.len(), 143);
    assert_eq!(bind(real), Ok(()));
}
