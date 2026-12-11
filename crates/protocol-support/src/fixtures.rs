//! Support for a codec's captured fixtures: loading them, the placeholders a
//! capture writes in place of identifiers, and random JSON for property
//! tests. Enabled by the `fixtures` feature; codecs use it as a
//! dev-dependency only.
//!
//! # Layout
//!
//! A fixture directory holds one directory per scenario, each with
//! `stdin.jsonl` (what the host wrote), `stdout.jsonl` (what the harness
//! wrote) and `scenario.json` (what the scenario did, and what was observed).
//!
//! # Placeholders
//!
//! The repository's public-safety check refuses committed UUIDs and 16- or
//! 32-digit hex identifiers. So a capture replaces them, consistently within
//! a scenario, with `@uuid:N@`, `@hex16:N@` and `@hex32:N@` ([`Redactor`]),
//! and the tests put values of the same shape back ([`restore`]).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value, json};

/// One captured scenario.
#[derive(Debug)]
pub struct Scenario {
    /// The scenario directory's name.
    pub name: String,
    /// Lines the host wrote, placeholders restored.
    pub stdin: Vec<String>,
    /// Lines the harness wrote, placeholders restored.
    pub stdout: Vec<String>,
    /// `scenario.json`.
    pub meta: Value,
}

/// Every scenario under `dir`, sorted by name.
///
/// # Panics
///
/// If `dir` cannot be read or holds no scenario; these are test helpers.
pub fn scenarios(dir: &Path) -> Vec<Scenario> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("fixture entry"))
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no fixtures found in {}", dir.display());
    names.into_iter().map(|n| load(dir, &n)).collect()
}

/// The scenario `name` under `dir`.
///
/// # Panics
///
/// If a file is missing, a file's last line is not terminated, or
/// `scenario.json` is not JSON.
pub fn load(dir: &Path, name: &str) -> Scenario {
    let at = dir.join(name);
    let lines = |f: &str| -> Vec<String> {
        let text = fs::read_to_string(at.join(f)).unwrap_or_else(|e| panic!("{name}/{f}: {e}"));
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "{name}/{f}: last line not terminated"
        );
        text.lines().map(restore).collect()
    };
    let meta = fs::read_to_string(at.join("scenario.json"))
        .unwrap_or_else(|e| panic!("{name}/scenario.json: {e}"));
    Scenario {
        name: name.to_string(),
        stdin: lines("stdin.jsonl"),
        stdout: lines("stdout.jsonl"),
        meta: serde_json::from_str(&meta).expect("scenario.json is JSON"),
    }
}

/// Replaces the capture's placeholders with values of the original shape:
/// `@uuid:N@` with a UUID, `@hex16:N@` and `@hex32:N@` with hex digits.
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

/// Replaces identifiers and machine paths in captured lines.
#[derive(Debug, Default)]
pub struct Redactor {
    /// Literal text replaced everywhere, in order, before identifiers: the
    /// scenario's own directory and the like, each with its stand-in.
    pub roots: Vec<(String, &'static str)>,
    seen: HashMap<String, String>,
    counts: HashMap<&'static str, usize>,
}

impl Redactor {
    /// A redactor that first replaces each root with its stand-in.
    pub fn with_roots(roots: Vec<(String, &'static str)>) -> Self {
        Redactor {
            roots,
            ..Self::default()
        }
    }

    /// Redacts one line. In a line that is JSON, identifiers are replaced
    /// only inside strings, so a number whose digits look like one (a cost
    /// with 16 decimals, say) is left alone. Other lines (stderr, a broken
    /// input line) are redacted throughout.
    pub fn line(&mut self, line: &str) -> String {
        let mut s = line.to_string();
        for (root, with) in &self.roots {
            s = s.replace(root.as_str(), with);
        }
        let json = serde_json::from_str::<Value>(&s).is_ok();
        let mut in_string = !json;
        let mut out = String::with_capacity(s.len());
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if json && b[i] == b'"' {
                in_string = !in_string;
            } else if json && in_string && b[i] == b'\\' {
                // An escape: copy it and the escaped character as they are.
                out.push('\\');
                i += 1;
                if let Some(ch) = s[i..].chars().next() {
                    out.push(ch);
                    i += ch.len_utf8();
                }
                continue;
            }
            if let Some((len, kind)) = in_string.then(|| id_at(b, i)).flatten() {
                let id = &s[i..i + len];
                let ph = match self.seen.get(id) {
                    Some(p) => p.clone(),
                    None => {
                        let c = self.counts.entry(kind).or_insert(0);
                        *c += 1;
                        let p = format!("@{kind}:{}@", *c);
                        self.seen.insert(id.to_string(), p.clone());
                        p
                    }
                };
                out.push_str(&ph);
                i += len;
            } else {
                let ch = s[i..].chars().next().expect("in bounds");
                out.push(ch);
                i += ch.len_utf8();
            }
        }
        out
    }
}

/// A UUID, or a run of exactly 16 or 32 hex digits, starting at `i` and not
/// preceded by a hex digit.
fn id_at(b: &[u8], i: usize) -> Option<(usize, &'static str)> {
    let hex = |j: usize| b.get(j).is_some_and(u8::is_ascii_hexdigit);
    if i > 0 && hex(i - 1) {
        return None;
    }
    let run = |from: usize| (from..).take_while(|&j| hex(j)).count();
    let groups = [8, 4, 4, 4, 12];
    let mut j = i;
    let mut uuid = true;
    for (k, g) in groups.iter().enumerate() {
        if run(j) != *g {
            uuid = false;
            break;
        }
        j += g;
        if k < 4 {
            if b.get(j) != Some(&b'-') {
                uuid = false;
                break;
            }
            j += 1;
        }
    }
    if uuid {
        return Some((36, "uuid"));
    }
    match run(i) {
        16 => Some((16, "hex16")),
        32 => Some((32, "hex32")),
        _ => None,
    }
}

/// Random JSON for property tests, from a seeded `fastrand` so every run
/// checks the same cases.
pub mod random {
    use super::*;

