//! # mitzo-claude-driver: harness sessions, driven for the kernel
//!
//! The kernel speaks to a session's harness instance in its own terms: it
//! sends [`HarnessAction`]s through its [`Transport`] port and takes
//! [`HarnessEvent`]s through `Kernel::harness`. This crate connects those to
//! one running harness process, through the seam the admission suites
//! admit, so the code that runs a session is the code that was admitted.
//!
//! The driver is shared between harnesses (harness design section 3.4: a
//! driver is never copied between them). Only the seam it opens differs:
//! [`DriverConfig::new`] opens Claude Code's
//! ([`mitzo_admission::claude::ClaudeSeam`]); [`DriverConfig::with_launcher`]
//! opens the one a [`HarnessLauncher`] admits, Codex's included. It writes
//! the kernel's inputs already rendered, through
//! [`HarnessAdapter::prompt_rendered`] and
//! [`HarnessAdapter::steer_rendered`]. The crate keeps its first name for
//! now.
//!
//! The driver decides nothing. It writes what the kernel sends, reports
//! what the harness says, and names every failure.
//!
//! ## Threads
//!
//! The kernel calls its transport on its own thread and must never block,
//! and a report goes back into the kernel, so the two never share a thread:
//!
//! - [`Driver::attach`] starts one worker thread for one instance, which
//!   owns its seam. It sends `initialize`, then alternates between writing
//!   the actions queued for it and reading the harness's events, which it
//!   reports through the [`KernelSink`].
//! - [`DriverTransport::try_send`], on the kernel's thread, only offers an
//!   action to the instance's bounded queue. A full queue answers
//!   [`Delivery::Full`]; the worker calls [`KernelSink::transport_ready`]
//!   once it has drained it.
//!
//! ## The handshake (rows S2 and S3)
//!
//! Until the seam reports `initialize` answered, the instance is opening:
//! the kernel ignores an opening instance's ordinary events, so anything
//! else the harness says first, its exit included, is reported once as
//! [`HarnessEvent::HandshakeFailed`], and the worker ends: nothing more is
//! reported for that instance, and the kernel's later actions for it are
//! answered [`Delivery::Full`], so they stay queued in the kernel until it
//! takes them back at the stop. Nothing is written before the handshake
//! completes, and the kernel is not told there is room: actions wait in the
//! queue. Once it completes, the worker drains the queue and then tells the
//! kernel the transport is ready, so anything it held back is handed over.
//!
//! ## Actions the harness could not take
//!
//! | The seam answers | The driver reports |
//! |---|---|
//! | A steer: no turn is running (the turn ended first, so the steer was never written) | [`HarnessEvent::InputRefused`]: positive evidence it will not run (row T9b) |
//! | An interrupt: no turn is running | Nothing: the turn's own result says how it ended; a diagnostic |
//! | An answer or in-band result: the call is unknown or withdrawn | Nothing: the withdrawal is reported from the harness's own message; a diagnostic |
//! | The input is closed, or a write failed or did not finish | [`HarnessEvent::Exited`]: the channel failed (row 22). The worker ends. |
//! | Anything else (the seam's state contradicts the kernel's) | [`HarnessEvent::Invalid`] (section 3.7) |
//!
//! ## Ending
//!
//! The driver never ends a process: the backend's stop does, by
//! containment. A worker ends when the instance's output closes (reported
//! [`HarnessEvent::Exited`]), when it is [detached](Driver::detach) or
//! replaced by a later instance of its session, or when the kernel has
//! gone. Ending the worker closes the program's standard input.

mod map;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use mitzo_admission::claude::ClaudeSeam;
use mitzo_harness::{
    Containment, HarnessAdapter, HarnessLauncher, LaunchPlan, Limits, Process, ProcessExit,
    SendError, Stopped,
};
use mitzo_kernel::ids::{InstanceNo, ProviderName, SessionId};
use mitzo_kernel::op::ConnectionId;
use mitzo_kernel::ports::{Delivery, Dest, HarnessAction, HarnessEvent, Outbound, Transport};

use crate::map::Step;

/// The kernel's thread has ended: nothing more can be reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelGone;

/// A driver diagnostic: stage, stable code and the instance it is about.
/// Never content and never a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The failing stage.
    pub stage: &'static str,
    /// A stable code.
    pub code: &'static str,
    /// The session, if the diagnostic is about one.
    pub session: Option<SessionId>,
    /// The instance, if the diagnostic is about one.
    pub instance: Option<InstanceNo>,
    /// What happened.
    pub detail: String,
}

