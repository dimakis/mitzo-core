//! The messages of the client wire, version 1 (`schemas/client/v1`): their
//! params, results, notifications and refusals, as typed values.
//!
//! Decoding is strict, as the schemas are: unknown members are refused, an
//! optional member may be absent but never `null` unless the schema allows
//! it, and the rules a schema states beyond shapes (a restart's fence,
//! `resume` with a seed, unique overrides, label lengths) are checked by
//! [`CommandParams::check`].

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use mitzo_client_events::{After, Cursor, Filter, LoggedEvent, Name, Position, Reader};
use serde::{Deserialize, Deserializer, Serialize};

use crate::ids::{ApprovalId, Digest, GeneralId, OpId, SessionId, TurnId};

/// JSON-RPC method names.
pub mod method {
    /// `caller.authenticate`.
    pub const AUTHENTICATE: &str = "caller.authenticate";
    /// `command`.
    pub const COMMAND: &str = "command";
    /// `event.read`.
    pub const EVENT_READ: &str = "event.read";
    /// `event.subscribe`.
    pub const EVENT_SUBSCRIBE: &str = "event.subscribe";
    /// `event.unsubscribe`.
    pub const EVENT_UNSUBSCRIBE: &str = "event.unsubscribe";
    /// Notification: `event.batch`.
    pub const EVENT_BATCH: &str = "event.batch";
    /// Notification: `event.end`.
    pub const EVENT_END: &str = "event.end";
    /// Notification: `kernel.failing`.
    pub const KERNEL_FAILING: &str = "kernel.failing";
    /// Notification to a provider: `provider.invoke`.
    pub const PROVIDER_INVOKE: &str = "provider.invoke";
    /// Notification to a provider: `provider.cancel`.
    pub const PROVIDER_CANCEL: &str = "provider.cancel";
    /// Notification to a provider: `provider.query`.
    pub const PROVIDER_QUERY: &str = "provider.query";
    /// A provider's request: `provider.result`.
    pub const PROVIDER_RESULT: &str = "provider.result";
    /// A provider's request: `provider.query_answer`.
    pub const PROVIDER_QUERY_ANSWER: &str = "provider.query_answer";
}

/// A present optional member must not be `null`: absent and `null` are
/// different on this wire.
pub(crate) fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A required member that may be `null`.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

// ---------------------------------------------------------------------------
// Callers

/// A configured caller and the role it connects in: `owner`,
/// `service:<name>` or `provider:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CallerName {
    /// The installation's owner (the application's gateway).
    Owner,
    /// A configured service.
    Service(Name),
    /// A configured provider.
    Provider(Name),
}

impl CallerName {
    /// The reader this caller reads events as.
    pub fn reader(&self) -> Reader {
        match self {
            Self::Owner => Reader::Owner,
            Self::Service(n) => Reader::Service(n.clone()),
            Self::Provider(n) => Reader::Provider(n.clone()),
        }
    }
}

impl fmt::Display for CallerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owner => f.write_str("owner"),
            Self::Service(n) => write!(f, "service:{n}"),
            Self::Provider(n) => write!(f, "provider:{n}"),
        }
    }
}

impl FromStr for CallerName {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        if s == "owner" {
            return Ok(Self::Owner);
        }
        let named = |rest: &str| Name::new(rest).map_err(|e| e.to_string());
        if let Some(rest) = s.strip_prefix("service:") {
            return named(rest).map(Self::Service);
        }
        if let Some(rest) = s.strip_prefix("provider:") {
            return named(rest).map(Self::Provider);
        }
        Err("a caller is owner, service:<name> or provider:<name>".into())
    }
}

impl Serialize for CallerName {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for CallerName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// The longest credential on the wire, in characters.
pub const CREDENTIAL_MAX: usize = 1024;

/// `caller.authenticate`'s params.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticateParams {
    /// Who is calling.
    pub caller: CallerName,
    /// The secret the owner made for this caller at the machine.
    pub credential: String,
}

impl fmt::Debug for AuthenticateParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the credential.
        f.debug_struct("AuthenticateParams")
            .field("caller", &self.caller)
            .field("credential", &"<redacted>")
            .finish()
    }
}

impl AuthenticateParams {
    /// The schema's bounds on the credential.
    pub fn check(&self) -> bool {
        !self.credential.is_empty() && self.credential.chars().count() <= CREDENTIAL_MAX
    }
}

