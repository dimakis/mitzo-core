//! The provider's side of the wire (kernel note sections 3.2, 3.7 and 3.9).
//!
//! A connection that authenticated as `provider:<name>` carries, besides a
//! provider's commands:
//!
//! | Method | Direction | Kernel rows |
//! |---|---|---|
//! | `provider.invoke` | kernel to provider, notification | 4 and 6 |
//! | `provider.cancel` | kernel to provider, notification | 14 |
//! | `provider.query` | kernel to provider, notification | 18 and 28 |
//! | `provider.result` | provider to kernel, request | 12, 18, 20, 20a |
//! | `provider.query_answer` | provider to kernel, request | 28 |
//!
//! A provider's request is answered with an empty result once the kernel has
//! applied it. A connection that closes first says nothing about it: the
//! kernel asks again (`provider.query`) at the next connection.
//!
//! **What a provider sends outside this protocol is its violation** (section
//! 3.7): a line that cannot be read, a method the wire does not have, or a
//! malformed provider message. It is handed to the service as
//! [`ProviderMessage::Invalid`] and the connection is closed. A provider's
//! `command` and its reads keep their own refusals.
//!
//! # The link
//!
//! [`ProviderLink`] is what the kernel's thread hands requests to. It never
//! blocks. An invoke is taken only when nothing else waits to be written, so
//! at most one is ever between the kernel's send gate and the socket: every
//! other stays queued in the gate, where row 29 can still take it back.
//! Cancels and queries start no effect and wait in a bounded queue.

use std::collections::VecDeque;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use mitzo_client_events::Name;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{OpId, SessionId};
use crate::rpc;
use crate::wire::method;

/// Cancels and queries waiting on one connection before the link is full.
pub const LINK_QUEUE: usize = 256;

/// `provider.invoke`: run a tool (rows 4 and 6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invoke {
    /// The operation: the provider's idempotency key.
    pub op: OpId,
    /// The calling session, set by the kernel, never by the call.
    pub session: SessionId,
    /// The tool.
    pub tool: String,
    /// Its arguments, as the call gave them.
    pub args: Value,
    /// When the kernel stops waiting, in its milliseconds since the epoch.
    pub deadline: u64,
}

/// The params of `provider.cancel` and `provider.query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpRef {
    /// The operation.
    pub op: OpId,
}

/// What the kernel sends a provider.
#[derive(Debug, Clone, PartialEq)]
pub enum ProviderRequest {
    /// Run a tool.
    Invoke(Invoke),
    /// Stop an operation, best effort.
    Cancel(OpId),
    /// What became of an operation it was sent?
    Query(OpId),
}

fn to_value(v: &impl Serialize) -> Value {
    serde_json::to_value(v).unwrap_or_else(|e| unreachable!("wire types encode: {e}"))
}

impl ProviderRequest {
    /// The notification that carries it.
    pub fn notification(&self) -> Value {
        match self {
            Self::Invoke(i) => rpc::notification(method::PROVIDER_INVOKE, to_value(i)),
            Self::Cancel(op) => {
                rpc::notification(method::PROVIDER_CANCEL, to_value(&OpRef { op: *op }))
            }
            Self::Query(op) => {
                rpc::notification(method::PROVIDER_QUERY, to_value(&OpRef { op: *op }))
            }
        }
    }

    /// Reads a notification, or `None` if `method` is not one of these.
    pub fn decode(m: &str, params: Value) -> Option<Result<Self, String>> {
        let op = |p| serde_json::from_value::<OpRef>(p).map(|r| r.op);
        let decoded = match m {
            method::PROVIDER_INVOKE => serde_json::from_value(params).map(Self::Invoke),
            method::PROVIDER_CANCEL => op(params).map(Self::Cancel),
            method::PROVIDER_QUERY => op(params).map(Self::Query),
            _ => return None,
        };
        Some(decoded.map_err(|e| format!("{m}: {e}")))
    }
}

/// `provider.result`: how an operation ended (rows 12 and 18).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderResult {
    /// The operation.
    pub op: OpId,
    /// Whether the tool succeeded.
    pub ok: bool,
    /// What the tool returned. The kernel cuts it at its result bound.
    pub content: String,
    /// The provider never applied the operation and holds a durable
    /// no-apply record for it. Only with a failure.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_applied: bool,
}

/// What a provider says of an operation that has no result (row 28).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryAnswer {
    /// It has no record of it. Not proof that nothing happened.
    NotFound,
    /// It is still running.
    StillRunning,
}

