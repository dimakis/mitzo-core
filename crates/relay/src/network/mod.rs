//! # The network relay: one door for `git`, `gh` and `npm` (kernel note §4.7)
//!
//! A session's only network besides the model relay is one HTTPS proxy
//! port on loopback, served by this module. The session's clients use it
//! with their addresses untouched (`HTTPS_PROXY`), and trust a per-session
//! authority ([`SessionCa`]) given only through process configuration.
//!
//! ## Policy, as built
//!
//! - **Proxy authentication.** Every `CONNECT` must carry the session's
//!   stand-in as the password of `proxy-authorization: Basic`, compared in
//!   constant time; otherwise 407. The stand-in is defence in depth on top
//!   of the sandbox rule that only this session reaches this port.
//! - **One door, by host.** `CONNECT` is the only method. Its target must be
//!   on port 443 of a host one of the session's profiles serves
//!   ([`NetworkConfig::serves`]); any other gets 403 `host_not_allowed`, and
//!   no connection is made. The relay is not a general proxy.
//! - **TLS ends in the relay**, with a leaf made by the session authority
//!   for that host. Only HTTP/1.1 is offered. The name the client sent in
//!   the TLS handshake (SNI) and the request's `host` header must both
//!   equal the `CONNECT` target, or the request is refused with 421
//!   `host_mismatch`.
//! - **A request grammar for each profile, default deny.** For `github.com`
//!   that is git's smart HTTP ([`github`]): a fetch's reference
//!   advertisement and `git-upload-pack`, for repositories the session's
//!   grant names (case-insensitive), and nothing else. A push is recognised
//!   and refused with `writes_not_enabled`: version 1 forwards no effect
//!   until the relay's rows for held effects exist (r20 gap N1). git shows
//!   the refusal as a remote error.
//! - **The GitHub API is the reads `gh` 2.104 makes** ([`github_api`]):
//!   listed REST paths with `GET`, and listed GraphQL documents, each known
//!   by the SHA-256 of its text and checked against the types of its
//!   variables. An unlisted document is refused, never parsed. Every read
//!   but the one of GitHub's own schema names a repository the grant holds,
//!   by name or by number; one that names a pull request by node ID is sent
//!   only after the relay has asked GitHub which repository it is in.
//! - **The npm registry is the reads `npm` 11.21 makes** ([`npm`]): package
//!   documents, tarballs and the audit, on `registry.npmjs.org` only. It is
//!   public, so the profile holds no credential; one the session sends is
//!   dropped, and the access log says so.
//! - **Redirects are followed by the relay** ([`redirect`]), for run
//!   and job logs only: as a `GET` without the credential, at most three
//!   hops, to listed hosts. Every other upstream 3xx is replaced with 502.
//! - **Headers are an allowlist** ([`github::GIT_HEADERS`]); for git the relay
//!   consumes the framing, authentication, cookie, forwarding and
//!   hop-by-hop headers and refuses every other header with 403. The API
//!   gets [`github_api::API_HEADERS`] and the registry
//!   [`npm::NPM_HEADERS`]; `gh` and `npm` send others, which are dropped.
//! - **The credential stays in the relay.** The GitHub profile's credential
//!   ([`crate::CredentialKind::GithubAppToken`]) is sent upstream as git
//!   expects it, `authorization: Basic` with user `x-access-token`, or to
//!   the API as `authorization: Bearer`, and is never shown to the session.
//!   Its declared expiry is checked before every forward.
//! - **One request for each tunnel**, answered with `connection: close`; a
//!   client reconnects for the next one. A connection is closed as the model
//!   relay closes one: what the client still sends is read for at most one
//!   second, so a refusal sent before the request was read is not lost.
//! - **Reads do not ask the host** and spend no model budget (r20 gap N5).
//!   Each is written to the access log, without query or body.
//!
//! Not built yet: re-enrolling the credential, and held effects (r20 gaps N1
//! to N10).

pub mod ca;
pub mod github;
pub mod github_api;
pub mod npm;
pub mod redirect;

pub use ca::{CaError, SessionCa};
pub use npm::NpmProfile;

use crate::credential::{Clock, Credential, CredentialKind, SystemClock};
use crate::http::{self, DeadlineReader, ReadError};
use crate::log::{AccessLog, AccessRecord, Outcome, method_label};
use crate::policy;
use crate::server::{BusyClosers, Limits, close_gracefully};
use crate::standin::StandIn;
use crate::upstream::{self, Upstream};
use base64::Engine;
use github_api::{API_HOST, Target};
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};
use zeroize::Zeroizing;

/// Where git's requests go.
const GIT_HOST: &str = "github.com";

/// What the relay calls itself to GitHub's API, which requires a name.
const USER_AGENT: &str = "mitzo-relay";

/// How long a session authority is valid by default.
pub const DEFAULT_CA_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);

