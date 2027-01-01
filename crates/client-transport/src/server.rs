//! The server: one Unix-domain socket, a thread for each connection and one
//! for each subscription.
//!
//! What it promises:
//!
//! - **Who is calling is the connection's.** Nothing but
//!   `caller.authenticate` is read before it succeeds, and a failure says
//!   `unauthenticated` and nothing else (section 3.6, step 1). A connection
//!   authenticates once.
//! - **A command's answer is the service's.** The server decodes and checks
//!   the params against the schema (step 2), then hands them to the
//!   [`Service`], which admits the command and returns only once its record
//!   is durable. The server writes nothing of its own.
//! - **Going away changes nothing.** A closed connection ends its
//!   subscriptions and nothing else: the server never sends the service a
//!   command on a client's behalf. A provider's connection is the exception:
//!   the service is told it is gone (row 29).
//! - **A provider that breaks the protocol is not answered.** The service
//!   hears what it broke, and the connection closes (section 3.7).
//! - **A subscriber never slows the kernel.** Events come from the
//!   [`Hub`]'s bounded buffers on the subscription's own thread; a slow
//!   client is dropped by the hub (`event.end {lagged}`), not waited for.
//! - **Failures are visible.** Every unexpected failure is reported through
//!   the diagnostics callback with a stable stage and code, without content
//!   or credentials.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mitzo_client_events::hub::Delivery;
use mitzo_client_events::{Filter, Hub, Name, ReadRequest, SubscribeRequest, Subscription};
use serde::Serialize;
use serde_json::{Value, json};

use crate::account::{
    self, AddKeyParams, AddKeyRefusal, AddKeyRefusalCode, AddKeyResult, ChangeKeyRefusal,
    ChangeKeyRefusalCode, RemoveKeyParams, RemoveKeyResult, ReplaceKeyParams, ReplaceKeyResult,
};
use crate::closer::{Closer, Steps};
use crate::frame::{self, Line};
use crate::ids::GeneralId;
use crate::provider::{
    self, NotApplied, ProviderAck, ProviderLink, ProviderMessage, ProviderService, Received,
};
use crate::rpc::{self, BadRequest, Request, RequestId};
use crate::state::{StateRequest, StateResult};
use crate::wipe::{Wiped, WipingReader};
use crate::wire::{
    AuthenticateParams, AuthenticateResult, CallerName, CallerRefusal, CallerRefusalCode,
    CommandParams, CommandRefusal, CommandRefusalCode, CommandResult, EndReason, EventBatch,
    EventEnd, FailingReason, KernelFailing, ReadParams, ReadRefusal, ReadResult, SubscribeParams,
    SubscribeResult, UnsubscribeParams, UnsubscribeResult, check_filter, check_filter_json, method,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Which credential a connection authenticated with, so that removing it
/// closes the connection. Opaque to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CredentialKey(pub u64);

/// A successful authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authenticated {
    /// The credential it used.
    pub credential: CredentialKey,
    /// The installation's owner.
    pub owner: GeneralId,
    /// The current store generation.
    pub generation: u64,
}

/// What the server needs from the kernel.
pub trait Service: Send + Sync + 'static {
    /// Checks a caller's credential. `None` for an unknown caller or a wrong
    /// credential; the server tells the client nothing more.
    fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated>;

    /// Admits a command from an authenticated caller (section 3.6, steps 3
    /// to 10; step 2's schema check is the server's). Returns a receipt only
    /// once its record is durable.
    fn command(
        &self,
        caller: &CallerName,
        params: CommandParams,
    ) -> Result<CommandResult, CommandRefusal>;

    /// Answers a current-state read (kernel note revision 21, section
    /// 3.12) under the read rules. The result's cursor is an event the log
    /// holds, at or before the step the answer was computed at, so a
    /// subscription after it misses nothing.
    fn state(&self, caller: &CallerName, request: StateRequest)
    -> Result<StateResult, ReadRefusal>;

    /// Adds an API key (kernel note revision 24, section 4.3, `ENROL-key`).
    /// The server calls it for the owner only. The outcome is what the
    /// custodian's write came to: once the key is saved, nothing that
    /// follows is a refusal. A service that keeps no accounts saves nothing
    /// and says so.
    fn add_key(&self, params: AddKeyParams) -> Result<AddKeyResult, AddKeyRefusal> {
        drop(params);
        Err(AddKeyRefusal::bare(AddKeyRefusalCode::StoreFailed))
    }

    /// Puts a new API key under an account, in place of the credential the
    /// params name (kernel note revision 26, section 4.3, `ENROL-change`).
    /// As for [`add_key`](Self::add_key): for the owner only, the write
    /// decides, and a service that keeps no accounts changes nothing.
    fn replace_key(&self, params: ReplaceKeyParams) -> Result<ReplaceKeyResult, ChangeKeyRefusal> {
        drop(params);
        Err(ChangeKeyRefusal::bare(ChangeKeyRefusalCode::StoreFailed))
    }

    /// Removes the account whose credential the params name, as for
    /// [`replace_key`](Self::replace_key).
    fn remove_key(&self, params: RemoveKeyParams) -> Result<RemoveKeyResult, ChangeKeyRefusal> {
        drop(params);
        Err(ChangeKeyRefusal::bare(ChangeKeyRefusalCode::StoreFailed))
    }

    /// The provider side, if this service has one. Without it a connection
    /// that authenticates as a provider can only send commands.
    fn providers(&self) -> Option<&dyn ProviderService> {
        None
    }
}

