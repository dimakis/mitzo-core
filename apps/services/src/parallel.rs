//! A provider whose calls run side by side, up to [`AT_ONCE`] of them, because
//! what they ask is on the internet and can be slow. That is why they are not
//! the tool provider's ([`crate::provider`]), which runs one at a time. The web
//! ([`crate::web`]) and Google ([`crate::gws`]) each have one.
//!
//! **Nothing is recorded**, so such a provider needs no store and also runs
//! while the database is down. What that means for a call that is cut short
//! depends on whether it may change something ([`Begun::changes`]):
//!
//! - **A read** is reported as failed, and can simply be made again. The kernel
//!   is not told that it was never made, because that needs a record (kernel
//!   note, section 3.2, row 18).
//! - **A change** is never reported as failed, because nobody knows. The kernel
//!   gets no answer, so once the call's time is over it tells the agent that
//!   the outcome is not known and not to try again (row 13). If it asks later,
//!   the answer is that there is no record (row 28).
//!
//! When the connection ends, so do the calls on it.

use std::collections::{BTreeMap, VecDeque};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::OpId;
use mitzo_client_transport::provider::{
    Invoke, ProviderQueryAnswer, ProviderRequest, ProviderResult, QueryAnswer,
};
use tokio::task::{AbortHandle, JoinSet};

use crate::feed::{Connect, Link, Status};
use crate::operations::{Answer, NEVER_RAN, TOO_LATE};
use crate::provider::{ProviderFailure, attach, next, now, recovered, unavailable};
use crate::service::Timing;
use crate::tools::{self, Tool};

/// How many calls run at once, over every session.
pub(crate) const AT_ONCE: usize = 8;

/// How many more may wait for one of those to end. One past that is refused at
/// once: it would likely wait until its time ran out.
pub(crate) const WAITING_MAX: usize = 64;

/// How often a call that has ended is looked for.
const TICK: Duration = Duration::from_millis(20);

/// A call on its way to its answer, or to none if nobody can say what it did.
pub(crate) type Running = Pin<Box<dyn Future<Output = Option<Answer>> + Send>>;

/// A call that has begun.
pub(crate) struct Begun {
    /// Whether it may change something.
    pub(crate) changes: bool,
    /// What it does. Dropped, it stops.
    pub(crate) run: Running,
}

/// What a provider's calls do.
pub(crate) trait Runs: Send + Sync + std::fmt::Debug {
    /// Where its failures are reported from.
    fn stage(&self) -> &'static str;
    /// What the agent is told of a call that is one too many.
    fn too_many(&self) -> &'static str;
    /// What the agent is told of a read that was stopped.
    fn cut_short(&self) -> &'static str;
    /// Whether none of its calls can change anything.
    fn only_reads(&self) -> bool;
    /// Begins the call `invoke` of `tool`, for which the kernel waits for
    /// `left`. The error is told to the agent, and nothing was done.
    fn begin(
        self: Arc<Self>,
        tool: &'static Tool,
        invoke: Invoke,
        left: Duration,
    ) -> Result<Begun, String>;
}

/// Everything such a provider needs, apart from its thread.
#[derive(Clone)]
pub(crate) struct ParallelProvider {
    /// Its name at the kernel: `provider:<name>`.
    pub(crate) name: Name,
    /// Its credential at the kernel.
    pub(crate) credential: String,
    /// The call timing.
    pub(crate) timing: Timing,
    /// How each session reaches the kernel.
    pub(crate) connect: Connect,
    /// What its tools do.
    pub(crate) runs: Arc<dyn Runs>,
}

impl std::fmt::Debug for ParallelProvider {
    /// The credential is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParallelProvider")
            .field("name", &self.name)
            .field("runs", &self.runs)
            .finish_non_exhaustive()
    }
}

impl ParallelProvider {
    fn begin(&self, invoke: Invoke) -> Result<Begun, String> {
        let left = Duration::from_millis(invoke.deadline.saturating_sub(now()));
        if left.is_zero() {
            return Err(TOO_LATE.into());
        }
        let tool = tools::find(&invoke.tool)
            .filter(|t| t.provider == self.name.as_str())
            .ok_or_else(|| format!("There is no tool named {:?}.", invoke.tool))?;
        Arc::clone(&self.runs).begin(tool, invoke, left)
    }
}

