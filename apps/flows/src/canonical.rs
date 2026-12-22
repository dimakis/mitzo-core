//! The canonical form of a definition and its digest (docs/flows.md
//! section 5). Two documents that mean the same have one canonical form,
//! so one digest.
//!
//! The canonical form is a TOML 1.0 document, written by this module
//! rather than by a serializer so that it does not change with a
//! dependency:
//!
//! - Keys are in byte order in every table. The top level's values come
//!   first, then its tables in key order: `[[loops]]`, `[recipes.<name>]`,
//!   `[roles.<name>]`, `[[steps]]`. A blank line separates sections.
//! - Below a section, every table is an inline table and every array is on
//!   one line: `{ a = 1, b = "x" }`, `["a", "b"]`.
//! - A value equal to its default is left out: `images = false`,
//!   `fresh_starts = 0`, `required = false`, `head_must_match = false`,
//!   `output = "done"`.
//! - Lists that are sets are sorted: a grant's tools, a gate step's gates,
//!   a `task_class` list and a `paths_only` list. Loops are sorted by ID,
//!   since nothing depends on their order. Steps, recipe sources, a loop's
//!   steps, a `files` list and the members of `all` and `any` keep their
//!   order, which means something.
//! - Strings are basic strings with `"`, `\` and control characters
//!   escaped; integers are decimal; a float always has a `.` or an exponent.
//!   The document ends with a newline.
//!
//! The digest is `sha256:` and the lower-case hex SHA-256 of the canonical
//! form's UTF-8 bytes.

use std::fmt::Write as _;

use crate::definition::*;
use crate::lists::{OnExhausted, ReportKind};

/// The canonical TOML of `d`.
pub fn canonical(d: &Definition) -> String {
    let mut out = String::new();
    let top = [
        ("flow_id", string(&d.flow_id)),
        ("max_wall_time", string(&d.max_wall_time.to_string())),
        ("scorecard_schema", d.scorecard_schema.to_string()),
        ("version", d.version.to_string()),
    ];
    for (k, v) in top {
        let _ = writeln!(out, "{k} = {v}");
    }

    let mut loops: Vec<&Loop> = d.loops.iter().collect();
    loops.sort_by(|a, b| a.id.cmp(&b.id));
    for l in loops {
        section(&mut out, "[[loops]]", &loop_fields(l));
    }
    for (name, r) in &d.recipes {
        section(&mut out, &format!("[recipes.{name}]"), &recipe_fields(r));
    }
    for (name, r) in &d.roles {
        section(&mut out, &format!("[roles.{name}]"), &role_fields(r));
    }
    for s in &d.steps {
        section(&mut out, "[[steps]]", &step_fields(s));
    }
    out
}

/// The definition digest: `sha256:<hex>` of the canonical form.
pub fn digest(d: &Definition) -> String {
    digest_of(&canonical(d))
}

/// The digest of a canonical form already written.
pub fn digest_of(canonical: &str) -> String {
    let sum = mitzo_crypto_provider::digest::sha256(canonical.as_bytes());
    let mut s = String::from("sha256:");
    for b in sum {
        let _ = write!(s, "{b:02x}");
    }
    s
}

type Fields = Vec<(&'static str, String)>;

fn section(out: &mut String, header: &str, fields: &Fields) {
    let mut fields = fields.clone();
    fields.sort_by(|a, b| a.0.cmp(b.0));
    let _ = writeln!(out, "\n{header}");
    for (k, v) in fields {
        let _ = writeln!(out, "{k} = {v}");
    }
}

fn inline(fields: Fields) -> String {
    let mut fields = fields;
    fields.sort_by(|a, b| a.0.cmp(b.0));
    if fields.is_empty() {
        return "{}".into();
    }
    let body: Vec<String> = fields
        .into_iter()
        .map(|(k, v)| format!("{k} = {v}"))
        .collect();
    format!("{{ {} }}", body.join(", "))
}

fn array(items: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", items.into_iter().collect::<Vec<_>>().join(", "))
}

fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    array(items.into_iter().map(string))
}

fn sorted_strings<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let mut v: Vec<&str> = items.into_iter().collect();
    v.sort_unstable();
    strings(v)
}

/// A TOML basic string.
pub(crate) fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn float(f: f64) -> String {
    let s = format!("{f}");
    if s.contains(['.', 'e', 'E']) {
        s
    } else {
        format!("{s}.0")
    }
}

fn role_fields(r: &Role) -> Fields {
    match r {
        Role::External { filled_by } => vec![
            ("filled_by", string(filled_by)),
            ("kind", string("external")),
        ],
        Role::Opened(r) => {
            let mut f: Fields = vec![
                ("kind", string(r.kind.as_str())),
                (
                    "route",
                    inline(vec![
                        ("harness", string(&r.route.harness)),
                        ("account", string(&r.route.account)),
                        ("model", string(&r.route.model)),
                        ("effort", string(&r.route.effort)),
                    ]),
                ),
                ("mode", string(r.mode.as_str())),
                (
                    "profile",
                    inline(vec![
                        ("id", string(&r.profile.id)),
                        ("revision", r.profile.revision.to_string()),
                    ]),
                ),
                ("budget", inline(budget_fields(&r.budget))),
                (
                    "grant",
                    inline(vec![
                        ("working_copy", string(r.grant.working_copy.as_str())),
                        ("network", string(r.grant.network.as_str())),
                        (
                            "tools",
                            sorted_strings(r.grant.tools.iter().map(String::as_str)),
                        ),
                    ]),
                ),
                ("recipe", string(&r.recipe)),
            ];
            if r.images {
                f.push(("images", "true".into()));
            }
            if let Some(x) = r.retire_at_context {
                f.push(("retire_at_context", float(x)));
            }
            f
        }
    }
}

