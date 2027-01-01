//! Section 3.12 (revision 21): the current-state reads.
//!
//! Current state is not part of the event interface: it belongs to the
//! client commands. Each answer is computed from the kernel's state at one
//! position of the log and names that position as its cursor, so a reader
//! subscribes from it and misses nothing. A read writes nothing and has no
//! receipt. The read rules are those of events: the owner reads everything;
//! a service reads only sessions it reads (section 3.5: only one its
//! provider side opened), without content; a provider reads nothing.
//!
//! The kernel answers with these typed views; the client wire's encoding of
//! them is the transport's.

use std::collections::{BTreeMap, BTreeSet};

use crate::ids::{
    Epoch, Generation, InstanceNo, PolicyRevision, Position, ProviderName, SessionId,
    SessionRevision, ToolName, TurnId,
};
use crate::op::TurnState;
use crate::policy::ToolTable;
use crate::ports::{AccountState, Added, Capabilities};
use crate::record::{Mode, Setter, StartKind, UnavailableReason, UpstreamReason};
pub use crate::serve::Source as PowerSource;
use crate::state::SessionState;

/// A read's refusal: section 3.12's closed list, less the codes only a
/// subscription or an event read can give (`cursor_ahead`, `limit`,
/// `history_rotated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadRefusal {
    /// The request does not fit the schema.
    Invalid,
    /// This caller may not read it. A service naming a session it does not
    /// read is told this whether or not the session exists.
    Forbidden,
    /// No such session. To the owner only.
    UnknownSession,
    /// The kernel cannot read its log (it has gone fail-stop).
    ReadFailed,
}

/// An answer, as of one position of the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsOf<T> {
    /// The position the answer is computed at: the newest durable step. A
    /// reader subscribes after it and misses nothing.
    pub cursor: Position,
    /// The answer.
    pub value: T,
}

/// Which sessions `sessions.list` returns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionFilter {
    /// Leave out sessions that are `closed` or `abandoned`.
    pub live_only: bool,
}

/// A session's current turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnView {
    /// The turn.
    pub turn: TurnId,
    /// Its state.
    pub state: TurnState,
}

/// The pending launch configuration (rule `START-kind`). A pending seed is
/// content, so a service sees only whether there is one and who set it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PendingView {
    /// The start kind, and who set it.
    pub start: Option<(StartKind, Setter)>,
    /// Who set the pending seed, if there is one.
    pub seed_set_by: Option<Setter>,
    /// The seed's text: the owner's read only.
    pub seed_text: Option<String>,
    /// The account for the next launch, by its label.
    pub account: Option<String>,
}

/// One name's effective powers in a session, with their source (section
/// 3.5, "What a name may do in a session"): `opened`, `owner` or
/// `grant_all`. A name is listed only if it holds at least one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePowers {
    /// The configured name.
    pub name: ProviderName,
    /// Whether it may deliver input, and why.
    pub deliver: Option<PowerSource>,
    /// Whether it may send the one restart, and why.
    pub restart: Option<PowerSource>,
}

/// `session.state {session}`: one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionView {
    /// The session.
    pub session: SessionId,
    /// Its state; `unavailable` carries its reason.
    pub state: SessionState,
    /// The session revision a later command names.
    pub revision: SessionRevision,
    /// The newest instance.
    pub instance: InstanceNo,
    /// The current turn, if there is one.
    pub turn: Option<TurnView>,
    /// Whether a steer is pending (rule `STEER-one`).
    pub steer_pending: bool,
    /// The policy revision a change of mode or of the overrides must name, and
    /// a submit or a steer may (section 3.6).
    pub policy: PolicyRevision,
    /// The mode.
    pub mode: Mode,
    /// The grant's named-tool overrides, as of `policy` (revision 33). `None`
    /// for a service: only the owner's read shows them.
    pub overrides: Option<BTreeSet<ToolName>>,
    /// The session's budget, in requests.
    pub budget: u64,
    /// What it has spent, in requests.
    pub spent: u64,
    /// Which names hold `deliver` and which hold `restart` there, with
    /// their source.
    pub powers: Vec<NamePowers>,
    /// The pending launch configuration.
    pub pending: PendingView,
    /// Whether any operation is `outcome_unknown`.
    pub outcome_unknown: bool,
    /// Whether any operation is `awaiting_approval`.
    pub awaiting_approval: bool,
}

impl SessionView {
    /// The reason, if it is `unavailable`.
    pub fn unavailable(&self) -> Option<&UnavailableReason> {
        match &self.state {
            SessionState::Unavailable(r) => Some(r),
            _ => None,
        }
    }
}

/// The installation read. Owner only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallationView {
    /// The store generation.
    pub generation: Generation,
    /// The kernel's epoch.
    pub epoch: Epoch,
    /// Whether the self-test passed in this epoch.
    pub self_test_passed: bool,
    /// The daily cap, if there is one.
    pub daily_cap: Option<u64>,
    /// The accounting day's count.
    pub day_count: u64,
    /// The storage reserve's free space, in bytes: free less what the
    /// reserve holds.
    pub reserve_free: u64,
    /// Each live all-sessions grant (section 3.5, `service.grant_all`),
    /// with its powers and expiry, in name order. A grant whose expiry has
    /// passed is still listed until the step that ends it is durable: the
    /// read is the state at its cursor, and the subscriber's next event is
    /// `service.grant_all_ended`.
    pub grants_all: Vec<GrantAllView>,
}

/// One live all-sessions grant. It never gives read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantAllView {
    /// The configured name it is for.
    pub name: ProviderName,
    /// Whether it gives `deliver`.
    pub deliver: bool,
    /// Whether it gives `restart`.
    pub restart: bool,
    /// When it lapses, in milliseconds since the Unix epoch.
    pub expires_at: u64,
}

/// One enrolled credential, from the kernel's view of the custodian. Never
/// the secret. Owner only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountView {
    /// Its label.
    pub label: String,
    /// Its kind.
    pub kind: String,
    /// Its state.
    pub state: AccountState,
    /// The reason, from row B3's list, when it is `expired` or `refused`.
    pub reason: Option<UpstreamReason>,
    /// Its expiry, if it has one.
    pub expiry: Option<u64>,
    /// Whether it renews itself: never, in version 1.
    pub renews: bool,
    /// When and by which way it was added, if that was kept.
    pub added: Option<Added>,
    /// Which credential it holds (revision 26).
    pub credential: crate::ids::CredentialRef,
}

/// The accounts read's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsView {
    /// Every label the kernel knows of.
    pub accounts: Vec<AccountView>,
    /// Whether the custodian answered for all of them. False: some of what
    /// is shown may be old, and an account may be missing.
    pub refreshed: bool,
}

/// One admitted launch manifest. Owner only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestView {
    /// The harness kind it is selected by.
    pub harness: String,
    /// What its harness can do.
    pub capabilities: Capabilities,
    /// The credential kinds it may be opened with, each with its models.
    pub accounts: BTreeMap<String, BTreeSet<String>>,
    /// The Mitzo tools of its table, each with its class and its mark
    /// (revision 33). The native tools are not in it.
    pub tools: ToolTable,
    /// How long an approval of its sessions lasts: the configured expiry,
    /// capped at the hold its admission showed to work (sections 3.8 and
    /// 4.6).
    pub approval_expiry_ms: u64,
    /// The tools of its table with an expiry of their own (section 3.8),
    /// each as it applies: capped at the same hold.
    pub approval_expiry_by_tool: BTreeMap<ToolName, u64>,
    /// Whether it is marked a prototype (section 4.6, decision D3).
    pub prototype: bool,
}