/// A repository the session's grant names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantedRepository {
    /// Compared case-insensitively, as GitHub does.
    pub owner: String,
    /// Compared case-insensitively.
    pub name: String,
    /// GitHub's number for it, which a rename does not change. The API's
    /// next-page links and the relay's own node lookups name it this way.
    pub id: u64,
}

impl GrantedRepository {
    pub fn new(owner: &str, name: &str, id: u64) -> Self {
        GrantedRepository {
            owner: owner.to_string(),
            name: name.to_string(),
            id,
        }
    }

    fn is_named(&self, owner: &str, name: &str) -> bool {
        self.owner.eq_ignore_ascii_case(owner) && self.name.eq_ignore_ascii_case(name)
    }
}

/// The GitHub profile: the repositories the session's grant names, the
/// credential, and where GitHub is.
pub struct GithubProfile {
    pub repositories: Vec<GrantedRepository>,
    /// A [`CredentialKind::GithubAppToken`].
    pub credential: Credential,
    /// `github.com`, over verified TLS.
    pub git: Upstream,
    /// `api.github.com`, over verified TLS.
    pub api: Upstream,
    /// The hosts the relay follows a redirect to, each over verified TLS.
    /// Only hosts of [`redirect::redirect_hosts`] are accepted.
    pub redirects: Vec<Upstream>,
}

impl GithubProfile {
    /// The real GitHub, verified against the `webpki-roots` store.
    pub fn public(
        repositories: Vec<GrantedRepository>,
        credential: Credential,
    ) -> Result<Self, rustls::Error> {
        let git = Upstream::public_host(GIT_HOST)?;
        Ok(GithubProfile {
            repositories,
            credential,
            api: git.sibling(API_HOST)?,
            redirects: redirect::redirect_hosts()
                .map(|h| git.sibling(&h))
                .collect::<Result<_, _>>()?,
            git,
        })
    }
}

impl std::fmt::Debug for GithubProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubProfile")
            .field("repositories", &self.repositories)
            .field("credential", &self.credential)
            .field("git", &self.git)
            .field("api", &self.api)
            .field("redirects", &self.redirects.len())
            .finish()
    }
}

/// Everything one session's network relay needs.
pub struct NetworkConfig {
    /// Session label for the access log: `[A-Za-z0-9._-]{1,64}`.
    pub name: String,
    pub stand_in: StandIn,
    /// Git and GitHub's API, if the session has them.
    pub github: Option<GithubProfile>,
    /// The npm registry, if the session has it.
    pub npm: Option<NpmProfile>,
    pub limits: Limits,
    pub clock: Arc<dyn Clock>,
    pub ca_lifetime: Duration,
}

impl std::fmt::Debug for NetworkConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkConfig")
            .field("name", &self.name)
            .field("stand_in", &self.stand_in)
            .field("github", &self.github)
            .field("npm", &self.npm)
            .field("limits", &self.limits)
            .field("ca_lifetime", &self.ca_lifetime)
            .finish_non_exhaustive()
    }
}

impl NetworkConfig {
    /// A configuration with the network defaults: a response may be as
    /// large as a clone, 2 GiB. It needs at least one profile.
    pub fn new(
        name: &str,
        stand_in: StandIn,
        github: Option<GithubProfile>,
        npm: Option<NpmProfile>,
    ) -> Self {
        NetworkConfig {
            name: name.to_string(),
            stand_in,
            github,
            npm,
            limits: Limits {
                max_response_bytes: 2 * 1024 * 1024 * 1024,
                ..Limits::default()
            },
            clock: Arc::new(SystemClock),
            ca_lifetime: DEFAULT_CA_LIFETIME,
        }
    }

    /// Whether a `CONNECT` to `host` is accepted: whether one of the
    /// session's profiles serves it. The hosts a redirect leads to are not
    /// among them: the relay follows it itself.
    pub fn serves(&self, host: &str) -> bool {
        match host {
            GIT_HOST | API_HOST => self.github.is_some(),
            npm::REGISTRY_HOST => self.npm.is_some(),
            _ => false,
        }
    }

    /// The domains the session authority may vouch for.
    fn authority_domains(&self) -> Vec<&'static str> {
        let github = self.github.as_ref().map(|_| GIT_HOST);
        let npm = self.npm.as_ref().map(|_| npm::REGISTRY_HOST);
        github.into_iter().chain(npm).collect()
    }
}

fn invalid(code: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, code)
}

/// Whether `u` stands for `host` itself.
fn is_host(u: &Upstream, host: &str) -> bool {
    u.host() == host && u.port() == 443 && u.prefix().is_empty()
}

