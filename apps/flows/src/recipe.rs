//! Recipe assembly (docs/flows.md section 4.3; slice 5 of section 11).
//!
//! A role step's context is assembled by the runner from its role's recipe
//! and enforced, before any model turn:
//!
//! - **Sources in order.** Each source of the recipe becomes one section of
//!   the context, in the order the recipe lists them.
//! - **Exact head.** Every code source (`diff`, `excerpts`, `files`) is read
//!   at one commit, the head the step was started for, and the context
//!   names it. With `head_must_match`, a report must name the same commit or
//!   the step fails with `head_mismatch` ([`Context::check_report_head`]).
//! - **Optional unless marked.** Only a source with `required = true` fails
//!   the step with `context_unavailable`. An empty source is delivered as
//!   empty and says so; an optional source that cannot be had is left out
//!   and the context says which.
//! - **A hard byte cap.** Sources are added in order. A required source that
//!   does not fit fails the step with `context_over_cap`; an optional one is
//!   cut to fit and the cut is stated. The assembled context is never more
//!   than `max_bytes`, counting every text byte and every image byte.
//! - **Recorded.** The context carries its digest and per-source byte
//!   counts, the `recipe_digest` and `source_bytes` of the run ledger's
//!   `step_intent` record (`schemas/flows/v1/record.schema.json`).
//! - **Images only to roles that take them.** A role whose definition does
//!   not set `images = true` never receives an image: each one is replaced
//!   by a line saying it was left out.
//!
//! Assembly is a pure function of the definition, the step, the head, the
//! run's own sources ([`RunSources`]) and the pull-request watch
//! ([`PullRequestWatch`]); it reads nothing else and sends nothing. A
//! failure returns no context, so nothing can be delivered for the step.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::definition::{Definition, FilePaths, OpenedRole, Recipe, Role, SourceSpec, StepKind};
use crate::lists::SourceKind;

/// What the application's pull-request watch serves for a head: the code
/// sources of a recipe. Reads are at the exact commit named; a head the
/// watch has not seen, or a path not in that commit, is [`Unavailable`].
pub trait PullRequestWatch {
    /// The pull request's diff from its merge base to `head`, unified.
    fn diff(&self, head: &str) -> Result<String, Unavailable>;
    /// The file at `path` in commit `head`.
    fn file(&self, head: &str, path: &str) -> Result<FileAt, Unavailable>;
}

/// Why a source cannot be had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unavailable {
    pub reason: String,
}

impl Unavailable {
    pub fn new(reason: impl Into<String>) -> Self {
        Unavailable {
            reason: reason.into(),
        }
    }
}

/// A file as the watch serves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileAt {
    Text(String),
    Image { media_type: String, bytes: Vec<u8> },
}

/// One piece of an assembled context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Image {
        name: String,
        media_type: String,
        bytes: Vec<u8>,
    },
}

impl Part {
    /// The bytes this part counts against the cap.
    pub fn len(&self) -> u64 {
        match self {
            Part::Text(t) => t.len() as u64,
            Part::Image { bytes, .. } => bytes.len() as u64,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A run-local source as the run's records hold it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Supply<T> {
    Have(T),
    /// Nothing yet (no earlier findings, no gate report): not unavailable.
    Empty,
    Unavailable(String),
}

/// The sources a run holds itself, from its work item and its reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSources {
    /// The work item's brief and acceptance criteria, with any images.
    pub brief: Supply<Vec<Part>>,
    /// The paths the brief names, for `files` with `paths = "from_brief"`.
    pub brief_paths: Vec<String>,
    pub plan: Supply<String>,
    /// Earlier review findings, by the step that reported them. A step with
    /// no entry has reported none yet.
    pub findings: BTreeMap<String, Supply<String>>,
    pub gate_report: Supply<String>,
    pub handover: Supply<String>,
}

impl Default for RunSources {
    fn default() -> Self {
        RunSources {
            brief: Supply::Empty,
            brief_paths: Vec::new(),
            plan: Supply::Empty,
            findings: BTreeMap::new(),
            gate_report: Supply::Empty,
            handover: Supply::Empty,
        }
    }
}

/// What became of one source of the recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceState {
    Delivered,
    /// Delivered as empty, saying so.
    Empty,
    /// Cut to fit the cap; the cut is stated. `full_bytes` is what the
    /// whole section would have been.
    Cut {
        full_bytes: u64,
    },
    /// An optional source left out. `stated` is false only when the cap
    /// left no room even for the line saying so; the record still says it.
    LeftOut {
        reason: String,
        stated: bool,
    },
}

