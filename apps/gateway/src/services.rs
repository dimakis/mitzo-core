//! The channel to the services process (application spec, section 3.4; slice
//! 18). The gateway tells services what only it knows, and learns from them
//! nothing but that they have applied it. Services deliver input that is not
//! the owner's, so what is said here decides what may reach a session:
//!
//! - **The owner's holds**, always the whole set. A stop waits a short time
//!   for services to confirm its hold and then goes ahead without them
//!   ([`HoldLink`], used by [`deliver`](crate::deliver)).
//! - **The owner's changes** to what services own, each sent until it is
//!   answered ([`changes`]).
//! - **Every session's state**, without content. Services name the cursor
//!   they are at, and the kernel's log is read from there. If the kernel can
//!   no longer read from it, they are sent each session's current state and
//!   the feed goes on from the cursor of that.
//! - **Which session works in a copy of which repository** on GitHub, always
//!   all of them ([`copies`]). Nothing that is delivered waits for it, so it is
//!   no part of the exchange below.
//!
//! When the channel comes up, services hand nothing over until they are told
//! that the exchange is complete. That is once they have applied every hold,
//! with the store read and every hold of the local file in it; every change
//! there is; and the log up to where it was when the channel came up.
//!
//! None of this is a command to the kernel, and nothing services say becomes
//! one.

pub mod changes;
pub mod copies;
#[path = "../../services/src/channel/wire.rs"]
pub mod wire;

use std::collections::{BTreeSet, VecDeque};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_events::{After, Cursor, Filter, Group, LoggedEvent};
use mitzo_client_transport::ids::SessionId;
use mitzo_client_transport::state::{SessionsListParams, SessionsListResult, method};
use mitzo_client_transport::wire::{ReadParams, ReadRefusalCode, ReadResult};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::kernel::{Connector, Kernel, Live, ReadError, code_str};
use crate::{Diagnostic, DiagnosticSink};
use changes::ServiceChanges;
use copies::SessionCopies;
use wire::{CopyOf, SessionNow, ToGateway, ToServices};

/// Where services listen, and how the gateway shows who it is.
pub struct ServicesConfig {
    /// Their socket.
    pub socket: PathBuf,
    /// The gateway's credential there.
    pub credential: String,
    /// How long a stop waits for them to confirm its hold.
    pub confirm: Duration,
}

impl std::fmt::Debug for ServicesConfig {
    /// Without the credential.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServicesConfig")
            .field("socket", &self.socket)
            .field("confirm", &self.confirm)
            .finish_non_exhaustive()
    }
}

/// How the channel is paced.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The wait before something that failed is tried again.
    pub retry: Duration,
    /// The longest services may take to answer. Past it the channel is made
    /// again.
    pub answer: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            retry: Duration::from_secs(1),
            answer: Duration::from_secs(30),
        }
    }
}

/// How many events one message carries at most, while the log is followed.
const EVENTS_MAX: usize = 500;

/// The owner's holds, as the deliverer has them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct HoldSet {
    /// Goes up whenever `sessions` changes.
    n: u64,
    /// Whether these are all: the store has been read, and holds each.
    complete: bool,
    /// The held sessions.
    sessions: BTreeSet<SessionId>,
}

/// What services have confirmed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Confirmed {
    /// Whether they are connected.
    up: bool,
    /// The latest set they have applied.
    n: u64,
}

/// The deliverer's end of the holds.
#[derive(Debug)]
pub struct HoldLink {
    set: watch::Sender<HoldSet>,
    confirmed: watch::Receiver<Confirmed>,
    wait: Duration,
    /// A set that a stop waited for in vain. Until services confirm it or a
    /// later one, no other stop waits: they are not answering, and stopping
    /// several sessions must not take several times as long.
    gave_up: u64,
}

/// The channel's end of them.
#[derive(Debug)]
pub struct HoldsEnd {
    set: watch::Receiver<HoldSet>,
    confirmed: watch::Sender<Confirmed>,
}

