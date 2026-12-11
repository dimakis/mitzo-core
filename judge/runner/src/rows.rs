//! The list of transition-table row IDs that scenarios may cite.
//!
//! The runner knows no rows itself. It reads them from a file, one ID per
//! line, so the table can change without touching runner code. Blank lines and
//! lines starting with `#` are ignored.
//!
//! A row the table reserves, one that must not be encoded yet, is listed with
//! the word `reserved` after its ID (`S10 reserved`). It is part of the table,
//! so a coverage report shows it, but no scenario may cite it.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

/// Longest accepted row ID.
const MAX_ROW_ID_LEN: usize = 32;

/// The set of row IDs a scenario may cite, and the rows the table reserves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowIds {
    ids: BTreeSet<String>,
    reserved: BTreeSet<String>,
}

impl RowIds {
    /// Read a row-ID list file.
    pub fn load(path: &Path) -> Result<Self, RowsError> {
        let text = std::fs::read_to_string(path).map_err(|err| RowsError {
            path: path.to_path_buf(),
            line: None,
            message: format!("cannot read the row-ID list: {err}"),
        })?;
        Self::parse(path, &text)
    }

    /// Parse the contents of a row-ID list. `path` only labels errors.
    pub fn parse(path: &Path, text: &str) -> Result<Self, RowsError> {
        let mut ids = BTreeSet::new();
        let mut reserved = BTreeSet::new();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let error = |message: String| RowsError {
                path: path.to_path_buf(),
                line: Some(index + 1),
                message,
            };
            let (id, is_reserved) = match line.split_once(char::is_whitespace) {
                None => (line, false),
                Some((id, "reserved")) => (id, true),
                Some((id, rest)) if rest.trim() == "reserved" => (id, true),
                Some(_) => {
                    return Err(error(format!(
                        "'{line}' is not a row ID, or a row ID followed by the word 'reserved'"
                    )));
                }
            };
            if !is_valid_row_id(id) {
                return Err(error(format!(
                    "'{id}' is not a valid row ID (letters, digits, '.', '_' or '-', \
                     starting with a letter or digit, at most {MAX_ROW_ID_LEN} characters)"
                )));
            }
            if ids.contains(id) || reserved.contains(id) {
                return Err(error(format!("row ID '{id}' is listed twice")));
            }
            if is_reserved {
                reserved.insert(id.to_owned());
            } else {
                ids.insert(id.to_owned());
            }
        }
        Ok(Self { ids, reserved })
    }

    /// Whether `id` is a row of the table that a scenario may cite.
    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Whether `id` is a row the table reserves: listed, and not citable.
    pub fn is_reserved(&self, id: &str) -> bool {
        self.reserved.contains(id)
    }

    /// The citable rows, sorted.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.ids.iter().map(String::as_str)
    }

    /// The reserved rows.
    pub fn reserved(&self) -> impl Iterator<Item = &str> {
        self.reserved.iter().map(String::as_str)
    }

    /// Number of citable rows listed.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether no citable rows are listed.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

impl<S: Into<String>> FromIterator<S> for RowIds {
    fn from_iter<I: IntoIterator<Item = S>>(iter: I) -> Self {
        Self {
            ids: iter.into_iter().map(Into::into).collect(),
            reserved: BTreeSet::new(),
        }
    }
}

/// Whether `id` has the shape of a row ID. Says nothing about whether the row
/// exists.
pub fn is_valid_row_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    id.len() <= MAX_ROW_ID_LEN
        && first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The row-ID list could not be read or is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowsError {
    /// The list file.
    pub path: PathBuf,
    /// 1-based line, when the error is about one line.
    pub line: Option<usize>,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for RowsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.path.display(), self.message),
            None => write!(f, "{}: {}", self.path.display(), self.message),
        }
    }
}

impl std::error::Error for RowsError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<RowIds, RowsError> {
        RowIds::parse(Path::new("rows.txt"), text)
    }

    #[test]
    fn reads_ids_and_skips_comments_and_blank_lines() {
        let rows = parse("# table rows\n\n1\n16a\n  R0  \n").unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.contains("1") && rows.contains("16a") && rows.contains("R0"));
        assert!(!rows.contains("2"));
    }

    #[test]
    fn an_empty_list_is_valid_and_contains_nothing() {
        let rows = parse("# populated when the table is accepted\n").unwrap();
        assert!(rows.is_empty());
        assert!(!rows.contains("1"));
    }

    #[test]
    fn a_reserved_row_is_listed_and_not_citable() {
        let rows = parse("1\nS10 reserved\nR0\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!rows.contains("S10"));
        assert!(rows.is_reserved("S10"));
        assert_eq!(rows.reserved().collect::<Vec<_>>(), ["S10"]);
        assert_eq!(rows.ids().collect::<Vec<_>>(), ["1", "R0"]);
    }

    #[test]
    fn a_row_listed_both_ways_is_refused() {
        let err = parse("S10\nS10 reserved\n").unwrap_err();
        assert_eq!(err.line, Some(2));
        let err = parse("S10 deferred\n").unwrap_err();
        assert!(err.message.contains("reserved"), "{err}");
    }

    #[test]
    fn a_duplicate_id_is_refused_with_its_line() {
        let err = parse("1\n2\n1\n").unwrap_err();
        assert_eq!(err.line, Some(3));
        assert!(err.message.contains("twice"), "{err}");
    }

    #[test]
    fn a_malformed_id_is_refused() {
        for bad in ["row 1", "-1", "1/2", &"x".repeat(MAX_ROW_ID_LEN + 1)] {
            let err = parse(bad).unwrap_err();
            assert_eq!(err.line, Some(1), "{bad}");
        }
    }

    #[test]
    fn a_missing_file_names_the_path() {
        let err = RowIds::load(Path::new("does-not-exist/rows.txt")).unwrap_err();
        assert!(err.to_string().contains("does-not-exist/rows.txt"), "{err}");
    }
}
