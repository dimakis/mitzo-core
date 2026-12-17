//! The state feed over the client wire: the gateway's service listener
//! (decision D1, route (b)), reached as `service:<name>` and read with
//! `event.read`. A lost connection is made again on the next read, and
//! every call is bounded by a timeout.

use std::time::Duration;

use mitzo_client_events::Name;
use mitzo_client_transport::wire::{CallerName, ReadParams, ReadResult};
use mitzo_client_transport::{Client, ClientError};

use crate::ports::{Connector, FeedError, StateFeed, connect_with_timeout};

/// A state feed on a Unix socket.
pub struct SocketFeed {
    connect: Connector,
    name: Name,
    credential: String,
    timeout: Duration,
    client: Option<Client>,
}

impl std::fmt::Debug for SocketFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SocketFeed")
            .field("name", &self.name)
            .field("credential", &"<redacted>")
            .field("timeout", &self.timeout)
            .field("connected", &self.client.is_some())
            .finish()
    }
}

impl SocketFeed {
    /// A feed reached through `connect`, read as `service:<name>`, each call
    /// bounded by `timeout`. Nothing is connected until the first read.
    pub fn new(connect: Connector, name: Name, credential: String, timeout: Duration) -> Self {
        Self {
            connect,
            name,
            credential,
            timeout,
            client: None,
        }
    }

    fn client(&mut self) -> Result<&Client, FeedError> {
        if self.client.as_ref().is_none_or(Client::is_closed) {
            let c = connect_with_timeout(&mut self.connect, self.timeout)
                .map_err(|e| FeedError::Unavailable(format!("connect: {e}")))?;
            match c.authenticate(CallerName::Service(self.name.clone()), &self.credential) {
                Ok(_) => {}
                Err(ClientError::Caller(r)) => {
                    return Err(FeedError::Refused(format!("caller {:?}", r.code)));
                }
                Err(e) => return Err(FeedError::Unavailable(format!("authenticate: {e}"))),
            }
            self.client = Some(c);
        }
        self.client
            .as_ref()
            .ok_or_else(|| FeedError::Unavailable("no connection".into()))
    }
}

impl StateFeed for SocketFeed {
    fn read(&mut self, params: &ReadParams) -> Result<ReadResult, FeedError> {
        let answer = self.client()?.read(params);
        match answer {
            Ok(page) => Ok(page),
            Err(ClientError::Read(r)) => Err(FeedError::Refused(r.code.code().to_owned())),
            Err(e) => {
                self.client = None;
                Err(FeedError::Unavailable(e.to_string()))
            }
        }
    }
}
