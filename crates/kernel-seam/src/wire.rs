//! The messages on the pipe, and their mapping to the kernel's own types.
//!
//! Each message names every member it has, and an unknown one is an error: a
//! judge that sets something this kernel does not have must be told, and not
//! run with a default it did not ask for. So a member that may be null has to
//! be there and say so.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_journal::FlushStamp;
use mitzo_kernel::ids::{
    CredentialRef, InstanceNo, OwnerId, ProviderName, SessionId, ToolName, TurnId,
};
use mitzo_kernel::network::{
    AppId, CheckRecord, ConfiguredRepository, InstallationId, NetworkConfig, NetworkGrant,
    NetworkProfile, Permission, Renewal, RepositoryId,
};
use mitzo_kernel::op::{ConnectionId, OpId, QueryAnswer};
use mitzo_kernel::policy::ToolTable;
use mitzo_kernel::ports::{
    Account, AccountState, Added, Capabilities, ContainOutcome, CredentialBlock, CredentialProfile,
    Dest, HarnessAction, HarnessEvent, Manifest, Outbound, ProviderAction, ProviderMsg,
};
use mitzo_kernel::record::{ContentKind, Digest, LaunchParams, UpstreamReason};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kernel::{Caller, Config, WriteLimits};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

// ---- Calls: the judge to the kernel ---------------------------------------

/// One method of the kernel.
#[derive(Debug, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case", deny_unknown_fields)]
pub enum Call {
    /// `Kernel::start`, once in a process.
    Start { config: Box<Settings>, now: u64 },
    /// `Kernel::command`, with the message as it was received.
    Command {
        caller: CallerName,
        raw: Raw,
        now: u64,
    },
    /// `Kernel::harness`.
    Harness {
        session: SessionId,
        instance: InstanceNo,
        event: Event,
        now: u64,
    },
    /// `Kernel::provider`.
    Provider {
        provider: ProviderName,
        connection: ConnectionId,
        message: Message,
        now: u64,
    },
    /// `Kernel::tick`.
    Tick { now: u64 },
    /// `Kernel::launch_failed`.
    LaunchFailed {
        session: SessionId,
        instance: InstanceNo,
        now: u64,
    },
    /// `Kernel::containment_returned`.
    ContainmentReturned {
        session: SessionId,
        instance: InstanceNo,
        outcome: Outcome,
        now: u64,
    },
    /// `Kernel::relay_failed`.
    RelayFailed { session: SessionId, now: u64 },
    /// `Kernel::transport_ready`.
    TransportReady { session: SessionId, dest: Dest },
    /// The revisions and the instance a client's command names.
    Session { session: SessionId },
    /// `Kernel::diagnostic_counts`.
    Counts {},
}

/// A client's message as its bytes came: text, or any bytes at all.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Raw {
    Text(String),
    Bytes(Bytes),
}

impl Raw {
    /// The bytes.
    pub fn into_vec(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Text(text) => Ok(text.into_bytes()),
            Self::Bytes(bytes) => bytes.into_vec(),
        }
    }
}

/// The kernel's configuration, as far as the judge sets it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    owner: OwnerId,
    capacity: u64,
    reserve: Reserve,
    manifests: BTreeMap<String, ManifestIn>,
    #[serde(deserialize_with = "Option::deserialize")]
    network: Option<Network>,
    accounts: BTreeSet<String>,
    services: BTreeMap<ProviderName, BTreeSet<SessionId>>,
    max_served_names: usize,
    max_grant_all_ms: u64,
    max_id_draws: u32,
    launch_deadline_ms: u64,
    providers: BTreeSet<ProviderName>,
    provider_deadline_ms: u64,
    native_deadline_ms: u64,
    cancel_deadline_ms: u64,
    approval_expiry_ms: u64,
    approval_expiry_by_tool: BTreeMap<ToolName, u64>,
    max_in_flight: usize,
    max_pending_approvals: usize,
    max_steers_per_turn: usize,
    steer_deadline_ms: u64,
    budget_interval: u64,
    utc_offset_minutes: i32,
}

