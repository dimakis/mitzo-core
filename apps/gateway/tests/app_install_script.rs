//! The application's installation script (`scripts/app-install/app-install.sh`,
//! the runbook `docs/install.md`) sets the gateway up on the owner's Mac. Its
//! own tests check its control flow and guards with stub binaries and a
//! throwaway home directory: the database socket and the gateway's address
//! are the ones the script fixes, the certificate verifies against its
//! constrained CA, the agents start and stop in order, uninstall moves only
//! what the script made, to the Trash, and the services process is added to an
//! installation that runs, and taken back, without touching the rest of it.
//! They need bash, python3, git and openssl, and write nothing outside a
//! temporary directory, which each test here makes and removes.

use std::path::Path;
use std::process::Command;

/// Runs one of the scripts that test it.
fn passes(name: &str) {
    let work = tempfile::tempdir().expect("a temporary directory");
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/app-install");
    let script = scripts.join(name);
    let out = Command::new("bash")
        .arg(&script)
        .arg(work.path())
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

#[test]
fn the_install_scripts_guards_and_order_hold() {
    passes("test-app-install.sh");
}

#[test]
fn the_services_are_added_and_taken_back() {
    passes("test-services.sh");
}
