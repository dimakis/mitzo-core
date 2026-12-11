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

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use crate::cursor::{After, Position};
use crate::event::Event;
use crate::ids::{Principal, SessionId};
use crate::logged::LoggedEvent;
use crate::rules::{Filter, ReadRules, Reader, Visibility, shown};
use crate::source::{EventSource, SourceError};

/// The hub's limits (section 3.8). Each must be at least 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubConfig {
    /// Events a subscriber's buffer holds before the subscriber is dropped.
    pub subscriber_buffer: usize,
    /// Most events in one read page or one delivery.
    pub max_page: usize,
    /// Most events one read examines, visible or not. A read that reaches
    /// it returns what it has, with `next` past everything it examined.
    pub max_scan: usize,
    /// Most live subscriptions at once.
    pub max_subscribers: usize,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            subscriber_buffer: 1024,
            max_page: 256,
            max_scan: 10_000,
            max_subscribers: 64,
        }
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
        head: Position,
    },
    /// Too many live subscriptions.
    Limit,
    /// The source failed. Diagnostic detail stays in the kernel's log.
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
        "limit",
        "read_failed",
    ];
}

impl fmt::Display for ReadRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadRefusal::Invalid(why) => write!(f, "invalid: {why}"),
            ReadRefusal::CursorAhead { head } => write!(f, "cursor_ahead: the head is {head}"),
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
    /// including ones this reader may not see.
    pub next: Position,
    /// The log's head when the read began. `next == head`: nothing more yet.
    pub head: Position,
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
        resume_after: Position,
    },
    /// The subscription was ended by the hub. Resume after `resume_after`.
    Closed {
        /// Why.
        reason: CloseReason,
        /// Resume after this.
        resume_after: Position,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Dropped,
    Closed(CloseReason),
}

#[derive(Debug)]
struct SubState {
    queue: VecDeque<Arc<LoggedEvent>>,
    end: Option<End>,
}

#[derive(Debug)]
struct SubShared {
    reader: Reader,
    filter: Filter,
    rules: ReadRules,
    /// The head read just after it registered. Catch-up reads up to here;
    /// publish buffers only what is after it. Until it is set, publish
    /// buffers everything and the delivery skips what catch-up covered.
    live_floor: OnceLock<Position>,
    state: Mutex<SubState>,
    ready: Condvar,
}

