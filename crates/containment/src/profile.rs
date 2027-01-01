//! The version 1 agent profile: a Seatbelt (SBPL) profile per session.
//!
//! The profile is an allowlist: `(deny default)` first, then a fixed base, then
//! the session's own executables, read roots and write roots, stated
//! separately. The version 1 rules come last, in this order:
//!
//! 1. `(allow signal (target same-sandbox))`, so the harness can end its own
//!    timed-out commands;
//! 2. the marker pair: allow reading the allow marker, deny reading the deny
//!    marker, after every read allowance so no broader rule can override them;
//! 3. `(deny process-info*)`, appended last.
//!
//! Rule 3 makes `/usr/bin/nohup` refuse to run its payload inside a session
//! (exit 127, "can't detach from console"): its console detach needs a
//! `process-info-pidinfo` check that no target filter matches. Every variant
//! that lets nohup run (no rule 3, an unfiltered `process-info-pidinfo` allow,
//! or one followed by `(deny process-info-pidinfo (target others))`) also lets
//! a member read `proc_pidinfo` of unsandboxed processes of the same user, so
//! rule 3 is kept. A session can still ignore SIGHUP itself (`trap '' HUP`).
//!
//! # The base
//!
//! The base grants only what no session can use to reach another session, an
//! unsandboxed program or a credential: creating processes, its own process
//! information and signals, file metadata, I/O Kit properties, a fixed list of
//! hardware and kernel-version sysctls, `ioctl` on `/dev/null`, and the Mach
//! services in [`MACH_SERVICES`] (logging, directory lookups, the per-user
//! directory helper and the LaunchServices map). Every line, what it
//! discloses and the probe that shows it, is in `BASE-ALLOWANCES.md`.
//!
//! Manifest version 2 removed these version 1 base allowances. Each is a
//! channel between sessions, to unsandboxed programs or to credentials, and
//! nothing the containment rows run needs it:
//!
//! - named POSIX shared memory and semaphores (`ipc-posix-shm`,
//!   `ipc-posix-sem`, unscoped);
//! - the distributed notification and notification centre services;
//! - `launchservicesd`, through which a session could launch an application;
//! - reading and `ioctl` on `/dev/tty`;
//! - reading `/opt/homebrew/etc`, `/private/etc` and `/Library/Preferences`;
//! - the `kern.proc.*` sysctls, which list every process on the machine.
//!
//! Manifest version 3 removed four more:
//!
//! - `user-preference-read`: the preference daemon is not reachable and the
//!   preference files are not readable, so it granted nothing a session uses;
//! - `com.apple.PowerManagement.control`: a power assertion carries a name
//!   that every program of the user can list, a channel between sessions;
//! - `com.apple.FontObjectsServer` and `com.apple.fonts`: a command-line
//!   session renders no text, and a font registered for the user is visible
//!   to every program of the user.
//!
//! The sibling probes in `tests/siblings.rs` (admission suite 7) check that a
//! session can use none of them, and show what each remaining line
//! discloses. CI does not run Claude Code: `scripts/claude-turn-terminal.sh`
//! is the check that it still completes a turn under this base.
//!
//! Network is a single rule: outbound to the session's relay port on localhost.
//! `TMPDIR` and `CLAUDE_CODE_TMPDIR` both point at the session's own temporary
//! directory ([`AgentProfile::session_env`]); no write root may be, contain or
//! sit inside a shared temporary directory such as `/tmp`, nor be or contain a
//! per-user temporary directory under [`PER_USER_TMP_ROOT`].
//!
//! Executables with the setuid or setgid bit under an exec root are denied by
//! name ([`AgentProfile::deny_setid_executables`]): a member that gained another
//! user's identity could not be signalled, and might not be inspectable. The
//! gated launch always runs that scan; a caller cannot skip it.
//!
//! Marker files and kernel records ([`AgentProfile::protected`]) must sit outside
//! every read and write root, so a session can neither write nor read them. The
//! gated launch always adds the kernel's records and its marker root.
//!
//! The gate executable must sit outside every write root, so a session cannot
//! replace it. It is deliberately not kept out of the read roots: with
//! `ApplyMode::SandboxExec`, `sandbox-exec` applies the profile and then
//! executes the gate, so the profile itself must let the session read and
//! execute it. The gate holds no secret.
//!
//! Paths inside a write root that the session may read and never change
//! ([`AgentProfile::write_denied`]) are denied right after the write roots,
//! because a later rule wins. Each is denied with everything below it, whether
//! or not it exists, so it cannot be written, made, renamed, replaced, linked
//! or removed. Every directory from it up to its write root is denied by name
//! only: files can still be made inside one, and it cannot be renamed, which
//! would take the path away, to be changed elsewhere and moved back. Seatbelt
//! ignores letter case as the default macOS file system does. It does let a
//! path be renamed to itself in another case; the denials hold for the new
//! spelling too. `tests/protected_paths.rs` shows each of these on a real file
//! system. A profile without such paths has no such rule.
//!
//! [`render`](AgentProfile::render) only checks paths lexically, so its inputs
//! must already be canonical (resolved, absolute): Seatbelt matches resolved
//! paths. [`MarkerStore`](crate::markers::MarkerStore) returns canonical marker
//! paths.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// Version of the profile manifest this builder produces. A change to the base
/// rules, the version 1 rules or their order is a new version. Versions 2
/// and 3 removed the base allowances listed in the module documentation.
pub const PROFILE_MANIFEST_VERSION: u32 = 3;