/// The reserve's constants that are limits of section 3.8. The others are the
/// kernel's own, and keep its defaults.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reserve {
    result_bound: u64,
    content_limit: u64,
    call_limit: u64,
    tool_limit: u64,
    query_answers: u64,
    containment_retries: u64,
    further_starts: u64,
    relay_profiles: u64,
    providers: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestIn {
    /// The text whose digest stands for the rest of the manifest.
    document: String,
    accounts: BTreeMap<String, BTreeSet<String>>,
    capabilities: Capabilities,
    tools: ToolTable,
    approval_hold_ms: u64,
    network: BTreeSet<NetworkProfile>,
}

/// The repositories sessions may reach, and the App they reach them through.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Network {
    label: String,
    app: AppId,
    installation: InstallationId,
    repositories: Vec<Repository>,
    renewal: Renewals,
}

/// When a launch's tokens are renewed (section 4.7.4).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Renewals {
    lead_ms: u64,
    retry_ms: u64,
    retry_expired_ms: u64,
    max_in_launch: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Repository {
    owner: String,
    name: String,
    id: RepositoryId,
    permission: Permission,
    protected_refs: BTreeSet<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    check: Option<Check>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    repository: RepositoryId,
    app: AppId,
    installation: InstallationId,
    passed: bool,
    checked_at: u64,
}

impl Network {
    fn into_config(self) -> NetworkConfig {
        let repository = |r: Repository| ConfiguredRepository {
            owner: r.owner,
            name: r.name,
            id: r.id,
            permission: r.permission,
            protected_refs: r.protected_refs,
            check: r.check.map(|c| CheckRecord {
                repository: c.repository,
                app: c.app,
                installation: c.installation,
                passed: c.passed,
                checked_at: c.checked_at,
            }),
        };
        NetworkConfig {
            label: self.label,
            app: self.app,
            installation: self.installation,
            repositories: self.repositories.into_iter().map(repository).collect(),
            renewal: Renewal {
                lead_ms: self.renewal.lead_ms,
                retry_ms: self.renewal.retry_ms,
                retry_expired_ms: self.renewal.retry_expired_ms,
                max_in_launch: self.renewal.max_in_launch,
            },
        }
    }
}

impl Settings {
    /// The kernel's own configuration.
    pub fn into_config(self) -> Result<Config, String> {
        if self.budget_interval == 0 {
            return Err("budget_interval is at least 1".to_owned());
        }
        let r = self.reserve;
        Ok(Config {
            owner: self.owner,
            capacity: self.capacity,
            reserve: ReserveConfig {
                result_bound: r.result_bound,
                content_limit: r.content_limit,
                call_limit: r.call_limit,
                tool_limit: r.tool_limit,
                query_answers: r.query_answers,
                containment_retries: r.containment_retries,
                further_starts: r.further_starts,
                relay_profiles: r.relay_profiles,
                providers: r.providers,
                ..ReserveConfig::default()
            },
            manifests: self
                .manifests
                .into_iter()
                .map(|(kind, m)| {
                    let manifest = Manifest::new(
                        Digest::of(m.document.as_bytes()),
                        m.accounts,
                        m.capabilities,
                        m.tools,
                        m.approval_hold_ms,
                    );
                    (kind, manifest.with_network(m.network))
                })
                .collect(),
            network: self.network.map(Network::into_config),
            accounts: self.accounts,
            services: self.services,
            max_served_names: self.max_served_names,
            max_grant_all_ms: self.max_grant_all_ms,
            max_id_draws: self.max_id_draws,
            launch_deadline_ms: self.launch_deadline_ms,
            providers: self.providers,
            provider_deadline_ms: self.provider_deadline_ms,
            native_deadline_ms: self.native_deadline_ms,
            cancel_deadline_ms: self.cancel_deadline_ms,
            approval_expiry_ms: self.approval_expiry_ms,
            approval_expiry_by_tool: self.approval_expiry_by_tool,
            max_in_flight: self.max_in_flight,
            max_pending_approvals: self.max_pending_approvals,
            max_steers_per_turn: self.max_steers_per_turn,
            steer_deadline_ms: self.steer_deadline_ms,
            budget_interval: self.budget_interval,
            utc_offset_minutes: self.utc_offset_minutes,
            // The kernel's own, and not a setting: no call carries a write
            // that a relay holds, so no cap on one can take effect here. The
            // call that does brings the setting with it.
            writes: WriteLimits::default(),
        })
    }
}

