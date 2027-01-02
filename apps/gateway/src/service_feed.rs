//! Session state for named services, never content (kernel design note,
//! decision D1, route (b)).
//!
//! A service holding `deliver` on a session the owner opened cannot read that
//! session from the kernel: the kernel's read rules do not widen. It still has
//! to know the session's revision (a `turn.submit` names it) and when the turn
//! it delivered has ended. The owner decided that the gateway, which reads
//! everything under the owner's role, forwards that state.
//!
//! This is that forwarder. It is a second listener, on its own Unix socket,
//! speaking the same client wire as the kernel (`mitzo-client-transport`):
//!
//! - **`caller.authenticate`** as `service:<name>`, with the credential the
//!   gateway's configuration names for it. No other caller is accepted.
//! - **`event.read` and `event.subscribe`**, through the client-events hub
//!   and its read rules. A service reads only the sessions the configuration
//!   names for it, and every event of them **without content**: the hub's
//!   service visibility. No installation events.
//! - **`sessions.list`**: the current state of those same sessions, without
//!   content, as of a cursor. A service whose cursor the kernel's log no
//!   longer reaches asks for it, and reads on from there (application spec,
//!   section 3.4). Every other current-state read is refused `forbidden`.
//! - **Every command is refused `forbidden`.** A service sends its commands
//!   to the kernel itself, under its own name; this listener composes and
//!   forwards none (the application's rule 5).
//!
//! The hub's source is the gateway's own kernel connection, read on demand;
//! its live events are published to the hub as they arrive. The kernel's
//! log stays the only record: nothing here is stored.
//!
//! Which sessions a service may read is configuration, set by the owner.
//! The kernel's `deliver` grants (revision 21) are recorded in the kernel's
//! log but do not reach the client wire yet; when they do, the scope can be
//! taken from them instead.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use mitzo_client_events::{
    After, Cursor, EventSource, Hub, HubConfig, LoggedEvent, Name, Position, Principal, ReadRules,
    ServiceGrant, SessionId, SourceError,
};
use mitzo_client_transport::ids::GeneralId;
use mitzo_client_transport::state::{
    PendingView, SessionView, SessionsListParams, SessionsListResult, StateAnswer, StateRequest,
    StateResult, method,
};
use mitzo_client_transport::wire::{
    CallerName, CommandParams, CommandRefusal, CommandRefusalCode, CommandResult, ReadParams,
    ReadRefusal, ReadRefusalCode,
};
use mitzo_client_transport::{Authenticated, CredentialKey, Server, ServerConfig, Service};

use tokio::sync::broadcast;

use crate::kernel::{Kernel, Live, ReadError, Status, code_str};
use crate::{Diagnostic, DiagnosticSink};

/// One service the feed serves.
#[derive(Debug, Clone)]
pub struct FeedService {
    /// Its credential at this listener.
    pub credential: String,
    /// The sessions whose state it receives.
    pub sessions: BTreeSet<SessionId>,
}

/// The feed's configuration.
#[derive(Debug, Clone)]
pub struct FeedConfig {
    /// Its socket. The directory that holds it must be the owner's alone.
    pub socket: PathBuf,
    /// The services, by name.
    pub services: BTreeMap<Name, FeedService>,
}

impl FeedConfig {
    /// The hub's read rules: each service, its sessions, no installation
    /// events, and nothing for sessions merely opened under its name.
    pub fn rules(&self) -> ReadRules {
        ReadRules {
            opened_by_self: false,
            services: self
                .services
                .iter()
                .map(|(name, s)| {
                    (
                        name.clone(),
                        ServiceGrant {
                            sessions: s.sessions.clone(),
                            installation_events: false,
                        },
                    )
                })
                .collect(),
        }
    }
}

/// The gateway's kernel connection as the hub's event source.
pub struct KernelSource {
    kernel: Kernel,
    head: Mutex<Cursor>,
    first: Mutex<Option<Position>>,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for KernelSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KernelSource")
            .field("kernel", &self.kernel)
            .field("head", &self.head)
            .field("first", &self.first)
            .finish_non_exhaustive()
    }
}

impl KernelSource {
    /// A source reading through `kernel`, reporting failures to `diag`.
    pub fn new(kernel: Kernel, diag: DiagnosticSink) -> Self {
        Self {
            kernel,
            head: Mutex::new(Cursor::Start),
            first: Mutex::new(None),
            diag,
        }
    }

    fn note_head(&self, head: Cursor) {
        let mut h = self.head.lock().unwrap_or_else(PoisonError::into_inner);
        if head > *h {
            *h = head;
        }
    }

