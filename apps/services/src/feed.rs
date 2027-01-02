//! One named service's session with the gateway's channel: the feed of
//! content-free session state (`apps/gateway/src/service_feed.rs`), reached
//! as `service:<name>` with that service's credential.
//!
//! The session has two halves, both read-only (the feed refuses every
//! command from every caller):
//!
//! - **Catch-up:** `event.read` pages from the service's stored cursor
//!   until the log's head, applying each page's cursor in one write.
//! - **Live:** `event.subscribe` from there. Each batch's last event
//!   becomes the new cursor; an ended subscription (`rules_changed`, or a
//!   subscriber that fell behind) is caught up again by read from the
//!   cursor it named, so a large backlog is drained in pages and not a
//!   bounded buffer; a closed connection is made again from the stored
//!   cursor. At most `live_queue` batches wait here for a slow service:
//!   past that the connection is closed, the failure is reported, and the
//!   service catches up from its stored cursor, so it never holds more
//!   memory the further behind it is.
//!
//! **After a rotation, the current states.** When the log no longer reaches
//! the stored cursor, what changed in between can be learned only from each
//! session's current state as of a new cursor (application spec, section
//! 3.4). Reading on from the first event the feed still has would leave a
//! session that then stays quiet missing or stale for good. So the service
//! asks for its sessions' states (`sessions.list`), hands them over as
//! [`News::States`], and reads on from the cursor they are as of. A service
//! with no cursor is in the same place once the log's beginning is gone.
//! The feed does not refuse that one by itself: it answers `start` from the
//! first event it still has. So whatever was asked for from `start` is
//! checked with a second read before any of it is handed over
//! (`still_from_the_beginning`).
//!
//! No gap: every cursor written is one the feed itself returned, and every
//! read starts after the last one written. A stored cursor that cannot be
//! read ends the session; it never starts the service over. Events and
//! states are handed over before their cursor is written, so a process that dies
//! between the two hands them over again: a slice that keeps what it
//! learned writes it together with the cursor, or accepts the repeat.
//!
//! Every call is bounded by `call_timeout` and cut short by a stop, while a
//! live subscription may stay silent for as long as the feed has nothing to
//! say. A failing or unreachable feed is returned as a failure for the
//! caller to report and retry, never turned into an empty success. While
//! the feed is down nothing is handed over and no turn is touched: nothing
//! here sends a command.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use mitzo_client_events::{After, Cursor, LoggedEvent, Name, Position};
use mitzo_client_transport::state::{SessionView, SessionsListParams, SessionsListResult, method};
use mitzo_client_transport::wire::{
    CallerName, ReadParams, ReadRefusal, ReadRefusalCode, ReadResult, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, SubscriptionMessage};

use crate::service::Timing;
use crate::store::Store;

/// How one session reaches the feed, or the kernel: one Unix stream,
/// connected afresh for each attempt. The default connects to a socket; a
/// test hands over one end of a pair instead.
pub type Connect = Arc<dyn Fn() -> std::io::Result<UnixStream> + Send + Sync>;

/// Everything one named service needs to follow the feed, apart from its
/// thread.
pub struct Follower {
    /// Its name at the feed: `service:<name>`.
    pub name: Name,
    /// Its credential at the feed.
    pub credential: String,
    /// The call timing.
    pub timing: Timing,
    /// How each session reaches the feed.
    pub connect: Connect,
}

impl Follower {
    /// Follows the feed listening on `socket`.
    pub fn socket(socket: PathBuf, name: Name, credential: String, timing: Timing) -> Self {
        let connect: Connect = Arc::new(move || UnixStream::connect(&socket));
        Follower {
            name,
            credential,
            timing,
            connect,
        }
    }

    /// Follows the feed reached through `connect`. For tests.
    pub fn connected(name: Name, credential: String, timing: Timing, connect: Connect) -> Self {
        Follower {
            name,
            credential,
            timing,
            connect,
        }
    }
}

impl std::fmt::Debug for Follower {
    /// Its name and timing only: the credential is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Follower")
            .field("name", &self.name)
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

/// Why a feed session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedFailure {
    /// The feed could not be reached, or failed. Try again from the stored
    /// cursor.
    Unavailable(String),
    /// The feed refused this caller or its read. The configuration is
    /// wrong (the gateway's feed does not serve this name, or the
    /// credential does not match); retrying will not fix it, but the
    /// service stays configured and the failure stays visible.
    Refused(String),
    /// The log was rotated past the cursor that was asked for (its first
    /// event is now after this one). The session recovers from it by itself,
    /// so it ends with this only if the log was rotated again meanwhile. Try
    /// again from the stored cursor.
    Rotated(Position),
    /// This service took its live events more slowly than they came, and
    /// its queue is full. Try again from the stored cursor.
    Behind,
    /// This process's own store could not be read or written, or the cursor
    /// it holds does not parse. Try again from the stored cursor.
    Store(String),
}

