//! The custodian of this build: the owner's enrolled model credentials, in
//! files in the data directory (kernel design note, section 4.3, "The
//! custodian" and "The enrolment interface").
//!
//! - **Enrolled at the Mac, never over the wire.** Only the local
//!   `mitzo-kerneld account` command writes the store; the value is read
//!   from standard input, never from the command line.
//! - **One file per label**: `DIR/accounts/<label>.json`, readable by the
//!   owner alone, in a directory readable by the owner alone. The data
//!   directory is among the kernel's records, which every session profile
//!   protects, so no session can read it.
//! - **`status` never carries the value**, and neither does any error or
//!   diagnostic. `issue` returns it only inside a [`CredentialBlock`],
//!   whose value never formats.
//! - **An unreadable store is never "not enrolled"**: `status` answers an
//!   error and `issue` answers [`IssueError::Unavailable`], so the kernel
//!   reports it rather than refusing the open as if nothing were enrolled.
//!
//! What this does not protect against, as for the callers' credentials: an
//! unsandboxed process of the same user can read these files. The design's
//! Keychain custodian replaces this store behind the same port.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mitzo_kernel::ports::{
    Account, AccountState, CredentialBlock, CredentialProfile, Custodian, IssueError, IssueRequest,
    Secret, StatusError,
};
use mitzo_kernel::record::UpstreamReason;
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use crate::daemon::Clock;

/// The store's directory in the data directory.
pub const DIR: &str = "accounts";

/// The model credential kinds the relay takes, by their enrolment spelling
/// (`mitzo_relay::CredentialKind`). One spelling everywhere: the store, the
/// view, the manifest's accounts map and the relay.
pub const MODEL_KINDS: [&str; 3] = ["anthropic-api-key", "anthropic-oauth", "openai-api-key"];

/// The longest label.
pub const LABEL_MAX: usize = 64;

/// One enrolled credential, as stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    kind: String,
    #[serde(default)]
    models: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expiry_ms: Option<u64>,
    value: String,
}

/// Why the store could not be used. Never carries a value.
#[derive(Debug)]
pub enum AccountError {
    /// Reading or writing failed.
    Io(&'static str, io::Error),
    /// A file is not an account, or is readable by others.
    Corrupt(String),
    /// The label is not 1 to 64 of `[A-Za-z0-9._-]`.
    Label(String),
    /// The kind is not one the relay takes.
    Kind(String),
    /// The value is empty or not printable ASCII.
    Value(&'static str),
    /// Nothing is enrolled under the label.
    NotEnrolled(String),
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(stage, e) => write!(f, "account store {stage}: {e}"),
            Self::Corrupt(why) => write!(f, "account store: {why}"),
            Self::Label(l) => write!(f, "label {l:?} is not 1 to {LABEL_MAX} of [A-Za-z0-9._-]"),
            Self::Kind(k) => write!(f, "kind {k:?} is not one of {}", MODEL_KINDS.join(", ")),
            Self::Value(why) => write!(f, "credential value: {why}"),
            Self::NotEnrolled(l) => write!(f, "nothing is enrolled under {l:?}"),
        }
    }
}

impl std::error::Error for AccountError {}

/// Checks a label: 1 to [`LABEL_MAX`] of `[A-Za-z0-9._-]`, not starting
/// with a dot, so it is a file name and nothing else.
pub fn check_label(label: &str) -> Result<(), AccountError> {
    let ok = !label.is_empty()
        && label.len() <= LABEL_MAX
        && !label.starts_with('.')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(AccountError::Label(label.to_owned()))
    }
}

/// What the `account` command enrols. The value is kept out of `Debug`.
pub struct Enrolment {
    /// The credential's kind, one of [`MODEL_KINDS`].
    pub kind: String,
    /// The models the owner says it allows (informational, section 3.12).
    pub models: BTreeSet<String>,
    /// When it expires, in milliseconds since the Unix epoch.
    pub expiry_ms: Option<u64>,
    /// The value.
    pub value: Secret,
}

