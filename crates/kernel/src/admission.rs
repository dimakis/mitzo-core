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
//! 6. stale: the store generation it names is not current, or the session
//!    revision, policy revision, turn or instance it names is not;
//! 7. no effect: the answer is computed from state and nothing is written;
//!    the command table's state refusals (`busy`, `closed`, ...) are decided
//!    here too;
//! 8. authority: the grant it relies on is revoked;
//! 9. capacity: a command that creates work must leave the reserve whole;
//! 10. admit: the receipt is written in the same durable step as the effect.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::ids::{
    CommandId, Generation, InstanceNo, OwnerId, PolicyRevision, ProviderName, SessionId,
    SessionRevision, ToolName, TurnId,
};
use crate::op::{ApprovalId, OpId};
use crate::record::{Method, Mode, Receipt, Scope, SessionConfig, StartKind, Subject};
use crate::serve::ServeEntry;

/// Who is calling, as the transport authenticated it (step 1). How each
/// caller's credential is provisioned is outside the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The connection is not authenticated.
    Unauthenticated,
    /// The owner's client.
    Owner,
    /// A configured service, proved by its credential (section 2, "Caller").
    Service(ProviderName),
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
/// (section 2), except where a variant says otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum Command {
    /// Row S1.
    #[serde(rename = "session.open")]
    SessionOpen {
        /// The session's configuration.
        config: SessionConfig,
        /// Section 3.5, rules 3 and 4: the operation a provider opens this
        /// session for. Only a provider names it, and a provider always
        /// does; the owner's open never carries it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opened_for: Option<OpId>,
        /// Revision 21 (section 3.5, "The owner's grants"): the owner's
        /// grants of `deliver` and `restart`, by name, recorded in
        /// `session.opening`. The owner's only.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        serves: Vec<ServeEntry>,
    },
    /// Revision 21 (section 3.5): set both of a name's grants in a session,
    /// as given. Owner only. It names no session revision: like a mode
    /// change it does not move one, and it is decided by the session's state
    /// alone.
    #[serde(rename = "session.serve")]
    Serve {
        /// The session.
        session: SessionId,
        /// A configured name.
        name: ProviderName,
        /// The `deliver` grant.
        deliver: bool,
        /// The `restart` grant.
        restart: bool,
    },
    /// Revision 21 (section 3.5): a time-boxed grant of `deliver`,
    /// `restart` or both to a named service across all sessions. Owner
    /// only; about the installation, so it names the store generation and no
    /// session revision. `expires_at` is mandatory.
    #[serde(rename = "service.grant_all")]
    GrantAll {
        /// A configured name.
        name: ProviderName,
        /// Whether it gives `deliver`.
        deliver: bool,
        /// Whether it gives `restart`.
        restart: bool,
        /// When it lapses, in milliseconds since the Unix epoch.
        expires_at: u64,
    },
    /// Revision 21 (section 3.5): end a name's all-sessions grant. Owner
    /// only.
    #[serde(rename = "service.revoke_all")]
    RevokeAll {
        /// A configured name.
        name: ProviderName,
    },
    /// A mode change (section 3.9). Revision 23: it names the policy
    /// revision in place of the session revision, so turns do not make it
    /// stale, and an old one cannot loosen permissions again.
    #[serde(rename = "session.set_mode")]
    SetMode {
        /// The session.
        session: SessionId,
        /// The policy revision the caller expects.
        expect_policy: PolicyRevision,
        /// The new mode.
        mode: Mode,
    },
    /// A change to the grant's named-tool overrides (section 3.11). It
    /// names the policy revision, as a mode change does (revision 23).
    #[serde(rename = "session.set_overrides")]
    SetOverrides {
        /// The session.
        session: SessionId,
        /// The policy revision the caller expects.
        expect_policy: PolicyRevision,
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
    /// Revoke the session's grant. Revision 23: it names only the session,
    /// so nothing the session does makes it stale. A session has one grant
    /// and nothing gives it back, so an old revocation can only end the
    /// grant it was written for.
    #[serde(rename = "session.revoke")]
    Revoke {
        /// The session.
        session: SessionId,
    },
    /// Restart the instance.
    #[serde(rename = "session.restart")]
    Restart {
        /// The session.
        session: SessionId,
        /// The revision the caller expects. Required for a restart that sets
        /// anything; a restart that only stops names this or `instance`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect: Option<SessionRevision>,
        /// Revision 20: a restart that only stops may name the instance it
        /// ends, in place of the revision (section 3.6, step 6).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<InstanceNo>,
        /// Rule `START-kind`: the next launch's start kind.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<StartKind>,
        /// Rule `START-kind`: a seed for a `fresh` start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<String>,
        /// Revision 20: another account for the next launch, by its label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account: Option<String>,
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
    /// Section 3.10: rotate the log to a new generation. Interim, see r21
    /// question: the note names no command; this one is the owner's, of
    /// installation scope.
    #[serde(rename = "store.rotate")]
    Rotate {},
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
        /// The budget in requests. Revision 20: always a number.
        value: u64,
    },
    /// Row T1.
    #[serde(rename = "turn.submit")]
    SubmitTurn {
        /// The session.
        session: SessionId,
        /// The revision the caller expects, whoever sends it (section 3.6,
        /// step 6, revision 20).
        expect: SessionRevision,
        /// The input.
        prompt: String,
        /// Rule `START-kind`: a start kind for the launch a submit to a
        /// quiesced session causes. The owner's only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<StartKind>,
        /// Rule `START-kind`: a seed for that launch. The owner's only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<String>,
        /// Rule `ORIGIN`: a provider names the operation it is serving, and
        /// the input's origin is that operation's session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<OpId>,
        /// Revision 21 (section 3.6, step 6): the policy revision the sender
        /// decided under, optional; `stale` if named and not current.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_policy: Option<PolicyRevision>,
    },
    /// Row T9. Names the turn and the instance, whoever sends it (section
    /// 3.6, step 6, revision 20).
    #[serde(rename = "turn.steer")]
    SteerTurn {
        /// The session.
        session: SessionId,
        /// The turn it is for.
        turn: TurnId,
        /// The instance it is for.
        instance: InstanceNo,
        /// The input.
        text: String,
        /// Rule `ORIGIN`: a provider names the operation it is serving.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<OpId>,
        /// Revision 21 (section 3.6, step 6): the policy revision the sender
        /// decided under, optional; `stale` if named and not current.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expect_policy: Option<PolicyRevision>,
    },
    /// Rows T4 and T8. Names the turn's ID, not a revision (section 2).
    #[serde(rename = "turn.cancel")]
    CancelTurn {
        /// The session.
        session: SessionId,
        /// The turn.
        turn: TurnId,
    },
    /// Rows 6, 7 and 11 (rule `CMD-approval`). Decided by the operation's
    /// state alone, so it names the operation and the approval ID and no
    /// session revision (revision 20, kernel core Q9).
    #[serde(rename = "op.approve")]
    Approve {
        /// The operation's session.
        session: SessionId,
        /// The operation.
        op: OpId,
        /// The approval it answers.
        approval: ApprovalId,
    },
    /// Rows 8 and 11.
    #[serde(rename = "op.reject")]
    Reject {
        /// The operation's session.
        session: SessionId,
        /// The operation.
        op: OpId,
        /// The approval it answers.
        approval: ApprovalId,
    },
    /// Row 19, in every session state.
    #[serde(rename = "op.acknowledge")]
    Acknowledge {
        /// The operation's session.
        session: SessionId,
        /// The operation.
        op: OpId,
    },
}

