//! What one pull request was like when it was read.

use serde::{Deserialize, Serialize};

/// A pull request, as it was at one moment and whole: if something of it
/// could not be read, there is no reading. Every name and title in it is
/// written by whoever can open a pull request or name a check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    /// Its number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Whether it is open.
    pub state: PullState,
    /// Whether it is a draft.
    pub draft: bool,
    /// Whether its branch is in another repository. A branch's name there
    /// says nothing about a branch of that name here.
    pub fork: bool,
    /// Who opened it, unless that account is gone.
    pub author: Option<String>,
    /// Its branch.
    pub branch: String,
    /// The commit at its head. The checks are on this commit.
    pub head: String,
    /// The branch it is to be merged into.
    pub base_branch: String,
    /// The commit that branch was at.
    pub base: String,
    /// When it last changed, as GitHub writes it. A check that ends does not
    /// change it.
    pub updated_at: String,
    /// Whether it can be merged into its base without a conflict.
    pub mergeable: Mergeable,
    /// The commit it was merged as.
    pub merge_commit: Option<String>,
    /// The checks on its head, each once.
    pub checks: Vec<Check>,
    /// The newest reviews that approve it or ask for changes, oldest first,
    /// and at most 20.
    pub reviews: Vec<Review>,
    /// Its review threads that are not resolved.
    pub threads: Vec<Thread>,
}

/// Whether a pull request is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    /// It is open.
    Open,
    /// It was merged.
    Merged,
    /// It was closed and not merged.
    Closed,
}

/// Whether a pull request can be merged without a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mergeable {
    /// It can.
    Yes,
    /// It conflicts with its base.
    Conflict,
    /// GitHub has not worked it out yet.
    Unknown,
}

/// One check on a commit: a check run, or a commit status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// GitHub's ID of this run of it. A check that runs again has another.
    pub id: String,
    /// Its name.
    pub name: String,
    /// How it ended.
    pub outcome: Outcome,
    /// Whether the repository requires it before a merge. A required check
    /// that has not reported at all is not among the checks, so these alone
    /// do not say that everything required has passed.
    pub required: bool,
}

/// How a check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It has not ended.
    Pending,
    /// It passed, or was skipped, or ended neutral: GitHub counts all three
    /// as passing.
    Passed,
    /// It failed.
    Failed,
    /// It was cancelled, or GitHub gave it up, and nothing took its place. It
    /// says nothing of the commit.
    Cancelled,
}

/// A review that approves a pull request or asks for changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// GitHub's ID of it.
    pub id: String,
    /// What it says.
    pub verdict: Verdict,
    /// Who wrote it, unless that account is gone.
    pub author: Option<String>,
    /// The commit it is about, unless that is gone.
    pub head: Option<String>,
}

/// What a review says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// It approves.
    Approved,
    /// It asks for changes.
    ChangesRequested,
}

/// A review thread that is not resolved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    /// GitHub's ID of it.
    pub id: String,
    /// Who began it, unless that account is gone.
    pub author: Option<String>,
}