/// One source's part of the assembled context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceRecord {
    pub kind: SourceKind,
    pub required: bool,
    /// The bytes of its section as delivered, statements included.
    pub bytes: u64,
    pub state: SourceState,
    /// Images replaced by a statement because the role takes text only.
    pub images_stripped: u32,
}

/// An assembled context, ready to hand over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub step: String,
    pub role: String,
    /// The head every code source was read at, if the step has one.
    pub head: Option<String>,
    pub head_must_match: bool,
    pub parts: Vec<Part>,
    /// Every part's bytes; never more than `max_bytes`.
    pub bytes: u64,
    pub max_bytes: u64,
    /// `sha256:` over the parts, in order, each framed with its kind and
    /// length (see [`context_digest`]).
    pub digest: String,
    /// One per recipe source, in the recipe's order.
    pub sources: Vec<SourceRecord>,
}

impl Context {
    /// The `source_bytes` of the run ledger's `step_intent`: each source
    /// kind's delivered bytes, summed over sources of that kind.
    pub fn source_bytes(&self) -> BTreeMap<&'static str, u64> {
        let mut m = BTreeMap::new();
        for s in &self.sources {
            *m.entry(s.kind.as_str()).or_insert(0) += s.bytes;
        }
        m
    }

    /// Whether a report naming `reported` may stand for this context: with
    /// `head_must_match`, it must name the head the context was read at.
    pub fn check_report_head(&self, reported: Option<&str>) -> Result<(), RecipeError> {
        if !self.head_must_match || reported == self.head.as_deref() {
            return Ok(());
        }
        Err(RecipeError::HeadMismatch {
            step: self.step.clone(),
            delivered: self.head.clone(),
            reported: reported.map(str::to_owned),
        })
    }
}

/// Why a step's context cannot be assembled, or a report cannot stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeError {
    /// The step is not in the definition.
    UnknownStep { step: String },
    /// The step is not a role turn of an opened role, so it has no recipe.
    NoRecipe { step: String },
    /// A required source cannot be had.
    ContextUnavailable {
        step: String,
        index: usize,
        source: SourceKind,
        reason: String,
    },
    /// A required source does not fit in what the cap leaves.
    ContextOverCap {
        step: String,
        index: usize,
        source: SourceKind,
        needed: u64,
        room: u64,
    },
    /// The report names another head than the one delivered.
    HeadMismatch {
        step: String,
        delivered: Option<String>,
        reported: Option<String>,
    },
}

impl RecipeError {
    /// The step failure code of docs/flows.md, or the definition problem.
    pub fn code(&self) -> &'static str {
        match self {
            RecipeError::UnknownStep { .. } => "unknown_step",
            RecipeError::NoRecipe { .. } => "no_recipe",
            RecipeError::ContextUnavailable { .. } => "context_unavailable",
            RecipeError::ContextOverCap { .. } => "context_over_cap",
            RecipeError::HeadMismatch { .. } => "head_mismatch",
        }
    }
}

impl std::fmt::Display for RecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecipeError::UnknownStep { step } => write!(f, "recipe: no step `{step}`"),
            RecipeError::NoRecipe { step } => {
                write!(f, "recipe: step `{step}` is not a role turn with a recipe")
            }
            RecipeError::ContextUnavailable {
                step,
                index,
                source,
                reason,
            } => write!(
                f,
                "recipe: step `{step}`: required source {index} ({source}) unavailable: {reason}"
            ),
            RecipeError::ContextOverCap {
                step,
                index,
                source,
                needed,
                room,
            } => write!(
                f,
                "recipe: step `{step}`: required source {index} ({source}) needs {needed} bytes, {room} left under the cap"
            ),
            RecipeError::HeadMismatch {
                step,
                delivered,
                reported,
            } => write!(
                f,
                "recipe: step `{step}`: delivered at {}, report names {}",
                delivered.as_deref().unwrap_or("no head"),
                reported.as_deref().unwrap_or("no head")
            ),
        }
    }
}

