//! The custodian of this build: the owner's enrolled model credentials, in
//! files in the data directory (kernel design note, section 4.3, "The
//! custodian" and "The enrolment interface").
//!
//! - **Written in two ways.** The local `mitzo-kerneld account` command
//!   enrols, replaces and removes; it reads the value from standard input,
//!   never from the command line. The daemon does the same with an API key,
//!   and no other kind, for the owner on a client connection
//!   (`account.add_key`, `account.replace_key` and `account.remove_key`,
//!   rules `ENROL-key` and `ENROL-change`). Each account says when its
//!   credential was put there, and which way.
//! - **Each credential has an identifier**, new and random at every
//!   enrolment, addition and replacement. Enrolling and adding never replace
//!   anything. Replacing and removing name the credential they change, and
//!   compare and write under one lock, so one that is late or repeated
//!   changes nothing.
//! - **One file per label**: `DIR/accounts/<label>.json`, readable by the
//!   owner alone, in a directory readable by the owner alone. The data
//!   directory is among the kernel's records, which every session profile
//!   protects, so no session can read it.
//! - **`status` never carries the value**, and neither does any error or
//!   diagnostic. `issue` returns it only inside a [`CredentialBlock`],
//!   whose value never formats.
//! - **One copy.** A write goes through a file beside the account's own, and
//!   one that a crash left there is removed by the next write and at the
//!   daemon's start. What is read into memory is cleared after use.
//! - **A file that cannot be used is never "not enrolled"**
//!   (`ENROL-unreadable`): `status` says why it cannot, or answers an error
//!   if the system did not let it be read, and `issue` answers
//!   [`IssueError::Unavailable`]. Of what is in such a file only its kind is
//!   told, and only a kind this version knows. It is removed by the word for
//!   its state, and never written over.
//!
//! What this does not protect against, as for the callers' credentials: an
//! unsandboxed process of the same user can read these files. The design's
//! Keychain custodian replaces this store behind the same port.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mitzo_client_transport::account::{ApiKeyKind, KeyValue};
use mitzo_crypto_provider::digest::sha256;
use mitzo_crypto_provider::rand;
use mitzo_kernel::ids::CredentialRef;
use mitzo_kernel::ports::{
    Account, AccountState, Added, AddedBy, CredentialBlock, CredentialProfile, Custodian,
    FileReason, IssueError, IssueRequest, Secret, StatusError,
};
use mitzo_kernel::record::UpstreamReason;
use serde::de::{self, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroizing;

use crate::daemon::Clock;

/// The store's directory in the data directory.
pub const DIR: &str = "accounts";

/// The model credential kinds the relay takes, by their enrolment spelling
/// (`mitzo_relay::CredentialKind`). One spelling everywhere: the store, the
/// view, the manifest's accounts map and the relay.
pub const MODEL_KINDS: [&str; 3] = ["anthropic-api-key", "anthropic-oauth", "openai-api-key"];

/// Whether a client may replace or remove a credential of `kind`: the API
/// keys only. The others are changed at the Mac.
fn is_api_key(kind: &str) -> bool {
    ApiKeyKind::ALL.iter().any(|k| k.as_str() == kind)
}

/// The longest label.
pub const LABEL_MAX: usize = 64;

/// How the name of a file that is still being written ends.
const UNFINISHED: &str = ".json.new";

/// The stage of an [`AccountError::Io`] that says the system did not let an
/// account's file be read: `unknown`, `read_failed`.
pub const READ: &str = "read";

/// How long a write waits for another one.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// One enrolled credential, as stored.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    kind: String,
    #[serde(default)]
    models: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expiry_ms: Option<u64>,
    /// Absent from a file written before revision 24. A daemon from before
    /// then refuses a file that has it (the note's section 17.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added: Option<Added>,
    /// Which credential it is. Absent from a file written before revision
    /// 26, and a daemon from before then refuses a file that has it (the
    /// note's section 19.3).
    #[serde(default)]
    credential: CredentialRef,
    value: KeyValue,
}

impl Stored {
    /// The account in `bytes`, or why there is none. The reason is all that
    /// is kept of a parser's error: some of them quote the input.
    fn read(bytes: &[u8]) -> Result<Self, FileReason> {
        if is_newer(bytes) {
            return Err(FileReason::Newer);
        }
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|s| fields(bytes).is_some() && check_value(s.value.expose()).is_ok())
            .ok_or(FileReason::Damaged)
    }
}

/// The fields of [`Stored`].
#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(field_identifier, rename_all = "snake_case")]
enum StoredField {
    Kind,
    Models,
    ExpiryMs,
    Added,
    Credential,
    Value,
    #[serde(other)]
    Unknown,
}

/// The fields of [`Added`].
#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(field_identifier, rename_all = "snake_case")]
enum AddedField {
    At,
    By,
    #[serde(other)]
    Unknown,
}

/// The ways of [`AddedBy`].
#[derive(Deserialize, PartialEq)]
#[serde(field_identifier, rename_all = "snake_case")]
enum Way {
    Mac,
    Client,
    #[serde(other)]
    Unknown,
}

/// The name in a file's kind field.
#[derive(Clone, Copy, PartialEq)]
enum KindName {
    Known(&'static str),
    /// A name this version does not know, which could be anything, so it is
    /// not kept.
    Unknown,
}

impl<'de> Deserialize<'de> for KindName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Name;
        impl de::Visitor<'_> for Name {
            type Value = KindName;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a name")
            }
            fn visit_str<E: de::Error>(self, name: &str) -> Result<KindName, E> {
                if name.is_empty() {
                    return Err(E::custom("empty"));
                }
                let known = MODEL_KINDS.into_iter().find(|k| *k == name);
                Ok(known.map_or(KindName::Unknown, KindName::Known))
            }
        }
        d.deserialize_str(Name)
    }
}

/// The fields of `bytes`, if they are one complete JSON object and nothing
/// else. Like the looks below, it copies nothing of what is in the file.
fn fields(bytes: &[u8]) -> Option<BTreeMap<StoredField, IgnoredAny>> {
    serde_json::from_slice(bytes).ok()
}

/// The kind in `bytes`, if they are whole and it holds a name. It is never
/// taken from a part of a file.
fn kind_in(bytes: &[u8]) -> Option<KindName> {
    #[derive(Deserialize)]
    struct Kinded {
        kind: KindName,
    }
    fields(bytes)?;
    let kinded: Kinded = serde_json::from_slice(bytes).ok()?;
    Some(kinded.kind)
}

/// Whether `bytes` are whole and have a field, a kind or a way in them that
/// this version does not know: a newer one saved them.
fn is_newer(bytes: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Dated<T> {
        added: T,
    }
    #[derive(Deserialize)]
    struct Put {
        by: Way,
    }
    let Some(fields) = fields(bytes) else {
        return false;
    };
    let added = serde_json::from_slice::<Dated<BTreeMap<AddedField, IgnoredAny>>>(bytes);
    let way = serde_json::from_slice::<Dated<Put>>(bytes);
    fields.contains_key(&StoredField::Unknown)
        || kind_in(bytes) == Some(KindName::Unknown)
        || added.is_ok_and(|d| d.added.contains_key(&AddedField::Unknown))
        || way.is_ok_and(|d| d.added.by == Way::Unknown)
}

/// What was read of an account's file, cleared when dropped.
struct Contents {
    bytes: Zeroizing<Vec<u8>>,
    mode: u32,
}

