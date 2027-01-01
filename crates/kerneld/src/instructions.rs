//! The texts a session can be opened with, by digest (`docs/kernel.md`,
//! section 4.6, "Session instructions"; `docs/app.md`, section 3.7).
//!
//! An open names its instructions by digest. The kernel records the digest
//! and holds no text, so the launcher asks here for the text it names:
//!
//! - the one fixed line of a chat with a working copy
//!   ([`WORKING_COPY_INSTRUCTIONS`]), which is part of this build;
//! - any other, from the directory `launcher.harness.instructions_dir`, in
//!   the file `<64 hex digits>.txt`. The application writes it there before
//!   the owner's device opens a chat with it.
//!
//! **Who wrote a file does not matter.** It is taken only if its bytes have
//! the digest the open named, and the owner's device named it. So nothing a
//! program puts in the directory changes what a session is told.
//!
//! **A digest with no text here fails the launch.** The log would say that
//! the session was told something it was not.
//!
//! A session's every launch names the digest of its open, so its file has to
//! stay for as long as the session may be opened again.

use std::io::Read;
use std::path::{Path, PathBuf};

use mitzo_kernel::record::Digest;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;

use crate::session::WORKING_COPY_INSTRUCTIONS;

/// The most bytes a text may have. The harness gets it as one argument, and
/// Linux takes none of 128 KiB or more.
pub const MAX_BYTES: u64 = 100_000;

/// Where the texts are.
#[derive(Debug, Clone, Default)]
pub struct Texts {
    dir: Option<PathBuf>,
}

/// The name of the file that holds the text `named`.
pub fn file_name(named: &Digest) -> String {
    let hex: String = named.0.iter().map(|b| format!("{b:02x}")).collect();
    format!("{hex}.txt")
}

impl Texts {
    /// The texts in `dir`, or the fixed one alone. The directory need not
    /// exist yet.
    pub fn new(dir: Option<&Path>) -> Result<Self, String> {
        if let Some(d) = dir
            && !d.is_absolute()
        {
            return Err("launcher.harness.instructions_dir must be absolute".into());
        }
        Ok(Texts {
            dir: dir.map(Path::to_owned),
        })
    }

    /// The text whose digest is `named`, or why there is none. The error is
    /// for the operator.
    pub fn find(&self, named: &Digest) -> Result<String, String> {
        if *named == Digest::of(WORKING_COPY_INSTRUCTIONS.as_bytes()) {
            return Ok(WORKING_COPY_INSTRUCTIONS.to_owned());
        }
        let name = file_name(named);
        let Some(dir) = &self.dir else {
            return Err(format!(
                "no text for {name}: launcher.harness.instructions_dir is not set"
            ));
        };
        let path = dir.join(name);
        let why = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        // NOFOLLOW: a link is refused. NONBLOCK: a pipe does not hold the
        // launch. The opened file is the one checked, so none put in its
        // place meanwhile is read.
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = match rustix::fs::open(path.as_path(), flags, Mode::empty()) {
            Ok(fd) => std::fs::File::from(fd),
            Err(Errno::LOOP) => return Err(why(&"a link, not a regular file")),
            Err(e) => return Err(why(&e)),
        };
        if !file.metadata().map_err(|e| why(&e))?.is_file() {
            return Err(why(&"not a regular file"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| why(&e))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(why(&format!("over {MAX_BYTES} bytes")));
        }
        if Digest::of(&bytes) != *named {
            return Err(why(&"its content has another digest"));
        }
        let text = String::from_utf8(bytes).map_err(|_| why(&"not UTF-8 text"))?;
        if text.contains('\0') {
            return Err(why(&"a NUL character, which no argument can hold"));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(dir: &Path) -> Texts {
        Texts::new(Some(dir)).expect("absolute")
    }

    fn put(dir: &Path, named: &Digest, bytes: &[u8]) {
        std::fs::write(dir.join(file_name(named)), bytes).expect("written");
    }

    #[test]
    fn a_text_is_found_by_its_digest_and_only_by_that() {
        let dir = tempfile::tempdir().expect("tempdir");
        let text = "Keep the lamp lit.\n";
        let named = Digest::of(text.as_bytes());
        let texts = texts(dir.path());
        let none = texts.find(&named).expect_err("not there yet");
        assert!(none.contains(&file_name(&named)), "{none}");

        // Written while the daemon runs, it is there for the next launch.
        put(dir.path(), &named, text.as_bytes());
        assert_eq!(texts.find(&named).as_deref(), Ok(text));

        put(dir.path(), &named, b"Put it out.\n");
        let why = texts.find(&named).expect_err("another text");
        assert!(why.contains("another digest"), "{why}");
    }

    #[test]
    fn what_cannot_be_an_argument_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let most = usize::try_from(MAX_BYTES).expect("fits");
        for (bytes, why) in [
            (vec![b'x'; most + 1], "over 100000 bytes"),
            (b"a\0b".to_vec(), "NUL"),
            (vec![0xff], "not UTF-8"),
        ] {
            let named = Digest::of(&bytes);
            put(dir.path(), &named, &bytes);
            let said = texts(dir.path()).find(&named).expect_err(why);
            assert!(said.contains(why), "{said}");
        }
        let largest = vec![b'x'; most];
        let named = Digest::of(&largest);
        put(dir.path(), &named, &largest);
        texts(dir.path()).find(&named).expect("taken");
    }

    #[test]
    fn a_link_is_not_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let named = Digest::of(b"elsewhere");
        let real = dir.path().join("real");
        std::fs::write(&real, b"elsewhere").expect("written");
        std::os::unix::fs::symlink(real, dir.path().join(file_name(&named))).expect("linked");
        let why = texts(dir.path()).find(&named).expect_err("a link");
        assert!(why.contains("a link, not a regular file"), "{why}");
    }

    /// Opening a pipe for reading waits for a writer, unless told not to.
    #[test]
    fn a_pipe_is_refused_and_does_not_hold_the_launch() {
        let dir = tempfile::tempdir().expect("tempdir");
        let named = Digest::of(b"from a pipe");
        let made = std::process::Command::new("mkfifo")
            .arg(dir.path().join(file_name(&named)))
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
        let why = texts(dir.path()).find(&named).expect_err("a pipe");
        assert!(why.contains("not a regular file"), "{why}");
    }

    #[test]
    fn with_no_directory_there_is_the_fixed_line_alone() {
        let texts = Texts::new(None).expect("made");
        let fixed = Digest::of(WORKING_COPY_INSTRUCTIONS.as_bytes());
        assert_eq!(texts.find(&fixed).as_deref(), Ok(WORKING_COPY_INSTRUCTIONS));
        let why = texts.find(&Digest::of(b"other")).expect_err("none");
        assert!(why.contains("instructions_dir is not set"), "{why}");
        assert!(Texts::new(Some(Path::new("texts"))).is_err(), "relative");
    }
}
