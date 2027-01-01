//! A stub GitHub: `api.github.com` and the hosts its answers redirect to,
//! for one made-up repository, `acme/widgets`. No test talks to the real
//! one, and nothing here was copied from it but the shape of its answers.

#![allow(dead_code)]

use base64::Engine;
use mitzo_crypto_provider::rcgen;
use mitzo_relay::StandIn;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const API: &str = "api.github.com";
/// Where GitHub sends a client for a whole run's log.
pub const RUN_LOG_HOST: &str = "results-receiver.actions.githubusercontent.com";
/// Where it sends one for a single job's log.
pub const JOB_LOG_HOST: &str = "productionresultssa0.blob.core.windows.net";

pub const REPOSITORY_ID: u64 = 1001;
pub const RUN: u64 = 7001;
pub const JOB: u64 = 9001;
pub const WORKFLOW: u64 = 501;
/// A pull request that fits in one page, and one that does not.
pub const PULL: u64 = 7;
pub const LONG_PULL: u64 = 8;
pub const PULL_NODE: &str = "PR_widgets7";
pub const LONG_PULL_NODE: &str = "PR_widgets8";
/// A pull request of a repository the session was not granted.
pub const OTHER_PULL_NODE: &str = "PR_secret1";
pub const HEAD: &str = "feature";
pub const JOB_LOG: &str = "2026-01-01T00:00:00.0000000Z hello from the job log\n";

/// A request line, its headers (lower-case names) and its body.
pub type Request = (String, Vec<(String, String)>, Vec<u8>);

pub fn read_request(r: &mut impl BufRead) -> Option<Request> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let request_line = line.trim_end().to_string();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        r.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (n, v) = h.split_once(':')?;
        headers.push((n.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
    let get = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut body = Vec::new();
    if let Some(len) = get("content-length") {
        body.resize(len.parse().ok()?, 0);
        r.read_exact(&mut body).ok()?;
    } else if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            r.read_line(&mut size).ok()?;
            let n = usize::from_str_radix(size.trim(), 16).ok()?;
            if n == 0 {
                let mut end = String::new();
                r.read_line(&mut end).ok()?;
                break;
            }
            let start = body.len();
            body.resize(start + n, 0);
            r.read_exact(&mut body[start..]).ok()?;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf).ok()?;
        }
    }
    Some((request_line, headers, body))
}

/// One request the stub received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    pub fn host(&self) -> &str {
        self.header("host").first().copied().unwrap_or("")
    }

    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or("")
    }

    /// The GraphQL document and its variables.
    pub fn graphql(&self) -> Option<(String, Value)> {
        let v: Value = serde_json::from_slice(&self.body).ok()?;
        Some((v["query"].as_str()?.to_string(), v["variables"].clone()))
    }
}

/// What the stub answers.
#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn json(v: Value) -> Answer {
        Answer {
            status: 200,
            headers: vec![(
                "content-type".into(),
                "application/json; charset=utf-8".into(),
            )],
            body: v.to_string().into_bytes(),
        }
    }

    pub fn redirect(status: u16, to: &str) -> Answer {
        Answer {
            status,
            headers: vec![("location".into(), to.into())],
            body: Vec::new(),
        }
    }

    pub fn status(status: u16) -> Answer {
        Answer {
            status,
            ..Answer::json(json!({ "message": "Not Found" }))
        }
    }

    fn bytes(content_type: &str, body: Vec<u8>) -> Answer {
        Answer {
            status: 200,
            headers: vec![("content-type".into(), content_type.into())],
            body,
        }
    }
}

type Answers = dyn Fn(&Seen) -> Answer + Send + Sync;