impl std::error::Error for RecipeError {}

/// Assembles the context of `step` at `head` from its role's recipe.
pub fn assemble(
    def: &Definition,
    step: &str,
    head: Option<&str>,
    run: &RunSources,
    watch: &dyn PullRequestWatch,
) -> Result<Context, RecipeError> {
    let s = def
        .steps
        .iter()
        .find(|s| s.id == step)
        .ok_or_else(|| RecipeError::UnknownStep { step: step.into() })?;
    let StepKind::RoleTurn {
        role: role_name, ..
    } = &s.kind
    else {
        return Err(RecipeError::NoRecipe { step: step.into() });
    };
    let (role, recipe) = def
        .roles
        .get(role_name)
        .and_then(Role::opened)
        .and_then(|r| Some((r, def.recipes.get(&r.recipe)?)))
        .ok_or_else(|| RecipeError::NoRecipe { step: step.into() })?;
    Assembly {
        step,
        head,
        role,
        recipe,
        run,
        watch,
        parts: Vec::new(),
        used: 0,
        sources: Vec::new(),
    }
    .run(role_name)
}

struct Assembly<'a> {
    step: &'a str,
    head: Option<&'a str>,
    role: &'a OpenedRole,
    recipe: &'a Recipe,
    run: &'a RunSources,
    watch: &'a dyn PullRequestWatch,
    parts: Vec<Part>,
    used: u64,
    sources: Vec<SourceRecord>,
}

/// A source's body before the cap is applied.
enum Body {
    Have(Vec<Part>),
    Empty,
    Unavailable(String),
}

/// One recipe source, read but not yet placed under the cap.
struct Read {
    index: usize,
    kind: SourceKind,
    required: bool,
    header: Part,
    body: Result<(Vec<Part>, u32, bool), String>,
}

impl Read {
    /// The bytes of the whole section, or 0 for one that cannot be had.
    fn full(&self) -> u64 {
        match &self.body {
            Ok((parts, ..)) => self.header.len() + parts.iter().map(Part::len).sum::<u64>(),
            Err(_) => 0,
        }
    }
}

