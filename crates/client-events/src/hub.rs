//! Reading and subscribing: `event.read` and `event.subscribe` (section
//! 3.12), without a transport.
//!
//! **A subscriber never slows the kernel.** [`Hub::publish`] never blocks
//! on a subscriber and never reads the source. Each subscriber has a bounded
//! buffer of events. One whose buffer is full is dropped: it is given what
//! is already in its buffer, then [`Delivery::Dropped`] with the cursor to
//! resume after, and it reads from there when it returns. Nothing is lost,
//! because the log is the source and the buffer is not.
//!
//! A subscription starting before the head first **catches up** by reading
//! the source on the subscriber's own thread, up to the head as it was when
//! it subscribed; events published meanwhile wait in its buffer. So a long
//! catch-up costs the kernel nothing, and a subscriber that catches up too
//! slowly to keep its buffer is dropped like any other.
//!
//! **Failures are visible.** A source that breaks the seam's rules (a gap
//! below its head, positions out of order, a step published out of order)
//! ends the read or the subscription with `read_failed`; nothing is skipped
//! in silence.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::cursor::{After, Cursor, Position};
use crate::event::Event;
use crate::ids::{Principal, SessionId};
use crate::logged::LoggedEvent;
use crate::rules::{Filter, ReadRules, Reader, Visibility, shown};
use crate::source::{EventSource, SourceError};

/// The hub's limits (section 3.8). Each must be at least 1.
///
/// A page, a delivery and a subscriber's buffer are each bounded in events
/// and in bytes, whichever comes first (section 3.12, revision 24). An
/// event is never split or cut to fit, so the byte bounds must hold the
/// largest event there can be: see [`carries`](Self::carries).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubConfig {
    /// Events a subscriber's buffer holds before the subscriber is dropped.
    pub subscriber_buffer: usize,
    /// Bytes of events, as a client receives them, that a subscriber's
    /// buffer holds before the subscriber is dropped.
    pub subscriber_bytes: usize,
    /// Most events in one read page or one delivery.
    pub max_page: usize,
    /// Most bytes of events in one read page or one delivery.
    pub max_page_bytes: usize,
    /// Most events one read examines, visible or not. A read that reaches
    /// it returns what it has, with `next` past everything it examined.
    pub max_scan: usize,
    /// Most live subscriptions at once. One that has ended does not count.
    pub max_subscribers: usize,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            subscriber_buffer: 1024,
            subscriber_bytes: 16 << 20,
            max_page: 256,
            max_page_bytes: 4 << 20,
            max_scan: 10_000,
            max_subscribers: 64,
        }
    }
}

impl HubConfig {
    /// Whether a page, a delivery and a subscriber's buffer each hold an
    /// event of `largest` bytes; if not, which does not. A kernel with a
    /// smaller bound does not start: an event larger than a subscriber's
    /// buffer would drop it `lagged` at every resume.
    pub fn carries(&self, largest: u64) -> Result<(), String> {
        for (name, bytes) in [
            ("a page or a delivery", self.max_page_bytes),
            ("a subscriber's buffer", self.subscriber_bytes),
        ] {
            if (bytes as u64) < largest {
                return Err(format!(
                    "{name} holds {bytes} bytes, and the largest event is {largest}"
                ));
            }
        }
        Ok(())
    }
}

/// Why a read or a subscription was refused. Each has a stable code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRefusal {
    /// The request is malformed (for example a limit of 0).
    Invalid(String),
    /// This reader may not read this: a provider, or a service asking for a
    /// session it does not serve. A service is not told whether the session
    /// exists.
    Forbidden,
    /// The owner named a session that does not exist.
    UnknownSession,
    /// The cursor is after the log's head: it is not from this log.
    CursorAhead {
        /// The head.
        head: Cursor,
    },
    /// The cursor is before the current log generation, which is all
    /// version 1 serves (kernel note revision 21, sections 3.10 and 3.12;
    /// decision E3). The client reads current state, then reads after
    /// `first_cursor`.
    HistoryRotated {
        /// The old generation's last record, just before `store.rotated`:
        /// the earliest cursor still served.
        first_cursor: Position,
    },
    /// Too many live subscriptions.
    Limit,
    /// The source failed, or broke the seam's rules. Diagnostic detail stays
    /// in the kernel's log.
    ReadFailed(SourceError),
}