/// A TLS server that answers as GitHub's API and its download hosts.
pub struct Stub {
    pub addr: SocketAddr,
    pub roots: rustls::RootCertStore,
    pub ca_pem: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Stub {
    /// Answer TLS directly, as the relay's upstream.
    pub fn upstream(
        hosts: &[&str],
        answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static,
    ) -> Stub {
        Self::start(hosts, false, Arc::new(answer))
    }

    /// Answer as an HTTPS proxy that ends TLS itself, to record what a
    /// client sends with no relay in between.
    pub fn proxy(hosts: &[&str], answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> Stub {
        Self::start(hosts, true, Arc::new(answer))
    }

    fn start(hosts: &[&str], proxy: bool, answer: Arc<Answers>) -> Stub {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        // Another name than the leaf's: Node takes a certificate whose subject
        // is its issuer for a self-signed one.
        ca_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "stub authority");
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let names: Vec<String> = hosts.iter().map(|h| h.to_string()).collect();
        let leaf = rcgen::CertificateParams::new(names)
            .unwrap()
            .signed_by(&leaf_key, &issuer)
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ca.der().clone()).unwrap();
        let mut server = rustls::ServerConfig::builder_with_provider(Arc::new(
            mitzo_crypto_provider::tls_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
        )
        .unwrap();
        server.alpn_protocols = vec![b"http/1.1".to_vec()];
        let server = Arc::new(server);
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                let (server, log, answer) = (server.clone(), log.clone(), answer.clone());
                std::thread::spawn(move || {
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(30)));
                    if proxy {
                        // One byte at a time: what follows is TLS.
                        let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
                        while !head.ends_with(b"\r\n\r\n") {
                            if conn.read_exact(&mut byte).is_err() {
                                return;
                            }
                            head.push(byte[0]);
                        }
                        let _ = conn.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                    }
                    let c = rustls::ServerConnection::new(server).unwrap();
                    let mut tls = rustls::StreamOwned::new(c, conn);
                    let mut r = BufReader::new(&mut tls);
                    let Some((line, headers, body)) = read_request(&mut r) else {
                        return;
                    };
                    drop(r);
                    let mut parts = line.split(' ');
                    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                    if method.is_empty() {
                        return;
                    }
                    let request = Seen {
                        method: method.into(),
                        target: target.into(),
                        headers,
                        body,
                    };
                    log.lock().unwrap().push(request.clone());
                    let a = answer(&request);
                    let mut out = format!("HTTP/1.1 {} Stub\r\n", a.status);
                    for (n, v) in &a.headers {
                        out.push_str(&format!("{n}: {v}\r\n"));
                    }
                    let chunked = a.headers.iter().any(|(n, _)| n == "transfer-encoding");
                    if !chunked {
                        out.push_str(&format!("content-length: {}\r\n", a.body.len()));
                    }
                    out.push_str("connection: close\r\n\r\n");
                    let _ = tls.write_all(out.as_bytes());
                    if chunked {
                        for piece in a.body.chunks(20) {
                            let _ = write!(tls, "{:x}\r\n", piece.len());
                            let _ = tls.write_all(piece);
                            let _ = tls.write_all(b"\r\n");
                        }
                        let _ = tls.write_all(b"0\r\n\r\n");
                    } else {
                        let _ = tls.write_all(&a.body);
                    }
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                });
            }
        });
        Stub {
            addr,
            roots,
            ca_pem: ca.pem(),
            seen,
        }
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    pub fn clear(&self) {
        self.seen.lock().unwrap().clear();
    }
}

/// The proxy authentication a session's client sends.
pub fn auth(si: &StandIn) -> String {
    format!(
        "proxy-authorization: Basic {}\r\n",
        base64::engine::general_purpose::STANDARD.encode(format!("mitzo:{}", si.expose()))
    )
}

/// Accepts any server certificate: lets a test present a name in the TLS
/// handshake that differs from the CONNECT target.
#[derive(Debug)]
struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// CONNECT to `target` through the relay at `relay`, then speak TLS with
/// SNI `sni`, then send `request`. Gives the whole response.
pub fn tunnel(
    relay: SocketAddr,
    stand_in: &StandIn,
    target: &str,
    sni: &str,
    request: &[u8],
) -> String {
    let mut tls = open_tunnel(relay, stand_in, target, sni);
    if tls.write_all(request).is_err() {
        return String::new();
    }
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out);
    String::from_utf8_lossy(&out).to_string()
}

