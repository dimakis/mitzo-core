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
//! - [`policy`]: section 3.11's table and the manifest's tool table it reads,
//!   with named-tool overrides.
//! - [`Kernel`]: start-up (steps R0 to R5a), the admission pipeline, the
//!   session rows, the operation rows 1 to 30, the turn rows T1 to T10a,
//!   section 5's recovery hold (row 3a), opening a session from inside
//!   another (section 3.5, rules `OPEN-*`), the budget rows B1 to B5 over
//!   the relay's control channel, log rotation with its closed carried
//!   list (section 3.10, rules `ROT-*`), and the record of a write that a
//!   session's relay holds (section 4.7.1, rows W1 and W1a).
//! - [`network`]: a session's network grant, and the reduction of write to
//!   read where no check record counts (section 4.7.2, rule `GRANT-ruleset`).
//! - [`serve`]: what a configured name may do in a session (revision 21,
//!   rule `SERVE`): read, deliver and restart, and where each comes from.
//!
//! # What is not built yet
//!
//! What becomes of a held write (rows W2 to W7), the client-event mapping, and
//! playback of an earlier log generation
//! after a rotation (section 3.10), follow in later slices. Row S10 is
//! reserved by the note and is not built, so an abandoned session's markers
//! carried by a rotation stay owed until it is.

pub mod admission;
pub mod budget;
pub mod fake;
pub mod gate;
pub mod ids;
mod kernel;
pub mod log;
pub mod network;
pub mod op;
pub mod policy;
pub mod ports;
pub mod read;
pub mod record;
pub mod reserve;
pub mod serve;
pub mod state;

pub use admission::{Answer, Caller, Command, CommandEnvelope, Refusal};
pub use kernel::{
    ANSWERED_BOUND, Clock, Config, DIAGNOSTICS_BOUND, Diagnostic, Kernel, OPEN_CHOICES_ROOM, Ports,
    REASON_BOUND, RelayLink, StartError, StartReport, WriteLimits,
};
pub use record::{Record, Scope, Step};
