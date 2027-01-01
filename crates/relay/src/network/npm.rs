//! The npm profile: what `npm ci`, `npm install` and `npm audit` of `npm`
//! 11.21 ask the public registry (kernel note §4.7.6).
//!
//! Default deny, and read-only. The profile serves one host,
//! [`REGISTRY_HOST`], and three requests:
//!
//! - `GET /{package}`: a package document, with one of the two `accept`
//!   values npm sends ([`DOCUMENT_ACCEPTS`]);
//! - `GET /{package}/-/{file}.tgz`: a tarball;
//! - `POST /-/npm/v1/security/advisories/bulk`: the audit, whose compressed
//!   body lists the project's dependencies, and which only reads.
//!
//! Publishing, unpublishing, dist-tags, login, tokens, owners, search and
//! everything else are refused. No query string passes: npm adds
//! `?write=true` to the read it makes before a write.
//!
//! - **No credential.** The registry is public and the profile holds none. An
//!   `authorization` header, which a token in a project's `.npmrc` would add,
//!   is dropped, the drop is logged, and the request passes without it.
//! - **Headers** are an allowlist ([`NPM_HEADERS`]); every other one is
//!   dropped.
//! - **No redirect** is followed. The answer 304 is not one: npm gets it when
//!   it asks whether its cached document is still current.
//! - The relay does not check a tarball's integrity: npm does.

use super::{NetworkConfig, Refused, Tls, receive_body, record_forward, refuse};
use crate::http::RequestHead;
use crate::log::{AccessRecord, Outcome};
use crate::upstream::{self, Opened, Upstream};
use std::io::{BufReader, Write};
use std::time::Instant;
use zeroize::Zeroizing;

/// The one host of the npm profile.
pub const REGISTRY_HOST: &str = "registry.npmjs.org";

/// Largest audit request, compressed.
pub const MAX_AUDIT_BODY: usize = 4 * 1024 * 1024;

/// The `accept` values npm asks for a package document with: the short form
/// an install needs, and the full one.
pub const DOCUMENT_ACCEPTS: &[&str] = &[
    "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*",
    "application/json",
];

/// The request headers forwarded to the registry. Every other header is
/// dropped.
pub const NPM_HEADERS: &[&str] = &[
    "accept",
    "accept-encoding",
    "content-encoding",
    "content-type",
    "if-modified-since",
    "if-none-match",
    "user-agent",
];

/// Longest package name, or scope, accepted: npm's own limit for a name.
const MAX_NAME: usize = 214;

/// Longest tarball file name accepted.
const MAX_FILE: usize = 512;

/// The npm profile: where the registry is. It has no credential.
#[derive(Clone, Debug)]
pub struct NpmProfile {
    /// [`REGISTRY_HOST`], over verified TLS.
    pub registry: Upstream,
}

impl NpmProfile {
    /// The real registry, verified against the `webpki-roots` store.
    pub fn public() -> Result<Self, rustls::Error> {
        Ok(NpmProfile {
            registry: Upstream::public_host(REGISTRY_HOST)?,
        })
    }
}

/// What a request to the registry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NpmRoute {
    Document,
    Tarball,
    Audit,
}

impl NpmRoute {
    const ALL: &[NpmRoute] = &[NpmRoute::Document, NpmRoute::Tarball, NpmRoute::Audit];

    fn label(self) -> &'static str {
        match self {
            NpmRoute::Document => "npm:document",
            NpmRoute::Tarball => "npm:tarball",
            NpmRoute::Audit => "npm:audit",
        }
    }
}

/// The log's name for every route, for the test that each was recorded.
pub fn profile_labels() -> Vec<&'static str> {
    NpmRoute::ALL.iter().map(|r| r.label()).collect()
}

/// The characters npm leaves as they are in a package's address.
fn plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-_.~!'()*".contains(&b)
}

/// A scope, or a package's name within one. Not `-`, which the registry's
/// own routes begin with.
fn part_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_NAME && s != "-" && !s.starts_with('.') && s.bytes().all(plain)
}

/// A package's name without a scope. A leading `_` is the registry
/// database's own, and no package may have it.
fn unscoped_ok(s: &str) -> bool {
    part_ok(s) && !s.starts_with('_')
}

/// A package as the address of its document names it: `name`, or
/// `@scope%2fname`.
fn document_ok(s: &str) -> bool {
    match s.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once("%2f")
            .is_some_and(|(scope, name)| part_ok(scope) && part_ok(name)),
        None => unscoped_ok(s),
    }
}

/// A package as the address of its tarballs names it: `name`, or
/// `@scope/name`.
fn tarball_package_ok(s: &str) -> bool {
    match s.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| part_ok(scope) && part_ok(name)),
        None => unscoped_ok(s),
    }
}