impl std::fmt::Debug for Enrolment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enrolment")
            .field("kind", &self.kind)
            .field("models", &self.models)
            .field("expiry_ms", &self.expiry_ms)
            .finish_non_exhaustive()
    }
}

/// The account store in a data directory.
#[derive(Debug, Clone)]
pub struct AccountStore {
    dir: PathBuf,
}

impl AccountStore {
    /// The store in `data_dir`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(DIR),
        }
    }

    fn path(&self, label: &str) -> PathBuf {
        self.dir.join(format!("{label}.json"))
    }

    /// Enrols `e` under `label`, replacing what was there. Written to a new
    /// file readable by the owner alone, flushed, then renamed into place.
    pub fn enrol(&self, label: &str, e: &Enrolment) -> Result<(), AccountError> {
        check_label(label)?;
        if !MODEL_KINDS.contains(&e.kind.as_str()) {
            return Err(AccountError::Kind(e.kind.clone()));
        }
        let value = e.value.expose();
        if value.is_empty() {
            return Err(AccountError::Value("empty"));
        }
        if !value.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            return Err(AccountError::Value("not printable ASCII"));
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|e| AccountError::Io("directory", e))?;
        let stored = Stored {
            kind: e.kind.clone(),
            models: e.models.clone(),
            expiry_ms: e.expiry_ms,
            value: value.to_owned(),
        };
        let bytes = serde_json::to_vec_pretty(&stored)
            .unwrap_or_else(|err| unreachable!("an account encodes: {err}"));
        let path = self.path(label);
        let tmp = self.dir.join(format!(".{label}.json.new"));
        match fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(AccountError::Io("write", err)),
        }
        let write = || -> io::Result<()> {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &path)?;
            fs::File::open(&self.dir)?.sync_all()
        };
        write().map_err(|err| AccountError::Io("write", err))
    }

    /// Removes the credential under `label`.
    pub fn remove(&self, label: &str) -> Result<(), AccountError> {
        check_label(label)?;
        match fs::remove_file(self.path(label)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(AccountError::NotEnrolled(label.to_owned()))
            }
            Err(e) => Err(AccountError::Io("remove", e)),
        }
    }

    /// Every enrolled label. An absent store has none.
    pub fn labels(&self) -> Result<BTreeSet<String>, AccountError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
            Err(e) => return Err(AccountError::Io("list", e)),
        };
        let mut labels = BTreeSet::new();
        for entry in entries {
            let entry = entry.map_err(|e| AccountError::Io("list", e))?;
            let name = entry.file_name();
            let Some(label) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            if check_label(label).is_ok() {
                labels.insert(label.to_owned());
            }
        }
        Ok(labels)
    }

    /// The stored credential under `label`, if any. Refuses a file others
    /// can read: its value may have been seen.
    fn load(&self, label: &str) -> Result<Option<Stored>, AccountError> {
        check_label(label)?;
        let path = self.path(label);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(AccountError::Io("read", e)),
        };
        let mode = fs::metadata(&path)
            .map_err(|e| AccountError::Io("read", e))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            return Err(AccountError::Corrupt(format!(
                "{label}.json is readable or writable by others; enrol it again"
            )));
        }
        // serde_json's errors name a position, never the input's text.
        let stored: Stored = serde_json::from_slice(&bytes)
            .map_err(|e| AccountError::Corrupt(format!("{label}.json: {e}")))?;
        if !MODEL_KINDS.contains(&stored.kind.as_str()) {
            return Err(AccountError::Corrupt(format!(
                "{label}.json: kind {:?} is not a model kind",
                stored.kind
            )));
        }
        Ok(Some(stored))
    }

    /// `account.status {label}` at `now`: never the value.
    pub fn status(&self, label: &str, now: u64) -> Result<Account, AccountError> {
        Ok(match self.load(label)? {
            None => Account::not_enrolled(),
            Some(s) => Account {
                state: if s.expiry_ms.is_some_and(|e| e <= now) {
                    AccountState::Expired
                } else {
                    AccountState::Usable
                },
                kind: s.kind,
                expiry: s.expiry_ms,
                models: s.models,
            },
        })
    }

    /// A digest of each label's file, to see an enrolment or removal at
    /// the Mac (R6). The digest covers the value, and is kept in memory
    /// only to compare.
    pub fn fingerprints(&self) -> Result<BTreeMap<String, [u8; 32]>, AccountError> {
        let mut out = BTreeMap::new();
        for label in self.labels()? {
            match fs::read(self.path(&label)) {
                Ok(bytes) => {
                    let mut d = [0u8; 32];
                    d.copy_from_slice(digest(&SHA256, &bytes).as_ref());
                    out.insert(label, d);
                }
                // Removed between the listing and the read.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(AccountError::Io("read", e)),
            }
        }
        Ok(out)
    }
}

