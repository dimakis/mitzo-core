//! Codex's protocol state, with no I/O: [`CodexProtocol`] implements the
//! shared driver's [`Protocol`] over [`CodexCodec`].
//!
//! It holds every pairing of a Codex identifier with the kernel's: the
//! thread, each turn with the input that started it, each approval's item
//! with its JSON-RPC request, each dynamic tool call with its request, and
//! the adapter's own request IDs with what they asked. A pairing is made from
//! a request and its own response, never from the order of messages (rule 2
//! of the harness design's section 3.5). The kernel sees only its own input
//! IDs, the harness's tool-call IDs (the item ID of an approval, the model's
//! call ID of a dynamic tool call) and neutral [`Event`]s.
//!
//! Some writes are the adapter's own, not the kernel's: the launch handshake,
//! a typed refusal of a server request the manifest does not provide for
//! (rule 8), and the decline of a repeated approval. The state asks for them
//! with [`Fact::Write`], and whoever drives it ([`crate::CodexAdapter`], or a
//! replay) writes them at once with [`CodexCommand::Step`]. The kernel never
//! sees a [`Fact::Write`].

use std::collections::{HashMap, HashSet, VecDeque};

use mitzo_codex_protocol::client::{
    ClientInfo, ClientNotification, ClientRequest, InitializeParams, InitializeResponse,
    ThreadResponse, ThreadResumeParams, ThreadSettings, ThreadStartParams, TurnInterruptParams,
    TurnStartParams, TurnStartResponse, TurnSteerParams, TurnSteerResponse,
};
use mitzo_codex_protocol::methods::NoParams;
use mitzo_codex_protocol::server::{
    CommandExecutionApprovalDecision, CommandExecutionRequestApprovalResponse,
    DynamicToolCallResponse, FileChangeApprovalDecision, FileChangeRequestApprovalResponse,
    ItemCompletedNotification, ItemStartedNotification, ServerNotification, ServerRequest,
    TurnNotification,
};
use mitzo_codex_protocol::thread::{ThreadItem, UserInput};
use mitzo_codex_protocol::{
    ApprovalMode, AskForApproval, ClientMessage, ErrorResponse, Extra, ItemStatus, Message,
    Notification, Request, RequestId, Response, RpcError, SandboxMode, ServerMessage, TurnStatus,
};
use mitzo_harness::driver::{Protocol, SendFault, Violation};
use mitzo_harness::{
    Command, ContentKind, Event, GateRoute, InBandTool, InputId, InputState, LaunchPlan,
    ProcessExit, SavedState, SendError, frame,
};
use serde_json::{Value, json};

use crate::codec::CodexCodec;

/// The approval policy sent on every `thread/start` and `thread/resume`, and
/// required in the reply: the only policy under which every command and
/// patch asks first (section 4.3). Not configurable.
pub const APPROVAL_POLICY: &str = "untrusted";
/// The sandbox mode sent on every `thread/start` and `thread/resume`, and
/// required in the reply: Codex's own sandbox off, the kernel's containment
/// the only one (section 4.7). Not configurable.
pub const SANDBOX: &str = "danger-full-access";
/// How the reply to `thread/start` and `thread/resume` spells [`SANDBOX`]
/// (its `sandbox` member is a policy object, `{"type": "dangerFullAccess"}`).
const SANDBOX_REPLY: &str = "dangerFullAccess";
/// Who reviews approvals, required in the reply to `thread/start` and
/// `thread/resume`: the user, so every approval reaches the client and so the
/// kernel, never Codex's automatic reviewer (section 4.3). Any other value
/// fails the handshake (rule 9).
///
/// It is checked, not sent. `thread/start` and `thread/resume` take an
/// optional `approvalsReviewer` \[schema\], but no captured host line sent it,
/// and the replays hold the handshake lines byte-equal to the captured ones;
/// sending it would put a member on the wire that no capture shows Codex
/// 0.171.0 answering. Every captured reply reports `"user"`.
pub const APPROVALS_REVIEWER: &str = "user";

/// The native tool name a command approval is reported under: the item
/// type. The launch plan's tool table (slice C4) maps it to
/// [`mitzo_harness::ToolFunction::Shell`].
pub const TOOL_COMMAND: &str = "commandExecution";
/// The native tool name a file change approval is reported under. The
/// launch plan's tool table (slice C4) maps it to
/// [`mitzo_harness::ToolFunction::Edit`] and
/// [`mitzo_harness::ToolFunction::Write`].
pub const TOOL_FILE_CHANGE: &str = "fileChange";

/// The namespace the session's in-band tools are declared in. The launch
/// plan names it in Codex's `direct_only_tool_namespaces`, which keeps them
/// out of `exec`: a script does not wait for an answer the owner takes time
/// over, and Codex then fails the call, while the model's own call waits
/// \[observed\].
///
/// A saved thread keeps the tools it was started with, namespace and all, and
/// a resumed one is held to this name: a call under another, or none, is a
/// violation. No thread was started without it, because nothing but tests
/// launched Codex before it. **Changing it breaks saved threads**, unless
/// [`mitzo_harness::SavedState`] then records the namespace each was started
/// with.
pub const IN_BAND_NAMESPACE: &str = "mitzo";
/// What the model is told the namespace is.
const IN_BAND_NAMESPACE_DESCRIPTION: &str = "Tools the session's host runs.";

/// What the answer to `item/tool/call` tells the model when the kernel says
/// the outcome of an in-band call is unknown (row 13).
const UNKNOWN_OUTCOME: &str = "The outcome of this call is unknown. Do not retry it.";

/// The member of a file change gate's arguments that says its paths are not
/// known: the approval arrived with no `item/started` recorded for its item.
pub const PATHS_UNKNOWN: &str = "pathsUnknown";

/// Item types outside this codec's typed set that are a tool run: a run the
/// gate never saw, since none of them is enabled or asks first. Completed,
/// each is a violation.
const TOOL_RUN_ITEMS: &[&str] = &[
    "collabAgentToolCall",
    "functionCallOutput",
    "imageGeneration",
    "imageView",
    "subAgentActivity",
    "webSearch",
];

/// Item types outside this codec's typed set that run nothing: display-only.
/// Every other untyped item type is outside the pinned schema (rule 5).
const DISPLAY_ITEMS: &[&str] = &[
    "contextCompaction",
    "enteredReviewMode",
    "exitedReviewMode",
    "hookPrompt",
    "plan",
    "sleep",
];

/// Which approval a gate report came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApprovalKind {
    /// `item/commandExecution/requestApproval`.
    Command,
    /// `item/fileChange/requestApproval`.
    FileChange,
}

impl ApprovalKind {
    /// The native tool name reported in [`Event::Gate`].
    pub fn tool(self) -> &'static str {
        match self {
            ApprovalKind::Command => TOOL_COMMAND,
            ApprovalKind::FileChange => TOOL_FILE_CHANGE,
        }
    }
}

/// A Mitzo tool Codex is told of on `thread/start` (`dynamicTools`).
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicTool {
    pub name: String,
    pub description: String,
    /// JSON Schema of its arguments.
    pub input_schema: Value,
}

impl DynamicTool {
    fn to_value(&self) -> Value {
        json!({
            "type": "function",
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
        })
    }
}

