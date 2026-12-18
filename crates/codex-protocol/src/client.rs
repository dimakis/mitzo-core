//! What the host sends: requests, the one notification, and the responses
//! Codex gives to the typed requests.

use mitzo_protocol_support::tagged::{nullable, optional_nullable, present};
use mitzo_protocol_support::{Extra, tagged_union};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::methods::{MethodKind, NoParams, method_union, object_params};
use crate::sets::{AskForApproval, SandboxMode};
use crate::thread::{Thread, Turn, UserInput};

/// Who the host is, on `initialize`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub name: String,
    pub version: String,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub title: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `initialize`: the first request on a connection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub client_info: ClientInfo,
    /// `capabilities`: experimental API opt-in, notification opt-outs and
    /// the like, kept as sent.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub capabilities: Option<Option<Map<String, Value>>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `initialize`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    pub user_agent: String,
    pub codex_home: String,
    pub platform_family: String,
    pub platform_os: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The settings `thread/start` and `thread/resume` share. Every one is
/// optional; one left out comes from Codex's configuration.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSettings {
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
    pub approval_policy: Option<Option<AskForApproval>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox: Option<Option<SandboxMode>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_provider: Option<Option<String>>,
    /// Configuration overrides, as `-c key=value` would give them.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub config: Option<Option<Map<String, Value>>>,
}

/// `thread/start`: a new thread.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartParams {
    #[serde(flatten)]
    pub settings: ThreadSettings,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub ephemeral: Option<Option<bool>>,
    /// Tools the host serves itself (experimental API): Codex calls them
    /// with the `item/tool/call` server request.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub dynamic_tools: Option<Option<Vec<Value>>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `thread/resume`: load a saved thread by id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResumeParams {
    pub thread_id: String,
    #[serde(flatten)]
    pub settings: ThreadSettings,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `thread/start` and `thread/resume`: the thread and the
/// settings in force.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResponse {
    pub thread: Thread,
    pub model: String,
    pub model_provider: String,
    pub cwd: String,
    pub approval_policy: AskForApproval,
    /// Who reviews approvals (`user`, ...), kept as sent.
    pub approvals_reviewer: Value,
    /// The sandbox policy in force, kept as sent.
    pub sandbox: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `turn/start`: a new turn with the user's input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    /// The host's id for this input, reported back on the user message
    /// item as `clientId`.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub client_user_message_id: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub approval_policy: Option<Option<AskForApproval>>,
    /// A sandbox policy object for this turn, kept as sent.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub sandbox_policy: Option<Option<Value>>,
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
    pub model: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl TurnStartParams {
    /// A turn with `input` and nothing else set.
    pub fn new(thread_id: impl Into<String>, input: Vec<UserInput>) -> Self {
        TurnStartParams {
            thread_id: thread_id.into(),
            input,
            client_user_message_id: None,
            approval_policy: None,
            sandbox_policy: None,
            cwd: None,
            model: None,
            extra: Extra::new(),
        }
    }
}

/// The answer to `turn/start`: the turn, in progress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnStartResponse {
    pub turn: Turn,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `turn/steer`: more input for the turn that is running.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerParams {
    pub thread_id: String,
    /// The running turn's id. A steer naming another turn is refused.
    pub expected_turn_id: String,
    pub input: Vec<UserInput>,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub client_user_message_id: Option<Option<String>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `turn/steer`: the turn that took the input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerResponse {
    pub turn_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// `turn/interrupt`: stop the running turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
    pub turn_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `turn/interrupt` (an empty object).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnInterruptResponse {
    #[serde(flatten)]
    pub extra: Extra,
}

/// `account/read`: which account Codex is signed in to.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetAccountParams {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub refresh_token: Option<bool>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The answer to `account/read`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetAccountResponse {
    pub requires_openai_auth: bool,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub account: Option<Option<Account>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A ChatGPT account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatgptAccount {
    #[serde(deserialize_with = "nullable")]
    pub email: Option<String>,
    /// The subscription plan, kept as sent.
    pub plan_type: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// The members of an account kind with none of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountBare {
    #[serde(flatten)]
    pub extra: Extra,
}

tagged_union! {
    /// The account Codex uses.
    Account: "type" {
        /// An OpenAI API key.
        ApiKey(AccountBare) => "apiKey",
        /// A ChatGPT subscription.
        Chatgpt(ChatgptAccount) => "chatgpt",
        AmazonBedrock(AccountBare) => "amazonBedrock",
        Gcp(AccountBare) => "gcp",
    }
}

object_params!(
    InitializeParams,
    ThreadStartParams,
    ThreadResumeParams,
    TurnStartParams,
    TurnSteerParams,
    TurnInterruptParams,
    GetAccountParams,
);

method_union! {
    /// A request the host sends, by method.
    ClientRequest: MethodKind::ClientRequest;
    Initialize(InitializeParams) => "initialize",
    ThreadStart(ThreadStartParams) => "thread/start",
    ThreadResume(ThreadResumeParams) => "thread/resume",
    TurnStart(TurnStartParams) => "turn/start",
    TurnSteer(TurnSteerParams) => "turn/steer",
    TurnInterrupt(TurnInterruptParams) => "turn/interrupt",
    AccountRead(GetAccountParams) => "account/read",
}

method_union! {
    /// A notification the host sends, by method.
    ClientNotification: MethodKind::ClientNotification;
    /// After the `initialize` answer: the connection is ready.
    Initialized(NoParams) => "initialized",
}