impl Assembly<'_> {
    fn run(mut self, role_name: &str) -> Result<Context, RecipeError> {
        let max = self.recipe.max_bytes;
        let opening = Part::Text(format!(
            "Context for step `{}` at head {}.\n",
            self.step,
            self.head
                .map_or("(none yet)".to_owned(), |h| format!("`{h}`"))
        ));
        // A recipe whose cap cannot hold even this line delivers nothing:
        // the first source is the one that does not fit.
        if opening.len() <= max {
            self.used = opening.len();
            self.parts.push(opening);
        }
        // Read every source first: a required one that cannot be had fails
        // the step before anything is placed.
        let mut reads = Vec::new();
        for (index, src) in self.recipe.sources.iter().enumerate() {
            let read = self.read(index, &src.spec, src.required);
            if let (true, Err(reason)) = (read.required, &read.body) {
                return Err(RecipeError::ContextUnavailable {
                    step: self.step.into(),
                    index,
                    source: read.kind,
                    reason: reason.clone(),
                });
            }
            reads.push(read);
        }
        // Place them in order. An optional source is cut around the required
        // sources after it, so a long optional source never crowds out a
        // required one listed later.
        let mut reserved: u64 = reads.iter().filter(|r| r.required).map(Read::full).sum();
        for read in reads {
            if read.required {
                reserved -= read.full();
            }
            let limit = self.room().saturating_sub(reserved);
            self.place(read, limit)?;
        }
        let digest = context_digest(&self.parts);
        Ok(Context {
            step: self.step.to_owned(),
            role: role_name.to_owned(),
            head: self.head.map(str::to_owned),
            head_must_match: self.recipe.head_must_match,
            bytes: self.used,
            max_bytes: max,
            parts: self.parts,
            digest,
            sources: self.sources,
        })
    }

    fn room(&self) -> u64 {
        self.recipe.max_bytes.saturating_sub(self.used)
    }

    fn read(&self, index: usize, spec: &SourceSpec, required: bool) -> Read {
        let body = match self.body(spec) {
            Body::Unavailable(reason) => Err(reason),
            Body::Empty => Ok((vec![Part::Text("(none yet)\n".into())], 0, true)),
            Body::Have(parts) => {
                let (parts, stripped) = self.strip_images(parts);
                Ok((parts, stripped, false))
            }
        };
        Read {
            index,
            kind: kind_of(spec),
            required,
            header: Part::Text(format!("\n## {}\n", label(spec))),
            body,
        }
    }

    /// Places one source within `limit` bytes.
    fn place(&mut self, read: Read, limit: u64) -> Result<(), RecipeError> {
        let full = read.full();
        let Read {
            index,
            kind,
            required,
            header,
            body,
        } = read;
        let (body, images_stripped, empty) = match body {
            Ok(b) => b,
            Err(reason) => {
                self.left_out(kind, reason, limit);
                return Ok(());
            }
        };
        if full <= limit {
            self.push(header);
            for p in body {
                self.push(p);
            }
            self.sources.push(SourceRecord {
                kind,
                required,
                bytes: full,
                state: if empty {
                    SourceState::Empty
                } else {
                    SourceState::Delivered
                },
                images_stripped,
            });
            return Ok(());
        }
        if required {
            return Err(RecipeError::ContextOverCap {
                step: self.step.into(),
                index,
                source: kind,
                needed: full,
                room: limit,
            });
        }
        self.cut(kind, header, body, full, images_stripped, limit);
        Ok(())
    }

    /// Cuts an optional section to fit `limit`: whole parts while they fit,
    /// then as much of the next text part as fits, then the statement of
    /// the cut.
    fn cut(
        &mut self,
        kind: SourceKind,
        header: Part,
        body: Vec<Part>,
        full: u64,
        stripped: u32,
        limit: u64,
    ) {
        // The statement is reserved at its longest: the delivered count can
        // only be shorter than the full one.
        let reserve = cut_statement(kind, full, full).len() as u64;
        if header.len() + reserve > limit {
            self.left_out(kind, "no room under the cap".into(), limit);
            return;
        }
        let start = self.used;
        let mut budget = limit - reserve - header.len();
        self.push(header);
        for p in body {
            if p.len() <= budget {
                budget -= p.len();
                self.push(p);
                continue;
            }
            if let Part::Text(t) = p {
                let piece = prefix_within(&t, budget as usize);
                if !piece.is_empty() {
                    self.push(Part::Text(piece.to_owned()));
                }
            }
            break;
        }
        let delivered = self.used - start;
        self.push(Part::Text(cut_statement(kind, delivered, full)));
        self.sources.push(SourceRecord {
            kind,
            required: false,
            bytes: self.used - start,
            state: SourceState::Cut { full_bytes: full },
            images_stripped: stripped,
        });
    }

    /// An optional source left out, said in the context if `limit` allows.
    fn left_out(&mut self, kind: SourceKind, reason: String, limit: u64) {
        let line = Part::Text(format!("\n[{kind} left out: {reason}]\n"));
        let stated = line.len() <= limit;
        let bytes = if stated { line.len() } else { 0 };
        if stated {
            self.push(line);
        }
        self.sources.push(SourceRecord {
            kind,
            required: false,
            bytes,
            state: SourceState::LeftOut { reason, stated },
            images_stripped: 0,
        });
    }

    fn push(&mut self, p: Part) {
        self.used += p.len();
        self.parts.push(p);
    }

    /// Replaces every image with a statement when the role takes text only.
    fn strip_images(&self, parts: Vec<Part>) -> (Vec<Part>, u32) {
        if self.role.images {
            return (parts, 0);
        }
        let mut stripped = 0;
        let out = parts
            .into_iter()
            .map(|p| match p {
                Part::Image { name, .. } => {
                    stripped += 1;
                    Part::Text(format!(
                        "[image `{name}` left out: this role takes text only]\n"
                    ))
                }
                text => text,
            })
            .collect();
        (out, stripped)
    }

    fn body(&self, spec: &SourceSpec) -> Body {
        match spec {
            SourceSpec::Brief => supply(&self.run.brief, Clone::clone),
            SourceSpec::Plan => supply(&self.run.plan, |t| vec![Part::Text(line_end(t))]),
            SourceSpec::GateReport => {
                supply(&self.run.gate_report, |t| vec![Part::Text(line_end(t))])
            }
            SourceSpec::Handover => supply(&self.run.handover, |t| vec![Part::Text(line_end(t))]),
            SourceSpec::Findings { from } => match self.run.findings.get(from) {
                None => Body::Empty,
                Some(s) => supply(s, |t| vec![Part::Text(line_end(t))]),
            },
            SourceSpec::Diff => match self.diff() {
                Ok(d) if d.is_empty() => Body::Empty,
                Ok(d) => Body::Have(vec![Part::Text(line_end(&d))]),
                Err(u) => Body::Unavailable(u.reason),
            },
            SourceSpec::Excerpts { lines } => self.excerpts(*lines),
            SourceSpec::Files(paths) => {
                let list = match paths {
                    FilePaths::FromBrief => &self.run.brief_paths,
                    FilePaths::List(l) => l,
                };
                self.files(list)
            }
        }
    }

    fn diff(&self) -> Result<String, Unavailable> {
        let head = self
            .head
            .ok_or_else(|| Unavailable::new("the step has no head yet"))?;
        self.watch.diff(head)
    }

    fn files(&self, paths: &[String]) -> Body {
        let Some(head) = self.head else {
            return Body::Unavailable("the step has no head yet".into());
        };
        if paths.is_empty() {
            return Body::Empty;
        }
        let mut parts = Vec::new();
        for path in paths {
            match self.watch.file(head, path) {
                Ok(FileAt::Text(t)) => {
                    parts.push(Part::Text(format!("### {path}\n{}", line_end(&t))));
                }
                Ok(FileAt::Image { media_type, bytes }) => {
                    parts.push(Part::Text(format!("### {path}\n")));
                    parts.push(Part::Image {
                        name: path.clone(),
                        media_type,
                        bytes,
                    });
                }
                Err(u) => return Body::Unavailable(format!("{path}: {}", u.reason)),
            }
        }
        Body::Have(parts)
    }

    /// Lines of the changed files at the head, `lines` either side of each
    /// hunk of the diff's new side.
    fn excerpts(&self, lines: u64) -> Body {
        let (head, diff) = match (self.head, self.diff()) {
            (Some(h), Ok(d)) => (h, d),
            (_, Err(u)) => return Body::Unavailable(format!("needs the diff: {}", u.reason)),
            (None, Ok(_)) => return Body::Unavailable("the step has no head yet".into()),
        };
        let hunks = match new_side_hunks(&diff) {
            Ok(h) => h,
            Err(e) => return Body::Unavailable(format!("the diff could not be read: {e}")),
        };
        if hunks.is_empty() {
            return Body::Empty;
        }
        let mut out = String::new();
        for (path, ranges) in hunks {
            let text = match self.watch.file(head, &path) {
                Ok(FileAt::Text(t)) => t,
                // An image or binary file has no lines to excerpt.
                Ok(FileAt::Image { .. }) => continue,
                Err(u) => return Body::Unavailable(format!("{path}: {}", u.reason)),
            };
            let file: Vec<&str> = text.lines().collect();
            for (from, to) in merge(ranges, lines, file.len() as u64) {
                let _ = writeln!(out, "### {path} (lines {from}-{to})");
                for n in from..=to {
                    let _ = writeln!(out, "{n}: {}", file[(n - 1) as usize]);
                }
            }
        }
        if out.is_empty() {
            Body::Empty
        } else {
            Body::Have(vec![Part::Text(out)])
        }
    }
}