impl From<&InBandTool> for DynamicTool {
    fn from(t: &InBandTool) -> Self {
        DynamicTool {
            name: t.name.clone(),
            description: t.description.clone(),
            input_schema: t.input_schema.clone(),
        }
    }
}

/// `dynamicTools` for `tools`: one namespace that holds them all, or the bare
/// functions with no namespace.
fn dynamic_tools_value(namespace: Option<&str>, tools: &[DynamicTool]) -> Vec<Value> {
    let functions: Vec<Value> = tools.iter().map(DynamicTool::to_value).collect();
    match namespace {
        None => functions,
        Some(name) => vec![json!({
            "type": "namespace",
            "name": name,
            "description": IN_BAND_NAMESPACE_DESCRIPTION,
            "tools": functions,
        })],
    }
}

/// Whether the handshake starts a thread or resumes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadOpen {
    /// `thread/start`.
    Start,
    /// `thread/resume` of this saved thread. The gate settings are sent with
    /// it like with a start: there is no resume by thread ID alone (section
    /// 4.6).
    Resume { thread_id: String },
}

/// What the launch handshake sends. The approval policy and the sandbox are
/// not here: they are fixed ([`APPROVAL_POLICY`], [`SANDBOX`]), sent on every
/// start and resume and checked in the reply.
#[derive(Clone, Debug, PartialEq)]
pub struct Handshake {
    /// `clientInfo.name` on `initialize`.
    pub client_name: String,
    /// `clientInfo.version` on `initialize`.
    pub client_version: String,
    pub open: ThreadOpen,
    /// `developerInstructions`: the session's standing instructions, sent on
    /// every start and resume when there are any.
    pub developer_instructions: Option<String>,
    /// `dynamicTools` on `thread/start`. When there are any, `initialize`
    /// opts into the experimental API, which they need (section 4.4); with
    /// none it does not, so the experimental surface stays closed.
    /// `thread/resume` takes no tools in 0.171.0: a resumed thread keeps the
    /// ones it was started with.
    pub dynamic_tools: Vec<DynamicTool>,
    /// The namespace the tools are declared in, and the only one a call may
    /// name. `None` declares them bare, as the captures did.
    pub namespace: Option<String>,
}

impl Handshake {
    /// A handshake under this crate's client name, with no instructions and
    /// no tools.
    pub fn new(open: ThreadOpen) -> Self {
        Handshake {
            client_name: "mitzo-codex-adapter".into(),
            client_version: env!("CARGO_PKG_VERSION").into(),
            open,
            developer_instructions: None,
            dynamic_tools: Vec::new(),
            namespace: None,
        }
    }

    /// The handshake for `plan`: its in-band tools as dynamic tools in
    /// [`IN_BAND_NAMESPACE`], its
    /// instructions as the developer instructions, and a resume of its saved
    /// thread when it is a resume plan.
    pub fn from_plan(plan: &LaunchPlan) -> Self {
        let open = match &plan.resume {
            Some(s) => ThreadOpen::Resume {
                thread_id: s.harness_session.clone(),
            },
            None => ThreadOpen::Start,
        };
        Handshake {
            developer_instructions: plan.instructions.clone(),
            dynamic_tools: plan.in_band.iter().map(DynamicTool::from).collect(),
            namespace: Some(IN_BAND_NAMESPACE.into()),
            ..Handshake::new(open)
        }
    }
}

/// A write that is the adapter's own, never the kernel's.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// `initialize`. The first write.
    Initialize,
    /// `initialized`, once `initialize` is answered.
    Initialized,
    /// `thread/start` or `thread/resume`, with the gate settings.
    Thread,
    /// A typed refusal of a server request the manifest does not provide
    /// for (rule 8).
    Refuse { request: RequestId, reason: String },
    /// `decline` for a second approval of an item already asked about: a
    /// repeat (section 4.3, row 1b).
    DeclineRepeat {
        request: RequestId,
        kind: ApprovalKind,
    },
}

/// What [`CodexProtocol`] is asked to write.
#[derive(Clone, Debug, PartialEq)]
pub enum CodexCommand {
    /// The kernel's command.
    Kernel(Command),
    /// The kernel's input, already rendered into frames.
    Rendered(Rendered),
    /// The adapter's own write, asked for by a [`Fact::Write`].
    Step(Step),
}

/// An input the kernel has already rendered into frames (kernel-v1 section
/// 2, "Turn ID": it renders from its recorded identifier, so a replay writes
/// the same bytes). Written as [`Command::Prompt`] and [`Command::Steer`]
/// are, one text item per frame, under the input's own ID.
#[derive(Clone, Debug, PartialEq)]
pub enum Rendered {
    /// `turn/start`.
    Prompt { input: InputId, frames: Vec<String> },
    /// `turn/steer` into the running turn.
    Steer { input: InputId, frames: Vec<String> },
}

impl From<Command> for CodexCommand {
    fn from(c: Command) -> Self {
        CodexCommand::Kernel(c)
    }
}

/// What [`CodexProtocol`] produces.
#[derive(Clone, Debug, PartialEq)]
pub enum Fact {
    /// A neutral fact for the kernel.
    Event(Event),
    /// A write the protocol requires now; the driver of the state writes it
    /// with [`CodexCommand::Step`] before anything else.
    Write(Step),
}

/// Where the launch handshake is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Nothing written.
    New,
    /// `initialize` written, not answered.
    Initializing,
    /// `initialize` answered; `initialized` due.
    Answered,
    /// `initialized` written; the thread request due.
    Notified,
    /// `thread/start` or `thread/resume` written, not answered.
    Opening,
    /// The handshake is complete: [`Event::Ready`] was reported.
    Ready,
    /// A step failed; this says which and why. Never ready.
    Failed(String),
}

/// Why a command was not written: the seam's [`SendError`], made from the
/// driver's faults as well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandError(pub SendError);

impl From<SendError> for CommandError {
    fn from(e: SendError) -> Self {
        CommandError(e)
    }
}

impl From<SendFault> for CommandError {
    fn from(f: SendFault) -> Self {
        CommandError(match f {
            SendFault::Unencodable(e) => {
                SendError::Violated(format!("a message could not be made into a line: {e}"))
            }
            SendFault::WriteFailed(e) | SendFault::WriteUncertain(e) => SendError::Uncertain(e),
            SendFault::WriterBusy => {
                SendError::Violated("an earlier write did not finish in time".into())
            }
        })
    }
}

impl From<CommandError> for SendError {
    fn from(e: CommandError) -> Self {
        e.0
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for CommandError {}

/// The current facts, for the caller and the tests. No Codex identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    /// The first violation, after which nothing more is written.
    pub violated: Option<String>,
    /// A turn is running (ours or one Codex started), or a `turn/start` is
    /// unanswered: a prompt now would steer it, so prompts are refused.
    pub turn_running: bool,
    /// Our `turn/start` is written and unanswered, so the turn has no Codex
    /// ID yet and nothing can steer or interrupt it.
    pub turn_starting: bool,
    /// Approvals reported and not yet answered or withdrawn.
    pub open_gates: usize,
    /// Dynamic tool calls reported and not yet answered or cancelled.
    pub open_calls: usize,
    /// Server requests refused with a typed answer so far (rule 8).
    pub refusals: usize,
    pub input_closed: bool,
    pub output_closed: bool,
    /// [`Event::Exited`] was reported.
    pub exited: bool,
}

/// What one of the adapter's requests asked.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    Initialize,
    Thread,
    Prompt(InputId),
    Steer(InputId),
    Interrupt,
}

