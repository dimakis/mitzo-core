//! The gateway's side of the kernel: one connection under the owner's role,
//! over `mitzo-client-transport`, and one event subscription on it.
//!
//! - [`Kernel::command`] forwards a device's command as it was made and
//!   returns the kernel's answer. It never retries: a command whose answer
//!   was lost is resent by the device, with the same command ID.
//! - [`Kernel::read`] reads the log from a device's cursor.
//! - [`Kernel::add_key`] hands the kernel an API key the owner is adding. It
//!   is not a command, and it is sent once.
//! - [`Kernel::state`] makes one current-state read for a device.
//! - The subscription's events go to every signed-in device's stream through
//!   [`Kernel::live`]. When it is made again (after a reconnect, or the
//!   kernel ended it), [`Live::Resubscribed`] tells each stream to read from
//!   its own cursor, so that nothing is missed between the two.
//!
//! The client library is blocking; every call here runs on a blocking
//! thread. Each call to the kernel (authenticate, command, read, subscribe)
//! has a deadline: past it, the gateway shuts its socket, which ends the call
//! as a lost connection, so a kernel that accepts but never answers holds no
//! thread and no lock for longer than the deadline.

use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use mitzo_client_events::{After, Cursor, LoggedEvent};
use mitzo_client_transport::account::{AddKeyParams, AddKeyRefusal, AddKeyResult};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandResult, ReadParams, ReadRefusal,
    ReadRefusalCode, ReadResult, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, SubscriptionMessage};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{broadcast, watch};

use crate::{Diagnostic, DiagnosticSink};

/// Makes a new connection to the kernel's socket.
pub type Connector = Arc<dyn Fn() -> io::Result<UnixStream> + Send + Sync>;

/// How long each call to the kernel may take.
const DEADLINE: Duration = Duration::from_secs(30);

/// The longest that handing the kernel one thing takes: a new connection's
/// authentication, and then the call, each with its own [`DEADLINE`].
pub const LONGEST_CALL: Duration = Duration::from_secs(2 * DEADLINE.as_secs());

/// How the gateway paces its kernel connection.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The wait between reconnection attempts.
    pub retry: Duration,
    /// The longest one call to the kernel may take.
    pub deadline: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            retry: Duration::from_secs(1),
            deadline: DEADLINE,
        }
    }
}

/// How many live messages a slow device stream may fall behind before it
/// reads from its cursor instead.
const LIVE_BUFFER: usize = 1024;

/// The gateway's view of its kernel connection, for devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    /// Not connected yet.
    Connecting,
    /// Connected and authenticated as the owner.
    Connected {
        /// The installation's owner, for a command's envelope.
        owner: String,
        /// The store generation, for a command's envelope.
        generation: u64,
    },
    /// The kernel cannot be reached or refused the gateway.
    Unreachable {
        /// One of [`GatewayCode`]'s kernel codes.
        code: GatewayCode,
    },
}

/// The gateway's own refusal codes. The list is closed; the client has
/// display text for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayCode {
    /// The request carries no login.
    NotSignedIn,
    /// The request's login has expired.
    LoginExpired,
    /// The request does not parse.
    BadRequest,
    /// A browser request from another origin.
    ForbiddenOrigin,
    /// The passphrase is wrong.
    SignInRefused,
    /// Too many wrong passphrases; wait.
    SignInThrottled,
    /// The login store cannot be used.
    StoreUnavailable,
    /// The kernel's socket cannot be reached.
    KernelUnreachable,
    /// The kernel refused the gateway's owner credential.
    KernelCredentialRefused,
    /// The kernel authenticated the gateway as something other than the
    /// owner.
    KernelWrongRole,
    /// The kernel's answer did not fit the wire.
    KernelProtocol,
    /// The connection closed before the kernel answered: the command may or
    /// may not have been admitted. Send it again with the same command ID.
    OutcomeUnknown,
    /// The work-item service is not configured or cannot be reached, or a
    /// read's answer was lost or is not JSON. Nothing was written: a write
    /// that reached the service and lost its answer is `OutcomeUnknown`.
    WorkItemsUnavailable,
    /// The ID names an earlier message or stop with other contents.
    IdReused,
    /// No message has this ID.
    UnknownMessage,
    /// The message has been handed to the kernel, or is finished: it can no
    /// longer be taken back or sent again.
    NotWaiting,
    /// The repository named for a working copy is not one the owner
    /// configured.
    UnknownRepository,
    /// The gateway could not make the working copy. Nothing was opened.
    WorkingCopyFailed,
    /// The gateway's index of the chats has not reached the kernel's answer
    /// yet (or cannot be read): ask again.
    IndexBehind,
    /// No verified publication of the owner's knowledge can be told to a
    /// chat. The answer's `why` is the code of the reason.
    KnowledgeUnavailable,
    /// What the chat would be told is longer than a session can be given.
    InstructionsTooLong,
    /// What the chat would be told could not be put where the kernel finds
    /// it. Nothing was opened.
    InstructionsFailed,
    /// The digest names no text that was made here.
    UnknownInstructions,
    /// A field of an agent profile cannot be as it is. The answer's `why`
    /// names it. Nothing was saved.
    InvalidProfile,
    /// No agent profile has this ID.
    UnknownProfile,
    /// A new agent profile has the ID of one there is. Nothing was saved.
    ProfileExists,
    /// The agent profile has a newer revision than the one that was edited.
    /// Nothing was saved.
    ProfileChanged,
    /// The owner has set up no account with this label. Nothing was saved.
    UnknownAccount,
    /// No admitted agent software offers this model with this account.
    /// Nothing was saved.
    UnknownModel,
}