/// `caller.authenticate`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticateResult {
    /// Who this connection now is.
    pub caller: CallerName,
    /// The installation's owner, which every command names.
    pub owner: GeneralId,
    /// The current store generation, which every command names.
    pub generation: u64,
}

/// The caller refusal's codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallerRefusalCode {
    /// Not authenticated; nothing else is said.
    Unauthenticated,
    /// The connection has already authenticated.
    AlreadyAuthenticated,
}

/// The caller refusal, carried as the JSON-RPC error's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallerRefusal {
    /// Why.
    pub code: CallerRefusalCode,
}

// ---------------------------------------------------------------------------
// Commands

/// The longest label (harness kind, account, model) and tool name, in
/// characters.
pub const LABEL_MAX: usize = 256;

/// The longest write root, in characters.
pub const WRITE_ROOT_MAX: usize = 4096;

/// One entry of `serves` on the owner's `session.open` (revision 21,
/// section 3.5): the grants it sets for one configured name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServeEntry {
    /// A configured name.
    pub name: Name,
    /// Whether the name may deliver input to the session.
    pub deliver: bool,
    /// Whether the name may send the one restart a service may send.
    pub restart: bool,
}

/// `session.open`'s configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionConfig {
    /// The harness kind.
    pub harness: String,
    /// The model account, by its label.
    pub account: String,
    /// The model.
    pub model: String,
    /// The session instructions' digest.
    pub instructions: Digest,
    /// The initial mode.
    pub mode: Mode,
    /// Named Mitzo tools allowed in every mode. Absent means none.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub overrides: Option<Vec<String>>,
    /// The session's request budget.
    pub budget: u64,
    /// The grant's own expiry, in milliseconds since the Unix epoch.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub grant_expiry: Option<u64>,
    /// The grant's write roots, resolved. Absent means none.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub write_roots: Option<Vec<String>>,
}

/// A permission mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Anything with an effect asks.
    Ask,
    /// Agent mode.
    Agent,
    /// Auto mode.
    Auto,
}

/// How the next instance starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartKind {
    /// Resume the harness's saved state.
    Resume,
    /// Start with no saved state.
    Fresh,
}