/// The authenticated caller of a command.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallerName {
    Unauthenticated,
    Owner,
    Service(ProviderName),
    Provider(ProviderName),
}

impl CallerName {
    /// The kernel's own type.
    pub fn into_caller(self) -> Caller {
        match self {
            Self::Unauthenticated => Caller::Unauthenticated,
            Self::Owner => Caller::Owner,
            Self::Service(name) => Caller::Service(name),
            Self::Provider(name) => Caller::Provider(name),
        }
    }
}

/// An event of the scripted harness, one for each of the kernel's.
#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Ready {},
    HandshakeFailed {
        detail: String,
    },
    Hook {
        tool_call: String,
        tool: ToolName,
        args: Value,
    },
    Permission {
        tool_call: String,
        tool: ToolName,
        args: Value,
    },
    InBand {
        call: String,
        tool: ToolName,
        args: Value,
    },
    ToolResult {
        tool_call: String,
        is_error: bool,
        content: String,
    },
    Withdraw {
        tool_call: String,
    },
    InputQueued {
        input: TurnId,
    },
    InputStarted {
        input: TurnId,
    },
    InputCompleted {
        input: TurnId,
    },
    InputCancelled {
        input: TurnId,
    },
    InputRefused {
        input: TurnId,
    },
    TurnAnnounced {},
    StillQueued {
        inputs: Vec<TurnId>,
    },
    Content {
        kind: ContentKind,
        text: String,
    },
    TurnResult {
        input: TurnId,
        is_error: bool,
    },
    Exited {},
    Invalid {
        detail: String,
    },
}

impl Event {
    /// The kernel's own type.
    pub fn into_event(self) -> HarnessEvent {
        match self {
            Self::Ready {} => HarnessEvent::Ready,
            Self::HandshakeFailed { detail } => HarnessEvent::HandshakeFailed { detail },
            Self::Hook {
                tool_call,
                tool,
                args,
            } => HarnessEvent::Hook {
                tool_call,
                tool,
                args,
            },
            Self::Permission {
                tool_call,
                tool,
                args,
            } => HarnessEvent::Permission {
                tool_call,
                tool,
                args,
            },
            Self::InBand { call, tool, args } => HarnessEvent::InBand { call, tool, args },
            Self::ToolResult {
                tool_call,
                is_error,
                content,
            } => HarnessEvent::ToolResult {
                tool_call,
                is_error,
                content,
            },
            Self::Withdraw { tool_call } => HarnessEvent::Withdraw { tool_call },
            Self::InputQueued { input } => HarnessEvent::InputQueued { input },
            Self::InputStarted { input } => HarnessEvent::InputStarted { input },
            Self::InputCompleted { input } => HarnessEvent::InputCompleted { input },
            Self::InputCancelled { input } => HarnessEvent::InputCancelled { input },
            Self::InputRefused { input } => HarnessEvent::InputRefused { input },
            Self::TurnAnnounced {} => HarnessEvent::TurnAnnounced,
            Self::StillQueued { inputs } => HarnessEvent::StillQueued { inputs },
            Self::Content { kind, text } => HarnessEvent::Content { kind, text },
            Self::TurnResult { input, is_error } => HarnessEvent::TurnResult { input, is_error },
            Self::Exited {} => HarnessEvent::Exited,
            Self::Invalid { detail } => HarnessEvent::Invalid { detail },
        }
    }
}

/// A message of a scripted provider, one for each of the kernel's.
#[derive(Debug, Deserialize)]
#[serde(tag = "message", rename_all = "snake_case", deny_unknown_fields)]
pub enum Message {
    Connected {},
    Lost {},
    Result {
        op: OpId,
        ok: bool,
        content: String,
        not_applied: bool,
    },
    QueryAnswer {
        op: OpId,
        answer: QueryAnswer,
    },
    Invalid {
        #[serde(deserialize_with = "Option::deserialize")]
        op: Option<OpId>,
        detail: String,
    },
}