/// Refuse a GitHub profile the relay cannot serve.
fn check_github(g: &GithubProfile, now: SystemTime) -> io::Result<()> {
    if g.credential.kind() != CredentialKind::GithubAppToken {
        return Err(invalid("credential_kind_not_supported"));
    }
    if g.credential.is_expired(now) {
        return Err(invalid("credential_expired"));
    }
    let repo_ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    if g.repositories.is_empty()
        || !g
            .repositories
            .iter()
            .all(|r| repo_ok(&r.owner) && repo_ok(&r.name) && r.id != 0)
    {
        return Err(invalid("repositories_invalid"));
    }
    if !is_host(&g.git, GIT_HOST) || !is_host(&g.api, API_HOST) {
        return Err(invalid("upstream_not_github"));
    }
    let listed: Vec<String> = redirect::redirect_hosts().collect();
    if !g
        .redirects
        .iter()
        .all(|u| listed.iter().any(|h| is_host(u, h)))
    {
        return Err(invalid("redirect_host_not_listed"));
    }
    Ok(())
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

struct Shared {
    config: NetworkConfig,
    ca: SessionCa,
    log: Arc<dyn AccessLog>,
    active: AtomicUsize,
    busy_closers: BusyClosers,
    stop: AtomicBool,
}

/// A bound network relay that is not yet serving.
pub struct NetworkRelay {
    listener: TcpListener,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for NetworkRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkRelay")
            .field("listener", &self.listener)
            .finish_non_exhaustive()
    }
}