impl Command {
    /// The method.
    pub fn method(&self) -> Method {
        match self {
            Self::SessionOpen { .. } => Method::SessionOpen,
            Self::Serve { .. } => Method::Serve,
            Self::GrantAll { .. } => Method::GrantAll,
            Self::RevokeAll { .. } => Method::RevokeAll,
            Self::SetMode { .. } => Method::SetMode,
            Self::SetOverrides { .. } => Method::SetOverrides,
            Self::Close { .. } => Method::Close,
            Self::Revoke { .. } => Method::Revoke,
            Self::Restart { .. } => Method::Restart,
            Self::RetryContainment { .. } => Method::RetryContainment,
            Self::Abandon { .. } => Method::Abandon,
            Self::SetDailyCap { .. } => Method::SetDailyCap,
            Self::Rotate {} => Method::Rotate,
            Self::SetSessionBudget { .. } => Method::SetSessionBudget,
            Self::SubmitTurn { .. } => Method::SubmitTurn,
            Self::CancelTurn { .. } => Method::CancelTurn,
            Self::Approve { .. } => Method::Approve,
            Self::Reject { .. } => Method::Reject,
            Self::Acknowledge { .. } => Method::Acknowledge,
            Self::SteerTurn { .. } => Method::Steer,
        }
    }