fn supply<T>(s: &Supply<T>, f: impl Fn(&T) -> Vec<Part>) -> Body {
    match s {
        Supply::Have(t) => {
            let parts = f(t);
            if parts.iter().all(Part::is_empty) {
                Body::Empty
            } else {
                Body::Have(parts)
            }
        }
        Supply::Empty => Body::Empty,
        Supply::Unavailable(r) => Body::Unavailable(r.clone()),
    }
}

fn kind_of(spec: &SourceSpec) -> SourceKind {
    match spec {
        SourceSpec::Brief => SourceKind::Brief,
        SourceSpec::Plan => SourceKind::Plan,
        SourceSpec::GateReport => SourceKind::GateReport,
        SourceSpec::Handover => SourceKind::Handover,
        SourceSpec::Diff => SourceKind::Diff,
        SourceSpec::Excerpts { .. } => SourceKind::Excerpts,
        SourceSpec::Files(_) => SourceKind::Files,
        SourceSpec::Findings { .. } => SourceKind::Findings,
    }
}

fn label(spec: &SourceSpec) -> String {
    match spec {
        SourceSpec::Findings { from } => format!("findings (from `{from}`, previous rounds)"),
        SourceSpec::Excerpts { lines } => format!("excerpts ({lines} lines around the diff)"),
        other => kind_of(other).as_str().to_owned(),
    }
}

