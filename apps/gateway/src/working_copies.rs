//! A chat's working copy (application spec section 4.9 and slice 13; kernel
//! design note section 4.6, "Roots").
//!
//! Before a chat on a repository opens, the device asks the gateway for a
//! working copy of one of the repositories the owner configured. The gateway
//! makes a new clone of it, with its own objects, under the configured root,
//! and answers with the clone's resolved path. The device then names that
//! path in `session.open`'s `write_roots`: the gateway composes no command.
//!
//! **After that, nothing here runs Git in the copy.** The kernel note gives
//! the session its workspace's `.git` to write, so hooks and configuration an
//! agent writes there must never run with the owner's rights. So the gateway
//! runs Git exactly once for a copy: the clone that makes it, into a
//! directory that does not exist yet, from the configured source. It never
//! reads, fetches, cleans or removes a copy afterwards; a repeated request
//! for the same copy is answered from the path alone.
//!
//! The clone itself runs no hook and reads no configuration but its own: an
//! empty template and an empty hooks directory, no system or global
//! configuration, no `GIT_*` variables from the gateway's environment, and
//! no hard links, so a session that rewrites its objects cannot reach the
//! source's.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;

use crate::services::wire::Repository;

/// The configuration block, `working_copies` in `gateway.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileWorkingCopies {
    /// Where the copies are made. An absolute directory that exists.
    pub root: PathBuf,
    /// Each repository by name: an absolute path to a Git repository.
    pub repositories: BTreeMap<String, PathBuf>,
    /// What each of them is on GitHub, as `owner/name`, for those that are
    /// there: services watch its pull requests for the chats that work in a
    /// copy of it (see [`crate::services::copies`]).
    #[serde(default)]
    pub github: BTreeMap<String, Repository>,
    /// The `git` program. Absent: `git` on the gateway's `PATH`.
    #[serde(default)]
    pub git: Option<PathBuf>,
    /// The longest one clone may take, in seconds. Absent: 300.
    #[serde(default)]
    pub clone_timeout_s: Option<u64>,
}

/// The longest a repository's name is.
pub const NAME_MAX: usize = 64;
/// The longest a request's identifier is.
pub const REQUEST_MAX: usize = 64;
/// The start of a staging directory's name. No copy's name starts so: a
/// repository's name starts with a letter or a digit.
const STAGING: &str = ".staging-";

