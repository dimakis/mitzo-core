//! The owner's published knowledge: which publication is the latest, whether
//! it can be trusted, and the tool that reads it (application spec,
//! `docs/app.md`, section 3.7 and section 9, slice 17).
//!
//! **A publication is a directory that is never changed.** Its publisher, which
//! is not part of this repository, writes it whole beside the earlier ones and
//! then moves one link to it:
//!
//! ```text
//! <publications>/current        a link to the latest version's directory
//! <publications>/<version>/
//!     publication.json          {"sourceCommit", "baselineSha256", ...}
//!     baseline.json             {"startingCommit", "files": {path: {"sha256"}}, ...}
//!     <tree>/                   the files themselves
//! ```
//!
//! **What verified means.** `publication.json` names the digest of
//! `baseline.json`; the two name the same source revision; and `<tree>` holds
//! exactly the files `baseline.json` lists, each with its digest. Files and
//! directories only: a link anywhere fails it. What is served is the bytes
//! that were checked, kept in memory, and never the disk a second time. This
//! finds a publication that is damaged, half written or edited. It does not
//! say who wrote it: whoever can write a publication can also make its records
//! agree with it. So the directory of publications, the version, and every
//! directory and file in it must have one owner, and nobody else may be able
//! to write them, by their modes. Otherwise it is refused.
//!
//! **There is no falling back.** If the latest publication fails, the answer is
//! an error that says so, also when an earlier one would pass. The owner
//! mends it, or moves the link back.
//!
//! **A new publication may take long to check**, as every file of it is read.
//! So an agent's read is made on a thread of its own, before any transaction
//! ([`Library::answer_in_time`]). If it takes too long, the agent is told to
//! ask again, and the check goes on.
//!
//! **Every session may read all of it.** Sessions have no audience yet
//! (section 3.10, slice 32), so the configuration must name a publication that
//! holds nothing some session may not see.
//!
//! **What a new chat is told of it** without asking is made in [`part`].

pub mod part;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::Metadata;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::tools::{self, Action, Class, Load, Needs, RESULT_LIMIT_MAX, Reply, Tool};
use crate::{Diagnostic, DiagnosticSink, sha256_hex};

/// The most files a publication may have.
const FILES_MAX: usize = 20_000;

/// The most bytes one publication's files may have together.
const TREE_MAX: u64 = 256 << 20;

/// The most bytes `publication.json` and `baseline.json` may each have.
const RECORD_MAX: u64 = 16 << 20;

/// The most characters a list shows of a document's title or matching line.
const LINE_MAX: usize = 160;

/// Where the owner's publications are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The directory that holds the versions and the link `current`.
    pub publications: PathBuf,
    /// The name of the directory, in each version, that holds its files.
    pub tree: String,
    /// The documents a new chat is told, in order ([`part`]).
    pub start_with: Vec<String>,
}

/// Why there is no verified publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unverified {
    /// The configuration names none.
    NotConfigured,
    /// None has been published, or it cannot be read.
    Unreadable(String),
    /// The latest one is not what its own records say.
    Broken(String),
}

impl Unverified {
    /// The stable code for diagnostics, and for the agent.
    pub fn code(&self) -> &'static str {
        match self {
            Unverified::NotConfigured => "knowledge_not_configured",
            Unverified::Unreadable(_) => "publication_unreadable",
            Unverified::Broken(_) => "publication_broken",
        }
    }
}

impl std::fmt::Display for Unverified {
    /// For the operator: it may name a path.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unverified::NotConfigured => f.write_str("the configuration names no publications"),
            Unverified::Unreadable(why) => write!(f, "no publication can be read: {why}"),
            Unverified::Broken(why) => write!(f, "the latest publication is broken: {why}"),
        }
    }
}

/// One verified publication.
#[derive(Debug, PartialEq, Eq)]
pub struct Publication {
    /// The source revision it was made from.
    pub revision: String,
    /// The digest of its `baseline.json`, which pins every file in it.
    baseline: String,
    /// Its documents, by path.
    pub documents: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    source_commit: String,
    baseline_sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Baseline {
    starting_commit: String,
    files: BTreeMap<String, Listed>,
}

#[derive(Deserialize)]
struct Listed {
    sha256: String,
}

fn unreadable(path: &Path, e: &dyn std::fmt::Display) -> Unverified {
    Unverified::Unreadable(format!("{}: {e}", path.display()))
}

/// Refuses what is at `path` unless it is `owner`'s, and nobody else's to
/// write.
fn owners_alone(path: &Path, meta: &Metadata, owner: u32) -> Result<(), Unverified> {
    let broken = |why: &str| Err(Unverified::Broken(format!("{} {why}", path.display())));
    if meta.uid() != owner {
        return broken("belongs to another user than the directory of publications");
    }
    if meta.mode() & 0o022 != 0 {
        return broken("can be written by others; make it the owner's alone to write (chmod go-w)");
    }
    Ok(())
}

/// The bytes of the regular file at `path`, which is `owner`'s and may have
/// at most `limit`.
fn bytes(path: &Path, owner: u32, limit: u64) -> Result<Vec<u8>, Unverified> {
    // O_NOFOLLOW: a link is refused. O_NONBLOCK: a pipe does not hold the open.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| unreadable(path, &e))?;
    let meta = file.metadata().map_err(|e| unreadable(path, &e))?;
    if !meta.is_file() {
        return Err(unreadable(path, &"not a regular file"));
    }
    owners_alone(path, &meta, owner)?;
    let mut read = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut read)
        .map_err(|e| unreadable(path, &e))?;
    if read.len() as u64 > limit {
        return Err(unreadable(path, &format!("over {limit} bytes")));
    }
    Ok(read)
}

