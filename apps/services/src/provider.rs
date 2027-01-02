//! The tool provider: one connection to the kernel, as `provider:mitzo`, on
//! which it is asked to run the tools of [`crate::tools`] (application spec,
//! section 9, slice 15; kernel note, sections 3.2 and 3.7).
//!
//! **One call at a time, in the order they came.** Each call's answer is
//! recorded with its effect ([`crate::operations`]), then sent, then dropped
//! once the kernel has it. A tool that waits for something slow would hold
//! up the others: it belongs to a provider of its own. The work-item service
//! is on this machine, and a request to it is given up after
//! [`crate::work_service::TIMEOUT`].
//!
//! **A change outside the store may be left open.** If the work-item service
//! was sent a change and its answer was lost, the kernel is not answered,
//! because nobody knows. The same request is sent again between calls, at
//! growing intervals, and on every new connection, until the service says
//! what became of it. Then the kernel is told, asked or not: in time, the
//! agent gets its result, and later the kernel closes the open outcome.
//!
//! **After a break the kernel asks.** When a connection ends, whatever was
//! waiting here is left alone. The kernel asks about each operation it has
//! no answer for when the provider connects again, and each is answered from
//! the store: with its result, as never applied, or as still running if it is
//! a change left open.
//!
//! **While the store does not answer, the provider stays away.** It does not
//! connect, so the kernel denies a call at once as `provider_unavailable`
//! and the turn goes on, where a call taken here would wait for its deadline.
//!
//! **It serves one kernel data directory.** With another credential than the
//! one its tables were first used with, it does not connect either, and says
//! why in health ([`ProviderFailure::KernelChanged`]).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mitzo_client_events::Name;
use mitzo_client_transport::ids::OpId;
use mitzo_client_transport::provider::{
    PROVIDER_QUEUE, ProviderQueryAnswer, ProviderRequest, ProviderResult, QueryAnswer,
};
use mitzo_client_transport::wire::AuthenticateResult;
use mitzo_client_transport::{ClientError, ProviderInbound, ProviderRequests};

use crate::feed::{Connect, Link, Status};
use crate::inbox::connections::Connections;
use crate::knowledge::Library;
use crate::operations::{Answer, Outcome};
use crate::service::Timing;
use crate::store::Store;
use crate::work_service::{self, WorkService};
use crate::{Diagnostic, DiagnosticSink};

/// Everything the provider needs, apart from its thread.
#[derive(Clone)]
pub struct ToolProvider {
    /// Its name at the kernel: `provider:<name>`.
    pub name: Name,
    /// Its credential at the kernel.
    pub credential: String,
    /// The call timing.
    pub timing: Timing,
    /// How each session reaches the kernel.
    pub connect: Connect,
    /// Where its connection is added, for the inbox's rows from agents.
    pub connections: Arc<Connections>,
    /// The owner's published knowledge.
    pub knowledge: Arc<Library>,
    /// The work-item service, if there is one.
    pub work_items: Option<WorkService>,
    /// Where a failure of that service is reported.
    pub diag: DiagnosticSink,
}

impl std::fmt::Debug for ToolProvider {
    /// The credential is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolProvider")
            .field("name", &self.name)
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

/// Why a provider's session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderFailure {
    /// The kernel could not be reached, or the connection ended.
    Unavailable(String),
    /// The kernel refused this caller: `kerneld.json` does not name it, or
    /// the credential is another's. Retrying does not fix it, but the
    /// configuration can be fixed while this process runs.
    Refused(String),
    /// This process's own store did not answer.
    Store(String),
    /// What the store keeps belongs to another provider credential, so
    /// perhaps to another kernel data directory. The owner has to say.
    KernelChanged,
}

impl ProviderFailure {
    /// The stable code for diagnostics and health.
    pub fn code(&self) -> &'static str {
        match self {
            ProviderFailure::Unavailable(_) => "kernel_unavailable",
            ProviderFailure::Refused(_) => "caller_refused",
            ProviderFailure::Store(_) => "store_unavailable",
            ProviderFailure::KernelChanged => "kernel_store_changed",
        }
    }

    /// Why a connection could not be authenticated.
    pub(crate) fn of_authenticate(e: &ClientError) -> Self {
        match e {
            ClientError::Caller(r) => {
                ProviderFailure::Refused(format!("authenticate: refused {:?}", r.code))
            }
            e => unavailable("authenticate", e),
        }
    }
}

impl std::fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderFailure::Unavailable(d) => write!(f, "the kernel is unavailable: {d}"),
            ProviderFailure::Refused(d) => write!(f, "the kernel refused this caller: {d}"),
            ProviderFailure::Store(d) => write!(f, "the store is unavailable: {d}"),
            ProviderFailure::KernelChanged => f.write_str(
                "the saved handovers were made with another provider credential, so they may \
                 belong to a kernel data directory that was replaced. No tool runs until the \
                 owner has done what apps/services/README.md says for this",
            ),
        }
    }
}