/// One command. The list is closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum Command {
    /// Row S1.
    #[serde(rename = "session.open")]
    SessionOpen {
        /// The configuration.
        config: SessionConfig,
        /// The operation a provider opens this session for; a provider's only.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        opened_for: Option<OpId>,
        /// Revision 21 (section 3.5): the owner's grants of `deliver` and
        /// `restart` in the new session, by name. The owner's only. Absent
        /// is none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        serves: Vec<ServeEntry>,
    },
    /// Revision 21 (section 3.5): set both of a name's grants in a session.
    /// Owner only; names no session revision.
    #[serde(rename = "session.serve")]
    Serve {
        /// The session.
        session: SessionId,
        /// A configured name.
        name: Name,
        /// The `deliver` grant.
        deliver: bool,
        /// The `restart` grant.
        restart: bool,
    },
    /// A mode change. It names the policy revision, not the session
    /// revision (kernel note revision 23).
    #[serde(rename = "session.set_mode")]
    SetMode {
        /// The session.
        session: SessionId,
        /// The policy revision expected.
        expect_policy: u64,
        /// The new mode.
        mode: Mode,
    },
    /// A change to the named-tool overrides; the full new list. It names
    /// the policy revision, as a mode change does.
    #[serde(rename = "session.set_overrides")]
    SetOverrides {
        /// The session.
        session: SessionId,
        /// The policy revision expected.
        expect_policy: u64,
        /// The tools.
        tools: Vec<String>,
    },
    /// Close the session.
    #[serde(rename = "session.close")]
    Close {
        /// The session.
        session: SessionId,
        /// The revision expected.
        expect: u64,
    },
    /// Revoke the session's grant. It names only the session (kernel note
    /// revision 23).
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
        /// The revision expected.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        expect: Option<u64>,
        /// The instance a restart that only stops ends.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        instance: Option<u32>,
        /// The next launch's start kind.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        start: Option<StartKind>,
        /// A seed for a fresh start. Content.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        seed: Option<String>,
        /// Another account for the next launch.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        account: Option<String>,
    },
    /// Retry containment.
    #[serde(rename = "session.retry_containment")]
    RetryContainment {
        /// The session.
        session: SessionId,
        /// The revision expected.
        expect: u64,
    },
    /// Abandon an unavailable session.
    #[serde(rename = "session.abandon")]
    Abandon {
        /// The session.
        session: SessionId,
        /// The revision expected.
        expect: u64,
    },
    /// Set, change or remove the daily cap.
    #[serde(rename = "budget.set_cap")]
    SetDailyCap {
        /// The cap, or `null` for none. Required.
        #[serde(deserialize_with = "nullable")]
        value: Option<u64>,
    },
    /// Change a session's budget.
    #[serde(rename = "budget.set_session")]
    SetSessionBudget {
        /// The session.
        session: SessionId,
        /// The revision expected.
        expect: u64,
        /// The budget in requests.
        value: u64,
    },
    /// Row T1.
    #[serde(rename = "turn.submit")]
    SubmitTurn {
        /// The session.
        session: SessionId,
        /// The revision expected.
        expect: u64,
        /// The input. Content.
        prompt: String,
        /// The start kind for a launch this causes. The owner's only.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        start: Option<StartKind>,
        /// A seed for that launch. Content. The owner's only.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        seed: Option<String>,
        /// The operation a provider is serving.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        operation: Option<OpId>,
        /// The policy revision the sender decided under (revision 21,
        /// section 3.6, step 6); `stale` if not current.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        expect_policy: Option<u64>,
    },
    /// Row T9.
    #[serde(rename = "turn.steer")]
    SteerTurn {
        /// The session.
        session: SessionId,
        /// The turn it is for.
        turn: TurnId,
        /// The instance it is for.
        instance: u32,
        /// The input. Content.
        text: String,
        /// The operation a provider is serving.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        operation: Option<OpId>,
        /// The policy revision the sender decided under, as on a submit.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        expect_policy: Option<u64>,
    },
    /// Rows T4, T4a and T8.
    #[serde(rename = "turn.cancel")]
    CancelTurn {
        /// The session.
        session: SessionId,
        /// The turn.
        turn: TurnId,
    },
    /// Rows 6, 7 and 11.
    #[serde(rename = "op.approve")]
    Approve {
        /// The session.
        session: SessionId,
        /// The operation.
        op: OpId,
        /// The approval it answers.
        approval: ApprovalId,
    },
    /// Rows 8 and 11.
    #[serde(rename = "op.reject")]
    Reject {
        /// The session.
        session: SessionId,
        /// The operation.
        op: OpId,
        /// The approval it answers.
        approval: ApprovalId,
    },
    /// Row 19.
    #[serde(rename = "op.acknowledge")]
    Acknowledge {
        /// The session.
        session: SessionId,
        /// The operation.
        op: OpId,
    },
}

