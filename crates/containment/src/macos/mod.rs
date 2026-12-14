//! The macOS backend: [`MacHost`], the gated launch and the start-up self-test.

mod launch;
mod selftest;
mod sys;

pub use launch::{
    AdmitError, ApplyMode, Boundary, Cleanup, Containment, EndError, Failpoint, GateExit,
    LaunchError, LaunchFailure, LaunchRequest, Session, StdioSpec,
};
pub use selftest::{Check, SelfTestConfig, SelfTestProof, SelfTestReport, self_test};
pub use sys::{MacHost, apply_profile, check_parts, self_is_sandboxed, wait_own_child};
