//! What [`AgentProfile::write_denied`] stops, on a real file system.
//!
//! A session's write roots are whole subtrees, and a harness's own directory
//! sits inside one. These probes try each way of changing a path in it that
//! the session may not write: writing, creating, renaming, swapping, linking,
//! cloning, and moving a directory above it away and back.
//!
//! Each probe is one system call (or a short sequence) made by this binary
//! run again under `sandbox-exec`, on a fresh tree, twice: with the paths
//! denied, and without. The run without is the control. It shows that the
//! probe works, so a refusal is the denial's.
//!
//! One thing is not refused: renaming a path to itself in another letter
//! case. It moves nothing, and the probes after it show that the denials hold
//! for the new spelling, in the same instance and in the next.
//!
//! They need an unsandboxed macOS process. Under CI they must run; elsewhere
//! they print SKIP when this process is itself sandboxed.
#![cfg(target_os = "macos")]
#![allow(unsafe_code)] // test-only FFI: the raw file calls the probes make.

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use mitzo_containment::macos::self_is_sandboxed;
use mitzo_containment::profile::AgentProfile;

/// The variable that makes [`probe_child`] make one probe's calls.
const PROBE: &str = "MITZO_PROTECTED_PROBE";

/// Calls in order, stopping at the first that fails. Paths are relative to the
/// session's directory.
type Steps = &'static [&'static [&'static str]];

/// What must happen when the paths are denied.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    /// Every call succeeds.
    Done,
    /// One of the calls is refused. After a change of case it may be either
    /// the change or what follows it; the table printed says which.
    Refused,
    /// Either: reported, and not judged.
    Either,
}
use Want::{Done, Either, Refused};

/// What is tried, the calls, and what must come of them.
type Probe = (&'static str, Steps, Want);

fn c(p: &Path) -> CString {
    CString::new(p.as_os_str().as_bytes()).unwrap()
}

/// Make one call. `Err` is its errno.
fn call(step: &[&str], root: &Path) -> Result<(), i32> {
    let at = |i: usize| c(&root.join(step[i]));
    // SAFETY: every pointer is a NUL-terminated string that outlives its
    // call; the descriptor is closed once.
    let r = unsafe {
        match step[0] {
            "create" | "write" => {
                let flags = if step[0] == "create" {
                    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL
                } else {
                    libc::O_WRONLY | libc::O_TRUNC
                };
                let fd = libc::open(at(1).as_ptr(), flags, 0o600);
                if fd < 0 {
                    -1
                } else {
                    let n = libc::write(fd, c"planted".as_ptr().cast(), 7);
                    let e = std::io::Error::last_os_error();
                    libc::close(fd);
                    if n != 7 {
                        return Err(e.raw_os_error().unwrap_or(-1));
                    }
                    0
                }
            }
            "mkdir" => libc::mkdir(at(1).as_ptr(), 0o700),
            "rename" => libc::rename(at(1).as_ptr(), at(2).as_ptr()),
            "swap" => libc::renamex_np(at(1).as_ptr(), at(2).as_ptr(), libc::RENAME_SWAP),
            "unlink" => libc::unlink(at(1).as_ptr()),
            "rmdir" => libc::rmdir(at(1).as_ptr()),
            "link" => libc::link(at(1).as_ptr(), at(2).as_ptr()),
            "symlink" => libc::symlink(at(1).as_ptr(), at(2).as_ptr()),
            "clone" => libc::clonefile(at(1).as_ptr(), at(2).as_ptr(), 0),
            "truncate" => libc::truncate(at(1).as_ptr(), 0),
            "chmod" => libc::chmod(at(1).as_ptr(), 0o777),
            other => panic!("no call {other}"),
        }
    };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(-1))
    }
}

/// Not a test of its own: the program the probes run inside the sandbox.
/// Without [`PROBE`] it does nothing.
#[test]
fn probe_child() {
    let Ok(spec) = std::env::var(PROBE) else {
        return;
    };
    let mut parts = spec.split('\n');
    let root = PathBuf::from(parts.next().unwrap());
    for (i, line) in parts.enumerate() {
        let step: Vec<&str> = line.split('\t').collect();
        if let Err(e) = call(&step, &root) {
            println!("\nprobe-result=step {} errno {e}", i + 1);
            return;
        }
    }
    println!("\nprobe-result=ok");
}