impl Command {
    /// Every method name, in schema order.
    pub const METHODS: &'static [&'static str] = &[
        "session.open",
        "session.serve",
        "session.set_mode",
        "session.set_overrides",
        "session.close",
        "session.revoke",
        "session.restart",
        "session.retry_containment",
        "session.abandon",
        "budget.set_cap",
        "budget.set_session",
        "turn.submit",
        "turn.steer",
        "turn.cancel",
        "op.approve",
        "op.reject",
        "op.acknowledge",
    ];

    /// The method name.
    pub fn method(&self) -> &'static str {
        match self {
            Self::SessionOpen { .. } => "session.open",
            Self::Serve { .. } => "session.serve",
            Self::SetMode { .. } => "session.set_mode",
            Self::SetOverrides { .. } => "session.set_overrides",
            Self::Close { .. } => "session.close",
            Self::Revoke { .. } => "session.revoke",
            Self::Restart { .. } => "session.restart",
            Self::RetryContainment { .. } => "session.retry_containment",
            Self::Abandon { .. } => "session.abandon",
            Self::SetDailyCap { .. } => "budget.set_cap",
            Self::SetSessionBudget { .. } => "budget.set_session",
            Self::SubmitTurn { .. } => "turn.submit",
            Self::SteerTurn { .. } => "turn.steer",
            Self::CancelTurn { .. } => "turn.cancel",
            Self::Approve { .. } => "op.approve",
            Self::Reject { .. } => "op.reject",
            Self::Acknowledge { .. } => "op.acknowledge",
        }
    }

    /// The rules the schema states beyond shapes. `Err` names the rule.
    pub fn check(&self) -> Result<(), &'static str> {
        // Lengths are in characters, as JSON Schema counts them.
        let label = |s: &str| !s.is_empty() && s.chars().count() <= LABEL_MAX;
        let unique = |tools: &[String]| {
            tools.iter().all(|t| label(t))
                && tools.iter().collect::<BTreeSet<_>>().len() == tools.len()
        };
        match self {
            Self::SessionOpen { config, serves, .. } => {
                if !(label(&config.harness) && label(&config.account) && label(&config.model)) {
                    return Err("a label is 1 to 256 characters");
                }
                let names: BTreeSet<&Name> = serves.iter().map(|e| &e.name).collect();
                if names.len() != serves.len() {
                    return Err("serves names each name at most once");
                }
                if !config.overrides.as_deref().is_none_or(unique) {
                    return Err("overrides are unique tool names of 1 to 256 characters");
                }
                let roots_ok = |roots: &[String]| {
                    roots
                        .iter()
                        .all(|r| !r.is_empty() && r.chars().count() <= WRITE_ROOT_MAX)
                        && roots.iter().collect::<BTreeSet<_>>().len() == roots.len()
                };
                if !config.write_roots.as_deref().is_none_or(roots_ok) {
                    return Err("write roots are unique paths of 1 to 4096 bytes");
                }
            }
            Self::SetOverrides { tools, .. } => {
                if !unique(tools) {
                    return Err("tools are unique tool names of 1 to 256 characters");
                }
            }
            Self::Restart {
                expect,
                instance,
                start,
                seed,
                account,
                ..
            } => {
                if account.as_deref().is_some_and(|a| !label(a)) {
                    return Err("a label is 1 to 256 characters");
                }
                let sets = start.is_some() || seed.is_some() || account.is_some();
                let fenced = if sets {
                    expect.is_some() && instance.is_none()
                } else {
                    expect.is_some() != instance.is_some()
                };
                if !fenced {
                    return Err(
                        "a restart that sets anything names expect and no instance; one that only stops names exactly one of them",
                    );
                }
                if *start == Some(StartKind::Resume) && seed.is_some() {
                    return Err("resume with a seed");
                }
            }
            Self::SubmitTurn { start, seed, .. }
                if *start == Some(StartKind::Resume) && seed.is_some() =>
            {
                return Err("resume with a seed");
            }
            _ => {}
        }
        Ok(())
    }
}

/// `command`'s params: the envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandParams {
    /// The command ID, unique within its scope.
    pub id: GeneralId,
    /// The owner the request names.
    pub owner: GeneralId,
    /// The store generation the caller read.
    pub generation: u64,
    /// The command.
    pub command: Command,
}

impl CommandParams {
    /// The rules the schema states beyond shapes.
    pub fn check(&self) -> Result<(), &'static str> {
        self.command.check()
    }
}

/// What a receipt says the command did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Admitted {
    /// A session was opened.
    Opened {
        /// The new session.
        session: SessionId,
    },
    /// Applied, or recorded to apply later.
    Applied,
}

/// A command's receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    /// The command ID it answers.
    pub command: GeneralId,
    /// The journal sequence number of the step that admitted it.
    pub step: u64,
    /// What it did.
    pub admitted: Admitted,
}

/// `command`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case", deny_unknown_fields)]
pub enum CommandResult {
    /// Admitted now; the receipt is durable.
    Admitted {
        /// The receipt.
        receipt: Receipt,
    },
    /// Admitted before; the original receipt.
    Duplicate {
        /// The receipt.
        receipt: Receipt,
    },
    /// It would change nothing. Nothing was written.
    NoEffect,
}

macro_rules! codes {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident = $code:literal,)+ }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vm])* #[serde(rename = $code)] $variant,)+
        }

        impl $name {
            /// Every code, in schema order.
            pub const CODES: &'static [&'static str] = &[$($code,)+];

            /// The code on the wire.
            pub fn code(self) -> &'static str {
                match self { $(Self::$variant => $code,)+ }
            }
        }
    };
}