    /// The session it is about.
    pub fn session_id(&self) -> Option<SessionId> {
        match self {
            Self::SessionOpen { .. }
            | Self::SetDailyCap { .. }
            | Self::Rotate {}
            | Self::GrantAll { .. }
            | Self::RevokeAll { .. } => None,
            Self::SetMode { session, .. }
            | Self::Serve { session, .. }
            | Self::SetOverrides { session, .. }
            | Self::Close { session, .. }
            | Self::Revoke { session, .. }
            | Self::Restart { session, .. }
            | Self::RetryContainment { session, .. }
            | Self::Abandon { session, .. }
            | Self::SetSessionBudget { session, .. }
            | Self::SubmitTurn { session, .. }
            | Self::CancelTurn { session, .. }
            | Self::Approve { session, .. }
            | Self::Reject { session, .. }
            | Self::Acknowledge { session, .. }
            | Self::SteerTurn { session, .. } => Some(*session),
        }
    }

    /// The session revision it expects, if it names one (section 2).
    pub fn expected(&self) -> Option<SessionRevision> {
        match self {
            Self::Close { expect, .. }
            | Self::RetryContainment { expect, .. }
            | Self::Abandon { expect, .. }
            | Self::SetSessionBudget { expect, .. }
            | Self::SubmitTurn { expect, .. } => Some(*expect),
            Self::Restart { expect, .. } => *expect,
            _ => None,
        }
    }

    /// The policy revision it expects, if it names one (section 3.6, step
    /// 6). A change of mode or of the overrides always does (revision 23). A
    /// submit or a steer may (revision 21, from the rooms design): a mode
    /// change makes a new policy revision and does not move the session
    /// revision, so a sender whose decision depended on the mode names this.
    pub fn expected_policy(&self) -> Option<PolicyRevision> {
        match self {
            Self::SetMode { expect_policy, .. } | Self::SetOverrides { expect_policy, .. } => {
                Some(*expect_policy)
            }
            Self::SubmitTurn { expect_policy, .. } | Self::SteerTurn { expect_policy, .. } => {
                *expect_policy
            }
            _ => None,
        }
    }

    /// The instance a restart that only stops names (section 3.6, step 6).
    pub fn instance(&self) -> Option<InstanceNo> {
        match self {
            Self::Restart { instance, .. } => *instance,
            Self::SteerTurn { instance, .. } => Some(*instance),
            _ => None,
        }
    }

    /// Whether this is a restart that sets nothing for the next launch.
    pub fn is_stop_only_restart(&self) -> bool {
        matches!(
            self,
            Self::Restart {
                start: None,
                seed: None,
                account: None,
                ..
            }
        )
    }