/// `provider.query_answer` (row 28). A finished operation is answered with
/// `provider.result` instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderQueryAnswer {
    /// The operation.
    pub op: OpId,
    /// The answer.
    pub answer: QueryAnswer,
}

/// The empty result of a provider's request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderAck {}

/// What a provider sends the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderMessage {
    /// An operation's result.
    Result(ProviderResult),
    /// An answer to a query.
    QueryAnswer(ProviderQueryAnswer),
    /// Something outside the protocol (section 3.7).
    Invalid {
        /// The operation it was for, if it can be tied to one.
        op: Option<OpId>,
        /// What was wrong. Never the message's content.
        detail: String,
    },
}

impl ProviderMessage {
    /// Reads a provider's request, or `None` if `method` is not one of its
    /// two. Malformed params are [`ProviderMessage::Invalid`], tied to the
    /// operation they name if that much can be read.
    pub fn decode(m: &str, params: Value) -> Option<Self> {
        let op = params
            .get("op")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok());
        let decoded = match m {
            method::PROVIDER_RESULT => serde_json::from_value::<ProviderResult>(params)
                .map_err(|e| e.to_string())
                .and_then(|r| {
                    if r.ok && r.not_applied {
                        Err("not_applied is only for a failure".into())
                    } else {
                        Ok(Self::Result(r))
                    }
                }),
            method::PROVIDER_QUERY_ANSWER => serde_json::from_value(params)
                .map(Self::QueryAnswer)
                .map_err(|e| e.to_string()),
            _ => return None,
        };
        Some(decoded.unwrap_or_else(|e| Self::Invalid {
            op,
            detail: format!("{m}: {e}"),
        }))
    }
}

/// The kernel did not apply a provider's message: it has stopped, or could
/// not write its record. The connection closes with no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotApplied;

/// The kernel's provider side, as the server needs it. Every call is made
/// from a connection's own thread, holding no lock of the server's, and may
/// wait for the kernel's thread.
pub trait ProviderService: Send + Sync {
    /// A connection authenticated as `provider:<name>`, and its
    /// authentication has been answered. `link` is how to reach it.
    fn connected(&self, name: &Name, link: ProviderLink);

    /// A message from connection `connection` of `name`. Returns once the
    /// kernel has applied it.
    fn message(
        &self,
        name: &Name,
        connection: u64,
        message: ProviderMessage,
    ) -> Result<(), NotApplied>;

    /// A link that had refused a request has room again.
    fn ready(&self, name: &Name, connection: u64);

    /// The connection is gone. Called once for each
    /// [`connected`](Self::connected).
    fn lost(&self, name: &Name, connection: u64);
}

#[derive(Debug, Default)]
struct LinkState {
    queue: VecDeque<ProviderRequest>,
    /// The writer has taken a request and not finished writing it.
    writing: bool,
    /// A request was refused: say when there is room.
    wanted: bool,
    closed: bool,
}

#[derive(Debug)]
struct LinkInner {
    connection: u64,
    control: UnixStream,
    state: Mutex<LinkState>,
    changed: Condvar,
}

/// One provider connection, as the kernel's thread sees it.
#[derive(Debug, Clone)]
pub struct ProviderLink(Arc<LinkInner>);

impl ProviderLink {
    /// A link to `connection`, which `control` closes.
    pub(crate) fn new(connection: u64, control: UnixStream) -> Self {
        Self(Arc::new(LinkInner {
            connection,
            control,
            state: Mutex::default(),
            changed: Condvar::new(),
        }))
    }

    fn state(&self) -> MutexGuard<'_, LinkState> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The connection's number, unique within the server.
    pub fn connection(&self) -> u64 {
        self.0.connection
    }

    /// Offers a request, without blocking. `false`: not taken, and it never
    /// will be unless offered again; [`ProviderService::ready`] says when.
    pub fn try_send(&self, request: ProviderRequest) -> bool {
        let mut st = self.state();
        if st.closed {
            return false;
        }
        let room = match request {
            ProviderRequest::Invoke(_) => st.queue.is_empty() && !st.writing,
            ProviderRequest::Cancel(_) | ProviderRequest::Query(_) => st.queue.len() < LINK_QUEUE,
        };
        if !room {
            st.wanted = true;
            return false;
        }
        st.queue.push_back(request);
        drop(st);
        self.0.changed.notify_all();
        true
    }

