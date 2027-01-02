//! The gateway's channel, on the services' side (application spec, section
//! 3.4; slice 18): one local socket on which the gateway, and no other
//! caller, tells services what only it knows.
//!
//! What comes over it (`channel/wire.rs`):
//!
//! - **The owner's holds**, always all of them. They are kept in memory and
//!   nowhere else: a hold's home is the gateway's store.
//! - **The owner's changes** to what services own, each applied once and
//!   answered the same way when it comes again.
//! - **Every session's state**, from the kernel's log and without content,
//!   stored together with the cursor it is at (`channel/store.rs`).
//!
//! **Nothing is handed to a session that the gateway might have stopped.**
//! Whoever hands an input over first calls [`Channel::enter`]. That gives
//! nothing while the gateway is not connected, nor until the exchange that
//! begins each connection is complete. So a stop made while services were
//! down is applied before anything can leave. Otherwise it gives a [`Pass`],
//! once everything that has arrived from the gateway is applied; and nothing
//! more is applied until the pass is dropped, so what it says of a hold is
//! still true when the input goes. The gateway waits for services to confirm
//! a hold before it sends a stop's commands, which is why a hold that is
//! still on its way does no harm.
//!
//! **It says where to look again.** Whatever may let an input go marks the
//! sessions it is about ([`Looks`]): an event of theirs, states that were sent
//! anew, the end of an exchange, a hold that was lifted, and a creator that
//! asks ([`Channel::look_at`]). It also says when work ended in any session,
//! for those that the kernel had no room for. Whoever delivers waits for that,
//! so while nothing happens it does nothing.

pub(crate) mod store;
pub mod wire;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_events::{Cursor, Group};
use mitzo_client_transport::ids::SessionId;
use tokio::io::{AsyncWrite, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;

use crate::store::Store;
use crate::{Diagnostic, DiagnosticSink};
use store::NotApplied;
use wire::{RefusalCode, ToGateway, ToServices};

/// How long a caller has to say who it is.
const HELLO_WITHIN: Duration = Duration::from_secs(5);

/// How many connections may be open. The gateway needs one.
const CONNECTIONS_MAX: usize = 8;

/// How many messages may be read before they are applied.
const READ_AHEAD: usize = 4;

/// The channel's state, for the health report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Whether the gateway is connected.
    pub connected: bool,
    /// Whether the exchange with it is complete, so that inputs may be handed
    /// over.
    pub exchanged: bool,
    /// Why the last connection failed or was refused, until an exchange is
    /// next complete.
    pub last_error: Option<String>,
}

/// The sessions that something happened to since they were last looked at.
#[derive(Debug, Default)]
pub(crate) struct Looks {
    every: bool,
    sessions: BTreeSet<SessionId>,
    gave_back: bool,
}

impl Looks {
    /// Whether `session` is among them.
    pub(crate) fn name(&self, session: SessionId) -> bool {
        self.every || self.sessions.contains(&session)
    }

    /// Whether the kernel got back, from any session, some of what it sets
    /// aside for work.
    pub(crate) fn gave_back(&self) -> bool {
        self.gave_back
    }
}

/// Asks the connection for a pass.
type Ask = oneshot::Sender<Pass>;

struct Shared {
    status: watch::Sender<Status>,
    /// Where to ask, while the exchange is complete.
    gate: Mutex<Option<mpsc::Sender<Ask>>>,
    looks: watch::Sender<Looks>,
}

/// The channel, for the rest of the process. Cheap to clone.
#[derive(Clone)]
pub struct Channel {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Channel").field(&self.status()).finish()
    }
}

impl Default for Channel {
    fn default() -> Self {
        Self::new()
    }
}

/// Leave to hand over inputs, until it is dropped. The gateway's messages
/// wait meanwhile, so a holder keeps it for one bounded write and its send.
#[derive(Debug)]
pub struct Pass {
    holds: Arc<BTreeSet<SessionId>>,
    /// Dropped with the pass, which is what the connection waits for.
    _held: oneshot::Sender<()>,
}

impl Pass {
    /// Whether the owner holds `session`. Nothing goes to one he does.
    pub fn held(&self, session: SessionId) -> bool {
        self.holds.contains(&session)
    }
}

