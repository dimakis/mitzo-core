//! The named services this process hosts, and how each runs.
//!
//! A named service (application spec, section 3.1: the tool providers of
//! slice 15, the pull-request watch and the flow runner) is one thread of
//! this process with its own connection to the gateway's feed. At P1 every
//! named service follows that feed — read, subscribe, persist its cursor
//! ([`feed`]) — and nothing else; what a named service *does* with the
//! state it follows arrives with the slice that owns it.
//!
//! Each one is started and stopped on its own, and each has its own
//! connection, so a second named service starting or stopping touches
//! nothing of the first (application spec, section 9, slice 1). A session
//! that fails — a feed that is down, or a refusal — is retried after
//! `retry_delay`, from the stored cursor, and the failure is visible in
//! health and in the diagnostics; a refusal that will not fix itself (the
//! gateway's feed does not serve this name, or the credential is wrong) is
//! retried too, because the configuration can be fixed without restarting
//! this process: the gateway's feed reads its rules per session.
//!
//! The supervisor is deliberately plain: one thread per service, a stop
//! flag checked on every tick, and no shared mutable state beyond each
//! service's status. A failing service cannot take down another.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mitzo_client_events::Name;

use crate::config::Config;
use crate::feed::{self, Follower, Status};
use crate::store::Store;
use crate::{Diagnostic, DiagnosticSink};

/// How long the calls of one feed session may take, and how the supervisor
/// paces itself.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The bound on one connection and one call.
    pub call_timeout: Duration,
    /// How often a live subscription is checked for a stop.
    pub recv_tick: Duration,
    /// The wait between two connection attempts.
    pub retry_delay: Duration,
}

/// The timing tests run with: fast ticks, no long waits.
impl Timing {
    /// A fast timing for tests.
    pub fn test() -> Self {
        Timing {
            call_timeout: Duration::from_secs(2),
            recv_tick: Duration::from_millis(10),
            retry_delay: Duration::from_millis(10),
        }
    }
}

