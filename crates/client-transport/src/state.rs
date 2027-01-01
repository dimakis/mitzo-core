//! The current-state reads of the client wire, version 1
//! (`schemas/client/v1/state-methods.schema.json`; kernel note revision 21,
//! section 3.12).
//!
//! Current state is not part of the event interface. Each answer is
//! computed from the kernel's state at one step of the log and names a
//! `cursor`: the newest event at or before that step that the log holds.
//! A client that subscribes after it misses nothing. A read writes nothing
//! and has no receipt. The read rules are the events' rules: the owner
//! reads everything; a service reads only a session its provider side
//! opened, without content; a provider reads nothing. A refusal is the
//! event methods' read refusal.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_client_events::Cursor;
use mitzo_client_events::Name;
use mitzo_client_events::event::{UnavailableReason, UpstreamRefusal};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::account::AccountCredential;
use crate::ids::{SessionId, TurnId};
use crate::wire::{CallerName, Mode, StartKind, present};

/// JSON-RPC method names of the current-state reads.
pub mod method {
    /// `session.state`: one session.
    pub const SESSION_STATE: &str = "session.state";
    /// `sessions.list`: every session the caller reads.
    pub const SESSIONS_LIST: &str = "sessions.list";
    /// `installation.state`: the installation. Owner only.
    pub const INSTALLATION_STATE: &str = "installation.state";
    /// `accounts.list`: the enrolled credentials. Owner only.
    pub const ACCOUNTS_LIST: &str = "accounts.list";
    /// `manifests.list`: the admitted launch manifests. Owner only.
    pub const MANIFESTS_LIST: &str = "manifests.list";

    /// Every method, in schema order.
    pub const ALL: &[&str] = &[
        SESSION_STATE,
        SESSIONS_LIST,
        INSTALLATION_STATE,
        ACCOUNTS_LIST,
        MANIFESTS_LIST,
    ];
}

/// `session.state`'s params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionStateParams {
    /// The session.
    pub session: SessionId,
}

/// `sessions.list`'s params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsListParams {
    /// Leave out sessions that are `closed` or `abandoned`. Absent is false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live_only: bool,
}

/// The params of the reads that take none: an empty object.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

/// A current-state read, as the server hands it to the kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateRequest {
    /// `session.state`.
    Session(SessionId),
    /// `sessions.list`.
    Sessions {
        /// Leave out final sessions.
        live_only: bool,
    },
    /// `installation.state`.
    Installation,
    /// `accounts.list`.
    Accounts,
    /// `manifests.list`.
    Manifests,
}

impl StateRequest {
    /// Decodes a request's params for `method`, or `None` if `method` is
    /// not a current-state read. `Some(Err)` is a params refusal (`invalid`).
    pub fn decode(method: &str, params: Value) -> Option<Result<Self, String>> {
        let e = |e: serde_json::Error| e.to_string();
        Some(match method {
            method::SESSION_STATE => serde_json::from_value::<SessionStateParams>(params)
                .map(|p| Self::Session(p.session))
                .map_err(e),
            method::SESSIONS_LIST => serde_json::from_value::<SessionsListParams>(params)
                .map(|p| Self::Sessions {
                    live_only: p.live_only,
                })
                .map_err(e),
            method::INSTALLATION_STATE => no_params(params).map(|()| Self::Installation),
            method::ACCOUNTS_LIST => no_params(params).map(|()| Self::Accounts),
            method::MANIFESTS_LIST => no_params(params).map(|()| Self::Manifests),
            _ => return None,
        })
    }
}

