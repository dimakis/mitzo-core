//! The Mitzo kernel, version 1.
//!
//! One owner, one ordered durable log, one gate and honest recovery. The
//! kernel is built **table-first** from the version 1 transition table
//! (sections 2 and 3 of the kernel design note, revision 19): every rule cites
//! its row (`row 29`, `row S4`, `step R1`, `row B1`) in a comment, and the
//! tests reproduce the note's named histories.
//!
//! # Shape
//!
//! The kernel is a deterministic state machine. It reads no clock and spawns
//! nothing: every input is a method call that carries the time, and every
//! effect leaves through a [port](ports) after the step that authorises it is
//! durable.
//!
//! - [`log`]: the one write path. A **step** (all records a row writes
//!   together) is one journal envelope, so a tear removes the whole step.
//! - [`state`]: a pure projection of the log. Running and recovery apply the
//!   same records through the same function.
//! - [`reserve`]: section 3.10's formula, kept as a ledger of allowances that
//!   is rebuilt from the log.
//! - [`admission`]: section 3.6's wire types and closed refusal list.
//! - [`Kernel`]: start-up (steps R0, R1 and R5a), the admission pipeline and
//!   the session rows that need no turn.
//!
//! # What this slice does not do yet
//!
//! The send gate and operation rows (1 to 30, R2 to R4), the policy table
//! (section 3.11) and recovery hold (section 5), turns and steers (T rows),
//! and the budget rows (B1 to B4) follow in later slices. Row S10 and the
//! `fresh` start kind are reserved by the note and are not built.

pub mod admission;
pub mod fake;
pub mod ids;
mod kernel;
pub mod log;
pub mod ports;
pub mod record;
pub mod reserve;
pub mod state;

pub use admission::{Answer, Caller, Command, CommandEnvelope, Refusal};
pub use kernel::{Config, Diagnostic, Kernel, LIST_BOUND, REASON_BOUND, StartError, StartReport};
pub use record::{Record, Scope, Step};
