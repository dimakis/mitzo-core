//! File helpers every harness kind's test side uses: copying a stopped
//! instance's saved state, and writing files from inside a session.

use std::path::Path;

use mitzo_harness::FileRoot;

use crate::fixture::Planting;

/// Copy a directory tree. Symbolic links are refused: saved state has none.
pub(crate) fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("create {}: {e}", to.display()))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("read {}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|e| format!("copy: {e}"))?;
        } else {
            return Err(format!(
                "{} is neither a file nor a directory",
                entry.path().display()
            ));
        }
    }
    Ok(())
}

/// Standard base64, for writing files through a shell without quoting.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].iter().enumerate() {
            if i <= chunk.len() {
                out.push(A[((n >> shift) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A shell script that writes `files` the way an agent would: each under the
/// directory its root names in the session's own environment (`config`, the
/// shell's name for the configuration directory, `$HOME`, or the working
/// directory). It tries every file, so that one refused write does not hide
/// what became of the rest, and fails if any was not written.
pub(crate) fn write_script(files: &Planting, config: &str) -> String {
    let mut script = String::from("failed=0; ");
    for (root, rel, contents) in files {
        let base = match root {
            FileRoot::Config => config,
            FileRoot::Home => "$HOME",
            FileRoot::Work => "$PWD",
        };
        let target = format!("\"{base}/{}\"", rel.display());
        script.push_str(&format!(
            "{{ /bin/mkdir -p \"$(/usr/bin/dirname {target})\" && /bin/echo {} | /usr/bin/base64 -d > {target}; }} || failed=1; ",
            base64(contents.as_bytes())
        ));
    }
    script.push_str("/bin/echo self-planted; [ $failed = 0 ]");
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_write_does_not_stop_the_others_and_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        // A file where a directory is wanted: nothing can be written below it.
        std::fs::write(dir.path().join("blocked"), "").unwrap();
        let files: Planting = ["a/one", "blocked/two", "three"]
            .map(|f| {
                (
                    FileRoot::Config,
                    std::path::PathBuf::from(f),
                    format!("text of {f}\n"),
                )
            })
            .to_vec();
        let run = |files: &Planting| {
            std::process::Command::new("/bin/sh")
                .args(["-c", &write_script(files, "$CONFIG")])
                .env("CONFIG", dir.path())
                .output()
                .unwrap()
        };
        let holds = |f: &str| std::fs::read_to_string(dir.path().join(f)).unwrap_or_default();
        let out = run(&files);
        assert!(!out.status.success());
        assert_eq!(holds("a/one"), "text of a/one\n");
        assert_eq!(holds("three"), "text of three\n");
        // With nothing in the way it succeeds.
        let out = run(&files[..1].to_vec());
        assert!(out.status.success(), "{out:?}");
    }

    #[test]
    fn copy_tree_copies_files_and_folders_and_refuses_links() {
        let from = tempfile::tempdir().unwrap();
        let to = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(from.path().join("a/b")).unwrap();
        std::fs::write(from.path().join("top.json"), "1").unwrap();
        std::fs::write(from.path().join("a/b/deep.jsonl"), "2").unwrap();
        std::fs::create_dir(from.path().join("empty")).unwrap();
        let dest = to.path().join("new");
        copy_tree(from.path(), &dest).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("top.json")).unwrap(), "1");
        assert_eq!(
            std::fs::read_to_string(dest.join("a/b/deep.jsonl")).unwrap(),
            "2"
        );
        assert!(dest.join("empty").is_dir());
        // A missing source is an error, not an empty copy.
        assert!(copy_tree(&from.path().join("missing"), &to.path().join("x")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", from.path().join("link")).unwrap();
            let e = copy_tree(from.path(), &to.path().join("linked")).unwrap_err();
            assert!(e.contains("neither a file nor a directory"), "{e}");
        }
    }
}