fn no_params(params: Value) -> Result<(), String> {
    serde_json::from_value::<NoParams>(params)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A read's answer and the cursor it is as of.
#[derive(Debug, Clone, PartialEq)]
pub struct StateResult {
    /// Subscribe after this to miss nothing since the answer.
    pub cursor: Cursor,
    /// The answer.
    pub answer: StateAnswer,
}

/// The answer of each read.
#[derive(Debug, Clone, PartialEq)]
pub enum StateAnswer {
    /// `session.state`.
    Session(SessionView),
    /// `sessions.list`.
    Sessions(Vec<SessionView>),
    /// `installation.state`.
    Installation(InstallationView),
    /// `accounts.list`.
    Accounts {
        /// Each account the custodian has a file for, in label order.
        accounts: Vec<AccountView>,
        /// Whether the custodian answered for every one for this answer.
        refreshed: bool,
    },
    /// `manifests.list`.
    Manifests(Vec<ManifestView>),
}

impl StateResult {
    /// The result object: `{cursor, <member>}`, with the member the
    /// method's result schema names, and `refreshed` for the accounts. These types always serialise; an
    /// error here is a bug, which the server reports and answers
    /// `read_failed` rather than send a result the schema refuses.
    pub fn to_value(&self) -> Result<Value, serde_json::Error> {
        let mut m = serde_json::Map::new();
        let (key, value) = match &self.answer {
            StateAnswer::Session(v) => ("session", serde_json::to_value(v)?),
            StateAnswer::Sessions(v) => ("sessions", serde_json::to_value(v)?),
            StateAnswer::Installation(v) => ("installation", serde_json::to_value(v)?),
            StateAnswer::Accounts {
                accounts,
                refreshed,
            } => {
                m.insert("refreshed".into(), Value::Bool(*refreshed));
                ("accounts", serde_json::to_value(accounts)?)
            }
            StateAnswer::Manifests(v) => ("manifests", serde_json::to_value(v)?),
        };
        m.insert("cursor".into(), serde_json::to_value(self.cursor)?);
        m.insert(key.into(), value);
        Ok(Value::Object(m))
    }
}

/// `session.state`'s result, as a client decodes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionStateResult {
    /// Subscribe after this to miss nothing since the answer.
    pub cursor: Cursor,
    /// The session.
    pub session: SessionView,
}

/// `sessions.list`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsListResult {
    /// Subscribe after this to miss nothing since the answer.
    pub cursor: Cursor,
    /// Every session the caller reads, in session order.
    pub sessions: Vec<SessionView>,
}

/// `installation.state`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallationStateResult {
    /// Subscribe after this to miss nothing since the answer.
    pub cursor: Cursor,
    /// The installation.
    pub installation: InstallationView,
}

/// `accounts.list`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountsListResult {
    /// Subscribe after this to miss nothing since the answer.
    pub cursor: Cursor,
    /// Each account the custodian has a file for, in label order.
    #[serde(deserialize_with = "checked")]
    pub accounts: Vec<AccountView>,
    /// Revision 24: whether the kernel heard from the custodian about every
    /// account for this answer. False: an account is `read_failed`, or this is
    /// the kernel's last view.
    pub refreshed: bool,
}

fn checked<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<AccountView>, D::Error> {
    let accounts = Vec::<AccountView>::deserialize(d)?;
    for a in &accounts {
        a.check().map_err(D::Error::custom)?;
    }
    Ok(accounts)
}

/// `manifests.list`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestsListResult {
    /// Subscribe after this to miss nothing since the answer.
    pub cursor: Cursor,
    /// Each admitted manifest, in harness order.
    pub manifests: Vec<ManifestView>,
}

/// A session's state (section 2's session lifecycle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStateName {
    /// Its first launch is under way.
    Opening,
    /// Running, with a harness instance.
    Open,
    /// Its instance is being stopped.
    Stopping,
    /// No instance runs; the next submit or restart launches one.
    Quiesced,
    /// Containment could not be confirmed; `unavailable_reason` says why.
    Unavailable,
    /// Closed. Final.
    Closed,
    /// Abandoned. Final.
    Abandoned,
}

/// A turn's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStateName {
    /// Waiting for its instance.
    Waiting,
    /// Running.
    Running,
    /// Being cancelled.
    Cancelling,
    /// Ended.
    Ended,
}