/// An unexpected failure, for the kernel's diagnostics. Carries no content
/// and no credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The failing stage, for example `connection_read`.
    pub stage: &'static str,
    /// A stable code, for example `line_too_long`.
    pub code: &'static str,
    /// The connection, numbered by the server; 0 for the listener.
    pub connection: u64,
    /// What went wrong.
    pub detail: String,
}

/// Where diagnostics go.
pub type DiagnosticSink = Arc<dyn Fn(Diagnostic) + Send + Sync>;

/// The server's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerConfig {
    /// The longest line read, in bytes, not counting its `\n`.
    pub max_line: usize,
    /// How long a write to a client may block before the connection is
    /// closed.
    pub write_timeout: Duration,
    /// How often a subscription's thread looks for an unsubscribe or a
    /// closed connection while no events arrive, and a connection's own
    /// thread for a close while nothing arrives to read.
    pub poll: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            max_line: 4 * 1024 * 1024,
            write_timeout: Duration::from_secs(30),
            poll: Duration::from_millis(200),
        }
    }
}

#[derive(Debug)]
struct Writer {
    stream: Mutex<UnixStream>,
}

impl Writer {
    fn send(&self, msg: &Value) -> io::Result<()> {
        frame::write_line(&mut *lock(&self.stream), msg)
    }
}

#[derive(Debug)]
struct SubHandle {
    stop: Arc<AtomicBool>,
}

/// A connection's revocation gate. [`Server::revoke_credential`] sets
/// `revoked` first, then takes `running`'s write side, which waits for a
/// request in progress. A request takes `running`'s read side and only then
/// reads `revoked`, so a request that starts after a revocation began is
/// refused, and one already running finishes before the revocation returns.
#[derive(Debug, Default)]
struct Gate {
    revoked: AtomicBool,
    running: RwLock<()>,
}

#[derive(Debug)]
struct Conn {
    /// Closes the connection from outside its thread.
    closer: Arc<Closer>,
    writer: Arc<Writer>,
    credential: Option<CredentialKey>,
    /// The connection's revocation gate.
    revoked: Arc<Gate>,
    subs: HashMap<GeneralId, SubHandle>,
    next_sub: u64,
}

struct Inner {
    service: Arc<dyn Service>,
    hub: Hub,
    config: ServerConfig,
    diag: DiagnosticSink,
    path: Mutex<Option<PathBuf>>,
    conns: Mutex<HashMap<u64, Conn>>,
    next_conn: AtomicU64,
    stopping: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Inner {
    fn report(&self, stage: &'static str, code: &'static str, connection: u64, detail: String) {
        (self.diag)(Diagnostic {
            stage,
            code,
            connection,
            detail,
        });
    }

    fn close_conn(&self, id: u64) {
        if let Some(c) = lock(&self.conns).get(&id) {
            self.closed(id, c.closer.close());
        }
    }

    /// Reports a close that failed.
    fn closed(&self, id: u64, result: io::Result<()>) {
        if let Err(e) = result {
            self.report("connection_close", "shutdown_failed", id, e.to_string());
        }
    }
}

/// The transport's server. Dropping it does not stop it; call
/// [`Server::shutdown`].
#[derive(Clone)]
pub struct Server {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("path", &self.path())
            .field("connections", &self.connection_count())
            .finish()
    }
}

impl Server {
    /// Binds the socket at `path` and starts accepting. The path must not
    /// exist: the daemon removes a stale socket once it holds its data
    /// directory's lock. The socket is made readable and writable by its
    /// owner only; the directory that holds it must be the owner's alone, so
    /// that the moment between bind and that change exposes nothing.
    pub fn bind(
        path: &Path,
        service: Arc<dyn Service>,
        hub: Hub,
        config: ServerConfig,
        diag: DiagnosticSink,
    ) -> io::Result<Self> {
        let server = Self::new(service, hub, config, diag);
        server.listen(path)?;
        Ok(server)
    }

