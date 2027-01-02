//! The connections to the kernel that the inbox's rows go over (application
//! spec, section 5.1; kernel note, section 3.5).
//!
//! There are two, because the kernel sets an input's origin from who sends it:
//!
//! - **The service's**, `service:mitzo`, for input that no agent made. It is a
//!   connection of its own, and the named service `inbox`.
//! - **The tool provider's**, for input from an agent's tool call: only the
//!   provider that served the call may name it. It is the one the calls
//!   themselves come over ([`crate::provider`]), since a second one in the
//!   same name would end the first.
//!
//! Both act under one name at the kernel, so the owner grants `deliver` to one
//! name, `mitzo`, in a session, and it holds for both. Without that grant the
//! kernel refuses a row as `forbidden`.
//!
//! **Nothing goes out before the tool provider has connected once.** The rows
//! are about the sessions of one kernel data directory, and the provider's
//! credential is what tells that directory ([`Store::claim`]).
//!
//! [`Store::claim`]: crate::store::Store::claim

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use mitzo_client_events::Name;
use mitzo_client_transport::ClientError;
use mitzo_client_transport::wire::{
    AuthenticateResult, CallerName, Command, CommandParams, CommandRefusalCode, CommandResult,
};
use tokio::sync::watch;

use super::attempts::{Sender, Senders};
use super::deliver::Port;
use crate::feed::{Connect, Link, Status};
use crate::provider::{ProviderFailure, recovered, unavailable};
use crate::service::Timing;
use crate::tools;

/// The name of the service's connection in health, and for a start or stop.
pub const SERVICE: &str = "inbox";

/// The same, as a service's name.
pub fn service_name() -> Name {
    Name::new(SERVICE).expect("the name is a constant")
}

/// The connections there are now.
#[derive(Default)]
pub struct Connections {
    senders: watch::Sender<Senders>,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    /// At most one of the service's and one of the provider's.
    links: Vec<(Sender, Arc<Link>)>,
    /// Whether the provider was connected, now or before.
    claimed: bool,
}

impl Open {
    fn link(&self, providers: bool) -> Option<&(Sender, Arc<Link>)> {
        self.links
            .iter()
            .find(|(s, _)| matches!(s.caller, CallerName::Provider(_)) == providers)
    }
}

impl std::fmt::Debug for Connections {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Connections")
            .field(&*self.senders.borrow())
            .finish()
    }
}

impl Connections {
    /// Makes a change, and tells of the connections there are after it.
    fn change(&self, change: impl FnOnce(&mut Open)) {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut open);
        let sender = |providers| open.link(providers).map(|(s, _)| s.clone());
        self.senders.send_replace(Senders {
            service: sender(false).filter(|_| open.claimed),
            provider: sender(true),
        });
    }

    /// Commands may go over `link`, on which the kernel answered `caller`,
    /// until what this returns is dropped. That ends the connection.
    pub(crate) fn add(&self, link: &Arc<Link>, caller: AuthenticateResult) -> Added<'_> {
        let AuthenticateResult {
            caller,
            owner,
            generation,
        } = caller;
        self.change(|open| {
            open.claimed |= matches!(caller, CallerName::Provider(_));
            let sender = Sender {
                caller,
                owner,
                generation,
            };
            open.links.push((sender, Arc::clone(link)));
        });
        Added {
            to: self,
            link: Arc::clone(link),
        }
    }

    /// Ends the connection `link`. Nothing is sent over it again.
    fn end(&self, link: &Arc<Link>) {
        link.cut();
        self.change(|open| open.links.retain(|(_, l)| !Arc::ptr_eq(l, link)));
    }
}

/// A connection that commands may go over.
pub(crate) struct Added<'a> {
    to: &'a Connections,
    link: Arc<Link>,
}

impl Drop for Added<'_> {
    fn drop(&mut self) {
        self.to.end(&self.link);
    }
}

impl Port for Connections {
    fn senders(&self) -> watch::Receiver<Senders> {
        self.senders.subscribe()
    }

    fn command(
        &self,
        params: &CommandParams,
    ) -> Result<Result<CommandResult, CommandRefusalCode>, String> {
        let operation = match &params.command {
            Command::SubmitTurn { operation, .. } | Command::SteerTurn { operation, .. } => {
                operation
            }
            _ => return Err("the inbox sends turns and steers only".into()),
        };
        let found = {
            let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            open.link(operation.is_some()).cloned()
        };
        let Some((_, link)) = found.filter(|(s, _)| s.generation == params.generation) else {
            return Err("the connection it was made for has ended".into());
        };
        match link.call(|c| c.command(params)) {
            Ok(result) => Ok(Ok(result)),
            Err(ClientError::Command(refusal)) => Ok(Err(refusal.code)),
            Err(e) => {
                self.end(&link);
                Err(e.to_string())
            }
        }
    }
}

/// Everything the service's connection needs, apart from its thread.
#[derive(Clone)]
pub(crate) struct InboxService {
    /// Its credential at the kernel.
    pub(crate) credential: String,
    /// The call timing.
    pub(crate) timing: Timing,
    /// How each session reaches the kernel.
    pub(crate) connect: Connect,
    /// Where it is added while it is open.
    pub(crate) connections: Arc<Connections>,
}

/// One session: connected and authenticated, until the connection ends or
/// `stop` is set. What is sent over it is the deliverer's.
pub(crate) fn run_session(
    service: &InboxService,
    stop: &Arc<AtomicBool>,
    status: &Mutex<Status>,
) -> Result<(), ProviderFailure> {
    let link = Link::connect(&service.connect, service.timing, stop)
        .map_err(|e| unavailable("connect", &e))?;
    // The provider's name: it is the one that the owner grants `deliver` to.
    let name = CallerName::Service(tools::provider_name());
    let caller = link
        .call(|c| c.authenticate(name, service.credential.as_str()))
        .map_err(|e| ProviderFailure::of_authenticate(&e))?;
    recovered(status);
    let link = Arc::new(link);
    let _added = service.connections.add(&link, caller);
    while !stop.load(Ordering::Relaxed) {
        if link.has_ended() {
            return Err(unavailable("wait", &"the connection ended"));
        }
        std::thread::sleep(service.timing.recv_tick);
    }
    Ok(())
}