/// One open approval.
#[derive(Clone, Debug, PartialEq)]
struct OpenGate {
    request: RequestId,
    kind: ApprovalKind,
    turn: String,
}

/// One open dynamic tool call.
#[derive(Clone, Debug, PartialEq)]
struct OpenCall {
    request: RequestId,
    turn: String,
}

/// Codex 0.171.0's app-server protocol state, as the seam's neutral commands
/// and events.
#[derive(Debug)]
pub struct CodexProtocol {
    handshake: Handshake,
    /// Server requests that may be open at once (approvals and calls).
    max_open: usize,
    phase: Phase,
    /// The next request ID the adapter uses. Codex numbers its own requests
    /// in a separate space.
    next_id: i64,
    pending: HashMap<i64, Pending>,
    /// The thread, from the reply to the thread request.
    thread: Option<String>,
    violated: Option<String>,
    input_closed: bool,
    output_closed: bool,
    exited: bool,
    stopped: bool,
    refusals: usize,

    /// The prompt whose turn is running or starting.
    prompt: Option<InputId>,
    /// Codex's ID for the prompt's turn, from the answer to its
    /// `turn/start`.
    prompt_turn: Option<String>,
    /// A turn that ended while a `turn/start` was unanswered, so whether it
    /// was the prompt's is not known yet: its ID and whether it failed.
    deferred: Option<(String, bool)>,
    /// Turns started (by `turn/started`) and not yet ended.
    active: HashSet<String>,
    /// Every input written, so none is written twice.
    sent: HashSet<InputId>,

    /// Open approvals, by item ID.
    gates: HashMap<String, OpenGate>,
    gate_by_request: HashMap<RequestId, String>,
    /// Items asked about, by (turn, item): a second approval is a repeat.
    asked: HashSet<(String, String)>,
    /// Items whose approval was answered, by (turn, item): `true` for
    /// `accept`. Kept until the item ends, which for an interrupted command
    /// can be after its turn ended; keyed by turn, so an item ID Codex reuses
    /// in a later turn is never taken for the earlier one.
    answered: HashMap<(String, String), bool>,
    /// Items whose approval Codex withdrew, with their turn, which is matched
    /// as well as the item. Kept while that turn runs, and then until another
    /// turn ends.
    withdrawn: HashMap<String, String>,
    /// Each `fileChange` item's `changes` (path, kind and diff of each file)
    /// from its `item/started`, by (turn, item): the approval carries no
    /// path, so they go into its gate report. Kept until the approval
    /// arrives, the item completes or its turn ends; at most `max_open` at
    /// once, each from one line of at most the driver's line limit.
    file_changes: HashMap<(String, String), Vec<Value>>,

    /// Open dynamic tool calls, by call ID.
    calls: HashMap<String, OpenCall>,
    call_by_request: HashMap<RequestId, String>,
    /// Calls Codex cancelled, with their turn. Kept as long as `withdrawn`.
    cancelled: HashMap<String, String>,
}

impl CodexProtocol {
    /// A new state for an instance that will be opened with `handshake`, with
    /// at most `max_open` server requests open at once.
    pub fn new(handshake: Handshake, max_open: usize) -> Self {
        CodexProtocol {
            handshake,
            max_open,
            phase: Phase::New,
            next_id: 1,
            pending: HashMap::new(),
            thread: None,
            violated: None,
            input_closed: false,
            output_closed: false,
            exited: false,
            stopped: false,
            refusals: 0,
            prompt: None,
            prompt_turn: None,
            deferred: None,
            active: HashSet::new(),
            sent: HashSet::new(),
            gates: HashMap::new(),
            gate_by_request: HashMap::new(),
            asked: HashSet::new(),
            answered: HashMap::new(),
            withdrawn: HashMap::new(),
            file_changes: HashMap::new(),
            calls: HashMap::new(),
            call_by_request: HashMap::new(),
            cancelled: HashMap::new(),
        }
    }

    /// The current facts.
    pub fn status(&self) -> Status {
        Status {
            phase: self.phase.clone(),
            violated: self.violated.clone(),
            turn_running: self.turn_running(),
            turn_starting: self.prompt.is_some() && self.prompt_turn.is_none(),
            open_gates: self.gates.len(),
            open_calls: self.calls.len(),
            refusals: self.refusals,
            input_closed: self.input_closed,
            output_closed: self.output_closed,
            exited: self.exited,
        }
    }

    /// What a later instance needs to resume this one: the thread, once the
    /// handshake has opened it, or the thread this instance was asked to
    /// resume.
    pub fn saved_state(&self) -> Option<SavedState> {
        let resumed = match &self.handshake.open {
            ThreadOpen::Resume { thread_id } => Some(thread_id.clone()),
            ThreadOpen::Start => None,
        };
        self.thread
            .clone()
            .or(resumed)
            .map(|harness_session| SavedState { harness_session })
    }

    fn turn_running(&self) -> bool {
        self.prompt.is_some() || !self.active.is_empty()
    }

    fn open_requests(&self) -> usize {
        self.gates.len() + self.calls.len()
    }

    // ------------------------------------------------------------ writes

    fn writable(&self) -> Result<(), SendError> {
        if let Some(v) = &self.violated {
            return Err(SendError::Violated(v.clone()));
        }
        if self.input_closed || self.exited || self.stopped {
            return Err(SendError::Closed);
        }
        Ok(())
    }

    fn thread_id(&self) -> Result<String, SendError> {
        match (&self.phase, &self.thread) {
            (Phase::Ready, Some(t)) => Ok(t.clone()),
            (Phase::Failed(why), _) => Err(SendError::Violated(why.clone())),
            _ => Err(SendError::NotReady),
        }
    }

    fn request(&self, body: ClientRequest) -> ClientMessage {
        Request::new(self.next_id, body).into()
    }

    fn settings() -> ThreadSettings {
        ThreadSettings {
            approval_policy: Some(Some(AskForApproval::Mode(ApprovalMode::from(
                APPROVAL_POLICY,
            )))),
            sandbox: Some(Some(SandboxMode::from(SANDBOX))),
            ..ThreadSettings::default()
        }
    }

    fn instructions(&self) -> Extra {
        let mut extra = Extra::new();
        if let Some(i) = &self.handshake.developer_instructions {
            extra.insert("developerInstructions".into(), Value::String(i.clone()));
        }
        extra
    }

