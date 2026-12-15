//! The state feed over the client wire: the gateway's service listener
//! (decision D1, route (b)), reached as `service:<name>` and read with
//! `event.read`. A lost connection is made again on the next read.

use std::path::PathBuf;

use mitzo_client_events::Name;
use mitzo_client_transport::wire::{CallerName, ReadParams, ReadResult};
use mitzo_client_transport::{Client, ClientError};

use crate::ports::{FeedError, StateFeed};

/// A state feed on a Unix socket.
#[derive(Debug)]
pub struct SocketFeed {
    socket: PathBuf,
    name: Name,
    credential: String,
    client: Option<Client>,
}

impl SocketFeed {
    /// A feed at `socket`, read as `service:<name>`. Nothing is connected
    /// until the first read.
    pub fn new(socket: PathBuf, name: Name, credential: String) -> Self {
        Self {
            socket,
            name,
            credential,
            client: None,
        }
    }

    fn client(&mut self) -> Result<&Client, FeedError> {
        if self.client.as_ref().is_none_or(Client::is_closed) {
            let c = Client::connect(&self.socket)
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
