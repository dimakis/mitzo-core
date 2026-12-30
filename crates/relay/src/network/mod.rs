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
//!   a profile host on port 443 ([`PROFILE_HOSTS`]); any other host gets 403
//!   `host_not_allowed`. The relay is not a general proxy.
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
//! - **Headers are an allowlist** ([`github::GIT_HEADERS`]); the relay
//!   consumes the framing, authentication, cookie, forwarding and
//!   hop-by-hop headers and refuses every other header with 403.
//! - **The credential stays in the relay.** The profile's credential
//!   ([`crate::CredentialKind::GithubAppToken`]) is sent upstream as git
//!   expects it, `authorization: Basic` with user `x-access-token`, and is
//!   never shown to the session. Its declared expiry is checked before
//!   every forward.
//! - **One request for each tunnel**, answered with `connection: close`; a
//!   client reconnects for the next one. Redirects are not followed yet
//!   (an upstream 3xx is replaced with 502).
//! - **Reads do not ask the host** and spend no model budget (r20 gap N5).
//!   Each is written to the access log, without query or body.
//!
//! Not built yet: the GitHub API and npm profiles, following redirects,
//! re-enrolling the credential, and held effects (r20 gaps N1 to N10).

pub mod ca;
pub mod github;

pub use ca::{CaError, SessionCa};

use crate::credential::{Clock, Credential, CredentialKind, SystemClock};
use crate::http::{self, DeadlineReader, ReadError};
use crate::log::{AccessLog, AccessRecord, Outcome, method_label};
use crate::policy;
use crate::server::Limits;
use crate::standin::StandIn;
use crate::upstream::{self, Upstream};
use base64::Engine;
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The hosts the network relay accepts a `CONNECT` for.
pub const PROFILE_HOSTS: &[&str] = &["github.com"];

/// The names the session authority may vouch for.
pub const AUTHORITY_DOMAINS: &[&str] = &["github.com"];

/// How long a session authority is valid by default.
pub const DEFAULT_CA_LIFETIME: Duration = Duration::from_secs(30 * 24 * 3600);

/// The GitHub profile: the repositories the session's grant names, the
/// credential, and where `github.com` is.
pub struct GithubProfile {
    /// `(owner, repository)` pairs, compared case-insensitively.
    pub repositories: Vec<(String, String)>,
    /// A [`CredentialKind::GithubAppToken`].
    pub credential: Credential,
    /// `github.com`, over verified TLS.
    pub git: Upstream,
}

impl std::fmt::Debug for GithubProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubProfile")
            .field("repositories", &self.repositories)
            .field("credential", &self.credential)
            .field("git", &self.git)
            .finish()
    }
}

/// Everything one session's network relay needs.
pub struct NetworkConfig {
    /// Session label for the access log: `[A-Za-z0-9._-]{1,64}`.
    pub name: String,
    pub stand_in: StandIn,
    pub github: GithubProfile,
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
            .field("limits", &self.limits)
            .field("ca_lifetime", &self.ca_lifetime)
            .finish_non_exhaustive()
    }
}

impl NetworkConfig {
    /// A configuration with the network defaults: a response may be as
    /// large as a clone, 2 GiB.
    pub fn new(name: &str, stand_in: StandIn, github: GithubProfile) -> Self {
        NetworkConfig {
            name: name.to_string(),
            stand_in,
            github,
            limits: Limits {
                max_response_bytes: 2 * 1024 * 1024 * 1024,
                ..Limits::default()
            },
            clock: Arc::new(SystemClock),
            ca_lifetime: DEFAULT_CA_LIFETIME,
        }
    }
}

