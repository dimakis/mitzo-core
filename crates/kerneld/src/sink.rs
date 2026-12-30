//! Where the harness driver's and the launcher's reports go: the kernel's
//! thread, once the daemon has made it.

use std::sync::OnceLock;

use mitzo_claude_driver::{KernelGone, KernelSink};
use mitzo_journal::FileStorage;
use mitzo_kernel::Kernel;
use mitzo_kernel::admission::Refusal;
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::ports::{Dest, HarnessEvent};

use crate::daemon::{Diagnostic, DiagnosticSink, Drive, KernelHandle};

/// Drives each report into the kernel, on the kernel's thread.
pub struct HarnessSink {
    kernel: OnceLock<KernelHandle>,
    pub(crate) diag: DiagnosticSink,
}

impl std::fmt::Debug for HarnessSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarnessSink")
            .field("kernel", &self.kernel)
            .finish_non_exhaustive()
    }
}

impl HarnessSink {
    /// A sink with no kernel yet: until [`bind`](Self::bind), what is
    /// reported is refused and diagnosed.
    pub fn new(diag: DiagnosticSink) -> Self {
        Self {
            kernel: OnceLock::new(),
            diag,
        }
    }

    /// Gives it the kernel's thread, once.
    pub fn bind(&self, kernel: KernelHandle) {
        if self.kernel.set(kernel).is_err() {
            (self.diag)(Diagnostic {
                stage: "session",
                code: "kernel_bound_twice",
                session: None,
                step: None,
                detail: String::new(),
            });
        }
    }

    pub(crate) fn diagnose(&self, code: &'static str, session: SessionId, detail: String) {
        (self.diag)(Diagnostic {
            stage: "session",
            code,
            session: Some(session.0.to_string()),
            step: None,
            detail,
        });
    }

    /// Runs `f` on the kernel's thread; a refusal is reported.
    pub(crate) fn drive(
        &self,
        session: SessionId,
        what: &'static str,
        f: impl FnOnce(&mut Kernel<FileStorage>, u64) -> Result<(), Refusal> + Send + 'static,
    ) -> Result<(), KernelGone> {
        let kernel = self.started(session, what)?;
        let diag = self.diag.clone();
        let drive: Drive = Box::new(move |k, now| {
            if let Err(r) = f(k, now) {
                diag(Diagnostic {
                    stage: "session",
                    code: "report_refused",
                    session: Some(session.0.to_string()),
                    step: None,
                    detail: format!("{what}: {r:?}"),
                });
            }
        });
        kernel.drive(drive).map_err(|_| self.gone(session, what))
    }

    /// Queues `f` to the kernel's thread and does not wait for it.
    pub(crate) fn post(
        &self,
        session: SessionId,
        what: &'static str,
        f: impl FnOnce(&mut Kernel<FileStorage>, u64) + Send + 'static,
    ) -> Result<(), KernelGone> {
        self.started(session, what)?
            .post(Box::new(f))
            .map_err(|_| self.gone(session, what))
    }

    fn started(&self, session: SessionId, what: &str) -> Result<&KernelHandle, KernelGone> {
        self.kernel.get().ok_or_else(|| {
            self.diagnose(
                "kernel_not_started",
                session,
                format!("{what} before the kernel started"),
            );
            KernelGone
        })
    }

    fn gone(&self, session: SessionId, what: &str) -> KernelGone {
        self.diagnose("kernel_gone", session, format!("{what} not reported"));
        KernelGone
    }
}

impl KernelSink for HarnessSink {
    fn harness(
        &self,
        session: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
    ) -> Result<(), KernelGone> {
        self.drive(session, "harness event", move |k, now| {
            k.harness(session, instance, event, now)
        })
    }

    fn transport_ready(&self, session: SessionId) -> Result<(), KernelGone> {
        self.drive(session, "transport ready", move |k, now| {
            // What is due goes first: nothing queued under a grant or
            // before a deadline that has passed leaves.
            k.tick(now)?;
            k.transport_ready(session, &Dest::Harness)
        })
    }

    fn diagnostic(&self, d: mitzo_claude_driver::Diagnostic) {
        (self.diag)(Diagnostic {
            stage: d.stage,
            code: d.code,
            session: d.session.map(|s| s.0.to_string()),
            step: None,
            detail: match d.instance {
                Some(i) => format!("instance {i}: {}", d.detail),
                None => d.detail,
            },
        });
    }
}
