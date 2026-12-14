//! The crate's events agree with `schemas/client/v1/event.schema.json`: the
//! same event types, each in the same group and scope, and for each type
//! the same `data` members, the same required ones and the same values of
//! every closed list. A change to either that the other does not follow
//! fails here.
//!
//! The schema's own per-type `data` shapes generate the samples: every
//! member present, each with a value its definition allows.

use std::collections::BTreeSet;
use std::path::PathBuf;

use mitzo_client_events::{Event, Group, Scope};
use serde_json::{Map, Value, json};

fn load(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas/client/v1")
        .join(name);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {name}: {e}"))
}

struct Schemas {
    event: Value,
    common: Value,
}

impl Schemas {
    fn new() -> Self {
        Self {
            event: load("event.schema.json"),
            common: load("common.schema.json"),
        }
    }

    /// The definition a `$ref` names, and the name of its `$defs` entry.
    fn resolve<'a>(&'a self, r: &'a str) -> (&'a Value, &'a str) {
        let (doc, def) = match r.split_once("#/$defs/") {
            Some(("common.schema.json", d)) => (&self.common, d),
            Some(("", d)) => (&self.event, d),
            _ => panic!("unexpected $ref {r}"),
        };
        let v = doc["$defs"]
            .get(def)
            .unwrap_or_else(|| panic!("no definition for {r}"));
        (v, def)
    }

    /// A definition with `$ref`, `allOf` and a single `anyOf` branch
    /// followed, and the name of the last `$defs` entry on the way.
    fn deref<'a>(&'a self, mut s: &'a Value) -> (&'a Value, Option<&'a str>) {
        let mut name = None;
        while let Some(r) = s.get("$ref").and_then(Value::as_str) {
            let (v, n) = self.resolve(r);
            s = v;
            name = Some(n);
        }
        (s, name)
    }

    /// A value `s` allows. `name` picks a sample for a patterned string.
    fn sample(&self, s: &Value) -> Value {
        let (s, name) = self.deref(s);
        if let Some(c) = s.get("const") {
            return c.clone();
        }
        if let Some(e) = s.get("enum").and_then(Value::as_array) {
            return e[0].clone();
        }
        for key in ["anyOf", "oneOf"] {
            if let Some(b) = s.get(key).and_then(Value::as_array) {
                return self.sample(&b[0]);
            }
        }
        let ty = match s.get("type") {
            Some(Value::String(t)) => t.as_str(),
            Some(Value::Array(ts)) => ts
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null")
                .expect("a non-null type"),
            // Any JSON value (tool arguments, results, content bodies).
            None if s.as_object().is_some_and(Map::is_empty) => return json!({"k": "v"}),
            _ => panic!("no type in {s}"),
        };
        match ty {
            "string" => Value::String(string_sample(name)),
            "integer" => json!(1),
            "boolean" => json!(true),
            "array" => json!([self.sample(&s["items"])]),
            "object" => Value::Object(self.full_object(s)),
            other => panic!("unexpected type {other}"),
        }
    }

    /// An object with every member of `s` present.
    fn full_object(&self, s: &Value) -> Map<String, Value> {
        let mut m = Map::new();
        if let Some(props) = s.get("properties").and_then(Value::as_object) {
            for (k, v) in props {
                m.insert(k.clone(), self.sample(v));
            }
        }
        m
    }

    /// The values of the closed list `s` names, if it names one.
    fn enum_values(&self, s: &Value) -> Option<Vec<Value>> {
        let (s, _) = self.deref(s);
        s.get("enum").and_then(Value::as_array).cloned()
    }

    /// Each event type with its `data` shape, as the schema's `allOf`
    /// branches give them.
    fn types(&self) -> Vec<(String, Value)> {
        self.event["allOf"]
            .as_array()
            .expect("allOf")
            .iter()
            .filter_map(|b| {
                let t = b["if"]["properties"]["type"]["const"].as_str()?;
                Some((t.to_owned(), b["then"]["properties"]["data"].clone()))
            })
            .collect()
    }
}

