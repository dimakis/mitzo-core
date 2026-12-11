//! Scenario files: format, validation and loading.
//!
//! A scenario is a language-neutral TOML file, `<id>.toml`, in the scenario
//! directory:
//!
//! ```toml
//! format = 1                 # scenario format version
//! id = "deny-by-policy"      # must equal the file name without `.toml`
//! row = "2"                  # the transition-table row this scenario checks
//! title = "Policy denies a proposed operation"
//!
//! [[step]]
//! action = "propose"         # an action the adapter understands
//! input = { tool = "x" }     # optional, passed to the adapter as is
//!
//! [[step]]
//! action = "observe"
//! expect = { state = "denied" }   # optional; the observation must equal it
//! ```
//!
//! Loading fails closed. Every problem in the directory is reported, and any
//! problem refuses the whole suite: a scenario that cannot be loaded is never
//! quietly left out. The directory may hold only `*.toml` scenario files and a
//! `README.md`, so a misnamed or misplaced scenario is an error rather than a
//! scenario that silently never runs.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::rows::RowIds;

/// The scenario format version this runner reads.
pub const FORMAT_VERSION: u32 = 1;

/// Longest accepted scenario ID.
const MAX_SCENARIO_ID_LEN: usize = 80;

/// A validated scenario.
#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    /// Unique ID, equal to the file stem.
    pub id: String,
    /// The transition-table row this scenario checks.
    pub row: String,
    /// One-line description.
    pub title: String,
    /// Steps, in order. Never empty, and at least one has an expectation.
    pub steps: Vec<Step>,
    /// The file it was loaded from.
    pub path: PathBuf,
}

/// One step: an action for the adapter, and optionally what it must observe.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// Action name, interpreted by the adapter.
    pub action: String,
    /// Action input, passed to the adapter as is.
    pub input: toml::Table,
    /// When present, the adapter's observation must equal this exactly.
    pub expect: Option<toml::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScenario {
    format: Option<u32>,
    id: Option<String>,
    row: Option<String>,
    title: Option<String>,
    #[serde(default, rename = "step")]
    steps: Vec<RawStep>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    action: String,
    #[serde(default)]
    input: toml::Table,
    expect: Option<toml::Value>,
}

/// Why one scenario file, or the directory, could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadErrorKind {
    /// The directory or a file could not be read.
    Io(String),
    /// A directory entry that is neither a scenario file nor the README.
    UnexpectedEntry(String),
    /// Not valid TOML, or not the scenario shape (including unknown fields).
    Parse(String),
    /// `format` is missing or not [`FORMAT_VERSION`].
    Format(Option<u32>),
    /// `id` is missing, malformed or differs from the file name.
    Id(String),
    /// The scenario cites no row.
    MissingRow,
    /// The cited row is not in the row-ID list.
    UnknownRow(String),
    /// The cited row is reserved by the table and must not be encoded yet.
    ReservedRow(String),
    /// `title` is missing or empty.
    MissingTitle,
    /// No steps.
    NoSteps,
    /// A step has an empty action.
    EmptyAction {
        /// 1-based step number.
        step: usize,
    },
    /// No step has an expectation, so the scenario would check nothing.
    NoExpectation,
}

impl fmt::Display for LoadErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "cannot read: {message}"),
            Self::UnexpectedEntry(what) => write!(
                f,
                "unexpected {what}: the scenario directory holds only <id>.toml files and README.md"
            ),
            Self::Parse(message) => write!(f, "not a valid scenario: {message}"),
            Self::Format(None) => {
                write!(f, "no `format`; this runner reads format {FORMAT_VERSION}")
            }
            Self::Format(Some(found)) => write!(
                f,
                "format {found} is not supported; this runner reads format {FORMAT_VERSION}"
            ),
            Self::Id(message) => write!(f, "bad `id`: {message}"),
            Self::MissingRow => write!(f, "cites no transition-table row (`row` is required)"),
            Self::UnknownRow(row) => {
                write!(f, "cites row '{row}', which is not in the row-ID list")
            }
            Self::ReservedRow(row) => {
                write!(f, "cites row '{row}', which the table reserves")
            }
            Self::MissingTitle => write!(f, "no `title`"),
            Self::NoSteps => write!(f, "has no steps"),
            Self::EmptyAction { step } => write!(f, "step {step} has an empty `action`"),
            Self::NoExpectation => write!(
                f,
                "no step has an `expect`, so the scenario would check nothing"
            ),
        }
    }
}