/// Both ends. A stop waits up to `wait` for its hold to be confirmed.
pub fn hold_link(wait: Duration) -> (HoldLink, HoldsEnd) {
    let (set, sets) = watch::channel(HoldSet::default());
    let (confirmed, confirmations) = watch::channel(Confirmed::default());
    (
        HoldLink {
            set,
            confirmed: confirmations,
            wait,
            gave_up: 0,
        },
        HoldsEnd {
            set: sets,
            confirmed,
        },
    )
}

impl HoldLink {
    /// Passes the held sessions on. `complete` says that they are all there
    /// are, and each in the store.
    pub(crate) fn pass_on(&self, sessions: impl Iterator<Item = u64>, complete: bool) {
        let sessions: BTreeSet<SessionId> = sessions.map(SessionId).collect();
        self.set.send_if_modified(|set| {
            let changed = set.sessions != sessions;
            if changed {
                set.sessions = sessions;
                set.n += 1;
            }
            // Taken over in any case, also when the sessions changed.
            let before = std::mem::replace(&mut set.complete, complete);
            changed || before != complete
        });
    }

    /// Whether services have applied what was last passed on.
    pub(crate) fn confirmed(&self) -> bool {
        self.confirmed.borrow().n >= self.set.borrow().n
    }

    /// Waits until they have, for the configured time at most. Does not wait
    /// for services that are not connected: they hand nothing over, and are
    /// told of the hold before they do.
    pub(crate) async fn confirms(&mut self) -> bool {
        let n = self.set.borrow().n;
        let mut confirmed = self.confirmed.clone();
        let now = *confirmed.borrow();
        if now.n < n && now.up && now.n >= self.gave_up {
            let settled = confirmed.wait_for(|c| c.n >= n || !c.up);
            if tokio::time::timeout(self.wait, settled).await.is_err() {
                self.gave_up = n;
            }
        }
        self.confirmed()
    }

    /// Waits until what services have confirmed changes. Never returns once
    /// the channel's end has gone.
    pub(crate) async fn changed(&mut self) {
        if self.confirmed.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
impl HoldsEnd {
    /// Services are connected from now on, or are not.
    pub(crate) fn connected(&self, up: bool) {
        self.confirmed.send_modify(|c| c.up = up);
    }

    /// They have applied what was last passed on.
    pub(crate) fn confirm(&self) {
        let n = self.set.borrow().n;
        self.confirmed.send_modify(|c| c.n = n);
    }

    /// Waits until exactly `sessions` are passed on. Returns whether they are
    /// said to be all there are.
    pub(crate) async fn passed_on(&mut self, sessions: &[u64]) -> bool {
        let sessions: BTreeSet<SessionId> = sessions.iter().copied().map(SessionId).collect();
        let set = self.set.wait_for(|set| set.sessions == sessions).await;
        set.expect("the deliverer is there").complete
    }
}

/// The channel, kept up by [`Services::run`].
pub struct Services {
    /// Makes a connection to services' socket.
    pub connect: Connector,
    /// The gateway's credential there.
    pub credential: String,
    /// The kernel whose sessions are forwarded.
    pub kernel: Kernel,
    /// The owner's holds.
    pub holds: HoldsEnd,
    /// The owner's changes.
    pub changes: Arc<ServiceChanges>,
    /// The sessions' working copies. Without it there are none.
    pub copies: Option<Arc<SessionCopies>>,
    /// Where failures are reported.
    pub diag: DiagnosticSink,
    /// Its pace.
    pub timing: Timing,
}

impl std::fmt::Debug for Services {
    /// Without the credential.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services")
            .field("kernel", &self.kernel)
            .field("holds", &self.holds)
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

/// Why a connection ended: a stable code, and what happened.
type Ended = (&'static str, String);

fn protocol(what: impl Into<String>) -> Ended {
    ("services_protocol", what.into())
}

/// One message for services, and who waits for its answer.
struct Say {
    message: ToServices,
    answer: Option<oneshot::Sender<ToGateway>>,
}

/// One connection, for the tasks that have something to say. Services answer
/// in the order they are asked.
#[derive(Clone)]
struct Line {
    say: mpsc::Sender<Say>,
    within: Duration,
}

impl Line {
    async fn say(
        &self,
        message: ToServices,
        answer: Option<oneshot::Sender<ToGateway>>,
    ) -> Result<(), Ended> {
        let said = self.say.send(Say { message, answer }).await;
        said.map_err(|_| ("services_lost", "the connection has ended".into()))
    }

    async fn ask(&self, message: ToServices) -> Result<ToGateway, Ended> {
        let kind = message.kind();
        let (answer, answered) = oneshot::channel();
        self.say(message, Some(answer)).await?;
        match tokio::time::timeout(self.within, answered).await {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) => Err(("services_lost", "the connection has ended".into())),
            Err(_) => Err((
                "services_silent",
                format!("no answer to {kind} within {:?}", self.within),
            )),
        }
    }

    /// Sends states or events, and waits until they are stored.
    async fn forward(&self, message: ToServices, to: Cursor) -> Result<(), Ended> {
        match self.ask(message).await? {
            ToGateway::Applied { cursor } if cursor == to => Ok(()),
            other => Err(protocol(format!("the feed was answered {other:?}"))),
        }
    }
}

/// Which parts of the exchange are done.
#[derive(Debug, Clone, Copy, Default)]
struct Done {
    holds: bool,
    changes: bool,
    feed: bool,
}

/// Marks services as connected, until it is dropped.
struct Up<'a>(&'a watch::Sender<Confirmed>);

impl<'a> Up<'a> {
    fn new(confirmed: &'a watch::Sender<Confirmed>) -> Self {
        confirmed.send_modify(|c| c.up = true);
        Up(confirmed)
    }
}

impl Drop for Up<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|c| c.up = false);
    }
}