/// The channel's server: what a connection needs of the process. Cheap to
/// clone.
#[derive(Clone)]
pub struct Server {
    channel: Channel,
    store: Store,
    /// The digest of the gateway's credential.
    credential: [u8; 32],
    diag: DiagnosticSink,
}

impl std::fmt::Debug for Server {
    /// Without the credential's digest.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("channel", &self.channel)
            .finish_non_exhaustive()
    }
}

/// The gateway's place on the channel, which one connection has at a time.
/// Dropping it closes the gate.
struct Place<'a>(&'a Shared);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.set_gate(None);
        self.0.status.send_modify(|s| {
            s.connected = false;
            s.exchanged = false;
        });
    }
}

impl Shared {
    fn set_gate(&self, gate: Option<mpsc::Sender<Ask>>) {
        *self.gate.lock().unwrap_or_else(PoisonError::into_inner) = gate;
    }

    /// Takes the gateway's place, unless a connection has it.
    fn take_place(&self) -> Option<Place<'_>> {
        self.status
            .send_if_modified(|s| !std::mem::replace(&mut s.connected, true))
            .then_some(Place(self))
    }
}

impl Channel {
    /// A channel that nothing is connected to.
    pub fn new() -> Self {
        Channel {
            shared: Arc::new(Shared {
                status: watch::Sender::new(Status::default()),
                gate: Mutex::new(None),
                looks: watch::Sender::new(Looks::default()),
            }),
        }
    }

    /// Its state now.
    pub fn status(&self) -> Status {
        self.shared.status.borrow().clone()
    }

    /// Its state, as it changes.
    pub fn changes(&self) -> watch::Receiver<Status> {
        self.shared.status.subscribe()
    }

    /// Whether the exchange with the gateway is complete, and services know
    /// every session the kernel had when it was.
    pub fn exchanged(&self) -> bool {
        self.shared.status.borrow().exchanged
    }

    /// Has what waits for `session` looked at again. For a creator, when its
    /// own state lets a row go that it did not.
    pub fn look_at(&self, session: SessionId) {
        self.look_at_each([session]);
    }

    fn look_at_each(&self, sessions: impl IntoIterator<Item = SessionId>) {
        let looks = &self.shared.looks;
        looks.send_modify(|l| l.sessions.extend(sessions));
    }

    /// The same for every session.
    pub(crate) fn look_at_all(&self) {
        self.shared.looks.send_modify(|l| l.every = true);
    }

    /// Waits until there is a session to look at, and takes all there are.
    /// What happens from then on is in the next ones.
    pub(crate) async fn looks(&self) -> Looks {
        let some = |l: &Looks| l.every || !l.sessions.is_empty();
        // It cannot fail: this has the sender.
        let _ = self.shared.looks.subscribe().wait_for(some).await;
        self.shared.looks.send_replace(Looks::default())
    }

    /// Leave to hand over inputs, or `None` while nothing may be handed over
    /// (see the module's description).
    pub async fn enter(&self) -> Option<Pass> {
        let gate = self
            .shared
            .gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        let (ask, pass) = oneshot::channel();
        gate.send(ask).await.ok()?;
        pass.await.ok()
    }
}

#[cfg(test)]
impl Pass {
    /// One that no connection waits for.
    pub(crate) fn with_holds(holds: &[u64]) -> Self {
        Pass {
            holds: Arc::new(holds.iter().map(|s| SessionId(*s)).collect()),
            _held: oneshot::channel().0,
        }
    }
}

#[cfg(test)]
impl Channel {
    /// One whose exchange is complete, with nobody to ask for a pass.
    pub(crate) fn already_exchanged() -> Self {
        let channel = Self::new();
        channel.shared.status.send_modify(|s| s.exchanged = true);
        channel
    }
}

fn digest(secret: &str) -> [u8; 32] {
    mitzo_crypto_provider::digest::sha256(secret.as_bytes())
}

/// Whether two digests are equal, compared whole.
fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

impl Server {
    /// A server of `channel` over `store`. `credential` is the gateway's.
    pub fn new(channel: Channel, credential: &str, store: Store, diag: DiagnosticSink) -> Self {
        Server {
            channel,
            store,
            credential: digest(credential),
            diag,
        }
    }