impl NetworkRelay {
    /// Bind on `127.0.0.1` and an ephemeral port, and make the session
    /// authority. Refuses an invalid name, a configuration with no profile, a
    /// credential that is not a GitHub App token or has expired, an empty or
    /// malformed repository list, an upstream that is not the host it stands
    /// for, and a redirect host that is not listed.
    pub fn bind(config: NetworkConfig, log: Arc<dyn AccessLog>) -> io::Result<NetworkRelay> {
        if !name_ok(&config.name) {
            return Err(invalid("relay_name_invalid"));
        }
        if config.github.is_none() && config.npm.is_none() {
            return Err(invalid("no_network_profile"));
        }
        if let Some(github) = &config.github {
            check_github(github, config.clock.now())?;
        }
        if let Some(npm) = &config.npm
            && !is_host(&npm.registry, npm::REGISTRY_HOST)
        {
            return Err(invalid("upstream_not_npm"));
        }
        if config.limits.max_connections == 0 {
            return Err(invalid("max_connections_zero"));
        }
        let ca = SessionCa::generate(&config.authority_domains(), config.ca_lifetime)
            .map_err(|e| invalid(e.code()))?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        Ok(NetworkRelay {
            listener,
            shared: Arc::new(Shared {
                config,
                ca,
                log,
                active: AtomicUsize::new(0),
                busy_closers: BusyClosers::default(),
                stop: AtomicBool::new(false),
            }),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// The session authority's certificate, for the session to trust.
    pub fn ca_certificate_pem(&self) -> &str {
        self.shared.ca.certificate_pem()
    }

    /// Serve on a background thread.
    pub fn spawn(self) -> io::Result<NetworkHandle> {
        let addr = self.local_addr()?;
        let shared = self.shared.clone();
        let thread = std::thread::Builder::new()
            .name("mitzo-relay-net-accept".into())
            .spawn(move || self.serve())?;
        Ok(NetworkHandle {
            addr,
            shared,
            thread: Some(thread),
        })
    }

    fn serve(self) {
        for conn in self.listener.incoming() {
            if self.shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut sock) = conn else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            let shared = self.shared.clone();
            let prior = shared.active.fetch_add(1, Ordering::SeqCst);
            let guard = Active(shared.clone());
            if prior >= shared.config.limits.max_connections {
                let mut rec = AccessRecord::new();
                let _ = sock.set_write_timeout(Some(Duration::from_secs(1)));
                plain(&mut sock, &mut rec, 503, Outcome::Busy, &[]);
                shared.log.record(&shared.config.name, &rec);
                drop(guard);
                shared.busy_closers.close(sock);
                continue;
            }
            let spawned = std::thread::Builder::new()
                .name("mitzo-relay-net-conn".into())
                .spawn(move || {
                    let _guard = guard;
                    let rec = handle(&mut sock, &shared);
                    shared.log.record(&shared.config.name, &rec);
                    close_gracefully(sock);
                });
            if spawned.is_err() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

struct Active(Arc<Shared>);

impl Drop for Active {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A serving network relay. Dropping it stops accepting connections.
pub struct NetworkHandle {
    addr: SocketAddr,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for NetworkHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkHandle")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl NetworkHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// The session authority's certificate, for the session to trust.
    pub fn ca_certificate_pem(&self) -> &str {
        self.shared.ca.certificate_pem()
    }

    /// The session authority's certificate in DER.
    pub fn ca_certificate_der(&self) -> rustls::pki_types::CertificateDer<'static> {
        self.shared.ca.certificate_der()
    }

    /// Stop accepting and wait for the accept loop to end.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for NetworkHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        413 => "Content Too Large",
        421 => "Misdirected Request",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

/// Send a refusal: a fixed message naming the outcome code, with
/// `connection: close`. `extra` adds header lines.
fn plain(w: &mut dyn Write, rec: &mut AccessRecord, status: u16, outcome: Outcome, extra: &[&str]) {
    let body = format!("mitzo-relay refused the request: {}\n", outcome.code());
    refuse(
        w,
        rec,
        status,
        outcome,
        "text/plain; charset=utf-8",
        &body,
        extra,
    );
}

/// Send a refusal in the shape of GitHub's API, whose `message` `gh` prints.
/// `hint` says what to do instead, if there is something.
fn api_refusal(
    w: &mut dyn Write,
    rec: &mut AccessRecord,
    status: u16,
    outcome: Outcome,
    hint: &str,
) {
    let message = format!("mitzo-relay refused the request: {}{hint}", outcome.code());
    let body = serde_json::json!({ "message": message }).to_string();
    let json = "application/json; charset=utf-8";
    refuse(w, rec, status, outcome, json, &body, &[]);
}

fn refuse(
    w: &mut dyn Write,
    rec: &mut AccessRecord,
    status: u16,
    outcome: Outcome,
    content_type: &str,
    body: &str,
    extra: &[&str],
) {
    let mut resp = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n",
        reason(status),
        body.len()
    );
    for h in extra {
        resp.push_str(h);
        resp.push_str("\r\n");
    }
    resp.push_str("\r\n");
    resp.push_str(body);
    rec.status = status;
    rec.outcome = outcome;
    if w.write_all(resp.as_bytes()).and_then(|_| w.flush()).is_ok() {
        rec.response_bytes = resp.len() as u64;
    }
}

fn read_error(w: &mut dyn Write, rec: &mut AccessRecord, e: ReadError, body: bool) {
    match e {
        ReadError::Malformed => plain(w, rec, 400, Outcome::BadRequest, &[]),
        ReadError::TooLarge if body => plain(w, rec, 413, Outcome::RequestTooLarge, &[]),
        ReadError::TooLarge => plain(w, rec, 400, Outcome::BadRequest, &[]),
        ReadError::Timeout => plain(w, rec, 408, Outcome::ClientTimeout, &[]),
        ReadError::Io => rec.outcome = Outcome::ClientError,
    }
}

/// Whether `proxy-authorization` carries the stand-in as a Basic password.
/// Exactly one such header is accepted; the user name is ignored.
fn proxy_authenticated(head: &http::RequestHead, stand_in: &StandIn) -> bool {
    let mut values = head.all("proxy-authorization");
    let (Some(v), None) = (values.next(), values.next()) else {
        return false;
    };
    let Some((scheme, b64)) = v.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return false;
    }
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
        return false;
    };
    let decoded = Zeroizing::new(decoded);
    match decoded.iter().position(|&b| b == b':') {
        Some(i) => stand_in.matches(&decoded[i + 1..]),
        None => false,
    }
}

/// The socket under the session's TLS: reads stop at a deadline, so a
/// client cannot hold a connection by trickling bytes.
struct DeadlineSock {
    sock: TcpStream,
    deadline: Instant,
}

impl Read for DeadlineSock {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.sock.set_read_timeout(Some(remaining))?;
        self.sock.read(buf)
    }
}

impl Write for DeadlineSock {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sock.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sock.flush()
    }
}

type Tls = rustls::StreamOwned<rustls::ServerConnection, DeadlineSock>;

/// Handle one proxy connection: authenticate the `CONNECT`, end TLS, and
/// serve one request.
fn handle(sock: &mut TcpStream, shared: &Shared) -> AccessRecord {
    let cfg = &shared.config;
    let limits = &cfg.limits;
    let started = Instant::now();
    let read_deadline = started + limits.request_read_timeout;
    let mut rec = AccessRecord::new();
    let _ = sock.set_nodelay(true);
    if sock
        .set_write_timeout(Some(limits.client_write_timeout))
        .is_err()
    {
        return rec;
    }
    let Ok(read_half) = sock.try_clone() else {
        return rec;
    };
    let mut reader = BufReader::new(DeadlineReader {
        sock: read_half,
        deadline: read_deadline,
    });
    let head = match http::read_head(&mut reader, limits.max_head_bytes, limits.max_headers) {
        Ok(h) => h,
        Err(e) => {
            read_error(sock, &mut rec, e, false);
            return rec;
        }
    };
    rec.method = method_label(&head.method);
    rec.request_bytes = head.bytes as u64;
    if head.method != "CONNECT" {
        // Not a general proxy: no absolute-form requests, no plain HTTP.
        plain(sock, &mut rec, 405, Outcome::NotAllowlisted, &[]);
        return rec;
    }
    if !proxy_authenticated(&head, &cfg.stand_in) {
        plain(
            sock,
            &mut rec,
            407,
            Outcome::ProxyAuthRequired,
            &["proxy-authenticate: Basic realm=\"mitzo-relay\""],
        );
        return rec;
    }
    let host = match head.target.rsplit_once(':') {
        Some((h, "443")) => h.to_ascii_lowercase(),
        _ => {
            plain(sock, &mut rec, 403, Outcome::HostNotAllowed, &[]);
            return rec;
        }
    };
    if !cfg.serves(&host) {
        plain(sock, &mut rec, 403, Outcome::HostNotAllowed, &[]);
        return rec;
    }
    // Nothing may follow the CONNECT head before the relay has answered it.
    if !reader.buffer().is_empty() {
        plain(sock, &mut rec, 400, Outcome::BadRequest, &[]);
        return rec;
    }
    drop(reader);
    if sock
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .and_then(|_| sock.flush())
        .is_err()
    {
        rec.outcome = Outcome::ClientError;
        return rec;
    }

    let tls_config = match shared.ca.server_config(&host) {
        Ok(c) => c,
        Err(_) => {
            rec.outcome = Outcome::TlsHandshake;
            return rec;
        }
    };
    let (Ok(conn), Ok(under)) = (rustls::ServerConnection::new(tls_config), sock.try_clone())
    else {
        rec.outcome = Outcome::TlsHandshake;
        return rec;
    };
    let mut tls: Tls = rustls::StreamOwned::new(
        conn,
        DeadlineSock {
            sock: under,
            deadline: read_deadline,
        },
    );
    while tls.conn.is_handshaking() {
        if tls.conn.complete_io(&mut tls.sock).is_err() {
            rec.outcome = Outcome::TlsHandshake;
            return rec;
        }
    }
    rec.path = "CONNECT";
    serve_tunnel(&mut tls, shared, &host, &mut rec, started);
    tls.conn.send_close_notify();
    let _ = tls.flush();
    rec
}

/// Serve the one request inside a tunnel to `host`.
fn serve_tunnel(
    tls: &mut Tls,
    shared: &Shared,
    host: &str,
    rec: &mut AccessRecord,
    started: Instant,
) {
    let cfg = &shared.config;
    let limits = &cfg.limits;
    // SNI must name the CONNECT target.
    if tls.conn.server_name() != Some(host) {
        plain(tls, rec, 421, Outcome::HostMismatch, &[]);
        return;
    }
    let mut reader = BufReader::new(&mut *tls);
    let head = match http::read_head(&mut reader, limits.max_head_bytes, limits.max_headers) {
        Ok(h) => h,
        Err(e) => {
            drop(reader);
            read_error(tls, rec, e, false);
            return;
        }
    };
    rec.method = method_label(&head.method);
    rec.request_bytes += head.bytes as u64;
    // The request's host must name the CONNECT target too.
    let mut hosts = head.all("host");
    let host_ok = match (hosts.next(), hosts.next()) {
        (Some(h), None) => {
            let h = h.to_ascii_lowercase();
            h == host || h == format!("{host}:443")
        }
        _ => false,
    };
    if !host_ok {
        drop(reader);
        plain(tls, rec, 421, Outcome::HostMismatch, &[]);
        return;
    }
    if policy::target_form(&head.target) == policy::TargetForm::NotOrigin {
        drop(reader);
        plain(tls, rec, 403, Outcome::NotOriginForm, &[]);
        return;
    }
    let github = match (host, &cfg.github, &cfg.npm) {
        (npm::REGISTRY_HOST, _, Some(npm)) => {
            npm::serve(reader, cfg, npm, &head, rec, started);
            return;
        }
        (GIT_HOST | API_HOST, Some(github), _) => github,
        // `CONNECT` has refused every host no profile serves.
        _ => {
            drop(reader);
            plain(tls, rec, 403, Outcome::HostNotAllowed, &[]);
            return;
        }
    };
    if host == API_HOST {
        let answer = serve_api(&mut reader, shared, github, &head, rec, started);
        drop(reader);
        match answer {
            Ok((opened, redirects)) => {
                // With no host to follow it to, a redirect is refused.
                let hosts: &[Upstream] = if redirects { &github.redirects } else { &[] };
                let deadline = started + limits.request_deadline;
                let fwd = redirect::follow(tls, opened, hosts, limits, deadline);
                api_forwarded(tls, rec, fwd);
            }
            Err(Refused::With(status, outcome)) => api_refusal(tls, rec, status, outcome, ""),
            Err(Refused::Unlisted(hint)) => {
                api_refusal(tls, rec, 403, Outcome::NotAllowlisted, &hint)
            }
            Err(Refused::Upstream(fwd)) => api_forwarded(tls, rec, fwd),
            Err(Refused::ClientGone) => rec.outcome = Outcome::ClientError,
        }
        return;
    }
    let Some(req) = github::classify(&head.method, &head.target) else {
        drop(reader);
        plain(tls, rec, 403, Outcome::NotAllowlisted, &[]);
        return;
    };
    rec.path = req.route.label();
    let mut repositories = github.repositories.iter();
    if !repositories.any(|r| r.is_named(&req.owner, &req.repo)) {
        drop(reader);
        plain(tls, rec, 403, Outcome::RepositoryNotGranted, &[]);
        return;
    }
    if req.route == github::GitRoute::Push {
        drop(reader);
        refuse_push(tls, rec, &head.method);
        return;
    }
    let unlisted = head.headers.iter().find(|(n, _)| {
        !policy::CONSUMED_HEADERS.contains(&n.as_str())
            && !github::GIT_HEADERS.contains(&n.as_str())
    });
    let bad_encoding = head
        .all("content-encoding")
        .any(|v| !v.eq_ignore_ascii_case("gzip"));
    if unlisted.is_some() {
        drop(reader);
        plain(tls, rec, 403, Outcome::HeaderNotAllowed, &[]);
        return;
    }
    if bad_encoding {
        drop(reader);
        plain(tls, rec, 400, Outcome::BadRequest, &[]);
        return;
    }
    let body = receive_body(&mut reader, &head, limits.max_request_body, rec);
    drop(reader);
    let body = match body {
        Ok(b) => b,
        Err(Refused::With(status, outcome)) => {
            plain(tls, rec, status, outcome, &[]);
            return;
        }
        Err(_) => {
            rec.outcome = Outcome::ClientError;
            return;
        }
    };
    let cred = &github.credential;
    if cred.is_expired(cfg.clock.now()) {
        plain(tls, rec, 503, Outcome::CredentialExpired, &[]);
        return;
    }
    let request_head = git_request_head(&head, &github.git, cred, body.len());
    let fwd = upstream::forward_head(tls, request_head, &body, &github.git, limits, started);
    if let Some((status, outcome)) = record_forward(rec, fwd) {
        plain(tls, rec, status, outcome, &[]);
    }
}

/// Record what was forwarded. If the client was sent nothing, gives the
/// refusal to send it.
fn record_forward(rec: &mut AccessRecord, fwd: upstream::Forwarded) -> Option<(u16, Outcome)> {
    rec.upstream_status = fwd.upstream_status;
    if fwd.response_bytes == 0 && fwd.outcome != Outcome::Forwarded {
        return Some((fwd.status_to_agent, fwd.outcome));
    }
    rec.status = fwd.status_to_agent;
    rec.outcome = fwd.outcome;
    rec.response_bytes = fwd.response_bytes;
    None
}

/// The log's name for a GraphQL request whose document is not listed.
const GRAPHQL: &str = "api:graphql";

/// Why a request is not forwarded.
enum Refused {
    /// Answer with this status and reason.
    With(u16, Outcome),
    /// An unlisted GraphQL document, and what the client can use instead.
    Unlisted(String),
    /// The upstream gave no usable answer.
    Upstream(upstream::Forwarded),
    /// There is no client left to answer.
    ClientGone,
}

impl From<ReadError> for Refused {
    /// For a body: its head has been read.
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Malformed => Refused::With(400, Outcome::BadRequest),
            ReadError::TooLarge => Refused::With(413, Outcome::RequestTooLarge),
            ReadError::Timeout => Refused::With(408, Outcome::ClientTimeout),
            ReadError::Io => Refused::ClientGone,
        }
    }
}

