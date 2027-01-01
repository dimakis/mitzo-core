//! The kernel's client transport: the client wire, version 1
//! (`schemas/client/v1`), over one Unix-domain socket.
//!
//! The kernel listens only on a local socket inside its own data directory
//! (kernel design note, section 3.6, "Callers' credentials"). Over it:
//!
//! - `caller.authenticate`, the first request on a connection, which says
//!   who is calling: `owner`, `service:<name>` or `provider:<name>`;
//! - `command`, which admits one of the closed list of commands and answers
//!   with a receipt once its record is durable, or `no_effect`, or a refusal;
//! - `event.read`, `event.subscribe` and `event.unsubscribe`, with the
//!   notifications `event.batch`, `event.end` and `kernel.failing`;
//! - `account.add_key`, `account.replace_key` and `account.remove_key`, with
//!   which the owner adds, replaces and removes an API key;
//! - on a provider's connection, the tool calls it runs and their results.
//!
//! The framing is JSON-RPC 2.0, one message per line. Every refusal is
//! error [`rpc::REFUSED`] with the refusal as its `data`.
//!
//! - [`wire`]: the typed messages, decoded as strictly as the schemas state.
//! - [`ids`]: the identifier forms of the wire.
//! - [`server`]: the server, over a [`Service`] the kernel
//!   daemon implements and the [`Hub`](mitzo_client_events::Hub) of
//!   `mitzo-client-events`.
//! - [`client`]: the client library.
//! - [`provider`]: what a provider's connection carries besides commands.
//! - [`account`]: `account.add_key`, `account.replace_key` and
//!   `account.remove_key`, which are not commands.
//!
//! # Going away changes nothing
//!
//! A connection that closes ends its subscriptions and nothing else. No
//! session, turn or operation changes (sections 3.6 and 3.12), and the
//! server never composes a command. A client whose connection dropped while
//! a command was in flight does not know whether it was admitted. It sends
//! the same command, with the same command ID, on a new connection: if it
//! was admitted, the kernel returns the original receipt; if it was refused
//! or had no effect, nothing was written, and it is decided again.
//!
//! A provider's connection is the exception: a tool call still waiting to be
//! sent on it is cancelled (row 29).

pub mod account;
pub mod client;
mod closer;
pub mod frame;
pub mod ids;
pub mod provider;
pub mod rpc;
pub mod server;
pub mod state;
mod wipe;
pub mod wire;

pub use client::{
    Client, ClientError, ClientSubscription, ProviderInbound, ProviderRequests, SubscriptionMessage,
};
pub use server::{Authenticated, CredentialKey, Diagnostic, Server, ServerConfig, Service};
