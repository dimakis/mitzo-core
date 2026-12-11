//! Loading the captured fixtures (see `mitzo_protocol_support::fixtures`).

#![allow(dead_code)] // Each test binary uses part of this.

use std::path::PathBuf;

pub use mitzo_protocol_support::fixtures::Scenario;

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(mitzo_claude_protocol::CLAUDE_CODE_VERSION)
}

/// Every scenario, sorted by name.
pub fn scenarios() -> Vec<Scenario> {
    mitzo_protocol_support::fixtures::scenarios(&fixtures_dir())
}

pub fn load(name: &str) -> Scenario {
    mitzo_protocol_support::fixtures::load(&fixtures_dir(), name)
}