/// Where the driver's reports go. Every call except
/// [`KernelSink::diagnostic`] is made from a driver worker thread, never
/// from inside a [`Transport`] call, so it may wait for the kernel.
pub trait KernelSink: Send + Sync {
    /// An adapter event from `instance` of `session`
    /// (`Kernel::harness`). Returns once the kernel has taken it.
    fn harness(
        &self,
        session: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
    ) -> Result<(), KernelGone>;

    /// The session's harness queue has room again
    /// (`Kernel::transport_ready` for [`Dest::Harness`]).
    fn transport_ready(&self, session: SessionId) -> Result<(), KernelGone>;

    /// Something the operator should see. May be called on any thread, the
    /// kernel's included, so it must never call into the kernel.
    fn diagnostic(&self, d: Diagnostic);
}

/// Opens the seam over one launched instance: the admitted adapter of the
/// session's harness ([`HarnessLauncher::open`]).
pub type Opener = Arc<
    dyn Fn(&LaunchPlan, mitzo_harness::Transport, Limits) -> Box<dyn HarnessAdapter> + Send + Sync,
>;

/// How the driver runs.
#[derive(Clone)]
pub struct DriverConfig {
    /// The launch plan the instances run under. The seam answers the
    /// in-band server's handshake from its in-band tools.
    pub plan: LaunchPlan,
    /// Opens each instance's seam.
    pub open: Opener,
    /// Bounds on each instance's seam.
    pub limits: Limits,
    /// Actions queued for one instance before [`Delivery::Full`].
    pub queue: usize,
    /// The longest an action waits while the worker reads events.
    pub poll: Duration,
}

impl std::fmt::Debug for DriverConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverConfig")
            .field("plan", &self.plan)
            .field("limits", &self.limits)
            .field("queue", &self.queue)
            .field("poll", &self.poll)
            .finish_non_exhaustive()
    }
}

impl DriverConfig {
    /// `plan` run by Claude Code's admitted seam
    /// ([`mitzo_admission::claude::ClaudeSeam`]), with the seam's default
    /// limits, a queue of 64 and a 10 ms poll.
    pub fn new(plan: LaunchPlan) -> Self {
        Self::with_opener(
            plan,
            Arc::new(|plan, transport, limits| {
                Box::new(ClaudeSeam::open(plan, transport, limits)) as Box<dyn HarnessAdapter>
            }),
        )
    }

    /// `plan` run by `launcher`'s seam ([`HarnessLauncher::open`]), with the
    /// same defaults. The launcher made `plan`.
    pub fn with_launcher(
        plan: LaunchPlan,
        launcher: Arc<dyn HarnessLauncher + Send + Sync>,
    ) -> Self {
        Self::with_opener(
            plan,
            Arc::new(move |plan, transport, limits| launcher.open(plan, transport, limits)),
        )
    }

    /// `plan` run by the seam `open` makes, with the same defaults.
    pub fn with_opener(plan: LaunchPlan, open: Opener) -> Self {
        Self {
            plan,
            open,
            limits: Limits::default(),
            queue: 64,
            poll: Duration::from_millis(10),
        }
    }
}

/// A launched program's standard input and output, and its process ID.
pub struct InstanceIo {
    /// The program's standard input.
    pub stdin: Box<dyn Write + Send>,
    /// The program's standard output. The worker reads it until it closes.
    pub stdout: Box<dyn Read + Send>,
    /// The program's process ID, if known.
    pub pid: Option<i32>,
}

impl std::fmt::Debug for InstanceIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstanceIo")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// One instance's place in the driver.
#[derive(Debug)]
struct Slot {
    instance: InstanceNo,
    tx: SyncSender<HarnessAction>,
    /// A [`Delivery::Full`] was answered: tell the kernel when there is room.
    full: Arc<AtomicBool>,
}

struct Inner {
    cfg: DriverConfig,
    sink: Arc<dyn KernelSink>,
    slots: Mutex<HashMap<SessionId, Slot>>,
}

impl Inner {
    fn slots(&self) -> MutexGuard<'_, HashMap<SessionId, Slot>> {
        // A worker that panicked holding the lock left the map consistent:
        // every change to it is a single insert or remove.
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn diagnose(
        &self,
        stage: &'static str,
        code: &'static str,
        session: SessionId,
        instance: Option<InstanceNo>,
        detail: String,
    ) {
        self.sink.diagnostic(Diagnostic {
            stage,
            code,
            session: Some(session),
            instance,
            detail,
        });
    }

    /// Forget `instance` of `session`, if it is still the current one.
    fn forget(&self, session: SessionId, instance: InstanceNo) {
        let mut slots = self.slots();
        if slots.get(&session).is_some_and(|s| s.instance == instance) {
            slots.remove(&session);
        }
    }
}