    /// A server that is not listening yet: [`Server::listen`] binds its
    /// socket, and [`Server::attach`] serves a connected stream.
    pub fn new(
        service: Arc<dyn Service>,
        hub: Hub,
        config: ServerConfig,
        diag: DiagnosticSink,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                service,
                hub,
                config,
                diag,
                path: Mutex::new(None),
                conns: Mutex::new(HashMap::new()),
                next_conn: AtomicU64::new(1),
                stopping: AtomicBool::new(false),
                threads: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Binds the socket at `path` and starts accepting (see
    /// [`Server::bind`]). A server listens on one socket.
    pub fn listen(&self, path: &Path) -> io::Result<()> {
        let mut slot = lock(&self.inner.path);
        if slot.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "the server is already listening",
            ));
        }
        let listener = UnixListener::bind(path)?;
        // The accept loop polls; a listener that cannot be made non-blocking
        // would accept nothing, so that fails here, where the caller can act.
        let ready = listener
            .set_nonblocking(true)
            .and_then(|()| std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)));
        if let Err(e) = ready {
            if let Err(r) = std::fs::remove_file(path) {
                self.inner
                    .report("listen", "socket_remove_failed", 0, r.to_string());
            }
            return Err(e);
        }
        *slot = Some(path.to_owned());
        drop(slot);
        let acc = Arc::clone(&self.inner);
        let t = thread::Builder::new()
            .name("transport-accept".into())
            .spawn(move || accept_loop(&acc, &listener))?;
        lock(&self.inner.threads).push(t);
        Ok(())
    }

    /// Serves one already connected stream, as if it had been accepted.
    /// For a caller in the same process, and for tests where binding a
    /// socket is not possible.
    pub fn attach(&self, stream: UnixStream) -> io::Result<()> {
        if self.inner.stopping.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "the server is shutting down",
            ));
        }
        let id = self.inner.next_conn.fetch_add(1, Ordering::SeqCst);
        start_conn(&self.inner, id, stream)
    }

    /// The socket's path, once listening.
    pub fn path(&self) -> Option<PathBuf> {
        lock(&self.inner.path).clone()
    }

    /// Open connections.
    pub fn connection_count(&self) -> usize {
        lock(&self.inner.conns).len()
    }

    /// Closes every connection that authenticated with `key`. Remove the
    /// credential from the store first: authenticating and recording the
    /// key happen under one lock, so a connection either authenticated
    /// before (and is closed here) or is refused.
    ///
    /// When this returns, no request of those connections is running and
    /// none can start: a request still buffered or queued on the socket is
    /// refused `unauthenticated`, never handed to the service. The
    /// connections' own threads end, and a provider's service hears that it
    /// is lost, within [`ServerConfig::poll`] of it.
    pub fn revoke_credential(&self, key: CredentialKey) {
        let hit: Vec<(u64, Arc<Gate>, Arc<Closer>)> = {
            let conns = lock(&self.inner.conns);
            conns
                .iter()
                .filter(|(_, c)| c.credential == Some(key))
                .map(|(id, c)| {
                    // Refused from now on, before waiting for what runs.
                    c.revoked.revoked.store(true, Ordering::SeqCst);
                    (*id, Arc::clone(&c.revoked), Arc::clone(&c.closer))
                })
                .collect()
        };
        for (id, gate, closer) in hit {
            // Waits for a running request of this connection to finish.
            drop(gate.running.write().unwrap_or_else(PoisonError::into_inner));
            self.inner.closed(id, closer.close());
        }
    }

    /// Tells every authenticated connection `kernel.failing {storage}`
    /// (section 3.10). An unauthenticated one learns nothing (step 1). The
    /// kernel records nothing of it and exits next.
    pub fn kernel_failing(&self) {
        let msg = rpc::notification(
            method::KERNEL_FAILING,
            to_value(&KernelFailing {
                reason: FailingReason::Storage,
            }),
        );
        let writers: Vec<(u64, Arc<Writer>)> = lock(&self.inner.conns)
            .iter()
            .filter(|(_, c)| c.credential.is_some())
            .map(|(id, c)| (*id, Arc::clone(&c.writer)))
            .collect();
        for (id, w) in writers {
            if let Err(e) = w.send(&msg) {
                self.inner
                    .report("kernel_failing", "write_failed", id, e.to_string());
            }
        }
    }

    /// Stops accepting, waits up to `grace` for subscriptions to finish
    /// (after the hub's own shutdown they end with `event.end {shutdown}`),
    /// then closes every connection and removes the socket.
    pub fn shutdown(&self, grace: Duration) {
        if self.inner.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        // The accept loop polls `stopping`; nothing needs waking.
        let path = self.path();
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline
            && lock(&self.inner.conns).values().any(|c| !c.subs.is_empty())
        {
            thread::sleep(Duration::from_millis(10));
        }
        for (id, c) in lock(&self.inner.conns).iter() {
            self.inner.closed(*id, c.closer.close());
        }
        let threads: Vec<_> = lock(&self.inner.threads).drain(..).collect();
        for t in threads {
            if t.join().is_err() {
                self.inner
                    .report("shutdown", "thread_panicked", 0, String::new());
            }
        }
        if let Some(p) = &path
            && let Err(e) = std::fs::remove_file(p)
            && e.kind() != io::ErrorKind::NotFound
        {
            self.inner
                .report("shutdown", "socket_remove_failed", 0, e.to_string());
        }
    }
}

