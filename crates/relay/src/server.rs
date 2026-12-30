//! The relay's listener and per-request policy pipeline.

use crate::credential::{Clock, Credential, SystemClock};
use crate::host::{Decision, HostLink};
use crate::http::{self, DeadlineReader, ReadError};
use crate::log::{AccessLog, AccessRecord, Outcome, method_label};
use crate::policy::{self, BodyRefusal, RequestPolicy, TargetForm};
use crate::provider::Provider;
use crate::standin::StandIn;
use crate::upstream::{self, Upstream};
use mitzo_relay_control::{
    self as control, Answer, FinalReport, LocalBudget, LocalReason, LocalRefusal, NoReason, Report,
    UpstreamRefusal,
};
use std::io::{self, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Size and time bounds. See the crate policy, section 3.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Request line plus headers.
    pub max_head_bytes: usize,
    pub max_headers: usize,
    /// Request body; larger gets 413.
    pub max_request_body: usize,
    /// Upstream status line plus headers.
    pub max_response_head: usize,
    /// Total bytes sent to the agent for one response; the stream is cut here.
    pub max_response_bytes: u64,
    /// Time allowed to receive the agent's whole request; then 408.
    pub request_read_timeout: Duration,
    /// Time allowed for each write to the agent.
    pub client_write_timeout: Duration,
    pub upstream_connect_timeout: Duration,
    /// Longest silence tolerated from the upstream.
    pub upstream_idle_timeout: Duration,
    /// Overall time for one request, from accept to the end of the response.
    pub request_deadline: Duration,
    /// Concurrent connections; more get 503.
    pub max_connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_head_bytes: 64 * 1024,
            max_headers: 128,
            max_request_body: 32 * 1024 * 1024,
            max_response_head: 64 * 1024,
            max_response_bytes: 256 * 1024 * 1024,
            request_read_timeout: Duration::from_secs(60),
            client_write_timeout: Duration::from_secs(60),
            upstream_connect_timeout: Duration::from_secs(10),
            upstream_idle_timeout: Duration::from_secs(300),
            request_deadline: Duration::from_secs(30 * 60),
            max_connections: 32,
        }
    }
}

/// Everything one session's relay needs.
pub struct RelayConfig {
    /// Session label for the access log: `[A-Za-z0-9._-]{1,64}`.
    pub name: String,
    pub stand_in: StandIn,
    pub credential: Credential,
    pub upstream: Upstream,
    /// Where the relay asks before each forward and reports after it. The
    /// relay keeps no budget of its own.
    pub host: HostLink,
    /// Models, betas, tools, fields, blocks and sources the session may use.
    pub policy: RequestPolicy,
    pub limits: Limits,
    pub clock: Arc<dyn Clock>,
}

impl RelayConfig {
    /// A relay whose host is a [`LocalBudget`] of `budget` requests: for
    /// tests and the test harness. The kernel uses [`RelayConfig::with_host`].
    pub fn new(
        name: &str,
        stand_in: StandIn,
        credential: Credential,
        upstream: Upstream,
        budget: u64,
        policy: RequestPolicy,
    ) -> Self {
        let host = HostLink::embedded(Arc::new(LocalBudget::new(budget)));
        Self::with_host(name, stand_in, credential, upstream, host, policy)
    }

    /// A relay that asks `host` before each forward.
    pub fn with_host(
        name: &str,
        stand_in: StandIn,
        credential: Credential,
        upstream: Upstream,
        host: HostLink,
        policy: RequestPolicy,
    ) -> Self {
        RelayConfig {
            name: name.to_string(),
            stand_in,
            credential,
            upstream,
            host,
            policy,
            limits: Limits::default(),
            clock: Arc::new(SystemClock),
        }
    }
}

impl std::fmt::Debug for RelayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayConfig")
            .field("name", &self.name)
            .field("stand_in", &self.stand_in)
            .field("credential", &self.credential)
            .field("upstream", &self.upstream)
            .field("host", &self.host)
            .field("policy", &self.policy)
            .field("limits", &self.limits)
            .finish()
    }
}