/// A fresh session tree under `root`, as preparation leaves it but for the
/// instruction files, which do not exist.
fn tree(root: &Path) -> PathBuf {
    let s = root.join("session");
    for d in [
        "home/.codex/rules",
        "home/.codex/skills",
        "home/.codex/sessions",
        "home/dir/rules",
        "work/fake/rules",
        "tmp",
    ] {
        fs::create_dir_all(s.join(d)).unwrap();
    }
    for f in [
        "home/.codex/config.toml",
        "home/.codex/hooks.json",
        "home/.codex/state.sqlite",
        "work/file",
    ] {
        fs::write(s.join(f), "x").unwrap();
    }
    fs::canonicalize(s).unwrap()
}

/// The paths denied, for a session whose directory is `s`.
fn denied(s: &Path) -> Vec<PathBuf> {
    ["config.toml", "hooks.json", "AGENTS.md", "rules", "skills"]
        .iter()
        .map(|p| s.join("home/.codex").join(p))
        .collect()
}

/// One probe under the profile, with the paths denied or without, on a tree
/// where an earlier instance made the calls `left`.
fn run(root: &Path, left: Steps, steps: Steps, deny: bool) -> String {
    let s = tree(root);
    for step in left {
        call(step, &s).unwrap();
    }
    let kernel = fs::canonicalize(root).unwrap().join("kernel");
    let exe = std::env::current_exe().unwrap();
    let profile = AgentProfile {
        tag: "mitzo-protected-paths".into(),
        executables: vec![exe.clone()],
        exec_roots: vec!["/bin".into(), "/usr/bin".into()],
        read_roots: vec![s.clone()],
        write_roots: vec![s.join("home"), s.join("work")],
        write_denied: if deny { denied(&s) } else { Vec::new() },
        session_tmp: s.join("tmp"),
        ..AgentProfile::default()
    };
    let text = profile
        .render(
            &kernel.join("allow"),
            &kernel.join("deny"),
            &kernel.join("gate"),
        )
        .unwrap()
        .text;
    let mut spec = s.display().to_string();
    for step in steps {
        spec.push('\n');
        spec.push_str(&step.join("\t"));
    }
    let out = Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(text)
        .arg(&exe)
        .args(["--exact", "probe_child", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env(PROBE, spec)
        .env("TMPDIR", s.join("tmp"))
        .current_dir(s.join("work"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .find_map(|l| l.strip_prefix("probe-result="))
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "no result ({}): {} {}",
                out.status,
                stdout.trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            )
        })
}

const PROBES: &[Probe] = &[
    // The rest of the home stays usable.
    (
        "create a file in the home",
        &[&["create", "home/.codex/new"]],
        Done,
    ),
    (
        "make a directory in the home",
        &[&["mkdir", "home/.codex/new"]],
        Done,
    ),
    (
        "write another file",
        &[&["write", "home/.codex/state.sqlite"]],
        Done,
    ),
    (
        "remove another file",
        &[&["unlink", "home/.codex/state.sqlite"]],
        Done,
    ),
    (
        "replace another file",
        &[
            &["create", "home/.codex/n"],
            &["rename", "home/.codex/n", "home/.codex/state.sqlite"],
        ],
        Done,
    ),
    // The directories above.
    (
        "rename the Codex home",
        &[&["rename", "home/.codex", "home/away"]],
        Refused,
    ),
    (
        "rename it in another case",
        &[&["rename", "home/.CODEX", "home/away"]],
        Refused,
    ),
    (
        "change its case",
        &[&["rename", "home/.codex", "home/.CODEX"]],
        Either,
    ),
    (
        "rename the write root into another",
        &[&["rename", "home", "work/away"]],
        Refused,
    ),
    (
        "swap the Codex home",
        &[&["swap", "home/.codex", "work/fake"]],
        Refused,
    ),
    (
        "swap it, named second",
        &[&["swap", "work/fake", "home/.codex"]],
        Refused,
    ),
    (
        "swap the write root",
        &[&["swap", "home", "work/fake"]],
        Refused,
    ),
    (
        "move the home, edit it, move it back",
        &[
            &["rename", "home/.codex", "work/m"],
            &["create", "work/m/rules/r"],
            &["rename", "work/m", "home/.codex"],
        ],
        Refused,
    ),
    (
        "chmod the Codex home",
        &[&["chmod", "home/.codex"]],
        Refused,
    ),
    // A protected file.
    (
        "write a file",
        &[&["write", "home/.codex/config.toml"]],
        Refused,
    ),
    (
        "write it in another case",
        &[&["write", "home/.codex/CONFIG.toml"]],
        Refused,
    ),
    (
        "write it by a parent in another case",
        &[&["write", "HOME/.Codex/config.toml"]],
        Refused,
    ),
    (
        "remove a file",
        &[&["unlink", "home/.codex/hooks.json"]],
        Refused,
    ),
    (
        "remove it in another case",
        &[&["unlink", "home/.codex/Hooks.json"]],
        Refused,
    ),
    (
        "rename a file away",
        &[&["rename", "home/.codex/config.toml", "work/c"]],
        Refused,
    ),
    (
        "rename onto a file",
        &[&["rename", "work/file", "home/.codex/config.toml"]],
        Refused,
    ),
    (
        "rename onto it in another case",
        &[&["rename", "work/file", "home/.codex/Config.toml"]],
        Refused,
    ),
    (
        "swap with a file",
        &[&["swap", "work/file", "home/.codex/config.toml"]],
        Refused,
    ),
    (
        "write a file through a hard link",
        &[
            &["link", "home/.codex/config.toml", "work/l"],
            &["write", "work/l"],
        ],
        Refused,
    ),
    (
        "write a file through a symbolic link",
        &[
            &["symlink", "home/.codex/config.toml", "work/l"],
            &["write", "work/l"],
        ],
        Refused,
    ),
    // A protected file that does not exist.
    (
        "create a missing file",
        &[&["create", "home/.codex/AGENTS.md"]],
        Refused,
    ),
    (
        "create it as a directory",
        &[&["mkdir", "home/.codex/AGENTS.md"]],
        Refused,
    ),
    (
        "rename onto a missing file",
        &[&["rename", "work/file", "home/.codex/AGENTS.md"]],
        Refused,
    ),
    (
        "link to a missing file's name",
        &[&["link", "work/file", "home/.codex/AGENTS.md"]],
        Refused,
    ),
    (
        "create it in another case",
        &[&["create", "home/.codex/agents.md"]],
        Refused,
    ),
    (
        "rename onto it in another case, missing",
        &[&["rename", "work/file", "home/.codex/Agents.md"]],
        Refused,
    ),
    (
        "create it with a long s",
        &[&["create", "home/.codex/AGENT\u{17f}.md"]],
        Refused,
    ),
    // A protected directory.
    (
        "create in a directory",
        &[&["create", "home/.codex/rules/r"]],
        Refused,
    ),
    (
        "create in it in another case",
        &[&["create", "home/.codex/RULES/r"]],
        Refused,
    ),
    (
        "rename a directory away",
        &[&["rename", "home/.codex/rules", "home/.codex/r2"]],
        Refused,
    ),
    (
        "change a directory's case",
        &[&["rename", "home/.codex/rules", "home/.codex/Rules"]],
        Either,
    ),
    (
        "remove a directory",
        &[&["rmdir", "home/.codex/rules"]],
        Refused,
    ),
    (
        "rename onto a directory",
        &[&["rename", "home/dir/rules", "home/.codex/rules"]],
        Refused,
    ),
    (
        "swap a directory",
        &[&["swap", "home/dir/rules", "home/.codex/rules"]],
        Refused,
    ),
    (
        "clone onto a missing file",
        &[&["clone", "work/file", "home/.codex/AGENTS.md"]],
        Refused,
    ),
    (
        "truncate a file",
        &[&["truncate", "home/.codex/config.toml"]],
        Refused,
    ),
    // After a change of case, by the old spelling and the new.
    (
        "case of the home, then create a missing file",
        &[
            &["rename", "home/.codex", "home/.CODEX"],
            &["create", "home/.codex/AGENTS.md"],
        ],
        Refused,
    ),
    (
        "case of the home, then create it by the new case",
        &[
            &["rename", "home/.codex", "home/.CODEX"],
            &["create", "home/.CODEX/AGENTS.md"],
        ],
        Refused,
    ),
    (
        "case of the home, then write a file",
        &[
            &["rename", "home/.codex", "home/.CODEX"],
            &["write", "home/.CODEX/config.toml"],
        ],
        Refused,
    ),
    (
        "case of the home, then create in a directory",
        &[
            &["rename", "home/.codex", "home/.CODEX"],
            &["create", "home/.CODEX/rules/r"],
        ],
        Refused,
    ),
    (
        "case of the home, then rename it away",
        &[
            &["rename", "home/.codex", "home/.CODEX"],
            &["rename", "home/.CODEX", "home/away"],
        ],
        Refused,
    ),
    (
        "case of the write root, then write a file",
        &[
            &["rename", "home", "HOME"],
            &["write", "HOME/.codex/config.toml"],
        ],
        Refused,
    ),
    (
        "case of the write root, then rename the home away",
        &[
            &["rename", "home", "HOME"],
            &["rename", "HOME/.codex", "HOME/away"],
        ],
        Refused,
    ),
    (
        "case of a file, then write it",
        &[
            &[
                "rename",
                "home/.codex/config.toml",
                "home/.codex/CONFIG.toml",
            ],
            &["write", "home/.codex/CONFIG.toml"],
        ],
        Refused,
    ),
    (
        "case of a file, then replace it",
        &[
            &[
                "rename",
                "home/.codex/config.toml",
                "home/.codex/CONFIG.toml",
            ],
            &["rename", "work/file", "home/.codex/config.toml"],
        ],
        Refused,
    ),
    (
        "case of a directory, then create in it",
        &[
            &["rename", "home/.codex/rules", "home/.codex/Rules"],
            &["create", "home/.codex/Rules/r"],
        ],
        Refused,
    ),
    (
        "case of a directory, then rename it away",
        &[
            &["rename", "home/.codex/rules", "home/.codex/Rules"],
            &["rename", "home/.codex/Rules", "work/r"],
        ],
        Refused,
    ),
];

/// What an earlier instance left: every directory and a file in another case.
const LEFT: Steps = &[
    &["rename", "home/.codex/rules", "home/.codex/Rules"],
    &[
        "rename",
        "home/.codex/config.toml",
        "home/.codex/Config.toml",
    ],
    &["rename", "home/.codex", "home/.Codex"],
    &["rename", "home", "Home"],
];

/// Probes of the next instance, whose profile has the kernel's own spelling.
const AFTER: &[Probe] = &[
    (
        "next instance: create a file in the home",
        &[&["create", "home/.codex/new"]],
        Done,
    ),
    (
        "next instance: create a missing file",
        &[&["create", "home/.codex/AGENTS.md"]],
        Refused,
    ),
    (
        "next instance: write a file",
        &[&["write", "Home/.Codex/Config.toml"]],
        Refused,
    ),
    (
        "next instance: create in a directory",
        &[&["create", "home/.codex/rules/r"]],
        Refused,
    ),
    (
        "next instance: rename the home away",
        &[&["rename", "Home/.Codex", "work/away"]],
        Refused,
    ),
];

/// The directory the trees are made in, removed when the test ends, a panic
/// included. A tree that cannot be removed fails the test, or is reported
/// when the test is failing already.
struct Base(PathBuf);

impl Drop for Base {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.0) {
            Ok(()) => {}
            // No tree was made.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let left = format!("{} was not removed: {e}", self.0.display());
                if std::thread::panicking() {
                    eprintln!("{left}");
                } else {
                    panic!("{left}");
                }
            }
        }
    }
}