impl Message {
    /// The kernel's own type.
    pub fn into_message(self) -> ProviderMsg {
        match self {
            Self::Connected {} => ProviderMsg::Connected,
            Self::Lost {} => ProviderMsg::Lost,
            Self::Result {
                op,
                ok,
                content,
                not_applied,
            } => ProviderMsg::Result {
                op,
                ok,
                content,
                not_applied,
            },
            Self::QueryAnswer { op, answer } => ProviderMsg::QueryAnswer { op, answer },
            Self::Invalid { op, detail } => ProviderMsg::Invalid { op, detail },
        }
    }
}

/// What containment found.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Quiesced,
    Rebooted,
    Unavailable(String),
    MembershipUnknown(String),
}

impl Outcome {
    /// The kernel's own type.
    pub fn into_outcome(self) -> ContainOutcome {
        match self {
            Self::Quiesced => ContainOutcome::Quiesced,
            Self::Rebooted => ContainOutcome::Rebooted,
            Self::Unavailable(why) => ContainOutcome::Unavailable(why),
            Self::MembershipUnknown(why) => ContainOutcome::MembershipUnknown(why),
        }
    }
}

// ---- Asks: the kernel to the judge ----------------------------------------

/// One use of a port or of the storage.
#[derive(Debug, Serialize)]
#[serde(tag = "port", rename_all = "snake_case")]
pub enum Ask<'a> {
    StorageList,
    StorageCreate {
        name: &'a str,
    },
    StorageOpen {
        name: &'a str,
    },
    StorageOpenReadOnly {
        name: &'a str,
    },
    StorageRename {
        from: &'a str,
        to: &'a str,
    },
    StorageRemove {
        name: &'a str,
    },
    StorageSync,
    DeviceWrite {
        device: u64,
        offset: u64,
        bytes: Bytes,
    },
    DeviceFlush {
        device: u64,
    },
    DeviceRead {
        device: u64,
        offset: u64,
        len: u64,
    },
    DeviceLength {
        device: u64,
    },
    BackendKind,
    SelfTest {
        quarantined: &'a [String],
    },
    Reserve {
        session: SessionId,
        instance: InstanceNo,
        quarantined: &'a [String],
    },
    LargestLaunch,
    Unreserve {
        params: &'a LaunchParams,
    },
    Launch {
        session: SessionId,
        instance: InstanceNo,
        params: &'a LaunchParams,
        /// What the judge's own custodian issued: never a real credential.
        credentials: Vec<Value>,
        write_roots: &'a BTreeSet<String>,
        instructions: Digest,
    },
    Reenrol {
        session: SessionId,
        instance: InstanceNo,
        /// As in `Launch`: never a real credential.
        credential: Value,
    },
    Stop {
        session: SessionId,
        instance: InstanceNo,
    },
    Recover {
        session: SessionId,
        instance: InstanceNo,
        params: &'a LaunchParams,
    },
    Cleanup {
        session: SessionId,
        instance: InstanceNo,
    },
    Release {
        params: &'a LaunchParams,
    },
    KillAll,
    StorageFailed {
        sessions: &'a [SessionId],
    },
    Send {
        session: SessionId,
        dest: &'a Dest,
        action: Value,
    },
    DropConnection {
        provider: &'a ProviderName,
        connection: ConnectionId,
    },
    Draw,
    AccountLabels,
    AccountStatus {
        label: &'a str,
    },
    CredentialIssue {
        label: &'a str,
        profile: CredentialProfile,
        session: SessionId,
        instance: InstanceNo,
        scope: Option<&'a NetworkGrant>,
    },
}

/// A block of the enrolment frame, as the kernel hands it to a launch.
pub fn credential(block: &CredentialBlock) -> Value {
    json!({ "profile": block.profile, "kind": block.kind, "expiry": block.expiry,
        "metadata": block.metadata, "credential": block.credential, "value": block.value.expose() })
}

