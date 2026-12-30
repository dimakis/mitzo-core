//! The schema layer: a TOML document to a [`Definition`], refusing what
//! `schemas/flows/v1/definition.schema.json` refuses, each refusal naming
//! its field. Every refusal is collected, not only the first.

use std::collections::{BTreeMap, BTreeSet};

use toml::{Table, Value};

use crate::definition::*;
use crate::lists::{
    Gate, Mode, Network, OnExhausted, RefusalCode, ReportKind, SourceKind, TaskClass, Verdict,
    WorkingCopy,
};
use crate::{Refusal, field_index, field_key};

/// Parses and checks a definition against the schema. The validator's
/// rules are [`crate::validate`]'s.
pub fn parse(text: &str) -> Result<Definition, Vec<Refusal>> {
    let table: Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            return Err(vec![Refusal::invalid(
                "",
                format!("not a TOML 1.0 document: {}", e.message()),
            )]);
        }
    };
    let mut cx = Cx::default();
    let def = cx.definition(&table);
    match def {
        Some(d) if cx.refusals.is_empty() => Ok(d),
        _ => {
            if cx.refusals.is_empty() {
                // A field was refused without a recorded refusal: a bug here.
                cx.bad("", "the definition was refused without a reason");
            }
            Err(cx.refusals)
        }
    }
}

// ----- Patterns of common.schema.json -----

fn is_lower_alnum(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

/// `^[a-z][a-z0-9_]{0,62}$`
pub(crate) fn is_local_name(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_ascii_lowercase())
        && s.len() <= 63
        && c.all(|c| is_lower_alnum(c) || c == '_')
}

