//! The kernel's events as the hub reads them: the [`EventSource`] seam of
//! `mitzo-client-events`, over the events the [`Mapper`](crate::events)
//! made from every durable step of the current log.
//!
//! The events are held in memory, rebuilt at each start from the steps the
//! kernel replays. Version 1 serves the current generation only (the seat's
//! decision B): after a rotation nothing from before it is replayed. The
//! store reports the rotation through the seam's
//! [`first_cursor`](EventSource::first_cursor) (seam rule 6; decision E3),
//! and the hub refuses an earlier cursor `history_rotated` with that
//! `first_cursor`, which the wire carries to the client.
//!
//! The old generation's last event position is not known here: its events
//! are not replayed, and `store.rotated` records only the digest of its
//! last record. So the first cursor is the seam's documented fallback,
//! `(S - 1, u32::MAX)` where `store.rotated` is at step `S`. Sequence
//! numbers run on across a rotation, so the old generation's last step is
//! `S - 1` and each of its events is at or before that cursor. That loses
//! nothing: a client whose cursor is inside step `S - 1` is refused, and
//! reads again from the start, which begins at `store.rotated`.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use mitzo_client_events::event::Event;
use mitzo_client_events::{
    Cursor, EventSource, LoggedEvent, Position, Principal, SessionId, SourceError,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct St {
    events: Vec<LoggedEvent>,
    openers: HashMap<SessionId, Principal>,
}

/// The mapped events, in log order.
#[derive(Debug, Default)]
pub struct EventStore {
    st: Mutex<St>,
}

impl EventStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one step's events. Call before publishing them, so the head
    /// already includes them (rule 2 of the seam). Positions must increase.
    pub fn append(&self, events: &[LoggedEvent]) {
        let mut st = lock(&self.st);
        for e in events {
            if let (Event::SessionOpening(o), Some(s)) = (&e.event, &e.session) {
                st.openers
                    .entry(s.clone())
                    .or_insert_with(|| o.opened_by.clone());
            }
        }
        st.events.extend(events.iter().cloned());
    }

    /// The cursor a current-state read computed at step `seq` names: the
    /// newest event the store holds at or before that step, or `start` if
    /// there is none. A client that subscribes after it is given every event
    /// of every later step and none it has already been answered with.
    /// Call once the publisher has passed `seq`, which
    /// [`KernelHandle::drive`](crate::daemon::KernelHandle::drive) ensures;
    /// a later step's events, if already appended, are after the cursor.
    pub fn cursor_at(&self, seq: u64) -> Cursor {
        let st = lock(&self.st);
        let n = st.events.partition_point(|e| e.position.seq <= seq);
        n.checked_sub(1)
            .map_or(Cursor::Start, |i| Cursor::At(st.events[i].position))
    }

    /// How many events it holds.
    pub fn len(&self) -> usize {
        lock(&self.st).events.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl EventSource for EventStore {
    fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
        // A cursor before `first_cursor` does not reach here: the hub
        // refuses it `history_rotated` first.
        let st = lock(&self.st);
        let from = st
            .events
            .partition_point(|e| Cursor::At(e.position) <= after);
        Ok(st.events[from..].iter().take(limit).cloned().collect())
    }

    fn head(&self) -> Cursor {
        lock(&self.st)
            .events
            .last()
            .map_or(Cursor::Start, |e| Cursor::At(e.position))
    }

    fn session_opened_by(&self, session: &SessionId) -> Option<Principal> {
        lock(&self.st).openers.get(session).cloned()
    }

    fn first_cursor(&self) -> Option<Position> {
        let st = lock(&self.st);
        let first = st.events.first()?;
        if !matches!(first.event, Event::StoreRotated(_)) {
            return None;
        }
        // A rotated generation follows one with at least one record, so
        // `store.rotated` is never at step 0.
        let seq = first.position.seq.checked_sub(1)?;
        Some(Position::new(seq, u32::MAX))
    }
}