/// One loading problem and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// The file or directory concerned.
    pub path: PathBuf,
    /// What is wrong.
    pub kind: LoadErrorKind,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.kind)
    }
}

/// Every problem found while loading a scenario directory. Never empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadErrors(pub Vec<LoadError>);

impl fmt::Display for LoadErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{} scenario loading error(s):", self.0.len())?;
        for error in &self.0 {
            writeln!(f, "  {error}")?;
        }
        Ok(())
    }
}

impl std::error::Error for LoadErrors {}

/// Whether `id` has the shape of a scenario ID.
pub fn is_valid_scenario_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    id.len() <= MAX_SCENARIO_ID_LEN
        && first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Load and validate every scenario in `dir`, sorted by ID.
///
/// The directory must exist: a missing directory is an error, not an empty
/// suite. Any problem in any file refuses the whole suite, and all problems
/// are reported together.
pub fn load_dir(dir: &Path, rows: &RowIds) -> Result<Vec<Scenario>, LoadErrors> {
    let io_error = |path: &Path, err: std::io::Error| LoadError {
        path: path.to_path_buf(),
        kind: LoadErrorKind::Io(err.to_string()),
    };
    let entries = std::fs::read_dir(dir).map_err(|err| LoadErrors(vec![io_error(dir, err)]))?;

    let mut errors = Vec::new();
    let mut files = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                errors.push(io_error(dir, err));
                continue;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(err) => {
                errors.push(io_error(&path, err));
                continue;
            }
        };
        let unexpected = |what: &str| LoadError {
            path: path.clone(),
            kind: LoadErrorKind::UnexpectedEntry(what.to_owned()),
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            errors.push(unexpected("file name that is not UTF-8"));
            continue;
        };
        if !file_type.is_file() {
            let what = if file_type.is_dir() {
                "directory"
            } else if file_type.is_symlink() {
                "symbolic link"
            } else {
                "special file"
            };
            errors.push(unexpected(what));
            continue;
        }
        if name == "README.md" {
            continue;
        }
        match name.strip_suffix(".toml") {
            Some(stem) => files.push((stem.to_owned(), path)),
            None => errors.push(unexpected("file")),
        }
    }

    let mut scenarios = Vec::new();
    for (stem, path) in files {
        match load_file(&path, &stem, rows) {
            Ok(scenario) => scenarios.push(scenario),
            Err(kinds) => errors.extend(kinds.into_iter().map(|kind| LoadError {
                path: path.clone(),
                kind,
            })),
        }
    }

    if !errors.is_empty() {
        errors.sort_by(|a, b| a.path.cmp(&b.path));
        return Err(LoadErrors(errors));
    }
    scenarios.sort_by(|a, b| a.id.cmp(&b.id));
    // IDs equal file stems, so they are unique within one directory on a
    // case-sensitive file system. Check anyway rather than rely on that.
    let mut seen = BTreeSet::new();
    let duplicates: Vec<LoadError> = scenarios
        .iter()
        .filter(|s| !seen.insert(s.id.to_ascii_lowercase()))
        .map(|s| LoadError {
            path: s.path.clone(),
            kind: LoadErrorKind::Id(format!("'{}' is used by more than one scenario", s.id)),
        })
        .collect();
    if !duplicates.is_empty() {
        return Err(LoadErrors(duplicates));
    }
    Ok(scenarios)
}

