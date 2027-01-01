//! Which commits a session's working copy pushed to a branch.
//!
//! The copy is the agent's to write, so git never runs in it, and nothing in
//! it is believed further than this: git keeps a log of each branch it knows
//! of on a remote, and a line there says "update by push" for a push and
//! something else for a fetch. An agent can write such a line by hand. What
//! that gets it is news of a pull request in a repository it works in.
//!
//! Every directory and file is opened without following a link, and only so
//! much of each is read. Something that is not what git makes counts as not
//! there.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use rustix::fs::{CWD, Dir, Mode, OFlags, openat};
use rustix::io::Errno;

use super::github::is_commit;

/// How many entries of the directory of remotes are looked at.
const REMOTES_MAX: usize = 16;

/// How much of a log is read, from its end.
pub(crate) const LOG_MAX: u64 = 64 << 10;

/// The newest commit that `copy` pushed to `branch`, for each remote it
/// pushed it to.
pub(crate) fn last_pushes(copy: &Path, branch: &str) -> Result<Vec<String>, String> {
    let parts: Vec<&str> = branch.split('/').collect();
    if branch.contains('\0') || parts.iter().any(|p| matches!(*p, "" | "." | "..")) {
        return Ok(Vec::new());
    }
    look(copy, &parts).map_err(|e| format!("look for pushes in {}: {e}", copy.display()))
}

fn look(copy: &Path, branch: &[&str]) -> std::io::Result<Vec<String>> {
    let Some(copy) = open(CWD, copy.as_os_str().as_bytes(), OFlags::DIRECTORY)? else {
        return Ok(Vec::new());
    };
    let Some(remotes) = walk(copy, &[".git", "logs", "refs", "remotes"])? else {
        return Ok(Vec::new());
    };
    let (last, before) = branch.split_last().expect("a split has a part");
    let mut pushed = Vec::new();
    // Two more, for the directory itself and the one above it.
    for entry in Dir::read_from(&remotes)?.take(REMOTES_MAX + 2) {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let Some(remote) = open(&remotes, name, OFlags::DIRECTORY)? else {
            continue;
        };
        let Some(dir) = walk(remote, before)? else {
            continue;
        };
        if let Some(log) = open(&dir, last.as_bytes(), OFlags::empty())? {
            pushed.extend(newest_push(File::from(log))?);
        }
    }
    Ok(pushed)
}

/// The directory at `path` under `dir`, or `None` if there is none.
fn walk(mut dir: OwnedFd, path: &[&str]) -> std::io::Result<Option<OwnedFd>> {
    for name in path {
        match open(&dir, name.as_bytes(), OFlags::DIRECTORY)? {
            Some(next) => dir = next,
            None => return Ok(None),
        }
    }
    Ok(Some(dir))
}

/// Opens `name` in `dir`, or gives `None` if it is not there or is a link, or
/// is not a directory where one is asked for.
fn open(dir: impl AsFd, name: &[u8], kind: OFlags) -> std::io::Result<Option<OwnedFd>> {
    // NONBLOCK: a pipe does not hold the open. Its type is refused later.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | kind;
    match openat(dir, name, flags, Mode::empty()) {
        Ok(opened) => Ok(Some(opened)),
        Err(
            Errno::NOENT
            | Errno::NOTDIR
            | Errno::LOOP
            | Errno::NAMETOOLONG
            | Errno::NXIO
            | Errno::OPNOTSUPP,
        ) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The commit of the newest push in a branch's log.
fn newest_push(mut log: File) -> std::io::Result<Option<String>> {
    let meta = log.metadata()?;
    if !meta.is_file() {
        return Ok(None);
    }
    let skipped = meta.len().saturating_sub(LOG_MAX);
    log.seek(SeekFrom::Start(skipped))?;
    let mut end = Vec::new();
    log.take(LOG_MAX).read_to_end(&mut end)?;
    let text = String::from_utf8_lossy(&end);
    // The first line that was read may have lost its beginning.
    let whole = text.lines().skip(usize::from(skipped > 0));
    Ok(whole.filter_map(pushed_by).last().map(str::to_owned))
}

/// The commit that a line of a log says was pushed. The line is the old
/// commit, the new one, who and when, a tab, and what was done.
fn pushed_by(line: &str) -> Option<&str> {
    let (moved, what) = line.split_once('\t')?;
    let new = moved.split(' ').nth(1)?;
    (what == "update by push" && is_commit(new)).then_some(new)
}
