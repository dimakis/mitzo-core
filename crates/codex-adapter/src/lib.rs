//! # mitzo-codex-adapter: one Codex process, as the seam's neutral events
//!
//! Drives a Codex CLI [`CODEX_CLI_VERSION`] `codex app-server` process over
//! stdio, with the codec in [`mitzo_codex_protocol`], and reports what
//! happened as [`mitzo_harness::Event`]s, taking [`mitzo_harness::Command`]s.
//! The design is the harness design's sections 3.3, 3.5 and 4.
//!
//! The adapter reports facts and executes commands; it decides nothing.
//! Whether a tool may run, what an interrupt means for the session, and what
//! to do after an exit, a violation or a failed launch are the kernel's.
//!
//! ## Layers
//!
//! - [`CodexCodec`]: Codex's lines for the shared stdio driver. Only whole
//!   typed lines that decode back to themselves reach the pipe.
//! - [`CodexProtocol`]: the protocol state with no I/O, implementing the
//!   driver's [`mitzo_harness::driver::Protocol`]. It holds every pairing of
//!   a Codex identifier with the kernel's, each made from a request and its
//!   own response. Fixture replays drive it directly.
//! - [`CodexAdapter`]: the same state over real pipes, through
//!   [`mitzo_harness::driver::Driver`] (nothing of the driver is copied
//!   here), and [`mitzo_harness::HarnessAdapter`] over it.
//! - [`Codex`] ([`launch`]): the launch plan, the seam's
//!   [`mitzo_harness::HarnessLauncher`] for Codex (harness design section
//!   4.2), and its [`DESCRIPTOR`].
//! - `mitzo-fake-codex`: a scripted stand-in for `codex app-server`, for
//!   tests.
//!
//! ## The handshake
//!
//! `initialize` (opting into the experimental API when there are dynamic
//! tools, which need it), `initialized`, then `thread/start` or
//! `thread/resume` with the gate settings: approval policy
//! [`APPROVAL_POLICY`], sandbox [`SANDBOX`], the session's developer
//! instructions, and the dynamic tools (start only). The reply's approval
//! policy and sandbox are checked, and its approvals reviewer must be
//! [`APPROVALS_REVIEWER`] (checked, not sent: no capture sent it). A
//! difference fails the handshake, which is
//! reported as [`mitzo_harness::Event::Invalid`] naming the step and what
//! differed, never as `Ready` (rule 9). There is no resume by thread ID
//! alone (section 4.6).
//!
//! ## What Codex says, and what the adapter reports
//!
//! | Codex 0.171.0 | Reported as |
//! |---|---|
//! | the answer to the thread request, settings as sent | `Ready` |
//! | `item/commandExecution/requestApproval`, `item/fileChange/requestApproval` | `Gate { route: Permission }`, keyed on the item ID; tool [`TOOL_COMMAND`] or [`TOOL_FILE_CHANGE`] |
//! | `item/started` of a file change | nothing; its `changes` (path, kind, diff) are kept for its approval's `Gate` args, and an approval with none recorded says [`PATHS_UNKNOWN`] |
//! | a second approval for the same item in a turn | declined by the adapter, not reported (row 1b; see the TODO) |
//! | `item/tool/call` | `InBand`, keyed on its `callId` |
//! | `item/completed` of a command or patch answered `accept` | `ToolResult` |
//! | `item/completed` of one never accepted, unless its status says it did not run (`declined`, or `failed` with its approval in that turn open or withdrawn); any other status, one outside the pinned set included, may have run | `Invalid` (it passed the gate some other way) |
//! | `item/completed` of an MCP tool call or another tool-run item type, or of an item type outside the pinned schema | `Invalid` |
//! | `item/completed` of an agent message | `Content` |
//! | `serverRequest/resolved` for an unanswered approval / call | `Withdraw` / `InBandCancelled` |
//! | `turn/started` | `TurnAnnounced`, also for a turn Codex began unasked (rule 7) |
//! | `turn/completed` | `TurnResult`, its input from the `turn/start` pairing (none for a turn Codex began); `is_error` unless `completed` |
//! | the answer to `turn/steer` / its error | `Input { Queued }` / `Input { Refused }` |
//! | an error answer to `turn/start` | `Input { Refused }` |
//! | `error` | `Content` (the turn's failure comes with `turn/completed`) |
//! | `thread/closed` | `Exited` |
//! | `thread/status/changed`, `hook/*`, and every other method on the closed list | display-only |
//! | `item/permissions/requestApproval`, `item/tool/requestUserInput`, `account/chatgptAuthTokens/refresh`, `applyPatchApproval`, `execCommandApproval` | a typed refusal (rule 8), counted in [`Status::refusals`] |
//! | `mcpServer/elicitation/request`, `attestation/generate` | `Invalid` |
//! | a method not on the closed list, a line that does not decode (not JSON) | `Invalid` (rule 5) |
//! | end of output, the process's exit | `Exited` (once) |
//!
//! | Command | Written as |
//! |---|---|
//! | `Prompt` | `turn/start` with the framed parts and the input ID as `clientUserMessageId`; refused [`mitzo_harness::SendError::TurnRunning`] while a turn runs |
//! | `Steer` | `turn/steer` naming the running turn's Codex ID |
//! | `Interrupt` | `turn/interrupt` |
//! | `Answer` | `accept` for allow, `decline` for deny; never `acceptForSession`, an amendment or `cancel`. An approval the kernel expires is answered with a deny, so `decline` (section 3.6) |
//! | `InBandResult`, `InBandUnknown`, `InBandNotRun` | the `item/tool/call` answer `{contentItems, success}`; `success: false` for an error |

mod adapter;
mod codec;
pub mod home;
pub mod launch;
pub mod protocol;

pub use adapter::{CodexAdapter, Config};
pub use codec::{CodexCodec, Line};
pub use launch::{Codex, DESCRIPTOR};
pub use mitzo_codex_protocol::CODEX_CLI_VERSION;
pub use protocol::{
    APPROVAL_POLICY, APPROVALS_REVIEWER, ApprovalKind, CodexCommand, CodexProtocol, CommandError,
    DynamicTool, Fact, Handshake, IN_BAND_NAMESPACE, PATHS_UNKNOWN, Phase, Rendered, SANDBOX,
    Status, Step, TOOL_COMMAND, TOOL_FILE_CHANGE, ThreadOpen,
};