    /// Serves `listener` until the returned future is dropped, with every
    /// connection.
    pub async fn serve(&self, listener: UnixListener) {
        let mut open = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept(), if open.len() < CONNECTIONS_MAX => match accepted {
                    Ok((stream, _)) => {
                        let server = self.clone();
                        open.spawn(async move { server.attach(stream).await });
                    }
                    Err(e) => {
                        self.failed("accept_failed", format!("accept: {e}"));
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                },
                Some(ended) = open.join_next() => if let Err(e) = ended {
                    self.failed("connection_failed", format!("a connection's task: {e}"));
                },
            }
        }
    }

    /// Reports a failure, once while the same one repeats.
    fn failed(&self, code: &'static str, detail: String) {
        let new = self.channel.shared.status.send_if_modified(|s| {
            let new = s.last_error.as_ref() != Some(&detail);
            s.last_error = Some(detail.clone());
            new
        });
        if new {
            (self.diag)(Diagnostic {
                stage: "gateway_channel",
                code,
                detail,
            });
        }
    }

    /// Serves one connection until it ends.
    pub async fn attach(&self, stream: UnixStream) {
        let (read, mut write) = stream.into_split();
        let mut read = BufReader::new(read);
        let hello = tokio::time::timeout(HELLO_WITHIN, wire::read(&mut read, wire::HELLO_MAX));
        let refusal = match hello.await {
            Ok(Ok(Some(hello))) => self.check(&hello),
            // It said nothing. A process that asks whether the socket is
            // served does that.
            Ok(Ok(None)) => return,
            Ok(Err(_)) | Err(_) => Some(RefusalCode::Forbidden),
        };
        let place = match refusal {
            Some(code) => Err(code),
            None => self.channel.shared.take_place().ok_or(RefusalCode::Busy),
        };
        let place = match place {
            Ok(place) => place,
            Err(code) => {
                self.failed("caller_refused", format!("a caller was refused: {code:?}"));
                // It may have gone already, and is owed no answer.
                let _ = wire::write(&mut write, &ToGateway::Refused { code }).await;
                return;
            }
        };
        // Lines are read by a task of their own, so that waiting for the next
        // never loses a part of one. It ends when this side of the channel is
        // dropped, or the connection is.
        let (line, lines) = mpsc::channel(READ_AHEAD);
        let mut reader = JoinSet::new();
        reader.spawn(async move {
            loop {
                let next = wire::read(&mut read, wire::LINE_MAX).await.transpose();
                let Some(next) = next else { return };
                let last = next.is_err();
                if line.send(next).await.is_err() || last {
                    return;
                }
            }
        });
        let ended = self.converse(lines, &mut write).await;
        drop(place);
        if let Err((code, detail)) = ended {
            self.failed(code, detail);
        }
    }

    /// Why the caller is refused, if it is.
    fn check(&self, hello: &ToServices) -> Option<RefusalCode> {
        let ToServices::Hello {
            version,
            caller,
            credential,
        } = hello
        else {
            return Some(RefusalCode::Forbidden);
        };
        if caller != wire::CALLER || !same(&digest(credential), &self.credential) {
            Some(RefusalCode::Forbidden)
        } else if *version != wire::VERSION {
            Some(RefusalCode::Version)
        } else {
            None
        }
    }

    /// Talks with the gateway until it closes the connection. An error ends
    /// the connection too, and the gateway begins again.
    async fn converse(
        &self,
        mut lines: mpsc::Receiver<Result<ToServices, String>>,
        write: &mut (impl AsyncWrite + Unpin),
    ) -> Result<(), (&'static str, String)> {
        let lost = |e: String| ("connection_lost", e);
        let unstored = |e: String| ("store_unavailable", e);
        let cursor = self.store.session_cursor().await.map_err(unstored)?;
        let mut told = Told {
            holds: None,
            states: cursor.is_some(),
        };
        wire::write(write, &ToGateway::Welcome { cursor })
            .await
            .map_err(lost)?;
        let (gate, mut asks) = mpsc::channel::<Ask>(1);
        loop {
            // What has arrived goes before anyone who wants to hand over.
            let message = tokio::select! {
                biased;
                line = lines.recv() => match line {
                    None => return Ok(()),
                    Some(line) => line.map_err(lost)?,
                },
                Some(ask) = asks.recv() => {
                    let (held, dropped) = oneshot::channel();
                    let holds = told.holds.clone().unwrap_or_default();
                    // Whoever asked may have given up.
                    if ask.send(Pass { holds, _held: held }).is_ok() {
                        let _ = dropped.await;
                    }
                    continue;
                }
            };
            let answer = match message {
                ToServices::Hello { .. } => {
                    return Err(("protocol", "a second hello".into()));
                }
                ToServices::Holds { n, sessions } => {
                    let sessions = Arc::new(sessions);
                    if let Some(before) = told.holds.replace(Arc::clone(&sessions)) {
                        let lifted = before.difference(&sessions).copied();
                        self.channel.look_at_each(lifted);
                    }
                    ToGateway::HoldsApplied { n }
                }
                ToServices::Change { id, change } => {
                    let applied = self.store.apply_change(&id, &change).await;
                    ToGateway::Answered {
                        id,
                        answer: applied.map_err(unstored)?,
                    }
                }
                ToServices::States { cursor, sessions } => {
                    let set = self.store.set_sessions(&sessions, cursor).await;
                    set.map_err(unstored)?;
                    told.states = true;
                    self.channel.look_at_all();
                    ToGateway::Applied { cursor }
                }
                ToServices::Events {
                    after,
                    events,
                    next,
                } => {
                    self.follow(after, &events, next).await?;
                    ToGateway::Applied { cursor: next }
                }
                ToServices::Exchanged {} => {
                    if told.holds.is_none() || !told.states {
                        return Err((
                            "protocol",
                            "the exchange is said to be complete without the holds or the \
                             sessions' states"
                                .into(),
                        ));
                    }
                    self.channel.shared.set_gate(Some(gate.clone()));
                    self.channel.shared.status.send_modify(|s| {
                        s.exchanged = true;
                        s.last_error = None;
                    });
                    self.channel.look_at_all();
                    continue;
                }
            };
            wire::write(write, &answer).await.map_err(lost)?;
        }
    }

    async fn follow(
        &self,
        after: Cursor,
        events: &[mitzo_client_events::LoggedEvent],
        next: Cursor,
    ) -> Result<(), (&'static str, String)> {
        if let Some(e) = events
            .iter()
            .find(|e| e.event.has_content() || e.event.group() == Group::Content)
        {
            let kind = e.event.type_name();
            return Err(("protocol", format!("{kind} came with its content")));
        }
        self.store
            .follow_sessions(after, events, next)
            .await
            .map_err(|e| match e {
                NotApplied::Gap(e) => ("feed_gap", e),
                NotApplied::Store(e) => ("store_unavailable", e),
            })?;
        // Any event, also one that leaves the state as it was: a steer and
        // its outcome can come together.
        self.channel.look_at_each(store::named_by(events));
        if events.iter().any(|e| store::gives_back(&e.event)) {
            let looks = &self.channel.shared.looks;
            looks.send_modify(|l| l.gave_back = true);
        }
        Ok(())
    }
}

