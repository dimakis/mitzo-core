//! The shadow-run setup script (`scripts/shadow-run/shadow-run.sh`, the
//! runbook `docs/shadow-run.md`) sets this client up on the owner's Mac. Its
//! own tests check its control flow and its guards with stub binaries and a
//! throwaway home directory: a failed check fails the dry run, uninstall
//! moves only a root the script marked, never the home directory or a
//! parent, and never drops a database. They need bash and python3, and touch
//! nothing outside a temporary directory.

use std::path::Path;
use std::process::Command;

#[test]
fn the_shadow_run_scripts_guards_and_failures_hold() {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/shadow-run/test-shadow-run.sh");
    let out = Command::new("bash")
        .arg(&script)
        .output()
        .expect("bash runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(text.contains("all passed"), "{text}");
}