struct Shared {
    config: RelayConfig,
    log: Arc<dyn AccessLog>,
    /// The relay's own totals, for the final report.
    totals: Totals,
    /// Whether the final report has been sent. Asks and reports hold it for
    /// reading, the final report for writing, so nothing reaches the host
    /// after it and its in-flight count is exact.
    finished: RwLock<bool>,
    /// Whether the host has been told the credential expired.
    expiry_told: AtomicBool,
    active: AtomicUsize,
    busy_closers: BusyClosers,
    stop: AtomicBool,
}

#[derive(Debug, Default)]
struct Totals {
    asks: AtomicU64,
    yes: AtomicU64,
    no: AtomicU64,
    unanswered: AtomicU64,
    reported: AtomicU64,
}

impl Shared {
    fn read_finished(&self) -> RwLockReadGuard<'_, bool> {
        self.finished.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Ask the host, unless the relay has sent its final report.
    fn ask(&self, route: policy::Route) -> (u64, Decision) {
        let finished = self.read_finished();
        if *finished {
            return (0, Decision::Closed);
        }
        let (id, d) = self.config.host.0.ask(control_route(route));
        if id == 0 {
            return (0, d);
        }
        self.totals.asks.fetch_add(1, Ordering::SeqCst);
        let counter = match d {
            Decision::Answer(Answer::Yes) => &self.totals.yes,
            Decision::Answer(Answer::No(_)) => &self.totals.no,
            Decision::Unanswered | Decision::Closed => &self.totals.unanswered,
        };
        counter.fetch_add(1, Ordering::SeqCst);
        (id, d)
    }

    fn report(&self, id: u64, outcome: control::Outcome) {
        let finished = self.read_finished();
        if !*finished {
            self.config.host.0.report(&Report::request(id, outcome));
            self.totals.reported.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Tell the host, once in a launch, that the credential has expired.
    fn tell_expired(&self) {
        let finished = self.read_finished();
        if !*finished && !self.expiry_told.swap(true, Ordering::SeqCst) {
            self.config.host.0.refused_locally(&LocalRefusal {
                reason: LocalReason::CredentialExpired,
            });
        }
    }

    /// Send the final report, once. Waits for asks and reports in progress.
    fn finish(&self) {
        let mut finished = self.finished.write().unwrap_or_else(|p| p.into_inner());
        if *finished {
            return;
        }
        *finished = true;
        let t = &self.totals;
        let yes = t.yes.load(Ordering::SeqCst);
        let reported = t.reported.load(Ordering::SeqCst);
        self.config.host.0.finish(&FinalReport {
            unit: control::Unit::Requests,
            asks: t.asks.load(Ordering::SeqCst),
            yes,
            no: t.no.load(Ordering::SeqCst),
            unanswered: t.unanswered.load(Ordering::SeqCst),
            late_yes: 0,
            reported,
            in_flight: yes.saturating_sub(reported),
        });
    }
}

fn control_route(r: policy::Route) -> control::Route {
    match r {
        policy::Route::Messages => control::Route::Messages,
        policy::Route::CountTokens => control::Route::CountTokens,
        policy::Route::ModelsList => control::Route::ModelsList,
        policy::Route::ModelGet => control::Route::ModelGet,
        policy::Route::ChatCompletions => control::Route::ChatCompletions,
        policy::Route::Responses => control::Route::Responses,
    }
}

/// What the host is told of a request whose credential the upstream refused.
fn refused_outcome(status: u16) -> Option<control::Outcome> {
    UpstreamRefusal::from_status(status).map(|reason| control::Outcome::UpstreamRefused {
        reason,
        upstream_status: status,
        reset_at: None,
    })
}

/// What the host is told became of any other forwarded request.
fn report_outcome(fwd: &upstream::Forwarded) -> control::Outcome {
    use control::Outcome as C;
    match (fwd.outcome, fwd.upstream_status) {
        // What the agent was shown of the answer changes nothing here.
        (Outcome::Forwarded | Outcome::AnswerWithheld, Some(s)) => {
            C::Completed { upstream_status: s }
        }
        (Outcome::UpstreamTimeout, _) => C::UpstreamTimeout,
        (Outcome::ClientError, _) => C::ClientGone,
        (Outcome::ResponseTooLarge, _) => C::ResponseTooLarge,
        (_, s) => C::UpstreamError { upstream_status: s },
    }
}

/// The status and outcome for a request the relay did not forward because
/// of the host.
fn host_refusal(d: Decision) -> (u16, Outcome) {
    match d {
        Decision::Answer(Answer::No(NoReason::SessionBudget)) => (429, Outcome::SessionBudget),
        Decision::Answer(Answer::No(NoReason::DailyCap)) => (429, Outcome::DailyCap),
        Decision::Answer(Answer::No(NoReason::GateClosed)) => (503, Outcome::GateClosed),
        Decision::Answer(Answer::No(NoReason::Capacity)) => (503, Outcome::Capacity),
        Decision::Unanswered => (503, Outcome::HostUnanswered),
        Decision::Closed | Decision::Answer(Answer::Yes) => (503, Outcome::HostUnavailable),
    }
}

/// A bound relay that is not yet serving.
pub struct Relay {
    listener: TcpListener,
    shared: Arc<Shared>,
}

fn invalid(code: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, code)
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("config", &self.config)
            .field("totals", &self.totals)
            .field("active", &self.active)
            .field("stop", &self.stop)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay")
            .field("listener", &self.listener)
            .field("shared", &self.shared)
            .finish()
    }
}