fn record<T: serde::de::DeserializeOwned>(path: &Path, raw: &[u8]) -> Result<T, Unverified> {
    serde_json::from_slice(raw).map_err(|e| Unverified::Broken(format!("{}: {e}", path.display())))
}

/// The path of every file under `tree`, from there, with `/` between its
/// parts. Each directory is `owner`'s.
fn files_under(tree: &Path, owner: u32) -> Result<BTreeSet<String>, Unverified> {
    let mut found = BTreeSet::new();
    let mut waiting = vec![String::new()];
    while let Some(at) = waiting.pop() {
        // Joined with nothing, the path would end in a slash, and a link there
        // would be followed.
        let dir = if at.is_empty() {
            tree.to_owned()
        } else {
            tree.join(&at)
        };
        let meta = std::fs::symlink_metadata(&dir).map_err(|e| unreadable(&dir, &e))?;
        if !meta.is_dir() {
            let why = format!("{}: not a directory", dir.display());
            return Err(Unverified::Broken(why));
        }
        owners_alone(&dir, &meta, owner)?;
        let entries = std::fs::read_dir(&dir).map_err(|e| unreadable(&dir, &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| unreadable(&dir, &e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| unreadable(&path, &e))?;
            let broken = |why: &str| Unverified::Broken(format!("{}: {why}", path.display()));
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(|| broken("its name is no text"))?;
            let here = if at.is_empty() {
                name.to_owned()
            } else {
                format!("{at}/{name}")
            };
            if kind.is_dir() {
                waiting.push(here);
            } else if kind.is_file() {
                found.insert(here);
            } else {
                return Err(broken("neither a file nor a directory"));
            }
            if found.len() + waiting.len() > FILES_MAX {
                return Err(broken("too many files in this publication"));
            }
        }
    }
    Ok(found)
}

/// Whether the file at `path` is one an agent may read: Markdown, and in no
/// hidden directory. A publication carries its own Git directory, for one.
/// The path is from the tree, so it has no empty part: none begins with `/`.
pub(crate) fn is_document(path: &str) -> bool {
    let hidden_or_empty = |part: &str| part.is_empty() || part.starts_with('.');
    path.ends_with(".md") && !path.split('/').any(hidden_or_empty)
}

/// The directory `current` links to, which has to be beside it, and the owner
/// of both.
fn latest_version(source: &Source) -> Result<(PathBuf, u32), Unverified> {
    let given = &source.publications;
    let root = std::fs::canonicalize(given).map_err(|e| unreadable(given, &e))?;
    let meta = std::fs::metadata(&root).map_err(|e| unreadable(&root, &e))?;
    let owner = meta.uid();
    owners_alone(&root, &meta, owner)?;
    let link = root.join("current");
    // Followed once. Everything after this is read from where it led.
    let version = std::fs::canonicalize(&link).map_err(|e| unreadable(&link, &e))?;
    if version == link || version.parent() != Some(&root) {
        return Err(Unverified::Broken(format!(
            "{} is not a link to a version beside it",
            link.display()
        )));
    }
    let meta = std::fs::symlink_metadata(&version).map_err(|e| unreadable(&version, &e))?;
    owners_alone(&version, &meta, owner)?;
    Ok((version, owner))
}

/// The latest publication, verified. `known` is the last one that was: if the
/// latest is still that one, its files are not read again.
fn verify(
    source: &Source,
    known: Option<&Arc<Publication>>,
) -> Result<Arc<Publication>, Unverified> {
    let (version, owner) = latest_version(source)?;
    let (receipt_at, baseline_at) = (
        version.join("publication.json"),
        version.join("baseline.json"),
    );
    let receipt: Receipt = record(&receipt_at, &bytes(&receipt_at, owner, RECORD_MAX)?)?;
    let raw = bytes(&baseline_at, owner, RECORD_MAX)?;
    let digest = sha256_hex(&raw);
    let broken = |why: String| Unverified::Broken(format!("{}: {why}", version.display()));
    if digest != receipt.baseline_sha256 {
        return Err(broken("baseline.json is not the one published".into()));
    }
    let baseline: Baseline = record(&baseline_at, &raw)?;
    let revision = baseline.starting_commit;
    if revision != receipt.source_commit {
        return Err(broken("its records name two source revisions".into()));
    }
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if revision.len() != 40 || !revision.bytes().all(hex) {
        return Err(broken("its source revision is not a commit".into()));
    }
    if let Some(known) = known
        && known.baseline == digest
    {
        return Ok(Arc::clone(known));
    }

    let tree = version.join(&source.tree);
    let there = files_under(&tree, owner)?;
    // A path that leads out of the tree is in no listing of it, so it fails
    // here and is never opened.
    if !there.iter().eq(baseline.files.keys()) {
        let listed: BTreeSet<String> = baseline.files.into_keys().collect();
        let odd = there.symmetric_difference(&listed).next();
        return Err(broken(format!(
            "its files are not the ones listed, {:?} for one",
            odd.map(String::as_str).unwrap_or_default()
        )));
    }
    let mut left = TREE_MAX;
    let mut documents = BTreeMap::new();
    for (path, listed) in baseline.files {
        let raw = bytes(&tree.join(&path), owner, left)?;
        left -= raw.len() as u64;
        if sha256_hex(&raw) != listed.sha256 {
            return Err(broken(format!("{path:?} is not the file published")));
        }
        if is_document(&path) {
            let text = String::from_utf8(raw)
                .map_err(|_| broken(format!("{path:?} is not UTF-8 text")))?;
            // PostgreSQL keeps no NUL in a text, and every answer is kept.
            if text.contains('\0') {
                return Err(broken(format!("{path:?} has a NUL character")));
            }
            documents.insert(path, text);
        }
    }
    Ok(Arc::new(Publication {
        revision,
        baseline: digest,
        documents,
    }))
}

/// What a call of `knowledge_read` asks for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    /// The document to read. Without one, the documents are listed.
    pub path: Option<String>,
    /// Lists only the documents that contain this.
    pub find: Option<String>,
    /// The byte to start at.
    #[serde(default)]
    pub from: usize,
    /// The revision the earlier part was from.
    pub revision: Option<String>,
}

