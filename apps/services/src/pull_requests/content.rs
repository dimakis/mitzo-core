//! What a commit changed, and the files in it, for the flow runner
//! (`docs/flows.md`, section 4.3): always at the commit the caller names, and
//! never what its branch has since become.
//!
//! What cannot be had whole is a failure. A commit GitHub does not know and a
//! path that is not in the commit are [`Failure::NoContent`].

use std::fmt::Write as _;

use axum::http::header;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;

use super::github::{Failure, Github, is_commit, unexpected_status};
use super::{Repository, Request};

/// The media type of a diff.
pub(super) const DIFF: &str = "application/vnd.github.diff";

/// A file as GitHub answers it.
#[derive(Deserialize)]
struct FileSaid {
    #[serde(rename = "type")]
    kind: String,
    size: u64,
    encoding: Option<String>,
    content: Option<String>,
}

impl Github {
    /// What `head` changed since it left `base`, as a unified diff. `base` is
    /// a commit of the branch it is to be merged into, from before the merge.
    /// Bytes that are not text are replaced, each by the character for that.
    pub async fn diff(
        &self,
        repository: &Repository,
        base: &str,
        head: &str,
    ) -> Result<String, Failure> {
        for commit in [base, head] {
            exact(commit)?;
        }
        // Three dots: from where the two parted.
        let path = format!("/repos/{repository}/compare/{base}...{head}");
        let answer = match self.ask(&Request::Diff { path }).await {
            Err(Failure::NotVisible) => {
                return Err(Failure::NoContent(format!(
                    "github has no commits {base} and {head} in {repository}, or the credential \
                     does not reach them"
                )));
            }
            answer => answer?,
        };
        // A diff that is too long for GitHub has a status of its own.
        if answer.status != 200 {
            return Err(unexpected_status(&answer));
        }
        // Anything else would be read as a diff that changes nothing.
        let kind = answer.headers.get(header::CONTENT_TYPE);
        if !kind.is_some_and(|k| k.as_bytes().starts_with(DIFF.as_bytes())) {
            return Err(Failure::Unexpected("a diff that is not one".into()));
        }
        Ok(String::from_utf8_lossy(&answer.body).into_owned())
    }

    /// The file at `path` in `commit`. GitHub sends none that is over 1 MB.
    pub async fn file(
        &self,
        repository: &Repository,
        commit: &str,
        path: &str,
    ) -> Result<Vec<u8>, Failure> {
        exact(commit)?;
        let none = |why: &str| Failure::NoContent(format!("{path:?} in commit {commit}: {why}"));
        let at = encoded(path).ok_or_else(|| none("it is not the path of a file"))?;
        let request = Request::Get {
            path: format!("/repos/{repository}/contents/{at}?ref={commit}"),
            etag: None,
        };
        let answer = match self.ask(&request).await {
            Err(Failure::NotVisible) => {
                return Err(none(
                    "github has no such file or commit, or the credential does not reach it",
                ));
            }
            answer => answer?,
        };
        if answer.status != 200 {
            return Err(unexpected_status(&answer));
        }
        // A directory is a list.
        if answer.body.trim_ascii_start().starts_with(b"[") {
            return Err(none("it is a directory"));
        }
        let said: FileSaid = serde_json::from_slice(&answer.body)
            .map_err(|e| Failure::Unexpected(format!("a file: {e}")))?;
        if said.kind != "file" {
            return Err(none("it is not a file"));
        }
        let (Some("base64"), Some(content)) = (said.encoding.as_deref(), said.content) else {
            return Err(none("it is longer than github sends"));
        };
        let lines: String = content.split_ascii_whitespace().collect();
        let bytes = STANDARD
            .decode(lines)
            .map_err(|e| Failure::Unexpected(format!("the content of a file: {e}")))?;
        if u64::try_from(bytes.len()) != Ok(said.size) {
            return Err(Failure::Unexpected(format!(
                "a file of {} bytes, with {} of them",
                said.size,
                bytes.len()
            )));
        }
        Ok(bytes)
    }
}

/// Refuses anything that could name another commit tomorrow.
fn exact(commit: &str) -> Result<(), Failure> {
    if is_commit(commit) {
        Ok(())
    } else {
        Err(Failure::NoContent(format!("{commit:?} is not a commit")))
    }
}

/// A file's path in a URL's, or `None` if it is not one: a part such as `..`
/// would ask GitHub for something else.
fn encoded(path: &str) -> Option<String> {
    let mut url = String::new();
    for part in path.split('/') {
        if matches!(part, "" | "." | "..") {
            return None;
        }
        if !url.is_empty() {
            url.push('/');
        }
        for b in part.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                url.push(char::from(b));
            } else {
                // Writing to a string does not fail.
                let _ = write!(url, "%{b:02X}");
            }
        }
    }
    Some(url)
}
