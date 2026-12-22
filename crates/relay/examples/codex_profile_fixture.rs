//! Reduce the Codex capture driver's `relay_*` output to the relay's
//! `tests/fixtures/codex-0.171.0.json`.
//!
//! ```text
//! cargo run -p mitzo-relay --example codex_profile_fixture -- CAPTURE_OUT RECORDED > FIXTURE
//! ```
//!
//! `CAPTURE_OUT` is the `--out` directory of a run of
//! `crates/codex-protocol/examples/capture.rs` naming the `relay_*`
//! scenarios; `RECORDED` is the date of that run (`YYYY-MM-DD`).
//! `scripts/capture-codex-profile.sh` runs both steps. The output keeps
//! names, types and fixed values only: the capture has already replaced
//! every text string with `<string>`.
//!
//! The reduction: the routes, header names and the values of the headers in
//! [`FIXED_HEADERS`]; the top-level fields, the fixed values of
//! [`FIXED_FIELDS`] and the members and values of [`NESTED_FIELDS`]; the
//! `include` values and models; the members seen for each input item type
//! (with its roles), content-part type and tool type, wherever they
//! appear; and the last request of each of [`EXAMPLES`], whole.

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::ExitCode;

const VERSION: &str = "0.171.0";

/// Headers whose values are fixed and recorded.
const FIXED_HEADERS: &[&str] = &[
    "accept",
    "content-type",
    "x-codex-beta-features",
    "x-openai-internal-codex-responses-lite",
];

/// Top-level fields whose values are recorded.
const FIXED_FIELDS: &[&str] = &["store", "stream", "parallel_tool_calls", "tool_choice"];

/// Top-level objects whose members and member values are recorded.
const NESTED_FIELDS: &[&str] = &["reasoning", "text"];

/// Scenarios whose last request is kept whole, in this order.
const EXAMPLES: &[&str] = &["relay_reasoning", "relay_command", "relay_patch"];

const ABOUT: &str = "What Codex 0.171.0 sent to a stub Responses API, recorded by the relay_* scenarios of crates/codex-protocol/examples/capture.rs with the launch plan's features off and reduced by crates/relay/examples/codex_profile_fixture.rs. Names, types and fixed values only: every string that is text (prompts, instructions, tool descriptions, arguments, outputs, identifiers) is <string>. Re-record with crates/relay/scripts/capture-codex-profile.sh when the profile changes.";

type Sets = BTreeMap<String, BTreeSet<String>>;

#[derive(Default)]
struct Reduced {
    routes: BTreeSet<String>,
    header_names: BTreeSet<String>,
    header_values: Sets,
    fields: BTreeSet<String>,
    fixed: Sets,
    nested: Sets,
    include: BTreeSet<String>,
    models: BTreeSet<String>,
    item_types: Sets,
    roles: Sets,
    part_types: Sets,
    tool_types: Sets,
    requests: usize,
    other_requests: usize,
}

fn add(sets: &mut Sets, key: &str, items: impl IntoIterator<Item = String>) {
    sets.entry(key.to_string()).or_default().extend(items);
}

fn keys(o: &Map<String, Value>) -> impl Iterator<Item = String> + '_ {
    o.keys().cloned()
}

fn obj<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    v.as_object()
        .ok_or_else(|| format!("{what} is not an object"))
}

fn str_of<'a>(v: &'a Value, what: &str) -> Result<&'a str, String> {
    v.as_str().ok_or_else(|| format!("{what} is not a string"))
}

impl Reduced {
    fn tools(&mut self, tools: &[Value]) -> Result<(), String> {
        for t in tools {
            let t = obj(t, "a tool")?;
            let ty = str_of(&t["type"], "a tool's type")?;
            add(&mut self.tool_types, ty, keys(t));
            if let Some(Value::Array(inner)) = t.get("tools") {
                self.tools(inner)?;
            }
        }
        Ok(())
    }

    fn parts(&mut self, parts: &[Value]) -> Result<(), String> {
        for p in parts {
            let p = obj(p, "a content part")?;
            let ty = str_of(&p["type"], "a part's type")?;
            add(&mut self.part_types, ty, keys(p));
        }
        Ok(())
    }

    fn request(&mut self, b: &Value) -> Result<(), String> {
        let b = obj(b, "a request body")?;
        self.requests += 1;
        self.fields.extend(keys(b));
        self.models
            .insert(str_of(&b["model"], "model")?.to_string());
        for k in FIXED_FIELDS {
            if let Some(v) = b.get(*k) {
                add(&mut self.fixed, k, [v.to_string()]);
            }
        }
        for k in NESTED_FIELDS {
            if let Some(Value::Object(o)) = b.get(*k) {
                add(&mut self.nested, k, keys(o));
                for (kk, vv) in o {
                    add(&mut self.fixed, &format!("{k}.{kk}"), [vv.to_string()]);
                }
            }
        }
        if let Some(Value::Array(include)) = b.get("include") {
            for i in include {
                self.include
                    .insert(str_of(i, "an include value")?.to_string());
            }
        }
        if let Some(Value::Array(tools)) = b.get("tools") {
            self.tools(tools)?;
        }
        let input = b["input"].as_array().ok_or("the input is not an array")?;
        for it in input {
            let it = obj(it, "an input item")?;
            let ty = str_of(&it["type"], "an item's type")?;
            add(&mut self.item_types, ty, keys(it));
            if let Some(role) = it.get("role") {
                add(&mut self.roles, ty, [str_of(role, "a role")?.to_string()]);
            }
            for k in ["content", "summary", "output"] {
                if let Some(Value::Array(parts)) = it.get(k) {
                    self.parts(parts)?;
                }
            }
            if let Some(Value::Array(tools)) = it.get("tools") {
                self.tools(tools)?;
            }
        }
        Ok(())
    }
}