/// Read the one request's body, first telling a client that asked to go on.
fn receive_body(
    reader: &mut BufReader<&mut Tls>,
    head: &http::RequestHead,
    max: usize,
    rec: &mut AccessRecord,
) -> Result<Vec<u8>, Refused> {
    let framing = http::framing(head, max)?;
    let mut expects = head.all("expect");
    match (expects.next(), expects.next()) {
        (None, _) => {}
        (Some(v), None) if v.eq_ignore_ascii_case("100-continue") => {
            let go_on = reader.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            if go_on.is_err() {
                return Err(Refused::ClientGone);
            }
        }
        _ => return Err(Refused::With(400, Outcome::BadRequest)),
    }
    let body = http::read_body(reader, framing, max)?;
    rec.request_bytes += body.len() as u64;
    // One request for each tunnel: nothing may follow it.
    if !reader.buffer().is_empty() {
        return Err(Refused::With(400, Outcome::BadRequest));
    }
    Ok(body)
}

/// Check a request to the API against its grammar and the grant, and send
/// it. Gives the opened response, and whether to follow a redirect.
fn serve_api(
    reader: &mut BufReader<&mut Tls>,
    shared: &Shared,
    github: &GithubProfile,
    head: &http::RequestHead,
    rec: &mut AccessRecord,
    started: Instant,
) -> Result<(upstream::Opened, bool), Refused> {
    let refused = |outcome| match outcome {
        Outcome::BadRequest => Refused::With(400, outcome),
        _ => Refused::With(403, outcome),
    };
    let graphql = head.target == "/graphql" && head.method == "POST";
    // Dropped like any unlisted header, it would change what the body says.
    if head.all("content-encoding").next().is_some() {
        return Err(Refused::With(400, Outcome::BadRequest));
    }
    let (read, body) = if graphql {
        rec.path = GRAPHQL;
        if !github_api::json_body(head) {
            return Err(Refused::With(400, Outcome::BadRequest));
        }
        let body = receive_body(reader, head, github_api::MAX_API_BODY, rec)?;
        (
            github_api::classify_graphql(&body).map_err(|outcome| match outcome {
                Outcome::NotAllowlisted => Refused::Unlisted(github_api::use_instead(&body)),
                _ => refused(outcome),
            })?,
            body,
        )
    } else {
        let read = github_api::classify_rest(&head.method, &head.target).map_err(refused)?;
        // A read has no body.
        (read, receive_body(reader, head, 0, rec)?)
    };
    rec.path = read.label;
    if github.credential.is_expired(shared.config.clock.now()) {
        return Err(Refused::With(503, Outcome::CredentialExpired));
    }
    let mut repositories = github.repositories.iter();
    let granted = match read.target {
        Target::Schema => true,
        Target::Name(owner, name) => repositories.any(|r| r.is_named(&owner, &name)),
        Target::Number(id) => repositories.any(|r| r.id == id),
        Target::Node(node) => {
            let id = repository_of_node(shared, github, &node, started)?;
            repositories.any(|r| Some(r.id) == id)
        }
    };
    if !granted {
        return Err(refused(Outcome::RepositoryNotGranted));
    }
    let listed = head
        .headers
        .iter()
        .filter(|(n, _)| github_api::API_HEADERS.contains(&n.as_str()))
        .map(|(n, v)| (n.as_str(), v.as_str()));
    let request = api_request_head(&head.method, &head.target, listed, github, body.len());
    let opened = send_to_api(shared, github, request, &body, started)?;
    Ok((opened, read.redirects))
}

