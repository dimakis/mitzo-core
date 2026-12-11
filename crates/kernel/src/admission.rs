//! Section 3.6: admitting a command. The wire types and the closed list of
//! answers.
//!
//! The pipeline itself is [`Kernel::command`](crate::Kernel::command). Its
//! steps, in order:
//!
//! 1. authenticate ([`Caller`]); an unauthenticated caller learns nothing;
//! 2. validate the message against the schema (`invalid`);
//! 3. authorise the caller's role and owner for the method;
//! 4. duplicate: same ID and canonical payload in its scope returns the
//!    original receipt;
//! 5. mismatch: same ID, different payload, refused;
//! 6. stale: the store generation or session revision it names is not current;
//! 7. no effect: the answer is computed from state and nothing is written;
//!    the command table's state refusals (`busy`, `closed`, ...) are decided
//!    here too;
//! 8. authority: the grant it relies on is revoked;
//! 9. capacity: a command that creates work must leave the reserve whole;
//! 10. admit: the receipt is written in the same durable step as the effect.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::ids::{
    CommandId, Generation, OwnerId, ProviderName, SessionId, SessionRevision, ToolName,
};
use crate::record::{Method, Mode, Receipt, Scope, SessionConfig};

/// Who is calling, as the transport authenticated it (step 1). How each
/// caller's credential is provisioned is outside the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The connection is not authenticated.
    Unauthenticated,
    /// The owner's client.
    Owner,
    /// A configured provider, proved by its credential.
    Provider(ProviderName),
}

/// A command on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEnvelope {
    /// Unique within the command's scope.
    pub id: CommandId,
    /// The owner the request names. Any other is refused.
    pub owner: OwnerId,
    /// The store generation the caller read (section 3.10: a command for an
    /// older generation is stale).
    pub generation: Generation,
    /// The command.
    pub command: Command,
}

/// The commands. Session commands name the session revision they expect
/// (section 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum Command {
    /// Row S1.
    #[serde(rename = "session.open")]
    SessionOpen {
        /// The session's configuration.
        config: SessionConfig,
    },
    /// A mode change (section 3.9).
    #[serde(rename = "session.set_mode")]
    SetMode {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
        /// The new mode.
        mode: Mode,
    },
    /// A change to the grant's named-tool overrides (section 3.11).
    #[serde(rename = "session.set_overrides")]
    SetOverrides {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
        /// The full new list.
        tools: BTreeSet<ToolName>,
    },
    /// Close the session.
    #[serde(rename = "session.close")]
    Close {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
    },
    /// Revoke the session's grant.
    #[serde(rename = "session.revoke")]
    Revoke {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
    },
    /// Restart the instance.
    #[serde(rename = "session.restart")]
    Restart {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
    },
    /// Retry containment (row S7).
    #[serde(rename = "session.retry_containment")]
    RetryContainment {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
    },
    /// Abandon an unavailable session (row S11).
    #[serde(rename = "session.abandon")]
    Abandon {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
    },
    /// Row B5: set, change or remove the installation's daily cap.
    #[serde(rename = "budget.set_cap")]
    SetDailyCap {
        /// The cap in requests, or none.
        value: Option<u64>,
    },
    /// Row B5: change a session's budget.
    #[serde(rename = "budget.set_session")]
    SetSessionBudget {
        /// The session.
        session: SessionId,
        /// The revision the caller expects.
        expect: SessionRevision,
        /// The budget in requests, or none.
        value: Option<u64>,
    },
}

impl Command {
    /// The method.
    pub fn method(&self) -> Method {
        match self {
            Self::SessionOpen { .. } => Method::SessionOpen,
            Self::SetMode { .. } => Method::SetMode,
            Self::SetOverrides { .. } => Method::SetOverrides,
            Self::Close { .. } => Method::Close,
            Self::Revoke { .. } => Method::Revoke,
            Self::Restart { .. } => Method::Restart,
            Self::RetryContainment { .. } => Method::RetryContainment,
            Self::Abandon { .. } => Method::Abandon,
            Self::SetDailyCap { .. } => Method::SetDailyCap,
            Self::SetSessionBudget { .. } => Method::SetSessionBudget,
        }
    }

    /// The session it is about, and the revision it expects.
    pub fn session(&self) -> Option<(SessionId, SessionRevision)> {
        match self {
            Self::SessionOpen { .. } | Self::SetDailyCap { .. } => None,
            Self::SetMode {
                session, expect, ..
            }
            | Self::SetOverrides {
                session, expect, ..
            }
            | Self::Close { session, expect }
            | Self::Revoke { session, expect }
            | Self::Restart { session, expect }
            | Self::RetryContainment { session, expect }
            | Self::Abandon { session, expect }
            | Self::SetSessionBudget {
                session, expect, ..
            } => Some((*session, *expect)),
        }
    }

    /// The scope its ID is unique in.
    pub fn scope(&self) -> Scope {
        match self.session() {
            Some((s, _)) => Scope::Session(s),
            None => Scope::Installation,
        }
    }

    /// Its canonical form: the parsed command, serialised again. Struct
    /// fields have a fixed order and sets are sorted, so two payloads that
    /// mean the same command have the same canonical bytes.
    pub fn canonical(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_else(|e| unreachable!("command encodes: {e}"))
    }
}

/// Why a command was refused. A closed list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// Step 1. Carries nothing else.
    Unauthenticated,
    /// Step 2, or a value out of bounds, or an unknown session.
    Invalid,
    /// Step 3: the caller's role may not use the method, or the request names
    /// another owner.
    Unauthorized,
    /// Step 5: the ID was admitted with a different payload.
    Mismatch,
    /// Step 6.
    Stale,
    /// Step 8: the grant the command relies on is revoked.
    Revoked,
    /// Step 9, and row 1a.
    Capacity,
    /// Section 3.8: a configured limit for the session is reached.
    Limit,
    /// The command table: the session is busy (opening, or has a turn).
    Busy,
    /// The command table: the session is closed or abandoned.
    Closed,
    /// The command table: the session is unavailable (restart: retry
    /// instead).
    Unavailable,
    /// The command table: abandon applies only to an unavailable session.
    NotUnavailable,
    /// Row S1: the start-up self-test has not passed in this epoch.
    SelfTest,
    /// Row S1: the launch manifest is not an admitted one.
    Manifest,
    /// Row S1: the backend could not make its reservation.
    Reservation,
    /// Section 3.10: a durable write failed. The kernel is fail-stopped.
    StorageFailed,
}

/// What an admitted, duplicate or ineffective command gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Step 10: admitted now. The receipt is durable.
    Admitted(Receipt),
    /// Step 4: admitted before; the original receipt.
    Duplicate(Receipt),
    /// Step 7: it would change nothing. Nothing was written and no receipt
    /// is stored.
    NoEffect,
}