impl FeedFailure {
    /// The stable code for diagnostics and health.
    pub fn code(&self) -> &'static str {
        match self {
            FeedFailure::Unavailable(_) => "feed_unavailable",
            FeedFailure::Refused(_) => "feed_refused",
            FeedFailure::Rotated(_) => "feed_history_rotated",
            FeedFailure::Behind => "feed_behind",
            FeedFailure::Store(_) => "store_unavailable",
        }
    }
}

impl std::fmt::Display for FeedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FeedFailure::Unavailable(d) => write!(f, "the feed is unavailable: {d}"),
            FeedFailure::Refused(d) => write!(f, "the feed refused this caller: {d}"),
            FeedFailure::Rotated(first) => write!(
                f,
                "the feed's history now starts after {first}, past the cursor that was asked for"
            ),
            FeedFailure::Behind => {
                f.write_str("this service fell behind its live events; it catches up by reading")
            }
            FeedFailure::Store(d) => write!(f, "the store is unavailable: {d}"),
        }
    }
}

/// What the feed hands to a service.
#[derive(Debug, Clone, Copy)]
pub enum News<'a> {
    /// What came next in the log.
    Events(&'a [LoggedEvent]),
    /// The current state of every session the service is served. It replaces
    /// what the service knew: events before it were missed.
    States(&'a [SessionView]),
}

/// A named service's observable state, for health.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Whether its thread is running. A refused or unreachable feed still
    /// leaves it running: it retries.
    pub running: bool,
    /// The last cursor it applied, if any. The tool provider has none.
    pub cursor: Option<Cursor>,
    /// The last failure, if its session is not working.
    pub last_error: Option<String>,
}

impl Status {
    /// A stopped service, before its thread starts.
    pub fn stopped() -> Self {
        Status {
            running: false,
            cursor: None,
            last_error: None,
        }
    }
}

/// One connection to the feed, or to the kernel, with a bound on each call.
///
/// The bound is not a read timeout on the socket: the client reads its
/// whole connection on one thread, so a socket that times out would end a
/// live subscription whenever the feed is quiet for that long.
pub(crate) struct Link {
    client: Client,
    /// The same connection, to cut it from another thread.
    control: UnixStream,
    timing: Timing,
    stop: Arc<AtomicBool>,
}

impl Link {
    /// Connects.
    pub(crate) fn connect(
        connect: &Connect,
        timing: Timing,
        stop: &Arc<AtomicBool>,
    ) -> std::io::Result<Self> {
        let stream = connect()?;
        let control = stream.try_clone()?;
        Ok(Link {
            client: Client::from_stream(stream)?,
            control,
            timing,
            stop: Arc::clone(stop),
        })
    }

    /// Makes one call. The connection is cut if the call is not answered
    /// within `call_timeout`, or once `stop` is set; the call then fails as
    /// disconnected.
    pub(crate) fn call<T>(
        &self,
        make: impl FnOnce(&Client) -> Result<T, ClientError>,
    ) -> Result<T, ClientError> {
        let (answered, answer) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("feed-call-bound".into())
                .spawn_scoped(scope, move || self.bound(&answer))
                .map_err(ClientError::Io)?;
            let result = make(&self.client);
            drop(answered);
            result
        })
    }

    /// Waits until the call is answered (its sender is dropped), and cuts
    /// the connection if it is not.
    fn bound(&self, answer: &Receiver<()>) {
        let deadline = Instant::now() + self.timing.call_timeout;
        while !self.stop.load(Ordering::Relaxed) && Instant::now() < deadline {
            if answer.recv_timeout(self.timing.recv_tick) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
        self.cut();
    }

    /// Ends the connection, and with it every call that waits.
    pub(crate) fn cut(&self) {
        // An error here means that the connection is closed already.
        let _closed = self.control.shutdown(Shutdown::Both);
    }

    /// Whether the connection has ended.
    pub(crate) fn has_ended(&self) -> bool {
        self.client.is_closed()
    }
}

/// What a live subscription ended with.
enum Live {
    /// `stop` was set.
    Stopped,
    /// The subscription ended; catch up by read from here.
    Ended(After),
    /// The session failed; make it again from the stored cursor.
    Failed(FeedFailure),
}

