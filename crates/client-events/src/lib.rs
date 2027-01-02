//! The Mitzo kernel's events as clients see them (kernel design note,
//! section 3.12).
//!
//! Three kinds of client read the kernel's events: the new Mitzo
//! application, Symposium rooms, and background services such as timers,
//! pull-request triggers and pipelines. This crate is what they share, with
//! no transport in it:
//!
//! - [`Event`]: the closed list of version 1 events and their closed lists
//!   of reasons, with content kept apart so it can be withheld;
//! - [`Position`] and its cursor `c1.<seq>.<index>`, one order for the whole
//!   installation, valid across sessions and log generations;
//! - [`ReadRules`]: who may read what (owner, service, provider);
//! - [`Hub`]: `event.read`, and `event.subscribe` with a bounded buffer per
//!   subscriber, over an [`EventSource`] the kernel core implements;
//! - [`fake::FakeSource`]: an in-memory source for tests and examples.
//!
//! The JSON schemas for the same wire are in `schemas/client/v1/` (kernel
//! note revision 20, with the four events revision 21 adds).
//! `tests/schema.rs` checks that this crate and they
//! agree on every type, group, scope, data member, reason and identifier
//! form.

pub mod cursor;
pub mod event;
pub mod fake;
pub mod hub;
pub mod ids;
pub mod logged;
pub mod rules;
pub mod source;

pub use cursor::{After, Cursor, Position};
pub use event::{Event, Group, InvalidData, Scope};
pub use hub::{
    CloseReason, Delivery, Hub, HubConfig, Page, ReadRefusal, ReadRequest, SubscribeRequest,
    Subscription,
};
pub use ids::{
    ApprovalId, CommandId, CredentialId, CredentialRef, Day, Digest, GitObject, Name, OperationId,
    Origin, Principal, SessionId, SteerId, TurnId,
};
pub use logged::{InvalidEvent, LoggedEvent};
pub use rules::{Filter, ReadRules, Reader, ServiceGrant, Visibility};
pub use source::{EventSource, SourceError};
