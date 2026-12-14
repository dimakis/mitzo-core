//! The effects of this build: no session launcher yet (that is step I4,
//! with containment and the Claude Code adapter).
//!
//! The backend's start-up self-test does not pass, because there is
//! nothing to test: no containment is wired, so the kernel opens no
//! session, and every open is refused `self_test` (section 3.6, step 7).
//! That is the honest answer; the daemon never claims a containment it does
//! not have. Everything else works: callers authenticate, commands are
//! admitted or refused, and events are read and followed.

use mitzo_kernel::ids::{InstanceNo, ProviderName, SessionId};
use mitzo_kernel::op::ConnectionId;
use mitzo_kernel::ports::{
    Backend, BackendError, ContainOutcome, Delivery, Dest, OsRandom, Outbound, SelfTestReport,
    Transport,
};
use mitzo_kernel::record::LaunchParams;

use crate::daemon::Effects;

/// A backend that launches nothing and whose self-test does not pass.
#[derive(Debug, Default)]
pub struct NoLauncher;

const WHY: &str = "this build has no session launcher";

impl Backend for NoLauncher {
    fn kind(&self) -> &str {
        "none"
    }

    fn self_test(&mut self, _quarantined: &[String]) -> SelfTestReport {
        SelfTestReport {
            passed: false,
            unbound: Vec::new(),
        }
    }

    fn reserve(
        &mut self,
        _session: SessionId,
        _instance: InstanceNo,
        _quarantined: &[String],
    ) -> Result<LaunchParams, BackendError> {
        Err(BackendError(WHY.into()))
    }

    fn unreserve(&mut self, _params: &LaunchParams) {}

    fn launch(&mut self, _session: SessionId, _instance: InstanceNo, _params: &LaunchParams) {}

    fn stop(&mut self, _session: SessionId, _instance: InstanceNo) {}

    fn recover(
        &mut self,
        _session: SessionId,
        _instance: InstanceNo,
        _params: &LaunchParams,
    ) -> ContainOutcome {
        // Without containment, nothing can show a launch gone.
        ContainOutcome::MembershipUnknown(WHY.into())
    }

    fn cleanup(&mut self, _session: SessionId, _instance: InstanceNo) -> Result<(), BackendError> {
        Err(BackendError(WHY.into()))
    }

    fn release(&mut self, _params: &LaunchParams) {}

    fn kill_all(&mut self) {}
}

/// A transport with no harness or provider connections: nothing is ever
/// taken, so actions stay queued.
#[derive(Debug, Default)]
pub struct NoTransport;

impl Transport for NoTransport {
    fn try_send(&mut self, _session: SessionId, _dest: &Dest, _action: &Outbound) -> Delivery {
        Delivery::Full
    }

    fn drop_connection(&mut self, _provider: &ProviderName, _connection: ConnectionId) {}
}

/// The effects of this build.
pub fn effects() -> Effects {
    Effects {
        backend: Box::new(NoLauncher),
        transport: Box::new(NoTransport),
        random: Box::new(OsRandom::default()),
    }
}
