//! A provider's side of the wire (`provider-methods.schema.json`; kernel
//! note revision 21, sections 3.2, 3.7 and 3.9).
//!
//! A connection that authenticated as `provider:<name>` carries, besides a
//! provider's commands:
//!
//! | Method | Direction | Kernel rows |
//! |---|---|---|
//! | `provider.invoke` | kernel to provider, notification | 4 and 6 |
//! | `provider.cancel` | kernel to provider, notification | 14 |
//! | `provider.query` | kernel to provider, notification | 18 and 28 |
//! | `provider.result` | provider to kernel, request | 12, 18, 20, 20a, 27, 29 |
//! | `provider.query_answer` | provider to kernel, request | 28 |
//!
//! A provider's request is answered with an empty result once the kernel has
//! finished with it: any record it calls for is durable. A connection that
//! closes first says nothing about it, and the provider sends it again.
//!
//! **What a provider sends outside this protocol is its violation** (section
//! 3.7): a line that cannot be read, a method the wire does not have, or a
//! malformed provider message. It is handed to the service as
//! [`ProviderMessage::Invalid`] and the connection is closed with no answer.
//! A malformed `command` or read keeps that method's own refusal.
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
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::ids::{OpId, SessionId};
use crate::rpc::{self, BadRequest, Request, RequestId};
use crate::state;
use crate::wire::{LABEL_MAX, method};

/// Cancels and queries waiting on one connection before the link is full.
pub const LINK_QUEUE: usize = 256;

/// The kernel's requests waiting in the client library for a provider to
/// take them. One more ends the connection.
///
/// It must hold what a healthy provider can be sent at once: at a connection
/// the kernel asks about every operation it has no result for, up to
/// [`LINK_QUEUE`] of them, and a bound under that would end each new
/// connection the same way. Past that, a provider with this many waiting is
/// not taking its requests, whose deadlines are running. An invoke is bounded
/// by the kernel's record, so what waits here stays small.
pub const PROVIDER_QUEUE: usize = 4 * LINK_QUEUE;

/// `provider.invoke`: run a tool (rows 4 and 6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invoke {
    /// The operation: the provider's idempotency key.
    pub op: OpId,
    /// The calling session, set by the kernel, never by the call.
    pub session: SessionId,
    /// The tool, by its exact name in the launch manifest's table.
    pub tool: String,
    /// Its arguments, as the call gave them.
    pub args: Value,
    /// When the kernel stops waiting: an absolute time on its clock, in
    /// milliseconds since the Unix epoch.
    pub deadline: u64,
}

/// The params of `provider.cancel` and `provider.query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpRef {
    op: OpId,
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

    /// Reads a notification, or `None` if `m` is not one of these.
    pub fn decode(m: &str, params: Value) -> Option<Result<Self, String>> {
        let op = |p| serde_json::from_value::<OpRef>(p).map(|r| r.op);
        let decoded = match m {
            method::PROVIDER_INVOKE => serde_json::from_value(params).map(Self::Invoke),
            method::PROVIDER_CANCEL => op(params).map(Self::Cancel),
            method::PROVIDER_QUERY => op(params).map(Self::Query),
            _ => return None,
        };
        Some(match decoded {
            // In characters, as JSON Schema counts them.
            Ok(Self::Invoke(i)) if !(1..=LABEL_MAX).contains(&i.tool.chars().count()) => {
                Err(format!("{m}: a tool's name is 1 to {LABEL_MAX} characters"))
            }
            Ok(r) => Ok(r),
            Err(e) => Err(format!("{m}: {e}")),
        })
    }
}

/// `not_applied` is `true` or absent.
fn only_true<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    if bool::deserialize(d)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom("not_applied is true or absent"))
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
    /// no-apply record for it, written before this answer. Only with a
    /// failure.
    #[serde(
        default,
        deserialize_with = "only_true",
        skip_serializing_if = "std::ops::Not::not"
    )]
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
        /// What was wrong. It goes into the log, so it never quotes the
        /// message.
        detail: &'static str,
    },
}