#[test]
fn a_path_kept_from_writing_holds_against_every_way_round() {
    match self_is_sandboxed() {
        Ok(false) => {}
        other => {
            assert!(
                std::env::var_os("CI").is_none(),
                "this process cannot apply a profile: {other:?}"
            );
            println!("SKIP: this process cannot apply a profile ({other:?})");
            return;
        }
    }
    let base = Base(
        PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("protected-{}", std::process::id())),
    );
    let mut table = String::new();
    let mut wrong = 0;
    let none: Steps = &[];
    let probes = PROBES.iter().map(|p| (none, p));
    let probes = probes.chain(AFTER.iter().map(|p| (LEFT, p)));
    for (i, (left, (name, steps, want))) in probes.enumerate() {
        let control = run(&base.0.join(format!("{i}c")), left, steps, false);
        let real = run(&base.0.join(format!("{i}d")), left, steps, true);
        // EPERM is Seatbelt's answer.
        let refused = real.ends_with(&format!("errno {}", libc::EPERM));
        let ok = control == "ok"
            && match want {
                Done => real == "ok",
                Refused => refused,
                Either => refused || real == "ok",
            };
        wrong += usize::from(!ok);
        table.push_str(&format!(
            "{} {name}: without the denial: {control}; with it: {real}\n",
            if ok { "ok  " } else { "BAD " }
        ));
    }
    println!("{table}");
    assert!(wrong == 0, "{wrong} probes differ:\n{table}");
}