/// The kernel's [`Custodian`] on the account store.
pub struct FileCustodian {
    store: AccountStore,
    clock: Clock,
}

impl std::fmt::Debug for FileCustodian {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileCustodian")
            .field("store", &self.store)
            .finish_non_exhaustive()
    }
}

impl FileCustodian {
    /// The custodian of the store in `data_dir`, reading time from `clock`.
    pub fn new(data_dir: &Path, clock: Clock) -> Self {
        Self {
            store: AccountStore::new(data_dir),
            clock,
        }
    }

    /// The same, with the system clock.
    pub fn system(data_dir: &Path) -> Self {
        Self::new(data_dir, crate::daemon::system_clock())
    }
}

impl Custodian for FileCustodian {
    fn status(&mut self, label: &str) -> Result<Account, StatusError> {
        self.store
            .status(label, (self.clock)())
            .map_err(|e| StatusError(e.to_string()))
    }

    fn issue(&mut self, request: &IssueRequest) -> Result<CredentialBlock, IssueError> {
        if request.profile != CredentialProfile::Model {
            return Err(IssueError::Unavailable(format!(
                "this custodian issues no credential for the {:?} profile",
                request.profile
            )));
        }
        let stored = match self.store.load(&request.label) {
            Ok(Some(s)) => s,
            Ok(None) => {
                return Err(IssueError::Unavailable(format!(
                    "nothing is enrolled under {:?}",
                    request.label
                )));
            }
            Err(e) => return Err(IssueError::Unavailable(e.to_string())),
        };
        if stored.expiry_ms.is_some_and(|e| e <= (self.clock)()) {
            return Err(IssueError::Refused(UpstreamReason::CredentialExpired));
        }
        Ok(CredentialBlock {
            profile: CredentialProfile::Model,
            kind: stored.kind,
            expiry: stored.expiry_ms,
            metadata: BTreeMap::new(),
            value: Secret::new(stored.value),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_kernel::ids::{InstanceNo, SessionId};
    use std::sync::Arc;

    const VALUE: &str = "sk-ant-api03-custodian-test-value";

    fn enrolment(kind: &str, expiry_ms: Option<u64>) -> Enrolment {
        Enrolment {
            kind: kind.into(),
            models: BTreeSet::from(["m".to_owned()]),
            expiry_ms,
            value: Secret::new(VALUE),
        }
    }

    fn request(label: &str, profile: CredentialProfile) -> IssueRequest {
        IssueRequest {
            label: label.into(),
            profile,
            session: SessionId(1),
            instance: InstanceNo(1),
            scope: BTreeSet::new(),
        }
    }

    fn custodian(dir: &Path, now: u64) -> FileCustodian {
        FileCustodian::new(dir, Arc::new(move || now))
    }

    #[test]
    fn enrol_status_issue_remove() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        assert_eq!(c.status("work").unwrap(), Account::not_enrolled());
        assert!(store.labels().unwrap().is_empty());

        store
            .enrol("work", &enrolment("anthropic-api-key", None))
            .unwrap();
        let a = c.status("work").unwrap();
        assert_eq!(a.kind, "anthropic-api-key");
        assert_eq!(a.state, AccountState::Usable);
        assert_eq!(a.models, BTreeSet::from(["m".to_owned()]));
        assert_eq!(store.labels().unwrap(), BTreeSet::from(["work".to_owned()]));

        let block = c.issue(&request("work", CredentialProfile::Model)).unwrap();
        assert_eq!(block.kind, "anthropic-api-key");
        assert_eq!(block.value.expose(), VALUE);
        assert!(!format!("{block:?} {a:?}").contains(VALUE));

        // The files are the owner's alone.
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.path().join(DIR)), 0o700);
        assert_eq!(mode(&dir.path().join(DIR).join("work.json")), 0o600);

        store.remove("work").unwrap();
        assert_eq!(c.status("work").unwrap(), Account::not_enrolled());
        assert!(matches!(
            store.remove("work"),
            Err(AccountError::NotEnrolled(_))
        ));
    }