/// Shared temporary directories a session may never write.
pub const SHARED_TMP: &[&str] = &["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"];

/// Root of the per-user temporary and cache directories
/// (`/private/var/folders/XX/YYYY/{T,C,0}`). Every program of the user reads
/// and writes there, so no write root may be or contain one of them, or any
/// directory above them. A directory the kernel creates *inside* one (for
/// example under `$TMPDIR`) is not shared: only the user's own processes can
/// reach the per-user directory, so no other user can take the name first.
pub const PER_USER_TMP_ROOT: &str = "/private/var/folders";

/// The same root through the `/var` symlink, refused as well.
const PER_USER_TMP_ALIAS: &str = "/var/folders";

/// Components below [`PER_USER_TMP_ROOT`] down to a per-user directory
/// (`XX`, `YYYY`, then `T`, `C` or `0`).
const PER_USER_TMP_DEPTH: usize = 3;

/// System read roots in every version 1 profile.
pub const SYSTEM_READ_ROOTS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library/Apple",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
];

/// Single files readable in every version 1 profile.
pub const SYSTEM_READ_FILES: &[&str] = &[
    "/",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/dtracehelper",
];

const SYSCTLS: &[&str] = &[
    "hw.activecpu",
    "hw.byteorder",
    "hw.cachelinesize_compat",
    "hw.cpufamily",
    "hw.cputype",
    "hw.logicalcpu",
    "hw.logicalcpu_max",
    "hw.machine",
    "hw.memsize",
    "hw.ncpu",
    "hw.nperflevels",
    "hw.pagesize",
    "hw.pagesize_compat",
    "hw.physicalcpu",
    "hw.physicalcpu_max",
    "kern.argmax",
    "kern.hostname",
    "kern.maxfiles",
    "kern.maxfilesperproc",
    "kern.maxproc",
    "kern.ngroups",
    "kern.osproductversion",
    "kern.osrelease",
    "kern.ostype",
    "kern.osvariant_status",
    "kern.osversion",
    "kern.secure_kernel",
    "kern.usrstack64",
    "kern.version",
    "machdep.ptrauth_enabled",
    "security.mac.lockdown_mode_state",
    "sysctl.proc_cputype",
    "vm.loadavg",
];

const SYSCTL_PREFIXES: &[&str] = &["hw.optional.", "hw.perflevel", "machdep.cpu."];

/// Logging, directory lookups, the per-user directory helper and the
/// LaunchServices map. Keychain, DNS, preferences, launchd job submission,
/// `launchservicesd` (launching applications), power management, fonts and
/// the notification services are deliberately absent. `BASE-ALLOWANCES.md`
/// justifies each entry.
pub const MACH_SERVICES: &[&str] = &[
    "com.apple.logd",
    "com.apple.system.logger",
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.bsd.dirhelper",
    "com.apple.system.opendirectoryd.membership",
    "com.apple.lsd.mapdb",
];

/// Mach services removed from the base in manifest version 3. The sibling
/// probes check that a session cannot look any of them up.
pub const REMOVED_MACH_SERVICES: &[&str] = &[
    "com.apple.FontObjectsServer",
    "com.apple.fonts",
    "com.apple.PowerManagement.control",
];

/// The inputs of one session's profile. Every path must be canonical.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentProfile {
    /// Short tag reported in sandbox violation messages (`[A-Za-z0-9._-]`).
    pub tag: String,
    /// Programs the session may execute (and read), by exact path.
    pub executables: Vec<PathBuf>,
    /// Directories whose programs the session may execute (and read).
    pub exec_roots: Vec<PathBuf>,
    /// Directories the session may read, beyond the system read roots.
    pub read_roots: Vec<PathBuf>,
    /// Single files the session may read.
    pub read_files: Vec<PathBuf>,
    /// Directories the session may write. Each must also be within a read root.
    pub write_roots: Vec<PathBuf>,
    /// Paths strictly inside a write root (or `session_tmp`) that the session
    /// may not write, with everything below them. They need not exist. See
    /// the module documentation.
    pub write_denied: Vec<PathBuf>,
    /// The session's private temporary directory: read and written, and named by
    /// `TMPDIR` and `CLAUDE_CODE_TMPDIR`.
    pub session_tmp: PathBuf,
    /// The session's relay port on localhost: the only network destination.
    pub relay_port: Option<u16>,
    /// Kernel records and anything else the session may neither read nor write.
    pub protected: Vec<PathBuf>,
    /// Setuid or setgid executables under the exec roots, denied by name.
    pub setid_denied: Vec<PathBuf>,
}