/// A client's TLS connection through the relay.
pub type ClientTls = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// CONNECT to `target` through the relay at `relay`, ready to speak TLS
/// with SNI `sni`.
pub fn open_tunnel(relay: SocketAddr, stand_in: &StandIn, target: &str, sni: &str) -> ClientTls {
    let mut s = TcpStream::connect(relay).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "CONNECT {target} HTTP/1.1\r\n{}\r\n", auth(stand_in)).unwrap();
    let mut reply = Vec::new();
    let mut byte = [0u8; 1];
    while !reply.ends_with(b"\r\n\r\n") {
        s.read_exact(&mut byte).unwrap();
        reply.push(byte[0]);
    }
    assert!(
        reply.starts_with(b"HTTP/1.1 200"),
        "{}",
        String::from_utf8_lossy(&reply)
    );
    let provider = Arc::new(mitzo_crypto_provider::tls_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(provider)))
        .with_no_client_auth();
    let conn = rustls::ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(sni.to_string()).unwrap(),
    )
    .unwrap();
    rustls::StreamOwned::new(conn, s)
}

fn page_info(more: bool) -> Value {
    json!({ "hasNextPage": more, "endCursor": if more { json!("next") } else { Value::Null } })
}

fn user() -> Value {
    json!({ "login": "octo", "id": "U_octo", "name": "Octo" })
}

fn check(name: &str) -> Value {
    json!({
        "__typename": "CheckRun",
        "name": name,
        "checkSuite": { "workflowRun": { "event": "push", "workflow": { "name": "CI" } } },
        "status": "COMPLETED",
        "conclusion": "SUCCESS",
        "startedAt": "2026-01-01T00:00:00Z",
        "completedAt": "2026-01-01T00:01:00Z",
        "detailsUrl": "https://github.com/acme/widgets/actions/runs/7001/job/9001",
        "isRequired": true
    })
}

fn checks(name: &str, more: bool) -> Value {
    json!({ "nodes": [{ "commit": { "statusCheckRollup": {
        "contexts": { "nodes": [check(name)], "pageInfo": page_info(more) }
    } } }] })
}

fn comments(body: &str, more: bool) -> Value {
    json!({
        "nodes": [{
            "id": "IC_1", "author": { "login": "octo" }, "authorAssociation": "MEMBER", "body": body,
            "createdAt": "2026-01-01T00:00:00Z", "includesCreatedEdit": false,
            "isMinimized": false, "minimizedReason": "", "reactionGroups": [],
            "url": "https://github.com/acme/widgets/pull/7#issuecomment-1", "viewerDidAuthor": false
        }],
        "pageInfo": page_info(more), "totalCount": if more { 2 } else { 1 }
    })
}

fn reviews(body: &str, more: bool) -> Value {
    json!({
        "nodes": [{
            "id": "PRR_1", "author": { "login": "octo" }, "includesCreatedEdit": false,
            "url": "https://github.com/acme/widgets/pull/7#pullrequestreview-1", "authorAssociation": "MEMBER",
            "submittedAt": "2026-01-01T00:00:00Z", "body": body, "state": "COMMENTED",
            "commit": { "oid": "c0ffee" }, "reactionGroups": []
        }],
        "pageInfo": page_info(more), "totalCount": if more { 2 } else { 1 }
    })
}

fn pull(number: u64) -> Value {
    let long = number == LONG_PULL;
    json!({
        "id": if long { LONG_PULL_NODE } else { PULL_NODE },
        "number": number, "title": "Add a widget", "state": "OPEN", "body": "It adds one.",
        "url": format!("https://github.com/acme/widgets/pull/{number}"),
        "author": user(), "autoMergeRequest": null, "isDraft": false,
        "maintainerCanModify": false, "mergeable": "MERGEABLE", "additions": 1, "deletions": 0,
        "commits": { "totalCount": 1 }, "baseRefName": "main", "headRefName": HEAD,
        "headRepositoryOwner": { "id": "O_acme", "login": "acme" },
        "headRepository": { "id": "R_1", "name": "widgets", "nameWithOwner": "acme/widgets" },
        "isCrossRepository": false, "reviewRequests": { "nodes": [] },
        "reviews": reviews("first review", long),
        "assignees": { "nodes": [], "totalCount": 0 }, "labels": { "nodes": [], "totalCount": 0 },
        "milestone": null, "comments": comments("first comment", long), "reactionGroups": [],
        "createdAt": "2026-01-01T00:00:00Z",
        "statusCheckRollup": checks("build", long)
    })
}