fn string_sample(def: Option<&str>) -> String {
    match def {
        Some("session_id" | "approval_id") => "7".into(),
        Some("op_id") => "g1.2".into(),
        // 32 lowercase hex digits.
        Some("turn_id") => format!("{:032x}", 7),
        Some("name") => "n-1".into(),
        Some("digest") => format!("sha256:{}", "a".repeat(64)),
        Some("origin" | "principal") => "owner".into(),
        Some("cursor") => "c1.1.0".into(),
        Some("day") => "2026-12-14".into(),
        Some("content_kind") => "assistant".into(),
        _ => "id-1".into(),
    }
}

fn decode(event_type: &str, data: &Value) -> Result<Event, serde_json::Error> {
    serde_json::from_value(json!({"type": event_type, "data": data}))
}

#[test]
fn the_event_types_are_the_schemas() {
    let s = Schemas::new();
    let listed: BTreeSet<String> = s.event["properties"]["type"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let shaped: BTreeSet<String> = s.types().into_iter().map(|(t, _)| t).collect();
    assert_eq!(listed, shaped, "the schema's type list and its shapes");
    let ours: BTreeSet<String> = Event::TYPES.iter().map(|t| (*t).to_owned()).collect();
    assert_eq!(
        ours.difference(&listed).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "types the crate has and the schema does not"
    );
    assert_eq!(
        listed.difference(&ours).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "types the schema has and the crate does not"
    );
}

#[test]
fn every_type_has_the_schemas_members_group_and_scope() {
    let s = Schemas::new();
    let table = s.event["x-mitzo-event-table"].as_object().unwrap();
    let mut failures = Vec::new();
    for (t, shape) in s.types() {
        let data = Value::Object(s.full_object(&shape));
        let e = match decode(&t, &data) {
            Ok(e) => e,
            Err(err) => {
                failures.push(format!("{t}: every member present: {err}"));
                continue;
            }
        };
        let back = serde_json::to_value(&e).unwrap();
        if back["data"] != data {
            failures.push(format!("{t}: re-encoded as {} from {data}", back["data"]));
        }
        let row = &table[&t];
        let group = serde_json::to_value(e.group()).unwrap();
        let scope = match e.scope() {
            Scope::Session => "session",
            Scope::Installation => "installation",
        };
        if group != row["group"] || scope != row["scope"] {
            failures.push(format!(
                "{t}: group {group} scope {scope}, schema says {} {}",
                row["group"], row["scope"]
            ));
        }
        let required: BTreeSet<&str> = shape["required"]
            .as_array()
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for member in data.as_object().unwrap().keys() {
            let mut without = data.clone();
            without.as_object_mut().unwrap().remove(member);
            let ok = decode(&t, &without).is_ok();
            if required.contains(member.as_str()) && ok {
                failures.push(format!("{t}: accepted without required '{member}'"));
            }
            if !required.contains(member.as_str()) && !ok {
                failures.push(format!("{t}: refused without optional '{member}'"));
            }
        }
        let mut extra = data.clone();
        extra
            .as_object_mut()
            .unwrap()
            .insert("bogus".into(), json!(1));
        if decode(&t, &extra).is_ok() {
            failures.push(format!("{t}: accepted an unknown member"));
        }
        let props = shape["properties"].as_object().cloned().unwrap_or_default();
        for (member, def) in &props {
            for value in s.enum_values(def).unwrap_or_default() {
                let mut d = data.clone();
                d[member] = value.clone();
                if let Err(err) = decode(&t, &d) {
                    failures.push(format!("{t}: '{member}' = {value}: {err}"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A closed list the schema shares between types has no value the crate
/// accepts and the schema does not.
#[test]
fn closed_lists_have_no_values_beyond_the_schemas() {
    let s = Schemas::new();
    let mut failures = Vec::new();
    for (t, shape) in s.types() {
        let data = Value::Object(s.full_object(&shape));
        let props = shape["properties"].as_object().cloned().unwrap_or_default();
        for (member, def) in &props {
            if s.enum_values(def).is_none() {
                continue;
            }
            let mut d = data.clone();
            d[member] = json!("not_a_listed_value");
            if decode(&t, &d).is_ok() {
                failures.push(format!("{t}: '{member}' accepted an unlisted value"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn groups_are_the_schemas() {
    let common = load("common.schema.json");
    let listed: BTreeSet<String> = common["$defs"]["group"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let ours: BTreeSet<String> = Group::ALL
        .iter()
        .map(|g| {
            serde_json::to_value(g)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(ours, listed);
}