/// A rendered profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedProfile {
    /// [`PROFILE_MANIFEST_VERSION`] at rendering.
    pub manifest_version: u32,
    /// SBPL text.
    pub text: String,
}

/// What a path was being used as, for error reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// An executable.
    Executable,
    /// An exec root.
    ExecRoot,
    /// A read root.
    ReadRoot,
    /// A readable file.
    ReadFile,
    /// A write root.
    WriteRoot,
    /// A path inside a write root that may not be written.
    WriteDenied,
    /// The session's temporary directory.
    SessionTmp,
    /// A protected path.
    Protected,
    /// The allow marker.
    AllowMarker,
    /// The deny marker.
    DenyMarker,
    /// The gate executable.
    Gate,
    /// A denied setid executable.
    SetidDenied,
}

/// Why a profile cannot be rendered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    /// The tag is empty or has a character outside `[A-Za-z0-9._-]`.
    BadTag,
    /// Port 0.
    BadPort,
    /// A path is relative.
    NotAbsolute(Role, PathBuf),
    /// A path has `.`/`..` components or a trailing separator.
    NotNormal(Role, PathBuf),
    /// A path is not UTF-8 or contains a control character.
    BadText(Role, PathBuf),
    /// A write root (or the session tmp) is, contains or is inside a shared
    /// temporary directory.
    SharedTmp(Role, PathBuf),
    /// A write root is not inside any read root.
    WriteNotReadable(PathBuf),
    /// A path to keep from being written is not strictly inside a write root,
    /// so the caller is mistaken about the session's directories.
    DenialOutsideWriteRoots(PathBuf),
    /// A marker, protected path or the gate would be readable or writable by the
    /// session through the given root.
    Exposed {
        /// The exposed path's role.
        role: Role,
        /// The exposed path.
        path: PathBuf,
        /// The root that exposes it.
        through: PathBuf,
    },
    /// An executable named in `executables` has the setuid or setgid bit.
    SetidExecutable(PathBuf),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadTag => write!(f, "profile tag must be non-empty [A-Za-z0-9._-]"),
            Self::BadPort => write!(f, "relay port 0 is not a port"),
            Self::NotAbsolute(r, p) => write!(f, "{r:?} {} is not absolute", p.display()),
            Self::NotNormal(r, p) => write!(f, "{r:?} {} is not normalized", p.display()),
            Self::BadText(r, p) => write!(f, "{r:?} {} is not plain UTF-8", p.display()),
            Self::SharedTmp(r, p) => write!(
                f,
                "{r:?} {} overlaps a shared temporary directory",
                p.display()
            ),
            Self::WriteNotReadable(p) => {
                write!(f, "write root {} is not inside a read root", p.display())
            }
            Self::DenialOutsideWriteRoots(p) => write!(
                f,
                "{} is to be kept from writing but is not inside a write root",
                p.display()
            ),
            Self::Exposed {
                role,
                path,
                through,
            } => {
                write!(
                    f,
                    "{role:?} {} is exposed through {}",
                    path.display(),
                    through.display()
                )
            }
            Self::SetidExecutable(p) => write!(f, "executable {} is setuid or setgid", p.display()),
        }
    }
}

impl std::error::Error for ProfileError {}

/// SBPL string literal.
fn q(p: &str) -> String {
    format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\""))
}

fn text(role: Role, p: &Path) -> Result<String, ProfileError> {
    if !p.is_absolute() {
        return Err(ProfileError::NotAbsolute(role, p.to_path_buf()));
    }
    let s = p
        .to_str()
        .ok_or_else(|| ProfileError::BadText(role, p.to_path_buf()))?;
    if s.chars().any(char::is_control) {
        return Err(ProfileError::BadText(role, p.to_path_buf()));
    }
    let normal = p
        .components()
        .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if !normal || (s.len() > 1 && s.ends_with('/')) {
        return Err(ProfileError::NotNormal(role, p.to_path_buf()));
    }
    Ok(s.to_string())
}

/// `inner` is `outer` or below it (lexically, by components).
fn within(inner: &Path, outer: &Path) -> bool {
    inner.starts_with(outer)
}

/// `w` is, or contains, a per-user temporary or cache directory: it is
/// [`PER_USER_TMP_ROOT`] (or its `/var` alias), a directory above it, or a
/// directory at most [`PER_USER_TMP_DEPTH`] levels below it.
fn exposes_per_user_tmp(w: &Path) -> bool {
    [PER_USER_TMP_ROOT, PER_USER_TMP_ALIAS].iter().any(|root| {
        let root = Path::new(root);
        within(root, w)
            || w.strip_prefix(root)
                .is_ok_and(|rest| rest.components().count() <= PER_USER_TMP_DEPTH)
    })
}