impl std::fmt::Debug for RelayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayHandle")
            .field("addr", &self.addr)
            .field("shared", &self.shared)
            .finish_non_exhaustive()
    }
}

/// What a provider requires of a relay's configuration. See the crate
/// policy, section 3b.
fn check_provider(config: &RelayConfig) -> io::Result<()> {
    let p = config.policy.provider;
    if !p.credential_kinds().contains(&config.credential.kind()) {
        return Err(invalid("credential_kind_not_supported"));
    }
    if !p.has_betas() && !config.policy.betas.is_empty() {
        return Err(invalid("betas_not_supported"));
    }
    // One model and no fallback: the session uses the model it was given or
    // fails. An Anthropic value cannot be enrolled as an OpenAI key at all
    // (credential_kind_mismatch), so no second check is needed here.
    if p.one_model() && config.policy.models.len() != 1 {
        return Err(invalid("model_allowlist_not_one"));
    }
    Ok(())
}

impl Relay {
    /// Bind on `127.0.0.1` and an ephemeral port. Refuses an invalid name, a
    /// credential that has already expired, and a configuration its
    /// provider does not allow.
    pub fn bind(config: RelayConfig, log: Arc<dyn AccessLog>) -> io::Result<Relay> {
        Self::check(&config)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        Ok(Self::on(listener, config, log))
    }

    /// Serve on `listener`, a loopback listener the caller already holds:
    /// the kernel's reservation of the relay's port (section 3.5), so the
    /// port the session's profile names is the one the relay answers on,
    /// with no window in which another program could take it. Refuses what
    /// [`Relay::bind`] refuses, and a listener that is not on loopback.
    pub fn on_listener(
        listener: TcpListener,
        config: RelayConfig,
        log: Arc<dyn AccessLog>,
    ) -> io::Result<Relay> {
        Self::check(&config)?;
        if !listener.local_addr()?.ip().is_loopback() {
            return Err(invalid("listener_not_loopback"));
        }
        Ok(Self::on(listener, config, log))
    }