fn send_to_api(
    shared: &Shared,
    github: &GithubProfile,
    request: Zeroizing<Vec<u8>>,
    body: &[u8],
    started: Instant,
) -> Result<upstream::Opened, Refused> {
    let limits = &shared.config.limits;
    let deadline = started + limits.request_deadline;
    upstream::open_response(request, body, &github.api, limits, deadline).map_err(Refused::Upstream)
}

/// Ask GitHub which repository a pull request's node ID is in. `None` if it
/// is not a pull request the credential can see. A read like any other, so
/// it has a record of its own in the access log.
fn repository_of_node(
    shared: &Shared,
    github: &GithubProfile,
    id: &str,
    started: Instant,
) -> Result<Option<u64>, Refused> {
    const MAX_ANSWER: usize = 64 * 1024;
    let limits = &shared.config.limits;
    let query = serde_json::json!({
        "query": github_api::RESOLVE_NODE,
        "variables": { "id": id },
    });
    let body = query.to_string().into_bytes();
    let mut rec = AccessRecord::new();
    rec.method = "POST";
    rec.path = "api:node-repository";
    let headers = [
        ("accept", "application/json"),
        ("content-type", "application/json"),
    ];
    let request = api_request_head("POST", "/graphql", headers.into_iter(), github, body.len());
    let answer = send_to_api(shared, github, request, &body, started).and_then(|opened| {
        let status = opened.status;
        rec.upstream_status = Some(status);
        let deadline = started + limits.request_deadline;
        let answer = match status {
            200 => opened.into_body(MAX_ANSWER, limits, deadline),
            _ => None,
        };
        answer.ok_or_else(|| {
            Refused::Upstream(upstream::unsent(502, Some(status), Outcome::UpstreamError))
        })
    });
    rec.outcome = match &answer {
        Ok(_) => Outcome::Forwarded,
        Err(Refused::Upstream(f)) => f.outcome,
        Err(_) => Outcome::UpstreamError,
    };
    shared.log.record(&shared.config.name, &rec);
    answer.map(|a| github_api::resolved_repository(&a))
}