/// Why no page came.
enum NoPage {
    /// The kernel no longer reads from that cursor, or its log is another.
    Moved,
    /// The kernel did not answer, or refused.
    Failed(String),
}

impl Services {
    /// Keeps the channel up until it is dropped.
    pub async fn run(self) {
        // Each failure is reported once while it repeats.
        let mut last = None;
        loop {
            let exchanged = AtomicBool::new(false);
            let (code, detail) = match self.connection(&exchanged).await {
                Ok(never) => match never {},
                Err(ended) => ended,
            };
            if exchanged.into_inner() {
                last = None;
            }
            if last.as_ref() != Some(&detail) {
                self.report(code, detail.clone());
                last = Some(detail);
            }
            tokio::time::sleep(self.timing.retry).await;
        }
    }

    fn report(&self, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage: "services_channel",
            code,
            detail,
        });
    }

    /// One connection, for as long as it lasts.
    async fn connection(&self, exchanged: &AtomicBool) -> Result<Infallible, Ended> {
        let lost = |e: std::io::Error| ("services_unreachable", e.to_string());
        let stream = (self.connect)().map_err(lost)?;
        stream.set_nonblocking(true).map_err(lost)?;
        let stream = tokio::net::UnixStream::from_std(stream).map_err(lost)?;
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::new(read);
        let cursor = tokio::time::timeout(self.timing.answer, self.hello(&mut read, &mut write))
            .await
            .map_err(|_| ("services_silent", "no answer to hello".to_owned()))??;

        let _up = Up::new(&self.holds.confirmed);
        let (say, said) = mpsc::channel(4);
        let line = Line {
            say,
            within: self.timing.answer,
        };
        let done = watch::Sender::new(Done::default());
        // None of them ends but by a failure, and then the connection does.
        tokio::select! {
            ended = talk(read, write, said) => ended,
            ended = self.send_holds(&line, &done) => ended,
            ended = self.send_changes(&line, &done) => ended,
            ended = self.send_feed(&line, &done, cursor) => ended,
            ended = self.send_copies(&line) => ended,
            ended = async {
                let all = |d: &Done| d.holds && d.changes && d.feed;
                let mut parts = done.subscribe();
                parts.wait_for(all).await.map_err(|e| protocol(e.to_string()))?;
                line.say(ToServices::Exchanged {}, None).await?;
                exchanged.store(true, Ordering::SeqCst);
                std::future::pending().await
            } => ended,
        }
    }

    /// Says who is calling. Returns where services are in the kernel's log.
    async fn hello(
        &self,
        read: &mut BufReader<impl AsyncRead + Unpin>,
        write: &mut (impl AsyncWrite + Unpin),
    ) -> Result<Option<Cursor>, Ended> {
        let lost = |e| ("services_lost", e);
        let hello = ToServices::Hello {
            version: wire::VERSION,
            caller: wire::CALLER.into(),
            credential: self.credential.clone(),
        };
        wire::write(write, &hello).await.map_err(lost)?;
        match wire::read(read, wire::LINE_MAX).await.map_err(lost)? {
            Some(ToGateway::Welcome { cursor }) => Ok(cursor),
            Some(ToGateway::Refused { code }) => {
                Err(("services_refused", format!("services refused: {code:?}")))
            }
            Some(other) => Err(protocol(format!("hello was answered {other:?}"))),
            None => Err(("services_lost", "closed without an answer".into())),
        }
    }

    /// Sends the holds, now and at every change, and says which are
    /// confirmed.
    async fn send_holds(
        &self,
        line: &Line,
        done: &watch::Sender<Done>,
    ) -> Result<Infallible, Ended> {
        let mut sets = self.holds.set.clone();
        let mut sent = None;
        loop {
            let set = sets.borrow_and_update().clone();
            if sent != Some(set.n) {
                let holds = ToServices::Holds {
                    n: set.n,
                    sessions: set.sessions,
                };
                match line.ask(holds).await? {
                    ToGateway::HoldsApplied { n } if n == set.n => {}
                    other => return Err(protocol(format!("holds were answered {other:?}"))),
                }
                sent = Some(set.n);
                self.holds.confirmed.send_modify(|c| c.n = set.n);
            }
            done.send_modify(|d| d.holds = set.complete);
            if sets.changed().await.is_err() {
                // The deliverer has gone, and the process with it.
                std::future::pending::<()>().await;
            }
        }
    }

    /// Sends every change that has no answer, now and whenever one is made.
    async fn send_changes(
        &self,
        line: &Line,
        done: &watch::Sender<Done>,
    ) -> Result<Infallible, Ended> {
        let mut made = self.changes.made();
        let mut failing = false;
        loop {
            made.borrow_and_update();
            match self.settle_changes(line).await? {
                Ok(true) => {
                    failing = false;
                    done.send_modify(|d| d.changes = true);
                    if made.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
                Ok(false) => {}
                Err(e) => {
                    if !std::mem::replace(&mut failing, true) {
                        self.report("store_unavailable", e);
                    }
                    tokio::time::sleep(self.timing.retry).await;
                }
            }
        }
    }

    /// Sends the changes that have no answer now and records what is
    /// answered. Says whether there was none; an error of the store is within.
    async fn settle_changes(&self, line: &Line) -> Result<Result<bool, String>, Ended> {
        let waiting = match self.changes.unanswered().await {
            Ok(waiting) => waiting,
            Err(e) => return Ok(Err(e)),
        };
        let none = waiting.is_empty();
        for (id, change) in waiting {
            let sent = ToServices::Change {
                id: id.clone(),
                change,
            };
            let answer = match line.ask(sent).await? {
                ToGateway::Answered { id: of, answer } if of == id => answer,
                other => return Err(protocol(format!("a change was answered {other:?}"))),
            };
            // Until this is recorded the change is sent again, and services
            // give the same answer.
            if let Err(e) = self.changes.answered(&id, answer).await {
                return Ok(Err(e));
            }
        }
        Ok(Ok(none))
    }

    /// Sends the sessions' working copies, now and whenever one more is known.
    /// While they cannot be read, services know what they were last told.
    async fn send_copies(&self, line: &Line) -> Result<Infallible, Ended> {
        let Some(copies) = &self.copies else {
            Self::tell_copies(line, 1, BTreeSet::new()).await?;
            return std::future::pending().await;
        };
        let mut recorded = copies.recorded();
        let mut index = copies.index().watch();
        let mut sent = None;
        let mut n = 0;
        let mut failing = false;
        loop {
            recorded.borrow_and_update();
            index.borrow_and_update();
            let chats = copies.index().chats();
            let known = match copies.known(&chats).await {
                Ok(known) => known,
                Err(e) => {
                    if !std::mem::replace(&mut failing, true) {
                        self.report("store_unavailable", e);
                    }
                    tokio::time::sleep(self.timing.retry).await;
                    continue;
                }
            };
            failing = false;
            if sent.as_ref() != Some(&known.copies) {
                n += 1;
                Self::tell_copies(line, n, known.copies.clone()).await?;
                sent = Some(known.copies);
            }
            // The log says something new of the chats: maybe the session that
            // an open is waiting for.
            let learns = async {
                while index.changed().await.is_ok() {
                    if !Arc::ptr_eq(&chats, &copies.index().chats()) {
                        return;
                    }
                }
                std::future::pending().await
            };
            tokio::select! {
                // `copies` holds the sender, so this is no error.
                _ = recorded.changed() => {}
                () = learns, if known.waiting => {}
            }
        }
    }

    async fn tell_copies(line: &Line, n: u64, copies: BTreeSet<CopyOf>) -> Result<(), Ended> {
        match line.ask(ToServices::Copies { n, copies }).await? {
            ToGateway::CopiesApplied { n: of } if of == n => Ok(()),
            other => Err(protocol(format!("the copies were answered {other:?}"))),
        }
    }

    /// Forwards the sessions' states from `at` on.
    async fn send_feed(
        &self,
        line: &Line,
        done: &watch::Sender<Done>,
        at: Option<Cursor>,
    ) -> Result<Infallible, Ended> {
        // Before anything is read, so that nothing falls between.
        let mut live = self.kernel.live();
        // The log's start may not be there to read from. The sessions are.
        let mut at = at.filter(|c| *c != Cursor::Start);
        loop {
            let caught_up = self.catch_up(line, at).await?;
            done.send_modify(|d| d.feed = true);
            at = Some(self.follow(line, &mut live, caught_up).await?);
        }
    }

    /// Sends what the log has after `at`, or every session's state if it
    /// cannot be read from there. Returns the log's end, once services are
    /// there.
    async fn catch_up(&self, line: &Line, mut at: Option<Cursor>) -> Result<Cursor, Ended> {
        let mut failing = false;
        loop {
            let read = match at {
                None => self.states().await.map(|now| {
                    let cursor = now.cursor;
                    let sessions = now.sessions.into_iter().map(SessionNow::from).collect();
                    (ToServices::States { cursor, sessions }, cursor, false)
                }),
                Some(after) => self.page(after).await.map(|page| {
                    let events = ToServices::Events {
                        after,
                        events: page.events.into_iter().filter_map(forwarded).collect(),
                        next: page.next,
                    };
                    // A read's `next` is past every event it looked at, also
                    // those that are not forwarded.
                    let last = page.next == page.head || page.next == after;
                    (events, page.next, last)
                }),
            };
            match read {
                Ok((message, next, last)) => {
                    failing = false;
                    if at != Some(next) {
                        line.forward(message, next).await?;
                    }
                    if last {
                        return Ok(next);
                    }
                    at = Some(next);
                }
                Err(NoPage::Moved) => at = None,
                Err(NoPage::Failed(e)) => {
                    if !std::mem::replace(&mut failing, true) {
                        self.report("kernel_read_failed", e);
                    }
                    tokio::time::sleep(self.timing.retry).await;
                }
            }
        }
    }

    /// Forwards live events after `at`, until some may have been missed.
    /// Returns where services are then.
    async fn follow(
        &self,
        line: &Line,
        live: &mut broadcast::Receiver<Live>,
        mut at: Cursor,
    ) -> Result<Cursor, Ended> {
        loop {
            let mut next = at;
            let mut events = Vec::new();
            let mut take = |batch: &[LoggedEvent]| {
                for e in batch {
                    let position = Cursor::At(e.position);
                    if position > next {
                        next = position;
                        events.extend(forwarded(e.clone()));
                    }
                }
                events.len()
            };
            let mut missed = false;
            match live.recv().await {
                Ok(Live::Events(batch)) => {
                    take(&batch);
                }
                Ok(Live::Resubscribed) | Err(RecvError::Lagged(_)) => missed = true,
                Err(RecvError::Closed) => std::future::pending().await,
            }
            // What came while services were storing the last goes together.
            while !missed {
                match live.try_recv() {
                    Ok(Live::Events(batch)) => {
                        if take(&batch) >= EVENTS_MAX {
                            break;
                        }
                    }
                    Ok(Live::Resubscribed) | Err(TryRecvError::Lagged(_)) => missed = true,
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            }
            if missed {
                // The log has all of it, from where services are.
                return Ok(at);
            }
            // Most of what the log records is content, and is not for them.
            if !events.is_empty() {
                let after = at;
                let message = ToServices::Events {
                    after,
                    events,
                    next,
                };
                line.forward(message, next).await?;
                at = next;
            }
        }
    }

    async fn page(&self, after: Cursor) -> Result<ReadResult, NoPage> {
        let read = ReadParams {
            after: After::from(after),
            filter: Some(Filter {
                session: None,
                groups: Some(BTreeSet::from(FORWARDED)),
            }),
            limit: Some(EVENTS_MAX as u64),
        };
        self.ask_kernel(move |kernel| kernel.read(&read)).await
    }

    async fn states(&self) -> Result<SessionsListResult, NoPage> {
        self.ask_kernel(|kernel| {
            kernel.state(method::SESSIONS_LIST, &SessionsListParams::default())
        })
        .await
    }

    async fn ask_kernel<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&Kernel) -> Result<T, ReadError> + Send + 'static,
    ) -> Result<T, NoPage> {
        let kernel = self.kernel.clone();
        let answer = tokio::task::spawn_blocking(move || ask(&kernel)).await;
        match answer {
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(ReadError::Refused(r)))
                if matches!(
                    r.code,
                    ReadRefusalCode::HistoryRotated | ReadRefusalCode::CursorAhead
                ) =>
            {
                Err(NoPage::Moved)
            }
            Ok(Err(ReadError::Refused(r))) => Err(NoPage::Failed(r.code.code().to_owned())),
            Ok(Err(ReadError::Gateway(code))) => Err(NoPage::Failed(code_str(code).to_owned())),
            Err(e) => Err(NoPage::Failed(format!("the read's task: {e}"))),
        }
    }
}

