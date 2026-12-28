//! Reading `schemas/flows/v1` from the tests.

#![allow(dead_code)]

use std::path::PathBuf;

use mitzo_flows::{Capabilities, Definition, RouteCapability, ToolCapability};
use serde_json::Value;

pub fn schemas() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/flows/v1")
}

pub fn read(rel: &str) -> String {
    let path = schemas().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

pub fn json(rel: &str) -> Value {
    serde_json::from_str(&read(rel)).unwrap_or_else(|e| panic!("parse {rel}: {e}"))
}

/// `examples/manifest.json` as capabilities.
pub fn capabilities() -> Capabilities {
    let m = json("examples/manifest.json");
    let s = |v: &Value, k: &str| v[k].as_str().unwrap().to_owned();
    Capabilities {
        routes: m["routes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| RouteCapability {
                harness: s(r, "harness"),
                account: s(r, "account"),
                model: s(r, "model"),
                images: r["images"].as_bool().unwrap(),
            })
            .collect(),
        tools: m["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| ToolCapability {
                name: s(t, "name"),
                opens_session: t["opens_session"].as_bool().unwrap(),
            })
            .collect(),
    }
}

/// A valid fixture, validated.
pub fn valid(name: &str) -> Definition {
    let text = read(&format!("examples/definitions/valid/{name}"));
    mitzo_flows::validate(&text, &capabilities())
        .unwrap_or_else(|r| panic!("{name} refused: {r:?}"))
}

/// Section 8's version 1.
pub fn version_1_text() -> String {
    read("examples/definitions/valid/version-1.toml")
}