/// What is in an account's file that could be read.
enum Found {
    /// An account that can be used.
    Account(Stored),
    /// One that cannot, and its kind, if the file has one.
    Unusable(FileReason, Option<KindName>),
}

/// What holds a label, for a change that did not get it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holds {
    /// An account that can be used, with this credential.
    Credential(CredentialRef),
    /// A file that cannot be used.
    Unusable(FileReason),
}

impl std::fmt::Display for Holds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Credential(c) => write!(f, "credential {c}"),
            Self::Unusable(why) => write!(f, "a file that cannot be used ({})", why.as_str()),
        }
    }
}

/// What a removal names (`ENROL-change`, `ENROL-unreadable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    /// The credential of an account that can be used.
    Credential(CredentialRef),
    /// The state `unreadable`: the file is exposed or damaged.
    Unreadable,
    /// The state `unknown`: the file cannot be read just now, or a newer
    /// version saved it. Its key may be good, so only the Mac's command
    /// removes it.
    Unknown,
}

impl From<CredentialRef> for Named {
    fn from(c: CredentialRef) -> Self {
        Self::Credential(c)
    }
}

/// What a credential is put under a label with: when, by which way, and as
/// which credential.
struct Placed {
    added: Added,
    credential: CredentialRef,
}

impl Placed {
    /// A new credential, with an identifier no other has.
    fn new(at: u64, by: AddedBy) -> Result<Self, AccountError> {
        let bits = rand::array().map_err(|e| AccountError::Random(e.to_string()))?;
        Ok(Self {
            added: Added { at, by },
            credential: CredentialRef::Id(u128::from_be_bytes(bits)),
        })
    }
}

/// Why a credential was not replaced or removed (`ENROL-change`). Never
/// carries any of a value.
#[derive(Debug)]
pub enum ChangeError {
    /// The label is not 1 to 64 of `[A-Za-z0-9._-]`.
    Label,
    /// The relay would refuse the new value at every launch.
    Value,
    /// There is no account under the label.
    Missing,
    /// The account's kind is changed at the Mac only.
    Kind,
    /// The label holds this, not what was named. It is unchanged.
    Stale(Holds),
    /// Nothing was changed.
    NotChanged(AccountError),
    /// It may have been changed: it was, and that may not outlast a crash.
    Unknown(AccountError),
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Label => write!(
                f,
                "a label is 1 to {LABEL_MAX} of [A-Za-z0-9._-], and does not start with a dot"
            ),
            Self::Value => f.write_str("the value is refused for the account's kind"),
            Self::Missing => f.write_str("nothing is enrolled under the label"),
            Self::Kind => f.write_str("this kind is changed at the Mac"),
            Self::Stale(now) => write!(f, "the label now holds {now}"),
            Self::NotChanged(e) => write!(f, "nothing was changed: {e}"),
            Self::Unknown(e) => write!(f, "it may not outlast a crash: {e}"),
        }
    }
}

impl std::error::Error for ChangeError {}

/// Why no key was added. Never carries any of what was sent.
#[derive(Debug)]
pub enum AddError {
    /// The label is not 1 to 64 of `[A-Za-z0-9._-]`.
    Label,
    /// The kind is not one the relay takes.
    Kind,
    /// The relay would refuse the value at every launch.
    Value,
    /// There is an account under the label. It is unchanged. With an error,
    /// the new key's unfinished file could not be removed.
    LabelInUse(Option<AccountError>),
    /// Nothing was saved.
    NotSaved(AccountError),
    /// It may have been saved: it is in place, and that may not outlast a
    /// crash.
    Unknown(AccountError),
}

/// Puts `new` at `path`, unless there is something there already
/// ([`io::ErrorKind::AlreadyExists`]). One step, with no moment at which the
/// credential has two names.
fn rename_new(new: &Path, path: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, new, CWD, path, RenameFlags::NOREPLACE)?)
}