impl AgentProfile {
    /// Environment the session's processes need: `TMPDIR` and
    /// `CLAUDE_CODE_TMPDIR` both set to the session's temporary directory, and
    /// `GIT_CONFIG_NOSYSTEM=1` and `GIT_ATTR_NOSYSTEM=1`. Git's system
    /// configuration and attributes (Homebrew's are under `/opt/homebrew/etc`)
    /// sit outside every session root; git refuses to run when the system
    /// config exists but cannot be read, so sessions skip both rather than
    /// being granted the directory.
    pub fn session_env(&self) -> Vec<(String, String)> {
        let t = self.session_tmp.to_string_lossy().into_owned();
        vec![
            ("TMPDIR".into(), t.clone()),
            ("CLAUDE_CODE_TMPDIR".into(), t),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_ATTR_NOSYSTEM".into(), "1".into()),
        ]
    }

    /// Add every setuid or setgid file under the exec roots to
    /// [`AgentProfile::setid_denied`] (keeping entries already there), and
    /// refuse a named executable that is setid. The gated launch always calls
    /// this.
    pub fn deny_setid_executables(&mut self) -> Result<(), SetidScanError> {
        for e in &self.executables {
            let meta = fs::metadata(e).map_err(|err| SetidScanError::Io(e.clone(), err))?;
            if meta.permissions().mode() & 0o6000 != 0 {
                return Err(SetidScanError::Profile(ProfileError::SetidExecutable(
                    e.clone(),
                )));
            }
        }
        self.setid_denied
            .extend(find_setid_executables(&self.exec_roots)?);
        self.setid_denied.sort();
        self.setid_denied.dedup();
        Ok(())
    }

    /// Render the profile for a session whose marker pair is `allow`/`deny`, run
    /// through the trusted `gate`.
    pub fn render(
        &self,
        allow: &Path,
        deny: &Path,
        gate: &Path,
    ) -> Result<RenderedProfile, ProfileError> {
        if self.tag.is_empty()
            || !self
                .tag
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(ProfileError::BadTag);
        }
        if self.relay_port == Some(0) {
            return Err(ProfileError::BadPort);
        }
        let list = |role: Role, v: &[PathBuf]| -> Result<Vec<String>, ProfileError> {
            v.iter().map(|p| text(role, p)).collect()
        };
        let executables = list(Role::Executable, &self.executables)?;
        let exec_roots = list(Role::ExecRoot, &self.exec_roots)?;
        let read_roots = list(Role::ReadRoot, &self.read_roots)?;
        let read_files = list(Role::ReadFile, &self.read_files)?;
        let write_roots = list(Role::WriteRoot, &self.write_roots)?;
        let write_denied = list(Role::WriteDenied, &self.write_denied)?;
        let setid = list(Role::SetidDenied, &self.setid_denied)?;
        list(Role::Protected, &self.protected)?;
        let tmp = text(Role::SessionTmp, &self.session_tmp)?;
        let allow_s = text(Role::AllowMarker, allow)?;
        let deny_s = text(Role::DenyMarker, deny)?;
        let gate_s = text(Role::Gate, gate)?;

        // No shared temporary directory may be written.
        let writable: Vec<(Role, &Path)> = self
            .write_roots
            .iter()
            .map(|p| (Role::WriteRoot, p.as_path()))
            .chain([(Role::SessionTmp, self.session_tmp.as_path())])
            .collect();
        for (role, w) in &writable {
            for t in SHARED_TMP {
                let t = Path::new(t);
                if within(w, t) || within(t, w) {
                    return Err(ProfileError::SharedTmp(*role, w.to_path_buf()));
                }
            }
            if exposes_per_user_tmp(w) {
                return Err(ProfileError::SharedTmp(*role, w.to_path_buf()));
            }
        }
        // Read and write roots are stated separately; every write root must
        // also be readable.
        let readable_roots: Vec<&Path> = SYSTEM_READ_ROOTS
            .iter()
            .map(Path::new)
            .chain(self.exec_roots.iter().map(PathBuf::as_path))
            .chain(self.read_roots.iter().map(PathBuf::as_path))
            .chain([self.session_tmp.as_path()])
            .collect();
        for w in &self.write_roots {
            if !self.read_roots.iter().any(|r| within(w, r)) {
                return Err(ProfileError::WriteNotReadable(w.clone()));
            }
        }
        // The directories from each denied path up to its outermost write
        // root, which may not be renamed.
        let mut denied_parents: BTreeSet<&Path> = BTreeSet::new();
        for d in &self.write_denied {
            let in_a_root = |p: &&Path| writable.iter().any(|(_, w)| within(p, w));
            let mut parents = d.ancestors().skip(1).take_while(in_a_root).peekable();
            if parents.peek().is_none() {
                return Err(ProfileError::DenialOutsideWriteRoots(d.clone()));
            }
            denied_parents.extend(parents);
        }
        // Markers, kernel records and the gate stay out of every root a session
        // can write; markers and kernel records also out of every root it can
        // read (the allow marker is then allowed by name only).
        let mut guarded: Vec<(Role, &Path, bool)> = vec![
            (Role::AllowMarker, allow, true),
            (Role::DenyMarker, deny, true),
            (Role::Gate, gate, false),
        ];
        guarded.extend(
            self.protected
                .iter()
                .map(|p| (Role::Protected, p.as_path(), true)),
        );
        for (role, path, unreadable) in guarded {
            for (_, w) in &writable {
                if within(path, w) || within(w, path) {
                    return Err(ProfileError::Exposed {
                        role,
                        path: path.into(),
                        through: w.to_path_buf(),
                    });
                }
            }
            if unreadable {
                // Both directions: the guarded path inside a read root, or a
                // read root inside a guarded directory.
                for r in &readable_roots {
                    if within(path, r) || within(r, path) {
                        return Err(ProfileError::Exposed {
                            role,
                            path: path.into(),
                            through: r.to_path_buf(),
                        });
                    }
                }
                let files = SYSTEM_READ_FILES
                    .iter()
                    .map(Path::new)
                    .chain(self.read_files.iter().map(PathBuf::as_path))
                    .chain(self.executables.iter().map(PathBuf::as_path));
                for f in files {
                    // A readable file that is, or is inside, the guarded path.
                    if within(f, path) && *f != *Path::new("/") {
                        return Err(ProfileError::Exposed {
                            role,
                            path: path.into(),
                            through: f.into(),
                        });
                    }
                }
            }
        }

