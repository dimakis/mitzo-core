//! # mitzo-harness: the harness seam
//!
//! The types every harness adapter, the kernel and the admission suites
//! share, so that the neutral command and event set exists once. A harness is
//! a coding-agent program the kernel runs as a session: Claude Code first,
//! Codex next.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`kind`] | Which harness, at which version and digest; what it can do ([`Capabilities`]); which model API it speaks; tool functions |
//! | [`launch`] | [`HarnessLauncher`]: turning the manifest's inputs into a [`LaunchPlan`] (argv, environment built from nothing, files for the private configuration directory, the tool table) |
//! | [`wire`] | [`Command`]s the kernel sends a harness instance and [`Event`]s the adapter reports, keyed by the harness's own tool-call IDs and the kernel's input IDs |
//! | [`frame`] | The kernel's frame around each input part: the one grammar, renderer and decoder, delimited by the input's random identifier |
//! | [`adapter`] | [`HarnessAdapter`]: one live instance over a [`Transport`] |
//! | [`driver`] | The stdio driver every adapter runs on: a bounded reader, a writer with a deadline, typed lines that decode back before they are written, and the exit poll, generic over a harness's [`driver::Codec`] and [`driver::Protocol`] |
//!
//! Adapters report facts and execute commands; they decide nothing. Whether a
//! tool may run, and what an event means for the session, is the kernel's
//! decision (kernel-v1 sections 2 and 3).
//!
//! Besides the types and traits, this crate holds the one harness-neutral
//! implementation every adapter shares, the [`driver`], and a plain child
//! process for tests ([`Transport::spawn`]). Each harness's codec, protocol
//! state and seam mapping live with its adapter; the test-only extension
//! used by the admission suites lives in `mitzo-admission`.

pub mod adapter;
pub mod driver;
pub mod frame;
pub mod kind;
pub mod launch;
pub mod wire;

pub use adapter::{
    Announced, Containment, HarnessAdapter, Limits, Process, ProcessExit, SendError, Stopped,
    Transport,
};
pub use kind::{
    Capabilities, HarnessDescriptor, HarnessIdentity, HarnessKind, ModelApi, ToolFunction,
};
pub use launch::{
    ADMITTED_HOLD, ConfigFile, FileRoot, HarnessLauncher, InBandTool, LaunchInputs, LaunchPlan,
    LoginMode, PlanError, Preparation, PrepareError, RelayDelivery, RelayEndpoint, SavedState,
    SessionDirs, ToolEntry,
};
pub use wire::{Command, ContentKind, Event, GateRoute, InputId, InputPart, InputState, Origin};