/// Why the store could not be used. Never carries a value.
#[derive(Debug)]
pub enum AccountError {
    /// Reading or writing failed.
    Io(&'static str, io::Error),
    /// Writing failed, and then the unfinished file could not be removed.
    Leftover(&'static str, io::Error, io::Error),
    /// The label is not 1 to 64 of `[A-Za-z0-9._-]`.
    Label(String),
    /// The kind is not one the relay takes.
    Kind(String),
    /// The value is empty or not printable ASCII.
    Value(&'static str),
    /// The label is in use, by this. It is unchanged.
    InUse(String, Holds),
    /// There was no random number for a new identifier.
    Random(String),
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(stage, e) => write!(f, "account store {stage}: {e}"),
            Self::Leftover(stage, e, left) => write!(
                f,
                "account store {stage}: {e}; an unfinished file that holds the credential could not be removed: {left}"
            ),
            Self::Label(l) => write!(f, "label {l:?} is not 1 to {LABEL_MAX} of [A-Za-z0-9._-]"),
            Self::Kind(k) => write!(f, "kind {k:?} is not one of {}", MODEL_KINDS.join(", ")),
            Self::Value(why) => write!(f, "credential value: {why}"),
            Self::InUse(l, by) => write!(f, "{l:?} is in use, with {by}"),
            Self::Random(e) => write!(f, "no identifier for the credential: {e}"),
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

/// Checks what every kind's value is: printable ASCII, with no space.
fn check_value(value: &str) -> Result<(), AccountError> {
    if value.is_empty() {
        return Err(AccountError::Value("empty"));
    }
    if !value.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return Err(AccountError::Value("not printable ASCII"));
    }
    Ok(())
}

/// What is enrolled. The value is kept out of `Debug`.
pub struct Enrolment {
    /// The credential's kind, one of [`MODEL_KINDS`].
    pub kind: String,
    /// The models the owner says it allows (informational, section 3.12).
    pub models: BTreeSet<String>,
    /// When it expires, in milliseconds since the Unix epoch.
    pub expiry_ms: Option<u64>,
    /// The value, cleared when dropped.
    pub value: KeyValue,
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

/// What takes the place of a credential.
#[derive(Debug)]
pub struct Replacement {
    /// The models the owner says it allows. None: the account's stay.
    pub models: Option<BTreeSet<String>>,
    /// When it expires, in milliseconds since the Unix epoch.
    pub expiry_ms: Option<u64>,
    /// The value, cleared when dropped.
    pub value: KeyValue,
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

    /// Enrols `e` under `label` at the Mac, and returns the new credential.
    /// It never replaces anything ([`AccountError::InUse`]; revision 26).
    /// Written to a new file readable by the owner alone, flushed, then
    /// renamed into place. `now` is kept as when it was added.
    pub fn enrol(
        &self,
        label: &str,
        e: &Enrolment,
        now: u64,
    ) -> Result<CredentialRef, AccountError> {
        check_label(label)?;
        if !MODEL_KINDS.contains(&e.kind.as_str()) {
            return Err(AccountError::Kind(e.kind.clone()));
        }
        check_value(e.value.expose())?;
        let _held = self.write_lock()?;
        self.sweep()?;
        // A file that cannot be read is in use too, and this says why it
        // cannot. The rename below decides.
        if let Some(there) = self.look(label)? {
            let holds = match there {
                Found::Account(s) => Holds::Credential(s.credential),
                Found::Unusable(why, _) => Holds::Unusable(why),
            };
            return Err(AccountError::InUse(label.to_owned(), holds));
        }
        let placed = Placed::new(now, AddedBy::Mac)?;
        let new = self.write_new(label, e, &placed)?;
        rename_new(&new, &self.path(label)).map_err(|err| self.unwritten("rename", &new, err))?;
        self.flush()?;
        Ok(placed.credential)
    }

    /// Adds the API key `e` under `label` (`account.add_key`, `ENROL-key`).
    /// It never replaces anything: a label that has a file is in use,
    /// whatever is in the file. The answer says what is certain:
    ///
    /// - `Ok`, with the new credential: the key is saved, and stays saved
    ///   after a crash.
    /// - [`AddError::NotSaved`]: there is no account under the label.
    /// - [`AddError::Unknown`]: there may be one.
    pub fn add(&self, label: &str, e: &Enrolment, now: u64) -> Result<CredentialRef, AddError> {
        check_label(label).map_err(|_| AddError::Label)?;
        if !MODEL_KINDS.contains(&e.kind.as_str()) {
            return Err(AddError::Kind);
        }
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis(now);
        // The check each launch makes, the kind's known prefixes included.
        crate::session::model_value(&e.kind, e.value.expose(), e.expiry_ms, at)
            .map_err(|_| AddError::Value)?;
        let _held = self.write_lock().map_err(AddError::NotSaved)?;
        self.sweep().map_err(AddError::NotSaved)?;
        // Before the key is written anywhere; the rename below decides.
        match fs::symlink_metadata(self.path(label)) {
            Ok(_) => return Err(AddError::LabelInUse(None)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(AddError::NotSaved(AccountError::Io("look up", err))),
        }
        let placed = Placed::new(now, AddedBy::Client).map_err(AddError::NotSaved)?;
        let new = self
            .write_new(label, e, &placed)
            .map_err(AddError::NotSaved)?;
        self.place(&new, label)?;
        self.flush().map_err(AddError::Unknown)?;
        Ok(placed.credential)
    }

    /// Puts the unfinished file `new` in place under `label`, unless there
    /// is an account there already.
    fn place(&self, new: &Path, label: &str) -> Result<(), AddError> {
        let Err(err) = rename_new(new, &self.path(label)) else {
            return Ok(());
        };
        let in_use = err.kind() == io::ErrorKind::AlreadyExists;
        Err(match self.unwritten("rename", new, err) {
            why @ AccountError::Leftover(..) if in_use => AddError::LabelInUse(Some(why)),
            _ if in_use => AddError::LabelInUse(None),
            why => AddError::NotSaved(why),
        })
    }

    /// Puts a new value under `label`, in place of the credential `named`
    /// (`ENROL-change`), and returns the new credential. The kind stays, and
    /// the models too unless there are new ones. The expiry is the new
    /// value's: the old one says nothing about it.
    ///
    /// One rename puts it in place, so whoever asks for the credential gets
    /// the old one or the new one. An error says what is certain, as for
    /// [`add`](Self::add).
    pub fn replace(
        &self,
        label: &str,
        named: CredentialRef,
        new: Replacement,
        now: u64,
        by: AddedBy,
    ) -> Result<CredentialRef, ChangeError> {
        check_label(label).map_err(|_| ChangeError::Label)?;
        let _held = self.write_lock().map_err(ChangeError::NotChanged)?;
        let there = self.named(label, named, by)?;
        let at = std::time::UNIX_EPOCH + Duration::from_millis(now);
        // The check each launch makes, the kind's known prefixes included.
        crate::session::model_value(&there.kind, new.value.expose(), new.expiry_ms, at)
            .map_err(|_| ChangeError::Value)?;
        let e = Enrolment {
            kind: there.kind.clone(),
            models: new.models.unwrap_or_else(|| there.models.clone()),
            expiry_ms: new.expiry_ms,
            value: new.value,
        };
        let placed = Placed::new(now, by).map_err(ChangeError::NotChanged)?;
        let file = self
            .write_new(label, &e, &placed)
            .map_err(ChangeError::NotChanged)?;
        fs::rename(&file, self.path(label))
            .map_err(|err| ChangeError::NotChanged(self.unwritten("rename", &file, err)))?;
        self.flush().map_err(ChangeError::Unknown)?;
        Ok(placed.credential)
    }

    /// Removes the account under `label`, if it holds the credential `named`
    /// (`ENROL-change`), or if its file cannot be used and is in the state
    /// `named` (`ENROL-unreadable`). An error says what is certain, as for
    /// [`add`](Self::add).
    pub fn remove(
        &self,
        label: &str,
        named: impl Into<Named>,
        by: AddedBy,
    ) -> Result<(), ChangeError> {
        check_label(label).map_err(|_| ChangeError::Label)?;
        let _held = self.write_lock().map_err(ChangeError::NotChanged)?;
        match named.into() {
            Named::Credential(c) => self.named(label, c, by).map(drop)?,
            Named::Unreadable => self.unusable(label, true, by)?,
            Named::Unknown => self.unusable(label, false, by)?,
        }
        fs::remove_file(self.path(label))
            .map_err(|e| ChangeError::NotChanged(AccountError::Io("remove", e)))?;
        // Flushed, or a crash could bring it back.
        self.flush().map_err(ChangeError::Unknown)
    }

    /// The account under `label`, if it holds the credential `named` and may
    /// be changed `by` this way. For one who holds the lock, so that what is
    /// compared here is what is changed.
    fn named(&self, label: &str, named: CredentialRef, by: AddedBy) -> Result<Stored, ChangeError> {
        self.sweep().map_err(ChangeError::NotChanged)?;
        let there = match self.look(label).map_err(ChangeError::NotChanged)? {
            None => return Err(ChangeError::Missing),
            Some(Found::Unusable(why, _)) => return Err(ChangeError::Stale(Holds::Unusable(why))),
            Some(Found::Account(s)) => s,
        };
        if by == AddedBy::Client && !is_api_key(&there.kind) {
            return Err(ChangeError::Kind);
        }
        if there.credential != named {
            return Err(ChangeError::Stale(Holds::Credential(there.credential)));
        }
        Ok(there)
    }

    /// Whether the file under `label` cannot be used, is in the state
    /// `unreadable` (or else `unknown`), and may be removed `by` this way.
    /// For one who holds the lock, as [`named`](Self::named).
    fn unusable(&self, label: &str, unreadable: bool, by: AddedBy) -> Result<(), ChangeError> {
        self.sweep().map_err(ChangeError::NotChanged)?;
        let (why, kind) = match self.look(label) {
            Ok(None) => return Err(ChangeError::Missing),
            Ok(Some(Found::Account(s))) => {
                return Err(ChangeError::Stale(Holds::Credential(s.credential)));
            }
            Ok(Some(Found::Unusable(why, kind))) => (why, kind),
            // That it cannot be read is the state named here.
            Err(AccountError::Io(READ, _)) if !unreadable => (FileReason::ReadFailed, None),
            Err(e) => return Err(ChangeError::NotChanged(e)),
        };
        if why.is_unreadable() != unreadable {
            return Err(ChangeError::Stale(Holds::Unusable(why)));
        }
        // A kind this version does not know is not an API key's either.
        let known = |k| matches!(k, KindName::Known(k) if is_api_key(k));
        if by == AddedBy::Client && !(unreadable && kind.is_none_or(known)) {
            return Err(ChangeError::Kind);
        }
        Ok(())
    }

    /// Removes the unfinished files a crash left behind: each may hold a
    /// credential. The daemon calls it when it starts, and every write does
    /// it first.
    pub fn clean(&self) -> Result<(), AccountError> {
        let _held = self.write_lock()?;
        self.sweep()
    }

    /// [`clean`](Self::clean), for one who holds the lock.
    fn sweep(&self) -> Result<(), AccountError> {
        let mut removed = false;
        for entry in fs::read_dir(&self.dir).map_err(|e| AccountError::Io("list", e))? {
            let entry = entry.map_err(|e| AccountError::Io("list", e))?;
            let name = entry.file_name();
            // No label starts with a dot, so this is never an account.
            if name
                .to_str()
                .is_some_and(|n| n.starts_with('.') && n.ends_with(UNFINISHED))
            {
                fs::remove_file(entry.path())
                    .map_err(|e| AccountError::Io("remove an unfinished file", e))?;
                removed = true;
            }
        }
        if removed { self.flush() } else { Ok(()) }
    }

    /// Makes the store's directory, and holds the store's write lock until
    /// what it returns is dropped. The daemon and the command at the Mac
    /// both write here, so one never touches the other's unfinished file.
    /// It waits a bounded time: a connection waits for it. Readers need no
    /// lock, because a file is only ever put in place whole.
    fn write_lock(&self) -> Result<fs::File, AccountError> {
        let failed = |e| AccountError::Io("lock", e);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|e| AccountError::Io("directory", e))?;
        let f = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.dir.with_extension("lock"))
            .map_err(failed)?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(fs::TryLockError::WouldBlock) => {
                    return Err(failed(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "another command is writing the accounts",
                    )));
                }
                Err(fs::TryLockError::Error(e)) => return Err(failed(e)),
            }
        }
    }

