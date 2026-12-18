//! This crate is the only place the workspace picks its cryptography. No
//! other workspace crate depends, in any kind of dependency (normal, build or
//! dev), on a backend, or selects one through a crate that would otherwise
//! choose its own: rustls, rcgen and the TLS crates built on rustls must have
//! their default features off and request no backend feature. A FIPS build
//! is then this crate's `fips` feature and nothing else.
//!
//! This checks what each crate declares. The CI job also checks what is
//! built: `cargo tree -i ring` must print nothing for either backend, since
//! a dependency's own defaults could still bring one in. (Cargo.lock lists
//! ring regardless: rustls-webpki names it in a weak `ring?/alloc` feature,
//! which puts an optional dependency in the lockfile without building it.)

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const PROVIDER: &str = "mitzo-crypto-provider";

/// The provider's features a dependent may ask for: what it uses, never
/// which backend.
const PROVIDER_CAPABILITIES: &[&str] = &["tls", "rcgen"];

/// Backends: only the provider may depend on these.
const BACKENDS: &[&str] = &[
    "ring",
    "aws-lc-rs",
    "aws-lc-sys",
    "aws-lc-fips-sys",
    "openssl",
    "openssl-sys",
    "boring",
    "boring-sys",
    "native-tls",
    "rcgen",
];

/// Crates whose default features pick a backend. Another crate may depend
/// on them only with default features off.
const DEFAULT_PICKS_A_BACKEND: &[&str] = &[
    "rustls",
    "rustls-webpki",
    "tokio-rustls",
    "hyper-rustls",
    "axum-server",
    "reqwest",
    "rustls-platform-verifier",
    "quinn",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/crypto-provider is two levels below the workspace root")
        .to_path_buf()
}

/// A feature that selects a backend (or a FIPS module) by name.
fn selects_a_backend(feature: &str) -> bool {
    let f = feature.to_ascii_lowercase();
    [
        "ring",
        "aws-lc",
        "aws_lc",
        "fips",
        "openssl",
        "boring",
        "native-tls",
        "post-quantum",
    ]
    .iter()
    .any(|b| f.contains(b))
}

fn workspace_packages() -> Vec<Value> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(workspace_root())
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

/// Everything wrong with `package`'s declared dependencies.
fn violations(package: &Value) -> Vec<String> {
    let name = package["name"].as_str().unwrap_or("?");
    if name == PROVIDER {
        return Vec::new();
    }
    let mut wrong = Vec::new();
    for d in package["dependencies"].as_array().into_iter().flatten() {
        let dep = d["name"].as_str().unwrap_or_default();
        let kind = d["kind"].as_str().unwrap_or("normal");
        if BACKENDS.contains(&dep) {
            wrong.push(format!("{name} -> {dep} ({kind}): a backend"));
            continue;
        }
        if DEFAULT_PICKS_A_BACKEND.contains(&dep) && d["uses_default_features"] != false {
            wrong.push(format!(
                "{name} -> {dep} ({kind}): default features pick a backend"
            ));
        }
        for f in d["features"].as_array().into_iter().flatten() {
            let f = f.as_str().unwrap_or_default();
            let wrong_feature = if dep == PROVIDER {
                // The backend is the build's choice, never a dependent's.
                !PROVIDER_CAPABILITIES.contains(&f)
            } else {
                selects_a_backend(f)
            };
            if wrong_feature {
                wrong.push(format!("{name} -> {dep} ({kind}): feature {f}"));
            }
        }
        if dep == PROVIDER && d["uses_default_features"] == false {
            wrong.push(format!(
                "{name} -> {dep} ({kind}): turns off the provider's default backend"
            ));
        }
    }
    wrong
}

#[test]
fn only_the_provider_picks_a_cryptography_backend() {
    let packages = workspace_packages();
    let names: Vec<&str> = packages.iter().filter_map(|p| p["name"].as_str()).collect();
    for expected in [PROVIDER, "mitzo-relay", "mitzo-kernel", "mitzo-gateway"] {
        assert!(
            names.contains(&expected),
            "{expected} not found in {names:?}"
        );
    }
    let wrong: Vec<String> = packages.iter().flat_map(violations).collect();
    assert!(
        wrong.is_empty(),
        "only {PROVIDER} may choose the cryptography backend: {wrong:#?}"
    );
}

#[test]
fn the_check_finds_each_kind_of_violation() {
    let pkg = |deps: Value| serde_json::json!({ "name": "mitzo-x", "dependencies": deps });
    let dep = |name: &str, defaults: bool, features: &[&str]| {
        serde_json::json!({
            "name": name, "kind": null,
            "uses_default_features": defaults, "features": features,
        })
    };
    // Clean: rustls without defaults or a backend, and the provider.
    assert!(
        violations(&pkg(serde_json::json!([
            dep("rustls", false, &["std", "tls12"]),
            dep(PROVIDER, true, &["tls"]),
        ])))
        .is_empty()
    );
    for (bad, why) in [
        (dep("ring", true, &[]), "a backend"),
        (dep("aws-lc-rs", false, &[]), "a backend"),
        (dep("rcgen", false, &["pem"]), "a backend"),
        (dep("rustls", true, &["std"]), "default features"),
        (dep("rustls", false, &["aws_lc_rs"]), "feature aws_lc_rs"),
        (dep("rustls", false, &["fips"]), "feature fips"),
        (dep("tokio-rustls", false, &["ring"]), "feature ring"),
        (dep("axum-server", true, &[]), "default features"),
        (dep(PROVIDER, false, &["tls"]), "turns off"),
        (dep(PROVIDER, true, &["fips"]), "feature fips"),
    ] {
        let got = violations(&pkg(serde_json::json!([bad])));
        assert!(got.iter().any(|w| w.contains(why)), "{why}: {got:?}");
    }
    // The provider itself is exempt.
    let provider = serde_json::json!({
        "name": PROVIDER,
        "dependencies": [dep("aws-lc-rs", false, &["fips"])],
    });
    assert!(violations(&provider).is_empty());
}