/// Record a forwarded API request, or refuse it if nothing has been sent.
fn api_forwarded(w: &mut dyn Write, rec: &mut AccessRecord, fwd: upstream::Forwarded) {
    if let Some((status, outcome)) = record_forward(rec, fwd) {
        api_refusal(w, rec, status, outcome, "");
    }
}

/// The upstream request head for the API: `headers`, the relay's own
/// framing and name, and the credential. Zeroed when dropped.
fn api_request_head<'a>(
    method: &str,
    target: &str,
    headers: impl Iterator<Item = (&'a str, &'a str)>,
    github: &GithubProfile,
    body_len: usize,
) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(1024));
    out.extend_from_slice(
        format!("{method} {target} HTTP/1.1\r\nhost: {API_HOST}\r\nuser-agent: {USER_AGENT}\r\n")
            .as_bytes(),
    );
    for (n, v) in headers {
        out.extend_from_slice(format!("{n}: {v}\r\n").as_bytes());
    }
    out.extend_from_slice(b"authorization: Bearer ");
    out.extend_from_slice(github.credential.secret().as_bytes());
    out.extend_from_slice(
        format!("\r\naccept-encoding: identity\r\ncontent-length: {body_len}\r\nconnection: close\r\n\r\n")
            .as_bytes(),
    );
    out
}