impl GatewayCode {
    /// Every code, as on the wire.
    pub const ALL: &'static [Self] = &[
        Self::NotSignedIn,
        Self::LoginExpired,
        Self::BadRequest,
        Self::ForbiddenOrigin,
        Self::SignInRefused,
        Self::SignInThrottled,
        Self::StoreUnavailable,
        Self::KernelUnreachable,
        Self::KernelCredentialRefused,
        Self::KernelWrongRole,
        Self::KernelProtocol,
        Self::OutcomeUnknown,
        Self::WorkItemsUnavailable,
        Self::IdReused,
        Self::UnknownMessage,
        Self::NotWaiting,
        Self::UnknownRepository,
        Self::WorkingCopyFailed,
        Self::IndexBehind,
        Self::KnowledgeUnavailable,
        Self::InstructionsTooLong,
        Self::InstructionsFailed,
        Self::UnknownInstructions,
        Self::InvalidProfile,
        Self::UnknownProfile,
        Self::ProfileExists,
        Self::ProfileChanged,
        Self::UnknownAccount,
        Self::UnknownModel,
    ];
}

/// A live message for the device streams.
#[derive(Debug, Clone)]
pub enum Live {
    /// Events from the subscription, in log order.
    Events(Arc<Vec<LoggedEvent>>),
    /// The subscription was made again: read from your own cursor.
    Resubscribed,
}

/// Why a command was not answered by the kernel.
#[derive(Debug)]
pub enum CommandError {
    /// The kernel refused it. Nothing was written.
    Refused(CommandRefusal),
    /// The gateway could not forward it, or lost the answer.
    Gateway(GatewayCode),
}

/// Why the kernel did not say that a key is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKeyError {
    /// The kernel's refusal.
    Refused(AddKeyRefusal),
    /// The kernel was not handed it, or not all of it: nothing was saved.
    NotSent(GatewayCode),
    /// It was sent and its answer was lost: it may have been saved.
    Unknown,
}

/// Why a read was not answered.
#[derive(Debug)]
pub enum ReadError {
    /// The kernel refused it.
    Refused(ReadRefusal),
    /// The gateway could not forward it.
    Gateway(GatewayCode),
}

impl ReadError {
    /// The kernel's refusal code, or the gateway's own.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Refused(r) => r.code.code(),
            Self::Gateway(code) => code_str(*code),
        }
    }
}

struct Conn {
    client: Client,
    /// A second handle on the socket, to shut it when a call overruns.
    socket: UnixStream,
    owner: String,
    generation: u64,
}

impl Conn {
    fn connected(&self) -> Status {
        Status::Connected {
            owner: self.owner.clone(),
            generation: self.generation,
        }
    }
}

struct Inner {
    connect: Connector,
    credential: String,
    conn: Mutex<Option<Arc<Conn>>>,
    live: broadcast::Sender<Live>,
    status: watch::Sender<Status>,
    diag: DiagnosticSink,
    stop: AtomicBool,
    timing: Timing,
}

