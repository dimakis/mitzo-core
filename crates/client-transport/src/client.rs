//! The client library: one connection, requests answered in any order, and
//! each subscription's notifications on its own channel.
//!
//! A reader thread reads every line from the kernel. It answers waiting
//! requests by ID and routes `event.batch` and `event.end` to their
//! subscription's channel. The subscription is registered when its result is
//! read, before any batch for it can be, because the server writes the
//! result first.
//!
//! Going away is safe by design: dropping a [`Client`] closes the
//! connection and changes no session. A command whose answer was lost is
//! sent again with the same command ID (see the crate docs).

use std::collections::HashMap;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mitzo_client_events::{Cursor, LoggedEvent, Name};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::account::{
    self, AddKeyParams, AddKeyRefusal, AddKeyResult, ChangeKeyRefusal, RemoveKeyParams,
    RemoveKeyResult, ReplaceKeyParams, ReplaceKeyResult,
};
use crate::frame::{self, Line};
use crate::ids::GeneralId;
use crate::provider::{
    PROVIDER_QUEUE, ProviderAck, ProviderQueryAnswer, ProviderRequest, ProviderResult,
};
use crate::rpc::{self, Incoming, REFUSED};
use crate::wire::{
    AuthenticateParams, AuthenticateResult, CallerName, CallerRefusal, CommandParams,
    CommandRefusal, CommandResult, EventBatch, EventEnd, KernelFailing, ReadParams, ReadRefusal,
    ReadResult, SubscribeParams, SubscribeResult, UnsubscribeParams, UnsubscribeResult, method,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why a request failed.
#[derive(Debug)]
pub enum ClientError {
    /// The connection could not be written.
    Io(io::Error),
    /// The connection closed before the answer came. For a command, the
    /// outcome is unknown: send it again with the same command ID.
    Disconnected,
    /// The caller refusal.
    Caller(CallerRefusal),
    /// A command refusal.
    Command(CommandRefusal),
    /// A read refusal.
    Read(ReadRefusal),
    /// Why no key was added.
    AddKey(AddKeyRefusal),
    /// `account.replace_key` or `account.remove_key` was refused.
    ChangeKey(ChangeKeyRefusal),
    /// The kernel's answer did not fit the schema.
    Protocol(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "connection write failed: {e}"),
            Self::Disconnected => f.write_str("the connection closed before the answer"),
            Self::Caller(r) => write!(f, "refused: {:?}", r.code),
            Self::Command(r) => write!(f, "refused: {}", r.code.code()),
            Self::Read(r) => write!(f, "refused: {}", r.code.code()),
            Self::AddKey(r) => write!(f, "refused: {:?}", r.code),
            Self::ChangeKey(r) => write!(f, "refused: {:?}", r.code),
            Self::Protocol(why) => write!(f, "protocol: {why}"),
        }
    }
}

impl std::error::Error for ClientError {}

/// What a subscription's channel carries.
#[derive(Debug, Clone, PartialEq)]
pub enum SubscriptionMessage {
    /// Events, in log order.
    Batch(Vec<LoggedEvent>),
    /// The subscription ended; resume after `resume_after`.
    End(EventEnd),
    /// The kernel told `kernel.failing`: it is exiting. Read from the
    /// cursor after it restarts.
    KernelFailing,
    /// The connection closed. Resume after the last event received.
    Disconnected,
}

/// A live subscription.
#[derive(Debug)]
pub struct ClientSubscription {
    /// Its identifier.
    pub id: GeneralId,
    /// The log's head when it began.
    pub head: Cursor,
    rx: Receiver<SubscriptionMessage>,
    behind: Arc<AtomicBool>,
}

impl ClientSubscription {
    /// The next message, waiting up to `timeout`. `None` on timeout.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<SubscriptionMessage> {
        match self.rx.recv_timeout(timeout) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(SubscriptionMessage::Disconnected),
        }
    }

    /// Whether the client stopped reading its connection because this
    /// subscription's bound was reached (see [`Client::subscribe_bounded`]).
    pub fn fell_behind(&self) -> bool {
        self.behind.load(Ordering::SeqCst)
    }
}