/// The operation a message names, if its `op` can be read.
fn named_op(params: &Value) -> Option<OpId> {
    params.get("op")?.as_str()?.parse().ok()
}

impl ProviderMessage {
    /// Reads a provider's request, or `None` if `m` is not one of its two.
    /// Malformed params are [`ProviderMessage::Invalid`], tied to the
    /// operation they name if that much can be read.
    pub fn decode(m: &str, params: Value) -> Option<Self> {
        let op = named_op(&params);
        Some(match m {
            method::PROVIDER_RESULT => match serde_json::from_value::<ProviderResult>(params) {
                Ok(r) if r.ok && r.not_applied => Self::Invalid {
                    op,
                    detail: "provider.result: not_applied is only for a failure",
                },
                Ok(r) => Self::Result(r),
                Err(_) => Self::Invalid {
                    op,
                    detail: "provider.result: the params do not fit the schema",
                },
            },
            method::PROVIDER_QUERY_ANSWER => match serde_json::from_value(params) {
                Ok(a) => Self::QueryAnswer(a),
                Err(_) => Self::Invalid {
                    op,
                    detail: "provider.query_answer: the params do not fit the schema",
                },
            },
            _ => return None,
        })
    }
}

/// A line on a provider's connection.
#[derive(Debug, PartialEq)]
pub(crate) enum Received {
    /// One of a provider's own messages, or a violation, with the ID to
    /// answer to.
    Provider(RequestId, ProviderMessage),
    /// A method every caller has: it keeps its own answer and refusals.
    Ordinary(Result<Request, BadRequest>),
}

/// Whether `m` is a client method that every caller may name.
fn ordinary(m: &str) -> bool {
    matches!(
        m,
        method::AUTHENTICATE
            | method::COMMAND
            | method::EVENT_READ
            | method::EVENT_SUBSCRIBE
            | method::EVENT_UNSUBSCRIBE
    ) || state::method::ALL.contains(&m)
}

/// Reads a line from a provider's connection.
pub(crate) fn receive(line: &[u8]) -> Received {
    let violation =
        |id, op, detail| Received::Provider(id, ProviderMessage::Invalid { op, detail });
    match rpc::parse_request(line) {
        Ok(r) if ordinary(&r.method) => Received::Ordinary(Ok(r)),
        Ok(r) => {
            let op = named_op(&r.params);
            match ProviderMessage::decode(&r.method, r.params) {
                Some(m) => Received::Provider(r.id, m),
                None => violation(r.id, op, "a method the wire does not have"),
            }
        }
        Err(BadRequest::Parse) => violation(Value::Null, None, "a line that is not JSON"),
        Err(BadRequest::Invalid { id, why }) => {
            // JSON, but not a request: look for what it was meant to be.
            let v: Value = serde_json::from_slice(line).unwrap_or(Value::Null);
            if v["method"].as_str().is_some_and(ordinary) {
                return Received::Ordinary(Err(BadRequest::Invalid { id, why }));
            }
            violation(id, named_op(&v["params"]), why)
        }
    }
}

/// The kernel did not finish with a provider's message or connection: it has
/// stopped, or could not write its record. The connection closes with no
/// answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotApplied;

/// The kernel's provider side, as the server needs it. Every call is made
/// from a connection's own threads, holding no lock the kernel's thread may
/// take, and may wait for that thread.
pub trait ProviderService: Send + Sync {
    /// A connection is authenticated as `provider:<name>`; `link` is how to
    /// reach it. Called before the provider is told, so a provider that has
    /// its answer is one the kernel knows is connected, and the last to be
    /// answered is the last the kernel saw. What is sent on the link before
    /// that is written after the answer.
    fn connected(&self, name: &Name, link: ProviderLink) -> Result<(), NotApplied>;

    /// A message from connection `connection` of `name`. Returns once the
    /// kernel has finished with it and any record is durable.
    fn message(
        &self,
        name: &Name,
        connection: u64,
        message: ProviderMessage,
    ) -> Result<(), NotApplied>;

    /// A link that had refused a request has room again.
    fn ready(&self, name: &Name, connection: u64);

