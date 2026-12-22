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
//!   bounded buffer; a rotated history is resumed from the first cursor
//!   the feed names, as a device resumes; a closed connection is made
//!   again from the stored cursor.
//!
//! No gap and no duplicate: every cursor written is one the feed itself
//! returned, and every read starts after the last one written. Every call
//! is bounded by a timeout; a failing or unreachable feed is returned as a
//! failure for the caller to report and retry, never turned into an empty
//! success. While the feed is down nothing is handed over and no turn is
//! touched: this process sends no command at all.

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_events::{After, Cursor, LoggedEvent, Name};
use mitzo_client_transport::wire::{
    CallerName, ReadParams, ReadRefusalCode, ReadResult, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, SubscriptionMessage};

use crate::service::Timing;
use crate::store::Store;

/// How one session reaches the feed: one Unix stream, connected afresh
/// for each attempt. The default connects to the gateway's socket; a test
/// hands over one end of a pair instead.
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
}

impl FeedFailure {
    /// The stable code for diagnostics and health.
    pub fn code(&self) -> &'static str {
        match self {
            FeedFailure::Unavailable(_) => "feed_unavailable",
            FeedFailure::Refused(_) => "feed_refused",
        }
    }
}

/// A named service's observable state, for health.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Whether its thread is running. A refused or unreachable feed still
    /// leaves it running: it retries.
    pub running: bool,
    /// The last cursor it applied, if any.
    pub cursor: Option<Cursor>,
    /// The last failure, if the feed session is not working.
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

/// Records `cursor` in the store and the status. The cursor is written
/// after the events before it are consumed, so a restart resumes exactly
/// there; a store that fails to take it ends the session.
fn apply(
    store: &Store,
    handle: &tokio::runtime::Handle,
    name: &Name,
    status: &Mutex<Status>,
    cursor: Cursor,
) -> Result<(), FeedFailure> {
    handle
        .block_on(store.apply(name, cursor))
        .map_err(|e| FeedFailure::Unavailable(format!("apply the feed cursor: {e}")))?;
    let mut s = status.lock().unwrap_or_else(PoisonError::into_inner);
    s.cursor = Some(cursor);
    s.last_error = None;
    Ok(())
}

/// Records a failure in the status, so health shows it.
fn note_failure(status: &Mutex<Status>, failure: &FeedFailure) {
    let mut s = status.lock().unwrap_or_else(PoisonError::into_inner);
    s.last_error = Some(format!("{}: {}", failure.code(), failure));
}

impl std::fmt::Display for FeedFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FeedFailure::Unavailable(d) => write!(f, "the feed is unavailable: {d}"),
            FeedFailure::Refused(d) => write!(f, "the feed refused this caller: {d}"),
        }
    }
}

/// Connects to the feed, bounded by `timeout`.
fn connect(follower: &Follower, timeout: Duration) -> Result<Client, ClientError> {
    let stream = (follower.connect)().map_err(ClientError::Io)?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(ClientError::Io)?;
    Client::from_stream(stream).map_err(ClientError::Io)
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

/// What a session's halves share: the connected client, the service it
/// belongs to, its store and status, and the stop flag.
struct Session<'a> {
    client: &'a Client,
    follower: &'a Follower,
    store: &'a Store,
    handle: &'a tokio::runtime::Handle,
    stop: &'a AtomicBool,
    status: &'a Mutex<Status>,
    on_event: &'a dyn Fn(&[LoggedEvent]),
}

/// One feed session: connected, authenticated, caught up and then live,
/// until it fails or `stop` is set. Returns the last cursor applied.
pub fn run_session(
    follower: &Follower,
    store: &Store,
    handle: &tokio::runtime::Handle,
    stop: &AtomicBool,
    status: &Mutex<Status>,
    on_event: &dyn Fn(&[LoggedEvent]),
) -> Result<Cursor, FeedFailure> {
    let client = connect(follower, follower.timing.call_timeout)
        .map_err(|e| FeedFailure::Unavailable(format!("connect: {e}")))?;
    client
        .authenticate(
            CallerName::Service(follower.name.clone()),
            follower.credential.clone(),
        )
        .map_err(|e| match e {
            ClientError::Caller(r) => {
                FeedFailure::Refused(format!("authenticate: refused {:?}", r.code))
            }
            e => FeedFailure::Unavailable(format!("authenticate: {e}")),
        })?;
    let session = Session {
        client: &client,
        follower,
        store,
        handle,
        stop,
        status,
        on_event,
    };
    let mut after = load_cursor(store, handle, &follower.name, status);
    loop {
        after = match catch_up(&session, after)? {
            Some(next) => next,
            None => return Ok(last_cursor(status)),
        };
        match live(&session, after) {
            Live::Stopped => return Ok(last_cursor(status)),
            Live::Ended(resume) => after = resume,
            Live::Failed(e) => return Err(e),
        }
    }
}