/// Whether `s` is a repository's name: lower-case letters, digits, `.`,
/// `_` and `-`, starting with a letter or a digit.
pub fn valid_name(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.len() <= NAME_MAX
        && chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// Whether `s` is a request's identifier: lower-case letters, digits and
/// `-`, as a UUID is written. One case only, so that two identifiers never
/// name one directory on a file system that ignores case.
pub fn valid_request(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= REQUEST_MAX
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The checked configuration.
#[derive(Debug, Clone)]
pub struct WorkingCopies {
    root: PathBuf,
    repositories: BTreeMap<String, PathBuf>,
    github: BTreeMap<String, Repository>,
    git: PathBuf,
    timeout: Duration,
}

/// Why no working copy was made.
#[derive(Debug, PartialEq, Eq)]
pub enum CopyError {
    /// The name is not a configured repository.
    UnknownRepository,
    /// The request's identifier is not one ([`valid_request`]).
    BadRequest,
    /// The clone failed; `stage` and `detail` are for the operator.
    Failed {
        /// The failing step.
        stage: &'static str,
        /// What went wrong. No credential: the source is a local path.
        detail: String,
    },
}

/// A working copy, made or found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// The repository's name.
    pub repository: String,
    /// The copy's resolved path, for `session.open`'s `write_roots`.
    pub path: PathBuf,
    /// A failure after the copy was in place, for the operator: the copy is
    /// whole, and only its staging directory was left behind.
    pub leftover: Option<String>,
}

impl WorkingCopies {
    /// Checks a configuration block: the root and every source exist, are
    /// absolute, and are resolved here, once.
    pub fn load(f: FileWorkingCopies) -> Result<Self, String> {
        if !f.root.is_absolute() {
            return Err("working_copies.root must be an absolute path".into());
        }
        let root = f
            .root
            .canonicalize()
            .map_err(|e| format!("working_copies.root {}: {e}", f.root.display()))?;
        if root.to_str().is_none() {
            // A copy's path goes to the device and the kernel as text.
            return Err(format!(
                "working_copies.root {} is not UTF-8",
                root.display()
            ));
        }
        if !root.is_dir() {
            return Err(format!(
                "working_copies.root {} is not a directory",
                root.display()
            ));
        }
        let mut repositories = BTreeMap::new();
        for (name, source) in f.repositories {
            if !valid_name(&name) {
                return Err(format!(
                    "working_copies repository name {name:?}: use a-z, 0-9, '.', '_' and '-'"
                ));
            }
            if !source.is_absolute() {
                return Err(format!(
                    "working_copies repository {name:?}: the path must be absolute"
                ));
            }
            let source = source
                .canonicalize()
                .map_err(|e| format!("working_copies repository {name:?}: {e}"))?;
            if source.starts_with(&root) {
                // A copy is a session's: it is never a source.
                return Err(format!(
                    "working_copies repository {name:?} is inside the root, where sessions' copies are"
                ));
            }
            repositories.insert(name, source);
        }
        if let Some(name) = f.github.keys().find(|n| !repositories.contains_key(*n)) {
            return Err(format!(
                "working_copies.github names {name:?}, which is not among the repositories"
            ));
        }
        let timeout = Duration::from_secs(f.clone_timeout_s.unwrap_or(300).max(1));
        Ok(Self {
            root,
            repositories,
            github: f.github,
            git: f.git.unwrap_or_else(|| PathBuf::from("git")),
            timeout,
        })
    }

    /// The configured repositories' names, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.repositories.keys().map(String::as_str)
    }

    /// What each repository is on GitHub, by its name here.
    pub fn github(&self) -> &BTreeMap<String, Repository> {
        &self.github
    }

    /// The repository that `root` is a copy of, if [`make`](Self::make) gives
    /// out that path. Told from the path alone: nothing is read.
    pub fn repository_of(&self, root: &str) -> Option<&str> {
        let (rest, request) = root.rsplit_once('/')?;
        let (_, name) = rest.rsplit_once('/')?;
        let (name, _) = self.repositories.get_key_value(name)?;
        // As text: two paths are also equal when only one ends with a `/`.
        let given = valid_request(request) && self.place(name, request).to_str() == Some(root);
        given.then_some(name)
    }

    /// Removes the staging directories a gateway that stopped during a clone
    /// left behind: partial clones that no session was given. Removing them
    /// runs no Git. Only the serving gateway calls this, at start, before it
    /// takes requests; loading the configuration (as `push-test` does beside
    /// a live gateway) removes nothing. Returns how many it removed.
    pub fn sweep_stale_staging(&self) -> Result<usize, String> {
        let root = &self.root;
        let entries = std::fs::read_dir(root)
            .map_err(|e| format!("working_copies.root {}: {e}", root.display()))?;
        let mut removed = 0;
        for entry in entries {
            let entry =
                entry.map_err(|e| format!("working_copies.root {}: {e}", root.display()))?;
            if entry.file_name().to_string_lossy().starts_with(STAGING) {
                std::fs::remove_dir_all(entry.path()).map_err(|e| {
                    format!("remove the stale staging {}: {e}", entry.path().display())
                })?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Where request `request`'s copy of `repository` is, made or not: one
    /// directory per repository, one per request inside it. Neither name
    /// contains `/` and both are in one case, so two different pairs never
    /// name one place; and no repository's name starts with `.`, so none is
    /// a staging directory.
    fn place(&self, repository: &str, request: &str) -> PathBuf {
        self.root.join(repository).join(request)
    }

    /// The working copy for one open: request `request` of `repository`.
    ///
    /// The same request again (a device that lost the answer) gets the same
    /// copy, found by its path, with no Git run; a new request gets a new
    /// copy. The caller serialises calls.
    pub async fn make(&self, repository: &str, request: &str) -> Result<Copy, CopyError> {
        let Some(source) = self.repositories.get(repository) else {
            return Err(CopyError::UnknownRepository);
        };
        if !valid_request(request) {
            return Err(CopyError::BadRequest);
        }
        let dest = self.place(repository, request);
        let mut copy = Copy {
            repository: repository.to_owned(),
            path: dest.clone(),
            leftover: None,
        };
        // Only a finished clone is ever at `dest` (it is renamed there), so
        // its presence is the answer. Nothing reads inside it.
        if std::fs::symlink_metadata(&dest).is_ok() {
            return Ok(copy);
        }
        let staging = self.root.join(format!("{STAGING}{}", random_hex()?));
        let made = self.clone_into(source, &staging).await;
        let made = made.and_then(|()| {
            let place = |e: std::io::Error| CopyError::Failed {
                stage: "working_copy_place",
                detail: e.to_string(),
            };
            std::fs::create_dir_all(self.root.join(repository)).map_err(place)?;
            std::fs::rename(staging.join("copy"), &dest).map_err(place)
        });
        // The staging directory holds, at most, a failed clone that no
        // session has seen. A failure to remove it is reported with the
        // outcome and changes neither: the next start removes it.
        let cleaned = match std::fs::remove_dir_all(&staging) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Some(format!("staging {} not removed: {e}", staging.display()))
            }
            _ => None,
        };
        match made {
            Err(CopyError::Failed { stage, detail }) => Err(CopyError::Failed {
                stage,
                detail: match cleaned {
                    Some(c) => format!("{detail}; {c}"),
                    None => detail,
                },
            }),
            Err(e) => Err(e),
            Ok(()) => {
                copy.leftover = cleaned;
                Ok(copy)
            }
        }
    }

    /// Clones `source` to `staging/copy`. `staging` is new and empty, and
    /// serves as the clone's working directory, its template and its hooks
    /// directory, so nothing found anywhere else applies.
    async fn clone_into(&self, source: &Path, staging: &Path) -> Result<(), CopyError> {
        let failed = |stage: &'static str| {
            move |e: std::io::Error| CopyError::Failed {
                stage,
                detail: e.to_string(),
            }
        };
        std::fs::create_dir(staging).map_err(failed("working_copy_staging"))?;
        let empty = staging.join("empty");
        std::fs::create_dir(&empty).map_err(failed("working_copy_staging"))?;
        let mut cmd = tokio::process::Command::new(&self.git);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CEILING_DIRECTORIES", staging)
            .current_dir(&empty)
            .arg("-c")
            .arg(format!("core.hooksPath={}", empty.display()))
            .args(["-c", "core.fsmonitor=false", "-c", "protocol.allow=never"])
            .args(["-c", "protocol.file.allow=always"])
            .arg("clone")
            .arg(format!("--template={}", empty.display()))
            .args(["--no-hardlinks", "--quiet", "--"])
            .arg(source)
            .arg(staging.join("copy"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = cmd.spawn().map_err(failed("working_copy_spawn"))?;
        let out = match tokio::time::timeout(self.timeout, child.wait_with_output()).await {
            Ok(out) => out.map_err(failed("working_copy_clone"))?,
            Err(_) => {
                return Err(CopyError::Failed {
                    stage: "working_copy_clone",
                    detail: format!("the clone took longer than {}s", self.timeout.as_secs()),
                });
            }
        };
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(CopyError::Failed {
                stage: "working_copy_clone",
                detail: format!("git clone: {}: {}", out.status, stderr.trim()),
            });
        }
        Ok(())
    }
}

fn random_hex() -> Result<String, CopyError> {
    let b: [u8; 8] = mitzo_crypto_provider::rand::array().map_err(|_| CopyError::Failed {
        stage: "working_copy_staging",
        detail: "no random bytes".into(),
    })?;
    let mut s = String::with_capacity(2 * b.len());
    for x in b {
        write!(s, "{x:02x}").expect("writing to a String cannot fail");
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_requests() {
        for ok in ["mitzo-core", "a", "x.y_z-1", "0abc"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "-a", ".git", "A", "a/b", "a b", "..", &"a".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(valid_request("0f3a-11"));
        for bad in ["", "a/b", "a.b", "../x", "Ab", "0F3A", &"a".repeat(65)] {
            assert!(!valid_request(bad), "{bad}");
        }
    }

    #[test]
    fn loading_removes_nothing_and_the_sweep_removes_only_staging() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("copies");
        let src = d.path().join("src");
        std::fs::create_dir_all(root.join(".staging-0011/copy/.git")).unwrap();
        std::fs::create_dir_all(root.join("project/r1/.git")).unwrap();
        std::fs::create_dir(&src).unwrap();
        let copies = WorkingCopies::load(FileWorkingCopies {
            root: root.clone(),
            repositories: [("project".to_owned(), src)].into(),
            github: BTreeMap::new(),
            git: None,
            clone_timeout_s: None,
        })
        .unwrap();
        // Loading the configuration (push-test beside a live gateway) must
        // not touch a clone that gateway may have in progress.
        assert!(root.join(".staging-0011").is_dir());
        assert_eq!(copies.sweep_stale_staging(), Ok(1));
        assert!(!root.join(".staging-0011").exists());
        assert!(root.join("project/r1/.git").is_dir());
    }

    #[test]
    fn different_pairs_never_name_one_place() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("copies");
        std::fs::create_dir(&root).unwrap();
        let src = d.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let copies = WorkingCopies::load(FileWorkingCopies {
            root,
            repositories: [("a".to_owned(), src.clone()), ("a--b".to_owned(), src)].into(),
            github: BTreeMap::new(),
            git: None,
            clone_timeout_s: None,
        })
        .unwrap();
        assert_ne!(copies.place("a", "b--c"), copies.place("a--b", "c"));
        // And each is told from its path, which need not be there.
        let of = |path: PathBuf| copies.repository_of(path.to_str().unwrap());
        assert_eq!(of(copies.place("a", "b--c")), Some("a"));
        assert_eq!(of(copies.place("a--b", "c")), Some("a--b"));
        for other in [
            copies.root.join("a"),
            copies.place("a", "c/src"),
            copies.place("a", "c/.."),
            copies.place("a", "c/"),
            copies.place("a", "C"),
            copies.place("b", "c"),
            copies.place("x/../a", "c"),
            d.path().join("a/c"),
            "a/c".into(),
            "c".into(),
        ] {
            assert_eq!(of(other.clone()), None, "{}", other.display());
        }
        // One case only: "R1" is not a request, so it cannot alias "r1".
        assert!(!valid_request("R1"));
    }

    #[test]
    fn a_bad_block_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("copies");
        std::fs::create_dir(&root).unwrap();
        let src = d.path().join("src");
        std::fs::create_dir(&src).unwrap();
        let block = |root: &Path, name: &str, src: &Path| FileWorkingCopies {
            root: root.to_owned(),
            repositories: [(name.to_owned(), src.to_owned())].into(),
            github: BTreeMap::new(),
            git: None,
            clone_timeout_s: None,
        };
        assert!(WorkingCopies::load(block(&root, "ok", &src)).is_ok());
        assert!(WorkingCopies::load(block(Path::new("copies"), "ok", &src)).is_err());
        assert!(WorkingCopies::load(block(&d.path().join("none"), "ok", &src)).is_err());
        assert!(WorkingCopies::load(block(&root, "Bad", &src)).is_err());
        assert!(WorkingCopies::load(block(&root, "ok", Path::new("src"))).is_err());
        assert!(WorkingCopies::load(block(&root, "ok", &d.path().join("none"))).is_err());
        let github = |name: &str| FileWorkingCopies {
            github: [(name.to_owned(), "example/ok".parse().unwrap())].into(),
            ..block(&root, "ok", &src)
        };
        assert!(WorkingCopies::load(github("ok")).is_ok());
        assert!(WorkingCopies::load(github("other")).is_err());
        let inside = root.join("x");
        std::fs::create_dir(&inside).unwrap();
        assert!(WorkingCopies::load(block(&root, "ok", &inside)).is_err());
    }
}
