//! What Codex sends: its requests (every one of them typed, because the host
//! must answer or refuse each), the answers to them, and the notifications
//! the host acts on.
//!
//! Answers carrying a credential (`account/chatgptAuthTokens/refresh`,
//! `attestation/generate`) print the credential as `<redacted>` in `Debug`,
//! as does every message that carries them (see the crate's `# Debug`).

use mitzo_protocol_support::Extra;
use mitzo_protocol_support::tagged::optional_nullable;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::jsonrpc::RequestId;
use crate::methods::{MethodKind, method_union, object_params};
use crate::sets::{HookEventName, HookRunStatus, closed_enum};
use crate::thread::{Thread, ThreadItem, ThreadStatus, Turn, TurnError};

// ------------------------------------------------------------ approvals

/// `item/commandExecution/requestApproval`: Codex asks before running a
/// command. The command runs only after an accepting answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecutionRequestApprovalParams {
    pub thread_id: String,
    pub turn_id: String,
    /// The `commandExecution` item this approval is for.
    pub item_id: String,
    pub started_at_ms: i64,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub command: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub cwd: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A host's answer to a command approval.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandExecutionApprovalDecision {
    /// Run it.
    Accept,
    /// Run it, and similar commands for the rest of the session.
    AcceptForSession,
    /// Do not run it; the turn goes on.
    Decline,
    /// Do not run it, and interrupt the turn.
    Cancel,
    /// `{"acceptWithExecpolicyAmendment": ...}` or
    /// `{"applyNetworkPolicyAmendment": ...}`, kept whole.
    Amendment(Map<String, Value>),
}

const AMENDMENTS: [&str; 2] = [
    "acceptWithExecpolicyAmendment",
    "applyNetworkPolicyAmendment",
];

impl Serialize for CommandExecutionApprovalDecision {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Accept => s.serialize_str("accept"),
            Self::AcceptForSession => s.serialize_str("acceptForSession"),
            Self::Decline => s.serialize_str("decline"),
            Self::Cancel => s.serialize_str("cancel"),
            Self::Amendment(m) => m.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for CommandExecutionApprovalDecision {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(s) => match s.as_str() {
                "accept" => Ok(Self::Accept),
                "acceptForSession" => Ok(Self::AcceptForSession),
                "decline" => Ok(Self::Decline),
                "cancel" => Ok(Self::Cancel),
                other => Err(serde::de::Error::custom(format!(
                    "unknown command approval decision {other:?}"
                ))),
            },
            Value::Object(m) if m.len() == 1 && AMENDMENTS.iter().any(|k| m.contains_key(*k)) => {
                Ok(Self::Amendment(m))
            }
            other => Err(serde::de::Error::custom(format!(
                "unknown command approval decision {other}"
            ))),
        }
    }
}

/// The answer to `item/commandExecution/requestApproval`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandExecutionRequestApprovalResponse {
    pub decision: CommandExecutionApprovalDecision,
    #[serde(flatten)]
    pub extra: Extra,
}

impl CommandExecutionRequestApprovalResponse {
    /// An answer with `decision` and nothing else.
    pub fn new(decision: CommandExecutionApprovalDecision) -> Self {
        Self {
            decision,
            extra: Extra::new(),
        }
    }
}

/// `item/fileChange/requestApproval`: Codex asks before applying edits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeRequestApprovalParams {
    pub thread_id: String,
    pub turn_id: String,
    /// The `fileChange` item this approval is for.
    pub item_id: String,
    pub started_at_ms: i64,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<Option<String>>,
    /// Asks to allow writes under this root for the rest of the session.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub grant_root: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

closed_enum! {
    /// A host's answer to a file change approval.
    FileChangeApprovalDecision {
        Accept => "accept",
        AcceptForSession => "acceptForSession",
        /// Do not apply; the turn goes on.
        Decline => "decline",
        /// Do not apply, and interrupt the turn.
        Cancel => "cancel",
    }
}