/// The Claude Code driver: one worker per running instance.
#[derive(Clone)]
pub struct Driver {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver")
            .field("instances", &self.instances())
            .finish_non_exhaustive()
    }
}

impl Driver {
    /// A driver reporting to `sink`.
    pub fn new(cfg: DriverConfig, sink: Arc<dyn KernelSink>) -> Self {
        Self {
            inner: Arc::new(Inner {
                cfg,
                sink,
                slots: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The transport port to give the kernel.
    pub fn transport(&self) -> DriverTransport {
        DriverTransport {
            inner: Arc::clone(&self.inner),
        }
    }

    /// Instances with a worker.
    pub fn instances(&self) -> usize {
        self.inner.slots().len()
    }

    /// Drive `instance` of `session` over `io`: start its worker, which
    /// sends `initialize` and reports the handshake (row S2). It replaces
    /// any earlier instance of the session, whose worker ends. If the worker
    /// cannot start, the handshake is reported failed from this thread, so
    /// call it where a report may wait for the kernel (the launcher's
    /// `launched`, for one).
    pub fn attach(&self, session: SessionId, instance: InstanceNo, io: InstanceIo) {
        let inner = &self.inner;
        let (tx, rx) = mpsc::sync_channel(inner.cfg.queue.max(1));
        let full = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            inner: Arc::clone(inner),
            session,
            instance,
            rx,
            full: Arc::clone(&full),
        };
        let replaced = inner.slots().insert(session, Slot { instance, tx, full });
        if let Some(old) = replaced {
            inner.diagnose(
                "attach",
                "instance_replaced",
                session,
                Some(old.instance),
                format!("replaced by instance {instance}"),
            );
        }
        let spawned = std::thread::Builder::new()
            .name(format!("claude-driver-{session}-{instance}"))
            .spawn(move || worker.run(io));
        if let Err(e) = spawned {
            inner.forget(session, instance);
            inner.diagnose(
                "attach",
                "worker_not_started",
                session,
                Some(instance),
                e.to_string(),
            );
            // The io went with the closure and is dropped: the program's
            // input closes. The backend's stop ends it.
            let failed = HarnessEvent::HandshakeFailed {
                detail: format!("the driver could not start: {e}"),
            };
            if inner.sink.harness(session, instance, failed).is_err() {
                inner.diagnose(
                    "attach",
                    "kernel_gone",
                    session,
                    Some(instance),
                    "the handshake failure was not reported".into(),
                );
            }
        }
    }

    /// Stop driving `instance` of `session`, if it is the current one (the
    /// backend reported it contained, say). Its worker ends and closes the
    /// program's input; nothing more is reported for it.
    pub fn detach(&self, session: SessionId, instance: InstanceNo) {
        self.inner.forget(session, instance);
    }
}

/// The kernel's [`Transport`]: hands harness actions to the session's
/// worker. Never blocks.
pub struct DriverTransport {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for DriverTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverTransport").finish_non_exhaustive()
    }
}

impl Transport for DriverTransport {
    fn try_send(&mut self, session: SessionId, dest: &Dest, action: &Outbound) -> Delivery {
        match (dest, action) {
            (Dest::Harness, Outbound::Harness(a)) => {
                let slots = self.inner.slots();
                let Some(slot) = slots.get(&session) else {
                    // No instance runs yet: it stays queued, and the next
                    // instance's handshake says when to try again.
                    return Delivery::Full;
                };
                match slot.tx.try_send(a.clone()) {
                    Ok(()) => Delivery::Sent,
                    Err(TrySendError::Full(_)) => {
                        slot.full.store(true, Ordering::SeqCst);
                        Delivery::Full
                    }
                    // The worker is ending; it reports why.
                    Err(TrySendError::Disconnected(_)) => Delivery::Full,
                }
            }
            // The driver has no provider connections: the daemon carries a
            // provider's actions itself. Any that reach here stay queued.
            (Dest::Provider(_), _) => Delivery::Full,
            (Dest::Harness, Outbound::Provider(_)) => {
                self.inner.diagnose(
                    "transport",
                    "provider_action_for_harness",
                    session,
                    None,
                    "a provider action addressed to the harness was not taken".into(),
                );
                Delivery::Full
            }
        }
    }

    fn drop_connection(&mut self, _provider: &ProviderName, _connection: ConnectionId) {}
}

/// The launched program behind the seam's pipes. Containment owns and reaps
/// it; the driver only reads its output until it closes.
#[derive(Debug)]
struct Launched {
    pid: Option<i32>,
}

impl Process for Launched {
    fn pid(&self) -> Option<i32> {
        self.pid
    }

    /// Never reported here: the exit shows as the output closing. Waits
    /// out the limit, so a reader that polls does not spin.
    fn exit(&mut self, limit: Duration) -> Option<ProcessExit> {
        std::thread::sleep(limit.min(Duration::from_millis(20)));
        None
    }

    fn stop(self: Box<Self>) -> Stopped {
        Stopped {
            exit: None,
            was_running: true,
            containment: Containment::Unavailable {
                reason: "the driver does not end a program: the backend's stop does".into(),
            },
        }
    }
}

/// Why a worker ends.
enum End {
    /// Detached, or replaced by a later instance.
    Detached,
    /// The instance exited or its channel failed, and that was reported.
    Exited,
    /// The kernel's thread has ended.
    KernelGone,
    /// The handshake failed, and that was reported (row S3).
    HandshakeFailed,
}

/// The handshake's progress.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handshake {
    Pending,
    Done,
}

struct Worker {
    inner: Arc<Inner>,
    session: SessionId,
    instance: InstanceNo,
    rx: Receiver<HarnessAction>,
    full: Arc<AtomicBool>,
}

impl Worker {
    fn run(self, io: InstanceIo) {
        let cfg = &self.inner.cfg;
        let transport = mitzo_harness::Transport {
            input: io.stdin,
            output: io.stdout,
            process: Box::new(Launched { pid: io.pid }),
        };
        let mut seam = (cfg.open)(&cfg.plan, transport, cfg.limits);
        let mut handshake = Handshake::Pending;
        let end = loop {
            match handshake {
                // Nothing is written before the handshake: the kernel's
                // actions wait in the queue, and the kernel is told there
                // is room only once the handshake completes.
                Handshake::Pending => {
                    if !self.current() {
                        break End::Detached;
                    }
                }
                Handshake::Done => {
                    if let Some(end) = self.write_actions(seam.as_mut()) {
                        break end;
                    }
                    // The queue has just been drained: if the kernel was
                    // answered full, there is room now.
                    if self.full.swap(false, Ordering::SeqCst)
                        && self.inner.sink.transport_ready(self.session).is_err()
                    {
                        break End::KernelGone;
                    }
                }
            }
            let Some(e) = seam.next_event(cfg.poll) else {
                continue;
            };
            if let Some(end) = self.report(e, &mut handshake) {
                break end;
            }
        };
        self.forget_own();
        let (code, detail) = match end {
            End::Detached => ("detached", "the worker ended: detached or replaced"),
            End::Exited => ("ended", "the worker ended: the instance's channel closed"),
            End::KernelGone => ("kernel_gone", "the worker ended: the kernel has gone"),
            End::HandshakeFailed => (
                "handshake_failed",
                "the worker ended: the handshake failed; the kernel's actions stay queued",
            ),
        };
        self.inner.diagnose(
            "worker",
            code,
            self.session,
            Some(self.instance),
            detail.into(),
        );
        // Dropping the seam closes the program's input; the backend's stop
        // ends the program.
        drop(seam);
    }

