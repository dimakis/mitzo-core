//! A scheduled job's model step, run as one turn in a long-lived session.
//!
//! The kernel design note (revision 21, decision E2, option (b)) runs a
//! scheduled job's model step this way in version 1, with no kernel change.
//! A program contract is version 2's.
//!
//! - **The owner opens one session for the work**, in Agent mode, on a cheap
//!   model, with the exchange directory as a write root. He grants the job's
//!   service `deliver` there and nothing else.
//! - **The job's deterministic code stays where it is.** It hands this client
//!   one request text and gets back one JSON object, or a reason it got none.
//!   Its own leases, validation and records decide what the answer means.
//! - **This client** leaves the request in the exchange directory, delivers
//!   a short turn naming it, as `service:<name>`, waits for that turn to end
//!   (from the session state the owner's gateway forwards to the service)
//!   and reads the reply the model wrote with its own Write tool. It never
//!   opens, cancels, restarts or approves anything.
//!
//! Once only: a request is named by the digest of its text, an attempt is
//! recorded before it is sent, and a resend carries the same command ID, so
//! no restart of this client, the kernel or the machine makes a second turn
//! for one attempt, and a reply already written is reused rather than asked
//! for again. See [`step`] for the order of things and [`journal`] for what
//! is recorded.

pub mod config;
pub mod exchange;
pub mod feed;
pub mod journal;
pub mod ports;
pub mod step;

#[cfg(test)]
mod tests;

pub use exchange::{Exchange, Found, RequestKey};
pub use journal::{Journal, JournalError};
pub use ports::{Clock, Deliver, FeedError, ServiceConnection, StateFeed, SystemClock};
pub use step::{Outcome, Settings, Step, StepError};