fn to_value(v: &impl Serialize) -> Value {
    serde_json::to_value(v).unwrap_or_else(|e| unreachable!("wire types encode: {e}"))
}

/// Accepts until the server stops. The listener does not block (`listen`
/// made it so), so the loop
/// sees `stopping` within one poll, whatever happened to the socket file.
fn accept_loop(inner: &Arc<Inner>, listener: &UnixListener) {
    while !inner.stopping.load(Ordering::SeqCst) {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(inner.config.poll);
                continue;
            }
            Err(e) => {
                inner.report("accept", "accept_failed", 0, e.to_string());
                // A persistent error must not spin.
                thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        // An accepted stream inherits nothing it needs from the listener;
        // the connection's reads block.
        if let Err(e) = stream.set_nonblocking(false) {
            inner.report("accept", "blocking_failed", 0, e.to_string());
            continue;
        }
        let id = inner.next_conn.fetch_add(1, Ordering::SeqCst);
        if let Err(e) = start_conn(inner, id, stream) {
            inner.report("accept", "connection_setup_failed", id, e.to_string());
        }
    }
}

fn start_conn(inner: &Arc<Inner>, id: u64, stream: UnixStream) -> io::Result<()> {
    stream.set_write_timeout(Some(inner.config.write_timeout))?;
    let closer = Arc::new(Closer::new(stream.try_clone()?));
    let writer = Arc::new(Writer {
        stream: Mutex::new(stream.try_clone()?),
    });
    let steps = Steps::new(stream, Arc::clone(&closer), inner.config.poll)?;
    let revoked = Arc::new(Gate::default());
    // Checked, registered and spawned under the connections lock: shutdown
    // sets `stopping` and then closes every registered connection under the
    // same lock, so a connection either is refused here or is closed there,
    // and its thread is in `threads` before shutdown drains them.
    let mut conns = lock(&inner.conns);
    if inner.stopping.load(Ordering::SeqCst) {
        drop(conns);
        inner.closed(id, closer.finish());
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "the server is shutting down",
        ));
    }
    conns.insert(
        id,
        Conn {
            closer,
            writer: Arc::clone(&writer),
            credential: None,
            revoked: Arc::clone(&revoked),
            subs: HashMap::new(),
            next_sub: 1,
        },
    );
    let me = Arc::clone(inner);
    let spawned = thread::Builder::new()
        .name(format!("transport-conn-{id}"))
        .spawn(move || {
            run_conn(&me, id, steps, &writer, revoked);
            end_conn(&me, id);
        });
    match spawned {
        Ok(t) => {
            let mut threads = lock(&inner.threads);
            threads.retain(|t| !t.is_finished());
            threads.push(t);
            Ok(())
        }
        Err(e) => {
            drop(conns);
            end_conn(inner, id);
            Err(e)
        }
    }
}

/// Forgets a connection that nothing reads any more.
fn end_conn(inner: &Inner, id: u64) {
    if let Some(c) = lock(&inner.conns).remove(&id) {
        for s in c.subs.values() {
            s.stop.store(true, Ordering::SeqCst);
        }
        inner.closed(id, c.closer.finish());
    }
}

/// Per-connection state on its own thread.
struct Session {
    id: u64,
    caller: Option<CallerName>,
    /// The connection's revocation gate (see [`Gate`]).
    revoked: Arc<Gate>,
    /// A provider's connection: its link to the service.
    linked: Option<Linked>,
}

/// What to do with a line that was read.
enum Outcome {
    /// Write this answer.
    Answer(Value),
    /// The answer is already written (a subscription's result).
    Written,
    /// Close the connection with no answer.
    Close,
}

/// A provider's connection, from the service's `connected` to its `lost`.
/// Dropped when the connection's thread ends, however it ends.
struct Linked {
    inner: Arc<Inner>,
    name: Name,
    link: ProviderLink,
    writer: Option<JoinHandle<()>>,
}

impl Linked {
    /// Tells the service. The writer is not running yet, so what the service
    /// sends meanwhile waits until the authentication is answered.
    fn connect(
        inner: &Arc<Inner>,
        name: &Name,
        link: ProviderLink,
        service: &dyn ProviderService,
    ) -> Result<Self, NotApplied> {
        service.connected(name, link.clone())?;
        Ok(Self {
            inner: Arc::clone(inner),
            name: name.clone(),
            link,
            writer: None,
        })
    }

