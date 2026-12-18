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

use std::os::unix::net::UnixStream;
use std::path::PathBuf;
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

/// Makes a new connection to a peer: the kernel's socket, or the feed's.
pub type Connector = Box<dyn FnMut() -> std::io::Result<UnixStream> + Send>;

/// A connector to the Unix socket at `path`.
pub fn socket_connector(path: PathBuf) -> Connector {
    Box::new(move || UnixStream::connect(&path))
}

/// Connects with read and write timeouts, so a peer that
/// accepts and never answers ends a call as a lost connection rather than
/// holding the step (and its journal lock) for ever.
pub fn connect_with_timeout(
    connect: &mut Connector,
    timeout: Duration,
) -> Result<Client, ClientError> {
    let stream = connect().map_err(ClientError::Io)?;
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(ClientError::Io)?;
    Client::from_stream(stream).map_err(ClientError::Io)
}

struct Connected {
    client: Client,
    owner: GeneralId,
    generation: u64,
}

/// The kernel, as a named service. Nothing is connected until the first
/// submit, so a step that finds its reply already written needs no kernel.
/// A lost connection is made again on the next submit.
pub struct ServiceConnection {
    connect: Connector,
    name: Name,
    credential: String,
    timeout: Duration,
    conn: Option<Connected>,
}

impl std::fmt::Debug for ServiceConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServiceConnection")
            .field("name", &self.name)
            .field("credential", &"<redacted>")
            .field("timeout", &self.timeout)
            .field("connected", &self.conn.is_some())
            .finish()
    }
}

impl ServiceConnection {
    /// The kernel reached through `connect`, as `service:<name>`; every
    /// call is bounded by `timeout`.
    pub fn new(connect: Connector, name: Name, credential: String, timeout: Duration) -> Self {
        Self {
            connect,
            name,
            credential,
            timeout,
            conn: None,
        }
    }

    fn connected(&mut self) -> Result<&Connected, ClientError> {
        if self.conn.as_ref().is_none_or(|c| c.client.is_closed()) {
            let client = connect_with_timeout(&mut self.connect, self.timeout)?;
            let auth =
                client.authenticate(CallerName::Service(self.name.clone()), &self.credential)?;
            self.conn = Some(Connected {
                client,
                owner: auth.owner,
                generation: auth.generation,
            });
        }
        self.conn.as_ref().ok_or(ClientError::Disconnected)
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
        let c = self.connected()?;
        let answer = c.client.command(&CommandParams {
            id: id.clone(),
            owner: c.owner.clone(),
            generation: c.generation,
            command: Command::SubmitTurn {
                session,
                expect,
                prompt: prompt.to_owned(),
                start: None,
                seed: None,
                operation: None,
                expect_policy: None,
            },
        });
        if matches!(answer, Err(ClientError::Disconnected | ClientError::Io(_))) {
            self.conn = None;
        }
        answer
    }
}