fn list(s: &BTreeSet<String>) -> Value {
    json!(s.iter().collect::<Vec<_>>())
}

fn lists(s: &Sets) -> Value {
    Value::Object(s.iter().map(|(k, v)| (k.clone(), list(v))).collect())
}

fn reduce(dir: &Path, recorded: &str) -> Result<String, String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("reading {}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("relay_"))
        .collect();
    names.sort();
    if names.is_empty() {
        return Err("no relay_* scenarios in the capture output".into());
    }
    let mut r = Reduced::default();
    let mut examples = Vec::new();
    for n in &names {
        let path = dir.join(n).join("scenario.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        let m: Value =
            serde_json::from_str(&text).map_err(|e| format!("parsing {}: {e}", path.display()))?;
        if m["codex_cli_version"] != VERSION {
            return Err(format!("{n}: not captured from Codex {VERSION}"));
        }
        r.other_requests += m["other_requests"]
            .as_array()
            .ok_or_else(|| format!("{n}: no other_requests"))?
            .len();
        for h in m["model_request_headers"]
            .as_array()
            .ok_or_else(|| format!("{n}: no model_request_headers"))?
        {
            r.routes
                .insert(format!("POST {}", str_of(&h["target"], "a target")?));
            for (k, v) in obj(&h["headers"], "headers")? {
                r.header_names.insert(k.clone());
                if FIXED_HEADERS.contains(&k.as_str()) {
                    add(
                        &mut r.header_values,
                        k,
                        [str_of(v, "a header")?.to_string()],
                    );
                }
            }
        }
        let shapes = m["model_request_shapes"]
            .as_array()
            .ok_or_else(|| format!("{n}: no model_request_shapes"))?;
        for b in shapes {
            r.request(b)?;
        }
        if EXAMPLES.contains(&n.as_str()) {
            let last = shapes.last().ok_or_else(|| format!("{n}: no requests"))?;
            examples.push((n.clone(), last.clone()));
        }
    }
    examples.sort_by_key(|(n, _)| EXAMPLES.iter().position(|e| e == n));
    if examples.len() != EXAMPLES.len() {
        return Err(format!("the capture output needs {}", EXAMPLES.join(", ")));
    }
    let fixed: Map<String, Value> = r
        .fixed
        .iter()
        .map(|(k, vs)| {
            let vs: Vec<Value> = vs
                .iter()
                .map(|v| serde_json::from_str(v).expect("written by serde_json"))
                .collect();
            (k.clone(), Value::Array(vs))
        })
        .collect();
    // In this order, which a serde_json map (sorted) would not keep.
    let top: Vec<(&str, Value)> = vec![
        ("about", json!(ABOUT)),
        ("codex_cli_version", json!(VERSION)),
        ("recorded", json!(recorded)),
        ("scenarios", json!(names)),
        ("requests", json!(r.requests)),
        ("other_requests", json!(r.other_requests)),
        ("routes", list(&r.routes)),
        ("header_names", list(&r.header_names)),
        ("header_values", lists(&r.header_values)),
        ("fields", list(&r.fields)),
        ("fixed_values", Value::Object(fixed)),
        ("nested_fields", lists(&r.nested)),
        ("include", list(&r.include)),
        ("models", list(&r.models)),
        ("item_types", lists(&r.item_types)),
        ("roles", lists(&r.roles)),
        ("part_types", lists(&r.part_types)),
        ("tool_types", lists(&r.tool_types)),
    ];
    let pretty = |v: &Value, indent: &str| {
        serde_json::to_string_pretty(v)
            .expect("a JSON value")
            .replace('\n', &format!("\n{indent}"))
    };
    let mut out = String::from("{\n");
    for (k, v) in &top {
        out += &format!("  {}: {},\n", json!(k), pretty(v, "  "));
    }
    out += "  \"examples\": {\n";
    for (i, (n, b)) in examples.iter().enumerate() {
        let sep = if i + 1 < examples.len() { "," } else { "" };
        out += &format!("    {}: {}{sep}\n", json!(n), pretty(b, "    "));
    }
    out += "  }\n}\n";
    Ok(out)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, recorded] = args.as_slice() else {
        eprintln!("usage: codex_profile_fixture CAPTURE_OUT RECORDED-DATE");
        return ExitCode::from(2);
    };
    let date_ok = recorded.len() == 10
        && recorded.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !date_ok {
        eprintln!("codex_profile_fixture: RECORDED must be YYYY-MM-DD");
        return ExitCode::from(2);
    }
    match reduce(Path::new(dir), recorded) {
        Ok(out) => {
            print!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("codex_profile_fixture: {e}");
            ExitCode::from(1)
        }
    }
}
