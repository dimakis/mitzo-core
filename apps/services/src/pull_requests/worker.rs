//! The watch as a named service of this process, and what it is joined to
//! there: the working copies come from the gateway ([`Gateway`]). Two parts are
//! stand-ins. No session's push is recorded yet ([`NoPushes`]), and no wake is
//! delivered yet ([`NotYet`]).

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use mitzo_client_events::Name;
use mitzo_client_transport::ids::SessionId;
use mitzo_client_transport::state::SessionStateName;

use super::{
    Copies, Handed, Later, Parts, Push, Pushes, Repository, Wake, Wakes, Watch, WorkingCopy,
};
use crate::DiagnosticSink;
use crate::channel::Channel;
use crate::feed::Status;
use crate::inbox::tables::Tables;
use crate::service::Timing;
use crate::store::Store;

/// The name of the service.
pub fn service_name() -> Name {
    Name::new("pr-watch").expect("a valid name")
}

/// The watch, to be run as a named service.
#[derive(Clone)]
pub struct Worker {
    /// Its name.
    pub name: Name,
    /// What the watch is made of.
    pub parts: Parts,
    /// The pace at which it looks for a stop.
    pub timing: Timing,
    /// Where it reports what is in its way.
    pub diag: DiagnosticSink,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker")
            .field("name", &self.name)
            .field("parts", &self.parts)
            .field("timing", &self.timing)
            .finish_non_exhaustive()
    }
}

impl Worker {
    /// Watches until `stop` is set or the store fails.
    pub(crate) fn session(
        &self,
        store: &Store,
        handle: &tokio::runtime::Handle,
        stop: &AtomicBool,
        status: &Mutex<Status>,
    ) -> Result<(), String> {
        let mut watch = Watch::new(self.parts.clone(), store.clone());
        watch.run(handle, stop, status, &self.diag, self.timing.recv_tick)
    }
}

/// The working copies as the gateway says them, without those of closed
/// sessions.
#[derive(Debug, Clone)]
pub struct Gateway {
    channel: Channel,
    store: Store,
}

impl Gateway {
    /// What comes over `channel`. `store` is the one that the channel keeps the
    /// sessions' states in.
    pub fn new(channel: Channel, store: Store) -> Self {
        Gateway { channel, store }
    }
}

impl Copies for Gateway {
    fn open(&self) -> Later<'_, Vec<WorkingCopy>> {
        Box::pin(async move {
            let Some(copies) = self.channel.copies() else {
                return Err("the gateway has not said which there are".into());
            };
            let named: Vec<SessionId> = copies.iter().map(|c| c.session).collect();
            let known = Tables::read(&self.store).await?.sessions(&named).await?;
            // Both are for good. A session that is not known has just been
            // opened, and its state is on its way.
            let closed = |session| {
                known.get(&session).is_some_and(|now| {
                    matches!(
                        now.state,
                        SessionStateName::Closed | SessionStateName::Abandoned
                    )
                })
            };
            Ok(copies
                .iter()
                .filter(|c| !closed(c.session))
                .map(|c| WorkingCopy {
                    session: c.session,
                    repository: c.repository.clone(),
                })
                .collect())
        })
    }
}

/// The record of pushes while there is none: the kernel's events do not show
/// a push. So every pull request is nobody's.
#[derive(Debug, Clone, Copy)]
pub struct NoPushes;

impl Pushes for NoPushes {
    fn to<'a>(&'a self, _: &'a Repository) -> Later<'a, Vec<Push>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// The session inbox while it delivers nothing: a wake is kept, and waits.
#[derive(Debug, Clone, Copy)]
pub struct NotYet;

impl Wakes for NotYet {
    fn ready(&self) -> bool {
        false
    }

    fn hand_over<'a>(&'a self, _: &'a Wake) -> Later<'a, Handed> {
        Box::pin(async { Err("the session inbox delivers nothing yet".into()) })
    }
}