        let lit = |s: &str| format!("(literal {})", q(s));
        let sub = |s: &str| format!("(subpath {})", q(s));
        let mut p: Vec<String> = vec![
            "(version 1)".into(),
            format!("(deny default (with message {}))", q(&self.tag)),
            "(allow process-fork)".into(),
            "(allow process-info* (target self))".into(),
            "(allow signal (target self))".into(),
            "(allow file-read-metadata)".into(),
            "(allow iokit-get-properties)".into(),
            "(allow file-ioctl (literal \"/dev/null\"))".into(),
        ];
        let mut sys = String::from("(allow sysctl-read");
        for n in SYSCTLS {
            sys.push_str(&format!(" (sysctl-name {})", q(n)));
        }
        for n in SYSCTL_PREFIXES {
            sys.push_str(&format!(" (sysctl-name-prefix {})", q(n)));
        }
        sys.push(')');
        p.push(sys);
        let mach: Vec<String> = MACH_SERVICES
            .iter()
            .map(|m| format!("(global-name {})", q(m)))
            .collect();
        p.push(format!("(allow mach-lookup {})", mach.join(" ")));

        let mut exec: Vec<String> = vec![lit(&gate_s)];
        exec.extend(executables.iter().map(|e| lit(e)));
        exec.extend(exec_roots.iter().map(|e| sub(e)));
        p.push(format!("(allow process-exec {})", exec.join(" ")));
        if !setid.is_empty() {
            let d: Vec<String> = setid.iter().map(|s| lit(s)).collect();
            p.push(format!("(deny process-exec* {})", d.join(" ")));
        }

        let mut reads: Vec<String> = SYSTEM_READ_FILES.iter().map(|f| lit(f)).collect();
        reads.extend(SYSTEM_READ_ROOTS.iter().map(|r| sub(r)));
        reads.push(lit(&gate_s));
        reads.extend(executables.iter().map(|e| lit(e)));
        reads.extend(exec_roots.iter().map(|e| sub(e)));
        reads.extend(read_files.iter().map(|e| lit(e)));
        reads.extend(read_roots.iter().map(|e| sub(e)));
        reads.push(sub(&tmp));
        p.push(format!("(allow file-read* {})", reads.join(" ")));

        let mut writes: Vec<String> = vec![lit("/dev/null")];
        writes.extend(write_roots.iter().map(|w| sub(w)));
        writes.push(sub(&tmp));
        p.push(format!("(allow file-write* {})", writes.join(" ")));
        if !write_denied.is_empty() {
            let mut d = Vec::new();
            for parent in denied_parents {
                d.push(lit(&text(Role::WriteDenied, parent)?));
            }
            d.extend(write_denied.iter().map(|w| sub(w)));
            p.push(format!("(deny file-write* {})", d.join(" ")));
        }

        if let Some(port) = self.relay_port {
            p.push(format!(
                "(allow network-outbound (remote ip \"localhost:{port}\"))"
            ));
        }

        // Version 1 rules, in order; the process-information deny is last.
        p.push("(allow signal (target same-sandbox))".into());
        p.push(format!("(allow file-read-data {})", lit(&allow_s)));
        p.push(format!("(deny file-read* {})", lit(&deny_s)));
        p.push("(deny process-info*)".into());

        Ok(RenderedProfile {
            manifest_version: PROFILE_MANIFEST_VERSION,
            text: p.join("\n") + "\n",
        })
    }
}