/// The reader thread's end of a channel that holds a fixed number of
/// messages. `behind` is set by the first one that does not fit.
struct Bounded<T> {
    tx: SyncSender<T>,
    behind: Arc<AtomicBool>,
}

/// Why a message was not handed over.
enum Untaken {
    /// The bound was reached.
    Behind,
    /// The consumer went away.
    Gone,
}

impl<T> Bounded<T> {
    /// A channel for at most `bound` messages, and at least one.
    fn channel(bound: usize) -> (Self, Receiver<T>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::sync_channel(bound.max(1));
        let behind = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&behind);
        (Self { tx, behind }, rx, seen)
    }

    fn send(&self, message: T) -> Result<(), Untaken> {
        self.tx.try_send(message).map_err(|e| match e {
            TrySendError::Full(_) => {
                self.behind.store(true, Ordering::SeqCst);
                Untaken::Behind
            }
            TrySendError::Disconnected(_) => Untaken::Gone,
        })
    }
}

/// The reader thread's end of a subscription's channel.
enum Route {
    /// It holds whatever arrives until the consumer takes it.
    Unbounded(Sender<SubscriptionMessage>),
    Bounded(Bounded<SubscriptionMessage>),
}

impl Route {
    /// Hands `message` to the consumer, or says why the connection must
    /// end. A consumer that went away has nothing to be told.
    fn send(&self, message: SubscriptionMessage) -> Result<(), String> {
        match self {
            Self::Unbounded(tx) => {
                let _unheard = tx.send(message);
            }
            Self::Bounded(b) => {
                if let Err(Untaken::Behind) = b.send(message) {
                    return Err("a subscriber fell behind its bound".into());
                }
            }
        }
        Ok(())
    }

    /// Tells the consumer that the connection closed. One whose channel is
    /// full learns it when it has taken the rest, because the channel
    /// closes too.
    fn close(self) {
        match self {
            Self::Unbounded(tx) => {
                let _unheard = tx.send(SubscriptionMessage::Disconnected);
            }
            Self::Bounded(b) => {
                let _unheard = b.tx.try_send(SubscriptionMessage::Disconnected);
            }
        }
    }
}

/// What a provider's channel carries.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderInbound {
    /// The kernel's request.
    Request(ProviderRequest),
    /// The kernel told `kernel.failing`: it is exiting. Keep every result it
    /// has not answered, and send it after the kernel restarts.
    KernelFailing,
    /// The connection closed. Connect again: the kernel then asks about each
    /// operation it has no result for.
    Disconnected,
}

/// The kernel's requests to a provider, in the order they were sent.
#[derive(Debug)]
pub struct ProviderRequests {
    rx: Receiver<ProviderInbound>,
    behind: Arc<AtomicBool>,
}

impl ProviderRequests {
    /// The next message, waiting up to `timeout`. `None` on timeout.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<ProviderInbound> {
        match self.rx.recv_timeout(timeout) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(ProviderInbound::Disconnected),
        }
    }

    /// Whether the connection ended because [`PROVIDER_QUEUE`] requests were
    /// waiting to be taken and another came. Those waiting are still
    /// delivered, in order.
    pub fn fell_behind(&self) -> bool {
        self.behind.load(Ordering::SeqCst)
    }
}

/// Hands `message` to the provider, or says why the connection must end:
/// then the kernel knows that the provider is gone, and asks about what was
/// not taken at the next connection.
fn tell_provider(to: &Bounded<ProviderInbound>, message: ProviderInbound) -> Result<(), String> {
    let request = matches!(message, ProviderInbound::Request(_));
    match to.send(message) {
        Err(Untaken::Behind) => Err("a provider fell behind its bound".into()),
        Err(Untaken::Gone) if request => Err("a request that no one is left to take".into()),
        // A provider that went away has nothing else to be told.
        Err(Untaken::Gone) | Ok(()) => Ok(()),
    }
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Authenticate,
    Command,
    Read,
    Subscribe,
    AddKey,
    ChangeKey,
}

