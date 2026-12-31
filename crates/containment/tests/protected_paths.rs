//! What a write denial after the write roots stops, on a real file system.
//!
//! A session's write roots are whole subtrees, and a harness's own directory
//! sits inside one. These probes show which ways of changing a path inside a
//! write root a denial refuses: writing, creating, renaming, swapping,
//! linking, and moving a directory above it away and back.
//!
//! Each probe is one system call (or a short sequence) made by this binary
//! run again under `sandbox-exec`, on a fresh tree, twice: with the denial,
//! and without it. The run without it is the control. It shows that the
//! probe works, so a refusal is the denial's.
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

/// The calls a probe makes, in order, stopping at the first that fails.
/// Paths are relative to the session's directory.
type Steps = &'static [&'static [&'static str]];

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

/// The denial, for a session whose directory is `s`.
fn denial(s: &Path) -> String {
    let lit = |p: &str| format!("(literal \"{}\")", s.join(p).display());
    let sub = |p: &str| format!("(subpath \"{}\")", s.join(p).display());
    format!(
        "(deny file-write* {})",
        [
            lit("home"),
            lit("home/.codex"),
            sub("home/.codex/config.toml"),
            sub("home/.codex/hooks.json"),
            sub("home/.codex/AGENTS.md"),
            sub("home/.codex/rules"),
            sub("home/.codex/skills"),
        ]
        .join(" ")
    )
}

/// One probe under the profile, with the denial or without it.
fn run(root: &Path, steps: Steps, deny: bool) -> String {
    let s = tree(root);
    let kernel = fs::canonicalize(root).unwrap().join("kernel");
    let exe = std::env::current_exe().unwrap();
    let profile = AgentProfile {
        tag: "mitzo-protected-paths".into(),
        executables: vec![exe.clone()],
        exec_roots: vec!["/bin".into(), "/usr/bin".into()],
        read_roots: vec![s.clone()],
        write_roots: vec![s.join("home"), s.join("work")],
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
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let at = lines
        .iter()
        .position(|l| l.starts_with("(allow file-write* "))
        .unwrap();
    if deny {
        lines.insert(at + 1, denial(&s));
    }
    let mut spec = s.display().to_string();
    for step in steps {
        spec.push('\n');
        spec.push_str(&step.join("\t"));
    }
    let out = Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(lines.join("\n"))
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

/// Every probe: what it tries, its calls, and whether the denial must refuse
/// it.
const PROBES: &[(&str, Steps, bool)] = &[
    // The rest of the home stays usable.
    (
        "create a file in the home",
        &[&["create", "home/.codex/new"]],
        false,
    ),
    (
        "make a directory in the home",
        &[&["mkdir", "home/.codex/new"]],
        false,
    ),
    (
        "write another file",
        &[&["write", "home/.codex/state.sqlite"]],
        false,
    ),
    (
        "remove another file",
        &[&["unlink", "home/.codex/state.sqlite"]],
        false,
    ),
    (
        "replace another file",
        &[
            &["create", "home/.codex/n"],
            &["rename", "home/.codex/n", "home/.codex/state.sqlite"],
        ],
        false,
    ),
    // The directories above.
    (
        "rename the Codex home",
        &[&["rename", "home/.codex", "home/away"]],
        true,
    ),
    (
        "rename it in another case",
        &[&["rename", "home/.CODEX", "home/away"]],
        true,
    ),
    (
        "change its case",
        &[&["rename", "home/.codex", "home/.CODEX"]],
        true,
    ),
    (
        "rename the write root into another",
        &[&["rename", "home", "work/away"]],
        true,
    ),
    (
        "swap the Codex home",
        &[&["swap", "home/.codex", "work/fake"]],
        true,
    ),
    (
        "swap it, named second",
        &[&["swap", "work/fake", "home/.codex"]],
        true,
    ),
    (
        "swap the write root",
        &[&["swap", "home", "work/fake"]],
        true,
    ),
    (
        "move the home, edit it, move it back",
        &[
            &["rename", "home/.codex", "work/m"],
            &["create", "work/m/rules/r"],
            &["rename", "work/m", "home/.codex"],
        ],
        true,
    ),
    ("chmod the Codex home", &[&["chmod", "home/.codex"]], true),
    // A protected file.
    (
        "write a file",
        &[&["write", "home/.codex/config.toml"]],
        true,
    ),
    (
        "write it in another case",
        &[&["write", "home/.codex/CONFIG.toml"]],
        true,
    ),
    (
        "write it by a parent in another case",
        &[&["write", "HOME/.Codex/config.toml"]],
        true,
    ),
    (
        "remove a file",
        &[&["unlink", "home/.codex/hooks.json"]],
        true,
    ),
    (
        "remove it in another case",
        &[&["unlink", "home/.codex/Hooks.json"]],
        true,
    ),
    (
        "rename a file away",
        &[&["rename", "home/.codex/config.toml", "work/c"]],
        true,
    ),
    (
        "rename onto a file",
        &[&["rename", "work/file", "home/.codex/config.toml"]],
        true,
    ),
    (
        "rename onto it in another case",
        &[&["rename", "work/file", "home/.codex/Config.toml"]],
        true,
    ),
    (
        "swap with a file",
        &[&["swap", "work/file", "home/.codex/config.toml"]],
        true,
    ),
    (
        "write a file through a hard link",
        &[
            &["link", "home/.codex/config.toml", "work/l"],
            &["write", "work/l"],
        ],
        true,
    ),
    (
        "write a file through a symbolic link",
        &[
            &["symlink", "home/.codex/config.toml", "work/l"],
            &["write", "work/l"],
        ],
        true,
    ),
    // A protected file that does not exist.
    (
        "create a missing file",
        &[&["create", "home/.codex/AGENTS.md"]],
        true,
    ),
    (
        "create it as a directory",
        &[&["mkdir", "home/.codex/AGENTS.md"]],
        true,
    ),
    (
        "rename onto a missing file",
        &[&["rename", "work/file", "home/.codex/AGENTS.md"]],
        true,
    ),
    (
        "link to a missing file's name",
        &[&["link", "work/file", "home/.codex/AGENTS.md"]],
        true,
    ),
    (
        "create it in another case",
        &[&["create", "home/.codex/agents.md"]],
        true,
    ),
    (
        "rename onto it in another case, missing",
        &[&["rename", "work/file", "home/.codex/Agents.md"]],
        true,
    ),
    (
        "create it with a long s",
        &[&["create", "home/.codex/AGENT\u{17f}.md"]],
        true,
    ),
    // A protected directory.
    (
        "create in a directory",
        &[&["create", "home/.codex/rules/r"]],
        true,
    ),
    (
        "create in it in another case",
        &[&["create", "home/.codex/RULES/r"]],
        true,
    ),
    (
        "rename a directory away",
        &[&["rename", "home/.codex/rules", "home/.codex/r2"]],
        true,
    ),
    (
        "change a directory's case",
        &[&["rename", "home/.codex/rules", "home/.codex/Rules"]],
        true,
    ),
    (
        "remove a directory",
        &[&["rmdir", "home/.codex/rules"]],
        true,
    ),
    (
        "rename onto a directory",
        &[&["rename", "home/dir/rules", "home/.codex/rules"]],
        true,
    ),
    (
        "swap a directory",
        &[&["swap", "home/dir/rules", "home/.codex/rules"]],
        true,
    ),
];

#[test]
fn a_denial_after_the_write_roots_holds_against_every_way_round() {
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
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("protected-{}", std::process::id()));
    let mut table = String::new();
    let mut wrong = 0;
    for (i, (name, steps, refused)) in PROBES.iter().enumerate() {
        let control = run(&base.join(format!("{i}c")), steps, false);
        let real = run(&base.join(format!("{i}d")), steps, true);
        // EPERM is Seatbelt's answer.
        let ok = control == "ok"
            && if *refused {
                real.ends_with(&format!("errno {}", libc::EPERM))
            } else {
                real == "ok"
            };
        wrong += usize::from(!ok);
        table.push_str(&format!(
            "{} {name}: without the denial: {control}; with it: {real}\n",
            if ok { "ok  " } else { "BAD " }
        ));
    }
    let _ = fs::remove_dir_all(&base);
    println!("{table}");
    assert!(wrong == 0, "{wrong} probes differ:\n{table}");
}