    /// Whether the link is closed.
    pub fn is_closed(&self) -> bool {
        self.state().closed
    }

    /// Closes the connection, without blocking. Anything taken and not yet
    /// written is dropped: it counts as sent, and the kernel asks about it at
    /// the next connection.
    pub fn close(&self) -> io::Result<()> {
        self.state().closed = true;
        self.0.changed.notify_all();
        match self.0.control.shutdown(std::net::Shutdown::Both) {
            // The peer closed it first.
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            r => r,
        }
    }

    /// The next request to write; `None` once the link is closed.
    pub(crate) fn next(&self) -> Option<ProviderRequest> {
        let mut st = self.state();
        loop {
            if st.closed {
                return None;
            }
            if let Some(r) = st.queue.pop_front() {
                st.writing = true;
                return Some(r);
            }
            st = self
                .0
                .changed
                .wait(st)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The request [`next`](Self::next) gave is written. Whether to tell the
    /// service there is room.
    pub(crate) fn written(&self) -> bool {
        let mut st = self.state();
        st.writing = false;
        st.queue.is_empty() && std::mem::take(&mut st.wanted)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn op(n: u64) -> OpId {
        OpId { generation: 1, n }
    }

    fn invoke(n: u64) -> ProviderRequest {
        ProviderRequest::Invoke(Invoke {
            op: op(n),
            session: SessionId(7),
            tool: "note".into(),
            args: json!({"text": "x"}),
            deadline: 9,
        })
    }

    #[test]
    fn requests_round_trip() {
        for (r, m, params) in [
            (
                invoke(2),
                "provider.invoke",
                json!({"op": "g1.2", "session": "7", "tool": "note",
                       "args": {"text": "x"}, "deadline": 9}),
            ),
            (
                ProviderRequest::Cancel(op(2)),
                "provider.cancel",
                json!({"op": "g1.2"}),
            ),
            (
                ProviderRequest::Query(op(3)),
                "provider.query",
                json!({"op": "g1.3"}),
            ),
        ] {
            assert_eq!(r.notification(), rpc::notification(m, params.clone()));
            assert_eq!(ProviderRequest::decode(m, params), Some(Ok(r)));
        }
        assert_eq!(ProviderRequest::decode("event.batch", json!({})), None);
    }

    #[test]
    fn a_malformed_message_is_tied_to_its_operation_where_it_can_be() {
        let decode = |m: &str, p| ProviderMessage::decode(m, p);
        assert_eq!(
            decode(
                "provider.result",
                json!({"op": "g1.2", "ok": false, "content": "no", "not_applied": true})
            ),
            Some(ProviderMessage::Result(ProviderResult {
                op: op(2),
                ok: false,
                content: "no".into(),
                not_applied: true,
            }))
        );
        for p in [
            json!({"op": "g1.2", "ok": true}),
            json!({"op": "g1.2", "ok": true, "content": "x", "late": true}),
            json!({"op": "g1.2", "ok": true, "content": "x", "not_applied": true}),
        ] {
            assert!(
                matches!(
                    decode("provider.result", p.clone()),
                    Some(ProviderMessage::Invalid { op: Some(o), .. }) if o == op(2)
                ),
                "{p}"
            );
        }
        assert!(matches!(
            decode(
                "provider.query_answer",
                json!({"op": "2", "answer": "not_found"})
            ),
            Some(ProviderMessage::Invalid { op: None, .. })
        ));
        assert_eq!(decode("command", json!({})), None);
    }

    /// Row 29's room: one invoke at a time leaves the gate, whatever the
    /// provider reads.
    #[test]
    fn a_link_takes_one_invoke_until_it_is_written() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let l = ProviderLink::new(1, ours);
        assert!(l.try_send(invoke(1)));
        assert!(!l.try_send(invoke(2)));
        // A cancel follows the invoke it is about.
        assert!(l.try_send(ProviderRequest::Cancel(op(1))));
        assert_eq!(l.next(), Some(invoke(1)));
        assert!(!l.try_send(invoke(2)), "still being written");
        assert!(!l.written(), "the cancel is still to be written");
        assert_eq!(l.next(), Some(ProviderRequest::Cancel(op(1))));
        assert!(l.written(), "an invoke was refused: say there is room");
        assert!(!l.written(), "and say it once");
        assert!(l.try_send(invoke(2)));
        l.close().unwrap();
        assert!(!l.try_send(invoke(3)));
        assert_eq!(l.next(), None);
    }
}
