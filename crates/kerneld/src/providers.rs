//! Provider connections: between the kernel's send gate and the connections
//! that authenticated as `provider:<name>` (kernel note revision 21,
//! sections 3.2, 3.7 and 3.9).
//!
//! The kernel's rules are in the kernel. This is only the wiring:
//!
//! - [`ProviderTransport`] is the kernel's transport. It hands a provider's
//!   actions to that provider's current link and everything else to the
//!   harness driver.
//! - [`Providers`] is the transport server's provider side. It drives each
//!   connection, message and loss into the kernel, on the kernel's thread.
//!
//! **One order for both.** A link is added and removed in the same drive that
//! tells the kernel of it, so the kernel and this module always agree on
//! which connection is current: the one that authenticated last. The table
//! is touched only on the kernel's thread; its lock is never waited for.
//!
//! **The kernel's thread never waits for a provider.** A link takes one
//! invoke at a time and refuses the rest, which stay in the send gate where
//! they can still be taken back (row 29). The sessions refused are remembered
//! and offered the link in turn, one invoke each, as it drains, so one
//! session's queue does not hold up another's.
//!
//! **A stop is a crash to the log.** While the daemon stops, the connections
//! it closes itself are not reported to the kernel, so nothing is written.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};

use mitzo_client_events::Name;
use mitzo_client_transport::ids as w;
use mitzo_client_transport::provider::{
    Invoke, NotApplied, ProviderLink, ProviderMessage, ProviderRequest, ProviderService,
    QueryAnswer as WireAnswer,
};
use mitzo_journal::FileStorage;
use mitzo_kernel::Kernel;
use mitzo_kernel::admission::Refusal;
use mitzo_kernel::ids::{ProviderName, SessionId};
use mitzo_kernel::op::{ConnectionId, OpId, QueryAnswer};
use mitzo_kernel::ports::{Delivery, Dest, Outbound, ProviderAction, ProviderMsg, Transport};

use crate::convert;
use crate::daemon::{Diagnostic, DiagnosticSink, KernelGone, KernelHandle};

#[derive(Default)]
struct Table {
    links: BTreeMap<u64, ProviderLink>,
    /// Each provider's current connection: the last to authenticate.
    current: BTreeMap<ProviderName, u64>,
    /// Sessions with an action a provider's link refused, in turn.
    waiting: BTreeMap<ProviderName, VecDeque<SessionId>>,
}

/// The provider connections, shared by the two halves.
#[derive(Clone, Default)]
pub(crate) struct Links(Arc<Mutex<Table>>);

impl Links {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, name: &ProviderName, link: ProviderLink) {
        let mut t = self.table();
        t.current.insert(name.clone(), link.connection());
        t.links.insert(link.connection(), link);
    }

    fn remove(&self, name: &ProviderName, connection: u64) {
        let mut t = self.table();
        t.links.remove(&connection);
        if t.current.get(name) == Some(&connection) {
            t.current.remove(name);
        }
    }

    fn current(&self, name: &ProviderName) -> Option<ProviderLink> {
        let t = self.table();
        t.links.get(t.current.get(name)?).cloned()
    }

    /// Offers `request` to the provider's current link.
    fn offer(&self, name: &ProviderName, session: SessionId, request: ProviderRequest) -> bool {
        // A query is not an action of the session's gate: refused, it is
        // dropped, and asked again at the next connection.
        let queued_at_gate = !matches!(request, ProviderRequest::Query(_));
        let taken = self.current(name).is_some_and(|l| l.try_send(request));
        if !taken && queued_at_gate {
            let mut t = self.table();
            let waiting = t.waiting.entry(name.clone()).or_default();
            if !waiting.contains(&session) {
                waiting.push_back(session);
            }
        }
        taken
    }

    /// The next session to offer the provider's link to, if it can take an
    /// invoke.
    fn next_waiting(&self, name: &ProviderName) -> Option<SessionId> {
        if !self.current(name)?.ready_for_invoke() {
            return None;
        }
        self.table().waiting.get_mut(name)?.pop_front()
    }
}

fn wire_op(op: OpId) -> w::OpId {
    w::OpId {
        generation: op.generation,
        n: op.n,
    }
}

fn request(action: &ProviderAction) -> ProviderRequest {
    match action {
        ProviderAction::Invoke {
            op,
            session,
            tool,
            args,
            deadline,
        } => ProviderRequest::Invoke(Invoke {
            op: wire_op(*op),
            session: w::SessionId(session.0),
            tool: tool.to_string(),
            args: args.clone(),
            deadline: *deadline,
        }),
        ProviderAction::Cancel { op } => ProviderRequest::Cancel(wire_op(*op)),
        ProviderAction::Query { op } => ProviderRequest::Query(wire_op(*op)),
    }
}

fn message(m: ProviderMessage) -> ProviderMsg {
    match m {
        ProviderMessage::Result(r) => ProviderMsg::Result {
            op: convert::op(r.op),
            ok: r.ok,
            content: r.content,
            not_applied: r.not_applied,
        },
        ProviderMessage::QueryAnswer(a) => ProviderMsg::QueryAnswer {
            op: convert::op(a.op),
            answer: match a.answer {
                WireAnswer::NotFound => QueryAnswer::NotFound,
                WireAnswer::StillRunning => QueryAnswer::StillRunning,
            },
        },
        ProviderMessage::Invalid { op, detail } => ProviderMsg::Invalid {
            op: op.map(convert::op),
            detail: detail.to_owned(),
        },
    }
}