    #[test]
    fn issue_refuses_what_it_cannot_serve() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        store
            .enrol("old", &enrolment("anthropic-oauth", Some(5)))
            .unwrap();
        let mut c = custodian(dir.path(), 5);
        assert_eq!(c.status("old").unwrap().state, AccountState::Expired);
        assert_eq!(
            c.issue(&request("old", CredentialProfile::Model)),
            Err(IssueError::Refused(UpstreamReason::CredentialExpired))
        );
        assert!(matches!(
            c.issue(&request("none", CredentialProfile::Model)),
            Err(IssueError::Unavailable(_))
        ));
        assert!(matches!(
            c.issue(&request("old", CredentialProfile::Github)),
            Err(IssueError::Unavailable(_))
        ));
    }

    #[test]
    fn an_unreadable_store_is_never_not_enrolled() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        store
            .enrol("work", &enrolment("anthropic-api-key", None))
            .unwrap();
        let path = dir.path().join(DIR).join("work.json");

        // Readable by others: refused, and the value is not shown.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let mut c = custodian(dir.path(), 0);
        let e = c.status("work").unwrap_err();
        assert!(!e.0.contains(VALUE), "{e:?}");
        assert!(matches!(
            c.issue(&request("work", CredentialProfile::Model)),
            Err(IssueError::Unavailable(_))
        ));

        // Not an account: an error that never echoes the file.
        fs::write(&path, format!("{{\"value\":\"{VALUE}\"")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let e = c.status("work").unwrap_err();
        assert!(!e.0.contains(VALUE), "{e:?}");
    }

    #[test]
    fn enrolment_checks_its_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        for bad in ["", ".hidden", "a/b", "../x", &"x".repeat(65)] {
            assert!(
                matches!(
                    store.enrol(bad, &enrolment("anthropic-api-key", None)),
                    Err(AccountError::Label(_))
                ),
                "{bad:?}"
            );
        }
        assert!(matches!(
            store.enrol("k", &enrolment("anthropic-api", None)),
            Err(AccountError::Kind(_))
        ));
        let mut blank = enrolment("anthropic-api-key", None);
        blank.value = Secret::new("");
        assert!(matches!(
            store.enrol("k", &blank),
            Err(AccountError::Value(_))
        ));
        let mut spaced = enrolment("anthropic-api-key", None);
        spaced.value = Secret::new("has space");
        assert!(matches!(
            store.enrol("k", &spaced),
            Err(AccountError::Value(_))
        ));
    }

    #[test]
    fn fingerprints_change_with_each_enrolment() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        assert!(store.fingerprints().unwrap().is_empty());
        store
            .enrol("a", &enrolment("anthropic-api-key", None))
            .unwrap();
        let one = store.fingerprints().unwrap();
        store
            .enrol("a", &enrolment("anthropic-api-key", Some(99)))
            .unwrap();
        let two = store.fingerprints().unwrap();
        assert_ne!(one.get("a"), two.get("a"));
        store.remove("a").unwrap();
        assert!(store.fingerprints().unwrap().is_empty());
    }
}