fn fields(names: &[&str]) -> Value {
    json!({ "fields": names.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>() })
}

/// The pull request a document asks for, by whichever name its variable has.
fn asked(v: &Value) -> u64 {
    ["pr_number", "number"]
        .iter()
        .find_map(|k| v[k].as_u64())
        .unwrap_or(PULL)
}

fn graphql(document: &str, v: &Value) -> Answer {
    let repository = |r: Value| Answer::json(json!({ "data": { "repository": r } }));
    let node = |n: Value| Answer::json(json!({ "data": { "node": n } }));
    let is = |name: &str| document.contains(&format!("query {name}"));
    if is("PullRequest_fields2") {
        return Answer::json(json!({ "data": { "WorkflowRun": fields(&["event", "id"]) } }));
    }
    if is("PullRequest_fields") {
        return Answer::json(json!({ "data": {
            "PullRequest": fields(&["isInMergeQueue", "isMergeQueueEnabled", "reviewDecision"]),
            "StatusCheckRollupContextConnection": fields(&["nodes", "checkRunCount"])
        } }));
    }
    if is("PullRequestByNumber") {
        return repository(json!({ "pullRequest": pull(asked(v)) }));
    }
    if is("PullRequestForBranch") {
        return repository(json!({
            "pullRequests": { "nodes": [pull(PULL)] }, "defaultBranchRef": { "name": "main" }
        }));
    }
    if is("PullRequestForRun") {
        return repository(json!({ "pullRequests": { "nodes": [{
            "number": PULL,
            "headRepository": { "owner": { "login": "acme" }, "name": "widgets" }
        }] } }));
    }
    if is("PullRequestList") {
        return repository(json!({ "pullRequests": {
            "totalCount": 1, "nodes": [pull(PULL)], "pageInfo": page_info(false)
        } }));
    }
    if is("PullRequestProjectItems") {
        return repository(json!({ "pullRequest": { "projectItems": {
            "totalCount": 0, "nodes": [], "pageInfo": page_info(false)
        } } }));
    }
    if is("CommentsForPullRequest") {
        return node(json!({ "comments": comments("second comment", false) }));
    }
    if is("ReviewsForPullRequest") {
        return node(json!({ "reviews": reviews("second review", false) }));
    }
    if is("PullRequestStatusChecks") {
        // The first page unless the client passed the first page's cursor.
        let second = v["endCursor"].is_string();
        let more = v["id"] == LONG_PULL_NODE && !second;
        let name = if second { "test" } else { "build" };
        return node(json!({ "statusCheckRollup": checks(name, more) }));
    }
    // The relay's own question about a node: which repository is it in?
    if document.contains("databaseId") && document.contains("node(id:") {
        let id = match v["id"].as_str() {
            Some(PULL_NODE | LONG_PULL_NODE) => REPOSITORY_ID,
            Some(OTHER_PULL_NODE) => REPOSITORY_ID + 1,
            _ => return Answer::json(json!({ "data": { "node": null } })),
        };
        return Answer::json(json!({ "data": { "node": {
            "__typename": "PullRequest", "repository": { "databaseId": id }
        } } }));
    }
    Answer::json(json!({ "errors": [{ "message": "the stub does not know this document" }] }))
}

fn run() -> Value {
    json!({
        "id": RUN, "name": "CI", "display_title": "Add a widget", "head_branch": HEAD,
        "head_sha": "c0ffee", "run_number": 1, "run_attempt": 1, "event": "push",
        "status": "completed", "conclusion": "failure", "workflow_id": WORKFLOW,
        "url": "https://api.github.com/repos/acme/widgets/actions/runs/7001",
        "html_url": "https://github.com/acme/widgets/actions/runs/7001",
        "jobs_url": "https://api.github.com/repos/acme/widgets/actions/runs/7001/jobs",
        "check_suite_id": 1, "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:01:00Z", "run_started_at": "2026-01-01T00:00:00Z",
        "head_commit": { "message": "Add a widget" },
        "head_repository": { "name": "widgets", "owner": { "login": "acme" } }
    })
}