    /// Whether this worker's instance is still the session's current one.
    fn current(&self) -> bool {
        self.inner
            .slots()
            .get(&self.session)
            .is_some_and(|s| Arc::ptr_eq(&s.full, &self.full))
    }

    /// Forget this worker's slot, and never a later one of its session
    /// (even one attached under the same instance number).
    fn forget_own(&self) {
        let mut slots = self.inner.slots();
        if slots
            .get(&self.session)
            .is_some_and(|s| Arc::ptr_eq(&s.full, &self.full))
        {
            slots.remove(&self.session);
        }
    }

    /// Write every queued action. `Some` when the worker must end.
    fn write_actions(&self, seam: &mut dyn HarnessAdapter) -> Option<End> {
        loop {
            let action = match self.rx.try_recv() {
                Ok(a) => a,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(End::Detached),
            };
            // The receiver still yields what was buffered after its sender
            // was dropped: a detached or replaced instance is written and
            // reports nothing more.
            if !self.current() {
                return Some(End::Detached);
            }
            let reply = self.write(seam, action);
            if let Some(event) = reply {
                let exited = event == HarnessEvent::Exited;
                if self.emit(event).is_err() {
                    return Some(End::KernelGone);
                }
                if exited {
                    return Some(End::Exited);
                }
            }
        }
    }

