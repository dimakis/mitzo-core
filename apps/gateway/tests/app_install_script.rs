//! The application's installation script (`scripts/app-install/app-install.sh`,
//! the runbook `docs/install.md`) sets the gateway up on the owner's Mac. Its
//! own tests check its control flow and guards with stub binaries and a
//! throwaway home directory: the database socket and the gateway's address
//! are the ones the script fixes, the certificate verifies against its
//! constrained CA, the agents start and stop in order, and uninstall moves
//! only what the script made, to the Trash. They need bash, python3, git and
//! openssl, and write nothing outside a temporary directory, which this test
//! makes and removes.

use std::path::Path;
use std::process::Command;

#[test]
fn the_install_scripts_guards_and_order_hold() {
    let work = tempfile::tempdir().expect("a temporary directory");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/app-install/test-app-install.sh");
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