    /// A random JSON value, at most `depth` levels deep.
    pub fn value(rng: &mut fastrand::Rng, depth: u32) -> Value {
        let pick = if depth == 0 {
            rng.u8(0..5)
        } else {
            rng.u8(0..7)
        };
        match pick {
            0 => Value::Null,
            1 => Value::Bool(rng.bool()),
            2 => json!(rng.i64(-1_000_000..1_000_000)),
            3 => json!(rng.f64() * 1e6 - 5e5),
            4 => Value::String(text(rng)),
            5 => Value::Array(
                (0..rng.usize(0..4))
                    .map(|_| value(rng, depth - 1))
                    .collect(),
            ),
            _ => Value::Object(object(rng, depth - 1)),
        }
    }

    /// A random object whose keys all come from [`key`].
    pub fn object(rng: &mut fastrand::Rng, depth: u32) -> Map<String, Value> {
        (0..rng.usize(0..5))
            .map(|_| (key(rng), value(rng, depth)))
            .collect()
    }

    /// A key starting `x_`, which no codec's message type names, so adding
    /// it is always an extra member.
    pub fn key(rng: &mut fastrand::Rng) -> String {
        format!("x_{}", text(rng))
    }

    /// Short text with quotes, escapes, control and non-ASCII characters.
    pub fn text(rng: &mut fastrand::Rng) -> String {
        const CHARS: &[char] = &['a', 'z', '_', '0', ' ', '"', '\\', '\n', 'é', '✓', '\u{1}'];
        (0..rng.usize(0..8))
            .map(|_| CHARS[rng.usize(0..CHARS.len())])
            .collect()
    }

    /// Every object inside `v`, as a JSON pointer.
    pub fn object_paths(v: &Value, at: String, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                out.push(at.clone());
                for (k, c) in m {
                    let k = k.replace('~', "~0").replace('/', "~1");
                    object_paths(c, format!("{at}/{k}"), out);
                }
            }
            Value::Array(a) => {
                for (i, c) in a.iter().enumerate() {
                    object_paths(c, format!("{at}/{i}"), out);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_restore_to_the_original_shapes() {
        let uuid = format!("{:08x}-0000-4000-8000-{:012x}", 2, 2);
        let hex = format!("{:016x}", 10);
        assert_eq!(
            restore(r#"{"a":"@uuid:2@","b":"x@y","c":"@hex16:10@","d":"@other:1@"}"#),
            format!(r#"{{"a":"{uuid}","b":"x@y","c":"{hex}","d":"@other:1@"}}"#)
        );
    }

    #[test]
    fn identifiers_are_redacted_in_strings_only() {
        // Built at run time: the public-safety check refuses literal ids.
        let uuid = format!("{:08x}-1111-4222-8333-{:012x}", 0xabcd_ef12_u32, 0x1234_u64);
        let digits = format!("{:016}", 1_050_000_000_000_001_u64);
        let mut r = Redactor::default();
        let line = format!(r#"{{"cost":0.{digits},"n":{digits},"id":"{uuid}","s":"a\"{uuid}"}}"#);
        let out = r.line(&line);
        assert_eq!(
            out,
            format!(r#"{{"cost":0.{digits},"n":{digits},"id":"@uuid:1@","s":"a\"@uuid:1@"}}"#)
        );
        assert!(serde_json::from_str::<Value>(&out).is_ok());
        // Plain text, such as stderr, is redacted throughout.
        assert_eq!(
            r.line(&format!("failed: {uuid} {digits}")),
            "failed: @uuid:1@ @hex16:1@"
        );
    }

    #[test]
    fn roots_are_replaced_first() {
        let mut r = Redactor::with_roots(vec![("/somewhere/run".into(), "/fixture")]);
        assert_eq!(
            r.line(r#"{"cwd":"/somewhere/run/work"}"#),
            r#"{"cwd":"/fixture/work"}"#
        );
    }
}