fn budget_fields(b: &Budget) -> Fields {
    let mut f: Fields = vec![("requests", b.requests.to_string())];
    if let Some(t) = b.turns {
        f.push(("turns", t.to_string()));
    }
    if b.fresh_starts != 0 {
        f.push(("fresh_starts", b.fresh_starts.to_string()));
    }
    f
}

/// A recipe's sources as the canonical form writes them.
pub(crate) fn sources(r: &Recipe) -> String {
    array(r.sources.iter().map(source))
}

fn recipe_fields(r: &Recipe) -> Fields {
    let mut f: Fields = vec![
        ("sources", sources(r)),
        ("max_bytes", r.max_bytes.to_string()),
    ];
    if r.head_must_match {
        f.push(("head_must_match", "true".into()));
    }
    if r.output != ReportKind::Done {
        f.push(("output", string(r.output.as_str())));
    }
    f
}

fn source(s: &Source) -> String {
    let mut f: Fields = match &s.spec {
        SourceSpec::Brief => vec![("source", string("brief"))],
        SourceSpec::Plan => vec![("source", string("plan"))],
        SourceSpec::GateReport => vec![("source", string("gate_report"))],
        SourceSpec::Handover => vec![("source", string("handover"))],
        SourceSpec::Diff => vec![("source", string("diff")), ("at", string("head"))],
        SourceSpec::Excerpts { lines } => vec![
            ("source", string("excerpts")),
            ("around", string("diff")),
            ("lines", lines.to_string()),
        ],
        SourceSpec::Files(FilePaths::FromBrief) => {
            vec![("source", string("files")), ("paths", string("from_brief"))]
        }
        SourceSpec::Files(FilePaths::List(l)) => {
            vec![
                ("source", string("files")),
                ("paths", strings(l.iter().map(String::as_str))),
            ]
        }
        SourceSpec::Findings { from } => vec![
            ("source", string("findings")),
            ("from", string(from)),
            ("rounds", string("previous")),
        ],
    };
    if s.required {
        f.push(("required", "true".into()));
    }
    inline(f)
}

fn step_fields(s: &Step) -> Fields {
    let mut f: Fields = vec![("id", string(&s.id))];
    match &s.kind {
        StepKind::RoleTurn {
            role,
            skip_if,
            until_pull_request_open,
            for_unreviewed_head,
        } => {
            f.push(("role", string(role)));
            if let Some(p) = skip_if {
                f.push(("skip_if", predicate(p)));
            }
            if *until_pull_request_open {
                f.push(("until", string("pull_request_open")));
            }
            if *for_unreviewed_head {
                f.push(("for_head", string("unreviewed")));
            }
        }
        StepKind::Gate { gates, on_fail } => {
            f.push(("gate", sorted_strings(gates.iter().map(|g| g.as_str()))));
            if let Some(of) = on_fail {
                f.push((
                    "on_fail",
                    inline(vec![("enter", string(&of.enter)), ("at", string(&of.at))]),
                ));
                f.push(("max_returns", of.max_returns.to_string()));
            }
        }
        StepKind::OwnerChoice {
            options_from,
            skip_if,
        } => {
            f.push((
                "owner_choice",
                inline(vec![("options_from", string(options_from))]),
            ));
            if let Some(p) = skip_if {
                f.push(("skip_if", predicate(p)));
            }
        }
        StepKind::HandOff { role } => f.push(("hand_off", string(role))),
    }
    f
}

fn loop_fields(l: &Loop) -> Fields {
    vec![
        ("id", string(&l.id)),
        ("steps", strings(l.steps.iter().map(String::as_str))),
        ("max_rounds", l.max_rounds.to_string()),
        ("exit_when", string(&l.exit_when.to_string())),
        (
            "on_exhausted",
            string(match l.on_exhausted {
                OnExhausted::Stop => "stop",
                OnExhausted::ContinueToGate => "continue_to_gate",
            }),
        ),
    ]
}

pub(crate) fn predicate(p: &Predicate) -> String {
    let (k, v) = match p {
        Predicate::TaskClass(l) => ("task_class", sorted_strings(l.iter().map(|t| t.as_str()))),
        Predicate::DiffLinesAtMost(n) => ("diff_lines_at_most", n.to_string()),
        Predicate::PathsOnly(l) => ("paths_only", sorted_strings(l.iter().map(String::as_str))),
        Predicate::LastVerdict(v) => ("last_verdict", string(v.as_str())),
        Predicate::All(ps) => ("all", array(ps.iter().map(predicate))),
        Predicate::Any(ps) => ("any", array(ps.iter().map(predicate))),
    };
    inline(vec![(k, v)])
}