/// Refuse a push in git's own terms: the reference advertisement carries an
/// `ERR` line, which git shows as "remote error"; a direct `receive-pack`
/// POST gets 403.
fn refuse_push(w: &mut dyn Write, rec: &mut AccessRecord, method: &str) {
    if method != "GET" {
        plain(w, rec, 403, Outcome::WritesNotEnabled, &[]);
        return;
    }
    let body = github::push_refusal_advertisement();
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/x-git-receive-pack-advertisement\r\ncache-control: no-cache\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    rec.status = 200;
    rec.outcome = Outcome::WritesNotEnabled;
    if w.write_all(resp.as_bytes()).and_then(|_| w.flush()).is_ok() {
        rec.response_bytes = resp.len() as u64;
    }
}

/// The upstream request head for a git fetch: the client's listed headers,
/// the relay's own framing, and the credential as git presents it. It
/// contains the credential, so it is zeroed when dropped.
fn git_request_head(
    head: &http::RequestHead,
    upstream: &Upstream,
    cred: &Credential,
    body_len: usize,
) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(1024));
    out.extend_from_slice(
        format!(
            "{} {}{} HTTP/1.1\r\nhost: {}\r\n",
            head.method,
            upstream.prefix(),
            head.target,
            upstream.host()
        )
        .as_bytes(),
    );
    for (k, v) in &head.headers {
        if github::GIT_HEADERS.contains(&k.as_str()) {
            out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
        }
    }
    let mut userpass = Zeroizing::new(String::from("x-access-token:"));
    userpass.push_str(cred.secret());
    let encoded =
        Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(userpass.as_bytes()));
    out.extend_from_slice(b"authorization: Basic ");
    out.extend_from_slice(encoded.as_bytes());
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(
        format!("content-length: {body_len}\r\nconnection: close\r\n\r\n").as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head_with(name: &str, value: &str) -> http::RequestHead {
        http::RequestHead {
            method: "CONNECT".into(),
            target: "github.com:443".into(),
            headers: vec![(name.into(), value.into())],
            bytes: 0,
        }
    }

    fn basic(s: &str) -> String {
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(s)
        )
    }

    #[test]
    fn proxy_authentication_takes_the_stand_in_as_password() {
        let si = StandIn::generate().unwrap();
        let ok = format!("mitzo:{}", si.expose());
        assert!(proxy_authenticated(
            &head_with("proxy-authorization", &basic(&ok)),
            &si
        ));
        let other = StandIn::generate().unwrap();
        for v in [
            basic(&format!("mitzo:{}", other.expose())),
            basic(si.expose()),
            format!("Bearer {}", si.expose()),
            "Basic !!!".to_string(),
        ] {
            assert!(
                !proxy_authenticated(&head_with("proxy-authorization", &v), &si),
                "{v}"
            );
        }
        assert!(!proxy_authenticated(&head_with("x-other", "1"), &si));
    }

    /// Only the one canonical encoding of the right password is accepted:
    /// an upgrade of the decoder must not make it more lenient.
    #[test]
    fn proxy_authentication_takes_only_canonical_base64() {
        let si = StandIn::generate().unwrap();
        let accepts = |b64: &str| {
            proxy_authenticated(
                &head_with("proxy-authorization", &format!("Basic {b64}")),
                &si,
            )
        };
        // A user name that leaves one byte over, so the encoding ends in "==".
        let mut user = String::from("m");
        while (user.len() + 1 + si.expose().len()) % 3 != 1 {
            user.push('m');
        }
        let good =
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{}", si.expose()));
        assert!(accepts(&good));
        let body = good.strip_suffix("==").expect("two padding characters");

        // Padding left out, short, or too long.
        for bad in [body.to_owned(), format!("{body}="), format!("{good}=")] {
            assert!(!accepts(&bad), "padding");
        }
        // The last symbol carries four unused bits, which must be zero.
        const SYMBOLS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let (rest, last) = body.split_at(body.len() - 1);
        let value = SYMBOLS
            .iter()
            .position(|s| *s == last.as_bytes()[0])
            .expect("a base64 symbol");
        assert_eq!(value % 16, 0);
        for unused in 1..16 {
            let symbol = char::from(SYMBOLS[value + unused]);
            assert!(!accepts(&format!("{rest}{symbol}==")), "trailing bits");
        }
        // Bytes outside the alphabet, inside and after the encoding.
        let (a, b) = good.split_at(8);
        for bad in [
            format!("{a} {b}"),
            format!("{a}\t{b}"),
            format!("{a}\n{b}"),
            format!("{a}={b}"),
            format!("{a}-{b}"),
            format!("{a}_{b}"),
            format!("{good}{good}"),
            format!("{good}!"),
        ] {
            assert!(!accepts(&bad), "a byte outside the alphabet");
        }
    }
}
