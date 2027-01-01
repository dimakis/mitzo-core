//! The tool provider: one connection to the kernel, as `provider:mitzo`, on
//! which it is asked to run the tools of [`crate::tools`] (application spec,
//! section 9, slice 15; kernel note, sections 3.2 and 3.7).
//!
//! **One call at a time, in the order they came.** Each call's answer is
//! recorded with its effect ([`crate::operations`]), then sent, then dropped
//! once the kernel has it. A tool that waits for something slow would hold
//! up the others: it belongs to a provider of its own.
//!
//! **After a break the kernel asks.** When a connection ends, whatever was
//! waiting here is left alone. The kernel asks about each operation it has
//! no answer for when the provider connects again, and each is answered from
//! the store: with its result, or as never applied.
//!
//! **While the store does not answer, the provider stays away.** It does not
//! connect, so the kernel denies a call at once as `provider_unavailable`
//! and the turn goes on, where a call taken here would wait for its deadline.
//!
//! **It serves one kernel data directory.** With another credential than the
//! one its tables were first used with, it does not connect either, and says
//! why in health ([`ProviderFailure::KernelChanged`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mitzo_client_events::Name;
use mitzo_client_transport::provider::{PROVIDER_QUEUE, ProviderRequest, ProviderResult};
use mitzo_client_transport::{ClientError, ProviderInbound};

use crate::feed::{Connect, Link, Status};
use crate::knowledge::Library;
use crate::service::Timing;
use crate::store::Store;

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
    /// The owner's published knowledge.
    pub knowledge: Arc<Library>,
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
    /// The kernel refused this provider: `kerneld.json` does not name it, or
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
            ProviderFailure::Refused(_) => "provider_refused",
            ProviderFailure::Store(_) => "store_unavailable",
            ProviderFailure::KernelChanged => "kernel_store_changed",
        }
    }
}

impl std::fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderFailure::Unavailable(d) => write!(f, "the kernel is unavailable: {d}"),
            ProviderFailure::Refused(d) => write!(f, "the kernel refused this provider: {d}"),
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
fn now() -> u64 {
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

/// One session: connected, authenticated, and then answering calls until it
/// fails or `stop` is set.
pub fn run_session(
    provider: &ToolProvider,
    store: &Store,
    handle: &tokio::runtime::Handle,
    stop: &AtomicBool,
    status: &Mutex<Status>,
) -> Result<(), ProviderFailure> {
    let unavailable = |what: &str, e: &dyn std::fmt::Display| {
        ProviderFailure::Unavailable(format!("{what}: {e}"))
    };
    // Before connecting: the kernel sends calls as soon as it has a provider.
    let ours = |answer: Result<bool, String>| match answer {
        Ok(true) => Ok(()),
        Ok(false) => Err(ProviderFailure::KernelChanged),
        Err(e) => Err(ProviderFailure::Store(e)),
    };
    let limit = provider.timing.call_timeout;
    ours(handle.block_on(within(limit, store.is_for(&provider.credential))))?;

    let link = Link::connect(&provider.connect, provider.timing, stop)
        .map_err(|e| unavailable("connect", &e))?;
    let (_, requests) = link
        .call(|c| c.authenticate_provider(provider.name.clone(), provider.credential.clone()))
        .map_err(|e| match e {
            ClientError::Caller(r) => {
                ProviderFailure::Refused(format!("authenticate: refused {:?}", r.code))
            }
            e => unavailable("authenticate", &e),
        })?;
    // Only a credential the kernel took says anything about its directory.
    ours(handle.block_on(within(limit, store.claim(&provider.credential))))?;
    status
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .last_error = None;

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
            match requests.recv_timeout(patience) {
                Some(ProviderInbound::Request(r)) => {
                    queue(&mut waiting, r);
                    continue;
                }
                Some(ProviderInbound::KernelFailing) => {
                    return Err(ProviderFailure::Unavailable("it is stopping".into()));
                }
                Some(ProviderInbound::Disconnected) => {
                    let why = if requests.fell_behind() {
                        "too many requests were waiting here"
                    } else {
                        "the connection ended"
                    };
                    return Err(ProviderFailure::Unavailable(why.into()));
                }
                None => {}
            }
        }
        let Some(request) = waiting.pop_front() else {
            continue;
        };
        let (op, answer) = handle
            .block_on(within(provider.timing.call_timeout, async {
                Ok(match request {
                    ProviderRequest::Invoke(i) => {
                        (i.op, store.run(&i, now(), &provider.knowledge).await?)
                    }
                    ProviderRequest::Query(op) | ProviderRequest::Cancel(op) => {
                        (op, store.settle(op).await?)
                    }
                })
            }))
            .map_err(ProviderFailure::Store)?;
        let result = ProviderResult {
            op,
            ok: answer.ok,
            content: answer.content,
            not_applied: !answer.ok,
        };
        link.call(|c| c.provider_result(&result))
            .map_err(|e| unavailable("answer a call", &e))?;
        handle
            .block_on(within(provider.timing.call_timeout, store.forget(op)))
            .map_err(ProviderFailure::Store)?;
    }
    Ok(())
}

/// Runs one store operation, for at most `limit`.
async fn within<T>(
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