/// The kernel, as the gateway uses it. Cheap to clone.
#[derive(Clone)]
pub struct Kernel {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Kernel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kernel")
            .field("status", &*self.inner.status.borrow())
            .finish_non_exhaustive()
    }
}

/// The subscription's thread. Dropping it does not stop it; call
/// [`Pump::stop`].
#[derive(Debug)]
pub struct Pump {
    kernel: Kernel,
    thread: Option<JoinHandle<()>>,
}

impl Pump {
    /// Stops the subscription's thread and waits for it.
    pub fn stop(mut self) {
        self.kernel.inner.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            (self.kernel.inner.diag)(Diagnostic {
                stage: "kernel_subscription",
                code: "thread_panicked",
                detail: "the subscription's thread panicked".into(),
            });
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn after_cursor(c: &Cursor) -> After {
    match c {
        Cursor::Start => After::Start,
        Cursor::At(p) => After::Cursor(*p),
    }
}

impl Kernel {
    /// A kernel reached through `connect`, authenticating as the owner with
    /// `credential`. Connects on first use.
    pub fn new(connect: Connector, credential: String, diag: DiagnosticSink) -> Self {
        Self::with_timing(connect, credential, diag, Timing::default())
    }

    /// As [`Kernel::new`], with chosen timing.
    pub fn with_timing(
        connect: Connector,
        credential: String,
        diag: DiagnosticSink,
        timing: Timing,
    ) -> Self {
        let (live, _) = broadcast::channel(LIVE_BUFFER);
        let (status, _) = watch::channel(Status::Connecting);
        Self {
            inner: Arc::new(Inner {
                connect,
                credential,
                conn: Mutex::new(None),
                live,
                status,
                diag,
                stop: AtomicBool::new(false),
                timing,
            }),
        }
    }

    /// Starts the one subscription, from the log's head.
    pub fn start_subscription(&self) -> io::Result<Pump> {
        let k = self.clone();
        let thread = std::thread::Builder::new()
            .name("gateway-subscription".into())
            .spawn(move || k.pump())?;
        Ok(Pump {
            kernel: self.clone(),
            thread: Some(thread),
        })
    }

    /// Live messages for one device stream.
    pub fn live(&self) -> broadcast::Receiver<Live> {
        self.inner.live.subscribe()
    }

    /// The connection's status, as it changes.
    pub fn status(&self) -> watch::Receiver<Status> {
        self.inner.status.subscribe()
    }

    fn report(&self, stage: &'static str, code: &'static str, detail: String) {
        (self.inner.diag)(Diagnostic {
            stage,
            code,
            detail,
        });
    }

    fn set_status(&self, s: Status) {
        self.inner.status.send_if_modified(|cur| {
            if *cur == s {
                false
            } else {
                *cur = s;
                true
            }
        });
    }

    /// Runs `f`, a blocking call on `socket`'s connection, shutting the
    /// socket if it outlasts the deadline: the call then ends as a lost
    /// connection. Returns `f`'s answer and whether the deadline fired.
    fn guarded<T>(&self, socket: &UnixStream, f: impl FnOnce() -> T) -> (T, bool) {
        let deadline = self.inner.timing.deadline;
        let (done, wait) = mpsc::channel::<()>();
        let watchdog = socket.try_clone().and_then(|s| {
            std::thread::Builder::new()
                .name("gateway-deadline".into())
                .spawn(move || match wait.recv_timeout(deadline) {
                    Err(RecvTimeoutError::Timeout) => {
                        // Ending the call is the point; a socket already
                        // closed needs nothing more.
                        let _ = s.shutdown(Shutdown::Both);
                        true
                    }
                    _ => false,
                })
        });
        let watchdog = match watchdog {
            Ok(w) => Some(w),
            Err(e) => {
                self.report("kernel_deadline", "watchdog_unavailable", e.to_string());
                None
            }
        };
        let out = f();
        drop(done);
        let fired = watchdog.is_some_and(|w| w.join().unwrap_or(false));
        if fired {
            self.report(
                "kernel_deadline",
                "kernel_deadline",
                format!("a kernel call took longer than {deadline:?}"),
            );
        }
        (out, fired)
    }

    /// The current connection, or a new one, authenticated as the owner. The
    /// slot's lock is not held while connecting.
    fn conn(&self) -> Result<Arc<Conn>, GatewayCode> {
        if let Some(c) = lock(&self.inner.conn).as_ref()
            && !c.client.is_closed()
        {
            return Ok(c.clone());
        }
        let fail = |code: GatewayCode, stage: &'static str, detail: String| {
            self.report(stage, code_str(code), detail);
            self.set_status(Status::Unreachable { code });
            code
        };
        let socket = (self.inner.connect)().map_err(|e| {
            fail(
                GatewayCode::KernelUnreachable,
                "kernel_connect",
                e.to_string(),
            )
        })?;
        let client = socket
            .try_clone()
            .and_then(Client::from_stream)
            .map_err(|e| {
                fail(
                    GatewayCode::KernelUnreachable,
                    "kernel_connect",
                    e.to_string(),
                )
            })?;
        let (auth, _) = self.guarded(&socket, || {
            client.authenticate(CallerName::Owner, self.inner.credential.as_str())
        });
        let auth = auth.map_err(|e| {
            let code = match e {
                ClientError::Caller(_) => GatewayCode::KernelCredentialRefused,
                ClientError::Io(_) | ClientError::Disconnected => GatewayCode::KernelUnreachable,
                _ => GatewayCode::KernelProtocol,
            };
            fail(code, "kernel_authenticate", e.to_string())
        })?;
        if auth.caller != CallerName::Owner {
            return Err(fail(
                GatewayCode::KernelWrongRole,
                "kernel_authenticate",
                "the kernel did not authenticate the gateway as the owner".into(),
            ));
        }
        let fresh = Arc::new(Conn {
            client,
            socket,
            owner: auth.owner.as_str().to_owned(),
            generation: auth.generation,
        });
        let mut slot = lock(&self.inner.conn);
        if let Some(c) = slot.as_ref()
            && !c.client.is_closed()
        {
            // Another caller connected meanwhile; use its connection. Ours
            // closes when dropped and changes nothing at the kernel.
            return Ok(c.clone());
        }
        *slot = Some(fresh.clone());
        self.set_status(fresh.connected());
        Ok(fresh)
    }

    /// Forgets `c` if it is still the current connection; `true` if it was.
    /// Only then does its loss say anything about the kernel now.
    fn drop_conn(&self, c: &Arc<Conn>) -> bool {
        let mut slot = lock(&self.inner.conn);
        if slot.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, c)) {
            *slot = None;
            true
        } else {
            false
        }
    }

    /// Drops `c` and, if it was current, reports the kernel as `code`.
    fn lost(&self, c: &Arc<Conn>, code: GatewayCode) {
        if self.drop_conn(c) {
            self.set_status(Status::Unreachable { code });
        }
    }

    /// Forwards one command as the device made it. Blocking.
    pub fn command(&self, params: &CommandParams) -> Result<CommandResult, CommandError> {
        let conn = self.conn().map_err(CommandError::Gateway)?;
        let (answer, overran) = self.guarded(&conn.socket, || conn.client.command(params));
        answer.map_err(|e| match e {
            ClientError::Command(r) => CommandError::Refused(r),
            ClientError::Caller(_) => {
                self.lost(&conn, GatewayCode::KernelCredentialRefused);
                CommandError::Gateway(GatewayCode::KernelCredentialRefused)
            }
            other => {
                // A write failure, a lost connection, an overrun or an answer
                // that did not fit the wire: the command may have been
                // admitted. The device resends it with the same ID.
                self.report("kernel_command", "outcome_unknown", other.to_string());
                if overran {
                    self.lost(&conn, GatewayCode::KernelUnreachable);
                } else {
                    self.drop_conn(&conn);
                }
                CommandError::Gateway(GatewayCode::OutcomeUnknown)
            }
        })
    }

    /// Hands the kernel an API key, once: nothing here sends it again.
    /// Blocking. The diagnostic of a lost answer is in words of its own, so
    /// that it can quote nothing.
    pub fn add_key(&self, params: &AddKeyParams) -> Result<AddKeyResult, AddKeyError> {
        let conn = self.conn().map_err(AddKeyError::NotSent)?;
        let (answer, overran) = self.guarded(&conn.socket, || conn.client.add_key(params));
        answer.map_err(|e| {
            // The line's end is written last, and the kernel acts on no line
            // without one: a write that failed has saved nothing.
            let (code, error) = match e {
                ClientError::Io(_) => {
                    let code = GatewayCode::KernelUnreachable;
                    (code_str(code), AddKeyError::NotSent(code))
                }
                _ => ("outcome_unknown", AddKeyError::Unknown),
            };
            let how = match e {
                ClientError::AddKey(r) => return AddKeyError::Refused(r),
                ClientError::Caller(_) => {
                    self.lost(&conn, GatewayCode::KernelCredentialRefused);
                    return AddKeyError::NotSent(GatewayCode::KernelCredentialRefused);
                }
                ClientError::Io(_) => "the connection could not be written",
                ClientError::Disconnected => "the connection closed before the answer",
                ClientError::Protocol(_)
                | ClientError::Command(_)
                | ClientError::Read(_)
                | ClientError::ChangeKey(_) => "the answer did not fit the wire",
            };
            self.report("kernel_add_key", code, how.into());
            if overran {
                self.lost(&conn, GatewayCode::KernelUnreachable);
            } else {
                self.drop_conn(&conn);
            }
            error
        })
    }

    /// Reads the log for a device. Blocking.
    pub fn read(&self, params: &ReadParams) -> Result<ReadResult, ReadError> {
        let conn = self.conn().map_err(ReadError::Gateway)?;
        let (answer, overran) = self.guarded(&conn.socket, || conn.client.read(params));
        answer.map_err(|e| self.read_error("kernel_read", &conn, overran, e))
    }

    /// A current-state read for a device (`sessions.list`, `session.state`
    /// and the owner's installation reads), decoded as `T`, the method's
    /// result type. Its refusal is a read refusal. Blocking.
    pub fn state<T: DeserializeOwned>(
        &self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T, ReadError> {
        let conn = self.conn().map_err(ReadError::Gateway)?;
        let (answer, overran) = self.guarded(&conn.socket, || conn.client.state(method, params));
        answer.map_err(|e| self.read_error("kernel_state", &conn, overran, e))
    }

    /// Asks the kernel on a blocking thread. A task that fails is reported
    /// at `stage`, and is a kernel that cannot be reached.
    pub(crate) async fn ask<T: Send + 'static>(
        &self,
        stage: &'static str,
        ask: impl FnOnce(&Kernel) -> Result<T, ReadError> + Send + 'static,
    ) -> Result<T, ReadError> {
        let kernel = self.clone();
        let answer = tokio::task::spawn_blocking(move || ask(&kernel)).await;
        answer.unwrap_or_else(|e| {
            self.report(stage, "read_task_failed", e.to_string());
            Err(ReadError::Gateway(GatewayCode::KernelUnreachable))
        })
    }

    /// A failed read's error, with the connection dropped when the failure
    /// says it is no longer usable.
    fn read_error(
        &self,
        stage: &'static str,
        conn: &Arc<Conn>,
        overran: bool,
        e: ClientError,
    ) -> ReadError {
        match e {
            ClientError::Read(r) => ReadError::Refused(r),
            ClientError::Caller(_) => {
                self.lost(conn, GatewayCode::KernelCredentialRefused);
                ReadError::Gateway(GatewayCode::KernelCredentialRefused)
            }
            ClientError::Protocol(why) => {
                self.report(stage, "kernel_protocol", why);
                ReadError::Gateway(GatewayCode::KernelProtocol)
            }
            other => {
                self.report(stage, "kernel_unreachable", other.to_string());
                if overran {
                    self.lost(conn, GatewayCode::KernelUnreachable);
                } else {
                    self.drop_conn(conn);
                }
                ReadError::Gateway(GatewayCode::KernelUnreachable)
            }
        }
    }

    fn sleep_unless_stopped(&self) {
        let retry = self.inner.timing.retry;
        let step = Duration::from_millis(20).min(retry);
        let mut waited = Duration::ZERO;
        while waited < retry && !self.inner.stop.load(Ordering::SeqCst) {
            std::thread::sleep(step);
            waited += step;
        }
    }

    /// The one subscription. Resumes from the last event it relayed.
    fn pump(&self) {
        let mut after = After::Head;
        while !self.inner.stop.load(Ordering::SeqCst) {
            let Ok(conn) = self.conn() else {
                self.sleep_unless_stopped();
                continue;
            };
            let params = SubscribeParams {
                after,
                filter: None,
            };
            let (sub, _) = self.guarded(&conn.socket, || conn.client.subscribe(&params));
            let sub = match sub {
                Ok(s) => s,
                Err(ClientError::Read(r)) => {
                    self.report(
                        "kernel_subscribe",
                        "subscribe_refused",
                        format!("{}: {:?}", r.code.code(), r.detail),
                    );
                    match (r.code, r.first_cursor) {
                        (ReadRefusalCode::CursorAhead, _) => {
                            // The log is not the one this cursor came from.
                            // The devices' own cursors decide what they read.
                            after = After::Head;
                        }
                        (ReadRefusalCode::HistoryRotated, Some(first)) => {
                            // The log was rotated past this cursor (kernel
                            // note revision 21; decision E3). Relay from the
                            // earliest cursor still served, which starts with
                            // store.rotated. A device behind it is refused on
                            // its own read and reads current state.
                            after = After::Cursor(first);
                        }
                        _ => {}
                    }
                    self.sleep_unless_stopped();
                    continue;
                }
                Err(e) => {
                    self.report("kernel_subscribe", "subscribe_failed", e.to_string());
                    self.lost(&conn, GatewayCode::KernelUnreachable);
                    self.sleep_unless_stopped();
                    continue;
                }
            };
            if after == After::Head {
                after = after_cursor(&sub.head);
            }
            // Subscribed on a live connection: the kernel is reachable, even
            // if an older connection's loss was reported after this one
            // connected.
            if lock(&self.inner.conn)
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &conn))
            {
                self.set_status(conn.connected());
            }
            // Ignored when no device is listening.
            let _ = self.inner.live.send(Live::Resubscribed);
            loop {
                if self.inner.stop.load(Ordering::SeqCst) {
                    return;
                }
                match sub.recv_timeout(Duration::from_millis(100)) {
                    None => {}
                    Some(SubscriptionMessage::Batch(events)) => {
                        if let Some(last) = events.last() {
                            after = After::Cursor(last.position);
                        }
                        let _ = self.inner.live.send(Live::Events(Arc::new(events)));
                    }
                    Some(SubscriptionMessage::End(end)) => {
                        after = after_cursor(&end.resume_after);
                        break;
                    }
                    Some(
                        SubscriptionMessage::KernelFailing | SubscriptionMessage::Disconnected,
                    ) => {
                        // Reported only if this was still the current
                        // connection: a newer one may already be live.
                        self.lost(&conn, GatewayCode::KernelUnreachable);
                        self.sleep_unless_stopped();
                        break;
                    }
                }
            }
        }
    }
}