/// What left the send gate, by the kernel's own names.
pub fn action(outbound: &Outbound) -> Value {
    match outbound {
        Outbound::Harness(a) => match a {
            HarnessAction::Answer {
                tool_call,
                report,
                allow,
                reason,
            } => json!({ "action": "answer", "call": tool_call, "report": report,
                "allow": allow, "reason": reason }),
            HarnessAction::InBandResult {
                call,
                ok,
                content,
                truncated,
            } => json!({ "action": "in_band_result", "call": call, "ok": ok,
                "content": content, "truncated": truncated }),
            HarnessAction::InBandUnknown { call } => {
                json!({ "action": "in_band_unknown", "call": call })
            }
            HarnessAction::InBandNotRun { call, reason } => {
                json!({ "action": "in_band_not_run", "call": call, "reason": reason })
            }
            HarnessAction::Prompt { input, frames } => {
                json!({ "action": "prompt", "input": input, "frames": frames })
            }
            HarnessAction::Steer { steer, frames } => {
                json!({ "action": "steer", "input": steer, "frames": frames })
            }
            HarnessAction::Interrupt { turn } => {
                json!({ "action": "interrupt", "input": turn })
            }
        },
        Outbound::Provider(a) => match a {
            ProviderAction::Invoke {
                op,
                session,
                tool,
                args,
                deadline,
            } => json!({ "action": "invoke", "op": op, "session": session, "tool": tool,
                "args": args, "deadline": deadline }),
            ProviderAction::Cancel { op } => json!({ "action": "cancel", "op": op }),
            ProviderAction::Query { op } => json!({ "action": "query", "op": op }),
        },
    }
}

// ---- Answers: the judge to a port -----------------------------------------

/// An answer that can be a failure.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answered<T> {
    Ok(T),
    Error(String),
}

impl<T> Answered<T> {
    /// The value, or the failure's text.
    pub fn into_result(self) -> Result<T, String> {
        match self {
            Self::Ok(value) => Ok(value),
            Self::Error(why) => Err(why),
        }
    }
}

/// Bytes as hex, without the zeros they end in: a new log is megabytes of
/// them.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bytes {
    len: u64,
    hex: String,
}

/// More than any device of the judge's holds.
const MOST_BYTES: u64 = 1 << 28;

impl Bytes {
    /// `bytes`, encoded.
    pub fn of(bytes: &[u8]) -> Self {
        let used = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        let digit = |n: u8| char::from_digit(u32::from(n), 16).unwrap_or('?');
        Self {
            len: bytes.len() as u64,
            hex: bytes[..used]
                .iter()
                .flat_map(|b| [digit(b >> 4), digit(b & 15)])
                .collect(),
        }
    }

    /// The bytes again.
    pub fn into_vec(self) -> Result<Vec<u8>, String> {
        let digit = |b: u8| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err("bytes are lowercase hex".to_owned()),
        };
        let (pairs, rest) = self.hex.as_bytes().as_chunks::<2>();
        if self.len > MOST_BYTES || !rest.is_empty() || pairs.len() as u64 > self.len {
            return Err("the bytes do not fit their length".to_owned());
        }
        let mut out = pairs
            .iter()
            .map(|[high, low]| Ok(digit(*high)? << 4 | digit(*low)?))
            .collect::<Result<Vec<u8>, String>>()?;
        out.resize(self.len as usize, 0);
        Ok(out)
    }
}

/// A flush's receipt.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    flush_seq: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    dirty: Option<(u64, u64)>,
    digest: u32,
}

impl Stamp {
    /// The journal's own type.
    pub fn into_stamp(self) -> FlushStamp {
        FlushStamp {
            flush_seq: self.flush_seq,
            dirty: self.dirty,
            digest: self.digest,
        }
    }
}

/// The start-up self-test's result.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelfTest {
    pub passed: bool,
    pub unbound: Vec<String>,
}

/// Whether the other end took an action.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Deliver {
    Sent,
    Full,
}

/// What the custodian says of a label.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusAnswer {
    kind: String,
    state: AccountState,
    #[serde(deserialize_with = "Option::deserialize")]
    expiry: Option<u64>,
    models: BTreeSet<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    added: Option<Added>,
    credential: CredentialRef,
}

impl StatusAnswer {
    /// The kernel's own type.
    pub fn into_account(self) -> Account {
        Account {
            kind: self.kind,
            state: self.state,
            expiry: self.expiry,
            models: self.models,
            added: self.added,
            credential: self.credential,
        }
    }
}

