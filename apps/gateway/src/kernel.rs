//! The gateway's side of the kernel: one connection under the owner's role,
//! over `mitzo-client-transport`, and one event subscription on it.
//!
//! - [`Kernel::command`] forwards a device's command as it was made and
//!   returns the kernel's answer. It never retries: a command whose answer
//!   was lost is resent by the device, with the same command ID.
//! - [`Kernel::read`] reads the log from a device's cursor.
//! - The subscription's events go to every signed-in device's stream through
//!   [`Kernel::live`]. When it is made again (after a reconnect, or the
//!   kernel ended it), [`Live::Resubscribed`] tells each stream to read from
//!   its own cursor, so that nothing is missed between the two.
//!
//! The client library is blocking; every call here runs on a blocking
//! thread.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use mitzo_client_events::{After, Cursor, LoggedEvent};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandResult, ReadParams, ReadRefusal,
    ReadRefusalCode, ReadResult, SubscribeParams,
};
use mitzo_client_transport::{Client, ClientError, SubscriptionMessage};
use serde::Serialize;
use tokio::sync::{broadcast, watch};

use crate::{Diagnostic, DiagnosticSink};

/// Makes a new connection to the kernel's socket.
pub type Connector = Arc<dyn Fn() -> io::Result<Client> + Send + Sync>;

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

/// Why a read was not answered.
#[derive(Debug)]
pub enum ReadError {
    /// The kernel refused it.
    Refused(ReadRefusal),
    /// The gateway could not forward it.
    Gateway(GatewayCode),
}

struct Conn {
    client: Client,
}

struct Inner {
    connect: Connector,
    credential: String,
    conn: Mutex<Option<Arc<Conn>>>,
    live: broadcast::Sender<Live>,
    status: watch::Sender<Status>,
    diag: DiagnosticSink,
    stop: AtomicBool,
    retry: Duration,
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
        Self::with_retry(connect, credential, diag, Duration::from_secs(1))
    }

    /// As [`Kernel::new`], waiting `retry` between reconnection attempts.
    pub fn with_retry(
        connect: Connector,
        credential: String,
        diag: DiagnosticSink,
        retry: Duration,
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
                retry,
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

    fn unreachable(&self, code: GatewayCode) {
        self.set_status(Status::Unreachable { code });
    }

    /// The current connection, or a new one, authenticated as the owner.
    fn conn(&self) -> Result<Arc<Conn>, GatewayCode> {
        let mut slot = lock(&self.inner.conn);
        if let Some(c) = slot.as_ref()
            && !c.client.is_closed()
        {
            return Ok(c.clone());
        }
        *slot = None;
        let client = (self.inner.connect)().map_err(|e| {
            self.report("kernel_connect", "kernel_unreachable", e.to_string());
            self.unreachable(GatewayCode::KernelUnreachable);
            GatewayCode::KernelUnreachable
        })?;
        let auth = client
            .authenticate(CallerName::Owner, self.inner.credential.as_str())
            .map_err(|e| {
                let code = match e {
                    ClientError::Caller(_) => GatewayCode::KernelCredentialRefused,
                    ClientError::Io(_) | ClientError::Disconnected => {
                        GatewayCode::KernelUnreachable
                    }
                    _ => GatewayCode::KernelProtocol,
                };
                self.report("kernel_authenticate", code_str(code), e.to_string());
                self.unreachable(code);
                code
            })?;
        if auth.caller != CallerName::Owner {
            self.report(
                "kernel_authenticate",
                "kernel_wrong_role",
                "the kernel did not authenticate the gateway as the owner".into(),
            );
            self.unreachable(GatewayCode::KernelWrongRole);
            return Err(GatewayCode::KernelWrongRole);
        }
        self.set_status(Status::Connected {
            owner: auth.owner.as_str().to_owned(),
            generation: auth.generation,
        });
        let c = Arc::new(Conn { client });
        *slot = Some(c.clone());
        Ok(c)
    }

    /// Forgets `c` if it is still the current connection.
    fn drop_conn(&self, c: &Arc<Conn>) {
        let mut slot = lock(&self.inner.conn);
        if slot.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, c)) {
            *slot = None;
        }
    }

    /// Forwards one command as the device made it. Blocking.
    pub fn command(&self, params: &CommandParams) -> Result<CommandResult, CommandError> {
        let conn = self.conn().map_err(CommandError::Gateway)?;
        conn.client.command(params).map_err(|e| match e {
            ClientError::Command(r) => CommandError::Refused(r),
            ClientError::Caller(_) => {
                self.drop_conn(&conn);
                self.unreachable(GatewayCode::KernelCredentialRefused);
                CommandError::Gateway(GatewayCode::KernelCredentialRefused)
            }
            other => {
                // A write failure, a lost connection or an answer that did
                // not fit the wire: the command may have been admitted.
                self.report("kernel_command", "outcome_unknown", other.to_string());
                self.drop_conn(&conn);
                CommandError::Gateway(GatewayCode::OutcomeUnknown)
            }
        })
    }

    /// Reads the log for a device. Blocking.
    pub fn read(&self, params: &ReadParams) -> Result<ReadResult, ReadError> {
        let conn = self.conn().map_err(ReadError::Gateway)?;
        conn.client.read(params).map_err(|e| match e {
            ClientError::Read(r) => ReadError::Refused(r),
            ClientError::Caller(_) => {
                self.drop_conn(&conn);
                ReadError::Gateway(GatewayCode::KernelCredentialRefused)
            }
            ClientError::Protocol(why) => {
                self.report("kernel_read", "kernel_protocol", why);
                ReadError::Gateway(GatewayCode::KernelProtocol)
            }
            other => {
                self.drop_conn(&conn);
                ReadError::Gateway(match other {
                    ClientError::Io(_) | ClientError::Disconnected => {
                        GatewayCode::KernelUnreachable
                    }
                    _ => GatewayCode::KernelProtocol,
                })
            }
        })
    }

    fn sleep_unless_stopped(&self) {
        let step = Duration::from_millis(20).min(self.inner.retry);
        let mut waited = Duration::ZERO;
        while waited < self.inner.retry && !self.inner.stop.load(Ordering::SeqCst) {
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
            let sub = match conn.client.subscribe(&SubscribeParams {
                after,
                filter: None,
            }) {
                Ok(s) => s,
                Err(ClientError::Read(r)) => {
                    self.report(
                        "kernel_subscribe",
                        "subscribe_refused",
                        format!("{}: {:?}", r.code.code(), r.detail),
                    );
                    if r.code == ReadRefusalCode::CursorAhead {
                        // The log is not the one this cursor came from. The
                        // devices' own cursors decide what they read.
                        after = After::Head;
                    }
                    self.sleep_unless_stopped();
                    continue;
                }
                Err(e) => {
                    self.report("kernel_subscribe", "subscribe_failed", e.to_string());
                    self.drop_conn(&conn);
                    self.sleep_unless_stopped();
                    continue;
                }
            };
            if after == After::Head {
                after = after_cursor(&sub.head);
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
                        self.drop_conn(&conn);
                        self.unreachable(GatewayCode::KernelUnreachable);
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
    }
}