    /// Write one action. Returns what the kernel must be told if the seam
    /// could not take it.
    fn write(&self, seam: &mut dyn HarnessAdapter, action: HarnessAction) -> Option<HarnessEvent> {
        let what = action_kind(&action);
        let step = match map::step(action) {
            Ok(s) => s,
            Err(detail) => return Some(HarnessEvent::Invalid { detail }),
        };
        let (refusable, result) = match step {
            Step::Prompt { input, frames } => (None, seam.prompt_rendered(input, frames)),
            Step::Steer { input, frames } => {
                let turn = map::turn_id(&input);
                (turn, seam.steer_rendered(input, frames))
            }
            Step::Command(c) => (None, seam.send(c)),
        };
        let e = result.err()?;
        match (&e, what) {
            // Row T9b: never written, so it will never run.
            (SendError::NoTurnRunning, "steer") => {
                refusable.map(|input| HarnessEvent::InputRefused { input })
            }
            (SendError::NoTurnRunning, "interrupt")
            | (
                SendError::UnknownCall(_) | SendError::Withdrawn(_) | SendError::InBandCancelled(_),
                "answer" | "in_band",
            ) => {
                self.inner.diagnose(
                    "write",
                    "not_taken",
                    self.session,
                    Some(self.instance),
                    format!("{what}: {e}"),
                );
                None
            }
            // Row 22: the channel failed, and whether the write reached the
            // harness is unknown. The action counts as sent.
            (SendError::Closed | SendError::Uncertain(_), _) => {
                self.inner.diagnose(
                    "write",
                    "channel_failed",
                    self.session,
                    Some(self.instance),
                    format!("{what}: {e}"),
                );
                Some(HarnessEvent::Exited)
            }
            _ => Some(HarnessEvent::Invalid {
                detail: format!("{what} not written: {e}"),
            }),
        }
    }

    /// Report one neutral event. `Some` when the worker must end.
    fn report(&self, e: mitzo_harness::Event, handshake: &mut Handshake) -> Option<End> {
        // A detached or replaced instance reports nothing more, even what
        // it said before the worker noticed.
        if !self.current() {
            return Some(End::Detached);
        }
        let exited = e == mitzo_harness::Event::Exited;
        if *handshake == Handshake::Pending {
            if e == mitzo_harness::Event::Ready {
                *handshake = Handshake::Done;
                if self.emit(HarnessEvent::Ready).is_err() {
                    return Some(End::KernelGone);
                }
                // Anything held back can go now: the next pass drains the
                // queue, then tells the kernel there is room.
                self.full.store(true, Ordering::SeqCst);
                return None;
            }
            let detail = match e {
                mitzo_harness::Event::Invalid { detail } => detail,
                mitzo_harness::Event::Exited => {
                    "the harness exited before its handshake completed".into()
                }
                other => format!(
                    "the harness spoke before its handshake completed: {}",
                    event_kind(&other)
                ),
            };
            if self.emit(HarnessEvent::HandshakeFailed { detail }).is_err() {
                return Some(End::KernelGone);
            }
            return Some(End::HandshakeFailed);
        }
        let event = map::event(e, &self.inner.cfg.plan)
            .unwrap_or_else(|detail| HarnessEvent::Invalid { detail });
        if self.emit(event).is_err() {
            return Some(End::KernelGone);
        }
        exited.then_some(End::Exited)
    }

    fn emit(&self, event: HarnessEvent) -> Result<(), KernelGone> {
        self.inner.sink.harness(self.session, self.instance, event)
    }
}

/// An action's kind, for diagnostics: never its content.
fn action_kind(a: &HarnessAction) -> &'static str {
    match a {
        HarnessAction::Answer { .. } => "answer",
        HarnessAction::InBandResult { .. }
        | HarnessAction::InBandUnknown { .. }
        | HarnessAction::InBandNotRun { .. } => "in_band",
        HarnessAction::Prompt { .. } => "prompt",
        HarnessAction::Steer { .. } => "steer",
        HarnessAction::Interrupt { .. } => "interrupt",
    }
}

/// An event's kind, for diagnostics: never its content.
fn event_kind(e: &mitzo_harness::Event) -> &'static str {
    use mitzo_harness::Event as E;
    match e {
        E::Ready => "ready",
        E::Gate { .. } => "gate",
        E::InBand { .. } => "in_band",
        E::ToolResult { .. } => "tool_result",
        E::Withdraw { .. } => "withdraw",
        E::InBandCancelled { .. } => "in_band_cancelled",
        E::Input { .. } => "input",
        E::TurnAnnounced => "turn_announced",
        E::TurnResult { .. } => "turn_result",
        E::InterruptLeftQueued { .. } => "interrupt_left_queued",
        E::Content { .. } => "content",
        E::Exited => "exited",
        E::Invalid { .. } => "invalid",
    }
}