    /// Turns a failed kernel read into the hub's error. A `history_rotated`
    /// refusal records the kernel's first served cursor, so the hub tells a
    /// service `history_rotated {first_cursor}` itself (decision E3) rather
    /// than `read_failed`.
    fn source_error(&self, stage: &'static str, e: &ReadError) -> SourceError {
        let detail = match e {
            ReadError::Gateway(code) => code_str(*code).to_owned(),
            ReadError::Refused(r) => {
                if let Some(first) = r.first_cursor {
                    *self.first.lock().unwrap_or_else(PoisonError::into_inner) = Some(first);
                }
                r.code.code().to_owned()
            }
        };
        (self.diag)(Diagnostic {
            stage: "service_feed",
            code: stage,
            detail: detail.clone(),
        });
        SourceError { stage, detail }
    }
}

impl EventSource for KernelSource {
    fn read_after(&self, after: Cursor, limit: usize) -> Result<Vec<LoggedEvent>, SourceError> {
        let page = self
            .kernel
            .read(&ReadParams {
                after: After::from(after),
                filter: None,
                limit: Some(u64::try_from(limit).unwrap_or(u64::MAX)),
            })
            .map_err(|e| self.source_error("kernel_read_failed", &e))?;
        self.note_head(page.head);
        Ok(page.events)
    }