fn file_ok(s: &str) -> bool {
    s.len() <= MAX_FILE
        && !s.starts_with('.')
        && s.strip_suffix(".tgz").is_some_and(|n| !n.is_empty())
        && s.bytes().all(|b| plain(b) || b == b'+')
}

/// Classify an origin-form request to the registry, or `None` if the grammar
/// does not list it.
fn classify(method: &str, target: &str) -> Option<NpmRoute> {
    if method == "POST" {
        return (target == "/-/npm/v1/security/advisories/bulk").then_some(NpmRoute::Audit);
    }
    let path = target.strip_prefix('/').filter(|_| method == "GET")?;
    if document_ok(path) {
        return Some(NpmRoute::Document);
    }
    let (package, file) = path.split_once("/-/")?;
    (tarball_package_ok(package) && file_ok(file)).then_some(NpmRoute::Tarball)
}

/// Whether the headers that say what a request is are the ones npm sends.
fn check_headers(route: NpmRoute, head: &RequestHead) -> Result<(), Refused> {
    let only = |name: &str| {
        let mut values = head.all(name);
        match (values.next(), values.next()) {
            (Some(v), None) => Some(v.to_string()),
            _ => None,
        }
    };
    match route {
        NpmRoute::Document => only("accept")
            .filter(|v| DOCUMENT_ACCEPTS.contains(&v.as_str()))
            .map(|_| ())
            .ok_or(Refused::With(403, Outcome::HeaderNotAllowed)),
        NpmRoute::Tarball => Ok(()),
        NpmRoute::Audit => {
            let json = only("content-type").is_some_and(|v| v == "application/json");
            let gzip = only("content-encoding").is_some_and(|v| v == "gzip");
            if json && gzip {
                Ok(())
            } else {
                Err(Refused::With(400, Outcome::BadRequest))
            }
        }
    }
}

/// The upstream request head: the client's listed headers and the relay's
/// own framing. No credential.
fn request_head(head: &RequestHead, body_len: usize) -> Zeroizing<Vec<u8>> {
    let mut out = format!(
        "{} {} HTTP/1.1\r\nhost: {REGISTRY_HOST}\r\n",
        head.method, head.target
    );
    for (n, v) in &head.headers {
        if NPM_HEADERS.contains(&n.as_str()) {
            out.push_str(&format!("{n}: {v}\r\n"));
        }
    }
    if head.method == "POST" {
        out.push_str(&format!("content-length: {body_len}\r\n"));
    }
    out.push_str("connection: close\r\n\r\n");
    Zeroizing::new(out.into_bytes())
}

/// Check a request against the grammar and send it.
fn open(
    reader: &mut BufReader<&mut Tls>,
    config: &NetworkConfig,
    npm: &NpmProfile,
    head: &RequestHead,
    rec: &mut AccessRecord,
    deadline: Instant,
) -> Result<Opened, Refused> {
    let route =
        classify(&head.method, &head.target).ok_or(Refused::With(403, Outcome::NotAllowlisted))?;
    rec.path = route.label();
    check_headers(route, head)?;
    let max = match route {
        NpmRoute::Audit => MAX_AUDIT_BODY,
        NpmRoute::Document | NpmRoute::Tarball => 0,
    };
    let body = receive_body(reader, head, max, rec)?;
    let request = request_head(head, body.len());
    let opened = upstream::open_response(request, &body, &npm.registry, &config.limits, deadline)
        .map_err(Refused::Upstream)?;
    let asked_if_current = ["if-none-match", "if-modified-since"]
        .iter()
        .any(|n| head.all(n).next().is_some());
    match opened.redirect_refused() {
        Some(refused) if !(opened.status == 304 && asked_if_current) => {
            Err(Refused::Upstream(refused))
        }
        _ => Ok(opened),
    }
}

/// Serve the one request inside a tunnel to the registry.
pub(super) fn serve(
    mut reader: BufReader<&mut Tls>,
    config: &NetworkConfig,
    npm: &NpmProfile,
    head: &RequestHead,
    rec: &mut AccessRecord,
    started: Instant,
) {
    rec.authorization_dropped = head.all("authorization").next().is_some();
    let deadline = started + config.limits.request_deadline;
    let answer = open(&mut reader, config, npm, head, rec, deadline);
    let tls = reader.into_inner();
    let refusal = match answer {
        Ok(opened) => {
            let fwd = upstream::stream_response(tls, opened, &config.limits, deadline);
            record_forward(rec, fwd)
        }
        Err(Refused::With(status, outcome)) => Some((status, outcome)),
        Err(Refused::Unlisted(_)) => Some((403, Outcome::NotAllowlisted)),
        Err(Refused::Upstream(fwd)) => record_forward(rec, fwd),
        Err(Refused::ClientGone) => {
            rec.outcome = Outcome::ClientError;
            None
        }
    };
    if let Some((status, outcome)) = refusal {
        refusal_to_npm(tls, rec, status, outcome);
    }
}