    /// The connection is gone. Called once for each
    /// [`connected`](Self::connected) that succeeded.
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

impl LinkState {
    fn idle(&self) -> bool {
        self.queue.is_empty() && !self.writing
    }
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
            ProviderRequest::Invoke(_) => st.idle(),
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

    /// Whether an invoke would be taken now. If not, and the link is open,
    /// [`ProviderService::ready`] says when.
    pub fn ready_for_invoke(&self) -> bool {
        let mut st = self.state();
        if st.closed {
            return false;
        }
        let idle = st.idle();
        st.wanted |= !idle;
        idle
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

    /// The schema's `tool_name`: 1 to 256 characters, not bytes.
    #[test]
    fn an_invokes_tool_name_is_bounded_in_characters() {
        let accepted = |tool: String| {
            let params = json!({"op": "g1.2", "session": "7", "tool": tool,
                                "args": {}, "deadline": 9});
            ProviderRequest::decode("provider.invoke", params)
                .unwrap()
                .is_ok()
        };
        assert!(accepted("\u{4e2d}".repeat(256)));
        assert!(!accepted("a".repeat(257)));
        assert!(!accepted(String::new()));
    }

    /// Section 3.7: a violation is tied to the operation it names where that
    /// can be read, and its detail never quotes the message.
    #[test]
    fn a_malformed_message_is_tied_to_its_operation_where_it_can_be() {
        let read = |v: Value| receive(&serde_json::to_vec(&v).unwrap());
        let request = |m: &str, params: Value| rpc::request(&json!(4), m, params);
        for (line, named) in [
            (
                request("provider.result", json!({"op": "g1.2", "ok": "PRIVATE"})),
                Some(op(2)),
            ),
            (
                request("provider.PRIVATE", json!({"op": "g1.2"})),
                Some(op(2)),
            ),
            (
                request("provider.query_answer", json!({"op": "PRIVATE"})),
                None,
            ),
            // No ID, so not a request, but it names its operation.
            (
                rpc::notification("provider.result", json!({"op": "g1.2"})),
                Some(op(2)),
            ),
            (json!(["PRIVATE"]), None),
        ] {
            match read(line.clone()) {
                Received::Provider(_, ProviderMessage::Invalid { op, detail }) => {
                    assert_eq!(op, named, "{line}");
                    assert!(!detail.contains("PRIVATE"), "{detail}");
                }
                other => panic!("{line}: {other:?}"),
            }
        }
        assert!(matches!(
            receive(b"{not json"),
            Received::Provider(_, ProviderMessage::Invalid { op: None, .. })
        ));
    }

    /// A malformed command or read is not a violation: it keeps its own
    /// refusal, whichever part of it is malformed.
    #[test]
    fn a_method_every_caller_has_is_ordinary_even_when_malformed() {
        for m in ["command", "event.read", "session.state"] {
            let line = serde_json::to_vec(&rpc::request(&json!(1), m, json!({"x": 1}))).unwrap();
            assert!(matches!(receive(&line), Received::Ordinary(Ok(_))), "{m}");
            let line = serde_json::to_vec(&rpc::notification(m, json!({}))).unwrap();
            assert!(matches!(receive(&line), Received::Ordinary(Err(_))), "{m}");
        }
    }

    /// Row 29's room: one invoke at a time leaves the gate, whatever the
    /// provider reads.
    #[test]
    fn a_link_takes_one_invoke_until_it_is_written() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let l = ProviderLink::new(1, ours);
        assert!(l.ready_for_invoke());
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
        assert!(!l.ready_for_invoke());
        assert_eq!(l.next(), Some(invoke(2)));
        assert!(l.written(), "asking for room counts as wanting it");
        l.close().unwrap();
        assert!(!l.try_send(invoke(3)));
        assert!(!l.ready_for_invoke());
        assert_eq!(l.next(), None);
    }

    #[test]
    fn cancels_and_queries_are_bounded() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let l = ProviderLink::new(1, ours);
        for n in 0..LINK_QUEUE {
            assert!(l.try_send(ProviderRequest::Query(op(n as u64))));
        }
        assert!(!l.try_send(ProviderRequest::Query(op(999))));
    }
}