codes!(
    /// A command refusal's code: section 3.5's code table, in its order.
    CommandRefusalCode {
        /// Step 2.
        Invalid = "invalid",
        /// Step 3.
        Forbidden = "forbidden",
        /// Step 5.
        Mismatch = "mismatch",
        /// Step 6.
        Stale = "stale",
        /// Step 7.
        Busy = "busy",
        /// Step 7.
        Unavailable = "unavailable",
        /// Step 7.
        Closed = "closed",
        /// Step 7.
        NoRunningTurn = "no_running_turn",
        /// Step 7.
        SteerPending = "steer_pending",
        /// Step 7.
        NotUnavailable = "not_unavailable",
        /// Step 7.
        OutcomeUnknown = "outcome_unknown",
        /// Step 7.
        Unsupported = "unsupported",
        /// Step 7.
        SelfTest = "self_test",
        /// Step 7.
        HarnessNotAdmitted = "harness_not_admitted",
        /// Step 7.
        AccountMissing = "account_missing",
        /// Step 7.
        AccountExpired = "account_expired",
        /// Step 7.
        AccountKindNotAllowed = "account_kind_not_allowed",
        /// Step 7.
        ModelNotAllowed = "model_not_allowed",
        /// Step 7.
        Markers = "markers",
        /// Step 7.
        NotApproved = "not_approved",
        /// Step 8.
        Revoked = "revoked",
        /// Step 9.
        Limit = "limit",
        /// Step 9.
        Budget = "budget",
        /// Step 9.
        Reservation = "reservation",
        /// Step 9.
        Capacity = "capacity",
        /// Step 10.
        IdentifierUnavailable = "identifier_unavailable",
        /// Step 10.
        StorageFailed = "storage_failed",
    }
);

/// A command refusal, carried as the JSON-RPC error's data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRefusal {
    /// Why.
    pub code: CommandRefusalCode,
    /// For people; no content and no credential.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub detail: Option<String>,
}

impl CommandRefusal {
    /// A refusal with no detail.
    pub fn new(code: CommandRefusalCode) -> Self {
        Self { code, detail: None }
    }
}

// ---------------------------------------------------------------------------
// Events

/// `event.read`'s params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadParams {
    /// Where to start.
    pub after: After,
    /// What to read.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub filter: Option<Filter>,
    /// Most events to return, at least 1.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub limit: Option<u64>,
}

/// `event.read`'s result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadResult {
    /// The events, in log order.
    pub events: Vec<LoggedEvent>,
    /// Read after this next time.
    pub next: Cursor,
    /// The log's head.
    pub head: Cursor,
}

/// `event.subscribe`'s params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeParams {
    /// Where to start.
    pub after: After,
    /// What to deliver.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub filter: Option<Filter>,
}

/// `event.subscribe`'s result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeResult {
    /// The subscription.
    pub subscription: GeneralId,
    /// The log's head.
    pub head: Cursor,
}

/// `event.unsubscribe`'s params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnsubscribeParams {
    /// The subscription.
    pub subscription: GeneralId,
}

/// `event.unsubscribe`'s result: empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnsubscribeResult {}

/// Notification: `event.batch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventBatch {
    /// The subscription.
    pub subscription: GeneralId,
    /// The events, in log order; never empty.
    pub events: Vec<LoggedEvent>,
}

/// Why a subscription ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// Its buffer filled and it was dropped.
    Lagged,
    /// The kernel is shutting down.
    Shutdown,
    /// The read rules changed.
    RulesChanged,
    /// The kernel could not read its log for it.
    ReadFailed,
}

/// Notification: `event.end`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventEnd {
    /// The subscription.
    pub subscription: GeneralId,
    /// Why.
    pub reason: EndReason,
    /// Read or subscribe again after this.
    pub resume_after: Cursor,
}

/// `kernel.failing`'s reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailingReason {
    /// A durable write failed.
    Storage,
}

/// Notification: `kernel.failing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KernelFailing {
    /// Why.
    pub reason: FailingReason,
}

codes!(
    /// A read refusal's code.
    ReadRefusalCode {
        /// A malformed request.
        Invalid = "invalid",
        /// This reader may not read this.
        Forbidden = "forbidden",
        /// The owner named a session that does not exist.
        UnknownSession = "unknown_session",
        /// The cursor is after the head.
        CursorAhead = "cursor_ahead",
        /// The cursor is before the current log generation (kernel note
        /// revision 21; decision E3).
        HistoryRotated = "history_rotated",
        /// Too many subscriptions.
        Limit = "limit",
        /// The kernel could not read its log.
        ReadFailed = "read_failed",
    }
);

/// A read refusal, carried as the JSON-RPC error's data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadRefusal {
    /// Why.
    pub code: ReadRefusalCode,
    /// For people.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub detail: Option<String>,
    /// The head, exactly with `cursor_ahead`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub head: Option<Cursor>,
    /// The earliest cursor still served, exactly with `history_rotated`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub first_cursor: Option<Position>,
}