fn cut_statement(kind: SourceKind, delivered: u64, full: u64) -> String {
    format!("\n[{kind} cut to stay under the cap: {delivered} of {full} bytes delivered]\n")
}

fn line_end(t: &str) -> String {
    if t.is_empty() || t.ends_with('\n') {
        t.to_owned()
    } else {
        format!("{t}\n")
    }
}

/// The longest prefix of `t` of at most `max` bytes that ends on a
/// character boundary.
fn prefix_within(t: &str, max: usize) -> &str {
    if t.len() <= max {
        return t;
    }
    let mut end = max;
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    &t[..end]
}

/// One changed file's path and its new-side hunks, `(start, count)`.
type FileHunks = (String, Vec<(u64, u64)>);

/// Each changed file's new-side hunks, in diff order. A deleted file
/// (`+++ /dev/null`) has none.
///
/// A hunk's body is read by its `@@` counts, so a line inside it is never a
/// header, whatever its text: an added line `++ x` appears as `+++ x` and
/// stays a line of its hunk. A `+++ ` header is accepted only between hunks,
/// straight after its `--- ` line. A diff this cannot read (a header path
/// it does not understand, a malformed hunk) is an error with its reason,
/// never a silently shorter list.
fn new_side_hunks(diff: &str) -> Result<Vec<FileHunks>, String> {
    let mut out: Vec<FileHunks> = Vec::new();
    let mut current: Option<usize> = None;
    // Lines of the current hunk still to come, old side and new side.
    let (mut old_left, mut new_left) = (0u64, 0u64);
    let mut after_minus = false;
    for (n, line) in diff.lines().enumerate() {
        let at = n + 1;
        if old_left > 0 || new_left > 0 {
            match line.as_bytes().first() {
                // Some tools drop the space of an empty context line.
                Some(b' ') | None => {
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
                Some(b'-') => old_left = old_left.saturating_sub(1),
                Some(b'+') => new_left = new_left.saturating_sub(1),
                // `\ No newline at end of file` counts for neither side.
                Some(b'\\') => {}
                Some(_) => {
                    return Err(format!("diff line {at}: not a line of the hunk it is in"));
                }
            }
            continue;
        }
        if line.starts_with("--- ") {
            after_minus = true;
            continue;
        }
        if let Some(path) = line.strip_prefix("+++ ") {
            if !after_minus {
                return Err(format!(
                    "diff line {at}: a `+++` header with no `---` before it"
                ));
            }
            after_minus = false;
            current = match header_path(path).map_err(|e| format!("diff line {at}: {e}"))? {
                None => None,
                Some(p) => {
                    out.push((p, Vec::new()));
                    Some(out.len() - 1)
                }
            };
            continue;
        }
        after_minus = false;
        if let Some(rest) = line.strip_prefix("@@ ") {
            let (old, new) = hunk_counts(rest)
                .ok_or_else(|| format!("diff line {at}: a hunk header it cannot read"))?;
            old_left = old;
            new_left = new.1;
            if let Some(i) = current {
                out[i].1.push(new);
            }
        }
        // Anything else between hunks (`diff --git`, `index`, modes,
        // renames) names no lines.
    }
    out.retain(|(_, r)| !r.is_empty());
    Ok(out)
}

/// The path a `+++ ` header names on the new side: `None` for a deleted
/// file (`/dev/null`). Git writes `b/PATH`, or `"b/PATH"` with C-style
/// escapes when the path has unusual characters.
fn header_path(raw: &str) -> Result<Option<String>, String> {
    // A header may end with a tab and a timestamp.
    let raw = raw.split('\t').next().unwrap_or(raw);
    if raw == "/dev/null" {
        return Ok(None);
    }
    let path = if raw.starts_with('"') {
        unquote(raw)?
    } else {
        raw.to_owned()
    };
    match path.strip_prefix("b/") {
        Some(p) if !p.is_empty() => Ok(Some(p.to_owned())),
        _ => Err(format!("a `+++` path without the `b/` prefix: {raw}")),
    }
}

/// A git-quoted path: `"..."` with `\\`, `\"`, `\a`, `\b`, `\f`, `\n`, `\r`,
/// `\t`, `\v` and three-digit octal bytes, which together are UTF-8.
fn unquote(q: &str) -> Result<String, String> {
    let inner = q
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .ok_or_else(|| format!("an unterminated quoted path: {q}"))?;
    let mut bytes = Vec::with_capacity(inner.len());
    let mut it = inner.bytes();
    while let Some(b) = it.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        let e = it
            .next()
            .ok_or_else(|| format!("a quoted path ends in `\\`: {q}"))?;
        bytes.push(match e {
            b'\\' => b'\\',
            b'"' => b'"',
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            b'0'..=b'7' => {
                let (d2, d3) = (it.next(), it.next());
                match (d2, d3) {
                    (Some(d2 @ b'0'..=b'7'), Some(d3 @ b'0'..=b'7')) => {
                        let v = u32::from(e - b'0') * 64
                            + u32::from(d2 - b'0') * 8
                            + u32::from(d3 - b'0');
                        u8::try_from(v).map_err(|_| format!("an octal escape above 255 in {q}"))?
                    }
                    _ => return Err(format!("a short octal escape in {q}")),
                }
            }
            other => return Err(format!("an unknown escape `\\{}` in {q}", other as char)),
        });
    }
    String::from_utf8(bytes).map_err(|_| format!("a quoted path that is not UTF-8: {q}"))
}