    fn on(listener: TcpListener, config: RelayConfig, log: Arc<dyn AccessLog>) -> Relay {
        Relay {
            listener,
            shared: Arc::new(Shared {
                config,
                log,
                totals: Totals::default(),
                finished: RwLock::new(false),
                expiry_told: AtomicBool::new(false),
                active: AtomicUsize::new(0),
                busy_closers: BusyClosers::default(),
                stop: AtomicBool::new(false),
            }),
        }
    }

    fn check(config: &RelayConfig) -> io::Result<()> {
        let name_ok = !config.name.is_empty()
            && config.name.len() <= 64
            && config
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        if !name_ok {
            return Err(invalid("relay_name_invalid"));
        }
        if config.credential.is_expired(config.clock.now()) {
            return Err(invalid("credential_expired"));
        }
        if config.policy.models.is_empty() {
            return Err(invalid("model_allowlist_empty"));
        }
        check_provider(config)?;
        if config.limits.max_connections == 0 {
            return Err(invalid("max_connections_zero"));
        }
        Ok(())
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Serve on a background thread.
    pub fn spawn(self) -> io::Result<RelayHandle> {
        let addr = self.local_addr()?;
        let shared = self.shared.clone();
        let thread = std::thread::Builder::new()
            .name("mitzo-relay-accept".into())
            .spawn(move || self.serve())?;
        Ok(RelayHandle {
            addr,
            shared,
            thread: Some(thread),
        })
    }

    /// Serve on this thread until stopped.
    pub fn serve(self) {
        for conn in self.listener.incoming() {
            if self.shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(sock) = conn else {
                // Typically descriptor exhaustion; back off instead of spinning.
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            let shared = self.shared.clone();
            let prior = shared.active.fetch_add(1, Ordering::SeqCst);
            let guard = ActiveGuard(shared.clone());
            if prior >= shared.config.limits.max_connections {
                let mut sock = sock;
                let mut rec = AccessRecord::new();
                let _ = sock.set_write_timeout(Some(Duration::from_secs(1)));
                refuse(
                    shared.config.policy.provider,
                    &mut sock,
                    &mut rec,
                    503,
                    Outcome::Busy,
                );
                shared.log.record(&shared.config.name, &rec);
                drop(guard);
                shared.busy_closers.close(sock);
                continue;
            }
            let spawned = std::thread::Builder::new()
                .name("mitzo-relay-conn".into())
                .spawn(move || {
                    let _guard = guard;
                    let mut sock = sock;
                    let rec = handle(&mut sock, &shared);
                    shared.log.record(&shared.config.name, &rec);
                    close_gracefully(sock);
                });
            if spawned.is_err() {
                // The closure (and its guard and socket) was dropped; the
                // client sees a closed connection.
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

struct ActiveGuard(Arc<Shared>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A serving relay. Dropping it stops accepting new connections.
pub struct RelayHandle {
    addr: SocketAddr,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl RelayHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Asks the host answered yes so far: requests forwarded or being
    /// forwarded.
    pub fn forwarded(&self) -> u64 {
        self.shared.totals.yes.load(Ordering::SeqCst)
    }

    /// Stop accepting, wait for the accept loop to end, and send the host the
    /// final report. Requests already in progress run to their own limits,
    /// but ask and report nothing more: the final report counts them as in
    /// flight.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // The final report waits for asks in progress, and an ask may be
        // waiting for a host that is itself waiting for this relay to stop.
        self.shared.config.host.0.closing();
        self.shared.finish();
    }
}

impl Drop for RelayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

fn error_type(status: u16) -> &'static str {
    match status {
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        408 => "timeout_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        529 => "overloaded_error",
        500..=599 => "api_error",
        _ => "invalid_request_error",
    }
}

/// Send a relay refusal. The body is a provider-shaped error naming only the
/// fixed outcome code; `x-should-retry: false` stops SDK retries.
fn refuse(
    p: Provider,
    sock: &mut TcpStream,
    rec: &mut AccessRecord,
    status: u16,
    outcome: Outcome,
) {
    refuse_named(p, sock, rec, status, outcome, None);
}

/// A refusal that also tells the agent which item caused it (an identifier
/// already checked by [`policy::echoable`]). The item goes only to the agent
/// that sent it; the access log keeps the fixed outcome code.
fn refuse_named(
    p: Provider,
    sock: &mut TcpStream,
    rec: &mut AccessRecord,
    status: u16,
    outcome: Outcome,
    item: Option<String>,
) {
    let message = match &item {
        Some(i) => format!("mitzo-relay refused the request: {} ({i})", outcome.code()),
        None => format!("mitzo-relay refused the request: {}", outcome.code()),
    };
    send_error(p, sock, rec, status, outcome, &message, false);
}

/// Answer in the provider's place, with its own status, an error it sent and
/// the agent may not read (crate policy, section 3c). Unlike a refusal of the
/// relay's, it does not tell the agent whether to try again: that follows from
/// the status, as it would have from the provider's answer.
fn replace_answer(
    p: Provider,
    sock: &mut TcpStream,
    rec: &mut AccessRecord,
    status: u16,
    outcome: Outcome,
) {
    let message = match outcome {
        Outcome::CredentialRefused => "the provider refused the credential",
        _ => "the provider answered with an error whose text mitzo-relay did not pass on",
    };
    let message = format!("{message}: {}", outcome.code());
    send_error(p, sock, rec, status, outcome, &message, true);
}

/// Send the agent an error of the relay's own, in the provider's error shape.
fn send_error(
    p: Provider,
    sock: &mut TcpStream,
    rec: &mut AccessRecord,
    status: u16,
    outcome: Outcome,
    message: &str,
    may_retry: bool,
) {
    // In the provider's own error shape, so its clients read the refusal.
    // `code` carries the typed reason for clients that branch on it.
    let body = match p {
        Provider::AnthropicMessages => serde_json::json!({
            "type": "error",
            "error": {"type": error_type(status), "message": message},
        }),
        // Chat Completions and Responses share OpenAI's error envelope.
        Provider::OpenAiChat | Provider::OpenAiResponses => serde_json::json!({
            "error": {
                "message": message,
                "type": error_type(status),
                "param": null,
                "code": outcome.code(),
            },
        }),
    }
    .to_string();
    let retry = if may_retry {
        ""
    } else {
        "x-should-retry: false\r\n"
    };
    let resp = format!(
        "HTTP/1.1 {} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{retry}connection: close\r\n\r\n{}",
        status,
        reason(status),
        body.len(),
        body
    );
    rec.status = status;
    rec.outcome = outcome;
    if sock
        .write_all(resp.as_bytes())
        .and_then(|_| sock.flush())
        .is_ok()
    {
        rec.response_bytes = resp.len() as u64;
    }
}

fn read_error(p: Provider, sock: &mut TcpStream, rec: &mut AccessRecord, e: ReadError, body: bool) {
    match e {
        ReadError::Malformed => refuse(p, sock, rec, 400, Outcome::BadRequest),
        ReadError::TooLarge if body => refuse(p, sock, rec, 413, Outcome::RequestTooLarge),
        ReadError::TooLarge => refuse(p, sock, rec, 400, Outcome::BadRequest),
        ReadError::Timeout => refuse(p, sock, rec, 408, Outcome::ClientTimeout),
        ReadError::Io => rec.outcome = Outcome::ClientError,
    }
}

/// Check the agent's authentication headers. At least one must be present,
/// and every one present must carry the stand-in.
fn authenticated(head: &http::RequestHead, stand_in: &StandIn) -> bool {
    let mut seen = 0;
    let mut ok = true;
    for v in head.all("authorization") {
        seen += 1;
        let presented = match v.split_once(' ') {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("bearer") => rest.trim().as_bytes(),
            _ => b"".as_slice(),
        };
        ok &= stand_in.matches(presented);
    }
    for v in head.all("x-api-key") {
        seen += 1;
        ok &= stand_in.matches(v.as_bytes());
    }
    seen > 0 && ok
}

/// Longest a closing connection is drained, from the moment it starts.
pub(crate) const CLOSE_DRAIN_DEADLINE: Duration = Duration::from_secs(1);
/// Most bytes drained from a closing connection.
const CLOSE_DRAIN_BYTES: usize = 1024 * 1024;
/// Most busy refusals being drained at once; beyond this they are dropped.
const MAX_BUSY_CLOSERS: usize = 4;

/// Half-close and discard unread request data for at most
/// [`CLOSE_DRAIN_DEADLINE`] and [`CLOSE_DRAIN_BYTES`], so a refusal sent
/// before the body was read is not lost to a connection reset. A client
/// trickling bytes cannot extend it.
pub(crate) fn close_gracefully(mut sock: TcpStream) {
    use std::io::Read;
    let deadline = Instant::now() + CLOSE_DRAIN_DEADLINE;
    let _ = sock.shutdown(std::net::Shutdown::Write);
    let mut sink = [0u8; 8192];
    let mut drained = 0usize;
    while drained < CLOSE_DRAIN_BYTES {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || sock.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        match sock.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained += n,
        }
    }
}

/// The connections refused because a relay is busy that are being drained.
#[derive(Default)]
pub(crate) struct BusyClosers(Arc<AtomicUsize>);

impl BusyClosers {
    /// Close `sock` gracefully off the accept thread, with at most
    /// [`MAX_BUSY_CLOSERS`] such threads at once. Beyond that, or if no
    /// thread can start, the socket drops.
    pub(crate) fn close(&self, sock: TcpStream) {
        let prior = self.0.fetch_add(1, Ordering::SeqCst);
        let guard = CloserGuard(self.0.clone());
        if prior < MAX_BUSY_CLOSERS {
            let _ = std::thread::Builder::new()
                .name("mitzo-relay-busy".into())
                .spawn(move || {
                    let _guard = guard;
                    close_gracefully(sock);
                });
        }
    }
}

struct CloserGuard(Arc<AtomicUsize>);

impl Drop for CloserGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle(sock: &mut TcpStream, shared: &Shared) -> AccessRecord {
    let cfg = &shared.config;
    let p = cfg.policy.provider;
    let limits = &cfg.limits;
    let started = Instant::now();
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
        deadline: started + limits.request_read_timeout,
    });

    let head = match http::read_head(&mut reader, limits.max_head_bytes, limits.max_headers) {
        Ok(h) => h,
        Err(e) => {
            read_error(p, sock, &mut rec, e, false);
            return rec;
        }
    };
    rec.method = method_label(&head.method);
    rec.request_bytes = head.bytes as u64;

    if head.method == "CONNECT" {
        refuse(p, sock, &mut rec, 405, Outcome::ConnectRefused);
        return rec;
    }
    if policy::target_form(&head.target) == TargetForm::NotOrigin {
        refuse(p, sock, &mut rec, 403, Outcome::NotOriginForm);
        return rec;
    }
    if !authenticated(&head, &cfg.stand_in) {
        refuse(p, sock, &mut rec, 401, Outcome::Unauthenticated);
        return rec;
    }
    let Some(route) = p.classify(&head.method, &head.target) else {
        refuse(p, sock, &mut rec, 403, Outcome::NotAllowlisted);
        return rec;
    };
    rec.path = route.label();

    // Header allowlists, checked before the body is read. Every header must be
    // one the relay consumes or one the policy forwards.
    let unlisted_header = head.headers.iter().find(|(n, _)| !cfg.policy.header_ok(n));
    if let Some((name, _)) = unlisted_header {
        let item = policy::echoable(name);
        refuse_named(p, sock, &mut rec, 403, Outcome::HeaderNotAllowed, item);
        return rec;
    }
    if let Some(beta) = cfg.policy.first_unlisted_beta(head.all("anthropic-beta")) {
        let item = policy::echoable(beta);
        refuse_named(p, sock, &mut rec, 403, Outcome::BetaNotAllowed, item);
        return rec;
    }

    let framing = match http::framing(&head, limits.max_request_body) {
        Ok(f) => f,
        Err(e) => {
            read_error(p, sock, &mut rec, e, true);
            return rec;
        }
    };
    // Honour `expect: 100-continue` only once the request has passed every
    // check that does not need its body; refuse any other expectation.
    let mut expects = head.all("expect");
    match (expects.next(), expects.next()) {
        (None, _) => {}
        (Some(v), None) if v.eq_ignore_ascii_case("100-continue") => {
            if sock.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").is_err() {
                rec.outcome = Outcome::ClientError;
                return rec;
            }
        }
        _ => {
            refuse(p, sock, &mut rec, 400, Outcome::BadRequest);
            return rec;
        }
    }
    let body = match http::read_body(&mut reader, framing, limits.max_request_body) {
        Ok(b) => b,
        Err(e) => {
            read_error(p, sock, &mut rec, e, true);
            return rec;
        }
    };
    rec.request_bytes += body.len() as u64;

    if route.has_message_body()
        && let Err(r) = policy::check_body(&cfg.policy, &body)
    {
        let (status, outcome) = match r.kind {
            BodyRefusal::Malformed => (400, Outcome::BadRequest),
            BodyRefusal::ModelNotAllowed => (403, Outcome::ModelNotAllowed),
            BodyRefusal::FieldNotAllowed => (403, Outcome::FieldNotAllowed),
            BodyRefusal::ToolNotAllowed => (403, Outcome::ToolNotAllowed),
            BodyRefusal::BlockNotAllowed => (403, Outcome::BlockNotAllowed),
            BodyRefusal::SourceNotAllowed => (403, Outcome::SourceNotAllowed),
            BodyRefusal::ValueNotAllowed => (403, Outcome::ValueNotAllowed),
        };
        refuse_named(p, sock, &mut rec, status, outcome, r.item);
        return rec;
    }
    // Checked before asking, so an expired credential spends no count.
    if cfg.credential.is_expired(cfg.clock.now()) {
        shared.tell_expired();
        refuse(p, sock, &mut rec, 503, Outcome::CredentialExpired);
        return rec;
    }
    let (id, decision) = shared.ask(route);
    if decision != Decision::Answer(Answer::Yes) {
        let (status, outcome) = host_refusal(decision);
        refuse(p, sock, &mut rec, status, outcome);
        return rec;
    }

    let mut reported = false;
    let fwd = upstream::forward(
        sock,
        &head,
        &head.target,
        &body,
        &cfg.upstream,
        &cfg.credential,
        limits,
        started,
        // A refused credential is reported before the agent sees any of the
        // refusal. The agent ends its turn on it, and the session may then
        // stop, and this relay with it: a report made after the response
        // could come after the final report, and be lost.
        |status| {
            if let Some(outcome) = refused_outcome(status) {
                shared.report(id, outcome);
                reported = true;
            }
        },
    );
    rec.upstream_status = fwd.upstream_status;
    if !reported {
        shared.report(id, report_outcome(&fwd));
    }
    if fwd.response_bytes == 0 && fwd.outcome != Outcome::Forwarded {
        // Nothing reached the agent yet, so it can still get a clean refusal,
        // or the provider's status with a text of the relay's own.
        let send = if fwd.upstream_status == Some(fwd.status_to_agent) {
            replace_answer
        } else {
            refuse
        };
        send(p, sock, &mut rec, fwd.status_to_agent, fwd.outcome);
    } else {
        rec.status = fwd.status_to_agent;
        rec.outcome = fwd.outcome;
        rec.response_bytes = fwd.response_bytes;
    }
    rec
}
