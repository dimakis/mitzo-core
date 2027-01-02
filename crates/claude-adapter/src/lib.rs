//! # mitzo-claude-adapter: one Claude Code process, as typed events
//!
//! Drives a Claude Code [`CLAUDE_CODE_VERSION`] process over its stdio
//! stream-json protocol, with the codec in [`mitzo_claude_protocol`], and
//! reports what happened as [`Event`]s keyed by the protocol's own ids
//! (`tool_use_id`, control `request_id`) and the adapter's [`TurnId`]s.
//!
//! The adapter sits **below** the kernel's transition table. It reports facts
//! and executes the commands it is given; it decides nothing. Whether a tool
//! may run, what an interrupt means for the session, and what to do with a
//! process that exited or broke the protocol are the caller's decisions.
//!
//! ## Layers
//!
//! - [`protocol::Protocol`]: the protocol state with no I/O. Commands are
//!   checked ([`protocol::Protocol::prepare`]), written, then recorded
//!   ([`protocol::Protocol::commit`]); output messages become events
//!   ([`protocol::Protocol::on_output`]). Fixture replays drive it directly.
//! - [`Adapter`]: the same state over real pipes, with a bounded reader and
//!   writer and an exit poll. Those are the shared stdio driver,
//!   [`mitzo_harness::driver::Driver`], which this crate gives its codec
//!   ([`ClaudeCodec`]) and protocol state; nothing of the driver is copied
//!   here. Launch through the session harness with [`Transport::harness`],
//!   or a plain child with [`Transport::spawn`].
//! - [`claude_argv`]: the arguments the protocol needs.
//! - [`ClaudeSeam`]: [`mitzo_harness::HarnessAdapter`] over the [`Adapter`],
//!   in the seam's neutral commands and events.
//! - [`ClaudeCode`] ([`launch`]): the launch plan, the seam's
//!   [`mitzo_harness::HarnessLauncher`] for Claude Code, and its
//!   [`DESCRIPTOR`]. The admission suites test this launcher and this seam,
//!   and the kernel runs sessions with them.
//!
//! ## What 2.1.322 does, and how it is reported
//!
//! From the codec's fixtures (`crates/claude-protocol/fixtures/README.md`):
//!
//! | Behaviour | Reported as |
//! |---|---|
//! | `system/init` arrives at the start of every turn | [`Event::SessionInit`] per turn |
//! | An interrupt does not end the process; the turn ends `error_during_execution` and the next prompt runs | [`TurnOutcome::Interrupted`], and the process stays [`protocol::Lifecycle::Ready`] |
//! | An interrupted running tool's result says it "may have run in part or in full" | [`ToolOutcome::Uncertain`], never [`ToolOutcome::Failed`] |
//! | A pending `can_use_tool` is withdrawn with `control_cancel_request` | [`Event::RequestWithdrawn`]; the call's outcome is [`ToolOutcome::WithdrawnBeforeAnswer`] |
//! | A withdrawn `set_permission_mode` is still answered and applied | [`Event::Answered`] with `withdrawn: true` |
//! | A failed model request ends `success` with `is_error`, after a synthetic assistant message with `error` | [`TurnOutcome::ModelRequestFailed`]; outcomes never read the subtype alone |
//! | A 529 is retried after `system/api_retry` | [`Event::ApiRetry`] in the running turn |
//! | A compaction is reported as `system/compact_boundary` (the Agent SDK's shape; admission check `5.compaction` drives one, no codec fixture yet) | [`Event::Compacted`], in the running turn if one runs; it never starts a turn |
//! | A Bash command whose first part is `sleep N` with N of 25 or more, alone or chained (`sleep 30 && echo x`), is refused before it runs: its result is an error that starts `<tool_use_error>Blocked:` and points to `run_in_background` or a Monitor wait (seen in the real-CLI rows, 2.1.322) | [`ToolOutcome::Failed`]: nothing ran, so an interrupt that follows finds no running call |
//! | An input written with a `uuid` is reported `queued`, `started`, then `completed` or `cancelled` (`command_lifecycle`) | [`Event::InputState`], in stream order |
//! | A steer written while a tool runs joins that turn; one written while the reply streams runs after it as a turn of its own | [`Event::InputState`] `started` inside the turn, or with no turn running followed by a [`TurnOrigin::Unrequested`] turn whose result names the steer |
//! | A line on stdin that is not JSON ends the process | impossible by construction: only typed messages, re-decoded before writing, reach the pipe |
//!
//! ## Bounds
//!
//! Every wait takes a limit and every buffer has a size ([`Config`],
//! [`protocol::Limits`]). The reader stops reading when its queue is full,
//! so Claude Code waits rather than memory growing.

mod adapter;
mod args;
pub mod events;
pub mod launch;
pub mod process;
pub mod protocol;
mod seam;
mod wire;

pub use adapter::{Adapter, Config};
pub use args::{PROTOCOL_ARGS, claude_argv};
pub use events::{
    Event, HostAnswer, HostRequestKind, OpenTool, RefusalRoute, RequestId, ToolOutcome, TurnId,
    TurnOrigin, TurnOutcome, UncertainCause, UserContent, Violation,
};
pub use launch::{ClaudeCode, DESCRIPTOR};
pub use mitzo_claude_protocol::{CLAUDE_CODE_VERSION, CommandState};
pub use process::{Containment, HarnessStart, Process, ProcessExit, Stopped, Transport};
pub use protocol::{Command, CommandError, Lifecycle, Status};
pub use seam::ClaudeSeam;
pub use wire::{ClaudeCodec, Line};