/// What the custodian gives for a launch.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum IssueAnswer {
    Block {
        profile: CredentialProfile,
        kind: String,
        #[serde(deserialize_with = "Option::deserialize")]
        expiry: Option<u64>,
        metadata: BTreeMap<String, String>,
        credential: CredentialRef,
        value: String,
    },
    Refused {
        reason: UpstreamReason,
    },
    Unavailable {
        detail: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_come_back_as_they_were() {
        for bytes in [
            vec![],
            vec![0; 5],
            vec![0, 1, 0xff, 0, 0],
            (0..=255).collect::<Vec<u8>>(),
        ] {
            let wire = serde_json::to_string(&Bytes::of(&bytes)).unwrap();
            let back: Bytes = serde_json::from_str(&wire).unwrap();
            assert_eq!(back.into_vec().unwrap(), bytes);
        }
        // Zeros at the end are counted and not written.
        assert_eq!(Bytes::of(&[0xab, 0, 0]).hex, "ab");
    }

    #[test]
    fn bytes_that_do_not_fit_their_length_are_refused() {
        for (len, hex) in [(0, "ab"), (1, "a"), (1, "AB"), (1, "zz"), (u64::MAX, "")] {
            let bytes = Bytes {
                len,
                hex: hex.to_owned(),
            };
            assert!(bytes.into_vec().is_err(), "{len} {hex}");
        }
    }

    #[test]
    fn a_command_can_be_any_bytes() {
        for (raw, bytes) in [
            (r#"{"text": "{}"}"#, b"{}".to_vec()),
            (
                r#"{"bytes": {"len": 3, "hex": "ff00fe"}}"#,
                vec![0xff, 0, 0xfe],
            ),
        ] {
            let call =
                format!(r#"{{"call": "command", "caller": "owner", "raw": {raw}, "now": 1}}"#);
            let Ok(Call::Command { raw, .. }) = serde_json::from_str(&call) else {
                panic!("{call}");
            };
            assert_eq!(raw.into_vec().unwrap(), bytes);
        }
    }

    #[test]
    fn a_setting_or_a_member_the_kernel_does_not_have_is_an_error() {
        for call in [
            r#"{"call": "tick", "now": 1, "then": 2}"#,
            r#"{"call": "start", "now": 1, "config": {"no_such_setting": 1}}"#,
            r#"{"call": "no_such_method"}"#,
            r#"{"call": "harness", "session": 1, "instance": 1, "now": 1,
                "event": {"event": "exited", "why": "?"}}"#,
        ] {
            assert!(serde_json::from_str::<Call>(call).is_err(), "{call}");
        }
        let exited = r#"{"call": "harness", "session": 1, "instance": 1, "now": 1,
            "event": {"event": "exited"}}"#;
        assert!(matches!(
            serde_json::from_str(exited),
            Ok(Call::Harness {
                event: Event::Exited {},
                ..
            })
        ));
    }

    #[test]
    fn a_member_that_may_be_null_has_to_be_there() {
        let with = serde_json::from_str::<Stamp>(r#"{"flush_seq": 1, "digest": 2, "dirty": null}"#);
        assert!(with.is_ok());
        let without = serde_json::from_str::<Stamp>(r#"{"flush_seq": 1, "digest": 2}"#);
        assert!(without.is_err());
    }

    #[test]
    fn a_network_is_the_kernels_as_the_judge_gave_it() {
        let given = json!({ "label": "app", "app": 1, "installation": 2, "repositories": [{
            "owner": "o", "name": "n", "id": 3, "permission": "write",
            "protected_refs": ["refs/heads/main"],
            "check": { "repository": 3, "app": 1, "installation": 2, "passed": true,
                "checked_at": 4 } }],
            "renewal": { "lead_ms": 5, "retry_ms": 6, "retry_expired_ms": 7,
                "max_in_launch": 8 } });
        let network: Network = serde_json::from_value(given).unwrap();
        let config = network.into_config();
        let limits = Renewal {
            lead_ms: 5,
            retry_ms: 6,
            retry_expired_ms: 7,
            max_in_launch: 8,
        };
        assert_eq!(config.renewal, limits);
        let grant = config.grant().unwrap();
        assert!(grant.may_write(RepositoryId(3)));
        assert_eq!(
            (grant.app, grant.installation),
            (AppId(1), InstallationId(2))
        );
    }
}
