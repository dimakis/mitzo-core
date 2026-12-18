//! The owner's local admin commands that act on the kernel itself.
//!
//! `store rotate` (the seat's decision for version 1): rotating the log to a
//! new generation (kernel note section 3.10) is a command the owner runs at
//! the machine, never one on the client wire. It needs every session closed
//! or abandoned, and it is rare. It runs with the daemon stopped: it takes
//! the data directory's lock, starts the kernel (a kernel start, as after a
//! crash), admits the kernel's own `store.rotate` as the owner, and exits.
//! If the daemon is running, the lock is held and nothing is done.

use std::path::Path;

use mitzo_journal::{FailStop, FileStorage};
use mitzo_kernel::admission::{Answer, Caller, Command, CommandEnvelope, Refusal};
use mitzo_kernel::ids::CommandId;
use mitzo_kernel::log::{DataDirLock, LockError};
use mitzo_kernel::ports::NullObserver;
use mitzo_kernel::{Config, Kernel, Ports, StartError};

use crate::daemon::{EffectsFactory, JOURNAL, KernelHandle};

/// Why a rotation was not done.
#[derive(Debug)]
pub enum RotateError {
    /// The daemon (or another kernel) holds the data directory. Stop it
    /// first.
    Running,
    /// The lock could not be taken.
    Lock(std::io::Error),
    /// The kernel's start admitted nothing.
    Start(StartError),
    /// The kernel refused the rotation; the code says why (for example
    /// `busy` while a session is not closed or abandoned).
    Refused(Refusal),
}

impl std::fmt::Display for RotateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => {
                f.write_str("the kernel is running on this data directory; stop the daemon first")
            }
            Self::Lock(e) => write!(f, "data directory lock: {e}"),
            Self::Start(e) => write!(f, "kernel start: {e}"),
            Self::Refused(r) => write!(
                f,
                "the kernel refused the rotation: {}",
                serde_json::to_value(r)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| format!("{r:?}"))
            ),
        }
    }
}

impl std::error::Error for RotateError {}

/// What a rotation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotated {
    /// The log moved to this generation.
    To(u64),
    /// Nothing to do.
    NoEffect,
}

/// Rotates the log in `data_dir` to a new generation, with the daemon
/// stopped. `now` is the clock, in milliseconds since the Unix epoch.
///
/// Rotation creates no approvals, so the per-tool approval expiry does not
/// apply here: it is cleared before the kernel starts, because the
/// start-time check (section 3.8) compares it against admitted manifests
/// and a rotation admits none (the launcher's manifest joins the
/// configuration only in `serve`).
pub fn rotate(
    data_dir: &Path,
    mut cfg: Config,
    effects: EffectsFactory,
    latch: FailStop,
    now: u64,
) -> Result<Rotated, RotateError> {
    let lock = DataDirLock::acquire(data_dir).map_err(|e| match e {
        LockError::Held => RotateError::Running,
        LockError::Io(e) => RotateError::Lock(e),
    })?;
    let effects = effects(KernelHandle::detached());
    cfg.approval_expiry_by_tool.clear();
    let owner = cfg.owner.clone();
    let (mut kernel, _report) = Kernel::start(
        FileStorage::new(data_dir.join(JOURNAL)),
        lock,
        latch,
        cfg,
        Ports {
            backend: effects.backend,
            observer: Box::new(NullObserver),
            transport: effects.transport,
            random: effects.random,
            custodian: effects.custodian,
        },
        now,
    )
    .map_err(RotateError::Start)?;
    let envelope = CommandEnvelope {
        // Unique in the installation's scope: the owner's IDs are never
        // forgotten, and one rotation per millisecond is plenty.
        id: CommandId::new(format!("admin-rotate-{now}")),
        owner,
        generation: kernel.generation(),
        command: Command::Rotate {},
    };
    let raw = serde_json::to_vec(&envelope)
        .unwrap_or_else(|e| unreachable!("a command envelope encodes: {e}"));
    match kernel.command(&Caller::Owner, &raw, now) {
        Ok(Answer::Admitted(_) | Answer::Duplicate(_)) => Ok(Rotated::To(kernel.generation().0)),
        Ok(Answer::NoEffect) => Ok(Rotated::NoEffect),
        Err(r) => Err(RotateError::Refused(r)),
    }
}