/// The stored cursor as a place to read after. A store that cannot be read
/// fails loudly (health carries the failure) and the session starts from
/// the beginning: the cursor is only where to resume, and the feed's events
/// are content-free, so nothing is lost by rebuilding.
fn load_cursor(
    store: &Store,
    handle: &tokio::runtime::Handle,
    name: &Name,
    status: &Mutex<Status>,
) -> After {
    match handle.block_on(store.cursor(name)) {
        Ok(Some(c)) => After::from(c),
        Ok(None) => After::Start,
        Err(e) => {
            let failure = FeedFailure::Unavailable(format!("read the stored cursor: {e}"));
            note_failure(status, &failure);
            After::Start
        }
    }
}

/// Reads pages from `after` to the log's head, applying each page's cursor.
/// Returns `None` when `stop` is set.
fn catch_up(s: &Session<'_>, after: After) -> Result<Option<After>, FeedFailure> {
    let Session {
        client,
        follower,
        store,
        handle,
        stop,
        status,
        on_event,
    } = s;
    let mut after = after;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let ReadResult { events, next, head } = match client.read(&ReadParams {
            after,
            filter: None,
            limit: Some(500),
        }) {
            Ok(r) => r,
            Err(ClientError::Read(r)) if r.code == ReadRefusalCode::HistoryRotated => {
                // The feed says where it can serve from; resume there, as a
                // device does. What is between is each session's current
                // state, which a content-free feed re-delivers in any case.
                let Some(first) = r.first_cursor else {
                    return Err(FeedFailure::Unavailable(
                        "read: history_rotated without a first cursor".into(),
                    ));
                };
                apply(store, handle, &follower.name, status, Cursor::At(first))?;
                after = After::Cursor(first);
                continue;
            }
            Err(ClientError::Read(r)) => {
                return Err(FeedFailure::Refused(format!("read: {}", r.code.code())));
            }
            Err(e) => return Err(FeedFailure::Unavailable(format!("read: {e}"))),
        };
        on_event(&events);
        apply(store, handle, &follower.name, status, next)?;
        after = After::from(next);
        if next == head {
            return Ok(Some(after));
        }
    }
}

/// Follows the live subscription from `after` until it ends or `stop` is
/// set.
fn live(s: &Session<'_>, after: After) -> Live {
    let Session {
        client,
        follower,
        store,
        handle,
        stop,
        status,
        on_event,
    } = s;
    let subscription = match client.subscribe(&SubscribeParams {
        after,
        filter: None,
    }) {
        Ok(s) => s,
        Err(ClientError::Read(r)) => {
            return Live::Failed(FeedFailure::Refused(format!(
                "subscribe: {}",
                r.code.code()
            )));
        }
        Err(e) => return Live::Failed(FeedFailure::Unavailable(format!("subscribe: {e}"))),
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            return Live::Stopped;
        }
        match subscription.recv_timeout(follower.timing.recv_tick) {
            None => continue,
            Some(SubscriptionMessage::Batch(events)) => {
                if let Some(last) = events.last() {
                    let cursor = Cursor::At(last.position);
                    on_event(&events);
                    if let Err(e) = apply(store, handle, &follower.name, status, cursor) {
                        return Live::Failed(e);
                    }
                }
            }
            Some(SubscriptionMessage::End(end)) => {
                // The feed ended it (rules changed, or the subscriber fell
                // behind). Catch up by read from the cursor it names.
                if let Err(e) = apply(store, handle, &follower.name, status, end.resume_after) {
                    return Live::Failed(e);
                }
                return Live::Ended(After::from(end.resume_after));
            }
            Some(SubscriptionMessage::KernelFailing) | Some(SubscriptionMessage::Disconnected) => {
                return Live::Failed(FeedFailure::Unavailable("the feed connection ended".into()));
            }
        }
    }
}

/// The status's cursor, as the session's result.
fn last_cursor(status: &Mutex<Status>) -> Cursor {
    status
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .cursor
        .unwrap_or(Cursor::Start)
}