    /// Starts writing what the service sends, once the authentication's
    /// answer is written.
    fn start(&mut self, writer: &Arc<Writer>) -> io::Result<()> {
        if self.writer.is_some() {
            return Ok(());
        }
        let (inner, name) = (Arc::clone(&self.inner), self.name.clone());
        let (link, writer) = (self.link.clone(), Arc::clone(writer));
        let t = thread::Builder::new()
            .name(format!("transport-provider-{}", link.connection()))
            .spawn(move || run_link(&inner, &name, &link, &writer))?;
        self.writer = Some(t);
        Ok(())
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        let id = self.link.connection();
        close_link(&self.inner, &self.link);
        if let Some(t) = self.writer.take()
            && t.join().is_err()
        {
            self.inner
                .report("provider", "thread_panicked", id, String::new());
        }
        if let Some(p) = self.inner.service.providers() {
            p.lost(&self.name, id);
        }
    }
}

fn close_link(inner: &Inner, link: &ProviderLink) {
    inner.closed(link.connection(), link.close());
}

/// Writes the service's requests to a provider until its link closes.
fn run_link(inner: &Inner, name: &Name, link: &ProviderLink, writer: &Writer) {
    while let Some(request) = link.next() {
        if let Err(e) = writer.send(&request.notification()) {
            // A connection that is already closing is not a failure.
            if !link.is_closed() {
                inner.report(
                    "connection_write",
                    "write_failed",
                    link.connection(),
                    e.to_string(),
                );
            }
            close_link(inner, link);
            return;
        }
        if link.written()
            && let Some(p) = inner.service.providers()
        {
            p.ready(name, link.connection());
        }
    }
}

fn run_conn(inner: &Arc<Inner>, id: u64, steps: Steps, writer: &Arc<Writer>, revoked: Arc<Gate>) {
    let mut reader = WipingReader::new(steps);
    let mut session = Session {
        id,
        caller: None,
        revoked,
        linked: None,
    };
    loop {
        let line = match frame::read_line(&mut reader, inner.config.max_line) {
            Ok(Line::Line(l)) => l,
            Ok(Line::Closed) => return,
            Ok(Line::TooLong) => {
                inner.report(
                    "connection_read",
                    "line_too_long",
                    id,
                    format!("a line passed {} bytes; closing", inner.config.max_line),
                );
                if let Some(l) = &session.linked {
                    let violation = ProviderMessage::Invalid {
                        op: None,
                        detail: "a line over the bound",
                    };
                    // Never answered: the connection closes either way.
                    let _closed =
                        provider_message(inner, l, &session.revoked, &Value::Null, violation);
                }
                return;
            }
            Err(e) => {
                // A client that goes away mid-message is not a kernel fault,
                // but it is reported: its command was never read.
                inner.report("connection_read", "read_failed", id, e.to_string());
                return;
            }
        };
        let request = match &session.linked {
            None => rpc::parse_request(&line),
            Some(l) => match provider::receive(&line) {
                Received::Ordinary(r) => r,
                Received::Provider(rid, message) => {
                    match provider_message(inner, l, &session.revoked, &rid, message) {
                        Some(answer) => {
                            if send_answer(inner, writer, id, &answer).is_err() {
                                return;
                            }
                            continue;
                        }
                        None => return,
                    }
                }
            },
        };
        let outcome = match request {
            Err(BadRequest::Parse) => Outcome::Answer(rpc::parse_error()),
            Err(BadRequest::Invalid { id: rid, why }) => Outcome::Answer(match session.caller {
                None => caller_refusal(&rid, CallerRefusalCode::Unauthenticated),
                Some(_) => command_refusal(
                    &rid,
                    CommandRefusal {
                        code: CommandRefusalCode::Invalid,
                        detail: Some(why.into()),
                    },
                ),
            }),
            Ok(req) if req.method == method::AUTHENTICATE => authenticate(inner, &mut session, req),
            Ok(req) if req.method == account::ADD_KEY => Outcome::Answer(change_account(
                &session,
                req,
                |p| AddKeyParams::decode(p).and_then(|p| inner.service.add_key(p)),
                AddKeyRefusal::bare(AddKeyRefusalCode::Forbidden),
            )),
            Ok(req) if req.method == account::REPLACE_KEY => Outcome::Answer(change_account(
                &session,
                req,
                |p| ReplaceKeyParams::decode(p).and_then(|p| inner.service.replace_key(p)),
                ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Forbidden),
            )),
            Ok(req) if req.method == account::REMOVE_KEY => Outcome::Answer(change_account(
                &session,
                req,
                |p| RemoveKeyParams::decode(p).and_then(|p| inner.service.remove_key(p)),
                ChangeKeyRefusal::bare(ChangeKeyRefusalCode::Forbidden),
            )),
            Ok(req) => {
                dispatch(inner, &session, writer, req).map_or(Outcome::Written, Outcome::Answer)
            }
        };
        match outcome {
            Outcome::Answer(a) => {
                if send_answer(inner, writer, id, &a).is_err() {
                    return;
                }
            }
            Outcome::Written => {}
            Outcome::Close => return,
        }
        if let Some(l) = &mut session.linked
            && let Err(e) = l.start(writer)
        {
            inner.report("provider", "thread_failed", id, e.to_string());
            return;
        }
    }
}