fn job() -> Value {
    json!({
        "id": JOB, "run_id": RUN, "name": "build", "status": "completed",
        "conclusion": "failure", "started_at": "2026-01-01T00:00:00Z",
        "completed_at": "2026-01-01T00:01:00Z",
        "url": "https://api.github.com/repos/acme/widgets/actions/jobs/9001",
        "html_url": "https://github.com/acme/widgets/actions/runs/7001/job/9001",
        "run_url": "https://api.github.com/repos/acme/widgets/actions/runs/7001",
        "steps": [{ "name": "compile", "number": 1, "status": "completed",
                    "conclusion": "failure", "started_at": "2026-01-01T00:00:00Z",
                    "completed_at": "2026-01-01T00:01:00Z" }]
    })
}

/// A run's log archive, holding `entries`. Stored, not compressed.
pub fn zip(entries: &[(&str, &str)]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |crc, b| {
            (0..8).fold(crc ^ u32::from(*b), |c, _| {
                (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
            })
        })
    }
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, text) in entries {
        let offset = out.len() as u32;
        // From "version needed" to "extra length", which both records share.
        let mut shared = Vec::new();
        for v in [20u16, 0, 0, 0, 0x5C21] {
            shared.extend(v.to_le_bytes());
        }
        for v in [crc32(text.as_bytes()), text.len() as u32, text.len() as u32] {
            shared.extend(v.to_le_bytes());
        }
        shared.extend((name.len() as u16).to_le_bytes());
        shared.extend(0u16.to_le_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&shared);
        out.extend(name.as_bytes());
        out.extend(text.as_bytes());
        directory.extend(b"PK\x01\x02");
        directory.extend(20u16.to_le_bytes());
        directory.extend(&shared);
        directory.extend([0u8; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]);
    for _ in 0..2 {
        out.extend((entries.len() as u16).to_le_bytes());
    }
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// GitHub's answer to one of the requests `gh` makes for `acme/widgets`.
pub fn github(seen: &Seen) -> Answer {
    match seen.host() {
        RUN_LOG_HOST => {
            let archive = zip(&[("0_build.txt", JOB_LOG), ("build/1_compile.txt", JOB_LOG)]);
            return Answer::bytes("application/zip", archive);
        }
        JOB_LOG_HOST => return Answer::bytes("text/plain", JOB_LOG.into()),
        _ => {}
    }
    if seen.path() == "/graphql" {
        return match seen.graphql() {
            Some((document, variables)) => graphql(&document, &variables),
            None => Answer::status(400),
        };
    }
    let Some(rest) = seen
        .path()
        .strip_prefix("/repos/acme/widgets/")
        .or_else(|| seen.path().strip_prefix("/repositories/1001/"))
    else {
        return Answer::status(404);
    };
    if rest.ends_with("/logs") {
        return if rest.starts_with("actions/jobs/") {
            Answer::redirect(
                302,
                &format!("https://{JOB_LOG_HOST}/logs/job.txt?sig=x%2By"),
            )
        } else {
            Answer::redirect(
                302,
                &format!("https://{RUN_LOG_HOST}/rest/runs/a/logs?sig=x"),
            )
        };
    }
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["pulls", _] if seen.header("accept").iter().any(|a| a.contains("diff")) => Answer::bytes(
            "application/vnd.github.v3.diff; charset=utf-8",
            b"diff --git a/widget b/widget\n--- a/widget\n+++ b/widget\n@@ -0,0 +1 @@\n+one\n"
                .to_vec(),
        ),
        ["pulls"] => Answer::json(json!([{ "number": PULL, "title": "Add a widget" }])),
        ["pulls", _] => Answer::json(json!({ "number": PULL, "title": "Add a widget" })),
        ["pulls", _, _] | ["issues", _, _] => Answer::json(json!([{ "id": 1, "body": "hello" }])),
        ["commits", _, "check-runs"] => {
            Answer::json(json!({ "total_count": 1, "check_runs": [{ "name": "build" }] }))
        }
        ["commits", _, "status"] => Answer::json(json!({ "state": "success", "statuses": [] })),
        ["actions", "runs"] | ["actions", "workflows", _, "runs"] => {
            Answer::json(json!({ "total_count": 1, "workflow_runs": [run()] }))
        }
        ["actions", "workflows"] => Answer::json(json!({ "total_count": 1, "workflows": [
            { "id": WORKFLOW, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active" }
        ] })),
        ["actions", "workflows", _] => Answer::json(json!({
            "id": WORKFLOW, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active"
        })),
        ["actions", "runs", _] | ["actions", "runs", _, "attempts", _] => Answer::json(run()),
        ["actions", "runs", .., "jobs"] => {
            let mut a = Answer::json(json!({ "total_count": 1, "jobs": [job()] }));
            // GitHub's next page names the repository by number.
            if !seen.target.contains("page=2") {
                a.headers.push((
                    "link".into(),
                    format!(
                        "<https://{API}/repositories/{REPOSITORY_ID}/{rest}?per_page=100&page=2>; rel=\"next\""
                    ),
                ));
            } else {
                a.body = json!({ "total_count": 1, "jobs": [] }).to_string().into();
            }
            a
        }
        ["actions", "runs", _, "artifacts"] => {
            Answer::json(json!({ "total_count": 0, "artifacts": [] }))
        }
        ["actions", "jobs", _] => Answer::json(job()),
        ["check-runs", _, "annotations"] => Answer::json(json!([{
            "path": ".github", "start_line": 1, "end_line": 1,
            "annotation_level": "failure", "message": "exit code 1", "title": ""
        }])),
        _ => Answer::status(404),
    }
}

/// Commands that ask for fields with `--json`, which the relay refuses,
/// whether each runs inside a clone, and the commands its refusal must name.
pub const REFUSED: &[(&str, bool, &[&str])] = &[
    (
        "pr view 7 --json title,state,mergeable",
        false,
        &["gh api repos/acme/widgets/pulls/7"],
    ),
    (
        "pr view 7 --json reviews,comments,files,commits,statusCheckRollup",
        false,
        &[
            "gh api repos/acme/widgets/pulls/7",
            "gh api --paginate repos/acme/widgets/pulls/7/reviews",
            "gh api --paginate repos/acme/widgets/issues/7/comments",
            "gh api --paginate repos/acme/widgets/pulls/7/files",
            "gh api --paginate repos/acme/widgets/pulls/7/commits",
            "gh pr checks 7 -R acme/widgets",
        ],
    ),
    (
        "pr view 7 --json latestReviews",
        false,
        &[
            "gh api repos/acme/widgets/pulls/7",
            "gh api --paginate repos/acme/widgets/pulls/7/reviews",
        ],
    ),
    (
        "pr view 7 --json statusCheckRollup",
        false,
        &[
            "gh api repos/acme/widgets/pulls/7",
            "gh pr checks 7 -R acme/widgets",
        ],
    ),
    (
        "pr view --json title",
        true,
        &["gh api 'repos/acme/widgets/pulls?state=all&head=acme:feature'"],
    ),
    (
        "pr view fix/a#b --json title",
        false,
        &["gh api 'repos/acme/widgets/pulls?state=all&head=acme:fix%2Fa%23b'"],
    ),
    (
        "pr list --json number,title",
        false,
        &["gh api 'repos/acme/widgets/pulls?state=open&per_page=30'"],
    ),
    (
        "pr list --state all --limit 5 --json number",
        false,
        &["gh api 'repos/acme/widgets/pulls?state=all&per_page=5'"],
    ),
    (
        "pr list --state closed --json number",
        false,
        &["gh api 'repos/acme/widgets/pulls?state=closed&per_page=30'"],
    ),
    (
        "pr list --state merged --base main --head fix/x --limit 500 --json number",
        false,
        &[
            "gh api --paginate 'repos/acme/widgets/pulls?state=closed&per_page=100&base=main&head=acme:fix%2Fx'",
        ],
    ),
];

/// The commands a refusal names: each is on a line of its own.
pub fn named_commands(message: &str) -> Vec<&str> {
    message
        .lines()
        .filter_map(|l| l.strip_prefix("  "))
        .collect()
}