/// The wire form of a gateway code.
pub fn code_str(code: GatewayCode) -> &'static str {
    match code {
        GatewayCode::NotSignedIn => "not_signed_in",
        GatewayCode::LoginExpired => "login_expired",
        GatewayCode::BadRequest => "bad_request",
        GatewayCode::ForbiddenOrigin => "forbidden_origin",
        GatewayCode::SignInRefused => "sign_in_refused",
        GatewayCode::SignInThrottled => "sign_in_throttled",
        GatewayCode::StoreUnavailable => "store_unavailable",
        GatewayCode::KernelUnreachable => "kernel_unreachable",
        GatewayCode::KernelCredentialRefused => "kernel_credential_refused",
        GatewayCode::KernelWrongRole => "kernel_wrong_role",
        GatewayCode::KernelProtocol => "kernel_protocol",
        GatewayCode::OutcomeUnknown => "outcome_unknown",
        GatewayCode::WorkItemsUnavailable => "work_items_unavailable",
        GatewayCode::IdReused => "id_reused",
        GatewayCode::UnknownMessage => "unknown_message",
        GatewayCode::NotWaiting => "not_waiting",
        GatewayCode::UnknownRepository => "unknown_repository",
        GatewayCode::WorkingCopyFailed => "working_copy_failed",
        GatewayCode::IndexBehind => "index_behind",
        GatewayCode::KnowledgeUnavailable => "knowledge_unavailable",
        GatewayCode::InstructionsTooLong => "instructions_too_long",
        GatewayCode::InstructionsFailed => "instructions_failed",
        GatewayCode::UnknownInstructions => "unknown_instructions",
        GatewayCode::InvalidProfile => "invalid_profile",
        GatewayCode::UnknownProfile => "unknown_profile",
        GatewayCode::ProfileExists => "profile_exists",
        GatewayCode::ProfileChanged => "profile_changed",
        GatewayCode::UnknownAccount => "unknown_account",
        GatewayCode::UnknownModel => "unknown_model",
    }
}