/// Writes an answer. A failure is reported and ends the connection.
fn send_answer(inner: &Inner, writer: &Writer, conn: u64, answer: &Value) -> io::Result<()> {
    writer.send(answer).inspect_err(|e| {
        inner.report("connection_write", "write_failed", conn, e.to_string());
    })
}

/// A provider's own message, or its violation. The answer, or `None` to
/// close the connection with none: after a violation, when the kernel closed
/// the link over what the message said, and when the kernel did not finish
/// with it.
fn provider_message(
    inner: &Inner,
    linked: &Linked,
    gate: &Gate,
    rid: &RequestId,
    message: ProviderMessage,
) -> Option<Value> {
    // As for any request (see `dispatch`).
    let _running = gate.running.read().unwrap_or_else(PoisonError::into_inner);
    if gate.revoked.load(Ordering::SeqCst) {
        return Some(caller_refusal(rid, CallerRefusalCode::Unauthenticated));
    }
    let violation = matches!(message, ProviderMessage::Invalid { .. });
    let conn = linked.link.connection();
    let service = inner.service.providers()?;
    if let Err(NotApplied) = service.message(&linked.name, conn, message) {
        inner.report(
            "provider",
            "message_not_applied",
            conn,
            "the kernel did not finish with a provider's message; closing with no answer".into(),
        );
        return None;
    }
    if violation || linked.link.is_closed() {
        return None;
    }
    Some(rpc::result(rid, to_value(&ProviderAck {})))
}

fn caller_refusal(id: &RequestId, code: CallerRefusalCode) -> Value {
    rpc::refusal(id, to_value(&CallerRefusal { code }))
}

fn command_refusal(id: &RequestId, r: CommandRefusal) -> Value {
    rpc::refusal(id, to_value(&r))
}

fn read_refusal(id: &RequestId, r: ReadRefusal) -> Value {
    rpc::refusal(id, to_value(&r))
}

fn invalid(detail: impl Into<String>) -> CommandRefusal {
    CommandRefusal {
        code: CommandRefusalCode::Invalid,
        detail: Some(detail.into()),
    }
}

/// The answer to `account.add_key`, `account.replace_key` or
/// `account.remove_key`: what `run` makes of the params for the owner, and
/// `forbidden` for anyone else, before the params are looked at. It is apart
/// from [`dispatch`] so that the params are cleared whatever the answer is.
/// Nothing here reports them.
fn change_account<T: Serialize, R: Serialize>(
    session: &Session,
    req: Request,
    run: impl FnOnce(Value) -> Result<T, R>,
    forbidden: R,
) -> Value {
    let rid = req.id;
    let params = Wiped::new(req.params);
    let Some(caller) = &session.caller else {
        return caller_refusal(&rid, CallerRefusalCode::Unauthenticated);
    };
    // As for any request (see `dispatch`).
    let _running = session
        .revoked
        .running
        .read()
        .unwrap_or_else(PoisonError::into_inner);
    if session.revoked.revoked.load(Ordering::SeqCst) {
        return caller_refusal(&rid, CallerRefusalCode::Unauthenticated);
    }
    let changed = if *caller == CallerName::Owner {
        run(params.take())
    } else {
        Err(forbidden)
    };
    match changed {
        Ok(result) => rpc::result(&rid, to_value(&result)),
        Err(refusal) => rpc::refusal(&rid, to_value(&refusal)),
    }
}

/// The answer to one request, or `None` if it was already written.
fn dispatch(
    inner: &Arc<Inner>,
    session: &Session,
    writer: &Arc<Writer>,
    req: Request,
) -> Option<Value> {
    let rid = &req.id;
    let Some(caller) = session.caller.clone() else {
        // Step 1: nothing else is read before authenticating.
        return Some(caller_refusal(rid, CallerRefusalCode::Unauthenticated));
    };
    // Held for the whole request: a revocation waits for it, and one that
    // has happened refuses it, even if it was already buffered.
    let gate = Arc::clone(&session.revoked);
    let _running = gate.running.read().unwrap_or_else(PoisonError::into_inner);
    if gate.revoked.load(Ordering::SeqCst) {
        return Some(caller_refusal(rid, CallerRefusalCode::Unauthenticated));
    }
    Some(match req.method.as_str() {
        method::COMMAND => {
            let params: CommandParams = match serde_json::from_value(req.params) {
                Ok(p) => p,
                Err(e) => return Some(command_refusal(rid, invalid(e.to_string()))),
            };
            if let Err(why) = params.check() {
                return Some(command_refusal(rid, invalid(why)));
            }
            match inner.service.command(&caller, params) {
                Ok(result) => rpc::result(rid, to_value(&result)),
                Err(r) => command_refusal(rid, r),
            }
        }
        method::EVENT_READ => read(inner, session.id, &caller, rid, req.params),
        method::EVENT_SUBSCRIBE => {
            return subscribe(inner, session.id, &caller, writer, rid, req.params);
        }
        method::EVENT_UNSUBSCRIBE => {
            let p: UnsubscribeParams = match serde_json::from_value(req.params) {
                Ok(p) => p,
                Err(e) => return Some(read_refusal(rid, ReadRefusal::invalid(e.to_string()))),
            };
            // An unknown or already ended subscription: nothing to do.
            if let Some(c) = lock(&inner.conns).get_mut(&session.id)
                && let Some(s) = c.subs.remove(&p.subscription)
            {
                s.stop.store(true, Ordering::SeqCst);
            }
            rpc::result(rid, to_value(&UnsubscribeResult {}))
        }
        // A provider's own messages, from a caller that is not one.
        method::PROVIDER_RESULT | method::PROVIDER_QUERY_ANSWER => {
            command_refusal(rid, CommandRefusal::new(CommandRefusalCode::Forbidden))
        }
        other => match StateRequest::decode(other, req.params) {
            Some(Ok(request)) => match inner.service.state(&caller, request) {
                Ok(result) => match result.to_value() {
                    Ok(v) => rpc::result(rid, v),
                    Err(e) => {
                        inner.report("state_read", "encode_failed", session.id, e.to_string());
                        read_refusal(
                            rid,
                            ReadRefusal::bare(crate::wire::ReadRefusalCode::ReadFailed),
                        )
                    }
                },
                Err(r) => read_refusal(rid, r),
            },
            Some(Err(why)) => read_refusal(rid, ReadRefusal::invalid(why)),
            None => command_refusal(rid, invalid(format!("unknown method {other:?}"))),
        },
    })
}