struct Inner {
    source: Arc<dyn EventSource>,
    rules: RwLock<ReadRules>,
    config: HubConfig,
    subscribers: Mutex<Vec<Weak<SubShared>>>,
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
                && config.max_page > 0
                && config.max_scan > 0
                && config.max_subscribers > 0,
            "every hub limit must be at least 1: {config:?}"
        );
        Self {
            inner: Arc::new(Inner {
                source,
                rules: RwLock::new(rules),
                config,
                subscribers: Mutex::new(Vec::new()),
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
        self.inner
            .rules
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the read rules. Every subscription that is not the owner's
    /// is closed with [`CloseReason::RulesChanged`], so none keeps reading
    /// under rules that no longer hold.
    pub fn set_rules(&self, rules: ReadRules) {
        *self
            .inner
            .rules
            .write()
            .unwrap_or_else(PoisonError::into_inner) = rules;
        self.close_where(CloseReason::RulesChanged, |s| s.reader != Reader::Owner);
    }

    /// Ends every subscription with [`CloseReason::Shutdown`].
    pub fn shutdown(&self) {
        self.close_where(CloseReason::Shutdown, |_| true);
    }

    fn close_where(&self, reason: CloseReason, pick: impl Fn(&SubShared) -> bool) {
        let subs = lock(&self.inner.subscribers);
        for sub in subs.iter().filter_map(Weak::upgrade) {
            if pick(&sub) {
                let mut st = lock(&sub.state);
                if st.end.is_none() {
                    st.end = Some(End::Closed(reason));
                }
                sub.ready.notify_all();
            }
        }
    }

    /// The number of live subscriptions.
    pub fn subscriber_count(&self) -> usize {
        let mut subs = lock(&self.inner.subscribers);
        subs.retain(|w| w.strong_count() > 0);
        subs.len()
    }

    /// Delivers a durable step's events to the subscribers. Called by the
    /// kernel core after the step's flush receipt. Never blocks on a
    /// subscriber and never reads the source.
    pub fn publish(&self, events: &[LoggedEvent]) {
        if events.is_empty() {
            return;
        }
        let shared: Vec<Arc<LoggedEvent>> = events.iter().cloned().map(Arc::new).collect();
        {
            let mut openers = lock(&self.inner.openers);
            for e in &shared {
                if let (Event::SessionOpening(o), Some(s)) = (&e.event, &e.session) {
                    openers
                        .entry(s.clone())
                        .or_insert_with(|| o.opened_by.clone());
                }
            }
        }
        let mut subs = lock(&self.inner.subscribers);
        subs.retain(|w| w.strong_count() > 0);
        for sub in subs.iter().filter_map(Weak::upgrade) {
            let wanted: Vec<&Arc<LoggedEvent>> = shared
                .iter()
                .filter(|e| {
                    sub.live_floor.get().is_none_or(|f| e.position > *f) && self.prefilter(&sub, e)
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
                if st.queue.len() >= self.inner.config.subscriber_buffer {
                    st.end = Some(End::Dropped);
                    break;
                }
                st.queue.push_back(Arc::clone(e));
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

    fn resolve(after: After, head: Position) -> Result<Position, ReadRefusal> {
        match after {
            After::Start => Ok(Position::START),
            After::Head => Ok(head),
            After::Cursor(p) if p > head => Err(ReadRefusal::CursorAhead { head }),
            After::Cursor(p) => Ok(p),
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
        let start = Self::resolve(req.after, head)?;
        let (events, next) = self.scan(reader, &rules, &req.filter, start, head, limit)?;
        Ok(Page { events, next, head })
    }

    /// Reads visible events after `start`, up to and including `upto`.
    fn scan(
        &self,
        reader: &Reader,
        rules: &ReadRules,
        filter: &Filter,
        start: Position,
        upto: Position,
        limit: usize,
    ) -> Result<(Vec<LoggedEvent>, Position), ReadRefusal> {
        let max_scan = self.inner.config.max_scan;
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
                return Err(ReadRefusal::ReadFailed(SourceError {
                    stage: "read_gap",
                    detail: format!("source returned nothing after {cursor} below its head {upto}"),
                }));
            }
            for e in &batch {
                if e.position <= cursor {
                    return Err(ReadRefusal::ReadFailed(SourceError {
                        stage: "read_order",
                        detail: format!("source returned {} after {}", e.position, cursor),
                    }));
                }
                if e.position > upto {
                    break 'outer;
                }
                cursor = e.position;
                scanned += 1;
                if filter.matches(e)
                    && let Some(v) = self.visible(reader, rules, e)
                {
                    out.push(v);
                    if out.len() == limit {
                        break 'outer;
                    }
                }
                if scanned == max_scan {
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
        let rules = self.rules();
        self.authorize(reader, &rules, &req.filter)?;
        let mut subs = lock(&self.inner.subscribers);
        subs.retain(|w| w.strong_count() > 0);
        if subs.len() >= self.inner.config.max_subscribers {
            return Err(ReadRefusal::Limit);
        }
        let shared = Arc::new(SubShared {
            reader: reader.clone(),
            filter: req.filter.clone(),
            rules,
            live_floor: OnceLock::new(),
            state: Mutex::new(SubState {
                queue: VecDeque::new(),
                end: None,
            }),
            ready: Condvar::new(),
        });
        subs.push(Arc::downgrade(&shared));
        drop(subs);
        // Register first, then read the head, with no hub lock held: the core
        // may hold its own lock while it publishes (rule 4), so reading the
        // source under the subscribers lock could deadlock. Any step
        // published before registering is within this head (rule 2); any
        // published after is buffered, and the delivery skips those that
        // catch-up already covers.
        let head = self.inner.source.head();
        let start = Self::resolve(req.after, head)?;
        let floor = *shared.live_floor.get_or_init(|| head);
        Ok(Subscription {
            hub: self.clone(),
            shared,
            floor,
            cursor: start,
            finished: false,
        })
    }
}

/// A live subscription. Dropping it unsubscribes.
#[derive(Debug)]
pub struct Subscription {
    hub: Hub,
    shared: Arc<SubShared>,
    /// The head just after it registered: catch-up reads up to here.
    floor: Position,
    /// The last position given to or skipped for this subscriber.
    cursor: Position,
    finished: bool,
}

impl Subscription {
    /// The last position delivered or skipped: where to resume after.
    pub fn cursor(&self) -> Position {
        self.cursor
    }

    /// Whether it is still catching up from the log.
    pub fn catching_up(&self) -> bool {
        self.cursor < self.floor
    }

    /// The next delivery, waiting up to `timeout` (`None`: no limit).
    /// `Ok(None)`: nothing within the timeout. After `Dropped` or `Closed`,
    /// every call returns the same end again.
    pub fn next(&mut self, timeout: Option<Duration>) -> Result<Option<Delivery>, ReadRefusal> {
        let deadline = timeout.map(|t| Instant::now() + t);
        while self.catching_up() {
            let st_end = lock(&self.shared.state).end;
            if let Some(End::Closed(reason)) = st_end {
                return Ok(Some(self.end(End::Closed(reason))));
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
            let popped: Vec<Arc<LoggedEvent>> = {
                let mut st = lock(&self.shared.state);
                loop {
                    if !st.queue.is_empty() {
                        break;
                    }
                    if let Some(end) = st.end {
                        drop(st);
                        return Ok(Some(self.end(end)));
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
                let n = st.queue.len().min(self.hub.inner.config.max_page);
                st.queue.drain(..n).collect()
            };
            let mut out = Vec::with_capacity(popped.len());
            for e in &popped {
                if e.position <= self.cursor {
                    // Buffered before the floor was set; catch-up gave it.
                    continue;
                }
                self.cursor = e.position;
                if let Some(v) = self.hub.visible(&self.shared.reader, &self.shared.rules, e) {
                    out.push(v);
                }
            }
            if !out.is_empty() {
                return Ok(Some(Delivery::Events(out)));
            }
        }
    }

    fn end(&mut self, end: End) -> Delivery {
        self.finished = true;
        match end {
            End::Dropped => Delivery::Dropped {
                resume_after: self.cursor,
            },
            End::Closed(reason) => Delivery::Closed {
                reason,
                resume_after: self.cursor,
            },
        }
    }

    /// Whether it has ended (dropped or closed).
    pub fn is_finished(&self) -> bool {
        self.finished
    }
}