    /// Writes an account to a new file beside its place, flushed, and
    /// returns its path. If it fails there is no such file.
    fn write_new(
        &self,
        label: &str,
        e: &Enrolment,
        placed: &Placed,
    ) -> Result<PathBuf, AccountError> {
        let stored = Stored {
            kind: e.kind.clone(),
            models: e.models.clone(),
            expiry_ms: e.expiry_ms,
            added: Some(placed.added),
            credential: placed.credential,
            value: e.value.clone(),
        };
        let new = self.dir.join(format!(".{label}{UNFINISHED}"));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)
            .map_err(|err| AccountError::Io("write", err))?;
        // Straight to the file, with no buffer of our own to clear.
        serde_json::to_writer_pretty(&mut f, &stored)
            .map_err(io::Error::from)
            .and_then(|()| f.sync_all())
            .map_err(|err| self.unwritten("write", &new, err))?;
        Ok(new)
    }

    /// The error of a step that failed before the file was in its place,
    /// once the unfinished file is gone.
    fn unwritten(&self, stage: &'static str, new: &Path, err: io::Error) -> AccountError {
        match fs::remove_file(new) {
            Ok(()) => AccountError::Io(stage, err),
            Err(e) if e.kind() == io::ErrorKind::NotFound => AccountError::Io(stage, err),
            // The next write or start tries again.
            Err(e) => AccountError::Leftover(stage, err, e),
        }
    }

    /// Makes what was put in or taken from the directory durable.
    fn flush(&self) -> Result<(), AccountError> {
        #[cfg(test)]
        if tests::FLUSH_FAILS.get() {
            return Err(AccountError::Io(
                "flush the directory",
                io::ErrorKind::Other.into(),
            ));
        }
        fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| AccountError::Io("flush the directory", e))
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

    /// What is in the file under `label` and its permissions, both of one
    /// file even if another is put in its place meanwhile. None: there is no
    /// file. Any error is the system's, at the stage [`READ`].
    fn contents(&self, label: &str) -> Result<Option<Contents>, AccountError> {
        check_label(label)?;
        let failed = |e| AccountError::Io(READ, e);
        let mut f = match fs::File::open(self.path(label)) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(failed(e)),
        };
        let mut bytes = Zeroizing::new(Vec::new());
        f.read_to_end(&mut bytes).map_err(failed)?;
        let mode = f.metadata().map_err(failed)?.permissions().mode();
        Ok(Some(Contents { bytes, mode }))
    }

    /// What is under `label`, if anything (`ENROL-unreadable`): the first of
    /// the four cases that fits, in the rule's order. The first, a file that
    /// could not be read just now, is an error at the stage [`READ`].
    fn look(&self, label: &str) -> Result<Option<Found>, AccountError> {
        let Some(Contents { bytes, mode }) = self.contents(label)? else {
            return Ok(None);
        };
        let read = if mode & 0o077 != 0 {
            Err(FileReason::Exposed)
        } else {
            Stored::read(&bytes)
        };
        Ok(Some(match read {
            Ok(s) => Found::Account(s),
            Err(why) => Found::Unusable(why, kind_in(&bytes)),
        }))
    }

    /// `account.status {label}` at `now`: never the value. A file that
    /// cannot be used is an answer; one that could not be read just now is an
    /// error.
    pub fn status(&self, label: &str, now: u64) -> Result<Account, AccountError> {
        Ok(match self.look(label)? {
            None => Account::not_enrolled(),
            Some(Found::Unusable(why, kind)) => Account::unusable(
                why,
                match kind {
                    Some(KindName::Known(k)) => Some(k),
                    Some(KindName::Unknown) | None => None,
                },
            ),
            Some(Found::Account(s)) => Account {
                state: if s.expiry_ms.is_some_and(|e| e <= now) {
                    AccountState::Expired
                } else {
                    AccountState::Usable
                },
                kind: s.kind,
                expiry: s.expiry_ms,
                models: s.models,
                added: s.added,
                credential: s.credential,
            },
        })
    }

    /// What to compare to see that a label's file changed (R6): an enrolment
    /// or removal at the Mac, or a file opened to others or closed again. One
    /// that cannot be read hides no other.
    pub fn fingerprints(&self) -> Result<BTreeMap<String, Fingerprint>, AccountError> {
        let mut out = BTreeMap::new();
        for label in self.labels()? {
            let print = match self.contents(&label) {
                Ok(Some(f)) => Fingerprint(Some((f.mode, sha256(&f.bytes)))),
                // Removed between the listing and the read.
                Ok(None) => continue,
                // Whoever then asks for the label's status is told why.
                Err(_) => Fingerprint(None),
            };
            out.insert(label, print);
        }
        Ok(out)
    }
}

/// A label's file as the daemon's watch compares it: its permissions and the
/// digest of what is in it, or none if the system did not let it be read.
/// The digest covers the value, so it is kept in memory only and never shown.
#[derive(PartialEq, Eq)]
pub struct Fingerprint(Option<(u32, [u8; 32])>);