    fn head(&self) -> Cursor {
        // One small read asks the kernel. If it cannot answer, the failure is
        // reported and the last head seen is returned: the hub then reads
        // from the kernel again on the next request, which fails the same
        // way while the kernel is unreachable.
        match self.kernel.read(&ReadParams {
            after: After::Head,
            filter: None,
            limit: Some(1),
        }) {
            Ok(page) => self.note_head(page.head),
            Err(e) => {
                self.source_error("kernel_head_failed", &e);
            }
        }
        *self.head.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn first_cursor(&self) -> Option<Position> {
        *self.first.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn session_opened_by(&self, _session: &SessionId) -> Option<Principal> {
        // The feed's rules never serve a session by who opened it.
        None
    }
}

/// One of the feed's callers.
struct Caller {
    key: CredentialKey,
    /// The digest of its credential.
    credential: [u8; 32],
    /// The sessions whose state it receives.
    sessions: BTreeSet<SessionId>,
}

/// A session's state as a service may read it: the owner's view without the
/// pending seed's text, which is content, and without the overrides, which
/// only the owner's clients use. Every field is named, with no `..`, so a field
/// added to either view does not build until someone has decided here whether a
/// service may see it.
fn for_a_service(view: SessionView) -> SessionView {
    let SessionView {
        session,
        state,
        unavailable_reason,
        session_revision,
        instance,
        turn,
        steer_pending,
        policy_revision,
        mode,
        overrides: _owners,
        budget,
        spent,
        powers,
        pending:
            PendingView {
                start,
                seed_set_by,
                seed: _content,
                account,
            },
        outcome_unknown,
        awaiting_approval,
    } = view;
    SessionView {
        session,
        state,
        unavailable_reason,
        session_revision,
        instance,
        turn,
        steer_pending,
        policy_revision,
        mode,
        overrides: None,
        budget,
        spent,
        powers,
        pending: PendingView {
            start,
            seed_set_by,
            seed: None,
            account,
        },
        outcome_unknown,
        awaiting_approval,
    }
}

/// The feed's callers: configured services only, and no commands.
pub struct FeedCallers {
    services: BTreeMap<Name, Caller>,
    kernel: Kernel,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for FeedCallers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedCallers")
            .field("services", &self.services.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

fn sha256(s: &str) -> [u8; 32] {
    mitzo_crypto_provider::digest::sha256(s.as_bytes())
}

impl FeedCallers {
    /// The callers `config` names, answering with `kernel`'s owner and
    /// generation. A failed read of the kernel is reported to `diag`.
    pub fn new(config: &FeedConfig, kernel: Kernel, diag: DiagnosticSink) -> Self {
        let services = config
            .services
            .iter()
            .zip(1u64..)
            .map(|((name, s), n)| {
                let caller = Caller {
                    key: CredentialKey(n),
                    credential: sha256(&s.credential),
                    sessions: s.sessions.clone(),
                };
                (name.clone(), caller)
            })
            .collect();
        Self {
            services,
            kernel,
            diag,
        }
    }
}

impl Service for FeedCallers {
    fn authenticate(&self, caller: &CallerName, credential: &str) -> Option<Authenticated> {
        let CallerName::Service(name) = caller else {
            return None;
        };
        let known = self.services.get(name)?;
        // Digests of equal length, compared whole.
        let given = sha256(credential);
        if given
            .iter()
            .zip(&known.credential)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            != 0
        {
            return None;
        }
        // The envelope a service would put on a kernel command; it is told
        // only once the gateway has reached the kernel.
        let status = self.kernel.status();
        let Status::Connected { owner, generation } = &*status.borrow() else {
            return None;
        };
        Some(Authenticated {
            credential: known.key,
            owner: owner.parse::<GeneralId>().ok()?,
            generation: *generation,
        })
    }

    fn command(
        &self,
        _caller: &CallerName,
        _params: CommandParams,
    ) -> Result<CommandResult, CommandRefusal> {
        Err(CommandRefusal::new(CommandRefusalCode::Forbidden))
    }

    /// `sessions.list` only, and of it the sessions the configuration names
    /// for the caller. The kernel answers the gateway as the owner, so what
    /// is content there is taken out here.
    fn state(
        &self,
        caller: &CallerName,
        request: StateRequest,
    ) -> Result<StateResult, ReadRefusal> {
        let forbidden = || ReadRefusal::bare(ReadRefusalCode::Forbidden);
        let (CallerName::Service(name), StateRequest::Sessions { live_only }) = (caller, request)
        else {
            return Err(forbidden());
        };
        let known = self.services.get(name).ok_or_else(forbidden)?;
        let all: SessionsListResult = self
            .kernel
            .state(method::SESSIONS_LIST, &SessionsListParams { live_only })
            .map_err(|e| {
                let (detail, refusal) = match e {
                    ReadError::Refused(r) => (r.code.code().to_owned(), r),
                    ReadError::Gateway(code) => (
                        code_str(code).to_owned(),
                        ReadRefusal::bare(ReadRefusalCode::ReadFailed),
                    ),
                };
                (self.diag)(Diagnostic {
                    stage: "service_feed",
                    code: "kernel_state_failed",
                    detail,
                });
                refusal
            })?;
        let sessions = all
            .sessions
            .into_iter()
            .filter(|s| {
                known
                    .sessions
                    .contains(&SessionId::from_number(s.session.0))
            })
            .map(for_a_service)
            .collect();
        Ok(StateResult {
            cursor: all.cursor,
            answer: StateAnswer::Sessions(sessions),
        })
    }
}

/// The running feed.
#[derive(Debug)]
pub struct Feed {
    /// Its server.
    pub server: Server,
    /// Its hub, to publish live events to.
    pub hub: Hub,
}

/// Starts the feed on `config.socket`. A stale socket left by an earlier
/// run of the gateway (one nobody answers on) is removed first; a socket
/// still being served, or any other file there, is an error.
pub fn start(config: &FeedConfig, kernel: Kernel, diag: DiagnosticSink) -> Result<Feed, String> {
    remove_stale_socket(&config.socket)?;
    let hub = Hub::new(
        Arc::new(KernelSource::new(kernel.clone(), diag.clone())),
        config.rules(),
        HubConfig::default(),
    );
    let callers = Arc::new(FeedCallers::new(config, kernel, diag.clone()));
    let server = Server::bind(
        &config.socket,
        callers,
        hub.clone(),
        ServerConfig::default(),
        Arc::new(move |d: mitzo_client_transport::Diagnostic| {
            diag(Diagnostic {
                stage: "service_feed",
                code: d.code,
                detail: format!("{} (connection {}): {}", d.stage, d.connection, d.detail),
            });
        }),
    )
    .map_err(|e| format!("bind the service feed at {}: {e}", config.socket.display()))?;
    Ok(Feed { server, hub })
}

/// Publishes the gateway's live kernel events to the feed's hub, until the
/// gateway's live channel closes. Where events may have been missed (the
/// gateway's own subscription was made again, or this task fell behind),
/// every service subscription is ended (`rules_changed`), and each reads on
/// from its own cursor, so nothing is skipped.
pub async fn bridge(hub: Hub, mut live: broadcast::Receiver<Live>) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match live.recv().await {
            Ok(Live::Events(events)) => hub.publish(&events),
            Ok(Live::Resubscribed) | Err(RecvError::Lagged(_)) => hub.set_rules(hub.rules()),
            Err(RecvError::Closed) => {
                hub.shutdown();
                return;
            }
        }
    }
}

fn remove_stale_socket(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        // A socket someone still answers on belongs to a running gateway:
        // never unlink it. Only one that refuses a connection is stale.
        Ok(m) if m.file_type().is_socket() => match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => Err(format!(
                "another process is serving {}; not replacing it",
                path.display()
            )),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                std::fs::remove_file(path)
                    .map_err(|e| format!("remove the stale socket {}: {e}", path.display()))
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        },
        Ok(_) => Err(format!(
            "{} exists and is not a socket; not removing it",
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
