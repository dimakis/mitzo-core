//! The executable reference model of the kernel's operation transition table
//! (kernel design note, section 3).
//!
//! [`model::Model`] is a pure state machine: no I/O, no threads and no clock
//! of its own. [`ModelAdapter`] drives it through the judge runner's
//! [`Adapter`](mitzo_judge_runner::Adapter) trait, so the same language-neutral
//! scenarios that will judge a kernel run against the model first. A scenario
//! the model fails is a scenario, or a model, that is wrong.
//!
//! [`Fault`] lists planted bugs: deliberately broken variants of the model
//! that the scenarios must catch.

pub mod adapter;
pub mod config;
pub mod fault;
pub mod model;
pub mod reserve;

pub use adapter::ModelAdapter;
pub use fault::Fault;
pub use reserve::Sizes;
