//! The kernel's ports: the traits other components plug into.
//!
//! The kernel is a deterministic state machine. It never spawns, sleeps or
//! reads a clock: every input arrives as a method call that carries the time,
//! and every effect leaves through one of these traits after the step that
//! authorises it is durable.
//!
//! | Port | Who implements it | Rows |
//! |---|---|---|
//! | [`Backend`] | the macOS backend (containment and relay launch); [`fake`](crate::fake) in tests | S1 to S11, R1 |
//! | [`StepObserver`] | the event interface (section 3.12) | every durable step |
//!
//! The harness adapter, provider and relay ports follow with the rows that
//! use them.

use crate::ids::{InstanceNo, Position, SessionId};
use crate::record::{LaunchParams, Step};

/// The start-up self-test's result (step R1).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelfTestReport {
    /// Whether it passed. If not, no local session starts.
    pub passed: bool,
    /// Quarantined reservations that another program had taken, so they
    /// could not be bound again (section 3.5). Never allocated.
    pub unbound: Vec<String>,
}

/// What containment found (rows S5 and S6, step R1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainOutcome {
    /// A clean scan: no process of the launch is left.
    Quiesced,
    /// The backend's restart evidence shows a restart since the launch (row
    /// S10). Reserved: not to be used until the boot identity is checked.
    Rebooted,
    /// Containment could not show quiescence.
    Unavailable(String),
}

/// A backend failure that refuses an admission, with the backend's reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError(pub String);

/// What runs and contains a session's processes (section 2, "Backend").
///
/// Calls are made only after the step that authorises them is durable,
/// except [`reserve`](Backend::reserve), which is a guard of rows S1 and S8
/// and is released if the step is not written.
pub trait Backend {
    /// The backend's name, recorded in `session.opening`.
    fn kind(&self) -> &str;

    /// Step R1: the start-up self-test. Also binds every quarantined
    /// reservation again, before any session opens.
    fn self_test(&mut self, quarantined: &[String]) -> SelfTestReport;

    /// Rows S1 and S8, guard: make the reservation (on macOS: bind a relay
    /// port outside the quarantine) and render the launch parameters.
    fn reserve(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        quarantined: &[String],
    ) -> Result<LaunchParams, BackendError>;

    /// Give back a reservation whose step was not written.
    fn unreserve(&mut self, params: &LaunchParams);

    /// Rows S1 and S8, after `session.opening` is durable: start the relay
    /// and run the gated launch. The backend answers later through
    /// [`Kernel::launch_ready`](crate::Kernel::launch_ready) or
    /// [`Kernel::launch_failed`](crate::Kernel::launch_failed).
    fn launch(&mut self, session: SessionId, instance: InstanceNo, params: &LaunchParams);

    /// Rows S3, S4 and S7, after `session.stopping` is durable: stop the
    /// relay answering, then end the session by containment. The backend
    /// answers later through
    /// [`Kernel::containment_returned`](crate::Kernel::containment_returned).
    fn stop(&mut self, session: SessionId, instance: InstanceNo);

    /// Step R1: end a launch recorded under an earlier epoch and report
    /// whether it is gone. Blocking: nothing is admitted until recovery is
    /// done.
    fn recover(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
    ) -> ContainOutcome;

    /// Row S5: the clean-up (on macOS: remove the markers).
    fn cleanup(&mut self, session: SessionId, instance: InstanceNo) -> Result<(), BackendError>;

    /// Row S5: release the reservation (on macOS: the relay's port).
    fn release(&mut self, params: &LaunchParams);

    /// Section 3.10, fail-stop point 4: end every session's processes by
    /// containment and shut every relay, writing nothing.
    fn kill_all(&mut self);
}

/// Told of every durable step, after its flush receipt, in log order.
///
/// The event interface implements this. It must not block and must not call
/// back into the kernel.
pub trait StepObserver {
    /// `step` is durable at `position`. The `index` of an event within it is
    /// its index in `step.records`.
    fn durable(&mut self, position: Position, step: &Step);

    /// Section 3.10, fail-stop point 5: tell connected clients that every
    /// session is unavailable with reason `storage`, from memory.
    fn storage_failed(&mut self, sessions: &[SessionId]);
}

/// An observer that drops everything.
#[derive(Debug, Default)]
pub struct NullObserver;

impl StepObserver for NullObserver {
    fn durable(&mut self, _: Position, _: &Step) {}
    fn storage_failed(&mut self, _: &[SessionId]) {}
}