struct Pending {
    kind: Kind,
    reply: Sender<Result<Value, ClientError>>,
}

#[derive(Default)]
struct State {
    pending: HashMap<u64, Pending>,
    /// A subscription's channel, by the request ID of its `event.subscribe`,
    /// until its result names the subscription.
    waiting: HashMap<u64, Route>,
    subs: HashMap<GeneralId, Route>,
    /// Where a provider's requests go, on a connection that asked to be one.
    provider: Option<Bounded<ProviderInbound>>,
    closed: bool,
    /// Why the connection closed, if the kernel did not close it cleanly.
    cause: Option<String>,
}

struct Shared {
    writer: Mutex<UnixStream>,
    state: Mutex<State>,
    failing: AtomicBool,
}

/// A connection to the kernel.
pub struct Client {
    shared: Arc<Shared>,
    control: UnixStream,
    next_id: AtomicU64,
    reader: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("closed", &self.is_closed())
            .finish()
    }
}

/// The longest line the client reads.
pub const CLIENT_MAX_LINE: usize = 64 * 1024 * 1024;

impl Client {
    /// Connects to the kernel's socket.
    pub fn connect(path: &Path) -> io::Result<Self> {
        Self::from_stream(UnixStream::connect(path)?)
    }

    /// A client over an already connected stream.
    pub fn from_stream(stream: UnixStream) -> io::Result<Self> {
        let control = stream.try_clone()?;
        let shared = Arc::new(Shared {
            writer: Mutex::new(stream.try_clone()?),
            state: Mutex::new(State::default()),
            failing: AtomicBool::new(false),
        });
        let rs = Arc::clone(&shared);
        let reader = thread::Builder::new()
            .name("transport-client".into())
            .spawn(move || read_loop(&rs, stream))?;
        Ok(Self {
            shared,
            control,
            next_id: AtomicU64::new(1),
            reader: Some(reader),
        })
    }

    /// Whether the connection has closed.
    pub fn is_closed(&self) -> bool {
        lock(&self.shared.state).closed
    }

    /// Why the connection closed, when the kernel did not close it cleanly:
    /// a read failure, or a message that broke the wire.
    pub fn close_cause(&self) -> Option<String> {
        lock(&self.shared.state).cause.clone()
    }

    /// Whether the kernel has told `kernel.failing`.
    pub fn kernel_failing(&self) -> bool {
        self.shared.failing.load(Ordering::SeqCst)
    }

    fn call<T: DeserializeOwned>(
        &self,
        kind: Kind,
        name: &str,
        params: &impl Serialize,
    ) -> Result<T, ClientError> {
        let params =
            serde_json::to_value(params).map_err(|e| ClientError::Protocol(e.to_string()))?;
        self.exchange(kind, |w, id| {
            frame::write_line(w, &rpc::request(&json!(id), name, params))
        })
    }