/// What a session's halves share: the service it belongs to, its store and
/// status, and the stop flag.
struct Session<'a> {
    follower: &'a Follower,
    store: &'a Store,
    handle: &'a tokio::runtime::Handle,
    stop: &'a AtomicBool,
    status: &'a Mutex<Status>,
    on_news: &'a dyn Fn(News<'_>),
}

impl Session<'_> {
    /// Runs one store operation, bounded by `call_timeout`.
    fn stored<T>(
        &self,
        what: &str,
        operation: impl Future<Output = Result<T, String>>,
    ) -> Result<T, FeedFailure> {
        let limit = self.follower.timing.call_timeout;
        self.handle
            .block_on(async { tokio::time::timeout(limit, operation).await })
            .unwrap_or_else(|_| Err(format!("no answer within {limit:?}")))
            .map_err(|e| FeedFailure::Store(format!("{what}: {e}")))
    }

    /// The stored cursor as a place to read after: the start only for a
    /// service that has none. A store that cannot be read, or a cursor that
    /// does not parse, ends the session: starting over would hand every
    /// event over again and move the stored cursor back.
    fn load_cursor(&self) -> Result<After, FeedFailure> {
        let read = self.store.cursor(&self.follower.name);
        let cursor = self.stored("read the stored cursor", read)?;
        Ok(cursor.map_or(After::Start, After::from))
    }

    /// Records `cursor` in the store and the status. The cursor is written
    /// after the events before it are consumed, so a restart resumes exactly
    /// there; a store that fails to take it ends the session.
    fn apply(&self, cursor: Cursor) -> Result<(), FeedFailure> {
        let write = self.store.apply(&self.follower.name, cursor);
        self.stored("apply the feed cursor", write)?;
        let mut status = self.status.lock().unwrap_or_else(PoisonError::into_inner);
        status.cursor = Some(cursor);
        status.last_error = None;
        Ok(())
    }

    /// The status's cursor, as the session's result.
    fn last_cursor(&self) -> Cursor {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .cursor
            .unwrap_or(Cursor::Start)
    }
}