    fn prepare_step(&self, step: &Step) -> Result<ClientMessage, SendError> {
        let not_due = SendError::Unsupported("this handshake step is not due");
        Ok(match step {
            Step::Initialize => {
                if self.phase != Phase::New {
                    return Err(not_due);
                }
                let capabilities = if self.handshake.dynamic_tools.is_empty() {
                    None
                } else {
                    let mut c = Extra::new();
                    c.insert("experimentalApi".into(), Value::Bool(true));
                    Some(Some(c))
                };
                self.request(ClientRequest::Initialize(InitializeParams {
                    client_info: ClientInfo {
                        name: self.handshake.client_name.clone(),
                        version: self.handshake.client_version.clone(),
                        title: None,
                        extra: Extra::new(),
                    },
                    capabilities,
                    extra: Extra::new(),
                }))
            }
            Step::Initialized => {
                if self.phase != Phase::Answered {
                    return Err(not_due);
                }
                Notification::new(ClientNotification::Initialized(NoParams)).into()
            }
            Step::Thread => {
                if self.phase != Phase::Notified {
                    return Err(not_due);
                }
                match &self.handshake.open {
                    ThreadOpen::Start => {
                        let tools = &self.handshake.dynamic_tools;
                        let namespace = self.handshake.namespace.as_deref();
                        self.request(ClientRequest::ThreadStart(ThreadStartParams {
                            settings: Self::settings(),
                            ephemeral: None,
                            dynamic_tools: (!tools.is_empty())
                                .then(|| Some(dynamic_tools_value(namespace, tools))),
                            extra: self.instructions(),
                        }))
                    }
                    ThreadOpen::Resume { thread_id } => {
                        self.request(ClientRequest::ThreadResume(ThreadResumeParams {
                            thread_id: thread_id.clone(),
                            settings: Self::settings(),
                            extra: self.instructions(),
                        }))
                    }
                }
            }
            Step::Refuse { request, reason } => {
                ErrorResponse::refuse(request.clone(), reason).into()
            }
            Step::DeclineRepeat { request, kind } => decision(request.clone(), *kind, false).into(),
        })
    }

    fn prepare_kernel(&self, cmd: &Command) -> Result<ClientMessage, SendError> {
        let thread = self.thread_id()?;
        Ok(match cmd {
            Command::Prompt { input, parts } => {
                if self.turn_running() {
                    return Err(SendError::TurnRunning);
                }
                let input_items = self.frames(input, parts)?;
                self.turn_start(thread, input, input_items)
            }
            Command::Steer { input, turn, parts } => {
                let codex_turn = self.running_turn_of(turn)?;
                let input_items = self.frames(input, parts)?;
                self.turn_steer(thread, codex_turn, input, input_items)
            }
            Command::Interrupt { turn } => {
                let codex_turn = self.running_turn_of(turn)?;
                self.request(ClientRequest::TurnInterrupt(TurnInterruptParams {
                    thread_id: thread,
                    turn_id: codex_turn,
                    extra: Extra::new(),
                }))
            }
            Command::Answer {
                tool_call,
                route,
                allow,
                reason: _,
            } => {
                // Codex has no hook route: its hooks fail open (section 4.3).
                let open = match route {
                    GateRoute::Permission => self.gates.get(tool_call),
                    GateRoute::Hook => None,
                };
                let Some(open) = open else {
                    return Err(if self.withdrawn.contains_key(tool_call) {
                        SendError::Withdrawn(tool_call.clone())
                    } else {
                        SendError::UnknownCall(tool_call.clone())
                    });
                };
                // allow is accept and deny is decline; never acceptForSession,
                // an amendment or cancel (section 4.3). Codex's approval
                // answer has no reason member.
                decision(open.request.clone(), open.kind, *allow).into()
            }
            Command::InBandResult {
                call, ok, content, ..
            } => self.call_answer(call, content.clone(), *ok)?,
            Command::InBandUnknown { call } => {
                self.call_answer(call, UNKNOWN_OUTCOME.into(), false)?
            }
            Command::InBandNotRun { call, reason } => {
                self.call_answer(call, format!("Not run: {reason}"), false)?
            }
        })
    }

    fn prepare_rendered(&self, r: &Rendered) -> Result<ClientMessage, SendError> {
        let thread = self.thread_id()?;
        match r {
            Rendered::Prompt { input, frames } => {
                if self.turn_running() {
                    return Err(SendError::TurnRunning);
                }
                let input_items = self.items(input, frames)?;
                Ok(self.turn_start(thread, input, input_items))
            }
            Rendered::Steer { input, frames } => {
                let running = self.prompt.as_ref().ok_or(SendError::NoTurnRunning)?;
                let codex_turn = self.running_turn_of(running)?;
                let input_items = self.items(input, frames)?;
                Ok(self.turn_steer(thread, codex_turn, input, input_items))
            }
        }
    }

    fn turn_start(
        &self,
        thread: String,
        input: &InputId,
        input_items: Vec<UserInput>,
    ) -> ClientMessage {
        let mut p = TurnStartParams::new(thread, input_items);
        p.client_user_message_id = Some(Some(input.to_string()));
        self.request(ClientRequest::TurnStart(p))
    }

    fn turn_steer(
        &self,
        thread: String,
        codex_turn: String,
        input: &InputId,
        input_items: Vec<UserInput>,
    ) -> ClientMessage {
        self.request(ClientRequest::TurnSteer(TurnSteerParams {
            thread_id: thread,
            expected_turn_id: codex_turn,
            input: input_items,
            client_user_message_id: Some(Some(input.to_string())),
            extra: Extra::new(),
        }))
    }

    /// The input's frames, one text item each, in order.
    fn frames(
        &self,
        input: &InputId,
        parts: &[mitzo_harness::InputPart],
    ) -> Result<Vec<UserInput>, SendError> {
        self.unsent(input)?;
        let frames = frame::render(input, parts)
            .map_err(|e| SendError::InvalidInput(format!("input {input} cannot be framed: {e}")))?;
        Ok(frames.into_iter().map(UserInput::text).collect())
    }

    /// Frames the kernel rendered, one text item each, in order.
    fn items(&self, input: &InputId, frames: &[String]) -> Result<Vec<UserInput>, SendError> {
        self.unsent(input)?;
        if frames.is_empty() {
            return Err(SendError::InvalidInput(format!(
                "input {input} has no frames"
            )));
        }
        Ok(frames.iter().cloned().map(UserInput::text).collect())
    }

    fn unsent(&self, input: &InputId) -> Result<(), SendError> {
        if self.sent.contains(input) {
            return Err(SendError::InvalidInput(format!(
                "input {input} was already sent"
            )));
        }
        Ok(())
    }

    /// Codex's ID for the running turn that `turn` started, once the answer
    /// to its `turn/start` has paired them.
    fn running_turn_of(&self, turn: &InputId) -> Result<String, SendError> {
        match (&self.prompt, &self.prompt_turn) {
            (Some(p), Some(t)) if p == turn => Ok(t.clone()),
            _ => Err(SendError::NoTurnRunning),
        }
    }

    fn call_answer(&self, call: &str, text: String, ok: bool) -> Result<ClientMessage, SendError> {
        let Some(open) = self.calls.get(call) else {
            return Err(if self.cancelled.contains_key(call) {
                SendError::InBandCancelled(call.to_string())
            } else {
                SendError::UnknownCall(call.to_string())
            });
        };
        // The 0.171.0 shape; an error answer is `success: false`, so the
        // model sees the tool failed and the turn goes on (section 4.4).
        let result = DynamicToolCallResponse {
            content_items: vec![json!({"type": "inputText", "text": text})],
            success: ok,
            extra: Extra::new(),
        };
        Ok(Response::new(open.request.clone(), &result).into())
    }

    // ----------------------------------------------------------- reading

    fn violate(&mut self, detail: String, out: &mut VecDeque<Fact>) {
        if self.violated.is_none() {
            self.violated = Some(detail.clone());
        }
        out.push_back(Fact::Event(Event::Invalid { detail }));
    }

    fn fail(&mut self, step: &str, why: String, out: &mut VecDeque<Fact>) {
        let detail = format!("the launch handshake failed at {step}: {why}");
        self.phase = Phase::Failed(detail.clone());
        self.violate(detail, out);
    }