/// `-a,b +c,d @@ ...` → `(b, (c, d))`; a missing count is 1.
fn hunk_counts(rest: &str) -> Option<(u64, (u64, u64))> {
    let mut words = rest.split_whitespace();
    let (minus, plus) = (words.next()?, words.next()?);
    let side = |w: &str, sign: char| -> Option<(u64, u64)> {
        let mut it = w.strip_prefix(sign)?.splitn(2, ',');
        let start = it.next()?.parse().ok()?;
        let count = it.next().map_or(Some(1), |c| c.parse().ok())?;
        Some((start, count))
    };
    let (_, old) = side(minus, '-')?;
    let new = side(plus, '+')?;
    Some((old, new))
}

/// The line ranges to show, 1-based and inclusive, widened by `context`,
/// clamped to the file and merged where they touch.
fn merge(hunks: Vec<(u64, u64)>, context: u64, len: u64) -> Vec<(u64, u64)> {
    let mut ranges: Vec<(u64, u64)> = hunks
        .into_iter()
        .filter(|_| len > 0)
        .map(|(start, count)| {
            let last = start + count.max(1) - 1;
            (
                start.saturating_sub(context).max(1),
                (last + context).min(len),
            )
        })
        .filter(|(a, b)| a <= b)
        .collect();
    ranges.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

/// The digest of an assembled context: `sha256:` over each part in order,
/// a text part as `T`, its length (8 bytes, big-endian) and its bytes, an
/// image as `I`, then its name, media type and bytes, each length-prefixed
/// the same way.
pub fn context_digest(parts: &[Part]) -> String {
    let mut buf = Vec::new();
    let field = |buf: &mut Vec<u8>, b: &[u8]| {
        buf.extend_from_slice(&(b.len() as u64).to_be_bytes());
        buf.extend_from_slice(b);
    };
    for p in parts {
        match p {
            Part::Text(t) => {
                buf.push(b'T');
                field(&mut buf, t.as_bytes());
            }
            Part::Image {
                name,
                media_type,
                bytes,
            } => {
                buf.push(b'I');
                field(&mut buf, name.as_bytes());
                field(&mut buf, media_type.as_bytes());
                field(&mut buf, bytes);
            }
        }
    }
    let sum = mitzo_crypto_provider::digest::sha256(&buf);
    let mut s = String::from("sha256:");
    for b in sum {
        let _ = write!(s, "{b:02x}");
    }
    s
}