/// The table's entry for reading the publication.
pub const READ: Tool = Tool {
    name: "knowledge_read",
    provider: tools::PROVIDER,
    needs: Needs::Knowledge,
    class: Class::ReadOnly,
    load: Load::OnDemand,
    description: "Reads the owner's published knowledge: decisions, guidance and background. Use \
                  it when a task may depend on something already written down. With no arguments \
                  it lists the documents; find lists those that contain a text; path reads one.",
    input_schema: || {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "The document to read, as the list names it.",
                },
                "find": {
                    "type": "string",
                    "description": "List only documents that contain this text, in any case.",
                },
                "from": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "The byte to start at, as a cut result names it.",
                },
                "revision": {
                    "type": "string",
                    "description": "With from: the revision the cut result named.",
                },
            },
            "additionalProperties": false,
        })
    },
    result_limit: RESULT_LIMIT_MAX,
    more: |at| {
        format!(
            "[Cut here. To read on, call knowledge_read with the same arguments, from={at} and \
             the revision named above.]"
        )
    },
    action: |args| {
        let ask: Ask = tools::arguments(args)?;
        if ask.path.is_some() && ask.find.is_some() {
            return Err("Give path or find, not both.".into());
        }
        if ask.find.as_ref().is_some_and(|f| f.trim().is_empty()) {
            return Err("find is empty. Leave it out to list every document.".into());
        }
        if ask.from > 0 && ask.revision.is_none() {
            return Err("from needs revision: the one the cut result named.".into());
        }
        Ok(Action::ReadKnowledge(ask))
    },
};

