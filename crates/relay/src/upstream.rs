//! The fixed upstream: one host and port over verified TLS.

use crate::credential::{Credential, CredentialKind};
use crate::http::{self, RequestHead};
use crate::log::Outcome;
use crate::policy::Route;
use crate::provider::{BaseUrl, Provider};
use crate::server::Limits;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// The provider's OAuth beta flag, added for [`CredentialKind::AnthropicOauth`].
pub const OAUTH_BETA: &str = "oauth-2025-04-20";

/// Most of an error answer the relay holds, head and body together. A larger
/// one does not reach the agent.
const MAX_HELD_ANSWER: usize = 64 * 1024;

/// Whether an agent header is dropped here: the relay consumes it, or (for
/// `anthropic-beta`) sends it again itself, merged. The server has already
/// refused any header the policy does not allow.
fn stripped(name: &str) -> bool {
    name == "anthropic-beta" || crate::policy::CONSUMED_HEADERS.contains(&name)
}

/// The one provider address a relay talks to, fixed when the relay is built.
#[derive(Clone)]
pub struct Upstream {
    host: String,
    port: u16,
    /// Path before each route, from the base URL: empty or `/a[/b...]`.
    prefix: String,
    /// Where to connect, if not the host's own address. Set only by
    /// [`Upstream::at_address`], for a stub that answers as a named host.
    connect_to: Option<std::net::SocketAddr>,
    tls: Arc<rustls::ClientConfig>,
}

impl std::fmt::Debug for Upstream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Upstream")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("prefix", &self.prefix)
            .finish()
    }
}

fn public_roots() -> rustls::RootCertStore {
    rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    }
}

impl Upstream {
    /// `api.anthropic.com:443`, verified against the `webpki-roots` store.
    pub fn anthropic() -> Self {
        Self::public(&Provider::AnthropicMessages.public_base_url())
            .expect("built-in upstream is valid")
    }

    /// `base`, verified against the `webpki-roots` store.
    pub fn public(base: &BaseUrl) -> Result<Self, rustls::Error> {
        Self::at(base, public_roots())
    }

    /// `base`, verified against `roots`.
    pub fn at(base: &BaseUrl, roots: rustls::RootCertStore) -> Result<Self, rustls::Error> {
        let mut u = Self::with_roots(base.host(), base.port(), roots)?;
        u.prefix = base.prefix().to_string();
        Ok(u)
    }

    /// A TLS upstream verified against `roots`. Used by the kernel's tests to
    /// point a relay at a stub; there is no plain-text form.
    pub fn with_roots(
        host: &str,
        port: u16,
        roots: rustls::RootCertStore,
    ) -> Result<Self, rustls::Error> {
        rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|_| rustls::Error::General("invalid upstream host name".into()))?;
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            mitzo_crypto_provider::tls_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Upstream {
            host: host.to_string(),
            port,
            prefix: String::new(),
            connect_to: None,
            tls: Arc::new(tls),
        })
    }

    /// `host` on port 443 as far as TLS and the `host` header are
    /// concerned, reached at `addr`, verified against `roots`. For tests: a
    /// stub with a certificate for `github.com` answers as `github.com`.
    pub fn at_address(
        host: &str,
        addr: std::net::SocketAddr,
        roots: rustls::RootCertStore,
    ) -> Result<Self, rustls::Error> {
        let mut u = Self::with_roots(host, 443, roots)?;
        u.connect_to = Some(addr);
        Ok(u)
    }

    /// `host` on port 443, verified against the `webpki-roots` store.
    pub fn public_host(host: &str) -> Result<Self, rustls::Error> {
        Self::with_roots(host, 443, public_roots())
    }

    /// Another host on port 443, at its own address, verified as this one
    /// is. They share the TLS configuration, so many hosts cost one.
    pub fn sibling(&self, host: &str) -> Result<Self, rustls::Error> {
        rustls::pki_types::ServerName::try_from(host.to_string())
            .map_err(|_| rustls::Error::General("invalid upstream host name".into()))?;
        Ok(Upstream {
            host: host.to_string(),
            port: 443,
            prefix: String::new(),
            connect_to: None,
            tls: self.tls.clone(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }
}

/// How long [`check_sign_in`] waits for the provider, in all.
const CHECK_DEADLINE: Duration = Duration::from_secs(30);

/// Asks Anthropic whether it takes `cred`, and returns the status it answered
/// with. 401 means that it refused the credential, and 403 that it knows it
/// and does not allow this.
///
/// It is one request to count the tokens of a one-word message for `model`:
/// no model runs. The credential is sent by the code that sends it for an
/// agent's request, so a check that passes speaks for that too. The body of
/// the answer, which can quote the credential, is not read. An error is a
/// stable code.
pub fn check_sign_in(
    upstream: &Upstream,
    cred: &Credential,
    model: &str,
) -> Result<u16, &'static str> {
    if !Provider::AnthropicMessages
        .credential_kinds()
        .contains(&cred.kind())
    {
        return Err("credential_kind_not_checked");
    }
    let body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": "check"}],
    })
    .to_string();
    let headers = [
        ("accept", "application/json"),
        ("anthropic-version", "2023-06-01"),
        ("content-type", "application/json"),
        ("user-agent", "mitzo-kerneld"),
    ];
    let head = RequestHead {
        method: "POST".into(),
        target: Route::CountTokens.label().into(),
        headers: headers.map(|(n, v)| (n.into(), v.into())).into(),
        bytes: 0,
    };
    let request = build_head(&head, &head.target, upstream, cred, body.len());
    let limits = Limits {
        upstream_idle_timeout: CHECK_DEADLINE,
        ..Limits::default()
    };
    let deadline = Instant::now() + CHECK_DEADLINE;
    open_response(request, body.as_bytes(), upstream, &limits, deadline)
        .map(|opened| opened.status)
        .map_err(|failed| failed.outcome.code())
}