    /// Step 2's checks that the schema alone cannot make (revision 20).
    pub fn validate(&self) -> bool {
        match self {
            // A restart that only stops names the revision or the instance,
            // exactly one; one that sets anything names the revision.
            Self::Restart {
                expect,
                instance,
                start,
                seed,
                account,
                ..
            } => {
                let sets = start.is_some() || seed.is_some() || account.is_some();
                let fenced = if sets {
                    expect.is_some() && instance.is_none()
                } else {
                    expect.is_some() != instance.is_some()
                };
                // Setting the start kind to `resume` clears the seed, so a
                // command that names both says two contrary things.
                // Interim, see r21 question.
                let contrary = *start == Some(StartKind::Resume) && seed.is_some();
                fenced && !contrary
            }
            Self::SubmitTurn { start, seed, .. } => {
                !(*start == Some(StartKind::Resume) && seed.is_some())
            }
            // Revision 21: an all-sessions grant sets `deliver`, `restart`
            // or both; one that sets neither grants nothing.
            Self::GrantAll {
                deliver, restart, ..
            } => *deliver || *restart,
            // Section 4.6: write roots the policy can compare paths with.
            // Revision 21: `serves` names each name once, since each entry
            // sets both of that name's grants.
            Self::SessionOpen { config, serves, .. } => {
                let names: BTreeSet<&ProviderName> = serves.iter().map(|e| &e.name).collect();
                names.len() == serves.len()
                    && config
                        .write_roots
                        .iter()
                        .all(|r| crate::policy::write_root_valid(r))
            }
            _ => true,
        }
    }

    /// The turn it names, for a cancel.
    pub fn turn(&self) -> Option<TurnId> {
        match self {
            Self::CancelTurn { turn, .. } | Self::SteerTurn { turn, .. } => Some(*turn),
            _ => None,
        }
    }

    /// The operation or turn it acts on.
    pub fn subject(&self) -> Option<Subject> {
        match self {
            Self::CancelTurn { turn, .. } => Some(Subject::Turn(*turn)),
            Self::Approve { op, .. } | Self::Reject { op, .. } | Self::Acknowledge { op, .. } => {
                Some(Subject::Op(*op))
            }
            _ => None,
        }
    }

    /// The scope its ID is unique in.
    pub fn scope(&self) -> Scope {
        match self.session_id() {
            Some(s) => Scope::Session(s),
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
    /// Step 2: the message does not fit the schema for this caller, or a
    /// value is out of bounds, or the session is unknown.
    Invalid,
    /// Step 3 (revision 20, `forbidden`): the caller's role may not send
    /// this, or the request names another owner.
    Forbidden,
    /// Step 5.
    Mismatch,
    /// Step 6.
    Stale,
    /// Step 7: the session is opening or stopping, or already has a turn.
    Busy,
    /// Step 7: the session is unavailable.
    Unavailable,
    /// Step 7: the session is closed or abandoned, or a close was requested.
    Closed,
    /// Step 7: a steer, and the session has no running turn.
    NoRunningTurn,
    /// Step 7: a steer, and an earlier steer of the turn is pending.
    SteerPending,
    /// Step 7: an abandon, and the session is not unavailable.
    NotUnavailable,
    /// Step 7: a submit, and an operation of the session is
    /// `outcome_unknown` (rows T1 and S8).
    OutcomeUnknown,
    /// Step 7: the command needs a capability the session's manifest
    /// declares off; or `resume` with a changed account.
    Unsupported,
    /// Step 7: an open or a reopen, and the self-test has not passed in this
    /// epoch.
    SelfTest,
    /// Step 7: an open, and no admitted manifest exists for its harness kind.
    HarnessNotAdmitted,
    /// Step 7: the account's label is not enrolled.
    AccountMissing,
    /// Step 7: the account's credential has expired.
    AccountExpired,
    /// Step 7: the account's kind is not one the manifest allows.
    AccountKindNotAllowed,
    /// Step 7: the model is not on the manifest's list for that kind.
    ModelNotAllowed,
    /// Step 7: a reopen, and the earlier launch's markers cannot be removed.
    Markers,
    /// Step 7: a provider's open that does not match an approved operation.
    NotApproved,
    /// Step 8: the grant the command relies on is revoked or expired.
    Revoked,
    /// Step 9: a limit of section 3.8.
    Limit,
    /// Step 9: an open or reopen, and the budget or the daily cap has no
    /// room.
    Budget,
    /// Step 9: an open or reopen, and the backend's reservation fails.
    Reservation,
    /// Step 9: admitting it would break the storage reserve.
    Capacity,
    /// Step 10: no unused identifier could be drawn for the input.
    IdentifierUnavailable,
    /// Step 10: the durable write failed. The kernel is stopping.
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