impl std::fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fingerprint").finish_non_exhaustive()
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
    fn labels(&mut self) -> Result<BTreeSet<String>, StatusError> {
        self.store.labels().map_err(|e| StatusError(e.to_string()))
    }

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
        let stored = match self.store.look(&request.label) {
            Ok(Some(Found::Account(s))) => s,
            Ok(Some(Found::Unusable(why, _))) => {
                return Err(IssueError::Unavailable(format!(
                    "the file under {:?} cannot be used: {}",
                    request.label,
                    why.as_str()
                )));
            }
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
            credential: stored.credential,
            value: Secret::new(stored.value.expose()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_kernel::ids::{InstanceNo, SessionId};
    use std::sync::Arc;

    const VALUE: &str = "sk-ant-api03-custodian-test-value";

    thread_local! {
        /// The directory's flush fails on this test's thread: no permission
        /// makes it fail and lets the writes before it succeed.
        pub(super) static FLUSH_FAILS: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }

    fn enrolment(kind: &str, expiry_ms: Option<u64>) -> Enrolment {
        Enrolment {
            kind: kind.into(),
            models: BTreeSet::from(["m".to_owned()]),
            expiry_ms,
            value: KeyValue::new(VALUE),
        }
    }

    fn replacement(value: &str) -> Replacement {
        Replacement {
            models: None,
            expiry_ms: None,
            value: KeyValue::new(value),
        }
    }

    fn request(label: &str, profile: CredentialProfile) -> IssueRequest {
        IssueRequest {
            label: label.into(),
            profile,
            session: SessionId(1),
            instance: InstanceNo(1),
            scope: None,
        }
    }

    fn custodian(dir: &Path, now: u64) -> FileCustodian {
        FileCustodian::new(dir, Arc::new(move || now))
    }

    /// Another writer put an account under the label after the first look.
    /// The label is in use, and an unfinished file that stays behind is not
    /// passed over in silence: it may hold the credential.
    #[test]
    fn a_label_taken_at_the_last_moment_is_in_use_and_a_leftover_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let key = enrolment("anthropic-api-key", None);
        store.add("phone", &key, 7).unwrap();
        let before = fs::read(store.path("phone")).unwrap();
        let new = store.dir.join(format!(".phone{UNFINISHED}"));

        fs::write(&new, "").unwrap();
        let e = store.place(&new, "phone").unwrap_err();
        assert!(matches!(e, AddError::LabelInUse(None)), "{e:?}");
        assert!(!new.exists());

        // A directory, which removing a file does not remove.
        fs::create_dir(&new).unwrap();
        let e = store.place(&new, "phone").unwrap_err();
        let AddError::LabelInUse(Some(why)) = e else {
            panic!("{e:?}");
        };
        let why = why.to_string();
        assert!(why.contains("could not be removed"), "{why}");
        assert!(!why.contains("phone"), "{why}");
        assert_eq!(fs::read(store.path("phone")).unwrap(), before);
    }

    #[test]
    fn enrol_status_issue_remove() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        assert_eq!(c.status("work").unwrap(), Account::not_enrolled());
        assert!(store.labels().unwrap().is_empty());

        store
            .enrol("work", &enrolment("anthropic-api-key", None), 7)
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

        assert_eq!(block.credential, a.credential);
        store.remove("work", a.credential, AddedBy::Mac).unwrap();
        assert_eq!(c.status("work").unwrap(), Account::not_enrolled());
        assert!(matches!(
            store.remove("work", a.credential, AddedBy::Mac),
            Err(ChangeError::Missing)
        ));
    }

    #[test]
    fn issue_refuses_what_it_cannot_serve() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        store
            .enrol("old", &enrolment("anthropic-oauth", Some(5)), 1)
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

    /// Every form of a file that cannot be used, what it is found to be, and
    /// whether its kind can be read.
    fn unusable_files(kind: &str) -> Vec<(&'static str, Vec<u8>, u32, FileReason, bool)> {
        use FileReason::{Damaged, Exposed, Newer};
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        store.enrol("x", &enrolment(kind, None), 7).unwrap();
        let whole = fs::read(store.path("x")).unwrap();
        let with = |at: &str, v: serde_json::Value| {
            let mut all: serde_json::Value = serde_json::from_slice(&whole).unwrap();
            let (parent, name) = at.rsplit_once('/').unwrap();
            let parent = all.pointer_mut(parent).unwrap().as_object_mut().unwrap();
            if v.is_null() {
                parent.remove(name).unwrap();
            } else {
                parent.insert(name.into(), v);
            }
            all.to_string().into_bytes()
        };
        let text = String::from_utf8(whole.clone()).unwrap();
        let cut = text.find("\"credential\"").unwrap();
        let mut garbled = whole.clone();
        garbled[0] = b'#';
        let list = format!("[\"{kind}\",[],null,null,\"none\",\"{VALUE}\"]");
        vec![
            ("empty", vec![], 0o600, Damaged, false),
            (
                "cut off after its kind",
                whole[..cut].to_vec(),
                0o600,
                Damaged,
                false,
            ),
            ("garbled", garbled, 0o600, Damaged, false),
            ("not text", vec![0xff, 0xfe, 0, 1], 0o600, Damaged, false),
            (
                "two objects",
                [&whole[..], &whole].concat(),
                0o600,
                Damaged,
                false,
            ),
            ("a list", list.into_bytes(), 0o600, Damaged, false),
            ("no value", with("/value", ().into()), 0o600, Damaged, true),
            (
                "an empty value",
                with("/value", "".into()),
                0o600,
                Damaged,
                true,
            ),
            (
                "a kind that is no name",
                with("/kind", 7.into()),
                0o600,
                Damaged,
                false,
            ),
            ("open to others", whole.clone(), 0o640, Exposed, true),
            ("writable by others", whole.clone(), 0o602, Exposed, true),
            (
                "cut off, open",
                whole[..cut].to_vec(),
                0o644,
                Exposed,
                false,
            ),
            (
                "newer, open",
                with("/later", VALUE.into()),
                0o644,
                Exposed,
                true,
            ),
            (
                "a new field",
                with("/later", VALUE.into()),
                0o600,
                Newer,
                true,
            ),
            (
                "a new kind",
                with("/kind", VALUE.into()),
                0o600,
                Newer,
                false,
            ),
            (
                "a new way",
                with("/added/by", VALUE.into()),
                0o600,
                Newer,
                true,
            ),
            (
                "a new field of a way",
                with("/added/of", VALUE.into()),
                0o600,
                Newer,
                true,
            ),
        ]
    }

    /// Puts `bytes` under `label` as no command does.
    fn put_file(store: &AccountStore, label: &str, bytes: &[u8], mode: u32) {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&store.dir)
            .unwrap();
        let mode_of = |m| fs::set_permissions(store.path(label), fs::Permissions::from_mode(m));
        if store.path(label).exists() {
            mode_of(0o600).unwrap();
        }
        fs::write(store.path(label), bytes).unwrap();
        mode_of(mode).unwrap();
    }

    /// `ENROL-unreadable`: which case a file is, what is told of it, and what
    /// each change of it is answered. Nothing tells what is in it but a kind
    /// this version knows.
    #[test]
    fn a_file_that_cannot_be_used_is_one_of_the_four_cases() {
        for kind in MODEL_KINDS {
            for (what, bytes, mode, reason, has_kind) in unusable_files(kind) {
                let dir = tempfile::tempdir().unwrap();
                let store = AccountStore::new(dir.path());
                put_file(&store, "work", &bytes, mode);
                let mut c = custodian(dir.path(), 10);
                let mut said = String::new();

                let a = c.status("work").unwrap();
                let shown = has_kind.then_some(kind);
                assert_eq!(a, Account::unusable(reason, shown), "{what}");
                let e = c
                    .issue(&request("work", CredentialProfile::Model))
                    .unwrap_err();
                assert!(matches!(e, IssueError::Unavailable(_)), "{what}: {e:?}");
                said += &format!("{a:?} {e:?}");

                // Neither an ID nor `none` names it, for either change.
                let unusable = Holds::Unusable(reason);
                for by in [AddedBy::Client, AddedBy::Mac] {
                    for id in [CredentialRef::None, CredentialRef::Id(1)] {
                        for r in [
                            store
                                .replace("work", id, replacement(VALUE), 9, by)
                                .map(drop),
                            store.remove("work", id, by),
                        ] {
                            assert!(
                                matches!(&r, Err(ChangeError::Stale(h)) if *h == unusable),
                                "{what}: {r:?}"
                            );
                            said += &format!("{r:?} {}", r.as_ref().unwrap_err());
                        }
                    }
                    // Nor does the word for the other state.
                    let other = if reason.is_unreadable() {
                        Named::Unknown
                    } else {
                        Named::Unreadable
                    };
                    let r = store.remove("work", other, by);
                    assert!(matches!(r, Err(ChangeError::Stale(_))), "{what}: {r:?}");
                }
                let e = store.enrol("work", &enrolment(kind, None), 9).unwrap_err();
                assert!(matches!(&e, AccountError::InUse(_, h) if *h == unusable));
                said += &format!("{e} {e:?}");
                assert_eq!(fs::read(store.path("work")).unwrap(), bytes, "{what}");

                let removed = store.remove("work", Named::Unreadable, AddedBy::Client);
                let may = !has_kind || is_api_key(kind);
                match removed {
                    Ok(()) => assert!(reason.is_unreadable() && may, "{what}"),
                    Err(ChangeError::Kind) => assert!(reason.is_unreadable() && !may, "{what}"),
                    Err(ChangeError::Stale(_)) => assert_eq!(reason, FileReason::Newer, "{what}"),
                    Err(e) => panic!("{what}: {e:?}"),
                }
                assert_eq!(store.path("work").exists(), removed.is_err(), "{what}");
                assert!(!said.contains(VALUE), "{what}: {said}");

                // At the Mac, every kind.
                put_file(&store, "work", &bytes, mode);
                let word = if reason.is_unreadable() {
                    Named::Unreadable
                } else {
                    Named::Unknown
                };
                store.remove("work", word, AddedBy::Mac).unwrap();
                let gone = store.remove("work", word, AddedBy::Mac);
                assert!(matches!(gone, Err(ChangeError::Missing)), "{gone:?}");
            }
        }
    }

    /// A kind this version does not know is not an API key's: a device does
    /// not remove it, and nothing says what it is.
    #[test]
    fn an_exposed_file_of_an_unknown_kind_is_left_to_the_mac() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let bytes = format!("{{\"kind\":\"{VALUE}\"}}");
        put_file(&store, "work", bytes.as_bytes(), 0o644);
        let a = store.status("work", 9).unwrap();
        assert_eq!(a, Account::unusable(FileReason::Exposed, None));
        let r = store.remove("work", Named::Unreadable, AddedBy::Client);
        assert!(matches!(r, Err(ChangeError::Kind)), "{r:?}");
        store
            .remove("work", Named::Unreadable, AddedBy::Mac)
            .unwrap();
    }

    /// A file the system does not let be read is an error and no answer, and
    /// only the Mac's word removes it.
    #[test]
    fn a_file_that_cannot_be_read_just_now_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let id = store
            .enrol("work", &enrolment("anthropic-api-key", None), 7)
            .unwrap();
        let whole = fs::read(store.path("work")).unwrap();
        put_file(&store, "work", &whole, 0o000);
        let mut c = custodian(dir.path(), 10);
        let said = c.status("work").unwrap_err();
        assert!(!said.0.contains(VALUE), "{said:?}");
        let issued = c.issue(&request("work", CredentialProfile::Model));
        assert!(matches!(issued, Err(IssueError::Unavailable(_))));
        for by in [AddedBy::Client, AddedBy::Mac] {
            for named in [id.into(), CredentialRef::None.into(), Named::Unreadable] {
                let r = store.remove("work", named, by);
                assert!(matches!(r, Err(ChangeError::NotChanged(_))), "{r:?}");
            }
            let r = store.replace("work", id, replacement(VALUE), 9, by);
            assert!(matches!(r, Err(ChangeError::NotChanged(_))), "{r:?}");
        }
        let r = store.remove("work", Named::Unknown, AddedBy::Client);
        assert!(r.is_err(), "no device names this state");

        // It passed by itself, and is as it was. Then no word removes it.
        put_file(&store, "work", &whole, 0o600);
        assert_eq!(c.status("work").unwrap().credential, id);
        for word in [Named::Unreadable, Named::Unknown] {
            for by in [AddedBy::Client, AddedBy::Mac] {
                let r = store.remove("work", word, by);
                let held = Holds::Credential(id);
                assert!(matches!(r, Err(ChangeError::Stale(h)) if h == held));
            }
        }
        put_file(&store, "work", &whole, 0o000);
        store.remove("work", Named::Unknown, AddedBy::Mac).unwrap();
        assert!(store.labels().unwrap().is_empty());
    }

    /// The list of fields, kinds and ways that tells a newer file from a
    /// damaged one is that of the files this version writes.
    #[test]
    fn what_this_version_writes_is_never_newer() {
        for by in [AddedBy::Mac, AddedBy::Client] {
            for kind in MODEL_KINDS {
                let stored = Stored {
                    kind: kind.into(),
                    models: BTreeSet::from(["m".into()]),
                    expiry_ms: Some(1),
                    added: Some(Added { at: 1, by }),
                    credential: CredentialRef::Id(1),
                    value: KeyValue::new(VALUE),
                };
                let bytes = serde_json::to_vec(&stored).unwrap();
                assert!(Stored::read(&bytes).is_ok());
            }
        }
    }

    /// The daemon's watch sees a file opened to others and closed again, and
    /// one that cannot be read hides no other.
    #[test]
    fn a_fingerprint_covers_the_permissions_and_each_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let key = enrolment("anthropic-api-key", None);
        store.enrol("a", &key, 7).unwrap();
        store.enrol("b", &key, 7).unwrap();
        let whole = fs::read(store.path("a")).unwrap();
        let closed = store.fingerprints().unwrap();
        for mode in [0o644, 0o000] {
            put_file(&store, "a", &whole, mode);
            let now = store.fingerprints().unwrap();
            assert!(now.get("a") != closed.get("a"), "{mode:o}");
            assert!(now.get("b") == closed.get("b"), "{mode:o}");
            fs::set_permissions(store.path("a"), fs::Permissions::from_mode(0o600)).unwrap();
            assert!(store.fingerprints().unwrap() == closed, "{mode:o}");
        }
    }

    #[test]
    fn enrolment_checks_its_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        for bad in ["", ".hidden", "a/b", "../x", &"x".repeat(65)] {
            assert!(
                matches!(
                    store.enrol(bad, &enrolment("anthropic-api-key", None), 7),
                    Err(AccountError::Label(_))
                ),
                "{bad:?}"
            );
        }
        assert!(matches!(
            store.enrol("k", &enrolment("anthropic-api", None), 7),
            Err(AccountError::Kind(_))
        ));
        let mut blank = enrolment("anthropic-api-key", None);
        blank.value = KeyValue::new("");
        assert!(matches!(
            store.enrol("k", &blank, 7),
            Err(AccountError::Value(_))
        ));
        let mut spaced = enrolment("anthropic-api-key", None);
        spaced.value = KeyValue::new("has space");
        assert!(matches!(
            store.enrol("k", &spaced, 7),
            Err(AccountError::Value(_))
        ));
    }

    #[test]
    fn fingerprints_change_with_each_enrolment() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        assert!(store.fingerprints().unwrap().is_empty());
        let id = store
            .enrol("a", &enrolment("anthropic-api-key", None), 7)
            .unwrap();
        let one = store.fingerprints().unwrap();
        // The same value again is a change too.
        let id = store
            .replace("a", id, replacement(VALUE), 7, AddedBy::Mac)
            .unwrap();
        let two = store.fingerprints().unwrap();
        assert!(one.get("a") != two.get("a"));
        store.remove("a", id, AddedBy::Mac).unwrap();
        assert!(store.fingerprints().unwrap().is_empty());
    }

    /// The names in the store's directory.
    fn files(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir.join(DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn an_added_key_is_marked_and_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        let key = enrolment("anthropic-api-key", None);
        store.add("phone", &key, 7).unwrap();
        let a = c.status("phone").unwrap();
        assert_eq!(a.state, AccountState::Usable);
        let by = |at, by| Some(Added { at, by });
        assert_eq!(a.added, by(7, AddedBy::Client));
        let mode = fs::metadata(dir.path().join(DIR).join("phone.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        // A second key under the label, and one under a label whose file
        // cannot even be read: refused, and both are as they were.
        let mut second = enrolment("anthropic-api-key", None);
        second.value = KeyValue::new("sk-ant-api03-another-test-value");
        assert!(matches!(
            store.add("phone", &second, 8),
            Err(AddError::LabelInUse(None))
        ));
        fs::write(dir.path().join(DIR).join("broken.json"), "{").unwrap();
        assert!(matches!(
            store.add("broken", &key, 8),
            Err(AddError::LabelInUse(None))
        ));
        let block = c
            .issue(&request("phone", CredentialProfile::Model))
            .unwrap();
        assert_eq!(block.value.expose(), VALUE);
        assert_eq!(c.status("phone").unwrap().added, by(7, AddedBy::Client));

        // Nor does the command at the Mac, which says what is there.
        let mode = fs::Permissions::from_mode(0o600);
        fs::set_permissions(store.path("broken"), mode).unwrap();
        for (name, there) in [
            ("phone", Holds::Credential(a.credential)),
            ("broken", Holds::Unusable(FileReason::Damaged)),
        ] {
            match store.enrol(name, &second, 9) {
                Err(AccountError::InUse(label, by)) => assert_eq!((&*label, by), (name, there)),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(c.status("phone").unwrap(), a);
        assert_eq!(
            files(dir.path()),
            BTreeSet::from(["broken.json".to_owned(), "phone.json".to_owned()])
        );
    }

    /// `ENROL-change`: each credential has its own identifier, and a change
    /// that names another than the one there changes nothing. So one that is
    /// late or repeated cannot undo a later change, even after a removal and
    /// a new key under the label.
    #[test]
    fn a_change_names_the_credential_that_is_there_or_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        let key = enrolment("anthropic-api-key", None);
        let value = |n: u8| format!("sk-ant-api03-custodian-test-value-{n}");
        let put = |named, n: u8, by| store.replace("work", named, replacement(&value(n)), 8, by);
        let file = || fs::read(store.path("work")).unwrap();
        let stale = |r: Result<(), ChangeError>, there| match r {
            Err(ChangeError::Stale(now)) => assert_eq!(now, Holds::Credential(there)),
            other => panic!("{other:?}"),
        };

        let first = store.enrol("work", &key, 7).unwrap();
        let second = put(first, 2, AddedBy::Client).unwrap();
        let third = put(second, 3, AddedBy::Mac).unwrap();
        let held = file();
        // A repeat, a late one, a guess, and one for a file with no
        // identifier; from a device and at the Mac.
        for by in [AddedBy::Client, AddedBy::Mac] {
            for named in [first, second, CredentialRef::Id(1), CredentialRef::None] {
                stale(put(named, 9, by).map(drop), third);
                stale(store.remove("work", named, by), third);
            }
        }
        assert_eq!(file(), held);
        let block = c.issue(&request("work", CredentialProfile::Model)).unwrap();
        assert_eq!(
            (block.credential, block.value.expose()),
            (third, &*value(3))
        );

        store.remove("work", third, AddedBy::Client).unwrap();
        for r in [
            put(third, 9, AddedBy::Client).map(drop),
            store.remove("work", third, AddedBy::Client),
        ] {
            assert!(matches!(r, Err(ChangeError::Missing)), "{r:?}");
        }
        let fourth = store.add("work", &key, 9).unwrap();
        stale(put(third, 9, AddedBy::Client).map(drop), fourth);
        stale(store.remove("work", third, AddedBy::Client), fourth);

        let all = BTreeSet::from([first, second, third, fourth]);
        assert_eq!(all.len(), 4, "no identifier is used twice");
        assert!(!all.contains(&CredentialRef::None));
        assert_eq!(files(dir.path()), BTreeSet::from(["work.json".to_owned()]));
    }

    /// A write that is done, but may not outlast a crash, is never reported
    /// as one that changed nothing.
    #[test]
    fn a_change_that_is_not_flushed_is_unknown_and_not_failed() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);

        FLUSH_FAILS.set(true);
        let e = enrolment("anthropic-api-key", None);
        assert!(matches!(
            store.add("work", &e, 1),
            Err(AddError::Unknown(_))
        ));
        let first = c.status("work").unwrap();
        assert_eq!(first.state, AccountState::Usable);
        assert!(matches!(
            store.replace(
                "work",
                first.credential,
                replacement(VALUE),
                2,
                AddedBy::Client
            ),
            Err(ChangeError::Unknown(_))
        ));
        let second = c.status("work").unwrap();
        assert_ne!(second.credential, first.credential);
        assert!(matches!(
            store.remove("work", second.credential, AddedBy::Client),
            Err(ChangeError::Unknown(_))
        ));
        put_file(&store, "work", b"", 0o600);
        assert!(matches!(
            store.remove("work", Named::Unreadable, AddedBy::Client),
            Err(ChangeError::Unknown(_))
        ));
        FLUSH_FAILS.set(false);
        assert_eq!(c.status("work").unwrap().state, AccountState::NotEnrolled);
    }

    /// A replacement keeps the kind, and the models unless there are new
    /// ones. The old expiry was the old value's.
    #[test]
    fn a_replacement_keeps_what_it_does_not_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        let id = store
            .enrol("work", &enrolment("anthropic-api-key", Some(9)), 7)
            .unwrap();
        assert_eq!(c.status("work").unwrap().state, AccountState::Expired);

        let id = store
            .replace("work", id, replacement(VALUE), 8, AddedBy::Client)
            .unwrap();
        let mut want = Account {
            models: BTreeSet::from(["m".to_owned()]),
            added: Some(Added {
                at: 8,
                by: AddedBy::Client,
            }),
            credential: id,
            ..Account::usable("anthropic-api-key")
        };
        assert_eq!(c.status("work").unwrap(), want);

        let new = Replacement {
            models: Some(BTreeSet::from(["n".to_owned()])),
            // Later than the minute before an expiry in which it is refused.
            expiry_ms: Some(70_000),
            value: KeyValue::new(VALUE),
        };
        want.credential = store.replace("work", id, new, 9, AddedBy::Mac).unwrap();
        want.models = BTreeSet::from(["n".to_owned()]);
        want.expiry = Some(70_000);
        want.added = Some(Added {
            at: 9,
            by: AddedBy::Mac,
        });
        assert_eq!(c.status("work").unwrap(), want);

        // Another kind's key is not one for this account.
        let before = fs::read(store.path("work")).unwrap();
        for value in ["sk-ant-oat01-a-subscription-token", "short"] {
            let r = store.replace("work", want.credential, replacement(value), 9, AddedBy::Mac);
            assert!(matches!(r, Err(ChangeError::Value)), "{r:?}");
        }
        assert_eq!(fs::read(store.path("work")).unwrap(), before);
    }

    /// From a device only the API keys can be changed; at the Mac every
    /// kind, by the same rule.
    #[test]
    fn a_subscription_is_changed_at_the_mac_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut e = enrolment("anthropic-oauth", None);
        e.value = KeyValue::new("sk-ant-oat01-a-subscription-token");
        let id = store.enrol("sub", &e, 7).unwrap();
        let new = || replacement("sk-ant-oat01-another-subscription-token");
        assert!(matches!(
            store.replace("sub", id, new(), 8, AddedBy::Client),
            Err(ChangeError::Kind)
        ));
        assert!(matches!(
            store.remove("sub", id, AddedBy::Client),
            Err(ChangeError::Kind)
        ));
        let id = store.replace("sub", id, new(), 8, AddedBy::Mac).unwrap();
        store.remove("sub", id, AddedBy::Mac).unwrap();
        assert!(store.labels().unwrap().is_empty());
    }

    /// An account saved before revision 26 has no identifier and is named
    /// by `none`, until it is replaced.
    #[test]
    fn an_older_account_is_named_by_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        store
            .enrol("work", &enrolment("anthropic-api-key", None), 7)
            .unwrap();
        let path = store.path("work");
        let mut old: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("credential").unwrap();
        fs::write(&path, old.to_string()).unwrap();
        assert_eq!(c.status("work").unwrap().credential, CredentialRef::None);
        let block = c.issue(&request("work", CredentialProfile::Model)).unwrap();
        assert_eq!(block.credential, CredentialRef::None);
        let id = store
            .replace(
                "work",
                CredentialRef::None,
                replacement(VALUE),
                8,
                AddedBy::Client,
            )
            .unwrap();
        assert_ne!(id, CredentialRef::None);
        assert!(matches!(
            store.remove("work", CredentialRef::None, AddedBy::Client),
            Err(ChangeError::Stale(_))
        ));
    }

    /// Many writers name the same credential at once, from devices and at
    /// the Mac: one wins, and the others are stale.
    #[test]
    fn of_changes_at_once_one_wins() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let id = store
            .enrol("work", &enrolment("anthropic-api-key", None), 7)
            .unwrap();
        let start = std::sync::Barrier::new(8);
        let results: Vec<Result<Option<CredentialRef>, ChangeError>> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|n| {
                    let (store, start) = (&store, &start);
                    s.spawn(move || {
                        let by = if n % 2 == 0 {
                            AddedBy::Client
                        } else {
                            AddedBy::Mac
                        };
                        start.wait();
                        if n < 6 {
                            store
                                .replace("work", id, replacement(VALUE), 8, by)
                                .map(Some)
                        } else {
                            store.remove("work", id, by).map(|()| None)
                        }
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let (won, lost): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
        assert_eq!(won.len(), 1, "{won:?}");
        let now = store.status("work", 9).unwrap();
        match won[0].as_ref().unwrap() {
            Some(id) => {
                assert_eq!(now.credential, *id);
                assert!(
                    lost.iter().all(|r| matches!(r, Err(ChangeError::Stale(_)))),
                    "{lost:?}"
                );
            }
            None => {
                assert_eq!(now.state, AccountState::NotEnrolled);
                assert!(
                    lost.iter().all(|r| matches!(r, Err(ChangeError::Missing))),
                    "{lost:?}"
                );
            }
        }
    }

    /// A crash before the rename leaves the old credential, and the new one's
    /// unfinished file goes at the next start.
    #[test]
    fn a_crash_before_the_rename_leaves_the_old_credential() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let mut c = custodian(dir.path(), 10);
        let id = store
            .enrol("work", &enrolment("anthropic-api-key", None), 7)
            .unwrap();
        let mut e = enrolment("anthropic-api-key", None);
        e.value = KeyValue::new("sk-ant-api03-never-in-place");
        store
            .write_new("work", &e, &Placed::new(8, AddedBy::Client).unwrap())
            .unwrap();
        let block = c.issue(&request("work", CredentialProfile::Model)).unwrap();
        assert_eq!((block.credential, block.value.expose()), (id, VALUE));
        store.clean().unwrap();
        assert_eq!(files(dir.path()), BTreeSet::from(["work.json".to_owned()]));
    }

    /// The rename decides, not the look before it: another writer that does
    /// not take the lock cannot be written over.
    #[test]
    fn the_rename_into_place_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let (new, path) = (dir.path().join("new"), dir.path().join("there"));
        fs::write(&new, "second").unwrap();
        fs::write(&path, "first").unwrap();
        let e = rename_new(&new, &path).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"first");
        fs::remove_file(&path).unwrap();
        rename_new(&new, &path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert!(!new.exists());
    }

    #[test]
    fn what_no_launch_would_take_is_not_added() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        let with = |kind: &str, value: &str| Enrolment {
            kind: kind.into(),
            models: BTreeSet::new(),
            expiry_ms: None,
            value: KeyValue::new(value),
        };
        for (kind, value) in [
            // A subscription's token, and another provider's key.
            ("anthropic-api-key", "sk-ant-oat01-a-subscription-token"),
            ("openai-api-key", "sk-ant-api03-custodian-test-value"),
            ("openai-api-key", "short"),
        ] {
            assert!(
                matches!(store.add("k", &with(kind, value), 7), Err(AddError::Value)),
                "{kind} {value}"
            );
        }
        assert!(matches!(
            store.add(".k", &with("openai-api-key", VALUE), 7),
            Err(AddError::Label)
        ));
        assert!(matches!(
            store.add("k", &with("github-app-token", VALUE), 7),
            Err(AddError::Kind)
        ));
        assert!(store.labels().unwrap().is_empty());
    }

    #[test]
    fn an_unfinished_file_is_removed_at_the_start_and_by_the_next_write() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        store
            .enrol("work", &enrolment("anthropic-api-key", None), 7)
            .unwrap();
        let left = dir.path().join(DIR).join(".other.json.new");
        let work = BTreeSet::from(["work.json".to_owned()]);

        fs::write(&left, VALUE).unwrap();
        store.clean().unwrap();
        assert_eq!(files(dir.path()), work);

        fs::write(&left, VALUE).unwrap();
        store
            .add("phone", &enrolment("anthropic-api-key", None), 8)
            .unwrap();
        assert!(!left.exists());
    }

    /// A write that fails before the account is in its place says that
    /// nothing was saved, and there is nothing.
    #[test]
    fn a_failed_write_saves_nothing_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        // Where the store's directory should be, there is a file.
        fs::write(dir.path().join(DIR), "").unwrap();
        let e = store
            .add("phone", &enrolment("anthropic-api-key", None), 7)
            .unwrap_err();
        assert!(matches!(e, AddError::NotSaved(_)), "{e:?}");
        assert!(!format!("{e:?}").contains(VALUE));
        fs::remove_file(dir.path().join(DIR)).unwrap();
        assert!(store.labels().unwrap().is_empty());
    }

    #[test]
    fn an_account_from_before_says_neither_when_nor_how() {
        let dir = tempfile::tempdir().unwrap();
        let store = AccountStore::new(dir.path());
        store.clean().unwrap();
        let path = dir.path().join(DIR).join("old.json");
        fs::write(
            &path,
            format!(r#"{{"kind": "anthropic-api-key", "models": [], "value": "{VALUE}"}}"#),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let a = store.status("old", 9).unwrap();
        assert_eq!(a.state, AccountState::Usable);
        assert_eq!(a.added, None);
    }
}