/// The kernel's transport: providers by their links, the harness by the
/// driver's own transport.
pub(crate) struct ProviderTransport {
    pub(crate) harness: Box<dyn Transport + Send>,
    pub(crate) links: Links,
    pub(crate) diag: DiagnosticSink,
}

impl Transport for ProviderTransport {
    fn try_send(&mut self, session: SessionId, dest: &Dest, action: &Outbound) -> Delivery {
        let taken = match (dest, action) {
            (Dest::Provider(name), Outbound::Provider(a)) => {
                self.links.offer(name, session, request(a))
            }
            (Dest::Provider(_), Outbound::Harness(_)) => {
                (self.diag)(Diagnostic {
                    stage: "provider",
                    code: "harness_action_for_provider",
                    session: Some(session.0.to_string()),
                    step: None,
                    detail: "a harness action addressed to a provider was not taken".into(),
                });
                false
            }
            (Dest::Harness, _) => return self.harness.try_send(session, dest, action),
        };
        if taken {
            Delivery::Sent
        } else {
            Delivery::Full
        }
    }

    fn drop_connection(&mut self, provider: &ProviderName, connection: ConnectionId) {
        let link = self.links.table().links.get(&connection.0).cloned();
        // None: it is gone already.
        if let Some(Err(e)) = link.map(|l| l.close()) {
            (self.diag)(Diagnostic {
                stage: "provider",
                code: "connection_close_failed",
                session: None,
                step: None,
                detail: format!("{provider}, connection {}: {e}", connection.0),
            });
        }
    }
}

/// Offers the provider's link to the sessions waiting for it, on the
/// kernel's thread.
fn pump(k: &mut Kernel<FileStorage>, links: &Links, name: &ProviderName) -> Result<(), Refusal> {
    while let Some(session) = links.next_waiting(name) {
        k.transport_ready(session, &Dest::Provider(name.clone()))?;
    }
    Ok(())
}

/// The transport server's provider side.
pub(crate) struct Providers {
    pub(crate) kernel: KernelHandle,
    pub(crate) links: Links,
    /// The daemon is stopping (see the module documentation).
    pub(crate) stopping: Arc<AtomicBool>,
    pub(crate) diag: DiagnosticSink,
}

impl Providers {
    fn diagnose(&self, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage: "provider",
            code,
            session: None,
            step: None,
            detail,
        });
    }

    /// Runs `f` on the kernel's thread. `Ok` once it has run and every
    /// record it wrote is durable; a failure is reported.
    fn drive(
        &self,
        name: &Name,
        what: &'static str,
        f: impl FnOnce(&mut Kernel<FileStorage>, &Links, &ProviderName, u64) -> Result<(), Refusal>
        + Send
        + 'static,
    ) -> Result<(), NotApplied> {
        let (tx, rx) = mpsc::channel();
        let (links, provider) = (self.links.clone(), ProviderName::new(name.as_str()));
        let ran = self.kernel.drive(Box::new(move |k, now| {
            // Heard: this thread waits below.
            let _heard = tx.send(f(k, &links, &provider, now));
        }));
        let refused = match (ran, rx.recv()) {
            (Ok(()), Ok(Ok(()))) => return Ok(()),
            (_, Ok(Err(r))) => format!("{r:?}"),
            (Err(KernelGone), _) | (_, Err(_)) => "the kernel's thread has ended".into(),
        };
        self.diagnose("not_applied", format!("{name}: {what}: {refused}"));
        Err(NotApplied)
    }
}

impl ProviderService for Providers {
    fn connected(&self, name: &Name, link: ProviderLink) -> Result<(), NotApplied> {
        self.drive(name, "connected", move |k, links, provider, now| {
            // What is due goes first, while the earlier connection is still
            // the current one for both this table and the kernel.
            k.tick(now)?;
            let connection = ConnectionId(link.connection());
            links.add(provider, link);
            k.provider(provider, connection, ProviderMsg::Connected, now)?;
            pump(k, links, provider)
        })
    }

    fn message(&self, name: &Name, connection: u64, m: ProviderMessage) -> Result<(), NotApplied> {
        self.drive(name, "message", move |k, _links, provider, now| {
            k.provider(provider, ConnectionId(connection), message(m), now)
        })
    }

    fn ready(&self, name: &Name, _connection: u64) {
        // A failure is reported by `drive`; the kernel has then stopped.
        let _reported = self.drive(name, "ready", |k, links, provider, now| {
            // What is due goes first: a queued invoke whose deadline or
            // grant has passed does not leave.
            k.tick(now)?;
            pump(k, links, provider)
        });
    }

    fn lost(&self, name: &Name, connection: u64) {
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        // As for `ready`.
        let _reported = self.drive(name, "lost", move |k, links, provider, now| {
            links.remove(provider, connection);
            k.provider(provider, ConnectionId(connection), ProviderMsg::Lost, now)
        });
    }
}