impl ReadRefusal {
    /// The stable code on the wire.
    pub fn code(&self) -> &'static str {
        match self {
            ReadRefusal::Invalid(_) => "invalid",
            ReadRefusal::Forbidden => "forbidden",
            ReadRefusal::UnknownSession => "unknown_session",
            ReadRefusal::CursorAhead { .. } => "cursor_ahead",
            ReadRefusal::HistoryRotated { .. } => "history_rotated",
            ReadRefusal::Limit => "limit",
            ReadRefusal::ReadFailed(_) => "read_failed",
        }
    }

    /// Every code, in schema order.
    pub const CODES: &'static [&'static str] = &[
        "invalid",
        "forbidden",
        "unknown_session",
        "cursor_ahead",
        "history_rotated",
        "limit",
        "read_failed",
    ];
}

impl fmt::Display for ReadRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadRefusal::Invalid(why) => write!(f, "invalid: {why}"),
            ReadRefusal::CursorAhead { head } => write!(f, "cursor_ahead: the head is {head}"),
            ReadRefusal::HistoryRotated { first_cursor } => write!(
                f,
                "history_rotated: the earliest cursor served is {first_cursor}"
            ),
            ReadRefusal::ReadFailed(e) => write!(f, "read_failed: {e}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for ReadRefusal {}

/// `event.read`'s request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRequest {
    /// Where to start.
    pub after: After,
    /// What to read.
    pub filter: Filter,
    /// Most events to return; at most the hub's `max_page`. `None`: `max_page`.
    pub limit: Option<usize>,
}

/// `event.read`'s answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The events, in log order.
    pub events: Vec<LoggedEvent>,
    /// Read after this next time. Past every event the read examined,
    /// including ones this reader may not see; `start` if it examined none
    /// and started there.
    pub next: Cursor,
    /// The log's head when the read began; `start` for an empty log.
    /// `next == head`: nothing more yet.
    pub head: Cursor,
}

/// `event.subscribe`'s request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscribeRequest {
    /// Where to start.
    pub after: After,
    /// What to deliver.
    pub filter: Filter,
}

/// Why a subscription ended, other than by falling behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    /// The hub is shutting down.
    Shutdown,
    /// The read rules changed. Subscribe again to read under the new rules.
    RulesChanged,
}

impl CloseReason {
    /// The stable code on the wire.
    pub fn code(self) -> &'static str {
        match self {
            CloseReason::Shutdown => "shutdown",
            CloseReason::RulesChanged => "rules_changed",
        }
    }
}

/// What a subscription delivers next.
#[derive(Debug, Clone, PartialEq)]
pub enum Delivery {
    /// Events, in log order, never empty.
    Events(Vec<LoggedEvent>),
    /// The subscriber fell behind and was dropped. Read or subscribe again
    /// after `resume_after`, the last position it was given or skipped.
    Dropped {
        /// Resume after this.
        resume_after: Cursor,
    },
    /// The subscription was ended by the hub. Resume after `resume_after`.
    Closed {
        /// Why.
        reason: CloseReason,
        /// Resume after this.
        resume_after: Cursor,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Dropped,
    Closed(CloseReason),
    /// Ended by a publisher that broke the seam's rules; the subscription
    /// holds the fault.
    Faulted,
    /// Ended by [`Hub::fail`]: the source cannot go on; the hub holds why.
    Failed,
}

#[derive(Debug)]
struct SubState {
    queue: VecDeque<Held>,
    /// The bytes in `queue`.
    bytes: usize,
    end: Option<End>,
}

/// An event and its size as a client receives it, measured once however
/// many subscribers it has. A reader who may not see content is sent less;
/// the bound is on what is held.
#[derive(Debug, Clone)]
struct Held {
    event: Arc<LoggedEvent>,
    bytes: usize,
}

#[derive(Debug)]
struct SubShared {
    reader: Reader,
    filter: Filter,
    rules: ReadRules,
    /// The head read just after it registered. Catch-up reads up to here;
    /// publish buffers only what is after it. Until it is set, publish
    /// buffers everything and the delivery skips what catch-up covered.
    live_floor: OnceLock<Cursor>,
    state: Mutex<SubState>,
    ready: Condvar,
}

impl SubShared {
    fn ended(&self) -> bool {
        lock(&self.state).end.is_some()
    }
}

/// The read rules and the subscribers, under one lock, so that a change of
/// rules and a new subscription are ordered: a subscription registers under
/// the rules it was authorised by, or not at all.
#[derive(Debug)]
struct Registry {
    rules: ReadRules,
    /// Goes up with every change of rules.
    generation: u64,
    shut: bool,
    /// Set by [`Hub::fail`]: why the source cannot go on.
    failed: Option<SourceError>,
    subscribers: Vec<Weak<SubShared>>,
}

impl Registry {
    /// Forgets subscriptions that were dropped, and returns how many are
    /// still live (not ended).
    fn prune(&mut self) -> usize {
        self.subscribers.retain(|w| w.strong_count() > 0);
        self.subscribers
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|s| !s.ended())
            .count()
    }
}