    fn report_exit(&mut self, out: &mut VecDeque<Fact>) {
        if !self.exited {
            self.exited = true;
            out.push_back(Fact::Event(Event::Exited));
        }
    }

    /// Whether a message naming `thread` is about another thread than ours.
    fn foreign(&self, thread: &str) -> bool {
        self.thread.as_deref().is_some_and(|t| t != thread)
    }

    fn on_response(
        &mut self,
        id: RequestId,
        result: Result<Value, RpcError>,
        out: &mut VecDeque<Fact>,
    ) {
        let pending = match &id {
            RequestId::Integer(n) => self.pending.remove(n),
            RequestId::String(_) => None,
        };
        let Some(pending) = pending else {
            return self.violate(
                format!("Codex answered request {id}, which the adapter did not send or which was already answered"),
                out,
            );
        };
        match pending {
            Pending::Initialize => match result {
                Ok(v) => match serde_json::from_value::<InitializeResponse>(v) {
                    Ok(_) => {
                        self.phase = Phase::Answered;
                        out.push_back(Fact::Write(Step::Initialized));
                    }
                    Err(e) => self.fail(
                        "initialize",
                        format!("its answer does not decode: {e}"),
                        out,
                    ),
                },
                Err(e) => self.fail("initialize", refused(&e), out),
            },
            Pending::Thread => self.on_thread_reply(result, out),
            Pending::Prompt(input) => self.on_prompt_reply(input, result, out),
            Pending::Steer(input) => match result {
                Ok(v) => match serde_json::from_value::<TurnSteerResponse>(v) {
                    // The answer names the running turn; the steer is queued
                    // in it (section 4.5).
                    Ok(_) => out.push_back(Fact::Event(Event::Input {
                        input,
                        state: InputState::Queued,
                    })),
                    Err(e) => self.violate(
                        format!("the answer to turn/steer does not decode: {e}"),
                        out,
                    ),
                },
                // A stale turn, or no turn: positive evidence it will not run.
                Err(_) => out.push_back(Fact::Event(Event::Input {
                    input,
                    state: InputState::Refused,
                })),
            },
            // The answer to turn/interrupt is empty; the turn's own
            // `turn/completed` reports the interrupt. An error answer (no
            // turn to interrupt) changes nothing.
            Pending::Interrupt => {}
        }
    }

    fn on_thread_reply(&mut self, result: Result<Value, RpcError>, out: &mut VecDeque<Fact>) {
        let step = match &self.handshake.open {
            ThreadOpen::Start => "thread/start",
            ThreadOpen::Resume { .. } => "thread/resume",
        };
        let reply = match result {
            Ok(v) => match serde_json::from_value::<ThreadResponse>(v) {
                Ok(r) => r,
                Err(e) => return self.fail(step, format!("its answer does not decode: {e}"), out),
            },
            Err(e) => return self.fail(step, refused(&e), out),
        };
        // Rule 9: the settings sent are compared with what this same reply
        // reports. Any difference means the handshake did not complete.
        let mut differs = Vec::new();
        if reply.approval_policy != AskForApproval::Mode(ApprovalMode::from(APPROVAL_POLICY)) {
            let got = serde_json::to_value(&reply.approval_policy).unwrap_or(Value::Null);
            differs.push(format!(
                "approvalPolicy is {got}, but {APPROVAL_POLICY:?} was sent"
            ));
        }
        if reply.sandbox.get("type").and_then(Value::as_str) != Some(SANDBOX_REPLY) {
            differs.push(format!(
                "sandbox is {}, but {SANDBOX:?} was sent",
                reply.sandbox
            ));
        }
        if reply.approvals_reviewer.as_str() != Some(APPROVALS_REVIEWER) {
            differs.push(format!(
                "approvalsReviewer is {}, but {APPROVALS_REVIEWER:?} is required",
                reply.approvals_reviewer
            ));
        }
        if let ThreadOpen::Resume { thread_id } = &self.handshake.open
            && reply.thread.id != *thread_id
        {
            differs.push(format!(
                "the thread resumed is {:?}, not the one asked for",
                reply.thread.id
            ));
        }
        if !differs.is_empty() {
            return self.fail(step, differs.join("; "), out);
        }
        self.thread = Some(reply.thread.id);
        self.phase = Phase::Ready;
        out.push_back(Fact::Event(Event::Ready));
    }

    fn on_prompt_reply(
        &mut self,
        input: InputId,
        result: Result<Value, RpcError>,
        out: &mut VecDeque<Fact>,
    ) {
        let ours = self.prompt.as_ref() == Some(&input);
        match result {
            Ok(v) => {
                let turn = match serde_json::from_value::<TurnStartResponse>(v) {
                    Ok(r) => r.turn.id,
                    Err(e) => {
                        return self.violate(
                            format!("the answer to turn/start does not decode: {e}"),
                            out,
                        );
                    }
                };
                if !ours {
                    return;
                }
                match self.deferred.take() {
                    // The turn ended before its answer arrived.
                    Some((ended, is_error)) if ended == turn => {
                        self.prompt = None;
                        out.push_back(Fact::Event(Event::TurnResult {
                            input: Some(input),
                            is_error,
                        }));
                    }
                    other => {
                        if let Some((_, is_error)) = other {
                            out.push_back(Fact::Event(Event::TurnResult {
                                input: None,
                                is_error,
                            }));
                        }
                        self.prompt_turn = Some(turn);
                    }
                }
            }
            Err(_) => {
                if ours {
                    self.prompt = None;
                    self.prompt_turn = None;
                }
                out.push_back(Fact::Event(Event::Input {
                    input,
                    state: InputState::Refused,
                }));
                if let Some((_, is_error)) = self.deferred.take() {
                    out.push_back(Fact::Event(Event::TurnResult {
                        input: None,
                        is_error,
                    }));
                }
            }
        }
    }

    /// Whether a server request about `thread` may be acted on: only after
    /// the handshake, and only for our thread.
    fn request_allowed(&mut self, method: &str, thread: &str, out: &mut VecDeque<Fact>) -> bool {
        if self.phase != Phase::Ready {
            self.violate(
                format!("Codex sent {method} before the thread was opened"),
                out,
            );
            false
        } else if self.foreign(thread) {
            self.violate(format!("Codex sent {method} for another thread"), out);
            false
        } else {
            true
        }
    }

