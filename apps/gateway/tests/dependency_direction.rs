//! The kernel's crates never depend on the application. `crates/` is the
//! kernel and its libraries; `apps/` is the application built on them. An
//! application crate may depend on a kernel crate, never the reverse, in any
//! kind of dependency (normal, build or dev).
//!
//! Nor does any crate depend on the admission suites. They test the code that
//! runs sessions, so they depend on it, and what runs holds no test suite.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("apps/gateway is two levels below the workspace root")
        .to_path_buf()
}

/// Every workspace crate, as `cargo metadata` gives it.
fn packages(root: &Path) -> Vec<Value> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(root)
        .output()
        .expect("cargo metadata runs");
    assert!(
        out.status.success(),
        "cargo metadata: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: Value = serde_json::from_slice(&out.stdout).expect("cargo metadata is JSON");
    meta["packages"].as_array().expect("packages").clone()
}

#[test]
fn no_crate_depends_on_the_admission_suites() {
    const SUITES: &str = "mitzo-admission";
    let packages = packages(&workspace_root());
    assert!(packages.iter().any(|p| p["name"] == SUITES));
    let wrong: Vec<&Value> = packages
        .iter()
        .filter(|p| {
            p["dependencies"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|d| d["name"] == SUITES)
        })
        .map(|p| &p["name"])
        .collect();
    assert!(wrong.is_empty(), "these depend on {SUITES}: {wrong:?}");
}

#[test]
fn no_kernel_crate_depends_on_an_application_crate() {
    let root = workspace_root();
    let packages = packages(&root);
    let (crates_dir, apps_dir) = (root.join("crates"), root.join("apps"));
    let under = |p: &Value, dir: &Path| {
        p["manifest_path"]
            .as_str()
            .is_some_and(|m| Path::new(m).starts_with(dir))
    };
    let apps: Vec<&str> = packages
        .iter()
        .filter(|p| under(p, &apps_dir))
        .filter_map(|p| p["name"].as_str())
        .collect();
    let kernel: Vec<&Value> = packages.iter().filter(|p| under(p, &crates_dir)).collect();
    assert!(apps.contains(&"mitzo-gateway"), "{apps:?}");
    assert!(!kernel.is_empty(), "no kernel crates found");
    let mut wrong = Vec::new();
    for p in kernel {
        for d in p["dependencies"].as_array().into_iter().flatten() {
            let name = d["name"].as_str().unwrap_or_default();
            let by_path = d["path"]
                .as_str()
                .is_some_and(|path| Path::new(path).starts_with(&apps_dir));
            if by_path || apps.contains(&name) {
                wrong.push(format!("{} -> {name}", p["name"].as_str().unwrap_or("?")));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "kernel crates must not depend on apps/: {wrong:?}"
    );
}