/// One line of a list: `text` in short.
fn in_short(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(LINE_MAX) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

impl Publication {
    /// Every document, with its title.
    fn list(&self) -> String {
        let lines: String = self
            .documents
            .iter()
            .map(|(path, text)| {
                let title = text.lines().find_map(|l| l.strip_prefix("# "));
                match title {
                    Some(title) => format!("\n{path}: {}", in_short(title)),
                    None => format!("\n{path}"),
                }
            })
            .collect();
        format!("Documents ({}):{lines}", self.documents.len())
    }

    /// Each document whose path or text contains `wanted`, in any case, with
    /// the first line that does.
    fn find(&self, wanted: &str) -> String {
        let wanted = wanted.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&wanted);
        let found: Vec<String> = self
            .documents
            .iter()
            .filter_map(|(path, text)| match text.lines().find(|l| has(l)) {
                Some(line) => Some(format!("\n{path}: {}", in_short(line))),
                None => has(path).then(|| format!("\n{path}")),
            })
            .collect();
        if found.is_empty() {
            return "No document contains that text on one line. Try fewer words.".into();
        }
        format!(
            "Documents that contain it ({}):{}",
            found.len(),
            found.concat()
        )
    }

    /// The answer to `ask`, or why there is none.
    fn answer(&self, ask: &Ask) -> Result<Reply, String> {
        let revision = &self.revision;
        if ask.revision.as_ref().is_some_and(|r| r != revision) {
            return Err(format!(
                "The publication is now revision {revision}, not the one you named. Start again \
                 without from and revision."
            ));
        }
        let head = format!("Revision {revision} of the owner's published knowledge.");
        let whole = match (&ask.path, &ask.find) {
            (Some(path), _) => self.documents.get(path).cloned().ok_or_else(|| {
                format!(
                    "Revision {revision} has no document of that path. Call knowledge_read with \
                     no arguments to list them."
                )
            })?,
            (None, Some(wanted)) => self.find(wanted),
            (None, None) => self.list(),
        };
        Ok(Reply::part(head, "text", &whole, ask.from))
    }
}

/// What is remembered between two reads.
#[derive(Default)]
struct Memory {
    /// The last publication verified.
    verified: Option<Arc<Publication>>,
    /// The failure last reported, until a publication is verified again.
    reported: Option<Unverified>,
}

/// The owner's publications, and the last one verified.
pub struct Library {
    source: Option<Source>,
    diag: DiagnosticSink,
    /// How long [`Library::answer_in_time`] may take.
    patience: Duration,
    /// Held by the one read that [`Library::answer_in_time`] is making.
    pub(crate) reading: Arc<tokio::sync::Mutex<()>>,
    memory: Mutex<Memory>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl Library {
    /// The publications at `source`. Nothing is read yet. An agent's read may
    /// take for as long as `patience`.
    pub fn new(source: Option<Source>, diag: DiagnosticSink, patience: Duration) -> Self {
        Library {
            source,
            diag,
            patience,
            reading: Arc::default(),
            memory: Mutex::default(),
        }
    }

    /// The latest publication, if it is verified. It is looked for each time,
    /// and its files are read only if it is not the last one verified. A
    /// failure is reported to the operator once, as long as it stands. This
    /// blocks for as long as the files take to read.
    pub fn latest(&self) -> Result<Arc<Publication>, Unverified> {
        let source = self.source.as_ref().ok_or(Unverified::NotConfigured)?;
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let found = verify(source, memory.verified.as_ref());
        match &found {
            Ok(publication) => {
                memory.verified = Some(Arc::clone(publication));
                memory.reported = None;
            }
            Err(why) if memory.reported.as_ref() != Some(why) => {
                (self.diag)(Diagnostic {
                    stage: "knowledge",
                    code: why.code(),
                    detail: why.to_string(),
                });
                memory.reported = Some(why.clone());
            }
            Err(_) => {}
        }
        found
    }

    /// [`Library::answer`], made on a thread that may block. One that takes
    /// too long is refused and goes on there, so what it has checked is ready
    /// for a later call. Only one is made at a time, so none pile up behind it.
    pub async fn answer_in_time(self: &Arc<Self>, ask: Ask) -> Result<Reply, String> {
        let library = Arc::clone(self);
        let read = async move {
            let one = Arc::clone(&library.reading).lock_owned().await;
            tokio::task::spawn_blocking(move || {
                let _one = one;
                library.answer(&ask)
            })
            .await
        };
        let (code, detail) = match tokio::time::timeout(self.patience, read).await {
            Ok(Ok(said)) => return said,
            Ok(Err(e)) => ("knowledge_read_failed", e.to_string()),
            Err(_) => (
                "knowledge_not_ready",
                format!("no answer within {:?}", self.patience),
            ),
        };
        (self.diag)(Diagnostic {
            stage: "knowledge",
            code,
            detail,
        });
        Err(format!(
            "The owner's knowledge could not be read in time ({code}). A new publication may \
             still be being checked. Call knowledge_read again in a minute."
        ))
    }

    /// The answer to a call of `knowledge_read`, or why there is none. The
    /// agent gets a failure's code, and not its detail, which names paths on
    /// the owner's machine. This blocks, as [`Library::latest`] does.
    pub fn answer(&self, ask: &Ask) -> Result<Reply, String> {
        let publication = self.latest().map_err(|why| {
            format!(
                "There is no verified publication of the owner's knowledge to read ({}). Go on \
                 without it, and say so if your answer depends on it.",
                why.code()
            )
        })?;
        publication.answer(ask)
    }
}