/// `^[a-z][a-z0-9_-]{0,62}$`
fn is_flow_id(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_ascii_lowercase())
        && s.len() <= 63
        && c.all(|c| is_lower_alnum(c) || c == '_' || c == '-')
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`, for route names and profile IDs.
fn is_route_name(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_ascii_alphanumeric())
        && s.len() <= 128
        && c.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `^[a-z][a-z0-9_.-]{0,62}$`
fn is_tool_name(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_ascii_lowercase())
        && s.len() <= 63
        && c.all(|c| is_lower_alnum(c) || matches!(c, '_' | '.' | '-'))
}

/// A path or glob: 1 to 1024 characters.
fn is_path(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 1024
}

/// `^[1-9][0-9]{0,5}(m|h|d)$`
fn duration(s: &str) -> Option<Duration> {
    // Split off the unit by suffix, not by byte index: owner input may end
    // in any character.
    let (num, unit) = if let Some(n) = s.strip_suffix('m') {
        (n, DurationUnit::Minutes)
    } else if let Some(n) = s.strip_suffix('h') {
        (n, DurationUnit::Hours)
    } else if let Some(n) = s.strip_suffix('d') {
        (n, DurationUnit::Days)
    } else {
        return None;
    };
    let ok = !num.is_empty()
        && num.len() <= 6
        && !num.starts_with('0')
        && num.chars().all(|c| c.is_ascii_digit());
    if !ok {
        return None;
    }
    Some(Duration {
        amount: num.parse().ok()?,
        unit,
    })
}

/// `^<name>\.<name> == '<name>'$`, each name a local name.
fn exit_when(s: &str) -> Option<ExitWhen> {
    let (lhs, rhs) = s.split_once(" == ")?;
    let (step, field) = lhs.split_once('.')?;
    let value = rhs.strip_prefix('\'')?.strip_suffix('\'')?;
    (is_local_name(step) && is_local_name(field) && is_local_name(value)).then(|| ExitWhen {
        step: step.to_owned(),
        field: field.to_owned(),
        value: value.to_owned(),
    })
}

// ----- The reader -----

#[derive(Default)]
struct Cx {
    refusals: Vec<Refusal>,
}

impl Cx {
    fn bad(&mut self, field: &str, message: impl Into<String>) {
        self.refusals.push(Refusal::invalid(field, message));
    }

    /// Refuses every key of `t` not in `allowed`, at the key's own field.
    fn only(&mut self, t: &Table, path: &str, allowed: &[&str]) {
        for k in t.keys() {
            if !allowed.contains(&k.as_str()) {
                self.bad(&field_key(path, k), format!("unknown member `{k}`"));
            }
        }
    }

    fn required<'a>(&mut self, t: &'a Table, path: &str, key: &str) -> Option<&'a Value> {
        let v = t.get(key);
        if v.is_none() {
            self.bad(&field_key(path, key), "required");
        }
        v
    }

    fn table<'a>(&mut self, v: &'a Value, path: &str) -> Option<&'a Table> {
        let t = v.as_table();
        if t.is_none() {
            self.bad(path, format!("must be a table, not {}", v.type_str()));
        }
        t
    }

    fn array<'a>(&mut self, v: &'a Value, path: &str, min: usize) -> Option<&'a [Value]> {
        match v.as_array() {
            None => {
                self.bad(path, format!("must be an array, not {}", v.type_str()));
                None
            }
            Some(a) if a.len() < min => {
                self.bad(path, format!("must have at least {min} member(s)"));
                None
            }
            Some(a) => Some(a),
        }
    }

    fn string(
        &mut self,
        v: &Value,
        path: &str,
        ok: fn(&str) -> bool,
        what: &str,
    ) -> Option<String> {
        match v.as_str() {
            Some(s) if ok(s) => Some(s.to_owned()),
            Some(s) => {
                self.bad(path, format!("`{s}` is not {what}"));
                None
            }
            None => {
                self.bad(path, format!("must be a string, not {}", v.type_str()));
                None
            }
        }
    }

    fn int(&mut self, v: &Value, path: &str, min: u64) -> Option<u64> {
        match v.as_integer() {
            Some(i) if i >= 0 && (i as u64) >= min => Some(i as u64),
            Some(i) => {
                self.bad(path, format!("{i} is below the minimum, {min}"));
                None
            }
            None => {
                self.bad(path, format!("must be an integer, not {}", v.type_str()));
                None
            }
        }
    }

    fn bool(&mut self, v: &Value, path: &str) -> Option<bool> {
        let b = v.as_bool();
        if b.is_none() {
            self.bad(path, format!("must be a boolean, not {}", v.type_str()));
        }
        b
    }

    fn member<E: Copy>(
        &mut self,
        v: &Value,
        path: &str,
        parse: fn(&str) -> Option<E>,
        list: &str,
    ) -> Option<E> {
        match v.as_str() {
            Some(s) => {
                let e = parse(s);
                if e.is_none() {
                    self.bad(path, format!("`{s}` is not one of the {list}"));
                }
                e
            }
            None => {
                self.bad(path, format!("must be a string, not {}", v.type_str()));
                None
            }
        }
    }

    fn constant(&mut self, v: &Value, path: &str, expected: &str) -> Option<()> {
        if v.as_str() == Some(expected) {
            Some(())
        } else {
            self.bad(path, format!("must be \"{expected}\""));
            None
        }
    }

    /// An array whose members are each read by `item`; a repeated member is
    /// refused at its index when `unique`.
    fn list<T: PartialEq>(
        &mut self,
        v: &Value,
        path: &str,
        min: usize,
        unique: bool,
        mut item: impl FnMut(&mut Self, &Value, &str) -> Option<T>,
    ) -> Option<Vec<T>> {
        let a = self.array(v, path, min)?;
        let mut out = Vec::with_capacity(a.len());
        let mut ok = true;
        for (i, m) in a.iter().enumerate() {
            let p = field_index(path, i);
            match item(self, m, &p) {
                Some(t) if unique && out.contains(&t) => {
                    self.bad(&p, "repeats an earlier member");
                    ok = false;
                }
                Some(t) => out.push(t),
                None => ok = false,
            }
        }
        ok.then_some(out)
    }

    // ----- The definition -----

    fn definition(&mut self, t: &Table) -> Option<Definition> {
        self.only(
            t,
            "",
            &[
                "flow_id",
                "version",
                "scorecard_schema",
                "max_wall_time",
                "roles",
                "recipes",
                "steps",
                "loops",
            ],
        );
        let flow_id = self
            .required(t, "", "flow_id")
            .and_then(|v| self.string(v, "flow_id", is_flow_id, "a flow ID"));
        let version = self
            .required(t, "", "version")
            .and_then(|v| self.int(v, "version", 1));
        let scorecard_schema = self.required(t, "", "scorecard_schema").and_then(|v| {
            if v.as_integer() == Some(1) {
                Some(1)
            } else {
                self.bad("scorecard_schema", "must be 1");
                None
            }
        });
        let max_wall_time = self.required(t, "", "max_wall_time").and_then(|v| {
            self.string(
                v,
                "max_wall_time",
                |s| duration(s).is_some(),
                "a duration such as 24h",
            )
            .and_then(|s| duration(&s))
        });
        let roles = self.required(t, "", "roles").and_then(|v| self.roles(v));
        let recipes = match t.get("recipes") {
            None => Some(BTreeMap::new()),
            Some(v) => self.named_tables(v, "recipes", 0, Self::recipe),
        };
        let steps = self
            .required(t, "", "steps")
            .and_then(|v| self.list(v, "steps", 1, false, Self::step));
        let loops = match t.get("loops") {
            None => Some(Vec::new()),
            Some(v) => self.list(v, "loops", 0, false, Self::loop_),
        };
        Some(Definition {
            flow_id: flow_id?,
            version: version?,
            scorecard_schema: scorecard_schema?,
            max_wall_time: max_wall_time?,
            roles: roles?,
            recipes: recipes?,
            steps: steps?,
            loops: loops?,
        })
    }

    fn named_tables<T>(
        &mut self,
        v: &Value,
        path: &str,
        min: usize,
        item: fn(&mut Self, &Table, &str) -> Option<T>,
    ) -> Option<BTreeMap<String, T>> {
        let t = self.table(v, path)?;
        if t.len() < min {
            self.bad(path, format!("must have at least {min} member(s)"));
            return None;
        }
        let mut out = BTreeMap::new();
        let mut ok = true;
        for (name, v) in t {
            let p = field_key(path, name);
            if !is_local_name(name) {
                self.bad(&p, format!("`{name}` is not a name"));
                ok = false;
                continue;
            }
            match self.table(v, &p).and_then(|t| item(self, t, &p)) {
                Some(x) => {
                    out.insert(name.clone(), x);
                }
                None => ok = false,
            }
        }
        ok.then_some(out)
    }

    fn roles(&mut self, v: &Value) -> Option<BTreeMap<String, Role>> {
        self.named_tables(v, "roles", 1, Self::role)
    }

    fn role(&mut self, t: &Table, path: &str) -> Option<Role> {
        let kind = self.required(t, path, "kind")?;
        let kind = self.member(
            kind,
            &field_key(path, "kind"),
            crate::lists::RoleKind::parse,
            "role kinds",
        )?;
        let kind = match kind {
            crate::lists::RoleKind::External => {
                self.only(t, path, &["kind", "filled_by"]);
                let filled_by = self.required(t, path, "filled_by").and_then(|v| {
                    self.string(v, &field_key(path, "filled_by"), is_local_name, "a name")
                });
                return (t.keys().all(|k| k == "kind" || k == "filled_by")).then_some(
                    Role::External {
                        filled_by: filled_by?,
                    },
                );
            }
            crate::lists::RoleKind::Session => OpenedKind::Session,
            crate::lists::RoleKind::Consultant => OpenedKind::Consultant,
        };
        self.only(
            t,
            path,
            &[
                "kind",
                "route",
                "mode",
                "profile",
                "images",
                "budget",
                "grant",
                "recipe",
                "retire_at_context",
            ],
        );
        let p = |k: &str| field_key(path, k);
        let route = self
            .required(t, path, "route")
            .and_then(|v| self.table(v, &p("route")))
            .and_then(|r| self.route(r, &p("route")));
        let mode = self
            .required(t, path, "mode")
            .and_then(|v| self.member(v, &p("mode"), Mode::parse, "modes"));
        let profile = self
            .required(t, path, "profile")
            .and_then(|v| self.table(v, &p("profile")))
            .and_then(|pt| {
                let pp = p("profile");
                self.only(pt, &pp, &["id", "revision"]);
                let id = self.required(pt, &pp, "id").and_then(|v| {
                    self.string(v, &field_key(&pp, "id"), is_route_name, "a profile ID")
                });
                let revision = self
                    .required(pt, &pp, "revision")
                    .and_then(|v| self.int(v, &field_key(&pp, "revision"), 1));
                (pt.len() == 2).then_some(Profile {
                    id: id?,
                    revision: revision?,
                })
            });
        let images = match t.get("images") {
            None => Some(false),
            Some(v) => self.bool(v, &p("images")),
        };
        let budget = self
            .required(t, path, "budget")
            .and_then(|v| self.table(v, &p("budget")))
            .and_then(|b| self.budget(b, &p("budget")));
        let grant = self
            .required(t, path, "grant")
            .and_then(|v| self.table(v, &p("grant")))
            .and_then(|g| self.grant(g, &p("grant")));
        // A consultant has read access only (section 4.1).
        let grant = match grant {
            Some(g) if kind == OpenedKind::Consultant => {
                let gp = p("grant");
                let mut ok = true;
                if g.working_copy != WorkingCopy::Read {
                    self.bad(
                        &field_key(&gp, "working_copy"),
                        "a consultant's working copy is read",
                    );
                    ok = false;
                }
                if g.network != Network::None {
                    self.bad(&field_key(&gp, "network"), "a consultant has no network");
                    ok = false;
                }
                ok.then_some(g)
            }
            other => other,
        };
        let recipe = self
            .required(t, path, "recipe")
            .and_then(|v| self.string(v, &p("recipe"), is_local_name, "a recipe name"));
        let retire_at_context = match t.get("retire_at_context") {
            None => Some(None),
            Some(v) => {
                let f = v.as_float().or_else(|| v.as_integer().map(|i| i as f64));
                match f {
                    Some(f) if f > 0.0 && f <= 1.0 => Some(Some(f)),
                    _ => {
                        self.bad(
                            &p("retire_at_context"),
                            "must be a number above 0 and at most 1",
                        );
                        None
                    }
                }
            }
        };
        Some(Role::Opened(Box::new(OpenedRole {
            kind,
            route: route?,
            mode: mode?,
            profile: profile?,
            images: images?,
            budget: budget?,
            grant: grant?,
            recipe: recipe?,
            retire_at_context: retire_at_context?,
        })))
    }

    fn route(&mut self, t: &Table, path: &str) -> Option<Route> {
        self.only(t, path, &["harness", "account", "model", "effort"]);
        let get = |cx: &mut Self, k: &str| {
            cx.required(t, path, k)
                .and_then(|v| cx.string(v, &field_key(path, k), is_route_name, "a route name"))
        };
        let harness = get(self, "harness");
        let account = get(self, "account");
        let model = get(self, "model");
        let effort = get(self, "effort");
        (t.len() == 4).then_some(Route {
            harness: harness?,
            account: account?,
            model: model?,
            effort: effort?,
        })
    }

    fn budget(&mut self, t: &Table, path: &str) -> Option<Budget> {
        self.only(t, path, &["requests", "turns", "fresh_starts"]);
        let requests = self
            .required(t, path, "requests")
            .and_then(|v| self.int(v, &field_key(path, "requests"), 1));
        let turns = match t.get("turns") {
            None => Some(None),
            Some(v) => self.int(v, &field_key(path, "turns"), 1).map(Some),
        };
        let fresh_starts = match t.get("fresh_starts") {
            None => Some(0),
            Some(v) => self.int(v, &field_key(path, "fresh_starts"), 0),
        };
        let known = t
            .keys()
            .all(|k| ["requests", "turns", "fresh_starts"].contains(&k.as_str()));
        known.then_some(Budget {
            requests: requests?,
            turns: turns?,
            fresh_starts: fresh_starts?,
        })
    }

    fn grant(&mut self, t: &Table, path: &str) -> Option<Grant> {
        self.only(t, path, &["working_copy", "network", "tools"]);
        let working_copy = self.required(t, path, "working_copy").and_then(|v| {
            self.member(
                v,
                &field_key(path, "working_copy"),
                WorkingCopy::parse,
                "working copy accesses",
            )
        });
        let network = self
            .required(t, path, "network")
            .and_then(|v| self.member(v, &field_key(path, "network"), Network::parse, "networks"));
        let tp = field_key(path, "tools");
        let tools = self.required(t, path, "tools").and_then(|v| {
            self.list(v, &tp, 0, true, |cx, m, p| {
                cx.string(m, p, is_tool_name, "a tool name")
            })
        });
        if let Some(tools) = &tools
            && !tools.iter().any(|t| t == "flow_report")
        {
            self.bad(&tp, "must include flow_report");
            return None;
        }
        (t.len() == 3).then_some(Grant {
            working_copy: working_copy?,
            network: network?,
            tools: tools?,
        })
    }

    fn recipe(&mut self, t: &Table, path: &str) -> Option<Recipe> {
        self.only(
            t,
            path,
            &["sources", "max_bytes", "head_must_match", "output"],
        );
        let sp = field_key(path, "sources");
        let sources = self
            .required(t, path, "sources")
            .and_then(|v| self.list(v, &sp, 0, false, Self::source));
        let max_bytes = self
            .required(t, path, "max_bytes")
            .and_then(|v| self.int(v, &field_key(path, "max_bytes"), 1));
        let head_must_match = match t.get("head_must_match") {
            None => Some(false),
            Some(v) => self.bool(v, &field_key(path, "head_must_match")),
        };
        let output = match t.get("output") {
            None => Some(ReportKind::Done),
            Some(v) => self.member(
                v,
                &field_key(path, "output"),
                ReportKind::parse,
                "report schemas",
            ),
        };
        let known = t
            .keys()
            .all(|k| ["sources", "max_bytes", "head_must_match", "output"].contains(&k.as_str()));
        known.then_some(Recipe {
            sources: sources?,
            max_bytes: max_bytes?,
            head_must_match: head_must_match?,
            output: output?,
        })
    }

    fn source(&mut self, v: &Value, path: &str) -> Option<Source> {
        let t = self.table(v, path)?;
        let kind = self.required(t, path, "source")?;
        let kind = self.member(
            kind,
            &field_key(path, "source"),
            SourceKind::parse,
            "recipe sources",
        )?;
        let extra: &[&str] = match kind {
            SourceKind::Brief
            | SourceKind::Plan
            | SourceKind::GateReport
            | SourceKind::Handover => &[],
            SourceKind::Diff => &["at"],
            SourceKind::Excerpts => &["around", "lines"],
            SourceKind::Files => &["paths"],
            SourceKind::Findings => &["from", "rounds"],
        };
        let mut allowed = vec!["source", "required"];
        allowed.extend_from_slice(extra);
        self.only(t, path, &allowed);
        let known = t.keys().all(|k| allowed.contains(&k.as_str()));
        let required = match t.get("required") {
            None => Some(false),
            Some(v) => self.bool(v, &field_key(path, "required")),
        };
        let p = |k: &str| field_key(path, k);
        let spec = match kind {
            SourceKind::Brief => Some(SourceSpec::Brief),
            SourceKind::Plan => Some(SourceSpec::Plan),
            SourceKind::GateReport => Some(SourceSpec::GateReport),
            SourceKind::Handover => Some(SourceSpec::Handover),
            SourceKind::Diff => self
                .required(t, path, "at")
                .and_then(|v| self.constant(v, &p("at"), "head"))
                .map(|()| SourceSpec::Diff),
            SourceKind::Excerpts => {
                let around = self
                    .required(t, path, "around")
                    .and_then(|v| self.constant(v, &p("around"), "diff"));
                let lines = self.required(t, path, "lines").and_then(|v| {
                    let n = self.int(v, &p("lines"), 0)?;
                    if n > 1000 {
                        self.bad(&p("lines"), "must be at most 1000");
                        return None;
                    }
                    Some(n)
                });
                around
                    .and(lines)
                    .map(|lines| SourceSpec::Excerpts { lines })
            }
            SourceKind::Files => self.required(t, path, "paths").and_then(|v| {
                if v.as_str() == Some("from_brief") {
                    Some(SourceSpec::Files(FilePaths::FromBrief))
                } else if v.is_array() {
                    self.list(v, &p("paths"), 1, false, |cx, m, p| {
                        cx.string(m, p, is_path, "a path")
                    })
                    .map(|l| SourceSpec::Files(FilePaths::List(l)))
                } else {
                    self.bad(&p("paths"), "must be \"from_brief\" or an array of paths");
                    None
                }
            }),
            SourceKind::Findings => {
                let from = self
                    .required(t, path, "from")
                    .and_then(|v| self.string(v, &p("from"), is_local_name, "a step ID"));
                let rounds = self
                    .required(t, path, "rounds")
                    .and_then(|v| self.constant(v, &p("rounds"), "previous"));
                rounds.and(from).map(|from| SourceSpec::Findings { from })
            }
        };
        known.then_some(Source {
            spec: spec?,
            required: required?,
        })
    }

    fn step(&mut self, v: &Value, path: &str) -> Option<Step> {
        let t = self.table(v, path)?;
        let kinds: Vec<&str> = ["role", "gate", "owner_choice", "hand_off"]
            .into_iter()
            .filter(|k| t.contains_key(*k))
            .collect();
        if kinds.len() != 1 {
            self.bad(
                path,
                "a step is exactly one of a role turn (role), a gate (gate), an owner's choice (owner_choice) or a hand-off (hand_off)",
            );
            return None;
        }
        let p = |k: &str| field_key(path, k);
        let allowed: &[&str] = match kinds[0] {
            "role" => &["id", "role", "skip_if", "until", "for_head"],
            "gate" => &["id", "gate", "on_fail", "max_returns"],
            "owner_choice" => &["id", "owner_choice", "skip_if"],
            _ => &["id", "hand_off"],
        };
        self.only(t, path, allowed);
        let known = t.keys().all(|k| allowed.contains(&k.as_str()));
        let id = self
            .required(t, path, "id")
            .and_then(|v| self.string(v, &p("id"), is_local_name, "a step ID"));
        let skip_if = match t.get("skip_if") {
            Some(v) if allowed.contains(&"skip_if") => self.predicate(v, &p("skip_if")).map(Some),
            _ => Some(None),
        };
        let name = |cx: &mut Self, k: &str| {
            cx.required(t, path, k)
                .and_then(|v| cx.string(v, &field_key(path, k), is_local_name, "a name"))
        };
        let kind = match kinds[0] {
            "role" => {
                let role = name(self, "role");
                let until = match t.get("until") {
                    None => Some(false),
                    Some(v) => self
                        .constant(v, &p("until"), "pull_request_open")
                        .map(|()| true),
                };
                let for_head = match t.get("for_head") {
                    None => Some(false),
                    Some(v) => self
                        .constant(v, &p("for_head"), "unreviewed")
                        .map(|()| true),
                };
                (|| {
                    Some(StepKind::RoleTurn {
                        role: role?,
                        skip_if: skip_if?,
                        until_pull_request_open: until?,
                        for_unreviewed_head: for_head?,
                    })
                })()
            }
            "gate" => {
                let gp = p("gate");
                let gates = self.list(&t["gate"], &gp, 1, true, |cx, m, p| {
                    cx.member(m, p, Gate::parse, "gates")
                });
                let on_fail = match (t.get("on_fail"), t.get("max_returns")) {
                    (None, None) => Some(None),
                    (Some(_), None) => {
                        self.bad(&p("max_returns"), "required with on_fail");
                        None
                    }
                    (None, Some(_)) => {
                        self.bad(&p("on_fail"), "required with max_returns");
                        None
                    }
                    (Some(of), Some(mr)) => {
                        let op = p("on_fail");
                        let max_returns = self.int(mr, &p("max_returns"), 0);
                        self.table(of, &op).and_then(|o| {
                            self.only(o, &op, &["enter", "at"]);
                            let enter = self.required(o, &op, "enter").and_then(|v| {
                                self.string(v, &field_key(&op, "enter"), is_local_name, "a loop ID")
                            });
                            let at = self.required(o, &op, "at").and_then(|v| {
                                self.string(v, &field_key(&op, "at"), is_local_name, "a step ID")
                            });
                            (o.len() == 2).then_some(Some(OnFail {
                                enter: enter?,
                                at: at?,
                                max_returns: max_returns?,
                            }))
                        })
                    }
                };
                (|| {
                    Some(StepKind::Gate {
                        gates: gates?,
                        on_fail: on_fail?,
                    })
                })()
            }
            "owner_choice" => {
                let op = p("owner_choice");
                let options_from = self.table(&t["owner_choice"], &op).and_then(|o| {
                    self.only(o, &op, &["options_from"]);
                    let f = self.required(o, &op, "options_from").and_then(|v| {
                        self.string(
                            v,
                            &field_key(&op, "options_from"),
                            is_local_name,
                            "a step ID",
                        )
                    });
                    if o.len() == 1 { f } else { None }
                });
                (|| {
                    Some(StepKind::OwnerChoice {
                        options_from: options_from?,
                        skip_if: skip_if?,
                    })
                })()
            }
            _ => name(self, "hand_off").map(|role| StepKind::HandOff { role }),
        };
        known.then_some(Step {
            id: id?,
            kind: kind?,
        })
    }

    fn loop_(&mut self, v: &Value, path: &str) -> Option<Loop> {
        let t = self.table(v, path)?;
        let allowed = ["id", "steps", "max_rounds", "exit_when", "on_exhausted"];
        self.only(t, path, &allowed);
        let p = |k: &str| field_key(path, k);
        let id = self
            .required(t, path, "id")
            .and_then(|v| self.string(v, &p("id"), is_local_name, "a loop ID"));
        let steps = self.required(t, path, "steps").and_then(|v| {
            self.list(v, &p("steps"), 1, true, |cx, m, p| {
                cx.string(m, p, is_local_name, "a step ID")
            })
        });
        let max_rounds = self
            .required(t, path, "max_rounds")
            .and_then(|v| self.int(v, &p("max_rounds"), 1));
        let exit = self.required(t, path, "exit_when").and_then(|v| {
            self.string(
                v,
                &p("exit_when"),
                |s| exit_when(s).is_some(),
                "of the form <step>.<field> == '<value>'",
            )
            .and_then(|s| exit_when(&s))
        });
        let on_exhausted = self.required(t, path, "on_exhausted").and_then(|v| {
            self.member(
                v,
                &p("on_exhausted"),
                OnExhausted::parse,
                "on_exhausted values",
            )
        });
        let known = t.keys().all(|k| allowed.contains(&k.as_str()));
        known.then_some(Loop {
            id: id?,
            steps: steps?,
            max_rounds: max_rounds?,
            exit_when: exit?,
            on_exhausted: on_exhausted?,
        })
    }

    fn predicate(&mut self, v: &Value, path: &str) -> Option<Predicate> {
        let t = self.table(v, path)?;
        let allowed = [
            "task_class",
            "diff_lines_at_most",
            "paths_only",
            "last_verdict",
            "all",
            "any",
        ];
        let unknown: BTreeSet<&String> = t
            .keys()
            .filter(|k| !allowed.contains(&k.as_str()))
            .collect();
        if !unknown.is_empty() {
            for k in unknown {
                self.bad(
                    &field_key(path, k),
                    format!("`{k}` is not a skip predicate"),
                );
            }
            return None;
        }
        if t.len() != 1 {
            self.bad(
                path,
                "a skip rule is exactly one predicate; combine predicates with all or any",
            );
            return None;
        }
        let (k, v) = t.iter().next()?;
        let p = field_key(path, k);
        match k.as_str() {
            "task_class" => self
                .list(v, &p, 1, true, |cx, m, p| {
                    cx.member(m, p, TaskClass::parse, "task classes")
                })
                .map(Predicate::TaskClass),
            "diff_lines_at_most" => self.int(v, &p, 0).map(Predicate::DiffLinesAtMost),
            "paths_only" => self
                .list(v, &p, 1, false, |cx, m, p| {
                    cx.string(m, p, is_path, "a path")
                })
                .map(Predicate::PathsOnly),
            "last_verdict" => self
                .member(v, &p, Verdict::parse, "verdicts")
                .map(Predicate::LastVerdict),
            "all" => self
                .list(v, &p, 1, false, Self::predicate)
                .map(Predicate::All),
            _ => self
                .list(v, &p, 1, false, Self::predicate)
                .map(Predicate::Any),
        }
    }
}

impl Refusal {
    pub(crate) fn invalid(field: &str, message: impl Into<String>) -> Self {
        Refusal {
            code: RefusalCode::DefinitionInvalid,
            field: field.to_owned(),
            message: message.into(),
        }
    }
}