/// The session's current turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnView {
    /// The turn.
    pub turn: TurnId,
    /// Its state.
    pub state: TurnStateName,
}

/// Where a name's power in a session comes from (section 3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerSource {
    /// Its provider side opened the session.
    Opened,
    /// The owner's grant for this session.
    Owner,
    /// A live all-sessions grant.
    GrantAll,
}

/// One name's effective powers in a session. Listed only if it holds one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerView {
    /// The configured name.
    pub name: Name,
    /// `deliver`, and where it comes from; absent if not held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver: Option<PowerSource>,
    /// `restart`, and where it comes from; absent if not held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<PowerSource>,
}

/// A pending start kind and who set it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingStart {
    /// The start kind.
    pub kind: StartKind,
    /// `owner` or `service:<name>`.
    pub set_by: CallerName,
}

/// The pending launch configuration (rule `START-kind`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingView {
    /// The pending start kind, if one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<PendingStart>,
    /// Who set the pending seed, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_set_by: Option<CallerName>,
    /// The seed's text. Content: in the owner's read only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    /// The account label for the next launch, if one is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

/// `session.state`'s answer, and each item of `sessions.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionView {
    /// The session.
    pub session: SessionId,
    /// Its state.
    pub state: SessionStateName,
    /// Present exactly when `state` is `unavailable`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<UnavailableReason>,
    /// The session revision a later command names.
    pub session_revision: u64,
    /// The newest harness instance.
    pub instance: u32,
    /// The current turn, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnView>,
    /// Whether a steer is pending.
    pub steer_pending: bool,
    /// The policy revision a change of mode or of the overrides must name as
    /// `expect_policy`, and a submit or a steer may.
    pub policy_revision: u64,
    /// The mode.
    pub mode: Mode,
    /// The session's budget, in requests.
    pub budget: u64,
    /// What it has spent, in requests.
    pub spent: u64,
    /// Which names hold `deliver` and `restart` there, with their source.
    pub powers: Vec<PowerView>,
    /// The pending launch configuration.
    pub pending: PendingView,
    /// Whether any operation is `outcome_unknown`.
    pub outcome_unknown: bool,
    /// Whether any operation is `awaiting_approval`.
    pub awaiting_approval: bool,
}

/// A live all-sessions grant. It never gives read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantAllView {
    /// The configured name.
    pub name: Name,
    /// Whether it gives `deliver`.
    pub deliver: bool,
    /// Whether it gives `restart`.
    pub restart: bool,
    /// When it lapses, in milliseconds since the Unix epoch.
    pub expires_at: u64,
}

/// `installation.state`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallationView {
    /// The store generation.
    pub generation: u64,
    /// The kernel's epoch.
    pub epoch: u64,
    /// Whether the self-test passed in this epoch.
    pub self_test_passed: bool,
    /// The daily cap on model requests, if one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_cap: Option<u64>,
    /// The accounting day's count.
    pub day_count: u64,
    /// The storage reserve's free space, in bytes.
    pub reserve_free: u64,
    /// Each live all-sessions grant, in name order.
    pub grants_all: Vec<GrantAllView>,
}

/// An enrolled credential's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStateName {
    /// Usable.
    Usable,
    /// Its expiry has passed.
    Expired,
    /// The upstream refused it.
    Refused,
    /// The custodian holds no such label.
    NotEnrolled,
    /// Revision 27: its file cannot be used, and a client may remove it.
    Unreadable,
    /// Revision 27: its file cannot be used, and the key may be good.
    Unknown,
}

/// Why an account's file cannot be used (revision 27, section 4.3, rule
/// `ENROL-unreadable`): the first that fits, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountFileReason {
    /// The system did not let the custodian read it just now.
    ReadFailed,
    /// Other users of the Mac may read or change it.
    Exposed,
    /// It is whole, and holds something this version does not know.
    Newer,
    /// What is there is not an account.
    Damaged,
}