/// The answer to `item/fileChange/requestApproval`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileChangeRequestApprovalResponse {
    pub decision: FileChangeApprovalDecision,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `item/permissions/requestApproval`: Codex asks for wider permissions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionsRequestApprovalParams {
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub started_at_ms: i64,
    pub cwd: String,
    /// The permission profile asked for, kept as sent.
    pub permissions: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `item/permissions/requestApproval`: what is granted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionsRequestApprovalResponse {
    pub permissions: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `item/tool/requestUserInput`: the model asks the user questions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRequestUserInputParams {
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub is_blocking: bool,
    pub questions: Vec<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `item/tool/requestUserInput`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolRequestUserInputResponse {
    /// Answers by question id, kept as sent.
    pub answers: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `mcpServer/elicitation/request`: an MCP server asks the user for input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerElicitationRequestParams {
    pub thread_id: String,
    pub server_name: String,
    #[serde(flatten)]
    pub extra: Extra,
}

closed_enum! {
    /// A host's answer to an elicitation.
    ElicitationAction {
        Accept => "accept",
        Decline => "decline",
        Cancel => "cancel",
    }
}

/// The answer to `mcpServer/elicitation/request`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpServerElicitationRequestResponse {
    pub action: ElicitationAction,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `item/tool/call`: Codex calls a tool the host declared on `thread/start`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicToolCallParams {
    pub thread_id: String,
    pub turn_id: String,
    pub call_id: String,
    /// The namespace the host declared the tool in; `null` for a bare one.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub namespace: Option<Option<String>>,
    pub tool: String,
    pub arguments: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `item/tool/call`: the tool's output.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicToolCallResponse {
    pub content_items: Vec<Value>,
    pub success: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `account/chatgptAuthTokens/refresh`: Codex, signed in with tokens the
/// host supplied, asks for fresh ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatgptAuthTokensRefreshParams {
    /// Why (`unauthorized`), kept as sent.
    pub reason: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `account/chatgptAuthTokens/refresh`. Holds a credential.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatgptAuthTokensRefreshResponse {
    pub access_token: String,
    pub chatgpt_account_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

impl std::fmt::Debug for ChatgptAuthTokensRefreshResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatgptAuthTokensRefreshResponse")
            .field("access_token", &"<redacted>")
            .field("chatgpt_account_id", &self.chatgpt_account_id)
            .field("extra", &self.extra.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// `attestation/generate`: Codex asks the host for an attestation token.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttestationGenerateParams {
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `attestation/generate`. Holds a credential.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct AttestationGenerateResponse {
    pub token: String,
    #[serde(flatten)]
    pub extra: Extra,
}

impl std::fmt::Debug for AttestationGenerateResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttestationGenerateResponse")
            .field("token", &"<redacted>")
            .field("extra", &self.extra.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// The legacy `applyPatchApproval`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPatchApprovalParams {
    pub conversation_id: String,
    pub call_id: String,
    pub file_changes: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The legacy `execCommandApproval`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecCommandApprovalParams {
    pub conversation_id: String,
    pub call_id: String,
    pub command: Vec<String>,
    pub cwd: String,
    pub parsed_cmd: Vec<Value>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A host's answer to a legacy approval.
#[derive(Clone, Debug, PartialEq)]
pub enum ReviewDecision {
    Approved,
    ApprovedForSession,
    ApprovedMcpPolicyAmendment,
    TimedOut,
    Abort,
    /// `{"approved_execpolicy_amendment": ...}`,
    /// `{"network_policy_amendment": ...}` or `{"denied": ...}`, kept whole.
    Object(Map<String, Value>),
}

const REVIEW_OBJECTS: [&str; 3] = [
    "approved_execpolicy_amendment",
    "network_policy_amendment",
    "denied",
];

impl Serialize for ReviewDecision {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Approved => s.serialize_str("approved"),
            Self::ApprovedForSession => s.serialize_str("approved_for_session"),
            Self::ApprovedMcpPolicyAmendment => s.serialize_str("approved_mcp_policy_amendment"),
            Self::TimedOut => s.serialize_str("timed_out"),
            Self::Abort => s.serialize_str("abort"),
            Self::Object(m) => m.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for ReviewDecision {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(s) => match s.as_str() {
                "approved" => Ok(Self::Approved),
                "approved_for_session" => Ok(Self::ApprovedForSession),
                "approved_mcp_policy_amendment" => Ok(Self::ApprovedMcpPolicyAmendment),
                "timed_out" => Ok(Self::TimedOut),
                "abort" => Ok(Self::Abort),
                other => Err(serde::de::Error::custom(format!(
                    "unknown review decision {other:?}"
                ))),
            },
            Value::Object(m)
                if m.len() == 1 && REVIEW_OBJECTS.iter().any(|k| m.contains_key(*k)) =>
            {
                Ok(Self::Object(m))
            }
            other => Err(serde::de::Error::custom(format!(
                "unknown review decision {other}"
            ))),
        }
    }
}

/// The answer to `applyPatchApproval` and `execCommandApproval`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewDecisionResponse {
    pub decision: ReviewDecision,
    #[serde(flatten)]
    pub extra: Extra,
}

object_params!(
    CommandExecutionRequestApprovalParams,
    FileChangeRequestApprovalParams,
    ToolRequestUserInputParams,
    McpServerElicitationRequestParams,
    PermissionsRequestApprovalParams,
    DynamicToolCallParams,
    ChatgptAuthTokensRefreshParams,
    AttestationGenerateParams,
    ApplyPatchApprovalParams,
    ExecCommandApprovalParams,
);

method_union! {
    /// A request Codex sends, by method. Every method of the pinned schema
    /// is typed: the host answers each one, or refuses it with
    /// [`ErrorResponse::refuse`](crate::ErrorResponse::refuse).
    ServerRequest: MethodKind::ServerRequest;
    CommandExecutionApproval(CommandExecutionRequestApprovalParams) => "item/commandExecution/requestApproval",
    FileChangeApproval(FileChangeRequestApprovalParams) => "item/fileChange/requestApproval",
    ToolRequestUserInput(ToolRequestUserInputParams) => "item/tool/requestUserInput",
    McpServerElicitation(McpServerElicitationRequestParams) => "mcpServer/elicitation/request",
    PermissionsApproval(PermissionsRequestApprovalParams) => "item/permissions/requestApproval",
    DynamicToolCall(DynamicToolCallParams) => "item/tool/call",
    ChatgptAuthTokensRefresh(ChatgptAuthTokensRefreshParams) => "account/chatgptAuthTokens/refresh",
    AttestationGenerate(AttestationGenerateParams) => "attestation/generate",
    ApplyPatchApproval(ApplyPatchApprovalParams) => "applyPatchApproval",
    ExecCommandApproval(ExecCommandApprovalParams) => "execCommandApproval",
}

// -------------------------------------------------------- notifications

/// `error`: a model request failed. `will_retry` says whether Codex retries
/// it; if not, the turn fails.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorNotification {
    pub error: TurnError,
    pub thread_id: String,
    pub turn_id: String,
    pub will_retry: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `thread/started`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadStartedNotification {
    pub thread: Thread,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `thread/status/changed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStatusChangedNotification {
    pub thread_id: String,
    pub status: ThreadStatus,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `thread/closed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadClosedNotification {
    pub thread_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `turn/started` and `turn/completed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnNotification {
    pub thread_id: String,
    pub turn: Turn,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `item/started`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemStartedNotification {
    pub thread_id: String,
    pub turn_id: String,
    pub item: ThreadItem,
    pub started_at_ms: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `item/completed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCompletedNotification {
    pub thread_id: String,
    pub turn_id: String,
    pub item: ThreadItem,
    pub completed_at_ms: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `serverRequest/resolved`: a request Codex sent is settled, answered or
/// withdrawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerRequestResolvedNotification {
    pub thread_id: String,
    pub request_id: RequestId,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A hook run, as `hook/started` and `hook/completed` report it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRunSummary {
    pub id: String,
    pub event_name: HookEventName,
    pub status: HookRunStatus,
    pub display_order: i64,
    pub entries: Vec<Value>,
    pub execution_mode: String,
    pub handler_type: String,
    pub scope: String,
    pub source_path: String,
    pub started_at: i64,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `hook/started` and `hook/completed`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookNotification {
    pub thread_id: String,
    pub run: HookRunSummary,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub turn_id: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

object_params!(
    ErrorNotification,
    ThreadStartedNotification,
    ThreadStatusChangedNotification,
    ThreadClosedNotification,
    TurnNotification,
    ItemStartedNotification,
    ItemCompletedNotification,
    ServerRequestResolvedNotification,
    HookNotification,
);

method_union! {
    /// A notification Codex sends, by method. Methods of the pinned schema
    /// that the host does not act on are `Named`.
    ServerNotification: MethodKind::ServerNotification;
    Error(ErrorNotification) => "error",
    ThreadStarted(ThreadStartedNotification) => "thread/started",
    ThreadStatusChanged(ThreadStatusChangedNotification) => "thread/status/changed",
    ThreadClosed(ThreadClosedNotification) => "thread/closed",
    TurnStarted(TurnNotification) => "turn/started",
    TurnCompleted(TurnNotification) => "turn/completed",
    ItemStarted(ItemStartedNotification) => "item/started",
    ItemCompleted(ItemCompletedNotification) => "item/completed",
    ServerRequestResolved(ServerRequestResolvedNotification) => "serverRequest/resolved",
    HookStarted(HookNotification) => "hook/started",
    HookCompleted(HookNotification) => "hook/completed",
}