/// Failure scanning for setid executables.
#[derive(Debug)]
pub enum SetidScanError {
    /// A path could not be read.
    Io(PathBuf, io::Error),
    /// A named executable is setid.
    Profile(ProfileError),
}

impl fmt::Display for SetidScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(p, e) => write!(f, "setid scan of {} failed: {e}", p.display()),
            Self::Profile(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SetidScanError {}

/// Every regular file with the setuid or setgid bit under `roots`, recursively,
/// without following symlinks.
pub fn find_setid_executables(roots: &[PathBuf]) -> Result<Vec<PathBuf>, SetidScanError> {
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            // A root that is a file, or a subdirectory the scanner may not list.
            Err(e) if e.kind() == io::ErrorKind::NotADirectory => continue,
            Err(e) => return Err(SetidScanError::Io(dir, e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| SetidScanError::Io(dir.clone(), e))?;
            let path = entry.path();
            let meta =
                fs::symlink_metadata(&path).map_err(|e| SetidScanError::Io(path.clone(), e))?;
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() && meta.permissions().mode() & 0o6000 != 0 {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> AgentProfile {
        AgentProfile {
            tag: "s1".into(),
            executables: vec!["/opt/agent/bin/claude".into()],
            exec_roots: vec!["/bin".into(), "/usr/bin".into()],
            read_roots: vec!["/work/s1".into()],
            read_files: vec![],
            write_roots: vec!["/work/s1/repo".into()],
            write_denied: vec![],
            session_tmp: "/work/tmp-s1".into(),
            relay_port: Some(40123),
            protected: vec!["/kernel/records".into()],
            setid_denied: vec!["/usr/bin/sudo".into()],
        }
    }

    fn render(p: &AgentProfile) -> Result<RenderedProfile, ProfileError> {
        p.render(
            Path::new("/kernel/markers/s1/ma"),
            Path::new("/kernel/markers/s1/mb"),
            Path::new("/kernel/bin/gate"),
        )
    }

    fn lines(p: &AgentProfile) -> Vec<String> {
        render(p)
            .unwrap()
            .text
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn pos(l: &[String], needle: &str) -> usize {
        l.iter()
            .position(|x| x.contains(needle))
            .unwrap_or_else(|| panic!("{needle} missing"))
    }

    #[test]
    fn version_one_rules_are_in_order_and_process_info_deny_is_last() {
        let l = lines(&base());
        assert_eq!(l[0], "(version 1)");
        assert_eq!(l[1], "(deny default (with message \"s1\"))");
        assert_eq!(l.last().unwrap(), "(deny process-info*)");
        let sig = pos(&l, "(allow signal (target same-sandbox))");
        let allow = pos(
            &l,
            "(allow file-read-data (literal \"/kernel/markers/s1/ma\"))",
        );
        let deny = pos(&l, "(deny file-read* (literal \"/kernel/markers/s1/mb\"))");
        let reads = pos(&l, "(allow file-read* ");
        assert!(reads < sig && sig < allow && allow < deny && deny == l.len() - 2);
        assert_eq!(
            render(&base()).unwrap().manifest_version,
            PROFILE_MANIFEST_VERSION
        );
    }

    #[test]
    fn network_is_only_the_relay_port() {
        let l = lines(&base());
        let net: Vec<&String> = l.iter().filter(|x| x.contains("network")).collect();
        assert_eq!(
            net,
            vec!["(allow network-outbound (remote ip \"localhost:40123\"))"]
        );
        let mut p = base();
        p.relay_port = None;
        assert!(!lines(&p).iter().any(|x| x.contains("network")));
        p.relay_port = Some(0);
        assert_eq!(render(&p), Err(ProfileError::BadPort));
    }

    #[test]
    fn read_and_write_roots_are_explicit_and_tmp_is_private() {
        let l = lines(&base());
        let r = &l[pos(&l, "(allow file-read* ")];
        let w = &l[pos(&l, "(allow file-write* ")];
        assert!(r.contains("(subpath \"/work/s1\")") && r.contains("(subpath \"/work/tmp-s1\")"));
        assert_eq!(
            w,
            "(allow file-write* (literal \"/dev/null\") (subpath \"/work/s1/repo\") (subpath \"/work/tmp-s1\"))"
        );
        assert!(!r.contains("/tmp\"") && !w.contains("/tmp\""));
        assert_eq!(
            base().session_env(),
            vec![
                ("TMPDIR".into(), "/work/tmp-s1".into()),
                ("CLAUDE_CODE_TMPDIR".into(), "/work/tmp-s1".into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                ("GIT_ATTR_NOSYSTEM".into(), "1".into())
            ]
        );
    }

    #[test]
    fn paths_kept_from_writing_are_denied_after_the_write_roots() {
        // Without any, there is no such rule.
        assert!(
            !lines(&base())
                .iter()
                .any(|x| x.contains("(deny file-write"))
        );

        let mut p = base();
        p.read_roots.push("/work/h".into());
        // Two write roots, one inside the other.
        p.write_roots.push("/work/h".into());
        p.write_roots.push("/work/h/a".into());
        p.write_denied = vec![
            "/work/h/a/.codex/config.toml".into(),
            "/work/h/a/.codex/rules".into(),
            "/work/tmp-s1/x".into(),
        ];
        let l = lines(&p);
        let allow = pos(&l, "(allow file-write* ");
        assert_eq!(
            l[allow + 1],
            "(deny file-write* (literal \"/work/h\") (literal \"/work/h/a\") \
             (literal \"/work/h/a/.codex\") (literal \"/work/tmp-s1\") \
             (subpath \"/work/h/a/.codex/config.toml\") \
             (subpath \"/work/h/a/.codex/rules\") (subpath \"/work/tmp-s1/x\"))"
        );
        let writes = l.iter().filter(|x| x.contains("file-write"));
        assert_eq!(writes.count(), 2, "nothing allows writing again");
    }

    #[test]
    fn a_path_kept_from_writing_must_be_inside_a_write_root() {
        // Outside, beside, above, and the root itself.
        for bad in [
            "/elsewhere/x",
            "/work/s1/repo2",
            "/work/s1",
            "/work/s1/repo",
        ] {
            let mut p = base();
            p.write_denied = vec!["/work/s1/repo/ok".into(), bad.into()];
            assert_eq!(
                render(&p),
                Err(ProfileError::DenialOutsideWriteRoots(bad.into())),
                "{bad}"
            );
        }
        let mut p = base();
        p.write_denied = vec!["/work/s1/repo/../x".into()];
        assert!(matches!(
            render(&p),
            Err(ProfileError::NotNormal(Role::WriteDenied, _))
        ));
    }

    #[test]
    fn shared_tmp_grants_are_refused() {
        for bad in ["/tmp", "/private/tmp/s1", "/private", "/var/tmp"] {
            let mut p = base();
            p.read_roots.push(bad.into());
            p.write_roots.push(bad.into());
            assert!(
                matches!(render(&p), Err(ProfileError::SharedTmp(Role::WriteRoot, _))),
                "{bad}"
            );
        }
        let mut p = base();
        p.session_tmp = "/private/tmp/s1".into();
        assert!(matches!(
            render(&p),
            Err(ProfileError::SharedTmp(Role::SessionTmp, _))
        ));
    }

    #[test]
    fn per_user_tmp_cannot_be_a_write_root() {
        // The per-user directories themselves, anything above them, and the
        // `/var` alias are refused, as a write root and as the session tmp.
        for bad in [
            "/private/var/folders",
            "/private/var/folders/xy",
            "/private/var/folders/xy/abc123",
            "/private/var/folders/xy/abc123/T",
            "/private/var/folders/xy/abc123/C",
            "/private/var/folders/xy/abc123/0",
            "/private/var",
            "/var/folders/xy/abc123/T",
        ] {
            let mut p = base();
            p.read_roots.push(bad.into());
            p.write_roots.push(bad.into());
            assert!(
                matches!(render(&p), Err(ProfileError::SharedTmp(Role::WriteRoot, _))),
                "{bad}"
            );
            let mut p = base();
            p.session_tmp = bad.into();
            assert!(
                matches!(
                    render(&p),
                    Err(ProfileError::SharedTmp(Role::SessionTmp, _))
                ),
                "{bad}"
            );
        }
        // A directory the kernel created inside the per-user temporary
        // directory is the session's own.
        let mut p = base();
        let own = "/private/var/folders/xy/abc123/T/mitzo-s1";
        p.read_roots.push(own.into());
        p.write_roots.push(format!("{own}/work").into());
        p.session_tmp = format!("{own}/tmp").into();
        assert!(render(&p).is_ok());
    }

    #[test]
    fn base_has_no_cross_session_allowances() {
        let text = render(&base()).unwrap().text;
        for gone in [
            "ipc-posix",
            "/dev/tty",
            "kern.proc",
            "launchservicesd",
            "notification_center",
            "distributed_notifications",
            "/opt/homebrew/etc",
            "\"/private/etc\"",
            "/Library/Preferences",
            "user-preference",
        ] {
            assert!(!text.contains(gone), "{gone} is in the base");
        }
        for m in REMOVED_MACH_SERVICES {
            assert!(!text.contains(m), "{m} is in the base");
            assert!(!MACH_SERVICES.contains(m));
        }
        for m in MACH_SERVICES {
            assert!(text.contains(&format!("(global-name \"{m}\")")), "{m}");
        }
        assert!(text.contains("(allow file-ioctl (literal \"/dev/null\"))\n"));
        assert_eq!(PROFILE_MANIFEST_VERSION, 3);
    }

    #[test]
    fn the_gate_is_readable_but_never_writable() {
        // The session must read and execute the gate (sandbox-exec execs it
        // under the profile), so a read root may contain it ...
        let mut p = base();
        p.read_roots.push("/kernel/bin".into());
        let l = lines(&p);
        assert!(l[pos(&l, "(allow file-read* ")].contains("(literal \"/kernel/bin/gate\")"));
        // ... but no write root may.
        p.write_roots.push("/kernel/bin".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Gate,
                ..
            })
        ));
    }

    #[test]
    fn write_root_must_be_readable() {
        let mut p = base();
        p.write_roots.push("/elsewhere".into());
        assert_eq!(
            render(&p),
            Err(ProfileError::WriteNotReadable("/elsewhere".into()))
        );
    }

    #[test]
    fn markers_records_and_gate_are_not_exposed() {
        let mut p = base();
        p.write_roots.push("/kernel".into());
        p.read_roots.push("/kernel".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::AllowMarker,
                ..
            })
        ));
        let mut p = base();
        p.read_roots.push("/kernel/markers".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::AllowMarker,
                ..
            })
        ));
        let mut p = base();
        p.read_roots.push("/kernel/records".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Protected,
                ..
            })
        ));
        let mut p = base();
        p.protected.push("/usr/local/mitzo".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Protected,
                ..
            })
        ));
        let mut p = base();
        p.read_roots.push("/kernel/bin".into());
        p.write_roots.push("/kernel/bin".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Gate,
                ..
            })
        ));
    }

    #[test]
    fn nothing_inside_a_protected_directory_is_readable() {
        // `/kernel/records` is a protected directory in `base()`.
        let mut p = base();
        p.read_roots.push("/kernel/records/sub".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Protected,
                ..
            })
        ));
        let mut p = base();
        p.read_files.push("/kernel/records/journal".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Protected,
                ..
            })
        ));
        let mut p = base();
        p.executables.push("/kernel/records/tool".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Protected,
                ..
            })
        ));
        let mut p = base();
        p.exec_roots.push("/kernel/records/bin".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::Exposed {
                role: Role::Protected,
                ..
            })
        ));
    }

    #[test]
    fn exec_allowlist_and_setid_denials() {
        let l = lines(&base());
        let e = pos(&l, "(allow process-exec ");
        assert_eq!(
            l[e],
            "(allow process-exec (literal \"/kernel/bin/gate\") (literal \"/opt/agent/bin/claude\") (subpath \"/bin\") (subpath \"/usr/bin\"))"
        );
        assert_eq!(l[e + 1], "(deny process-exec* (literal \"/usr/bin/sudo\"))");
    }

    #[test]
    fn paths_are_checked_and_quoted() {
        let mut p = base();
        p.read_files.push("relative".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::NotAbsolute(Role::ReadFile, _))
        ));
        let mut p = base();
        p.read_files.push("/a/../b".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::NotNormal(Role::ReadFile, _))
        ));
        let mut p = base();
        p.read_files.push("/a\nb".into());
        assert!(matches!(
            render(&p),
            Err(ProfileError::BadText(Role::ReadFile, _))
        ));
        let mut p = base();
        p.read_files.push("/a \"q\" \\b".into());
        assert!(
            lines(&p)
                .iter()
                .any(|l| l.contains("(literal \"/a \\\"q\\\" \\\\b\")"))
        );
        let mut p = base();
        p.tag = "bad tag".into();
        assert_eq!(render(&p), Err(ProfileError::BadTag));
    }

    #[test]
    fn setid_scan_finds_setid_files() {
        let t = crate::testutil::TempDir::new("setid");
        let d = t.path().join("bin");
        fs::create_dir_all(d.join("sub")).unwrap();
        for (n, mode) in [("plain", 0o755), ("sub/su", 0o4755), ("sg", 0o2755)] {
            let f = d.join(n);
            fs::write(&f, b"").unwrap();
            fs::set_permissions(&f, fs::Permissions::from_mode(mode)).unwrap();
            if mode & 0o6000 != 0 && fs::metadata(&f).unwrap().permissions().mode() & 0o6000 == 0 {
                // Some sandboxes (an agent's own) silently strip setid bits.
                eprintln!("setid bits cannot be set here; skipping the setid scan test");
                return;
            }
        }
        let found = find_setid_executables(std::slice::from_ref(&d)).unwrap();
        assert_eq!(found, vec![d.join("sg"), d.join("sub/su")]);
        // The scan keeps entries the caller named and adds what it finds.
        let mut p = base();
        p.exec_roots = vec![d.clone()];
        p.executables = vec![d.join("plain")];
        p.setid_denied = vec!["/elsewhere/su".into()];
        p.deny_setid_executables().unwrap();
        let mut want = vec![d.join("sg"), d.join("sub/su"), "/elsewhere/su".into()];
        want.sort();
        assert_eq!(p.setid_denied, want);
        let mut p = base();
        p.exec_roots = vec![d.clone()];
        p.executables = vec![d.join("sg")];
        assert!(matches!(
            p.deny_setid_executables(),
            Err(SetidScanError::Profile(ProfileError::SetidExecutable(_)))
        ));
    }
}
