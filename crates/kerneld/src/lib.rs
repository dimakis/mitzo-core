//! The Mitzo kernel as a service (step I2 of the first v1 integration
//! slice): `mitzo-kernel` with real ports for its log and its clock, the
//! client transport over one Unix socket, callers' credentials made at the
//! machine, and the mapping from the kernel's durable records to the client
//! events.
//!
//! - [`admin`]: the owner's local `store rotate`.
//! - [`daemon`]: the kernel on its own thread, the event publisher, the
//!   transport and the credential watch.
//! - [`credentials`]: the store the local `credential` command writes.
//! - [`events`]: durable steps to client events.
//! - [`source`]: the events as the hub reads them.
//! - [`convert`]: wire commands to the kernel's, and answers back.
//! - [`installation`]: `kerneld.json`, and the plan and manifest it installs.
//! - [`nolauncher`]: the backend of this build, which launches nothing.
//! - [`instructions`]: the texts a session can be opened with, by digest.
//! - [`custodian`]: the owner's model credentials, in files.
//! - [`process`]: no core dumps.
//! - [`relay_host`]: the kernel as the host each session's relay asks.
//! - `providers`: the connections that carry provider operations.

pub mod admin;
pub mod convert;
pub mod credentials;
pub mod custodian;
pub mod daemon;
pub mod events;
pub mod installation;
pub mod instructions;
pub mod nolauncher;
pub mod process;
mod providers;
pub mod relay_host;
pub mod session;
pub mod sink;
pub mod source;
pub mod state;