/// The groups services are sent: what a delivery and a room need to know.
const FORWARDED: [Group; 3] = [Group::Session, Group::Turn, Group::Operation];

/// The event as services are sent it, if they are.
fn forwarded(mut e: LoggedEvent) -> Option<LoggedEvent> {
    FORWARDED.contains(&e.event.group()).then(|| {
        e.event.strip_content();
        e
    })
}

/// Writes what is said and hands each answer to who waits for it, until the
/// connection ends.
async fn talk(
    mut read: BufReader<impl AsyncRead + Unpin>,
    mut write: impl AsyncWrite + Unpin,
    mut said: mpsc::Receiver<Say>,
) -> Result<Infallible, Ended> {
    let lost = |e| ("services_lost", e);
    let waiting = Mutex::new(VecDeque::new());
    let queue = || waiting.lock().unwrap_or_else(PoisonError::into_inner);
    let writes = async {
        while let Some(Say { message, answer }) = said.recv().await {
            if let Some(answer) = answer {
                queue().push_back(answer);
            }
            wire::write(&mut write, &message).await.map_err(lost)?;
        }
        std::future::pending().await
    };
    let reads = async {
        loop {
            let answer: ToGateway = wire::read(&mut read, wire::LINE_MAX)
                .await
                .map_err(lost)?
                .ok_or_else(|| lost("services closed the connection".into()))?;
            let first = queue().pop_front();
            let asked = first.ok_or_else(|| protocol(format!("{answer:?} answers nothing")))?;
            // Whoever asked waits until the connection ends.
            let _ = asked.send(answer);
        }
    };
    tokio::select! {
        ended = writes => ended,
        ended = reads => ended,
    }
}
