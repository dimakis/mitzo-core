//! The installation script's `services` step
//! (`scripts/app-install/app-install.sh`) with the built program. The script's
//! own tests put a stub in its place, so this is what says that the commands
//! the script gives are the program's, and that the program takes the
//! configuration the script writes. It needs bash and python3, and writes
//! nothing outside a temporary directory.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

/// What the step needs to find in a home directory: the root with its marker,
/// the programs, and a kernel and a gateway that are configured. The kernel's
/// program only makes credentials here.
fn installation(home: &Path) -> PathBuf {
    let root = home.join(".mitzo-app");
    for dir in ["bin", "kerneld", "gateway", "secrets"] {
        std::fs::create_dir_all(root.join(dir)).expect("a directory");
    }
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write");
    write(".mitzo-app-root", "mitzo-app-root v1\n");
    write(
        "bin/mitzo-kerneld",
        "#!/bin/sh\necho 'credential 1'\necho made-up\n",
    );
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(root.join("bin/mitzo-kerneld"), runs).expect("mode");
    symlink(
        env!("CARGO_BIN_EXE_mitzo-services"),
        root.join("bin/mitzo-services"),
    )
    .expect("a link");
    write(
        "kerneld/kerneld.json",
        &json!({"owner": "owner", "launcher": {"harness": {}}}).to_string(),
    );
    write("gateway/gateway.json", "{}");
    root
}

/// Runs the step. Whether it succeeded, and all it said.
fn services(home: &Path, args: &[&str]) -> (bool, String) {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/app-install/app-install.sh");
    let out = Command::new("bash")
        .arg(script)
        .arg("services")
        .args(args)
        .env("HOME", home)
        .output()
        .expect("bash runs");
    let said = [out.stdout, out.stderr].concat();
    (
        out.status.success(),
        String::from_utf8_lossy(&said).into_owned(),
    )
}

/// The names in the kernel's tool table.
fn tools(root: &Path) -> Vec<String> {
    let text = std::fs::read(root.join("kerneld/kerneld.json")).expect("kerneld.json");
    let file: Value = serde_json::from_slice(&text).expect("JSON");
    let table = file["launcher"]["harness"]["mitzo_tools"].as_array();
    let name = |t: &Value| t["name"].as_str().expect("a name").to_owned();
    table.expect("a table").iter().map(name).collect()
}

#[test]
fn the_installer_and_the_program_agree() {
    let home = tempfile::tempdir().expect("tempdir");
    let root = installation(home.path());

    let (ok, said) = services(home.path(), &[]);
    assert!(ok, "{said}");
    assert!(
        said.contains("tools: handover_read handover_write web_read\n"),
        "{said}"
    );
    assert_eq!(
        tools(&root),
        ["handover_read", "handover_write", "web_read"]
    );
    let (ok, said) = services(home.path(), &[]);
    assert!(ok && said.contains("nothing changed"), "{said}");

    // The program reads the publication before the script replaces anything.
    let none = home.path().join("none");
    let none = none.to_str().expect("UTF-8");
    let (ok, said) = services(home.path(), &["--knowledge", none, "--tree", "texts"]);
    assert!(!ok && said.contains("nothing was changed"), "{said}");
    assert!(said.contains("no publication can be read"), "{said}");
    assert_eq!(tools(&root).len(), 3);

    let (ok, said) = services(home.path(), &["--no-web"]);
    assert!(ok, "{said}");
    assert_eq!(tools(&root), ["handover_read", "handover_write"]);
}