/// A call that runs.
struct Call {
    task: AbortHandle,
    changes: bool,
}

/// One connection's calls.
struct Calls<'a> {
    provider: &'a ParallelProvider,
    handle: &'a tokio::runtime::Handle,
    link: &'a Link,
    /// Not started yet.
    waiting: VecDeque<Invoke>,
    running: BTreeMap<OpId, Call>,
    /// Dropped with the connection, which ends them all.
    tasks: JoinSet<Option<Answer>>,
}

impl Calls<'_> {
    fn take(&mut self, request: ProviderRequest) -> Result<(), ProviderFailure> {
        let runs = &self.provider.runs;
        match request {
            ProviderRequest::Invoke(i) => {
                if self.running.len() + self.waiting.len() >= AT_ONCE + WAITING_MAX {
                    return self.give(i.op, Answer::refused(runs.too_many()));
                }
                self.waiting.push_back(i);
            }
            ProviderRequest::Cancel(op) => {
                let waited = self.waiting.len();
                self.waiting.retain(|i| i.op != op);
                if self.waiting.len() < waited {
                    return self.give(op, Answer::refused(NEVER_RAN));
                }
                // A change goes on to its end, so that what it did is known.
                // One that is not running has ended, and the kernel was told
                // how if anybody knows.
                if self.running.get(&op).is_some_and(|call| !call.changes)
                    && let Some(read) = self.running.remove(&op)
                {
                    read.task.abort();
                    return self.give(op, Answer::refused(runs.cut_short()));
                }
            }
            ProviderRequest::Query(op) => {
                let waits = self.waiting.iter().any(|i| i.op == op);
                let answer = if waits || self.running.contains_key(&op) {
                    QueryAnswer::StillRunning
                } else if runs.only_reads() {
                    return self.give(op, Answer::refused(runs.cut_short()));
                } else {
                    QueryAnswer::NotFound
                };
                self.link
                    .call(|c| c.provider_query_answer(&ProviderQueryAnswer { op, answer }))
                    .map_err(|e| unavailable("answer a question", &e))?;
            }
        }
        Ok(())
    }

    /// Gives the kernel what has ended, and starts what waits.
    fn step(&mut self) -> Result<(), ProviderFailure> {
        while let Some(ended) = self.tasks.try_join_next_with_id() {
            let (id, answer) = match ended {
                Ok((id, answer)) => (id, Some(answer)),
                Err(e) => (e.id(), None),
            };
            // One that was cancelled is not in `running` any more.
            let op = self.running.iter().find(|(_, call)| call.task.id() == id);
            let Some((op, changes)) = op.map(|(op, call)| (*op, call.changes)) else {
                continue;
            };
            self.running.remove(&op);
            let cut_short = || Answer::refused(self.provider.runs.cut_short());
            // A task that gave nothing failed here.
            let answer = answer.unwrap_or_else(|| (!changes).then(cut_short));
            if let Some(answer) = answer {
                self.give(op, answer)?;
            }
        }
        while self.running.len() < AT_ONCE {
            let Some(invoke) = self.waiting.pop_front() else {
                break;
            };
            let op = invoke.op;
            match self.provider.begin(invoke) {
                Err(why) => self.give(op, Answer::refused(why))?,
                Ok(Begun { changes, run }) => {
                    let task = self.tasks.spawn_on(run, self.handle);
                    self.running.insert(op, Call { task, changes });
                }
            }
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
pub(crate) fn run_session(
    provider: &ParallelProvider,
    handle: &tokio::runtime::Handle,
    stop: &Arc<AtomicBool>,
    status: &Mutex<Status>,
) -> Result<(), ProviderFailure> {
    let (link, _, requests) = attach(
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
        tasks: JoinSet::new(),
    };
    while !stop.load(Ordering::Relaxed) {
        // Everything that has come is taken before the next call starts, so a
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