/// One feed session: connected, authenticated, caught up and then live,
/// until it fails or `stop` is set. Returns the last cursor applied.
pub fn run_session(
    follower: &Follower,
    store: &Store,
    handle: &tokio::runtime::Handle,
    stop: &Arc<AtomicBool>,
    status: &Mutex<Status>,
    on_news: &dyn Fn(News<'_>),
) -> Result<Cursor, FeedFailure> {
    let session = Session {
        follower,
        store,
        handle,
        stop,
        status,
        on_news,
    };
    let mut after = session.load_cursor()?;
    let link = Link::connect(&follower.connect, follower.timing, stop)
        .map_err(|e| FeedFailure::Unavailable(format!("connect: {e}")))?;
    link.call(|c| {
        c.authenticate(
            CallerName::Service(follower.name.clone()),
            follower.credential.clone(),
        )
    })
    .map_err(|e| match e {
        ClientError::Caller(r) => {
            FeedFailure::Refused(format!("authenticate: refused {:?}", r.code))
        }
        e => FeedFailure::Unavailable(format!("authenticate: {e}")),
    })?;
    loop {
        let caught_up = match catch_up(&session, &link, after) {
            Err(FeedFailure::Rotated(_)) => {
                let now = current_states(&session, &link)?;
                catch_up(&session, &link, now)?
            }
            other => other?,
        };
        after = match caught_up {
            Some(next) => next,
            None => return Ok(session.last_cursor()),
        };
        match live(&session, &link, after) {
            Live::Stopped => return Ok(session.last_cursor()),
            Live::Ended(resume) => after = resume,
            Live::Failed(e) => return Err(e),
        }
    }
}

/// A refused read or subscription, as the session's failure.
fn refused(call: &str, r: &ReadRefusal) -> FeedFailure {
    match (r.code, r.first_cursor) {
        (ReadRefusalCode::HistoryRotated, Some(first)) => FeedFailure::Rotated(first),
        _ => FeedFailure::Refused(format!("{call}: {}", r.code.code())),
    }
}

/// The lowest position a log can hold.
const LOWEST: Position = Position::new(0, 0);

/// Checks that the feed's log still has its beginning, after a call from
/// `start` was answered.
///
/// `start` is never refused: on a rotated log it means the first event that
/// is left. A position before that event is refused `history_rotated`, so
/// one event is asked for after the lowest position there is. Its answer is
/// not used. A log is never un-rotated, so asking after the call also covers
/// a rotation just before it.
fn still_from_the_beginning(link: &Link) -> Result<(), FeedFailure> {
    let asked = link.call(|c| {
        c.read(&ReadParams {
            after: After::Cursor(LOWEST),
            filter: None,
            limit: Some(1),
        })
    });
    match asked {
        Ok(_) => Ok(()),
        // An empty log: nothing was rotated away.
        Err(ClientError::Read(r))
            if r.code == ReadRefusalCode::CursorAhead && r.head == Some(Cursor::Start) =>
        {
            Ok(())
        }
        Err(ClientError::Read(r)) => Err(refused("read from the beginning", &r)),
        Err(e) => Err(FeedFailure::Unavailable(format!(
            "read from the beginning: {e}"
        ))),
    }
}

/// Hands over the current state of every session the service is served, and
/// returns the cursor that is as of.
fn current_states(s: &Session<'_>, link: &Link) -> Result<After, FeedFailure> {
    let read = link.call(|c| {
        c.state::<SessionsListResult>(method::SESSIONS_LIST, &SessionsListParams::default())
    });
    let now = match read {
        Ok(now) => now,
        // The gateway's answer while it cannot reach the kernel.
        Err(ClientError::Read(r)) if r.code == ReadRefusalCode::ReadFailed => {
            return Err(FeedFailure::Unavailable(format!(
                "read the sessions' states: {}",
                r.code.code()
            )));
        }
        Err(ClientError::Read(r)) => return Err(refused("read the sessions' states", &r)),
        Err(e) => {
            return Err(FeedFailure::Unavailable(format!(
                "read the sessions' states: {e}"
            )));
        }
    };
    (s.on_news)(News::States(&now.sessions));
    s.apply(now.cursor)?;
    Ok(After::from(now.cursor))
}

/// Reads pages from `after` to the log's head, applying each page's cursor.
/// Returns `None` when `stop` is set.
fn catch_up(s: &Session<'_>, link: &Link, after: After) -> Result<Option<After>, FeedFailure> {
    let mut after = after;
    loop {
        if s.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let page = link.call(|c| {
            c.read(&ReadParams {
                after,
                filter: None,
                limit: Some(500),
            })
        });
        let ReadResult { events, next, head } = match page {
            Ok(r) => r,
            Err(ClientError::Read(r)) => return Err(refused("read", &r)),
            Err(e) => return Err(FeedFailure::Unavailable(format!("read: {e}"))),
        };
        if after == After::Start {
            still_from_the_beginning(link)?;
        }
        (s.on_news)(News::Events(&events));
        s.apply(next)?;
        after = After::from(next);
        if next == head {
            return Ok(Some(after));
        }
    }
}

/// Follows the live subscription from `after` until it ends or `stop` is
/// set.
fn live(s: &Session<'_>, link: &Link, after: After) -> Live {
    let subscribed = link.call(|c| {
        let params = SubscribeParams {
            after,
            filter: None,
        };
        c.subscribe_bounded(&params, s.follower.timing.live_queue)
    });
    let subscription = match subscribed {
        Ok(subscription) => subscription,
        Err(ClientError::Read(r)) => return Live::Failed(refused("subscribe", &r)),
        Err(e) => return Live::Failed(FeedFailure::Unavailable(format!("subscribe: {e}"))),
    };
    if after == After::Start
        && let Err(e) = still_from_the_beginning(link)
    {
        return Live::Failed(e);
    }
    loop {
        if s.stop.load(Ordering::Relaxed) {
            return Live::Stopped;
        }
        // Nothing more is read from the connection. What is still queued is
        // read again, from the stored cursor.
        if subscription.fell_behind() {
            return Live::Failed(FeedFailure::Behind);
        }
        match subscription.recv_timeout(s.follower.timing.recv_tick) {
            None => continue,
            Some(SubscriptionMessage::Batch(events)) => {
                if let Some(last) = events.last() {
                    let cursor = Cursor::At(last.position);
                    (s.on_news)(News::Events(&events));
                    if let Err(e) = s.apply(cursor) {
                        return Live::Failed(e);
                    }
                }
            }
            Some(SubscriptionMessage::End(end)) => {
                // The feed ended it (rules changed, or the subscriber fell
                // behind). Catch up by read from the cursor it names.
                if let Err(e) = s.apply(end.resume_after) {
                    return Live::Failed(e);
                }
                return Live::Ended(After::from(end.resume_after));
            }
            Some(SubscriptionMessage::KernelFailing) | Some(SubscriptionMessage::Disconnected) => {
                return Live::Failed(if subscription.fell_behind() {
                    FeedFailure::Behind
                } else {
                    FeedFailure::Unavailable("the feed connection ended".into())
                });
            }
        }
    }
}