/// Load one scenario file. `stem` is its file name without `.toml`.
fn load_file(path: &Path, stem: &str, rows: &RowIds) -> Result<Scenario, Vec<LoadErrorKind>> {
    let text =
        std::fs::read_to_string(path).map_err(|err| vec![LoadErrorKind::Io(err.to_string())])?;
    parse(path, stem, &text, rows)
}

/// Parse and validate scenario text. `stem` is the expected ID.
pub(crate) fn parse(
    path: &Path,
    stem: &str,
    text: &str,
    rows: &RowIds,
) -> Result<Scenario, Vec<LoadErrorKind>> {
    let raw: RawScenario =
        toml::from_str(text).map_err(|err| vec![LoadErrorKind::Parse(err.message().to_owned())])?;

    let mut errors = Vec::new();
    if raw.format != Some(FORMAT_VERSION) {
        errors.push(LoadErrorKind::Format(raw.format));
    }
    match raw.id.as_deref() {
        None => errors.push(LoadErrorKind::Id("missing".to_owned())),
        Some(id) if !is_valid_scenario_id(id) => errors.push(LoadErrorKind::Id(format!(
            "'{id}' must be letters, digits, '.', '_' or '-', starting with a letter or digit, \
             at most {MAX_SCENARIO_ID_LEN} characters"
        ))),
        Some(id) if id != stem => errors.push(LoadErrorKind::Id(format!(
            "'{id}' differs from the file name '{stem}.toml'"
        ))),
        Some(_) => {}
    }
    match raw.row.as_deref() {
        None => errors.push(LoadErrorKind::MissingRow),
        Some(row) if row.trim().is_empty() => errors.push(LoadErrorKind::MissingRow),
        Some(row) if rows.is_reserved(row) => {
            errors.push(LoadErrorKind::ReservedRow(row.to_owned()));
        }
        Some(row) if !rows.contains(row) => errors.push(LoadErrorKind::UnknownRow(row.to_owned())),
        Some(_) => {}
    }
    if raw.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
        errors.push(LoadErrorKind::MissingTitle);
    }
    if raw.steps.is_empty() {
        errors.push(LoadErrorKind::NoSteps);
    } else if raw.steps.iter().all(|s| s.expect.is_none()) {
        errors.push(LoadErrorKind::NoExpectation);
    }
    for (index, step) in raw.steps.iter().enumerate() {
        if step.action.trim().is_empty() {
            errors.push(LoadErrorKind::EmptyAction { step: index + 1 });
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(Scenario {
        id: raw.id.unwrap_or_default(),
        row: raw.row.unwrap_or_default(),
        title: raw.title.unwrap_or_default(),
        steps: raw
            .steps
            .into_iter()
            .map(|s| Step {
                action: s.action,
                input: s.input,
                expect: s.expect,
            })
            .collect(),
        path: path.to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> RowIds {
        ["1", "2", "16a"].into_iter().collect()
    }

    fn parse_ok(text: &str) -> Scenario {
        parse(Path::new("s.toml"), "s", text, &rows()).unwrap()
    }

    fn parse_err(text: &str) -> Vec<LoadErrorKind> {
        parse(Path::new("s.toml"), "s", text, &rows()).unwrap_err()
    }

    const GOOD: &str = r#"
        format = 1
        id = "s"
        row = "16a"
        title = "A scenario"
        [[step]]
        action = "put"
        input = { key = "a", value = "1" }
        [[step]]
        action = "get"
        input = { key = "a" }
        expect = { found = true, value = "1" }
    "#;

    #[test]
    fn a_good_scenario_loads() {
        let s = parse_ok(GOOD);
        assert_eq!((s.id.as_str(), s.row.as_str()), ("s", "16a"));
        assert_eq!(s.steps.len(), 2);
        assert!(s.steps[0].expect.is_none());
        assert_eq!(
            s.steps[1].input.get("key").and_then(|v| v.as_str()),
            Some("a")
        );
    }

    #[test]
    fn a_missing_row_citation_is_refused() {
        let errs = parse_err(&GOOD.replace("row = \"16a\"", ""));
        assert_eq!(errs, vec![LoadErrorKind::MissingRow]);
        let errs = parse_err(&GOOD.replace("row = \"16a\"", "row = \" \""));
        assert_eq!(errs, vec![LoadErrorKind::MissingRow]);
    }

    #[test]
    fn a_row_not_in_the_list_is_refused() {
        let errs = parse_err(&GOOD.replace("\"16a\"", "\"99\""));
        assert_eq!(errs, vec![LoadErrorKind::UnknownRow("99".to_owned())]);
    }

    #[test]
    fn a_reserved_row_cannot_be_cited() {
        let rows = RowIds::parse(Path::new("rows.txt"), "16a\nS10 reserved\n").unwrap();
        let text = GOOD.replace("\"16a\"", "\"S10\"");
        let errs = parse(Path::new("s.toml"), "s", &text, &rows).unwrap_err();
        assert_eq!(errs, vec![LoadErrorKind::ReservedRow("S10".to_owned())]);
    }

    #[test]
    fn a_row_must_be_a_string() {
        let errs = parse_err(&GOOD.replace("\"16a\"", "16"));
        assert!(
            matches!(errs.as_slice(), [LoadErrorKind::Parse(_)]),
            "{errs:?}"
        );
    }

    #[test]
    fn unknown_fields_are_refused() {
        let errs = parse_err(&GOOD.replace("title =", "skip = true\ntitle ="));
        assert!(
            matches!(errs.as_slice(), [LoadErrorKind::Parse(m)] if m.contains("skip")),
            "{errs:?}"
        );
        let errs = parse_err(&GOOD.replace("action = \"put\"", "action = \"put\"\nexpected = 1"));
        assert!(
            matches!(errs.as_slice(), [LoadErrorKind::Parse(_)]),
            "{errs:?}"
        );
    }

    #[test]
    fn format_id_and_title_are_checked() {
        assert_eq!(
            parse_err(&GOOD.replace("format = 1", "format = 2")),
            vec![LoadErrorKind::Format(Some(2))]
        );
        assert_eq!(
            parse_err(&GOOD.replace("format = 1", "")),
            vec![LoadErrorKind::Format(None)]
        );
        assert!(matches!(
            parse_err(&GOOD.replace("id = \"s\"", "id = \"t\"")).as_slice(),
            [LoadErrorKind::Id(m)] if m.contains("file name")
        ));
        assert!(matches!(
            parse_err(&GOOD.replace("id = \"s\"", "id = \"../s\"")).as_slice(),
            [LoadErrorKind::Id(_)]
        ));
        assert_eq!(
            parse_err(&GOOD.replace("title = \"A scenario\"", "title = \"\"")),
            vec![LoadErrorKind::MissingTitle]
        );
    }

    #[test]
    fn a_scenario_must_check_something() {
        let no_steps = "format = 1\nid = \"s\"\nrow = \"1\"\ntitle = \"t\"\n";
        assert_eq!(parse_err(no_steps), vec![LoadErrorKind::NoSteps]);
        let no_expect = format!("{no_steps}[[step]]\naction = \"put\"\n");
        assert_eq!(parse_err(&no_expect), vec![LoadErrorKind::NoExpectation]);
        let empty_action = format!("{no_steps}[[step]]\naction = \"\"\nexpect = 1\n");
        assert_eq!(
            parse_err(&empty_action),
            vec![LoadErrorKind::EmptyAction { step: 1 }]
        );
    }

    #[test]
    fn all_problems_in_a_file_are_reported_together() {
        let errs = parse_err("format = 3\n[[step]]\naction = \"put\"\n");
        assert_eq!(errs.len(), 5, "{errs:?}");
    }

    #[test]
    fn invalid_toml_is_refused() {
        assert!(matches!(
            parse_err("format = = 1").as_slice(),
            [LoadErrorKind::Parse(_)]
        ));
    }
}
