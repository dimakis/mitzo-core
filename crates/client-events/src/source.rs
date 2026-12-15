//! The seam between the kernel core and this crate.
//!
//! The kernel core implements [`EventSource`] over its log, and calls
//! [`Hub::publish`](crate::Hub::publish) with each step's events once the
//! step is durable. This crate never parses journal records.
//!
//! What the hub relies on, agreed with the kernel core:
//!
//! 1. An event is published only after its step is durable (section 3.12).
//! 2. [`EventSource::head`] already includes every step passed to `publish`:
//!    the head moves before, or atomically with, the publish. A subscriber
//!    that registers between them is then not missed; the hub removes the
//!    duplicate by position.
//! 3. Positions strictly increase, in publish order and in `read_after`.
//! 4. [`EventSource::session_opened_by`] may be called from a reader's
//!    thread, and is never called from inside `publish`. So the core may hold
//!    its own state lock while it calls `publish`.
//! 5. `session_revision` is the session's revision after the step.
//! 6. [`EventSource::first_cursor`], once the log has been rotated, is the
//!    position just before `store.rotated` and is at or before the head. A
//!    rotation is an offline command run while the kernel is stopped, so the
//!    value does not change while a hub reads the source.

use std::fmt;

use crate::cursor::{Cursor, Position};
use crate::ids::{Principal, SessionId};
use crate::logged::LoggedEvent;

/// Why the source could not be read. The stage and detail are for
/// diagnostics; a client is told only that the read failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError {
    /// The failing stage, a stable code such as `log_read`.
    pub stage: &'static str,
    /// What went wrong, without content or credentials.
    pub detail: String,
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "event source failed at {}: {}", self.stage, self.detail)
    }
}

impl std::error::Error for SourceError {}

/// The kernel's log, as the hub reads it.
pub trait EventSource: Send + Sync {
    /// Up to `limit` durable events after `after`, in log order. Fewer than
    /// `limit` (possibly none) means the head was reached.
    fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError>;

    /// The position of the last durable event, or [`Cursor::Start`] if the
    /// log has none.
    fn head(&self) -> Cursor;

    /// Who opened `session`, as recorded on its `session.opening`. `None` if
    /// the session is not known.
    fn session_opened_by(&self, session: &SessionId) -> Option<Principal>;

    /// After a rotation, the earliest cursor this source serves (kernel note
    /// revision 21, sections 3.10 and 3.12; decision E3). `read_after` from
    /// it returns `store.rotated` first. `None` while the log has never been
    /// rotated, which is the default.
    ///
    /// The hub refuses a cursor strictly before it. So it should be the
    /// position of the old generation's last event: then a client that had
    /// read everything is served. A source that does not know that
    /// position may return a later one that is still before
    /// `store.rotated`, such as `(S - 1, u32::MAX)` where `store.rotated` is
    /// `(S, 0)`. That loses nothing, but refuses a client that had read
    /// everything, which then reads current state. It must never return an
    /// earlier position, nor compare by step alone: a client part-way
    /// through the old generation's last step would then be served and
    /// silently miss the rest of it.
    fn first_cursor(&self) -> Option<Position> {
        None
    }
}
