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
//! Network is a single rule: outbound to the session's relay port on localhost.
//! `TMPDIR` and `CLAUDE_CODE_TMPDIR` both point at the session's own temporary
//! directory ([`AgentProfile::session_env`]); no write root may be, contain or
//! sit inside a shared temporary directory such as `/tmp`.
//!
//! Executables with the setuid or setgid bit under an exec root are denied by
//! name ([`AgentProfile::deny_setid_executables`]): a member that gained another
//! user's identity could not be signalled, and might not be inspectable.
//!
//! Marker files and kernel records ([`AgentProfile::protected`]) must sit outside
//! every read and write root, so a session can neither write nor read them.
//!
//! [`render`](AgentProfile::render) only checks paths lexically, so its inputs
//! must already be canonical (resolved, absolute): Seatbelt matches resolved
//! paths. [`MarkerStore`](crate::markers::MarkerStore) returns canonical marker
//! paths.

use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// Version of the profile manifest this builder produces. A change to the base
/// rules, the version 1 rules or their order is a new version.
pub const PROFILE_MANIFEST_VERSION: u32 = 1;

/// Shared temporary directories a session may never write.
pub const SHARED_TMP: &[&str] = &["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"];

/// System read roots in every version 1 profile.
pub const SYSTEM_READ_ROOTS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library/Apple",
    "/Library/Preferences",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
    "/private/etc",
    "/opt/homebrew/etc",
];

/// Single files readable in every version 1 profile.
pub const SYSTEM_READ_FILES: &[&str] = &[
    "/",
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/dtracehelper",
    "/dev/tty",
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

const SYSCTL_PREFIXES: &[&str] = &[
    "hw.optional.",
    "hw.perflevel",
    "kern.proc.all",
    "kern.proc.pgrp.",
    "kern.proc.pid.",
    "machdep.cpu.",
];

/// Logging, locale, directory and font services. Keychain, DNS and launchd job
/// submission are deliberately absent.
const MACH_SERVICES: &[&str] = &[
    "com.apple.logd",
    "com.apple.system.logger",
    "com.apple.system.notification_center",
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.bsd.dirhelper",
    "com.apple.system.opendirectoryd.membership",
    "com.apple.FontObjectsServer",
    "com.apple.fonts",
    "com.apple.lsd.mapdb",
    "com.apple.coreservices.launchservicesd",
    "com.apple.PowerManagement.control",
    "com.apple.distributed_notifications@Uv3",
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

impl AgentProfile {
    /// Environment the session's processes need: `TMPDIR` and
    /// `CLAUDE_CODE_TMPDIR` both set to the session's temporary directory.
    pub fn session_env(&self) -> Vec<(String, String)> {
        let t = self.session_tmp.to_string_lossy().into_owned();
        vec![
            ("TMPDIR".into(), t.clone()),
            ("CLAUDE_CODE_TMPDIR".into(), t),
        ]
    }

    /// Fill [`AgentProfile::setid_denied`] with every setuid or setgid file under
    /// the exec roots, and refuse a named executable that is setid.
    pub fn deny_setid_executables(&mut self) -> Result<(), SetidScanError> {
        for e in &self.executables {
            let meta = fs::metadata(e).map_err(|err| SetidScanError::Io(e.clone(), err))?;
            if meta.permissions().mode() & 0o6000 != 0 {
                return Err(SetidScanError::Profile(ProfileError::SetidExecutable(
                    e.clone(),
                )));
            }
        }
        self.setid_denied = find_setid_executables(&self.exec_roots)?;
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
            "(allow user-preference-read)".into(),
            "(allow ipc-posix-shm)".into(),
            "(allow ipc-posix-sem)".into(),
            "(allow iokit-get-properties)".into(),
            "(allow file-ioctl (literal \"/dev/null\") (literal \"/dev/tty\"))".into(),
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
                ("CLAUDE_CODE_TMPDIR".into(), "/work/tmp-s1".into())
            ]
        );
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
        p.protected.push("/private/etc/mitzo".into());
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
        let mut p = base();
        p.exec_roots = vec![d.clone()];
        p.executables = vec![d.join("sg")];
        assert!(matches!(
            p.deny_setid_executables(),
            Err(SetidScanError::Profile(ProfileError::SetidExecutable(_)))
        ));
    }
}
