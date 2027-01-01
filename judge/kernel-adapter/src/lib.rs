//! The judge's adapter for the real kernel.
//!
//! It takes the same steps as the reference model's adapter and writes its
//! answers in the same strings, so one scenario judges both. The kernel runs
//! in another process (`crates/kernel-seam`, or whatever command the caller
//! gives), and this crate holds everything around it: the storage, the clock,
//! the random source, the containment backend, the custodian, the scripted
//! harness and the scripted providers.
//!
//! - [`seam`] starts the process and speaks with it;
//! - [`store`] is the storage the kernel writes to, and `log` the judge's own
//!   reader of its bytes;
//! - `world` is the scripted parties and what they saw;
//! - `render` writes a durable record as the scenarios do;
//! - [`KernelAdapter`] performs the steps;
//! - [`states`] is the list of scenarios the kernel does not pass yet.
//!
//! `README.md` beside this crate is the design.

mod adapter;
mod log;
mod render;
pub mod seam;
pub mod states;
pub mod store;
mod world;

pub use adapter::KernelAdapter;
pub use seam::SeamCommand;
pub use states::{Finding, States};