    fn on_request(&mut self, r: Request<ServerRequest>, out: &mut VecDeque<Fact>) {
        let id = r.id;
        if self.gate_by_request.contains_key(&id) || self.call_by_request.contains_key(&id) {
            return self.violate(format!("Codex reused request {id} while it was open"), out);
        }
        match r.body {
            ServerRequest::CommandExecutionApproval(p) => {
                let args = args_of(serde_json::to_value(&p));
                let (thread, turn, item) = (p.thread_id, p.turn_id, p.item_id);
                self.approval(id, ApprovalKind::Command, &thread, turn, item, args, out);
            }
            ServerRequest::FileChangeApproval(p) => {
                let params = args_of(serde_json::to_value(&p));
                let (thread, turn, item) = (p.thread_id, p.turn_id, p.item_id);
                let changes = self.file_changes.remove(&(turn.clone(), item.clone()));
                let args = with_changes(params, changes);
                self.approval(id, ApprovalKind::FileChange, &thread, turn, item, args, out);
            }
            ServerRequest::DynamicToolCall(p) => {
                if !self.request_allowed("item/tool/call", &p.thread_id, out) {
                    return;
                }
                let namespace = p.namespace.flatten();
                if namespace != self.handshake.namespace {
                    return self.violate(
                        format!(
                            "Codex called tool {:?} in namespace {namespace:?}, but the session's tools are in {:?}",
                            p.tool, self.handshake.namespace
                        ),
                        out,
                    );
                }
                if self.calls.contains_key(&p.call_id) {
                    return self.violate(
                        format!(
                            "Codex called tool call {:?} again while it was open",
                            p.call_id
                        ),
                        out,
                    );
                }
                if self.open_requests() >= self.max_open {
                    return self.violate(
                        format!("more than {} server requests open at once", self.max_open),
                        out,
                    );
                }
                // No approval precedes a dynamic tool call; the call is the
                // proposal, keyed on the ID Codex gives it (section 4.4).
                self.calls.insert(
                    p.call_id.clone(),
                    OpenCall {
                        request: id.clone(),
                        turn: p.turn_id,
                    },
                );
                self.call_by_request.insert(id, p.call_id.clone());
                out.push_back(Fact::Event(Event::InBand {
                    call: p.call_id,
                    tool: p.tool,
                    args: p.arguments,
                }));
            }
            // Rule 8: requests the manifest does not provide for get a typed
            // refusal (section 4.1).
            ServerRequest::PermissionsApproval(_)
            | ServerRequest::ToolRequestUserInput(_)
            | ServerRequest::ChatgptAuthTokensRefresh(_)
            | ServerRequest::ApplyPatchApproval(_)
            | ServerRequest::ExecCommandApproval(_)
            | ServerRequest::Named { .. } => {
                let method = mitzo_codex_protocol::MethodUnion::method(&r.body).to_string();
                self.refusals += 1;
                // TODO(harness design section 3.3): the seam has no event for
                // a request the adapter refused by rule 8; it is counted in
                // `Status::refusals` and written, and the kernel sees nothing.
                out.push_back(Fact::Write(Step::Refuse {
                    request: id,
                    reason: format!("{method} is not provided for by this session's manifest"),
                }));
            }
            // No MCP server is configured and the client does not opt into
            // attestation, so these cannot arrive from a conforming Codex.
            ServerRequest::McpServerElicitation(_) | ServerRequest::AttestationGenerate(_) => {
                let method = mitzo_codex_protocol::MethodUnion::method(&r.body).to_string();
                self.violate(
                    format!("Codex sent {method}, which this session never enables"),
                    out,
                );
            }
            ServerRequest::Unknown { method, .. } => self.violate(
                format!("Codex sent a request outside the pinned protocol: {method}"),
                out,
            ),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the approval's own fields, read once from either approval type"
    )]
    fn approval(
        &mut self,
        id: RequestId,
        kind: ApprovalKind,
        thread: &str,
        turn: String,
        item: String,
        args: Value,
        out: &mut VecDeque<Fact>,
    ) {
        let method = match kind {
            ApprovalKind::Command => "item/commandExecution/requestApproval",
            ApprovalKind::FileChange => "item/fileChange/requestApproval",
        };
        if !self.request_allowed(method, thread, out) {
            return;
        }
        if !self.asked.insert((turn.clone(), item.clone())) {
            // A second approval for one item: Codex's shell bridge can ask
            // for sub-commands separately (section 4.3). A repeat under row
            // 1b, and denied.
            // TODO(harness design section 4.3, row 1b): the seam has no event
            // for a repeated gate report; the adapter declines it itself, so
            // it can never run, and the kernel sees only the first report.
            out.push_back(Fact::Write(Step::DeclineRepeat { request: id, kind }));
            return;
        }
        if self.open_requests() >= self.max_open {
            return self.violate(
                format!("more than {} server requests open at once", self.max_open),
                out,
            );
        }
        self.gates.insert(
            item.clone(),
            OpenGate {
                request: id.clone(),
                kind,
                turn,
            },
        );
        self.gate_by_request.insert(id, item.clone());
        out.push_back(Fact::Event(Event::Gate {
            route: GateRoute::Permission,
            tool_call: item,
            tool: kind.tool().into(),
            args,
        }));
    }

    fn on_notification(&mut self, body: ServerNotification, out: &mut VecDeque<Fact>) {
        match body {
            ServerNotification::Error(n) => {
                if self.foreign(&n.thread_id) {
                    return self.violate("Codex reported an error on another thread".into(), out);
                }
                // TODO(harness design section 3.3): the seam has no error
                // event. A failed model request that Codex does not retry
                // fails the turn, which `turn/completed` reports as
                // `TurnResult { is_error: true }`; the error's text is
                // display-only content.
                let retry = if n.will_retry {
                    " (Codex will retry)"
                } else {
                    ""
                };
                out.push_back(Fact::Event(Event::Content {
                    kind: ContentKind::Output,
                    text: format!("Codex reported an error{retry}: {}", n.error.message),
                }));
            }
            ServerNotification::ThreadStarted(_) => {}
            ServerNotification::ThreadStatusChanged(n) => {
                if self.foreign(&n.thread_id) {
                    self.violate("Codex reported the status of another thread".into(), out);
                }
                // TODO(harness design section 3.3): the seam has no thread
                // status event. Idle and active are implied by the turn
                // events; a system error is followed by `error` and a failed
                // turn (fixture `api_error`). Display-only here.
            }
            ServerNotification::ThreadClosed(n) => {
                if self.foreign(&n.thread_id) {
                    return self.violate("Codex closed another thread".into(), out);
                }
                // The instance can take nothing more: its channel closed.
                self.report_exit(out);
            }
            ServerNotification::TurnStarted(n) => self.on_turn_started(n, out),
            ServerNotification::TurnCompleted(n) => self.on_turn_completed(n, out),
            ServerNotification::ItemStarted(n) => self.on_item_started(n, out),
            ServerNotification::ItemCompleted(n) => self.on_item_completed(n, out),
            ServerNotification::ServerRequestResolved(n) => {
                if self.foreign(&n.thread_id) {
                    return self.violate("Codex resolved a request of another thread".into(), out);
                }
                self.on_resolved(&n.request_id, out);
            }
            // Codex's hooks fail open and none is configured (section 4.3);
            // what they report is display-only.
            ServerNotification::HookStarted(_) | ServerNotification::HookCompleted(_) => {}
            // On the closed list and not acted on: display-only (rule 5).
            ServerNotification::Named { .. } => {}
            ServerNotification::Unknown { method, .. } => self.violate(
                format!("Codex sent a notification outside the pinned protocol: {method}"),
                out,
            ),
        }
    }

    fn on_turn_started(&mut self, n: TurnNotification, out: &mut VecDeque<Fact>) {
        if self.foreign(&n.thread_id) {
            return self.violate("Codex started a turn on another thread".into(), out);
        }
        // Reported whether or not it is the prompt's: a turn Codex began
        // unasked is reported, not suppressed (rule 7). Its result names no
        // input.
        if self.active.insert(n.turn.id) {
            out.push_back(Fact::Event(Event::TurnAnnounced));
        }
    }