/// One named service, apart from its thread.
struct Entry {
    follower: Follower,
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Entry {
    fn new(follower: Follower) -> Self {
        Entry {
            follower,
            status: Arc::new(Mutex::new(Status::stopped())),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }
}

/// The named services, by name.
pub struct Registry {
    entries: BTreeMap<Name, Entry>,
    store: Store,
    handle: tokio::runtime::Handle,
    diag: DiagnosticSink,
}

impl std::fmt::Debug for Registry {
    /// The named services only: no credential and no store connection
    /// string is shown.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("services", &self.entries.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Registry {
    /// Builds the registry from the checked configuration and the call
    /// timing (the configuration's own for a served process, a faster one
    /// for tests), each named service connecting to the gateway's feed
    /// socket. Nothing runs yet.
    pub fn new(
        config: &Config,
        timing: Timing,
        store: Store,
        handle: tokio::runtime::Handle,
        diag: DiagnosticSink,
    ) -> Self {
        let socket = config.feed_socket.clone();
        let connect: crate::feed::Connect =
            Arc::new(move || std::os::unix::net::UnixStream::connect(&socket));
        Self::over_connectors(config, timing, store, handle, diag, connect)
    }

    /// The same, with every session's connection made by `connect`
    /// instead of the socket. For tests, which hand over one end of a
    /// pair to an in-process feed.
    pub fn over_connectors(
        config: &Config,
        timing: Timing,
        store: Store,
        handle: tokio::runtime::Handle,
        diag: DiagnosticSink,
        connect: crate::feed::Connect,
    ) -> Self {
        let entries = config
            .services
            .iter()
            .map(|(name, credential)| {
                let follower = Follower::connected(
                    name.clone(),
                    credential.clone(),
                    timing,
                    Arc::clone(&connect),
                );
                (name.clone(), Entry::new(follower))
            })
            .collect();
        Registry {
            entries,
            store,
            handle,
            diag,
        }
    }

    /// Starts every named service.
    pub fn start_all(&mut self) {
        let names: Vec<Name> = self.entries.keys().cloned().collect();
        for name in names {
            // Already running services are left alone.
            let _ = self.start(&name);
        }
    }

    /// Starts one named service. A service that is already running is left
    /// as it is.
    pub fn start(&mut self, name: &Name) -> Result<(), String> {
        let entry = self
            .entries
            .get_mut(name)
            .ok_or_else(|| format!("no service named {name}"))?;
        if entry.thread.is_some() {
            return Ok(());
        }
        entry.stop.store(false, Ordering::Relaxed);
        // `running` is set here, before the thread is spawned, so a start
        // answer reports it at once; the thread keeps it true until it
        // ends.
        entry
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .running = true;
        let follower = entry.follower.clone();
        let status = Arc::clone(&entry.status);
        let stop = Arc::clone(&entry.stop);
        let store = self.store.clone();
        let handle = self.handle.clone();
        let diag = Arc::clone(&self.diag);
        entry.thread = Some(
            std::thread::Builder::new()
                .spawn(move || supervise(follower, store, handle, stop, status, diag))
                .map_err(|e| format!("start {name}'s thread: {e}"))?,
        );
        Ok(())
    }

    /// Stops one named service and waits for its thread to end. A service
    /// that is not running is a no-op.
    pub fn stop(&mut self, name: &Name) -> Result<(), String> {
        let entry = self
            .entries
            .get_mut(name)
            .ok_or_else(|| format!("no service named {name}"))?;
        entry.stop.store(true, Ordering::Relaxed);
        if let Some(t) = entry.thread.take() {
            let _ = t.join();
        }
        let mut s = entry.status.lock().unwrap_or_else(PoisonError::into_inner);
        s.running = false;
        Ok(())
    }

    /// Stops every named service.
    pub fn stop_all(&mut self) {
        let names: Vec<Name> = self.entries.keys().cloned().collect();
        for name in names {
            let _ = self.stop(&name);
        }
    }

    /// One named service's status.
    pub fn status(&self, name: &Name) -> Result<Status, String> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| format!("no service named {name}"))?;
        Ok(entry
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }

    /// Every named service's status, by name.
    pub fn statuses(&self) -> Vec<(Name, Status)> {
        self.entries
            .iter()
            .map(|(name, e)| {
                (
                    name.clone(),
                    e.status
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone(),
                )
            })
            .collect()
    }
}

impl Clone for Follower {
    /// The thread must own its copy of the credential, and shares the
    /// connection maker.
    fn clone(&self) -> Self {
        Follower {
            name: self.name.clone(),
            credential: self.credential.clone(),
            timing: self.timing,
            connect: Arc::clone(&self.connect),
        }
    }
}

/// One named service's thread: run the feed session, and on failure report
/// it, wait, and run it again, until the stop flag is set.
fn supervise(
    follower: Follower,
    store: Store,
    handle: tokio::runtime::Handle,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
    diag: DiagnosticSink,
) {
    {
        let mut s = status.lock().unwrap_or_else(PoisonError::into_inner);
        s.running = true;
    }
    // The last failure already reported, so a persistent one is not
    // repeated on every retry.
    let mut reported: Option<String> = None;
    while !stop.load(Ordering::Relaxed) {
        match feed::run_session(&follower, &store, &handle, &stop, &status, &|_| {}) {
            Ok(_) => break,
            Err(e) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Health shows the failure as long as it stands.
                status
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .last_error = Some(format!("{}: {e}", e.code()));
                let detail = e.to_string();
                if reported.as_deref() != Some(detail.as_str()) {
                    diag(Diagnostic {
                        stage: "feed",
                        code: e.code(),
                        detail: format!("{} {}: {e}", e.code(), follower.name),
                    });
                    reported = Some(detail);
                }
                // Wait before trying again, in ticks, so a stop is answered
                // within one tick and not one retry delay.
                let deadline = std::time::Instant::now() + follower.timing.retry_delay;
                while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                    std::thread::sleep(follower.timing.recv_tick);
                }
            }
        }
    }
    let mut s = status.lock().unwrap_or_else(PoisonError::into_inner);
    s.running = false;
}
