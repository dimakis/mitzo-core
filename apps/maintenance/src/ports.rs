//! What a step needs from outside: a way to deliver a turn, a way to read
//! the session's state, and a clock.
//!
//! - [`Deliver`] sends `turn.submit` under the service's own caller name.
//!   [`ServiceConnection`] is the real one: the kernel's client transport,
//!   authenticated as `service:<name>`. The kernel admits the submit only
//!   where the owner granted that name `deliver` on the session.
//! - [`StateFeed`] reads the session's events, with no content. A service
//!   may not read a session the owner opened from the kernel (its read rules
//!   do not widen); the owner's gateway forwards that state to it instead
//!   (kernel design note, decision D1, route (b)). Its shape is
//!   `event.read`'s.
//! - [`Clock`] gives the time and waits, so tests can run on a fake one.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mitzo_client_events::Name;
use mitzo_client_transport::ids::{GeneralId, SessionId};
use mitzo_client_transport::wire::{
    CallerName, Command, CommandParams, CommandResult, ReadParams, ReadResult,
};
use mitzo_client_transport::{Client, ClientError};

/// Sends a turn into a session.
pub trait Deliver {
    /// Sends `turn.submit {session, expect, prompt}` under command ID `id`.
    /// A [`ClientError::Disconnected`] means the outcome is unknown: the
    /// caller sends the same command again with the same ID.
    fn submit(
        &mut self,
        id: &GeneralId,
        session: SessionId,
        expect: u64,
        prompt: &str,
    ) -> Result<CommandResult, ClientError>;
}

/// Why the session's state could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    /// The feed could not be reached, or failed. Try again later.
    Unavailable(String),
    /// The feed refused the read, with its code. Not retried.
    Refused(String),
}

/// Reads the session's events, content-free, in `event.read`'s shape.
pub trait StateFeed {
    /// Reads after `params.after`.
    fn read(&mut self, params: &ReadParams) -> Result<ReadResult, FeedError>;
}

/// The time, and waiting.
pub trait Clock {
    /// Milliseconds since the Unix epoch.
    fn now_ms(&self) -> u64;
    /// Waits.
    fn sleep(&self, d: Duration);
}

/// The system's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// A connection to the kernel as a named service.
#[derive(Debug)]
pub struct ServiceConnection {
    client: Client,
    owner: GeneralId,
    generation: u64,
}

impl ServiceConnection {
    /// Connects to the kernel's socket and authenticates as
    /// `service:<name>`.
    pub fn connect(socket: &Path, name: Name, credential: &str) -> Result<Self, ClientError> {
        let client = Client::connect(socket).map_err(ClientError::Io)?;
        let auth = client.authenticate(CallerName::Service(name), credential)?;
        Ok(Self {
            client,
            owner: auth.owner,
            generation: auth.generation,
        })
    }
}

impl Deliver for ServiceConnection {
    fn submit(
        &mut self,
        id: &GeneralId,
        session: SessionId,
        expect: u64,
        prompt: &str,
    ) -> Result<CommandResult, ClientError> {
        self.client.command(&CommandParams {
            id: id.clone(),
            owner: self.owner.clone(),
            generation: self.generation,
            command: Command::SubmitTurn {
                session,
                expect,
                prompt: prompt.to_owned(),
                start: None,
                seed: None,
                operation: None,
            },
        })
    }
}