struct Inner {
    source: Arc<dyn EventSource>,
    config: HubConfig,
    registry: Mutex<Registry>,
    /// Who opened each session, once known. A session's opener never changes.
    openers: Mutex<HashMap<SessionId, Principal>>,
}

impl fmt::Debug for Inner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inner")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

// A poisoned lock means a panic elsewhere while it was held. Every critical
// section here leaves its data consistent at each step, so the data is still
// sound; carry on rather than turn one panic into many.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn broken(stage: &'static str, detail: String) -> ReadRefusal {
    ReadRefusal::ReadFailed(SourceError { stage, detail })
}

/// How many times `subscribe` re-authorises when the rules change under it
/// before it gives up with `read_failed`.
const RULE_RACE_RETRIES: usize = 8;

/// The event hub: reads, subscriptions and publishing, over one source.
#[derive(Debug, Clone)]
pub struct Hub {
    inner: Arc<Inner>,
}

impl Hub {
    /// A hub over `source`. Panics if a limit in `config` is 0: that is a
    /// configuration bug, refused at start.
    pub fn new(source: Arc<dyn EventSource>, rules: ReadRules, config: HubConfig) -> Self {
        assert!(
            config.subscriber_buffer > 0
                && config.subscriber_bytes > 0
                && config.max_page > 0
                && config.max_page_bytes > 0
                && config.max_scan > 0
                && config.max_subscribers > 0,
            "every hub limit must be at least 1: {config:?}"
        );
        Self {
            inner: Arc::new(Inner {
                source,
                config,
                registry: Mutex::new(Registry {
                    rules,
                    generation: 0,
                    shut: false,
                    failed: None,
                    subscribers: Vec::new(),
                }),
                openers: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The hub's limits.
    pub fn config(&self) -> HubConfig {
        self.inner.config
    }

    /// The read rules in force.
    pub fn rules(&self) -> ReadRules {
        lock(&self.inner.registry).rules.clone()
    }

    fn rules_and_generation(&self) -> (ReadRules, u64) {
        let reg = lock(&self.inner.registry);
        (reg.rules.clone(), reg.generation)
    }

    /// Replaces the read rules. Every subscription that is not the owner's
    /// is closed with [`CloseReason::RulesChanged`], in the same critical
    /// section, so none keeps reading under rules that no longer hold.
    pub fn set_rules(&self, rules: ReadRules) {
        let mut reg = lock(&self.inner.registry);
        reg.rules = rules;
        reg.generation += 1;
        Self::close_where(&reg, CloseReason::RulesChanged, |s| {
            s.reader != Reader::Owner
        });
    }

    /// Ends every subscription with [`CloseReason::Shutdown`]. A subscription
    /// made afterwards ends at once, the same way.
    pub fn shutdown(&self) {
        let mut reg = lock(&self.inner.registry);
        reg.shut = true;
        Self::close_where(&reg, CloseReason::Shutdown, |_| true);
    }

    /// The source cannot go on past what it holds (for example, the kernel
    /// could not map a durable step to events). Every subscription is given
    /// what it already has, then ends with `read_failed`; one made
    /// afterwards ends the same way once it has caught up; and a read is
    /// given every event before the failure, then a read that finds nothing
    /// more at the head is refused `read_failed` rather than told there is
    /// nothing more yet. The first failure is the one reported.
    pub fn fail(&self, error: SourceError) {
        let mut reg = lock(&self.inner.registry);
        if reg.failed.is_none() {
            reg.failed = Some(error);
        }
        for sub in reg.subscribers.iter().filter_map(Weak::upgrade) {
            let mut st = lock(&sub.state);
            if st.end.is_none() {
                st.end = Some(End::Failed);
            }
            sub.ready.notify_all();
        }
    }

    fn failure(&self) -> Option<SourceError> {
        lock(&self.inner.registry).failed.clone()
    }

    fn close_where(reg: &Registry, reason: CloseReason, pick: impl Fn(&SubShared) -> bool) {
        for sub in reg.subscribers.iter().filter_map(Weak::upgrade) {
            if pick(&sub) {
                let mut st = lock(&sub.state);
                if st.end.is_none() {
                    st.end = Some(End::Closed(reason));
                }
                sub.ready.notify_all();
            }
        }
    }

    /// The number of live subscriptions: subscribed, not dropped, not ended.
    pub fn subscriber_count(&self) -> usize {
        lock(&self.inner.registry).prune()
    }

    /// Delivers a durable step's events to the subscribers. Called by the
    /// kernel core after the step's flush receipt. Never blocks on a
    /// subscriber and never reads the source.
    pub fn publish(&self, events: &[LoggedEvent]) {
        if events.is_empty() {
            return;
        }
        let shared: Vec<Held> = events
            .iter()
            .map(|e| Held {
                bytes: e.encoded_len(),
                event: Arc::new(e.clone()),
            })
            .collect();
        {
            let mut openers = lock(&self.inner.openers);
            for Held { event: e, .. } in &shared {
                if let (Event::SessionOpening(o), Some(s)) = (&e.event, &e.session) {
                    openers
                        .entry(s.clone())
                        .or_insert_with(|| o.opened_by.clone());
                }
            }
        }
        let mut reg = lock(&self.inner.registry);
        reg.subscribers.retain(|w| w.strong_count() > 0);
        for sub in reg.subscribers.iter().filter_map(Weak::upgrade) {
            let wanted: Vec<&Held> = shared
                .iter()
                .filter(|Held { event: e, .. }| {
                    sub.live_floor
                        .get()
                        .is_none_or(|f| Cursor::At(e.position) > *f)
                        && self.prefilter(&sub, e)
                })
                .collect();
            if wanted.is_empty() {
                continue;
            }
            let mut st = lock(&sub.state);
            if st.end.is_some() {
                continue;
            }
            for e in wanted {
                // An event alone in the buffer is always held, whatever its
                // size: dropped for it, the subscriber would be dropped
                // again at every resume.
                let full = st.queue.len() >= self.inner.config.subscriber_buffer
                    || (!st.queue.is_empty()
                        && st.bytes + e.bytes > self.inner.config.subscriber_bytes);
                if full {
                    st.end = Some(End::Dropped);
                    break;
                }
                st.bytes += e.bytes;
                st.queue.push_back(e.clone());
            }
            sub.ready.notify_all();
        }
    }

    /// Whether to buffer `e` for `sub`. Decided from what is known without
    /// the source; when the answer needs the source, the event is buffered
    /// and the delivery decides.
    fn prefilter(&self, sub: &SubShared, e: &LoggedEvent) -> bool {
        if !sub.filter.matches(e) {
            return false;
        }
        match sub.rules.visibility_known(&sub.reader, e, None) {
            Ok(v) => v != Visibility::Hidden,
            Err(session) => match lock(&self.inner.openers).get(session) {
                Some(p) => {
                    sub.rules.visibility_known(&sub.reader, e, Some(Some(p)))
                        != Ok(Visibility::Hidden)
                }
                None => true,
            },
        }
    }

    fn opener(&self, session: &SessionId) -> Option<Principal> {
        if let Some(p) = lock(&self.inner.openers).get(session) {
            return Some(p.clone());
        }
        let p = self.inner.source.session_opened_by(session)?;
        lock(&self.inner.openers).insert(session.clone(), p.clone());
        Some(p)
    }

    fn visible(&self, reader: &Reader, rules: &ReadRules, e: &LoggedEvent) -> Option<LoggedEvent> {
        let v = rules.visibility(reader, e, |s| self.opener(s));
        shown(e, v)
    }

    fn authorize(
        &self,
        reader: &Reader,
        rules: &ReadRules,
        filter: &Filter,
    ) -> Result<(), ReadRefusal> {
        if !rules.may_read(reader) {
            return Err(ReadRefusal::Forbidden);
        }
        if let Some(session) = &filter.session {
            match reader {
                Reader::Owner => {
                    if self.opener(session).is_none() {
                        return Err(ReadRefusal::UnknownSession);
                    }
                }
                Reader::Service(name) => {
                    if !rules.serves(name, session, self.opener(session).as_ref()) {
                        return Err(ReadRefusal::Forbidden);
                    }
                }
                Reader::Provider(_) => return Err(ReadRefusal::Forbidden),
            }
        }
        Ok(())
    }

    /// Where a read or a subscription starts. `first` is the earliest cursor
    /// the source still serves after a rotation ([`EventSource::first_cursor`]):
    /// `start` begins there, at `store.rotated`, and an earlier cursor is
    /// refused `history_rotated`. A `first` past the head breaks seam rule 6
    /// and is reported as `read_failed`, like the seam's other breaches.
    fn resolve(after: After, head: Cursor, first: Option<Position>) -> Result<Cursor, ReadRefusal> {
        if let Some(f) = first
            && Cursor::At(f) > head
        {
            return Err(broken(
                "first_cursor_ahead",
                format!("first_cursor {f} is past the head {head}"),
            ));
        }
        match after {
            After::Start => Ok(first.map_or(Cursor::Start, Cursor::At)),
            After::Head => Ok(head),
            After::Cursor(p) if Cursor::At(p) > head => Err(ReadRefusal::CursorAhead { head }),
            After::Cursor(p) => match first {
                Some(first_cursor) if p < first_cursor => {
                    Err(ReadRefusal::HistoryRotated { first_cursor })
                }
                _ => Ok(Cursor::At(p)),
            },
        }
    }

    /// `event.read`: the events this reader may see after a cursor.
    pub fn read(&self, reader: &Reader, req: &ReadRequest) -> Result<Page, ReadRefusal> {
        let rules = self.rules();
        self.authorize(reader, &rules, &req.filter)?;
        let limit = match req.limit {
            None => self.inner.config.max_page,
            Some(0) => return Err(ReadRefusal::Invalid("limit must be at least 1".into())),
            Some(n) => n.min(self.inner.config.max_page),
        };
        let head = self.inner.source.head();
        let start = Self::resolve(req.after, head, self.inner.source.first_cursor())?;
        let (events, next) = self.scan(reader, &rules, &req.filter, start, head, limit)?;
        // After a failure, nothing more will come: a read that reaches the
        // head with nothing left to give is not told "nothing more yet".
        // Events it did find are returned first; the next read, from the
        // head, is the one refused.
        if events.is_empty()
            && next == head
            && let Some(e) = self.failure()
        {
            return Err(ReadRefusal::ReadFailed(e));
        }
        Ok(Page { events, next, head })
    }

    /// Reads visible events after `start`, up to and including `upto`: at
    /// most `limit` of them, and at most a page's bytes, though always one
    /// if there is one. The returned cursor is past everything examined and
    /// before what did not fit.
    fn scan(
        &self,
        reader: &Reader,
        rules: &ReadRules,
        filter: &Filter,
        start: Cursor,
        upto: Cursor,
        limit: usize,
    ) -> Result<(Vec<LoggedEvent>, Cursor), ReadRefusal> {
        let max_scan = self.inner.config.max_scan;
        let max_bytes = self.inner.config.max_page_bytes;
        let mut bytes = 0usize;
        let mut out = Vec::new();
        let mut cursor = start;
        let mut scanned = 0usize;
        'outer: while out.len() < limit && scanned < max_scan && cursor < upto {
            let chunk = limit.max(64).min(max_scan - scanned);
            let batch = self
                .inner
                .source
                .read_after(cursor, chunk)
                .map_err(ReadRefusal::ReadFailed)?;
            if batch.is_empty() {
                return Err(broken(
                    "read_gap",
                    format!("source returned nothing after {cursor} below its head {upto}"),
                ));
            }
            for e in &batch {
                let at = Cursor::At(e.position);
                if at <= cursor {
                    return Err(broken(
                        "read_order",
                        format!("source returned {} after {cursor}", e.position),
                    ));
                }
                if at > upto {
                    // The head is an event, so something at or before it
                    // follows the cursor. The source skipped it.
                    return Err(broken(
                        "read_gap",
                        format!(
                            "source returned {} after {cursor}, past its head {upto}",
                            e.position
                        ),
                    ));
                }
                if filter.matches(e)
                    && let Some(v) = self.visible(reader, rules, e)
                {
                    bytes += v.encoded_len();
                    if bytes > max_bytes && !out.is_empty() {
                        break 'outer;
                    }
                    out.push(v);
                }
                cursor = at;
                scanned += 1;
                if out.len() == limit || scanned == max_scan || cursor == upto {
                    break 'outer;
                }
            }
        }
        Ok((out, cursor))
    }

    /// `event.subscribe`: events after a cursor, as they are appended.
    pub fn subscribe(
        &self,
        reader: &Reader,
        req: &SubscribeRequest,
    ) -> Result<Subscription, ReadRefusal> {
        let mut attempt = 0;
        let shared = loop {
            // Authorise outside the lock: it may ask the source who opened a
            // session, and the source must never be read under a hub lock
            // (rule 4). Then register only if the rules are still the ones
            // it was authorised by.
            let (rules, generation) = self.rules_and_generation();
            self.authorize(reader, &rules, &req.filter)?;
            let mut reg = lock(&self.inner.registry);
            if reg.generation != generation {
                drop(reg);
                attempt += 1;
                if attempt >= RULE_RACE_RETRIES {
                    return Err(broken(
                        "rules_changing",
                        "the read rules kept changing while subscribing".into(),
                    ));
                }
                continue;
            }
            if reg.prune() >= self.inner.config.max_subscribers {
                return Err(ReadRefusal::Limit);
            }
            let end = if reg.shut {
                Some(End::Closed(CloseReason::Shutdown))
            } else {
                reg.failed.as_ref().map(|_| End::Failed)
            };
            let shared = Arc::new(SubShared {
                reader: reader.clone(),
                filter: req.filter.clone(),
                rules,
                live_floor: OnceLock::new(),
                state: Mutex::new(SubState {
                    queue: VecDeque::new(),
                    bytes: 0,
                    end,
                }),
                ready: Condvar::new(),
            });
            reg.subscribers.push(Arc::downgrade(&shared));
            break shared;
        };
        // Registered first, then read the head, with no hub lock held: the
        // core may hold its own lock while it publishes (rule 4), so reading
        // the source under the registry lock could deadlock. Any step
        // published before registering is within this head (rule 2); any
        // published after is buffered, and the delivery skips those that
        // catch-up already covers.
        let head = self.inner.source.head();
        let start = Self::resolve(req.after, head, self.inner.source.first_cursor())?;
        let floor = *shared.live_floor.get_or_init(|| head);
        Ok(Subscription {
            hub: self.clone(),
            shared,
            floor,
            cursor: start,
            finished: false,
            fault: None,
        })
    }
}

/// A live subscription. Dropping it unsubscribes.
#[derive(Debug)]
pub struct Subscription {
    hub: Hub,
    shared: Arc<SubShared>,
    /// The head just after it registered: catch-up reads up to here.
    floor: Cursor,
    /// The last position given to or skipped for this subscriber.
    cursor: Cursor,
    finished: bool,
    /// A fault that ended it; every later call returns it again.
    fault: Option<ReadRefusal>,
}

impl Subscription {
    /// The last position delivered or skipped: where to resume after.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// The log's head just after it subscribed: catch-up reads up to here.
    pub fn floor(&self) -> Cursor {
        self.floor
    }

    /// Whether it is still catching up from the log.
    pub fn catching_up(&self) -> bool {
        self.cursor < self.floor
    }

    /// The next delivery, waiting up to `timeout` (`None`: no limit).
    /// `Ok(None)`: nothing within the timeout. After `Dropped` or `Closed`,
    /// every call returns the same end again. A source or publisher that
    /// broke the seam's rules ends it with `read_failed`, returned from
    /// every later call too; a failed catch-up read is returned and can be
    /// retried.
    pub fn next(&mut self, timeout: Option<Duration>) -> Result<Option<Delivery>, ReadRefusal> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let deadline = timeout.map(|t| Instant::now() + t);
        while self.catching_up() {
            let st_end = lock(&self.shared.state).end;
            if let Some(End::Closed(reason)) = st_end {
                return self.end(End::Closed(reason));
            }
            let (events, next) = self.hub.scan(
                &self.shared.reader,
                &self.shared.rules,
                &self.shared.filter,
                self.cursor,
                self.floor,
                self.hub.inner.config.max_page,
            )?;
            self.cursor = next;
            if !events.is_empty() {
                return Ok(Some(Delivery::Events(events)));
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(None);
            }
        }
        loop {
            let popped: Vec<Held> = {
                let mut st = lock(&self.shared.state);
                loop {
                    if !st.queue.is_empty() {
                        break;
                    }
                    if let Some(end) = st.end {
                        drop(st);
                        return self.end(end);
                    }
                    match deadline {
                        None => {
                            st = self
                                .shared
                                .ready
                                .wait(st)
                                .unwrap_or_else(PoisonError::into_inner)
                        }
                        Some(d) => {
                            let now = Instant::now();
                            if now >= d {
                                return Ok(None);
                            }
                            st = self
                                .shared
                                .ready
                                .wait_timeout(st, d - now)
                                .unwrap_or_else(PoisonError::into_inner)
                                .0;
                        }
                    }
                }
                let HubConfig {
                    max_page,
                    max_page_bytes,
                    ..
                } = self.hub.inner.config;
                let mut bytes = 0usize;
                let mut n = 0;
                for e in st.queue.iter().take(max_page) {
                    bytes += e.bytes;
                    if bytes > max_page_bytes && n > 0 {
                        bytes -= e.bytes;
                        break;
                    }
                    n += 1;
                }
                st.bytes -= bytes;
                st.queue.drain(..n).collect()
            };
            let mut out = Vec::with_capacity(popped.len());
            for Held { event: e, .. } in &popped {
                let at = Cursor::At(e.position);
                if at <= self.floor {
                    // Buffered before the floor was set; catch-up gave it.
                    continue;
                }
                if at <= self.cursor {
                    // After the floor yet not after what was delivered: the
                    // publisher broke rule 3. End visibly, never skip.
                    let fault = broken(
                        "publish_order",
                        format!("{} published after {}", e.position, self.cursor),
                    );
                    self.finished = true;
                    self.fault = Some(fault.clone());
                    // Ended for the hub too: it no longer counts against the
                    // limit, and publish stops feeding it.
                    lock(&self.shared.state).end = Some(End::Faulted);
                    // Deliver what was valid before it; the fault comes next.
                    if out.is_empty() {
                        return Err(fault);
                    }
                    return Ok(Some(Delivery::Events(out)));
                }
                self.cursor = at;
                if let Some(v) = self.hub.visible(&self.shared.reader, &self.shared.rules, e) {
                    out.push(v);
                }
            }
            if !out.is_empty() {
                return Ok(Some(Delivery::Events(out)));
            }
        }
    }

    fn end(&mut self, end: End) -> Result<Option<Delivery>, ReadRefusal> {
        self.finished = true;
        Ok(Some(match end {
            End::Dropped => Delivery::Dropped {
                resume_after: self.cursor,
            },
            End::Closed(reason) => Delivery::Closed {
                reason,
                resume_after: self.cursor,
            },
            End::Faulted => {
                // Set only with `self.fault`, which `next` returns first.
                return Err(self.fault.clone().unwrap_or_else(|| {
                    broken("publish_order", "ended by a fault with no record".into())
                }));
            }
            End::Failed => {
                let e = self.hub.failure().unwrap_or_else(|| SourceError {
                    stage: "source_failed",
                    detail: "ended by a failure with no record".into(),
                });
                let fault = ReadRefusal::ReadFailed(e);
                self.fault = Some(fault.clone());
                return Err(fault);
            }
        }))
    }

    /// Whether it has ended (dropped, closed, or ended by a fault).
    pub fn is_finished(&self) -> bool {
        self.finished
    }
}
