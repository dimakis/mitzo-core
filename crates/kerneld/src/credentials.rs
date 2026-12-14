//! Callers' credentials (kernel design note, section 3.6, "Callers'
//! credentials").
//!
//! - One credential for each configured caller and role: `owner`,
//!   `service:<name>` or `provider:<name>`. Rotation is adding the new
//!   credential, then removing the old one, so for a while a caller may
//!   hold two.
//! - Made by the owner at the machine, never over the wire: only the local
//!   `mitzo-kerneld credential` command writes this store. The transport
//!   can only check a credential.
//! - The store keeps a SHA-256 digest of each secret, never the secret. The
//!   secret is shown once, when it is made.
//! - A removal applies to the next connection; the daemon also closes every
//!   connection that authenticated with a removed credential.
//!
//! What this does not protect against, as the note says: an unsandboxed
//! process of the same user can read this file as it can read anything of
//! the owner's.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use mitzo_client_transport::CredentialKey;
use mitzo_client_transport::wire::CallerName;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

/// The store's file name in the data directory.
pub const FILE: &str = "callers.json";

/// One credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Its number, used to name it for removal. Never reused.
    pub id: u64,
    /// The caller and role it proves.
    pub caller: String,
    /// SHA-256 of the secret, in lower-case hex.
    pub digest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// The next credential number.
    next: u64,
    entries: Vec<Entry>,
}

/// Why the store could not be used.
#[derive(Debug)]
pub enum StoreError {
    /// Reading or writing the file failed.
    Io(io::Error),
    /// The file is not a store.
    Corrupt(String),
    /// The caller is not `owner`, `service:<name>` or `provider:<name>`.
    Caller(String),
    /// No credential with that number.
    NoSuchCredential(u64),
    /// The system's random source failed.
    Random,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "credential store: {e}"),
            Self::Corrupt(why) => write!(f, "credential store is corrupt: {why}"),
            Self::Caller(why) => write!(f, "not a caller: {why}"),
            Self::NoSuchCredential(id) => write!(f, "no credential {id}"),
            Self::Random => f.write_str("the system random source failed"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The credential store in a data directory.
#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn secret_digest(secret: &str) -> String {
    hex(digest(&SHA256, secret.as_bytes()).as_ref())
}

impl Store {
    /// The store in `data_dir`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(FILE),
        }
    }

    /// Holds the store's write lock until dropped. Every change (load,
    /// modify, save) runs under it, so two `credential` commands at once
    /// neither hand out one number twice nor write over each other's file.
    /// Readers need no lock: the file is replaced by a rename.
    fn write_lock(&self) -> Result<fs::File, StoreError> {
        let f = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.path.with_extension("lock"))?;
        f.lock()?;
        Ok(f)
    }

    fn load(&self) -> Result<File, StoreError> {
        match fs::read(&self.path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| StoreError::Corrupt(e.to_string()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(File::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes the whole store atomically: a new file readable by the owner
    /// alone, flushed, then renamed over the old one.
    fn save(&self, file: &File) -> Result<(), StoreError> {
        let tmp = self.path.with_extension("json.new");
        let bytes =
            serde_json::to_vec_pretty(file).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        match fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &self.path)?;
        if let Some(dir) = self.path.parent() {
            fs::File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    /// Makes a credential for `caller` and returns its number and its
    /// secret. The secret is not kept: show it to the owner once.
    pub fn add(&self, caller: &str) -> Result<(u64, String), StoreError> {
        let parsed: CallerName = caller.parse().map_err(StoreError::Caller)?;
        let mut raw = [0u8; 32];
        SystemRandom::new()
            .fill(&mut raw)
            .map_err(|_| StoreError::Random)?;
        let secret = hex(&raw);
        let _locked = self.write_lock()?;
        let mut file = self.load()?;
        file.next += 1;
        let id = file.next;
        file.entries.push(Entry {
            id,
            caller: parsed.to_string(),
            digest: secret_digest(&secret),
        });
        self.save(&file)?;
        Ok((id, secret))
    }

    /// Removes credential `id`.
    pub fn remove(&self, id: u64) -> Result<Entry, StoreError> {
        let _locked = self.write_lock()?;
        let mut file = self.load()?;
        let at = file
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(StoreError::NoSuchCredential(id))?;
        let entry = file.entries.remove(at);
        self.save(&file)?;
        Ok(entry)
    }

    /// Every credential, without secrets.
    pub fn list(&self) -> Result<Vec<Entry>, StoreError> {
        Ok(self.load()?.entries)
    }

    /// The credential `secret` is for `caller`, if any. Every entry for the
    /// caller is compared in constant time.
    pub fn check(
        &self,
        caller: &CallerName,
        secret: &str,
    ) -> Result<Option<CredentialKey>, StoreError> {
        let want = secret_digest(secret);
        let caller = caller.to_string();
        let mut found = None;
        for e in self.load()?.entries {
            let same = e.digest.as_bytes().ct_eq(want.as_bytes());
            if e.caller == caller && bool::from(same) {
                found = Some(CredentialKey(e.id));
            }
        }
        Ok(found)
    }

    /// The numbers of every credential in the store.
    pub fn ids(&self) -> Result<Vec<u64>, StoreError> {
        Ok(self.load()?.entries.iter().map(|e| e.id).collect())
    }

    /// Whether the store's file is readable and writable by its owner alone
    /// (or absent).
    pub fn private(&self) -> Result<bool, StoreError> {
        match fs::metadata(&self.path) {
            Ok(m) => Ok(m.permissions().mode() & 0o077 == 0),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_check_rotate_remove() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let owner = CallerName::Owner;
        let (id1, s1) = store.add("owner").unwrap();
        assert_eq!(s1.len(), 64);
        assert_eq!(store.check(&owner, &s1).unwrap(), Some(CredentialKey(id1)));
        assert_eq!(store.check(&owner, "wrong").unwrap(), None);
        let svc: CallerName = "service:gate".parse().unwrap();
        assert_eq!(store.check(&svc, &s1).unwrap(), None, "one caller's secret");

        // Rotation: add, then remove the old one.
        let (id2, s2) = store.add("owner").unwrap();
        assert_ne!(id1, id2);
        store.remove(id1).unwrap();
        assert_eq!(store.check(&owner, &s1).unwrap(), None);
        assert_eq!(store.check(&owner, &s2).unwrap(), Some(CredentialKey(id2)));

        // Numbers are never reused.
        let (id3, _) = store.add("service:gate").unwrap();
        assert!(id3 > id2);
        assert!(matches!(
            store.remove(id1),
            Err(StoreError::NoSuchCredential(_))
        ));
        assert!(matches!(store.add("agent:x"), Err(StoreError::Caller(_))));

        // No secret on disk, and the file is the owner's alone.
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!text.contains(&s2));
        assert!(store.private().unwrap());
    }
}