/// Milliseconds since the Unix epoch, as a call's deadline is given. The
/// kernel is on this machine and reads the same clock.
pub(crate) fn now() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// Adds `request` to those waiting. A cancel that finds its call still
/// waiting turns it into a question about it: the answer records that it
/// never ran. One that comes later has nothing to stop.
fn queue(waiting: &mut VecDeque<ProviderRequest>, request: ProviderRequest) {
    match request {
        ProviderRequest::Cancel(op) => {
            for r in waiting {
                if matches!(r, ProviderRequest::Invoke(i) if i.op == op) {
                    *r = ProviderRequest::Query(op);
                }
            }
        }
        r => waiting.push_back(r),
    }
}

/// The longest wait before a change that was left open is asked again, in
/// retry delays.
pub(crate) const LONGEST_WAIT: u32 = 16;

/// When a change that was left open is asked again.
struct Again {
    at: Instant,
    /// The wait after that, in retry delays.
    wait: u32,
}

/// One connection's part: its calls, and the changes that are open.
struct Calls<'a> {
    provider: &'a ToolProvider,
    store: &'a Store,
    handle: &'a tokio::runtime::Handle,
    link: &'a Link,
    /// The operations outside the store that the kernel has no answer of.
    open: BTreeMap<OpId, Again>,
    /// Those whose answer the kernel was given unasked on this connection.
    /// Its question about one may have been on its way. It asks when a
    /// provider connects and not later, so no question comes after that.
    told: BTreeSet<OpId>,
}

impl Calls<'_> {
    /// Runs one operation of the store's.
    fn stored<T>(
        &self,
        operation: impl Future<Output = Result<T, String>>,
    ) -> Result<T, ProviderFailure> {
        self.handle
            .block_on(within(self.provider.timing.call_timeout, operation))
            .map_err(ProviderFailure::Store)
    }

    /// Answers what the kernel sent.
    fn serve(&mut self, request: ProviderRequest) -> Result<(), ProviderFailure> {
        match request {
            ProviderRequest::Invoke(i) => {
                let run = self.store.run(&i, now(), &self.provider.knowledge);
                let outcome = self.stored(run)?;
                self.conclude(i.op, outcome)?;
            }
            ProviderRequest::Query(op) | ProviderRequest::Cancel(op) => {
                if self.told.contains(&op) {
                    return Ok(());
                }
                let outcome = self.stored(self.store.settle(op))?;
                if !self.conclude(op, outcome)? {
                    let answer = ProviderQueryAnswer {
                        op,
                        answer: QueryAnswer::StillRunning,
                    };
                    self.link
                        .call(|c| c.provider_query_answer(&answer))
                        .map_err(|e| unavailable("answer a question", &e))?;
                }
            }
        }
        Ok(())
    }

    /// Asks again for the one that has waited longest, if its time has come.
    fn ask_again(&mut self) -> Result<(), ProviderFailure> {
        let due = self
            .open
            .iter()
            .filter(|(_, again)| again.at <= Instant::now())
            .min_by_key(|(_, again)| again.at)
            .map(|(op, _)| *op);
        let Some(op) = due else {
            return Ok(());
        };
        let outcome = self.stored(self.store.settle(op))?;
        if self.conclude(op, outcome)? {
            self.told.insert(op);
        }
        Ok(())
    }

    /// Gives the kernel the answer of `op`, once there is one. False if there
    /// is none yet: it is asked again later.
    fn conclude(&mut self, op: OpId, outcome: Outcome) -> Result<bool, ProviderFailure> {
        let answer = match outcome {
            Outcome::Answer(answer) => answer,
            Outcome::Begun { ask, earlier } => {
                let service = self.provider.work_items.as_ref();
                let asked = self
                    .handle
                    .block_on(work_service::answer(service, &ask, earlier));
                if let Some((code, detail)) = asked.trouble {
                    (self.provider.diag)(Diagnostic {
                        stage: "work_items",
                        code,
                        detail: format!("{op}: {detail}"),
                    });
                }
                let Some(answer) = asked.answer else {
                    self.leave_open(op);
                    return Ok(false);
                };
                self.stored(self.store.finish(op, &answer))?;
                answer
            }
        };
        self.give(op, answer)?;
        self.open.remove(&op);
        Ok(true)
    }

    fn leave_open(&mut self, op: OpId) {
        let wait = self.open.get(&op).map_or(1, |again| again.wait);
        let again = Again {
            at: Instant::now() + self.provider.timing.retry_delay * wait,
            wait: (wait * 2).min(LONGEST_WAIT),
        };
        self.open.insert(op, again);
    }

    /// Sends the kernel the answer of `op`, and drops it here once it is there.
    fn give(&self, op: OpId, answer: Answer) -> Result<(), ProviderFailure> {
        let result = ProviderResult {
            op,
            ok: answer.ok,
            content: answer.content,
            not_applied: !answer.ok,
        };
        self.link
            .call(|c| c.provider_result(&result))
            .map_err(|e| unavailable("answer a call", &e))?;
        self.stored(self.store.forget(op))
    }
}

pub(crate) fn unavailable(what: &str, e: &dyn std::fmt::Display) -> ProviderFailure {
    ProviderFailure::Unavailable(format!("{what}: {e}"))
}