fn authenticate(inner: &Arc<Inner>, session: &mut Session, req: Request) -> Outcome {
    let rid = &req.id;
    let refused = |code| Outcome::Answer(caller_refusal(rid, code));
    if session.caller.is_some() {
        return refused(CallerRefusalCode::AlreadyAuthenticated);
    }
    let Ok(params) = serde_json::from_value::<AuthenticateParams>(req.params) else {
        return refused(CallerRefusalCode::Unauthenticated);
    };
    if !params.check() {
        return refused(CallerRefusalCode::Unauthenticated);
    }
    // Checked and recorded under one lock, so a revocation either sees this
    // connection or happened before the check (Server::revoke_credential).
    let mut conns = lock(&inner.conns);
    let Some(ok) = inner
        .service
        .authenticate(&params.caller, &params.credential)
    else {
        drop(conns);
        inner.report(
            "authenticate",
            "refused",
            session.id,
            format!("caller {} was refused", params.caller),
        );
        return refused(CallerRefusalCode::Unauthenticated);
    };
    let Some(c) = conns.get_mut(&session.id) else {
        // Closed meanwhile.
        return refused(CallerRefusalCode::Unauthenticated);
    };
    c.credential = Some(ok.credential);
    let closer = Arc::clone(&c.closer);
    drop(conns);
    if let CallerName::Provider(name) = &params.caller
        && let Some(service) = inner.service.providers()
    {
        // Held as for a request: a revocation that began before this is
        // seen here, and a later one waits, then closes the connection.
        let _running = session
            .revoked
            .running
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if session.revoked.revoked.load(Ordering::SeqCst) {
            return refused(CallerRefusalCode::Unauthenticated);
        }
        let link = ProviderLink::new(session.id, closer);
        match Linked::connect(inner, name, link, service) {
            Ok(l) => session.linked = Some(l),
            Err(NotApplied) => {
                inner.report(
                    "provider",
                    "connection_not_applied",
                    session.id,
                    "the kernel did not take the connection; closing".into(),
                );
                return Outcome::Close;
            }
        }
    }
    session.caller = Some(params.caller.clone());
    Outcome::Answer(rpc::result(
        rid,
        to_value(&AuthenticateResult {
            caller: params.caller,
            owner: ok.owner,
            generation: ok.generation,
        }),
    ))
}

fn read(inner: &Inner, conn: u64, caller: &CallerName, rid: &RequestId, params: Value) -> Value {
    if let Err(why) = check_filter_json(&params) {
        return read_refusal(rid, ReadRefusal::invalid(why));
    }
    let p: ReadParams = match serde_json::from_value(params) {
        Ok(p) => p,
        Err(e) => return read_refusal(rid, ReadRefusal::invalid(e.to_string())),
    };
    if let Err(why) = check_filter(&p.filter) {
        return read_refusal(rid, ReadRefusal::invalid(why));
    }
    let limit = match p.limit {
        None => None,
        Some(0) => return read_refusal(rid, ReadRefusal::invalid("limit is at least 1")),
        Some(n) => Some(usize::try_from(n).unwrap_or(usize::MAX)),
    };
    let req = ReadRequest {
        after: p.after,
        filter: p.filter.unwrap_or_else(Filter::all),
        limit,
    };
    match inner.hub.read(&caller.reader(), &req) {
        Ok(page) => rpc::result(
            rid,
            to_value(&ReadResult {
                events: page.events,
                next: page.next,
                head: page.head,
            }),
        ),
        Err(r) => {
            if let mitzo_client_events::ReadRefusal::ReadFailed(e) = &r {
                inner.report("event_read", "read_failed", conn, e.to_string());
            }
            read_refusal(rid, ReadRefusal::from_hub(&r))
        }
    }
}

