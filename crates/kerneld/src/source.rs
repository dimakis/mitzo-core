//! The kernel's events as the hub reads them: the [`EventSource`] seam of
//! `mitzo-client-events`, over the events the [`Mapper`](crate::events)
//! made from every durable step of the current log.
//!
//! The events are held in memory, rebuilt at each start from the steps the
//! kernel replays. Version 1 serves the current generation only (the seat's
//! decision B): after a rotation nothing from before it is replayed, and a
//! cursor from an earlier generation is refused. The wire has no
//! `history_rotated` code yet (kernel note r21 proposes it), so the refusal
//! is `read_failed`; the kernel's diagnostic has stage `history_rotated`
//! and names the first cursor held. A client can read again from the start.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use mitzo_client_events::event::Event;
use mitzo_client_events::{Cursor, EventSource, LoggedEvent, Principal, SessionId, SourceError};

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
        let st = lock(&self.st);
        let from = match after {
            Cursor::Start => 0,
            Cursor::At(p) => {
                // Positions run on across a rotation, so a cursor before a
                // rotated log's first event is from an earlier generation.
                // Its events are not held: resuming at the rotation would
                // skip them unseen, so the read is refused.
                if let Some(first) = st.events.first()
                    && matches!(first.event, Event::StoreRotated(_))
                    && p < first.position
                {
                    return Err(SourceError {
                        stage: "history_rotated",
                        detail: format!(
                            "cursor {p} is from an earlier log generation; the first cursor held is {}",
                            first.position
                        ),
                    });
                }
                st.events.partition_point(|e| e.position <= p)
            }
        };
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
}