    fn on_turn_completed(&mut self, n: TurnNotification, out: &mut VecDeque<Fact>) {
        if self.foreign(&n.thread_id) {
            return self.violate("Codex ended a turn on another thread".into(), out);
        }
        let turn = n.turn.id;
        self.active.remove(&turn);
        self.asked.retain(|(t, _)| *t != turn);
        self.file_changes.retain(|(t, _), _| *t != turn);
        // Kept while their turn runs and until another turn ends after it: the
        // kernel may still answer what this turn dropped, and an item of it
        // can end after the turn does.
        let active = &self.active;
        self.withdrawn
            .retain(|_, t| *t == turn || active.contains(t));
        self.cancelled
            .retain(|_, t| *t == turn || active.contains(t));
        self.drop_open(&turn, out);
        // `is_error` is "status is not completed": interrupted and failed.
        let is_error = n.turn.status != TurnStatus::Completed;
        if self.prompt_turn.as_ref() == Some(&turn) {
            self.prompt_turn = None;
            let input = self.prompt.take();
            out.push_back(Fact::Event(Event::TurnResult { input, is_error }));
        } else if self.prompt.is_some() && self.prompt_turn.is_none() && self.deferred.is_none() {
            // Our turn/start is unanswered, so whether this turn was ours is
            // not known yet: held until the answer pairs them.
            self.deferred = Some((turn, is_error));
        } else {
            out.push_back(Fact::Event(Event::TurnResult {
                input: None,
                is_error,
            }));
        }
    }

    /// Reports every approval and in-band call of `turn` that is still open as
    /// withdrawn. The turn is over, so the model has been told, or will be,
    /// that they did not happen, and an answer now could only act behind its
    /// back. Codex says so itself for an approval, but after the turn's end;
    /// for an in-band call it sends only a failed item, also after it
    /// \[observed\].
    fn drop_open(&mut self, turn: &str, out: &mut VecDeque<Fact>) {
        let open = |t: &String| t == turn;
        let mut gates: Vec<String> = (self.gates.iter())
            .filter(|(_, g)| open(&g.turn))
            .map(|(item, _)| item.clone())
            .collect();
        let mut calls: Vec<String> = (self.calls.iter())
            .filter(|(_, c)| open(&c.turn))
            .map(|(call, _)| call.clone())
            .collect();
        gates.sort();
        calls.sort();
        for item in gates {
            self.withdraw_gate(item, out);
        }
        for call in calls {
            self.cancel_call(call, out);
        }
    }

    /// Reports an open approval as withdrawn. One that is not open is left
    /// alone.
    fn withdraw_gate(&mut self, item: String, out: &mut VecDeque<Fact>) {
        if let Some(g) = self.gates.remove(&item) {
            self.gate_by_request.remove(&g.request);
            self.withdrawn.insert(item.clone(), g.turn);
            out.push_back(Fact::Event(Event::Withdraw {
                tool_call: item,
                route: GateRoute::Permission,
            }));
        }
    }

    /// Reports an open in-band call as cancelled. One that is not open is
    /// left alone.
    fn cancel_call(&mut self, call: String, out: &mut VecDeque<Fact>) {
        if let Some(c) = self.calls.remove(&call) {
            self.call_by_request.remove(&c.request);
            self.cancelled.insert(call.clone(), c.turn);
            out.push_back(Fact::Event(Event::InBandCancelled { call }));
        }
    }

    fn on_item_started(&mut self, n: ItemStartedNotification, out: &mut VecDeque<Fact>) {
        if self.foreign(&n.thread_id) {
            return self.violate("Codex started an item on another thread".into(), out);
        }
        // TODO(harness design section 3.3): the seam has no event for a tool
        // starting. A file change's paths and diffs are kept for its gate
        // report, since its approval comes after this and carries none.
        if let ThreadItem::FileChange(f) = n.item {
            let key = (n.turn_id, f.id);
            if !self.file_changes.contains_key(&key) && self.file_changes.len() >= self.max_open {
                return self.violate(
                    format!(
                        "more than {} file changes started and not yet asked about",
                        self.max_open
                    ),
                    out,
                );
            }
            self.file_changes.insert(key, f.changes);
        }
    }

    fn on_item_completed(&mut self, n: ItemCompletedNotification, out: &mut VecDeque<Fact>) {
        if self.foreign(&n.thread_id) {
            return self.violate("Codex completed an item on another thread".into(), out);
        }
        let turn = n.turn_id;
        let (kind, item, status, is_error, content) = match n.item {
            ThreadItem::CommandExecution(c) => {
                let failed_exit = matches!(c.exit_code, Some(Some(code)) if code != 0);
                let is_error = c.status != ItemStatus::Completed || failed_exit;
                let content = c.aggregated_output.flatten().unwrap_or_default();
                (ApprovalKind::Command, c.id, c.status, is_error, content)
            }
            ThreadItem::FileChange(f) => {
                self.file_changes.remove(&(turn.clone(), f.id.clone()));
                let is_error = f.status != ItemStatus::Completed;
                let content = Value::Array(f.changes).to_string();
                (ApprovalKind::FileChange, f.id, f.status, is_error, content)
            }
            ThreadItem::AgentMessage(m) => {
                if !m.text.is_empty() {
                    out.push_back(Fact::Event(Event::Content {
                        kind: ContentKind::Output,
                        text: m.text,
                    }));
                }
                return;
            }
            // No MCP server is ever configured, so an MCP tool call that
            // completed ran with no gate at all.
            ThreadItem::McpToolCall(m) => {
                return self.violate(
                    format!(
                        "an mcpToolCall item {:?} ({} on {}) ended {}, but no MCP server is configured",
                        m.id,
                        m.tool,
                        m.server,
                        m.status.as_str()
                    ),
                    out,
                );
            }
            ThreadItem::Unknown(m) => {
                let ty = m.get(ThreadItem::TAG).and_then(Value::as_str);
                let detail = match ty {
                    Some(t) if DISPLAY_ITEMS.contains(&t) => return,
                    Some(t) if TOOL_RUN_ITEMS.contains(&t) => {
                        format!("a {t} item ran, which this session never enables")
                    }
                    Some(t) => format!("Codex completed an item outside the pinned protocol: {t}"),
                    None => "Codex completed an item with no type".into(),
                };
                return self.violate(detail, out);
            }
            // The in-band result is the kernel's own answer. An item that
            // ends while its call is open got none: Codex dropped the call.
            ThreadItem::DynamicToolCall(c) => {
                if self.calls.get(&c.id).is_some_and(|open| open.turn == turn) {
                    self.cancel_call(c.id, out);
                }
                return;
            }
            // Display-only.
            ThreadItem::UserMessage(_) | ThreadItem::Reasoning(_) => return,
        };
        match self.answered.remove(&(turn.clone(), item.clone())) {
            // Reported as the tool's result only for a call answered accept:
            // a failed item after a decline or an error answer did not run
            // (section 4.3).
            Some(true) => out.push_back(Fact::Event(Event::ToolResult {
                tool_call: item,
                is_error,
                uncertain: false,
                content,
            })),
            Some(false) => {}
            None => {
                // Never accepted. Under `untrusted` every command and patch
                // asks first, so one that ran without an accepted approval
                // passed the gate by some other route (a rules file, section
                // 4.8). A failed item whose approval in this turn is open or
                // was withdrawn is the interrupt's doing. Only `declined`
                // says it did not run; any other status (one outside the
                // pinned set included) fails closed: it may have run.
                let asked = self.gates.get(&item).is_some_and(|g| g.turn == turn)
                    || self.withdrawn.get(&item) == Some(&turn);
                let ran = match status {
                    ItemStatus::Declined => false,
                    ItemStatus::Failed => !asked,
                    _ => true,
                };
                if ran {
                    self.violate(
                        format!(
                            "a {} item {item:?} ended {} with no accepted approval",
                            kind.tool(),
                            status.as_str()
                        ),
                        out,
                    );
                }
            }
        }
    }

