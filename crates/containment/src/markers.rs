//! The session's marker pair.
//!
//! Each session has two marker files, created together in a directory of their
//! own under the kernel's marker root. The session profile allows reading one
//! (the *allow* marker) and denies reading the other (the *deny* marker). A
//! process is a member when it is sandboxed, reading the allow marker is
//! permitted, and reading the deny marker is not. Only a profile that names both
//! exact random paths can answer that way.
//!
//! The membership check answers "deny" for any path that does not exist, so the
//! markers must exist, and their identity is checked before and after every scan.
//! A missing, replaced or writable marker is a [`MarkerFault`]: membership is
//! unknown, never "no members".

use std::ffi::CString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::session::SessionId;

/// Device and inode of a marker file, recorded at creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileId {
    /// Device number.
    pub dev: u64,
    /// Inode number.
    pub ino: u64,
}

/// Which marker of the pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// The marker the session profile allows reading.
    Allow,
    /// The marker the session profile denies reading.
    Deny,
}

/// A marker is not as recorded, so membership cannot be decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerFault {
    /// The marker does not exist.
    Missing(Which),
    /// The marker exists but is not a regular file (for example a symlink).
    NotRegular(Which),
    /// The marker is a different file from the one recorded.
    Replaced(Which),
    /// The marker has a write permission bit set.
    Writable(Which),
    /// The marker could not be examined; the value is the OS error number.
    Io(Which, i32),
}

impl std::fmt::Display for MarkerFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(w) => write!(f, "{w:?} marker is missing"),
            Self::NotRegular(w) => write!(f, "{w:?} marker is not a regular file"),
            Self::Replaced(w) => write!(f, "{w:?} marker was replaced"),
            Self::Writable(w) => write!(f, "{w:?} marker is writable"),
            Self::Io(w, e) => write!(f, "{w:?} marker could not be examined (os error {e})"),
        }
    }
}

impl std::error::Error for MarkerFault {}

/// A session's marker pair and the identity of each file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerPair {
    allow: PathBuf,
    deny: PathBuf,
    allow_id: FileId,
    deny_id: FileId,
    allow_c: CString,
    deny_c: CString,
}

impl MarkerPair {
    /// Rebuild a pair from a durable record. Fails only for a path containing NUL.
    pub fn from_parts(
        allow: PathBuf,
        allow_id: FileId,
        deny: PathBuf,
        deny_id: FileId,
    ) -> Result<Self, MarkerError> {
        let allow_c =
            CString::new(allow.as_os_str().as_bytes()).map_err(|_| MarkerError::BadPath)?;
        let deny_c = CString::new(deny.as_os_str().as_bytes()).map_err(|_| MarkerError::BadPath)?;
        Ok(Self {
            allow,
            deny,
            allow_id,
            deny_id,
            allow_c,
            deny_c,
        })
    }

    /// Path of the allow marker.
    pub fn allow(&self) -> &Path {
        &self.allow
    }

    /// Path of the deny marker.
    pub fn deny(&self) -> &Path {
        &self.deny
    }

    /// Recorded identity of the allow marker.
    pub fn allow_id(&self) -> FileId {
        self.allow_id
    }

    /// Recorded identity of the deny marker.
    pub fn deny_id(&self) -> FileId {
        self.deny_id
    }

    /// The allow marker's path as a C string, for the membership check.
    pub fn allow_c(&self) -> &CString {
        &self.allow_c
    }

    /// The deny marker's path as a C string, for the membership check.
    pub fn deny_c(&self) -> &CString {
        &self.deny_c
    }

    /// Check that both markers exist, are the recorded regular files, and are
    /// read-only. Symlinks are not followed.
    pub fn verify(&self) -> Result<(), MarkerFault> {
        check_one(&self.allow, self.allow_id, Which::Allow)?;
        check_one(&self.deny, self.deny_id, Which::Deny)
    }
}

fn check_one(path: &Path, id: FileId, which: Which) -> Result<(), MarkerFault> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(MarkerFault::Missing(which)),
        Err(e) => return Err(MarkerFault::Io(which, e.raw_os_error().unwrap_or(0))),
    };
    if !meta.file_type().is_file() {
        return Err(MarkerFault::NotRegular(which));
    }
    if (FileId {
        dev: meta.dev(),
        ino: meta.ino(),
    }) != id
    {
        return Err(MarkerFault::Replaced(which));
    }
    if meta.mode() & 0o222 != 0 {
        return Err(MarkerFault::Writable(which));
    }
    Ok(())
}

/// Errors creating or removing markers.
#[derive(Debug)]
pub enum MarkerError {
    /// A marker directory for this session already exists.
    Exists(SessionId),
    /// A path contains a NUL byte.
    BadPath,
    /// The random source failed.
    Random(io::Error),
    /// A filesystem operation failed; the string names the step.
    Io(&'static str, io::Error),
}

impl std::fmt::Display for MarkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exists(s) => write!(f, "marker directory for session {s} already exists"),
            Self::BadPath => write!(f, "marker path contains NUL"),
            Self::Random(e) => write!(f, "random source failed: {e}"),
            Self::Io(step, e) => write!(f, "marker {step} failed: {e}"),
        }
    }
}

impl std::error::Error for MarkerError {}

/// The kernel's marker root: one subdirectory per session.
///
/// The root must sit outside every session's writable roots. The profile
/// builder refuses a profile that would let a session write a marker.
#[derive(Clone, Debug)]
pub struct MarkerStore {
    root: PathBuf,
}