/// What the gateway has said on this connection.
struct Told {
    /// Its holds, once it has sent them.
    holds: Option<Arc<BTreeSet<SessionId>>>,
    /// Whether the sessions' states are stored.
    states: bool,
}

/// Listens on `path`, which only this account can reach: its directory must
/// be the owner's alone. A socket left behind by a process that has gone is
/// replaced; one that is still served, or any other file, is an error.
pub fn listen(path: &Path) -> Result<UnixListener, String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let shown = path.display();
    let failed = |what: &str, e: std::io::Error| format!("{what} {shown}: {e}");
    let dir = path
        .parent()
        .ok_or_else(|| format!("{shown} is in no directory"))?;
    let meta = std::fs::metadata(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "{} must be a directory that is its owner's alone (chmod 700)",
            dir.display()
        ));
    }
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(failed("look at", e)),
        Ok(m) if !m.file_type().is_socket() => {
            return Err(format!("{shown} is there and is not a socket"));
        }
        Ok(_) => match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => return Err(format!("another process serves {shown}")),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                std::fs::remove_file(path).map_err(|e| failed("remove the old", e))?;
            }
            Err(e) => return Err(failed("look at", e)),
        },
    }
    let listener = UnixListener::bind(path).map_err(|e| failed("listen on", e))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| failed("close to others", e))?;
    Ok(listener)
}
