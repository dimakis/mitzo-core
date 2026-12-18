//! Threads, turns and the items a turn is made of.
//!
//! A thread is a conversation (a session); a turn is one exchange started by
//! `turn/start`; items are what happens in it: the user's message, the
//! agent's messages, commands, file changes, tool calls. Each type keeps the
//! schema's required members typed and every other member in `extra`.

use mitzo_protocol_support::tagged::{nullable, optional_nullable};
use mitzo_protocol_support::{Extra, tagged_union};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sets::{ItemStatus, ThreadActiveFlag, TurnStatus};

/// A thread, as `thread/start`, `thread/resume` and `thread/started` report
/// it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub session_id: String,
    pub cwd: String,
    pub ephemeral: bool,
    pub model_provider: String,
    pub preview: String,
    #[serde(deserialize_with = "nullable")]
    pub project_id: Option<String>,
    pub cli_version: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Where the thread came from (`appServer`, `cli`, ...), kept as sent.
    pub source: Value,
    pub status: ThreadStatus,
    /// The thread's turns, when the response includes them.
    pub turns: Vec<Turn>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The members of a status with no members of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bare {
    #[serde(flatten)]
    pub extra: Extra,
}

/// An active thread's flags.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Active {
    pub active_flags: Vec<ThreadActiveFlag>,
    #[serde(flatten)]
    pub extra: Extra,
}

tagged_union! {
    /// A thread's `status`.
    ThreadStatus: "type" {
        /// Not loaded in this process.
        NotLoaded(Bare) => "notLoaded",
        /// Loaded, no turn running.
        Idle(Bare) => "idle",
        /// A turn is running.
        Active(Active) => "active",
        /// The thread failed.
        SystemError(Bare) => "systemError",
    }
}

/// A turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub id: String,
    /// Empty in `turn/started` and in the `turn/start` answer; the
    /// completed turn's items in `turn/completed`.
    pub items: Vec<ThreadItem>,
    pub status: TurnStatus,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub error: Option<Option<TurnError>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Why a turn, or a model request in it, failed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnError {
    pub message: String,
    /// `codexErrorInfo`: a machine-readable kind, kept as sent.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub codex_error_info: Option<Option<Value>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The user's message that started or steered a turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMessageItem {
    pub id: String,
    pub content: Vec<UserInput>,
    /// The `clientUserMessageId` the host gave with the input.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub client_id: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Text from the agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentMessageItem {
    pub id: String,
    pub text: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Reasoning the model reported.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReasoningItem {
    pub id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A command Codex runs (or was refused).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecutionItem {
    pub id: String,
    /// The command line as Codex runs it (with its shell wrapper).
    pub command: String,
    pub command_actions: Vec<Value>,
    pub cwd: String,
    pub status: ItemStatus,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub exit_code: Option<Option<i64>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub aggregated_output: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// File edits Codex applies (or was refused).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileChangeItem {
    pub id: String,
    pub changes: Vec<Value>,
    pub status: ItemStatus,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A call to a tool of an MCP server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpToolCallItem {
    pub id: String,
    pub server: String,
    pub tool: String,
    pub arguments: Value,
    /// `inProgress`, `completed` or `failed`.
    pub status: ItemStatus,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A call to a tool the host declared on `thread/start` (`dynamicTools`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DynamicToolCallItem {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    /// `inProgress`, `completed` or `failed`.
    pub status: ItemStatus,
    #[serde(flatten)]
    pub extra: Extra,
}

tagged_union! {
    /// One item of a turn. Item types this codec does not type (plans, web
    /// searches, sub-agent activity and so on) are kept whole as `Unknown`.
    ThreadItem: "type" {
        UserMessage(UserMessageItem) => "userMessage",
        AgentMessage(AgentMessageItem) => "agentMessage",
        Reasoning(ReasoningItem) => "reasoning",
        CommandExecution(CommandExecutionItem) => "commandExecution",
        FileChange(FileChangeItem) => "fileChange",
        McpToolCall(McpToolCallItem) => "mcpToolCall",
        DynamicToolCall(DynamicToolCallItem) => "dynamicToolCall",
    }
}

impl ThreadItem {
    /// The item's id, when it has a string one.
    pub fn id(&self) -> Option<&str> {
        match self {
            ThreadItem::UserMessage(i) => Some(&i.id),
            ThreadItem::AgentMessage(i) => Some(&i.id),
            ThreadItem::Reasoning(i) => Some(&i.id),
            ThreadItem::CommandExecution(i) => Some(&i.id),
            ThreadItem::FileChange(i) => Some(&i.id),
            ThreadItem::McpToolCall(i) => Some(&i.id),
            ThreadItem::DynamicToolCall(i) => Some(&i.id),
            ThreadItem::Unknown(m) => m.get("id").and_then(Value::as_str),
        }
    }
}

/// Text input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextInput {
    pub text: String,
    #[serde(flatten)]
    pub extra: Extra,
}

impl TextInput {
    /// Text with no other members.
    pub fn new(text: impl Into<String>) -> Self {
        TextInput {
            text: text.into(),
            extra: Extra::new(),
        }
    }
}

tagged_union! {
    /// One part of a user's input. Images, audio, skills and mentions are
    /// kept whole as `Unknown`.
    UserInput: "type" {
        Text(TextInput) => "text",
    }
}

impl UserInput {
    /// A text input.
    pub fn text(text: impl Into<String>) -> Self {
        UserInput::Text(TextInput::new(text))
    }
}