impl MarkerStore {
    /// Open (creating if needed) the marker root, mode 0700, and canonicalize it.
    /// The Seatbelt path filters match resolved paths, so the canonical form is
    /// the one written into profiles and checked.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, MarkerError> {
        let root = root.as_ref();
        fs::create_dir_all(root).map_err(|e| MarkerError::Io("create root", e))?;
        fs::set_permissions(root, Permissions::from_mode(0o700))
            .map_err(|e| MarkerError::Io("chmod root", e))?;
        let root = fs::canonicalize(root).map_err(|e| MarkerError::Io("canonicalize root", e))?;
        Ok(Self { root })
    }

    /// The canonical marker root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Directory holding a session's markers.
    pub fn session_dir(&self, session: &SessionId) -> PathBuf {
        self.root.join(session.as_str())
    }

    /// Create a fresh pair for a session: random sibling names, both files
    /// existing, empty and mode 0444, synced to disk with their directory.
    pub fn create(&self, session: &SessionId) -> Result<MarkerPair, MarkerError> {
        let dir = self.session_dir(session);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(MarkerError::Exists(session.clone()));
            }
            Err(e) => return Err(MarkerError::Io("create session dir", e)),
        }
        fs::set_permissions(&dir, Permissions::from_mode(0o700))
            .map_err(|e| MarkerError::Io("chmod session dir", e))?;
        let allow = dir.join(format!("m{}", random_hex()?));
        let deny = dir.join(format!("m{}", random_hex()?));
        let allow_id = create_marker(&allow)?;
        let deny_id = create_marker(&deny)?;
        File::open(&dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| MarkerError::Io("sync session dir", e))?;
        File::open(&self.root)
            .and_then(|d| d.sync_all())
            .map_err(|e| MarkerError::Io("sync root", e))?;
        MarkerPair::from_parts(allow, allow_id, deny, deny_id)
    }

    /// Remove a session's marker directory. Absent is not an error.
    pub fn remove(&self, session: &SessionId) -> Result<(), MarkerError> {
        match fs::remove_dir_all(self.session_dir(session)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(MarkerError::Io("remove session dir", e)),
        }
    }

    /// Names of the session directories present under the root.
    pub fn sessions_on_disk(&self) -> Result<Vec<String>, MarkerError> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|e| MarkerError::Io("list root", e))? {
            let entry = entry.map_err(|e| MarkerError::Io("list root", e))?;
            out.push(entry.file_name().to_string_lossy().into_owned());
        }
        out.sort();
        Ok(out)
    }
}

fn create_marker(path: &Path) -> Result<FileId, MarkerError> {
    let f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o444)
        .open(path)
        .map_err(|e| MarkerError::Io("create marker", e))?;
    // The creation mode is filtered by the umask; set it explicitly.
    f.set_permissions(Permissions::from_mode(0o444))
        .map_err(|e| MarkerError::Io("chmod marker", e))?;
    f.sync_all()
        .map_err(|e| MarkerError::Io("sync marker", e))?;
    let meta = f
        .metadata()
        .map_err(|e| MarkerError::Io("stat marker", e))?;
    Ok(FileId {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

fn random_hex() -> Result<String, MarkerError> {
    let mut b = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(MarkerError::Random)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn store() -> (TempDir, MarkerStore) {
        let t = TempDir::new("markers");
        let s = MarkerStore::open(t.path().join("m")).unwrap();
        (t, s)
    }

    #[test]
    fn create_gives_existing_read_only_distinct_siblings() {
        let (_t, s) = store();
        let sid = SessionId::new("a").unwrap();
        let p = s.create(&sid).unwrap();
        assert!(p.allow().exists() && p.deny().exists());
        assert_ne!(p.allow(), p.deny());
        assert_eq!(p.allow().parent(), p.deny().parent());
        assert_eq!(fs::metadata(p.allow()).unwrap().mode() & 0o777, 0o444);
        assert_eq!(
            fs::metadata(s.session_dir(&sid)).unwrap().mode() & 0o777,
            0o700
        );
        p.verify().unwrap();
        assert!(matches!(s.create(&sid), Err(MarkerError::Exists(_))));
    }

    #[test]
    fn verify_reports_missing_replaced_and_writable() {
        let (_t, s) = store();
        let p = s.create(&SessionId::new("b").unwrap()).unwrap();
        let dir = p.allow().parent().unwrap().to_path_buf();
        fs::set_permissions(p.deny(), Permissions::from_mode(0o644)).unwrap();
        assert_eq!(p.verify(), Err(MarkerFault::Writable(Which::Deny)));
        // The replacement is created while the original exists, so it cannot
        // receive the original's inode number (ext4 reuses freed numbers at once).
        let replacement = dir.join("replacement");
        fs::write(&replacement, b"").unwrap();
        fs::set_permissions(&replacement, Permissions::from_mode(0o444)).unwrap();
        fs::remove_file(p.deny()).unwrap();
        assert_eq!(p.verify(), Err(MarkerFault::Missing(Which::Deny)));
        // Same name, different inode.
        fs::rename(&replacement, p.deny()).unwrap();
        assert_eq!(p.verify(), Err(MarkerFault::Replaced(Which::Deny)));
        fs::remove_file(p.allow()).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), p.allow()).unwrap();
        assert_eq!(p.verify(), Err(MarkerFault::NotRegular(Which::Allow)));
    }

    #[test]
    fn remove_is_idempotent_and_listing_sees_sessions() {
        let (_t, s) = store();
        let a = SessionId::new("a").unwrap();
        s.create(&a).unwrap();
        s.create(&SessionId::new("b").unwrap()).unwrap();
        assert_eq!(s.sessions_on_disk().unwrap(), vec!["a", "b"]);
        s.remove(&a).unwrap();
        s.remove(&a).unwrap();
        assert_eq!(s.sessions_on_disk().unwrap(), vec!["b"]);
    }
}
