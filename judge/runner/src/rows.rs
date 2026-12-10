//! The list of transition-table row IDs that scenarios may cite.
//!
//! The runner knows no rows itself. It reads them from a file, one ID per
//! line, so the table can change without touching runner code. Blank lines and
//! lines starting with `#` are ignored.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

/// Longest accepted row ID.
const MAX_ROW_ID_LEN: usize = 32;

/// The set of row IDs a scenario may cite.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowIds {
    ids: BTreeSet<String>,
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
            if !is_valid_row_id(line) {
                return Err(error(format!(
                    "'{line}' is not a valid row ID (letters, digits, '.', '_' or '-', \
                     starting with a letter or digit, at most {MAX_ROW_ID_LEN} characters)"
                )));
            }
            if !ids.insert(line.to_owned()) {
                return Err(error(format!("row ID '{line}' is listed twice")));
            }
        }
        Ok(Self { ids })
    }

    /// Whether `id` is a row of the table.
    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Number of rows listed.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether no rows are listed.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

impl<S: Into<String>> FromIterator<S> for RowIds {
    fn from_iter<I: IntoIterator<Item = S>>(iter: I) -> Self {
        Self {
            ids: iter.into_iter().map(Into::into).collect(),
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