/// Send a refusal in the registry's shape, whose `error` npm prints.
fn refusal_to_npm(w: &mut dyn Write, rec: &mut AccessRecord, status: u16, outcome: Outcome) {
    let error = format!("mitzo-relay refused the request: {}", outcome.code());
    let body = serde_json::json!({ "error": error }).to_string();
    refuse(w, rec, status, outcome, "application/json", &body, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_requests_npm_makes_are_recognised() {
        for (method, target, route) in [
            ("GET", "/plain", NpmRoute::Document),
            ("GET", "/lodash.merge", NpmRoute::Document),
            ("GET", "/JSONStream", NpmRoute::Document),
            ("GET", "/@acme%2fscoped", NpmRoute::Document),
            ("GET", "/plain/-/plain-1.0.0.tgz", NpmRoute::Tarball),
            (
                "GET",
                "/@acme/scoped/-/scoped-2.0.0-rc.1.tgz",
                NpmRoute::Tarball,
            ),
            (
                "POST",
                "/-/npm/v1/security/advisories/bulk",
                NpmRoute::Audit,
            ),
        ] {
            assert_eq!(classify(method, target), Some(route), "{method} {target}");
        }
    }

    #[test]
    fn everything_else_is_refused() {
        for (method, target) in [
            // Writes, and the read npm makes before one.
            ("PUT", "/plain"),
            ("DELETE", "/plain"),
            ("DELETE", "/plain/-/plain-1.0.0.tgz"),
            ("GET", "/plain?write=true"),
            ("PUT", "/-/package/plain/dist-tags/latest"),
            ("DELETE", "/-/package/plain/dist-tags/latest"),
            ("PUT", "/-/user/org.couchdb.user:someone"),
            ("POST", "/-/v1/login"),
            ("POST", "/plain"),
            // Accounts, access, search and the other routes of the registry.
            ("GET", "/-/whoami"),
            ("GET", "/-/npm/v1/tokens"),
            ("GET", "/-/npm/v1/user"),
            ("GET", "/-/npm/v1/keys"),
            ("GET", "/-/package/plain/dist-tags"),
            ("GET", "/-/package/plain/access"),
            ("GET", "/-/v1/search?text=x"),
            ("GET", "/-/all"),
            ("GET", "/-/ping"),
            ("GET", "/-"),
            ("GET", "/"),
            ("GET", "/_session"),
            ("GET", "/_all_docs"),
            ("POST", "/-/npm/v1/security/audits/quick"),
            ("POST", "/-/npm/v1/security/advisories/bulk?x=1"),
            ("GET", "/-/npm/v1/security/advisories/bulk"),
            // Addresses npm does not write.
            ("HEAD", "/plain"),
            ("GET", "/plain/1.0.0"),
            ("GET", "/plain/latest"),
            ("GET", "/@acme/scoped"),
            ("GET", "/@acme%2Fscoped"),
            ("GET", "/@acme"),
            ("GET", "/@acme%2f"),
            ("GET", "/@%2fscoped"),
            ("GET", "/@acme%2fa%2fb"),
            ("GET", "/pl%61in"),
            ("GET", "/.."),
            ("GET", "/plain/"),
            ("GET", "/plain/-/"),
            ("GET", "/plain/-/.tgz"),
            ("GET", "/plain/-/plain-1.0.0.zip"),
            ("GET", "/plain/-/plain-1.0.0.tgz?x=1"),
            ("GET", "/plain/-/../plain-1.0.0.tgz"),
            ("GET", "/plain/-/a/plain-1.0.0.tgz"),
            ("GET", "/../plain/-/plain-1.0.0.tgz"),
            ("GET", "/@acme/a/b/-/b-1.0.0.tgz"),
            ("GET", "/@acme%2fscoped/-/scoped-2.0.0.tgz"),
            ("GET", "/-/-/x.tgz"),
            ("GET", "plain"),
        ] {
            assert_eq!(classify(method, target), None, "{method} {target}");
        }
        assert!(classify("GET", &format!("/{}", "a".repeat(MAX_NAME))).is_some());
        assert!(classify("GET", &format!("/{}", "a".repeat(MAX_NAME + 1))).is_none());
        let file = |n: usize| format!("/plain/-/{}.tgz", "a".repeat(n));
        assert!(classify("GET", &file(MAX_FILE - 4)).is_some());
        assert!(classify("GET", &file(MAX_FILE - 3)).is_none());
    }
}