/// Result of one forward, for the access log.
pub(crate) struct Forwarded {
    pub status_to_agent: u16,
    pub upstream_status: Option<u16>,
    pub response_bytes: u64,
    pub outcome: Outcome,
}

/// Build the upstream request head. It contains the credential, so it is
/// zeroed on drop and never formatted into any message.
fn build_head(
    head: &RequestHead,
    target: &str,
    upstream: &Upstream,
    cred: &Credential,
    body_len: usize,
) -> Zeroizing<Vec<u8>> {
    let connection_named: Vec<String> = head
        .all("connection")
        .flat_map(|v| v.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Zeroizing::new(Vec::with_capacity(1024));
    let host = if upstream.port == 443 {
        upstream.host.clone()
    } else {
        format!("{}:{}", upstream.host, upstream.port)
    };
    out.extend_from_slice(
        format!(
            "{} {}{} HTTP/1.1\r\nhost: {}\r\n",
            head.method, upstream.prefix, target, host
        )
        .as_bytes(),
    );
    let mut betas: Vec<String> = Vec::new();
    for v in head.all("anthropic-beta") {
        for b in v.split(',').map(str::trim).filter(|b| !b.is_empty()) {
            if !betas.iter().any(|x| x == b) {
                betas.push(b.to_string());
            }
        }
    }
    for (k, v) in &head.headers {
        if stripped(k) || connection_named.contains(k) {
            continue;
        }
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(v.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    // The kind alone fixes how the credential is sent. Whether the
    // provider accepts the kind was checked when the relay started.
    match cred.kind() {
        CredentialKind::OpenAiApiKey => {
            out.extend_from_slice(b"authorization: Bearer ");
            out.extend_from_slice(cred.secret().as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        CredentialKind::AnthropicOauth => {
            out.extend_from_slice(b"authorization: Bearer ");
            out.extend_from_slice(cred.secret().as_bytes());
            out.extend_from_slice(b"\r\n");
            if !betas.iter().any(|b| b.starts_with("oauth-")) {
                betas.push(OAUTH_BETA.to_string());
            }
        }
        CredentialKind::AnthropicApiKey => {
            out.extend_from_slice(b"x-api-key: ");
            out.extend_from_slice(cred.secret().as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        // No model provider accepts this kind (a model relay refuses to
        // start with it), so it is never sent to a model provider.
        CredentialKind::GithubAppToken => {}
    }
    if !betas.is_empty() {
        out.extend_from_slice(format!("anthropic-beta: {}\r\n", betas.join(",")).as_bytes());
    }
    out.extend_from_slice(
        format!(
            "content-length: {}\r\naccept-encoding: identity\r\nconnection: close\r\n\r\n",
            body_len
        )
        .as_bytes(),
    );
    out
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

fn connect(upstream: &Upstream, timeout: Duration) -> io::Result<TcpStream> {
    if let Some(addr) = upstream.connect_to {
        return TcpStream::connect_timeout(&addr, timeout);
    }
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
    for addr in (upstream.host.as_str(), upstream.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Parse `HTTP/1.x NNN` from the start of a response head.
fn parse_status(head: &[u8]) -> Option<u16> {
    let rest = head
        .strip_prefix(b"HTTP/1.1 ")
        .or_else(|| head.strip_prefix(b"HTTP/1.0 "))?;
    let code = rest.get(..3)?;
    if !code.iter().all(u8::is_ascii_digit) || rest.get(3).is_some_and(|&b| b != b' ' && b != b'\r')
    {
        return None;
    }
    std::str::from_utf8(code).ok()?.parse().ok()
}

/// Forward one request and stream the response to the agent. A response that
/// is not a success is held first, and the agent gets none of it unless it is
/// shown not to quote the credential (crate policy, section 3c). `on_status`
/// is called with the upstream's status before anything goes to the agent, and
/// not at all if there is no response to pass on.
#[allow(clippy::too_many_arguments)]
pub(crate) fn forward(
    agent: &mut dyn Write,
    head: &RequestHead,
    target: &str,
    body: &[u8],
    upstream: &Upstream,
    cred: &Credential,
    limits: &Limits,
    started: Instant,
    on_status: impl FnOnce(u16),
) -> Forwarded {
    let request_head = build_head(head, target, upstream, cred, body.len());
    let deadline = started + limits.request_deadline;
    let opened = match open_response(request_head, body, upstream, limits, deadline) {
        Ok(o) => o,
        Err(failed) => return failed,
    };
    if let Some(refused) = opened.redirect_refused() {
        return refused;
    }
    let status = opened.status;
    on_status(status);
    if (200..300).contains(&status) {
        return stream_response(agent, opened, limits, deadline);
    }
    if status == 401 {
        return unsent(status, Some(status), Outcome::CredentialRefused);
    }
    match opened.hold(cred, limits, deadline) {
        Err(why) => unsent(status, Some(status), why),
        Ok(answer) => pass_on(agent, status, &answer),
    }
}

/// Send the agent a whole answer that was held.
fn pass_on(agent: &mut dyn Write, status: u16, answer: &[u8]) -> Forwarded {
    let (sent, whole) = send(agent, answer);
    Forwarded {
        status_to_agent: status,
        upstream_status: Some(status),
        response_bytes: sent,
        outcome: if whole && agent.flush().is_ok() {
            Outcome::Forwarded
        } else {
            Outcome::ClientError
        },
    }
}

/// Write `bytes` to the agent: how many it took, and whether that is all of
/// them. A caller must know of a part that was sent, because no other answer
/// may follow it.
fn send(agent: &mut dyn Write, bytes: &[u8]) -> (u64, bool) {
    let mut sent = 0;
    while sent < bytes.len() {
        match agent.write(&bytes[sent..]) {
            Ok(n) if n > 0 => sent += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            _ => break,
        }
    }
    (sent as u64, sent == bytes.len())
}

/// Send a request head the caller built (it may contain the credential, so
/// it is zeroed when dropped) and its body to `upstream`, and stream the
/// response to the agent. Redirects are not followed.
pub(crate) fn forward_head(
    agent: &mut dyn Write,
    request_head: Zeroizing<Vec<u8>>,
    body: &[u8],
    upstream: &Upstream,
    limits: &Limits,
    started: Instant,
) -> Forwarded {
    let deadline = started + limits.request_deadline;
    match open_response(request_head, body, upstream, limits, deadline) {
        Ok(opened) => opened
            .redirect_refused()
            .unwrap_or_else(|| stream_response(agent, opened, limits, deadline)),
        Err(failed) => failed,
    }
}

/// A forward that sent the agent nothing.
pub(crate) fn unsent(
    status_to_agent: u16,
    upstream_status: Option<u16>,
    outcome: Outcome,
) -> Forwarded {
    Forwarded {
        status_to_agent,
        upstream_status,
        response_bytes: 0,
        outcome,
    }
}

/// How the body of a held answer ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    /// When the connection closes.
    ToEnd,
    Length(usize),
    Chunked,
}

/// A response whose head has been read and of which the agent has been sent
/// nothing.
pub(crate) struct Opened {
    /// The upstream's status, 200 or above. It may be a redirect.
    pub status: u16,
    /// Everything read so far: the response head and what followed it.
    pending: Vec<u8>,
    head_end: usize,
    tls: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
}

impl Opened {
    /// The refusal of a redirect, for a caller that does not follow it.
    pub fn redirect_refused(&self) -> Option<Forwarded> {
        (300..400)
            .contains(&self.status)
            .then(|| unsent(502, Some(self.status), Outcome::UpstreamRedirectRefused))
    }

    /// The values of a response header, by lower-case name. A line that is
    /// not a header, or a value that is not visible ASCII, is skipped.
    pub fn header(&self, name: &str) -> Vec<String> {
        self.pending[..self.head_end]
            .split(|&b| b == b'\n')
            .skip(1)
            .filter_map(|l| std::str::from_utf8(l).ok()?.split_once(':'))
            .filter(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| v.bytes().all(|b| (0x20..=0x7e).contains(&b)))
            .collect()
    }

    /// How the body of an answer to be held is framed, or `None` if the relay
    /// cannot read the head or the body as they stand. Stricter than
    /// [`Self::header`], which skips a line it cannot read: such a line could
    /// name a coding.
    fn held_framing(&self) -> Option<Held> {
        let head = std::str::from_utf8(&self.pending[..self.head_end]).ok()?;
        let mut framing = Held::ToEnd;
        for line in head.strip_suffix("\r\n\r\n")?.split("\r\n").skip(1) {
            let (name, value) = line.split_once(':')?;
            if name.is_empty()
                || !name.bytes().all(|b| b.is_ascii_graphic())
                || value.contains(['\r', '\n', '\0'])
            {
                return None;
            }
            let value = value.trim();
            let next = match name.to_ascii_lowercase().as_str() {
                "content-encoding" if value.eq_ignore_ascii_case("identity") => continue,
                "content-encoding" => return None,
                "transfer-encoding" if value.eq_ignore_ascii_case("chunked") => Held::Chunked,
                "transfer-encoding" => return None,
                "content-length" if value.bytes().all(|b| b.is_ascii_digit()) => {
                    Held::Length(value.parse().ok()?)
                }
                "content-length" => return None,
                _ => continue,
            };
            // Two framings, or one said twice, leave the end in doubt.
            if framing != Held::ToEnd {
                return None;
            }
            framing = next;
        }
        Some(framing)
    }

    /// The whole answer, byte for byte as the upstream sent it, if it is
    /// shown not to quote the credential; otherwise why it is withheld.
    fn hold(
        mut self,
        cred: &Credential,
        limits: &Limits,
        deadline: Instant,
    ) -> Result<Vec<u8>, Outcome> {
        const WITHHELD: Outcome = Outcome::AnswerWithheld;
        let framing = self.held_framing().ok_or(WITHHELD)?;
        let most = limits.max_response_bytes.min(MAX_HELD_ANSWER as u64) as usize;
        let mut answer = std::mem::take(&mut self.pending);
        let mut buf = vec![0u8; 16 * 1024];
        // The body with its transfer coding removed, which a quote split over
        // two chunks shows up in.
        let mut plain = None;
        let mut ended = false;
        loop {
            if answer.len() > most {
                return Err(WITHHELD);
            }
            let wire = &answer[self.head_end..];
            let whole = match framing {
                Held::Length(n) if wire.len() > n => return Err(WITHHELD),
                Held::Length(n) => wire.len() == n,
                Held::ToEnd => ended,
                Held::Chunked => {
                    // The last chunk and its trailers end in an empty line.
                    if wire.ends_with(b"\r\n\r\n") {
                        let mut rest = wire;
                        plain = http::read_body(&mut rest, http::Framing::Chunked, most)
                            .ok()
                            .filter(|_| rest.is_empty());
                    }
                    plain.is_some()
                }
            };
            if whole {
                break;
            }
            if ended {
                return Err(WITHHELD);
            }
            match read_until(
                &mut self.tls,
                &mut buf,
                deadline,
                limits.upstream_idle_timeout,
            ) {
                Ok(0) => ended = true,
                Ok(n) => answer.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => ended = true,
                Err(e) if is_timeout(&e) => return Err(Outcome::UpstreamTimeout),
                Err(_) => return Err(Outcome::UpstreamError),
            }
        }
        if cred.quoted_in(&answer) || plain.is_some_and(|p| cred.quoted_in(&p)) {
            return Err(WITHHELD);
        }
        Ok(answer)
    }

    /// The whole body, for a response the relay reads itself: at most
    /// `max` bytes on the wire, with its transfer coding removed. The
    /// request must have asked for `connection: close`.
    pub fn into_body(mut self, max: usize, limits: &Limits, deadline: Instant) -> Option<Vec<u8>> {
        let chunked = match self.header("transfer-encoding").as_slice() {
            [] => false,
            [v] if v.eq_ignore_ascii_case("chunked") => true,
            _ => return None,
        };
        let length: Option<usize> = match self.header("content-length").as_slice() {
            [] => None,
            [v] => Some(v.parse().ok()?),
            _ => return None,
        };
        let mut wire = self.pending.split_off(self.head_end);
        let mut buf = vec![0u8; 16 * 1024];
        while length.is_none_or(|n| chunked || wire.len() < n) {
            if wire.len() > max {
                return None;
            }
            match read_until(
                &mut self.tls,
                &mut buf,
                deadline,
                limits.upstream_idle_timeout,
            ) {
                Ok(0) => break,
                Ok(n) => wire.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(_) => return None,
            }
        }
        if chunked {
            return http::read_body(&mut wire.as_slice(), http::Framing::Chunked, max).ok();
        }
        // A body cut short is not a body.
        (wire.len() <= max && length.is_none_or(|n| wire.len() == n)).then_some(wire)
    }
}

/// Connect, send the request and read the response head. Nothing goes to
/// the agent, so the caller can still refuse cleanly: a failure, a malformed
/// head and a 1xx are each an `Err` with no response bytes.
pub(crate) fn open_response(
    request_head: Zeroizing<Vec<u8>>,
    body: &[u8],
    upstream: &Upstream,
    limits: &Limits,
    deadline: Instant,
) -> Result<Opened, Forwarded> {
    let fail = |status: u16, outcome: Outcome| unsent(status, None, outcome);
    let sock = match connect(upstream, limits.upstream_connect_timeout) {
        Ok(s) => s,
        Err(e) if is_timeout(&e) => return Err(fail(504, Outcome::UpstreamTimeout)),
        Err(_) => return Err(fail(502, Outcome::UpstreamError)),
    };
    let Ok(server) = rustls::pki_types::ServerName::try_from(upstream.host.clone()) else {
        return Err(fail(502, Outcome::UpstreamError));
    };
    let Ok(conn) = rustls::ClientConnection::new(upstream.tls.clone(), server) else {
        return Err(fail(502, Outcome::UpstreamError));
    };
    // The TLS handshake reads during the first write, so bound both directions.
    let io_timeout = limits
        .upstream_idle_timeout
        .min(deadline.saturating_duration_since(Instant::now()));
    if io_timeout.is_zero()
        || sock.set_write_timeout(Some(io_timeout)).is_err()
        || sock.set_read_timeout(Some(io_timeout)).is_err()
    {
        return Err(fail(504, Outcome::UpstreamTimeout));
    }
    let mut tls = rustls::StreamOwned::new(conn, sock);

    let sent = tls
        .write_all(&request_head)
        .and_then(|_| tls.write_all(body))
        .and_then(|_| tls.flush());
    drop(request_head);
    if let Err(e) = sent {
        return Err(if is_timeout(&e) {
            fail(504, Outcome::UpstreamTimeout)
        } else {
            fail(502, Outcome::UpstreamError)
        });
    }

    let mut buf = vec![0u8; 16 * 1024];
    let mut pending: Vec<u8> = Vec::new();
    let head_end = loop {
        if let Some(i) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if pending.len() > limits.max_response_head {
            return Err(fail(502, Outcome::UpstreamError));
        }
        match read_until(&mut tls, &mut buf, deadline, limits.upstream_idle_timeout) {
            Ok(0) => return Err(fail(502, Outcome::UpstreamError)),
            Ok(n) => pending.extend_from_slice(&buf[..n]),
            Err(e) if is_timeout(&e) => return Err(fail(504, Outcome::UpstreamTimeout)),
            Err(_) => return Err(fail(502, Outcome::UpstreamError)),
        }
    };
    let Some(status) = parse_status(&pending[..head_end]) else {
        return Err(fail(502, Outcome::UpstreamError));
    };
    if status < 200 {
        return Err(unsent(502, Some(status), Outcome::UpstreamError));
    }
    Ok(Opened {
        status,
        pending,
        head_end,
        tls,
    })
}

/// Stream an opened response to the agent, up to the byte cap and the
/// deadline.
pub(crate) fn stream_response(
    agent: &mut dyn Write,
    opened: Opened,
    limits: &Limits,
    deadline: Instant,
) -> Forwarded {
    let Opened {
        status,
        pending,
        mut tls,
        ..
    } = opened;
    let mut buf = vec![0u8; 16 * 1024];
    let cap = limits.max_response_bytes;
    let mut sent_bytes: u64 = 0;
    let mut outcome = Outcome::Forwarded;
    let mut chunk = pending;
    loop {
        let room = cap.saturating_sub(sent_bytes);
        let take = (chunk.len() as u64).min(room) as usize;
        if take > 0 {
            let (sent, whole) = send(agent, &chunk[..take]);
            sent_bytes += sent;
            if !whole {
                outcome = Outcome::ClientError;
                break;
            }
        }
        if take < chunk.len() {
            outcome = Outcome::ResponseTooLarge;
            break;
        }
        match read_until(&mut tls, &mut buf, deadline, limits.upstream_idle_timeout) {
            Ok(0) => break,
            Ok(n) => chunk = buf[..n].to_vec(),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) if is_timeout(&e) => {
                outcome = Outcome::UpstreamTimeout;
                break;
            }
            Err(_) => {
                outcome = Outcome::UpstreamError;
                break;
            }
        }
    }
    let _ = agent.flush();
    Forwarded {
        status_to_agent: status,
        upstream_status: Some(status),
        response_bytes: sent_bytes,
        outcome,
    }
}

/// Read with a per-read idle timeout, never past the overall deadline.
fn read_until(
    tls: &mut rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    buf: &mut [u8],
    deadline: Instant,
    idle: Duration,
) -> io::Result<usize> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    tls.sock.set_read_timeout(Some(remaining.min(idle)))?;
    tls.read(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An agent that takes `room` bytes, a few at a time, and then no more.
    struct Slow {
        room: usize,
        got: Vec<u8>,
    }

    impl Write for Slow {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let n = b.len().min(7).min(self.room - self.got.len());
            if n == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.got.extend_from_slice(&b[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The server answers in the provider's place only if nothing was sent,
    /// so a part that was sent must be counted.
    #[test]
    fn a_held_answer_the_agent_stops_reading_counts_what_it_took() {
        let answer = [b'x'; 50];
        for (room, outcome) in [
            (0, Outcome::ClientError),
            (20, Outcome::ClientError),
            (49, Outcome::ClientError),
            (50, Outcome::Forwarded),
        ] {
            let mut agent = Slow {
                room,
                got: Vec::new(),
            };
            let f = pass_on(&mut agent, 429, &answer);
            assert_eq!((f.response_bytes, f.outcome), (room as u64, outcome));
            assert_eq!((f.status_to_agent, f.upstream_status), (429, Some(429)));
            assert_eq!(agent.got.len(), room);
        }
    }

    #[test]
    fn status_parsing() {
        assert_eq!(parse_status(b"HTTP/1.1 200 OK\r\n\r\n"), Some(200));
        assert_eq!(parse_status(b"HTTP/1.1 302\r\n\r\n"), Some(302));
        assert_eq!(parse_status(b"HTTP/1.1 2000 OK\r\n"), None);
        assert_eq!(parse_status(b"HTTP/2 200\r\n"), None);
        assert_eq!(parse_status(b"garbage"), None);
    }

    #[test]
    fn the_upstream_uses_the_workspace_provider_hybrid_post_quantum_first() {
        use rustls::NamedGroup;
        let names = |p: &rustls::crypto::CryptoProvider| -> Vec<NamedGroup> {
            p.kx_groups.iter().map(|g| g.name()).collect()
        };
        let upstream = names(Upstream::anthropic().tls.crypto_provider());
        assert_eq!(upstream, names(&mitzo_crypto_provider::tls_provider()));
        assert_eq!(upstream.first(), Some(&NamedGroup::X25519MLKEM768));
    }
}