fn subscribe(
    inner: &Arc<Inner>,
    conn: u64,
    caller: &CallerName,
    writer: &Arc<Writer>,
    rid: &RequestId,
    params: Value,
) -> Option<Value> {
    if let Err(why) = check_filter_json(&params) {
        return Some(read_refusal(rid, ReadRefusal::invalid(why)));
    }
    let p: SubscribeParams = match serde_json::from_value(params) {
        Ok(p) => p,
        Err(e) => return Some(read_refusal(rid, ReadRefusal::invalid(e.to_string()))),
    };
    if let Err(why) = check_filter(&p.filter) {
        return Some(read_refusal(rid, ReadRefusal::invalid(why)));
    }
    let req = SubscribeRequest {
        after: p.after,
        filter: p.filter.unwrap_or_else(Filter::all),
    };
    let sub = match inner.hub.subscribe(&caller.reader(), &req) {
        Ok(s) => s,
        Err(r) => {
            if let mitzo_client_events::ReadRefusal::ReadFailed(e) = &r {
                inner.report("event_subscribe", "read_failed", conn, e.to_string());
            }
            return Some(read_refusal(rid, ReadRefusal::from_hub(&r)));
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    let sub_id = {
        let mut conns = lock(&inner.conns);
        // Gone: the connection closed meanwhile.
        let c = conns.get_mut(&conn)?;
        let n = c.next_sub;
        c.next_sub += 1;
        let sub_id: GeneralId = format!("sub-{n}")
            .parse()
            .unwrap_or_else(|e| unreachable!("sub-<n> is an id: {e}"));
        c.subs.insert(
            sub_id.clone(),
            SubHandle {
                stop: Arc::clone(&stop),
            },
        );
        sub_id
    };
    // The result goes out before any batch: the thread starts after it.
    let result = rpc::result(
        rid,
        to_value(&SubscribeResult {
            subscription: sub_id.clone(),
            head: sub.floor(),
        }),
    );
    if let Err(e) = writer.send(&result) {
        inner.report("connection_write", "write_failed", conn, e.to_string());
        inner.close_conn(conn);
        return None;
    }
    let me = Arc::clone(inner);
    let w = Arc::clone(writer);
    let spawned = thread::Builder::new()
        .name(format!("transport-sub-{conn}"))
        .spawn(move || run_subscription(&me, conn, &sub_id, sub, &stop, &w));
    match spawned {
        Ok(t) => {
            let mut threads = lock(&inner.threads);
            threads.retain(|t| !t.is_finished());
            threads.push(t);
        }
        Err(e) => {
            inner.report("event_subscribe", "thread_failed", conn, e.to_string());
            inner.close_conn(conn);
        }
    }
    None
}

fn run_subscription(
    inner: &Inner,
    conn: u64,
    sub_id: &GeneralId,
    mut sub: Subscription,
    stop: &AtomicBool,
    writer: &Writer,
) {
    let end = |reason: EndReason, resume_after| {
        rpc::notification(
            method::EVENT_END,
            to_value(&EventEnd {
                subscription: sub_id.clone(),
                reason,
                resume_after,
            }),
        )
    };
    loop {
        if stop.load(Ordering::SeqCst) {
            // Unsubscribed, or the connection closed: dropping `sub` ends it.
            break;
        }
        let msg = match sub.next(Some(inner.config.poll)) {
            Ok(None) => continue,
            Ok(Some(Delivery::Events(events))) => rpc::notification(
                method::EVENT_BATCH,
                to_value(&EventBatch {
                    subscription: sub_id.clone(),
                    events,
                }),
            ),
            Ok(Some(Delivery::Dropped { resume_after })) => end(EndReason::Lagged, resume_after),
            Ok(Some(Delivery::Closed {
                reason,
                resume_after,
            })) => {
                let reason = match reason {
                    mitzo_client_events::CloseReason::Shutdown => EndReason::Shutdown,
                    mitzo_client_events::CloseReason::RulesChanged => EndReason::RulesChanged,
                };
                end(reason, resume_after)
            }
            Err(e) => {
                inner.report("event_subscribe", "read_failed", conn, e.to_string());
                end(EndReason::ReadFailed, sub.cursor())
            }
        };
        let last = msg["method"] == json!(method::EVENT_END);
        if let Err(e) = writer.send(&msg) {
            inner.report("connection_write", "write_failed", conn, e.to_string());
            inner.close_conn(conn);
            break;
        }
        if last {
            break;
        }
    }
    if let Some(c) = lock(&inner.conns).get_mut(&conn) {
        c.subs.remove(sub_id);
    }
}
