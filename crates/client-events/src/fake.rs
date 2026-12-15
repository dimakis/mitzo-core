//! An in-memory event source, for tests, examples and clients that want a
//! kernel stand-in. It is not the kernel: it records what it is given, in
//! the order given, and checks only the envelope's rules.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::cursor::{Cursor, Position};
use crate::event::{Event, Group, StoreRotated};
use crate::hub::Hub;
use crate::ids::{Digest, Principal, SessionId};
use crate::logged::{InvalidEvent, LoggedEvent};
use crate::source::{EventSource, SourceError};

#[derive(Debug)]
struct State {
    events: Vec<LoggedEvent>,
    next_seq: u64,
    epoch: u64,
    clock: u64,
    revisions: HashMap<SessionId, u64>,
    openers: HashMap<SessionId, Principal>,
    fail_reads: Option<SourceError>,
    /// The log generation, from 1.
    generation: u64,
    /// After a rotation, the old generation's last record.
    first_cursor: Option<Position>,
}

/// An in-memory log. Each [`FakeSource::append`] is one durable step.
#[derive(Debug)]
pub struct FakeSource {
    state: Mutex<State>,
}

impl FakeSource {
    /// An empty log, in `epoch`, with its clock at `start_ms`.
    pub fn new(epoch: u64, start_ms: u64) -> Self {
        Self {
            state: Mutex::new(State {
                events: Vec::new(),
                next_seq: 1,
                epoch,
                clock: start_ms,
                revisions: HashMap::new(),
                openers: HashMap::new(),
                fail_reads: None,
                generation: 1,
                first_cursor: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a new epoch, as a kernel restart does.
    pub fn set_epoch(&self, epoch: u64) {
        self.lock().epoch = epoch;
    }

    /// Moves the clock on.
    pub fn advance_clock(&self, ms: u64) {
        self.lock().clock += ms;
    }

    /// Makes every later read fail with `error`, or succeed again with `None`.
    pub fn fail_reads(&self, error: Option<SourceError>) {
        self.lock().fail_reads = error;
    }

    /// Appends one durable step and returns its events, positioned.
    ///
    /// Each session's revision goes up by one for a step that holds a
    /// session event or a turn's waiting, start or end, which is the kind of
    /// change section 2 says moves it. Nothing is appended if any event
    /// breaks the envelope's rules.
    pub fn append(
        &self,
        step: Vec<(Option<SessionId>, Event)>,
    ) -> Result<Vec<LoggedEvent>, InvalidEvent> {
        Self::append_locked(&mut self.lock(), step)
    }

    fn append_locked(
        st: &mut State,
        step: Vec<(Option<SessionId>, Event)>,
    ) -> Result<Vec<LoggedEvent>, InvalidEvent> {
        let seq = st.next_seq;
        let (epoch, at) = (st.epoch, st.clock);
        let mut bumped: HashMap<SessionId, u64> = HashMap::new();
        for (session, event) in &step {
            if let Some(s) = session
                && moves_revision(event)
                && !bumped.contains_key(s)
            {
                let r = st.revisions.get(s).copied().unwrap_or(0) + 1;
                bumped.insert(s.clone(), r);
            }
        }
        let mut out = Vec::with_capacity(step.len());
        for (index, (session, event)) in step.into_iter().enumerate() {
            let index = u32::try_from(index).expect("a step holds fewer than 2^32 events");
            let session_revision = session.as_ref().map(|s| {
                bumped
                    .get(s)
                    .or_else(|| st.revisions.get(s))
                    .copied()
                    .unwrap_or(0)
            });
            let e = LoggedEvent {
                position: Position::new(seq, index),
                epoch,
                at,
                session,
                session_revision,
                command_id: None,
                event,
            };
            e.check()?;
            out.push(e);
        }
        for e in &out {
            if let (Event::SessionOpening(o), Some(s)) = (&e.event, &e.session) {
                st.openers
                    .entry(s.clone())
                    .or_insert_with(|| o.opened_by.clone());
            }
        }
        st.revisions.extend(bumped);
        st.events.extend(out.iter().cloned());
        st.next_seq += 1;
        Ok(out)
    }

    /// Appends a step and publishes it to `hub`, as the kernel core does
    /// after a step's flush receipt. Both happen under the source's lock, so
    /// steps committed from several threads are published in log order
    /// (rule 3 of the seam). Publishing never calls back into the source, so
    /// holding the lock is safe (rule 4).
    pub fn commit(
        &self,
        hub: &Hub,
        step: Vec<(Option<SessionId>, Event)>,
    ) -> Result<Vec<LoggedEvent>, InvalidEvent> {
        let mut st = self.lock();
        let events = Self::append_locked(&mut st, step)?;
        hub.publish(&events);
        Ok(events)
    }

    /// Every event, in order.
    pub fn all(&self) -> Vec<LoggedEvent> {
        self.lock().events.clone()
    }

    /// Rotates the log, as the kernel's offline rotation command does
    /// (kernel note revision 21, section 3.10): the old generation stops
    /// being served, and the new one starts with `store.rotated`, whose
    /// sequence number continues the old one's. Returns that event. A hub
    /// built over this source afterwards refuses a cursor before the old
    /// generation's last record `history_rotated`.
    ///
    /// # Panics
    ///
    /// If the log is empty: a generation always has a last record.
    pub fn rotate(&self, previous_digest: Digest) -> LoggedEvent {
        let mut st = self.lock();
        let last = st
            .events
            .last()
            .expect("a rotated generation has a last record")
            .position;
        st.generation += 1;
        let generation = st.generation;
        st.first_cursor = Some(last);
        st.events.clear();
        let step = vec![(
            None,
            Event::StoreRotated(StoreRotated {
                generation,
                previous_digest,
            }),
        )];
        Self::append_locked(&mut st, step)
            .expect("store.rotated is an installation event")
            .remove(0)
    }
}

fn moves_revision(e: &Event) -> bool {
    e.group() == Group::Session
        || matches!(
            e,
            Event::TurnWaiting(_) | Event::TurnStarted(_) | Event::TurnEnded(_)
        )
}

impl EventSource for FakeSource {
    fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
        let st = self.lock();
        if let Some(e) = &st.fail_reads {
            return Err(e.clone());
        }
        let from = st
            .events
            .partition_point(|e| Cursor::At(e.position) <= after);
        Ok(st.events[from..].iter().take(limit).cloned().collect())
    }

    fn head(&self) -> Cursor {
        self.lock()
            .events
            .last()
            .map_or(Cursor::Start, |e| Cursor::At(e.position))
    }

    fn session_opened_by(&self, session: &SessionId) -> Option<Principal> {
        self.lock().openers.get(session).cloned()
    }

    fn first_cursor(&self) -> Option<Position> {
        self.lock().first_cursor
    }
}