    /// Sends one request, written by `send` with its ID, and waits for the
    /// answer.
    fn exchange<T: DeserializeOwned>(
        &self,
        kind: Kind,
        send: impl FnOnce(&mut UnixStream, u64) -> io::Result<()>,
    ) -> Result<T, ClientError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        {
            let mut st = lock(&self.shared.state);
            if st.closed {
                return Err(ClientError::Disconnected);
            }
            st.pending.insert(id, Pending { kind, reply: tx });
        }
        if let Err(e) = send(&mut lock(&self.shared.writer), id) {
            lock(&self.shared.state).pending.remove(&id);
            return Err(ClientError::Io(e));
        }
        let value = rx.recv().map_err(|_| ClientError::Disconnected)??;
        serde_json::from_value(value).map_err(|e| ClientError::Protocol(e.to_string()))
    }

    /// A current-state read (`session.state`, `sessions.list`,
    /// `installation.state`, `accounts.list` or `manifests.list`; see
    /// [`crate::state`]). Its refusal is a read refusal. `T` is the method's
    /// result type, such as [`crate::state::SessionStateResult`].
    pub fn state<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T, ClientError> {
        self.call(Kind::Read, method, params)
    }

    /// `caller.authenticate`.
    pub fn authenticate(
        &self,
        caller: CallerName,
        credential: impl Into<String>,
    ) -> Result<AuthenticateResult, ClientError> {
        let p = AuthenticateParams {
            caller,
            credential: credential.into(),
        };
        self.call(Kind::Authenticate, method::AUTHENTICATE, &p)
    }

    /// `caller.authenticate` as `provider:<name>`, with the channel the
    /// kernel's requests arrive on. A provider authenticates with this, not
    /// with [`authenticate`](Self::authenticate): a request that arrives with
    /// no channel for it, or after the channel was dropped, closes the
    /// connection. So does one more than [`PROVIDER_QUEUE`] waiting requests
    /// ([`ProviderRequests::fell_behind`]).
    pub fn authenticate_provider(
        &self,
        name: Name,
        credential: impl Into<String>,
    ) -> Result<(AuthenticateResult, ProviderRequests), ClientError> {
        let (to, rx, behind) = Bounded::channel(PROVIDER_QUEUE);
        // In place before the kernel can send anything.
        lock(&self.shared.state).provider = Some(to);
        let ok = self.authenticate(CallerName::Provider(name), credential)?;
        Ok((ok, ProviderRequests { rx, behind }))
    }

    /// `provider.result`. `Ok`: the kernel has finished with it, and the
    /// provider may forget its copy. After [`ClientError::Disconnected`] or
    /// [`ClientError::Io`] it must keep the result and send the same one
    /// again on a new connection. A connection the kernel closed because the
    /// message broke the protocol ends the same way.
    pub fn provider_result(&self, result: &ProviderResult) -> Result<(), ClientError> {
        let ProviderAck {} = self.call(Kind::Command, method::PROVIDER_RESULT, result)?;
        Ok(())
    }

    /// `provider.query_answer`, for an operation with no result to give.
    pub fn provider_query_answer(&self, answer: &ProviderQueryAnswer) -> Result<(), ClientError> {
        let ProviderAck {} = self.call(Kind::Command, method::PROVIDER_QUERY_ANSWER, answer)?;
        Ok(())
    }

    /// `command`. A [`ClientError::Disconnected`] leaves the outcome
    /// unknown: send the same params again on a new connection.
    pub fn command(&self, params: &CommandParams) -> Result<CommandResult, ClientError> {
        self.call(Kind::Command, method::COMMAND, params)
    }

    /// `account.add_key`, on the owner's connection: adds an API key. The
    /// line it is sent in is cleared; `params` is the caller's to drop.
    ///
    /// After [`ClientError::Disconnected`] it is not known whether the key was
    /// saved, as with `store_unknown`: read the accounts, and never send it
    /// again without the owner. After [`ClientError::Io`] the kernel does not
    /// have the whole line, and has saved nothing. A kernel from before
    /// revision 24 answers [`ClientError::Protocol`], and has saved nothing.
    pub fn add_key(&self, params: &AddKeyParams) -> Result<AddKeyResult, ClientError> {
        self.change_account(Kind::AddKey, account::ADD_KEY, params)
    }

    /// `account.replace_key`, on the owner's connection: puts a new API key
    /// in place of the credential `params` names. What
    /// [`add_key`](Self::add_key) says of the value and of a lost answer
    /// holds here. The accounts read settles it: the account holds the same
    /// credential as before, or another.
    pub fn replace_key(&self, params: &ReplaceKeyParams) -> Result<ReplaceKeyResult, ClientError> {
        self.change_account(Kind::ChangeKey, account::REPLACE_KEY, params)
    }

    /// `account.remove_key`, on the owner's connection: removes the account
    /// whose credential `params` names. A lost answer is settled as for
    /// [`replace_key`](Self::replace_key).
    pub fn remove_key(&self, params: &RemoveKeyParams) -> Result<RemoveKeyResult, ClientError> {
        self.change_account(Kind::ChangeKey, account::REMOVE_KEY, params)
    }

    /// Sends a request that may hold a key, in a line that is cleared.
    fn change_account<P: Serialize, R: serde::de::DeserializeOwned>(
        &self,
        kind: Kind,
        method: &'static str,
        params: &P,
    ) -> Result<R, ClientError> {
        #[derive(Serialize)]
        struct Request<'a, P> {
            jsonrpc: &'static str,
            id: u64,
            method: &'static str,
            params: &'a P,
        }
        self.exchange(kind, |w, id| {
            frame::write_secret_line(
                w,
                &Request {
                    jsonrpc: "2.0",
                    id,
                    method,
                    params,
                },
            )
        })
    }

    /// `event.read`.
    pub fn read(&self, params: &ReadParams) -> Result<ReadResult, ClientError> {
        self.call(Kind::Read, method::EVENT_READ, params)
    }

    /// `event.subscribe`. Messages wait for the consumer without a bound:
    /// one that may fall far behind uses [`Client::subscribe_bounded`].
    pub fn subscribe(&self, params: &SubscribeParams) -> Result<ClientSubscription, ClientError> {
        let (tx, rx) = mpsc::channel();
        self.subscribe_over(params, Route::Unbounded(tx), rx, Arc::default())
    }

    /// `event.subscribe`, with at most `bound` messages (and at least one)
    /// waiting for the consumer. Nothing is dropped from the middle: the
    /// first message that does not fit ends the connection, and
    /// [`ClientSubscription::fell_behind`] says so. The messages already
    /// waiting are still delivered, in order; read on from the last one
    /// taken, on a new connection.
    pub fn subscribe_bounded(
        &self,
        params: &SubscribeParams,
        bound: usize,
    ) -> Result<ClientSubscription, ClientError> {
        let (to, rx, behind) = Bounded::channel(bound);
        self.subscribe_over(params, Route::Bounded(to), rx, behind)
    }

    fn subscribe_over(
        &self,
        params: &SubscribeParams,
        route: Route,
        rx: Receiver<SubscriptionMessage>,
        behind: Arc<AtomicBool>,
    ) -> Result<ClientSubscription, ClientError> {
        // The reader thread registers the channel when it reads the result,
        // before any batch for it. It finds the channel here.
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (rtx, rrx) = mpsc::channel();
        {
            let mut st = lock(&self.shared.state);
            if st.closed {
                return Err(ClientError::Disconnected);
            }
            st.pending.insert(
                id,
                Pending {
                    kind: Kind::Subscribe,
                    reply: rtx,
                },
            );
            st.waiting.insert(id, route);
        }
        let params =
            serde_json::to_value(params).map_err(|e| ClientError::Protocol(e.to_string()))?;
        let line = rpc::request(&json!(id), method::EVENT_SUBSCRIBE, params);
        if let Err(e) = frame::write_line(&mut *lock(&self.shared.writer), &line) {
            let mut st = lock(&self.shared.state);
            st.pending.remove(&id);
            st.waiting.remove(&id);
            return Err(ClientError::Io(e));
        }
        let value = rrx.recv().map_err(|_| ClientError::Disconnected)??;
        let r: SubscribeResult =
            serde_json::from_value(value).map_err(|e| ClientError::Protocol(e.to_string()))?;
        Ok(ClientSubscription {
            id: r.subscription,
            head: r.head,
            rx,
            behind,
        })
    }

    /// `event.unsubscribe`.
    pub fn unsubscribe(&self, subscription: &GeneralId) -> Result<(), ClientError> {
        let p = UnsubscribeParams {
            subscription: subscription.clone(),
        };
        let _: UnsubscribeResult = self.call(Kind::Read, method::EVENT_UNSUBSCRIBE, &p)?;
        lock(&self.shared.state).subs.remove(subscription);
        Ok(())
    }

    /// Closes the connection. Nothing in the kernel changes.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        match self.control.shutdown(std::net::Shutdown::Both) {
            // Already closed by the peer.
            Err(e) if e.kind() == io::ErrorKind::NotConnected => {}
            Err(e) => eprintln!("mitzo-client-transport: close failed: {e}"),
            Ok(()) => {}
        }
        if let Some(t) = self.reader.take()
            && t.join().is_err()
        {
            eprintln!("mitzo-client-transport: the reader thread panicked");
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Why the reader stopped. `Ok` for a clean close by the kernel.
fn read_loop(shared: &Shared, stream: UnixStream) {
    let mut reader = BufReader::new(stream);
    let cause = loop {
        let line = match frame::read_line(&mut reader, CLIENT_MAX_LINE) {
            Ok(Line::Line(l)) => l,
            Ok(Line::Closed) => break None,
            Ok(Line::TooLong) => break Some("a line from the kernel passed the bound".to_owned()),
            Err(e) => break Some(format!("read failed: {e}")),
        };
        if let Err(why) = handle(shared, &line) {
            break Some(why);
        }
    };
    let mut st = lock(&shared.state);
    st.closed = true;
    // Nothing is read from here on. The kernel learns it now, not when the
    // caller drops the client: it stops sending a provider what no one reads.
    st.cause = match reader.get_ref().shutdown(std::net::Shutdown::Both) {
        Err(e) if e.kind() != io::ErrorKind::NotConnected => {
            let why = cause.unwrap_or_else(|| "closed by the kernel".to_owned());
            Some(format!("{why}; and the close failed: {e}"))
        }
        // Already closed by the peer.
        Err(_) | Ok(()) => cause,
    };
    for (_, p) in st.pending.drain() {
        // A caller that stopped waiting has nothing to be told.
        let _unheard = p.reply.send(Err(ClientError::Disconnected));
    }
    // Its receiver then reads `Disconnected`.
    st.provider = None;
    let subs: Vec<_> = st.subs.drain().map(|(_, route)| route).collect();
    let waiting: Vec<_> = st.waiting.drain().map(|(_, route)| route).collect();
    for route in subs.into_iter().chain(waiting) {
        route.close();
    }
}

/// One line from the kernel. `Err`: the kernel broke the wire, and nothing
/// after it can be trusted, or a subscriber or provider fell behind its
/// bound, and skipping what it has no room for would lose events or
/// requests. Either way the connection is not read again.
fn handle(shared: &Shared, line: &[u8]) -> Result<(), String> {
    match rpc::parse_incoming(line).ok_or("not a JSON-RPC 2.0 message")? {
        Incoming::Result { id, result } => answer(shared, &id, Ok(result)),
        Incoming::Error { id, code, data } => {
            let n = id
                .as_u64()
                .ok_or_else(|| format!("JSON-RPC error {code} for no request of ours"))?;
            let kind = match lock(&shared.state).pending.get(&n) {
                Some(p) => p.kind,
                None => return Err(format!("an answer to unknown request {n}")),
            };
            answer(shared, &id, Err(refusal(kind, code, data)))
        }
        Incoming::Notification { method: m, params } => notify(shared, &m, params),
    }
}

fn refusal(kind: Kind, code: i64, data: Option<Value>) -> ClientError {
    if code != REFUSED {
        return ClientError::Protocol(format!("JSON-RPC error {code}"));
    }
    let Some(data) = data else {
        return ClientError::Protocol("a refusal with no data".into());
    };
    // Before authenticating, every request gets the caller refusal.
    if let Ok(r) = serde_json::from_value::<CallerRefusal>(data.clone()) {
        return ClientError::Caller(r);
    }
    let decoded = match kind {
        Kind::Authenticate => Err("an authentication refusal is a caller refusal".to_owned()),
        Kind::Command => serde_json::from_value(data)
            .map(ClientError::Command)
            .map_err(|e| e.to_string()),
        Kind::Read | Kind::Subscribe => serde_json::from_value::<ReadRefusal>(data)
            .map_err(|e| e.to_string())
            .and_then(|r| match r.check() {
                Ok(()) => Ok(ClientError::Read(r)),
                Err(rule) => Err(format!("a read refusal broke a rule: {rule}")),
            }),
        Kind::AddKey => serde_json::from_value::<AddKeyRefusal>(data)
            .map_err(|e| e.to_string())
            .and_then(|r| {
                if r.check() {
                    Ok(ClientError::AddKey(r))
                } else {
                    Err("only an invalid key names a member".to_owned())
                }
            }),
        Kind::ChangeKey => serde_json::from_value::<ChangeKeyRefusal>(data)
            .map_err(|e| e.to_string())
            .and_then(|r| {
                if r.check() {
                    Ok(ClientError::ChangeKey(r))
                } else {
                    Err("only an invalid change names a member".to_owned())
                }
            }),
    };
    decoded.unwrap_or_else(ClientError::Protocol)
}

fn answer(shared: &Shared, id: &Value, result: Result<Value, ClientError>) -> Result<(), String> {
    let n = id
        .as_u64()
        .ok_or_else(|| format!("an answer with a foreign id {id}"))?;
    let mut st = lock(&shared.state);
    let p = st
        .pending
        .remove(&n)
        .ok_or_else(|| format!("an answer to unknown request {n}"))?;
    let waiting = st.waiting.remove(&n);
    let result = match (p.kind, result, waiting) {
        (Kind::Subscribe, Ok(v), Some(route)) => {
            match serde_json::from_value::<SubscribeResult>(v.clone()) {
                // Registered before the next line is read, so before any
                // batch for it.
                Ok(r) => {
                    st.subs.insert(r.subscription, route);
                    Ok(v)
                }
                Err(e) => Err(ClientError::Protocol(e.to_string())),
            }
        }
        (_, r, _) => r,
    };
    drop(st);
    let _unheard = p.reply.send(result);
    Ok(())
}

fn notify(shared: &Shared, m: &str, params: Value) -> Result<(), String> {
    match m {
        method::EVENT_BATCH => {
            let b: EventBatch =
                serde_json::from_value(params).map_err(|e| format!("event.batch: {e}"))?;
            // None: unsubscribed by this client; batches written before the
            // server saw the unsubscribe may still arrive.
            if let Some(route) = lock(&shared.state).subs.get(&b.subscription) {
                route.send(SubscriptionMessage::Batch(b.events))?;
            }
        }
        method::EVENT_END => {
            let e: EventEnd =
                serde_json::from_value(params).map_err(|e| format!("event.end: {e}"))?;
            if let Some(route) = lock(&shared.state).subs.remove(&e.subscription) {
                route.send(SubscriptionMessage::End(e))?;
            }
        }
        method::KERNEL_FAILING => {
            let _: KernelFailing =
                serde_json::from_value(params).map_err(|e| format!("kernel.failing: {e}"))?;
            shared.failing.store(true, Ordering::SeqCst);
            let st = lock(&shared.state);
            let provider = st.provider.as_ref();
            // Everyone is told, also when one of them has no room.
            let mut told =
                provider.map_or(Ok(()), |p| tell_provider(p, ProviderInbound::KernelFailing));
            for route in st.subs.values() {
                told = told.and(route.send(SubscriptionMessage::KernelFailing));
            }
            told?;
        }
        other => {
            let st = lock(&shared.state);
            let request = st
                .provider
                .as_ref()
                .and_then(|p| Some((p, ProviderRequest::decode(other, params)?)));
            let Some((provider, request)) = request else {
                return Err(format!("unknown notification {other:?}"));
            };
            tell_provider(provider, ProviderInbound::Request(request?))?;
        }
    }
    Ok(())
}