fn invalid(code: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, code)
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
    /// authority. Refuses an invalid name, a credential that is not a
    /// GitHub App token or has expired, an empty or malformed repository
    /// list, and a git upstream that is not `github.com`.
    pub fn bind(config: NetworkConfig, log: Arc<dyn AccessLog>) -> io::Result<NetworkRelay> {
        if !name_ok(&config.name) {
            return Err(invalid("relay_name_invalid"));
        }
        let g = &config.github;
        if g.credential.kind() != CredentialKind::GithubAppToken {
            return Err(invalid("credential_kind_not_supported"));
        }
        if g.credential.is_expired(config.clock.now()) {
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
            || !g.repositories.iter().all(|(o, r)| repo_ok(o) && repo_ok(r))
        {
            return Err(invalid("repositories_invalid"));
        }
        if g.git.host() != "github.com" || g.git.port() != 443 || !g.git.prefix().is_empty() {
            return Err(invalid("upstream_not_github"));
        }
        if config.limits.max_connections == 0 {
            return Err(invalid("max_connections_zero"));
        }
        let ca = SessionCa::generate(AUTHORITY_DOMAINS, config.ca_lifetime)
            .map_err(|e| invalid(e.code()))?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        Ok(NetworkRelay {
            listener,
            shared: Arc::new(Shared {
                config,
                ca,
                log,
                active: AtomicUsize::new(0),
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
                continue;
            }
            let spawned = std::thread::Builder::new()
                .name("mitzo-relay-net-conn".into())
                .spawn(move || {
                    let _guard = guard;
                    let rec = handle(&mut sock, &shared);
                    shared.log.record(&shared.config.name, &rec);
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
    let mut resp = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n",
        reason(status),
        body.len()
    );
    for h in extra {
        resp.push_str(h);
        resp.push_str("\r\n");
    }
    resp.push_str("\r\n");
    resp.push_str(&body);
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
    if !PROFILE_HOSTS.contains(&host.as_str()) {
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
    let Some(req) = github::classify(&head.method, &head.target) else {
        drop(reader);
        plain(tls, rec, 403, Outcome::NotAllowlisted, &[]);
        return;
    };
    rec.path = req.route.label();
    let granted = cfg
        .github
        .repositories
        .iter()
        .any(|(o, r)| o.eq_ignore_ascii_case(&req.owner) && r.eq_ignore_ascii_case(&req.repo));
    if !granted {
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
    let framing = match http::framing(&head, limits.max_request_body) {
        Ok(f) => f,
        Err(e) => {
            drop(reader);
            read_error(tls, rec, e, true);
            return;
        }
    };
    let mut expects = head.all("expect");
    match (expects.next(), expects.next()) {
        (None, _) => {}
        (Some(v), None) if v.eq_ignore_ascii_case("100-continue") => {
            if reader
                .get_mut()
                .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                .is_err()
            {
                rec.outcome = Outcome::ClientError;
                return;
            }
        }
        _ => {
            drop(reader);
            plain(tls, rec, 400, Outcome::BadRequest, &[]);
            return;
        }
    }
    let body = match http::read_body(&mut reader, framing, limits.max_request_body) {
        Ok(b) => b,
        Err(e) => {
            drop(reader);
            read_error(tls, rec, e, true);
            return;
        }
    };
    rec.request_bytes += body.len() as u64;
    // One request for each tunnel: nothing may follow it.
    let pipelined = !reader.buffer().is_empty();
    drop(reader);
    if pipelined {
        plain(tls, rec, 400, Outcome::BadRequest, &[]);
        return;
    }
    let cred = &cfg.github.credential;
    if cred.is_expired(cfg.clock.now()) {
        plain(tls, rec, 503, Outcome::CredentialExpired, &[]);
        return;
    }
    let request_head = git_request_head(&head, &cfg.github.git, cred, body.len());
    let fwd = upstream::forward_head(tls, request_head, &body, &cfg.github.git, limits, started);
    rec.upstream_status = fwd.upstream_status;
    if fwd.response_bytes == 0 && fwd.outcome != Outcome::Forwarded {
        plain(tls, rec, fwd.status_to_agent, fwd.outcome, &[]);
    } else {
        rec.status = fwd.status_to_agent;
        rec.outcome = fwd.outcome;
        rec.response_bytes = fwd.response_bytes;
    }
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