impl ReadRefusal {
    /// A read refusal from the hub's. A source failure's detail stays in the
    /// kernel's diagnostics and is not sent.
    pub fn from_hub(r: &mitzo_client_events::ReadRefusal) -> Self {
        use mitzo_client_events::ReadRefusal as H;
        let mut out = Self::bare(match r {
            H::Invalid(_) => ReadRefusalCode::Invalid,
            H::Forbidden => ReadRefusalCode::Forbidden,
            H::UnknownSession => ReadRefusalCode::UnknownSession,
            H::CursorAhead { .. } => ReadRefusalCode::CursorAhead,
            H::HistoryRotated { .. } => ReadRefusalCode::HistoryRotated,
            H::Limit => ReadRefusalCode::Limit,
            H::ReadFailed(_) => ReadRefusalCode::ReadFailed,
        });
        match r {
            H::Invalid(why) => out.detail = Some(why.clone()),
            H::CursorAhead { head } => out.head = Some(*head),
            H::HistoryRotated { first_cursor } => out.first_cursor = Some(*first_cursor),
            _ => {}
        }
        out
    }

    /// `invalid`, with why.
    pub fn invalid(why: impl Into<String>) -> Self {
        Self {
            detail: Some(why.into()),
            ..Self::bare(ReadRefusalCode::Invalid)
        }
    }

    /// A refusal with only its code: for `forbidden`, `unknown_session` and
    /// `read_failed`, which carry nothing more.
    pub fn bare(code: ReadRefusalCode) -> Self {
        Self {
            code,
            detail: None,
            head: None,
            first_cursor: None,
        }
    }

    /// The rules the schema states between members, which decoding alone
    /// does not enforce: `head` is present exactly with `cursor_ahead`, and
    /// `first_cursor` exactly with `history_rotated`.
    pub fn check(&self) -> Result<(), &'static str> {
        if (self.code == ReadRefusalCode::CursorAhead) != self.head.is_some() {
            return Err("head is present exactly with cursor_ahead");
        }
        if (self.code == ReadRefusalCode::HistoryRotated) != self.first_cursor.is_some() {
            return Err("first_cursor is present exactly with history_rotated");
        }
        Ok(())
    }
}

/// The rules the schema states for a read's or subscription's `filter` that
/// the hub's own `Filter` type does not enforce when it decodes: a present
/// member is never `null`, and `groups` has no duplicates. Checked on the
/// params as received, before they are decoded.
pub fn check_filter_json(params: &serde_json::Value) -> Result<(), String> {
    let Some(filter) = params.get("filter") else {
        return Ok(());
    };
    let Some(f) = filter.as_object() else {
        return Err("filter is an object".into());
    };
    if f.get("session").is_some_and(serde_json::Value::is_null) {
        return Err("filter.session is not null".into());
    }
    if let Some(groups) = f.get("groups") {
        let Some(list) = groups.as_array() else {
            return Err("filter.groups is an array".into());
        };
        let mut seen = BTreeSet::new();
        if !list.iter().all(|g| seen.insert(g.to_string())) {
            return Err("filter.groups has no duplicates".into());
        }
    }
    Ok(())
}