/// Connects to the kernel as the provider `name`.
pub(crate) fn attach(
    name: &Name,
    credential: &str,
    connect: &Connect,
    timing: Timing,
    stop: &Arc<AtomicBool>,
) -> Result<(Link, AuthenticateResult, ProviderRequests), ProviderFailure> {
    let link = Link::connect(connect, timing, stop).map_err(|e| unavailable("connect", &e))?;
    let (caller, requests) = link
        .call(|c| c.authenticate_provider(name.clone(), credential))
        .map_err(|e| ProviderFailure::of_authenticate(&e))?;
    Ok((link, caller, requests))
}

/// Takes the last failure off health.
pub(crate) fn recovered(status: &Mutex<Status>) {
    status
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .last_error = None;
}

/// The kernel's next request, if one comes within `patience`.
pub(crate) fn next(
    requests: &ProviderRequests,
    patience: Duration,
) -> Result<Option<ProviderRequest>, ProviderFailure> {
    let why = match requests.recv_timeout(patience) {
        None => return Ok(None),
        Some(ProviderInbound::Request(r)) => return Ok(Some(r)),
        Some(ProviderInbound::KernelFailing) => "it is stopping",
        Some(ProviderInbound::Disconnected) if requests.fell_behind() => {
            "too many requests were waiting here"
        }
        Some(ProviderInbound::Disconnected) => "the connection ended",
    };
    Err(ProviderFailure::Unavailable(why.into()))
}

/// One session: connected, authenticated, and then answering calls until it
/// fails or `stop` is set.
pub fn run_session(
    provider: &ToolProvider,
    store: &Store,
    handle: &tokio::runtime::Handle,
    stop: &Arc<AtomicBool>,
    status: &Mutex<Status>,
) -> Result<(), ProviderFailure> {
    // Before connecting: the kernel sends calls as soon as it has a provider.
    let ours = |answer: Result<bool, String>| match answer {
        Ok(true) => Ok(()),
        Ok(false) => Err(ProviderFailure::KernelChanged),
        Err(e) => Err(ProviderFailure::Store(e)),
    };
    let limit = provider.timing.call_timeout;
    ours(handle.block_on(within(limit, store.is_for(&provider.credential))))?;

    let (link, caller, requests) = attach(
        &provider.name,
        &provider.credential,
        &provider.connect,
        provider.timing,
        stop,
    )?;
    // Only a credential the kernel took says anything about its directory.
    ours(handle.block_on(within(limit, store.claim(&provider.credential))))?;
    recovered(status);
    let link = Arc::new(link);
    let _added = provider.connections.add(&link, caller);

    let mut calls = Calls {
        provider,
        store,
        handle,
        link: &link,
        open: BTreeMap::new(),
        told: BTreeSet::new(),
    };
    for op in calls.stored(store.outside())? {
        let again = Again {
            at: Instant::now(),
            wait: 1,
        };
        calls.open.insert(op, again);
    }
    let mut waiting = VecDeque::new();
    while !stop.load(Ordering::Relaxed) {
        // Everything that has come is taken before the next call runs, so a
        // cancel reaches a call that still waits, and a connection that has
        // ended runs nothing more.
        if waiting.len() < PROVIDER_QUEUE {
            let patience = if waiting.is_empty() {
                provider.timing.recv_tick
            } else {
                Duration::ZERO
            };
            if let Some(r) = next(&requests, patience)? {
                queue(&mut waiting, r);
                continue;
            }
        }
        match waiting.pop_front() {
            Some(request) => calls.serve(request)?,
            None => calls.ask_again()?,
        }
    }
    Ok(())
}

/// Runs one store operation, for at most `limit`.
pub(crate) async fn within<T>(
    limit: Duration,
    operation: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(limit, operation)
        .await
        .unwrap_or_else(|_| Err(format!("no answer within {limit:?}")))
}

#[cfg(test)]
mod tests {
    use mitzo_client_transport::ids::{OpId, SessionId};
    use mitzo_client_transport::provider::Invoke;

    use super::*;

    /// A cancel reaches a call that has not run. It changes nothing else,
    /// and nothing at all when its call is not waiting.
    #[test]
    fn a_cancel_takes_back_a_call_that_still_waits() {
        let op = |n| OpId { generation: 1, n };
        let invoke = |n| {
            ProviderRequest::Invoke(Invoke {
                op: op(n),
                session: SessionId(1),
                tool: "handover_read".into(),
                args: serde_json::json!({}),
                deadline: 1,
            })
        };
        let mut waiting = VecDeque::new();
        for r in [
            invoke(1),
            invoke(2),
            ProviderRequest::Query(op(3)),
            ProviderRequest::Cancel(op(2)),
            ProviderRequest::Cancel(op(4)),
        ] {
            queue(&mut waiting, r);
        }
        assert_eq!(
            waiting,
            [
                invoke(1),
                ProviderRequest::Query(op(2)),
                ProviderRequest::Query(op(3))
            ]
        );
    }
}