impl AccountFileReason {
    /// The state this is a reason of.
    pub fn state(self) -> AccountStateName {
        match self {
            Self::ReadFailed | Self::Newer => AccountStateName::Unknown,
            Self::Exposed | Self::Damaged => AccountStateName::Unreadable,
        }
    }
}

/// Why an account cannot be used: a list for each kind of trouble.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AccountReason {
    /// Row B3's reason, for `expired` and `refused`.
    Upstream(UpstreamRefusal),
    /// The file's, for `unreadable` and `unknown`.
    File(AccountFileReason),
}

/// Which way an account's present credential was added, or put in place of
/// an earlier one (revisions 24 and 26, section 4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddedBy {
    /// By the command at the Mac.
    Mac,
    /// By `account.add_key` or `account.replace_key`, over an owner's
    /// connection.
    Client,
}

/// One item of `accounts.list`. Never the secret. An answer with one that
/// breaks a rule of [`check`](Self::check) is not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountView {
    /// Its label.
    pub label: String,
    /// Its credential kind. Absent only when its file cannot be used and the
    /// kind cannot be read from it or is not one the kernel knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Its state.
    pub state: AccountStateName,
    /// Why, when `expired` or `refused`, and always when `unreadable` or
    /// `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AccountReason>,
    /// Its expiry, in milliseconds since the Unix epoch, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry: Option<u64>,
    /// Whether it renews itself: never, in version 1.
    pub renews: bool,
    /// Revision 24: when the present credential was added or, from revision
    /// 26, put in place of an earlier one, in milliseconds since the Unix
    /// epoch. Absent for one added before that was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<u64>,
    /// Which way it was added; present exactly when `added_at` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<AddedBy>,
    /// Revision 26: which credential the account holds, for
    /// `account.replace_key` and `account.remove_key` to name. Absent from a
    /// kernel before that revision, and read as `none`; absent too when
    /// `unknown`. Revision 27: `unreadable` for an account in that state.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential: Option<AccountCredential>,
}

impl AccountView {
    /// The schema's ties between the state and the rest. A view this refuses
    /// is not one the kernel may send.
    pub fn check(&self) -> Result<(), &'static str> {
        use AccountStateName as S;
        if !matches!(self.state, S::Unreadable | S::Unknown) {
            return if self.kind.is_none() {
                Err("only an account whose file cannot be used has no kind")
            } else if matches!(self.reason, Some(AccountReason::File(_))) {
                Err("the reason is one of a file that cannot be used")
            } else if self.credential == Some(AccountCredential::Unreadable) {
                Err("the credential says that the file cannot be used")
            } else {
                Ok(())
            };
        }
        let Some(AccountReason::File(reason)) = self.reason else {
            return Err("an account whose file cannot be used says why");
        };
        let named = (self.state == S::Unreadable).then_some(AccountCredential::Unreadable);
        if reason.state() != self.state {
            Err("the reason is not one of the state")
        } else if self.credential != named {
            Err("the credential is not the state's")
        } else if self.expiry.is_some() || self.added_at.is_some() || self.added_by.is_some() {
            Err("what a file that cannot be used says is not relied on")
        } else if reason == AccountFileReason::ReadFailed && self.kind.is_some() {
            Err("a file that was not read has no kind")
        } else {
            Ok(())
        }
    }
}

/// What a harness can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesView {
    /// Its interrupt stops a running tool.
    pub interrupt_stops_tools: bool,
    /// It accepts a steer.
    pub steering: bool,
    /// It can resume saved state under another account.
    pub resume_across_accounts: bool,
}

/// One item of `manifests.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestView {
    /// The harness kind it is selected by.
    pub harness: String,
    /// What its harness can do.
    pub capabilities: CapabilitiesView,
    /// The credential kinds it may be opened with, each with its models.
    pub accounts: BTreeMap<String, BTreeSet<String>>,
}
