//! The web tools' own connection to the kernel, as `provider:web`.
//!
//! **Calls run side by side**, up to [`AT_ONCE`] of them, because a page can
//! be slow. That is why they are not the tool provider's ([`crate::provider`]),
//! which runs one at a time.
//!
//! **Nothing is recorded.** A read changes nothing, so one that is lost is
//! simply made again, and this provider needs no store: it also runs while the
//! database is down. When the connection ends, so do the reads on it. The
//! kernel asks about each when the provider connects again, and is told that
//! the read failed. It is not told that the read was never made, because that
//! needs a record (kernel note, section 3.2, row 18).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::OpId;
use mitzo_client_transport::provider::{
    Invoke, ProviderQueryAnswer, ProviderRequest, ProviderResult, QueryAnswer,
};
use tokio::task::{AbortHandle, JoinSet};

use super::{PROVIDER, Web};
use crate::feed::{Connect, Link, Status};
use crate::operations::{Answer, TOO_LATE};
use crate::provider::{ProviderFailure, attach, next, now, recovered, unavailable};
use crate::service::Timing;
use crate::tools::{self, Action};

/// How many reads run at once, over every session.
pub(crate) const AT_ONCE: usize = 8;

/// How many more may wait for one of those to end. One past that is refused at
/// once: it would likely wait until its time ran out.
pub(crate) const WAITING_MAX: usize = 64;

/// What the agent is told of a read that is one too many.
const TOO_MANY: &str =
    "Too many pages and searches are under way at once. Try again in a little while.";

/// How often a read that has ended is looked for.
const TICK: Duration = Duration::from_millis(20);

/// What the agent is told of a read that ended with its connection, or was
/// stopped.
const NOT_FINISHED: &str = "The read was cut short. Make it again if you still need it.";

/// Everything the provider needs, apart from its thread.
#[derive(Clone)]
pub struct WebProvider {
    /// Its name at the kernel: `provider:<name>`.
    pub name: Name,
    /// Its credential at the kernel.
    pub credential: String,
    /// The call timing.
    pub timing: Timing,
    /// How each session reaches the kernel.
    pub connect: Connect,
    /// What its tools read.
    pub web: Arc<Web>,
}

impl std::fmt::Debug for WebProvider {
    /// The credential is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebProvider")
            .field("name", &self.name)
            .field("web", &self.web)
            .finish_non_exhaustive()
    }
}

/// Runs one call. It is given up at its deadline, when the kernel stops
/// waiting.
async fn run(web: Arc<Web>, invoke: Invoke) -> Answer {
    let left = Duration::from_millis(invoke.deadline.saturating_sub(now()));
    if left.is_zero() {
        return Answer::refused(TOO_LATE);
    }
    let Some(tool) = tools::find(&invoke.tool).filter(|t| t.provider == PROVIDER) else {
        return Answer::refused(format!("There is no tool named {:?}.", invoke.tool));
    };
    let read = async {
        match (tool.action)(&invoke.args)? {
            Action::ReadWeb(ask) => web.read(ask).await,
            Action::SearchWeb(ask) => web.search(ask).await,
            other => unreachable!("not this provider's: {other:?}"),
        }
    };
    match tokio::time::timeout(left, read).await {
        Ok(said) => Answer::of(tool, said),
        Err(_) => Answer::refused(NOT_FINISHED),
    }
}

/// One connection's calls.
struct Calls<'a> {
    provider: &'a WebProvider,
    handle: &'a tokio::runtime::Handle,
    link: &'a Link<'a>,
    /// Not started yet.
    waiting: VecDeque<Invoke>,
    running: BTreeMap<OpId, AbortHandle>,
    /// Dropped with the connection, which ends them all.
    reads: JoinSet<Answer>,
}

impl Calls<'_> {
    fn take(&mut self, request: ProviderRequest) -> Result<(), ProviderFailure> {
        match request {
            ProviderRequest::Invoke(i) => {
                if self.running.len() + self.waiting.len() >= AT_ONCE + WAITING_MAX {
                    return self.give(i.op, Answer::refused(TOO_MANY));
                }
                self.waiting.push_back(i);
            }
            ProviderRequest::Cancel(op) => {
                let waited = self.waiting.len();
                self.waiting.retain(|i| i.op != op);
                let read = self.running.remove(&op);
                if let Some(read) = &read {
                    read.abort();
                }
                // Otherwise it has ended, and the kernel was told how.
                if read.is_some() || self.waiting.len() < waited {
                    self.give(op, Answer::refused(NOT_FINISHED))?;
                }
            }
            ProviderRequest::Query(op) => {
                let waits = self.waiting.iter().any(|i| i.op == op);
                if !waits && !self.running.contains_key(&op) {
                    return self.give(op, Answer::refused(NOT_FINISHED));
                }
                let answer = ProviderQueryAnswer {
                    op,
                    answer: QueryAnswer::StillRunning,
                };
                self.link
                    .call(|c| c.provider_query_answer(&answer))
                    .map_err(|e| unavailable("answer a question", &e))?;
            }
        }
        Ok(())
    }

    /// Gives the kernel what has ended, and starts what waits.
    fn step(&mut self) -> Result<(), ProviderFailure> {
        while let Some(ended) = self.reads.try_join_next_with_id() {
            let (id, answer) = match ended {
                Ok((id, answer)) => (id, answer),
                // One that was cancelled is not in `running` any more.
                Err(e) => (e.id(), Answer::refused(NOT_FINISHED)),
            };
            let op = self.running.iter().find(|(_, read)| read.id() == id);
            if let Some(op) = op.map(|(op, _)| *op) {
                self.running.remove(&op);
                self.give(op, answer)?;
            }
        }
        while self.running.len() < AT_ONCE {
            let Some(invoke) = self.waiting.pop_front() else {
                break;
            };
            let op = invoke.op;
            let read = run(Arc::clone(&self.provider.web), invoke);
            let read = self.reads.spawn_on(read, self.handle);
            self.running.insert(op, read);
        }
        Ok(())
    }

    fn give(&self, op: OpId, answer: Answer) -> Result<(), ProviderFailure> {
        let result = ProviderResult {
            op,
            ok: answer.ok,
            content: answer.content,
            // Nothing is recorded that could prove it.
            not_applied: false,
        };
        self.link
            .call(|c| c.provider_result(&result))
            .map(|_| ())
            .map_err(|e| unavailable("answer a call", &e))
    }
}

/// One session: connected, authenticated, and then answering calls until it
/// fails or `stop` is set.
pub fn run_session(
    provider: &WebProvider,
    handle: &tokio::runtime::Handle,
    stop: &AtomicBool,
    status: &Mutex<Status>,
) -> Result<(), ProviderFailure> {
    let (link, requests) = attach(
        &provider.name,
        &provider.credential,
        &provider.connect,
        provider.timing,
        stop,
    )?;
    recovered(status);
    let mut calls = Calls {
        provider,
        handle,
        link: &link,
        waiting: VecDeque::new(),
        running: BTreeMap::new(),
        reads: JoinSet::new(),
    };
    while !stop.load(Ordering::Relaxed) {
        // Everything that has come is taken before the next read starts, so a
        // cancel reaches one that still waits.
        let patience = if !calls.waiting.is_empty() && calls.running.len() < AT_ONCE {
            Duration::ZERO
        } else if calls.running.is_empty() {
            provider.timing.recv_tick
        } else {
            TICK.min(provider.timing.recv_tick)
        };
        if let Some(request) = next(&requests, patience)? {
            calls.take(request)?;
            continue;
        }
        calls.step()?;
    }
    Ok(())
}
