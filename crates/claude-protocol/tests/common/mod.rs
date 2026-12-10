//! Loading the captured fixtures.

#![allow(dead_code)] // Each test binary uses part of this.

use std::fs;
use std::path::PathBuf;

/// One captured scenario.
#[derive(Debug)]
pub struct Scenario {
    pub name: String,
    /// Lines the host wrote, placeholders restored.
    pub stdin: Vec<String>,
    /// Lines Claude Code wrote, placeholders restored.
    pub stdout: Vec<String>,
    /// `scenario.json`.
    pub meta: serde_json::Value,
}

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(mitzo_claude_protocol::CLAUDE_CODE_VERSION)
}

/// Every scenario, sorted by name.
pub fn scenarios() -> Vec<Scenario> {
    let mut names: Vec<String> = fs::read_dir(fixtures_dir())
        .expect("fixtures directory")
        .map(|e| e.expect("fixture entry"))
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no fixtures found");
    names.into_iter().map(|n| load(&n)).collect()
}

pub fn load(name: &str) -> Scenario {
    let dir = fixtures_dir().join(name);
    let lines = |f: &str| -> Vec<String> {
        let text = fs::read_to_string(dir.join(f)).unwrap_or_else(|e| panic!("{name}/{f}: {e}"));
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "{name}/{f}: last line not terminated"
        );
        text.lines().map(restore).collect()
    };
    let meta = fs::read_to_string(dir.join("scenario.json")).expect("scenario.json");
    Scenario {
        name: name.to_string(),
        stdin: lines("stdin.jsonl"),
        stdout: lines("stdout.jsonl"),
        meta: serde_json::from_str(&meta).expect("scenario.json is JSON"),
    }
}

/// Replaces the capture's placeholders with values of the original shape:
/// `@uuid:N@` with a UUID, `@hex16:N@` and `@hex32:N@` with hex digits. The
/// fixtures hold placeholders because the repository's public-safety check
/// refuses committed identifiers of those shapes.
pub fn restore(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let parsed = tail.find('@').and_then(|end| {
            let (kind, n) = tail[..end].split_once(':')?;
            let n: u64 = n.parse().ok()?;
            let v = match kind {
                "uuid" => format!("{n:08x}-0000-4000-8000-{n:012x}"),
                "hex16" => format!("{n:016x}"),
                "hex32" => format!("{n:032x}"),
                _ => return None,
            };
            Some((v, end))
        });
        match parsed {
            Some((v, end)) => {
                out.push_str(&v);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('@');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}