    fn on_resolved(&mut self, request: &RequestId, out: &mut VecDeque<Fact>) {
        // Resolved after the adapter answered: nothing to report. Resolved
        // while unanswered: Codex withdrew it.
        if let Some(item) = self.gate_by_request.get(request).cloned() {
            self.withdraw_gate(item, out);
        } else if let Some(call) = self.call_by_request.get(request).cloned() {
            self.cancel_call(call, out);
        }
    }
}

/// The answer to an approval: `accept` or `decline`, nothing else.
fn decision(request: RequestId, kind: ApprovalKind, accept: bool) -> Response {
    match kind {
        ApprovalKind::Command => Response::new(
            request,
            &CommandExecutionRequestApprovalResponse::new(if accept {
                CommandExecutionApprovalDecision::Accept
            } else {
                CommandExecutionApprovalDecision::Decline
            }),
        ),
        ApprovalKind::FileChange => Response::new(
            request,
            &FileChangeRequestApprovalResponse {
                decision: if accept {
                    FileChangeApprovalDecision::Accept
                } else {
                    FileChangeApprovalDecision::Decline
                },
                extra: Extra::new(),
            },
        ),
    }
}

/// An approval's params as the gate report's arguments: what it asks, with
/// Codex's identifiers taken out (rule 2).
fn args_of(params: Result<Value, serde_json::Error>) -> Value {
    match params {
        Ok(Value::Object(mut m)) => {
            for k in ["threadId", "turnId", "itemId"] {
                m.remove(k);
            }
            Value::Object(m)
        }
        _ => Value::Null,
    }
}

/// A file change approval's gate arguments: its params (`params`, from
/// [`args_of`]) and the item's `changes` as its `item/started` reported them,
/// each with its `path`, `kind` and `diff`. The approval itself names no
/// file.
///
/// With no `item/started` recorded for the item, the paths are unknown, and
/// the arguments say so explicitly: `changes` is `null` and [`PATHS_UNKNOWN`]
/// is `true`. The gate is still reported, not declined here: what an
/// approval of unknown paths gets is the kernel's decision (rule 1).
fn with_changes(params: Value, changes: Option<Vec<Value>>) -> Value {
    let mut m = match params {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    match changes {
        Some(c) => {
            m.insert("changes".into(), Value::Array(c));
        }
        None => {
            m.insert("changes".into(), Value::Null);
            m.insert(PATHS_UNKNOWN.into(), Value::Bool(true));
        }
    }
    Value::Object(m)
}

fn refused(e: &RpcError) -> String {
    format!("Codex answered with error {}: {}", e.code, e.message)
}

impl Protocol for CodexProtocol {
    type Codec = CodexCodec;
    type Command = CodexCommand;
    type Event = Fact;
    type Receipt = ();
    type Error = CommandError;

    fn prepare(&self, cmd: &CodexCommand) -> Result<ClientMessage, CommandError> {
        self.writable()?;
        Ok(match cmd {
            CodexCommand::Step(s) => self.prepare_step(s)?,
            CodexCommand::Kernel(c) => self.prepare_kernel(c)?,
            CodexCommand::Rendered(r) => self.prepare_rendered(r)?,
        })
    }

    fn commit(&mut self, cmd: CodexCommand, out: &mut VecDeque<Fact>) {
        let id = self.next_id;
        let sent = |p: &mut Self, what: Pending| {
            p.pending.insert(id, what);
            p.next_id += 1;
        };
        match cmd {
            CodexCommand::Step(Step::Initialize) => {
                sent(self, Pending::Initialize);
                self.phase = Phase::Initializing;
            }
            CodexCommand::Step(Step::Initialized) => {
                self.phase = Phase::Notified;
                out.push_back(Fact::Write(Step::Thread));
            }
            CodexCommand::Step(Step::Thread) => {
                sent(self, Pending::Thread);
                self.phase = Phase::Opening;
            }
            CodexCommand::Step(Step::Refuse { .. } | Step::DeclineRepeat { .. }) => {}
            CodexCommand::Kernel(Command::Prompt { input, .. })
            | CodexCommand::Rendered(Rendered::Prompt { input, .. }) => {
                sent(self, Pending::Prompt(input.clone()));
                self.sent.insert(input.clone());
                self.prompt = Some(input);
                self.prompt_turn = None;
            }
            CodexCommand::Kernel(Command::Steer { input, .. })
            | CodexCommand::Rendered(Rendered::Steer { input, .. }) => {
                sent(self, Pending::Steer(input.clone()));
                self.sent.insert(input);
            }
            CodexCommand::Kernel(Command::Interrupt { .. }) => sent(self, Pending::Interrupt),
            CodexCommand::Kernel(Command::Answer {
                tool_call, allow, ..
            }) => {
                if let Some(g) = self.gates.remove(&tool_call) {
                    self.gate_by_request.remove(&g.request);
                    self.answered.insert((g.turn, tool_call), allow);
                }
            }
            CodexCommand::Kernel(
                Command::InBandResult { call, .. }
                | Command::InBandUnknown { call }
                | Command::InBandNotRun { call, .. },
            ) => {
                if let Some(c) = self.calls.remove(&call) {
                    self.call_by_request.remove(&c.request);
                }
            }
        }
    }

    fn on_output(&mut self, msg: ServerMessage, out: &mut VecDeque<Fact>) {
        match msg {
            Message::Response(r) => self.on_response(r.id, Ok(r.result), out),
            Message::Error(e) => self.on_response(e.id, Err(e.error), out),
            Message::Request(r) => self.on_request(r, out),
            Message::Notification(n) => self.on_notification(n.body, out),
        }
    }

    fn on_violation(
        &mut self,
        violation: Violation<mitzo_codex_protocol::DecodeError>,
        out: &mut VecDeque<Fact>,
    ) {
        let detail = match violation {
            Violation::Undecodable(e) => {
                format!("Codex wrote a line that is not a protocol message: {e}")
            }
            Violation::LineTooLong { limit } => {
                format!("Codex wrote a line longer than {limit} bytes")
            }
            Violation::NotUtf8 => "Codex wrote a line that is not UTF-8".into(),
            Violation::ReadFailed(e) => format!("reading Codex's output failed: {e}"),
            Violation::WriteUncertain(e) => {
                format!("whether a line reached Codex is unknown: {e}")
            }
        };
        self.violate(detail, out);
    }

    fn input_closed(&mut self) {
        self.input_closed = true;
    }

    fn output_closed(&mut self, out: &mut VecDeque<Fact>) {
        self.output_closed = true;
        self.report_exit(out);
    }

    fn exited(&mut self, _exit: ProcessExit, out: &mut VecDeque<Fact>) {
        self.report_exit(out);
    }

    fn stopped(&mut self, _exit: Option<ProcessExit>) {
        self.stopped = true;
    }
}

#[cfg(test)]
mod tests;
