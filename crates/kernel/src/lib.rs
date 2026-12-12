//! The Mitzo kernel, version 1.
//!
//! One owner, one ordered durable log, one gate and honest recovery. The
//! kernel is built **table-first** from the version 1 transition table
//! (sections 2 and 3 of the kernel design note, revision 20, which governs;
//! rules outside the numbered rows are cited by their section 3.13
//! identifiers, such as `CLOCK-first` or `START-kind`): every rule cites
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
//! - [`op`]: operations and turns, their states and closed reason lists
//!   (sections 3.1 and 3.5).
//! - [`gate`]: a session's send gate, one queue per destination, where
//!   handing over and taking back are one choice (section 3.9, row 29).
//! - [`Kernel`]: start-up (steps R0 to R5a), the admission pipeline, the
//!   session rows, the operation rows 1 to 30 and the turn rows T1 to T8.
//!
//! # What is not built yet
//!
//! The version 1 policy table (section 3.11) and the recovery hold (section
//! 5, row 3a) sit behind the [`Policy`](ports::Policy) port and a hook that
//! reports no hold; steers (rows T9 to T10a, T9b), a submit that reopens a
//! quiesced session (row S8, which consumes the pending launch
//! configuration this crate already records), a provider's open for an
//! approved operation (`opened_for`, rules `OPEN-*`), the content limit,
//! the budget rows (B1 to B5's relay half) and the client-event mapping
//! follow in later slices. Row S10 is reserved by the note and is not built.

pub mod admission;
pub mod fake;
pub mod gate;
pub mod ids;
mod kernel;
pub mod log;
pub mod op;
pub mod ports;
pub mod record;
pub mod reserve;
pub mod state;

pub use admission::{Answer, Caller, Command, CommandEnvelope, Refusal};
pub use kernel::{
    ANSWERED_BOUND, Config, DIAGNOSTICS_BOUND, Diagnostic, Kernel, Ports, REASON_BOUND, StartError,
    StartReport,
};
pub use record::{Record, Scope, Step};