/// A filter's session must have the wire's session form (the hub's own
/// identifier type accepts the general form).
pub fn check_filter(filter: &Option<Filter>) -> Result<(), String> {
    match filter.as_ref().and_then(|f| f.session.as_ref()) {
        Some(s) if s.as_str().parse::<SessionId>().is_err() => {
            Err("filter.session is not a session ID".into())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn env(c: serde_json::Value) -> serde_json::Value {
        json!({"id": "c-1", "owner": "o", "generation": 1, "command": c})
    }

    fn parse(c: serde_json::Value) -> Result<CommandParams, String> {
        let p: CommandParams = serde_json::from_value(env(c)).map_err(|e| e.to_string())?;
        p.check().map_err(str::to_owned)?;
        Ok(p)
    }

    #[test]
    fn commands_round_trip() {
        let h = "a".repeat(32);
        let d = format!("sha256:{}", "0".repeat(64));
        for c in [
            json!({"method": "session.open", "config": {"harness": "h", "account": "a", "model": "m", "instructions": d, "mode": "agent", "budget": 10}}),
            json!({"method": "session.restart", "session": "1", "instance": 2}),
            json!({"method": "session.restart", "session": "1", "expect": 3, "start": "fresh", "seed": "s"}),
            json!({"method": "budget.set_cap", "value": null}),
            json!({"method": "turn.steer", "session": "1", "turn": h, "instance": 1, "text": "t"}),
            json!({"method": "op.approve", "session": "1", "op": "g1.2", "approval": "4"}),
        ] {
            let p = parse(c.clone()).unwrap();
            assert_eq!(serde_json::to_value(&p).unwrap(), env(c));
        }
    }

    #[test]
    fn strict_decoding() {
        for c in [
            json!({"method": "session.restart", "session": "1"}),
            json!({"method": "session.restart", "session": "1", "expect": 3, "instance": 2}),
            json!({"method": "session.restart", "session": "1", "instance": 2, "start": "fresh"}),
            json!({"method": "session.restart", "session": "1", "expect": 3, "start": "resume", "seed": "s"}),
            json!({"method": "session.restart", "session": "1", "expect": 3, "seed": null}),
            json!({"method": "turn.submit", "session": "1", "expect": 3, "prompt": "p", "start": "resume", "seed": "s"}),
            json!({"method": "budget.set_cap"}),
            json!({"method": "session.close", "session": "s-1", "expect": 3}),
            json!({"method": "session.close", "session": "1", "expect": 3, "x": 1}),
            json!({"method": "session.close", "session": "1", "expect": -1}),
            json!({"method": "session.set_overrides", "session": "1", "expect_policy": 1, "tools": ["a", "a"]}),
            json!({"method": "session.set_overrides", "session": "1", "expect": 1, "tools": ["a"]}),
            json!({"method": "session.set_mode", "session": "1", "expect": 1, "mode": "ask"}),
            json!({"method": "session.set_mode", "session": "1", "mode": "ask"}),
            json!({"method": "session.revoke", "session": "1", "expect": 1}),
            json!({"method": "nope"}),
        ] {
            assert!(parse(c.clone()).is_err(), "{c}");
        }
    }

    #[test]
    fn credential_is_never_printed() {
        let p = AuthenticateParams {
            caller: CallerName::Owner,
            credential: "secret-value".into(),
        };
        assert!(!format!("{p:?}").contains("secret-value"));
    }

    #[test]
    fn lengths_are_characters_as_the_schema_counts_them() {
        let d = format!("sha256:{}", "0".repeat(64));
        let open = |label: String, root: String| {
            json!({"method": "session.open", "config": {"harness": label, "account": "a",
                "model": "m", "instructions": d, "mode": "agent", "budget": 1,
                "write_roots": [root]}})
        };
        // 256 three-byte characters: 768 bytes, within the schema's 256.
        let wide = "\u{4e2d}".repeat(256);
        assert!(parse(open(wide.clone(), "/w".into())).is_ok());
        assert!(parse(open(format!("{wide}x"), "/w".into())).is_err());
        let root = "\u{4e2d}".repeat(4096);
        assert!(parse(open("h".into(), root.clone())).is_ok());
        assert!(parse(open("h".into(), format!("{root}x"))).is_err());

        let auth = |credential: String| AuthenticateParams {
            caller: CallerName::Owner,
            credential,
        };
        assert!(auth("\u{e9}".repeat(1024)).check());
        assert!(!auth("\u{e9}".repeat(1025)).check());
    }

    #[test]
    fn a_filter_member_is_never_null_or_repeated() {
        for ok in [
            json!({"after": "start"}),
            json!({"after": "start", "filter": {}}),
            json!({"after": "start", "filter": {"session": "1", "groups": ["session", "turn"]}}),
        ] {
            assert!(check_filter_json(&ok).is_ok(), "{ok}");
        }
        for bad in [
            json!({"after": "start", "filter": null}),
            json!({"after": "start", "filter": {"session": null}}),
            json!({"after": "start", "filter": {"groups": null}}),
            json!({"after": "start", "filter": {"groups": ["turn", "turn"]}}),
        ] {
            assert!(check_filter_json(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn callers() {
        for s in ["owner", "service:gate", "provider:tools-1"] {
            assert_eq!(s.parse::<CallerName>().unwrap().to_string(), s);
        }
        for s in ["Owner", "service:", "provider:X", "owner:x", "agent:x"] {
            assert!(s.parse::<CallerName>().is_err(), "{s}");
        }
    }
}
