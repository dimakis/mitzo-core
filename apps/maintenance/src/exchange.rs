//! The exchange directory: where a request is left for the session and its
//! reply is found.
//!
//! ```text
//! <root>/requests/<key>.txt   written by this client, atomically
//! <root>/replies/<key>.json   written by the session's model, with its own Write tool
//! ```
//!
//! The root is one of the session's write roots, so in Agent mode the
//! kernel's policy allows the model to read the request and write the reply
//! with no approval and no override (`POL-N-read`, `POL-N-edit-inside`).
//!
//! A request is named by its key, the SHA-256 of its text. The same text is
//! the same request, so a reply found for a key answers that text whichever
//! attempt wrote it.
//!
//! The session can write anything in `replies/`. A reply is read only if it
//! is a regular file (never through a symbolic link), no larger than
//! [`REPLY_LIMIT`], and one JSON object. Anything else is refused with its
//! own reason and never returned.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The largest reply read, in bytes.
pub const REPLY_LIMIT: u64 = 4 << 20;

/// A request's key: the SHA-256 of its text, as 64 lower-case hex digits.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestKey(String);

impl RequestKey {
    /// The key of this request text.
    pub fn of(text: &str) -> Self {
        let d = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
        let mut s = String::with_capacity(64);
        for b in d.as_ref() {
            s.push_str(&format!("{b:02x}"));
        }
        Self(s)
    }

    /// Parses a stored key, checking its form.
    pub fn parse(s: &str) -> Option<Self> {
        (s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Self(s.to_owned()))
    }

    /// The key as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RequestKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why a reply that exists cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadReply {
    /// Not a regular file: a symbolic link, a directory or something else.
    NotAFile,
    /// Larger than [`REPLY_LIMIT`].
    TooLarge,
    /// Not UTF-8 text holding one JSON object.
    NotAnObject,
}

impl BadReply {
    /// A stable code.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotAFile => "reply_not_a_file",
            Self::TooLarge => "reply_too_large",
            Self::NotAnObject => "reply_not_an_object",
        }
    }
}

/// What is found where a reply would be.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// Nothing there yet.
    Nothing,
    /// A usable reply: one JSON object, as the model wrote it.
    Reply(String),
    /// Something that cannot be used.
    Bad(BadReply),
}

/// The exchange directory.
#[derive(Debug, Clone)]
pub struct Exchange {
    root: PathBuf,
}

impl Exchange {
    /// The exchange at `root`, which must be absolute. Its two folders are
    /// made if they are missing.
    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the exchange root must be an absolute path",
            ));
        }
        for dir in ["requests", "replies"] {
            match fs::create_dir(root.join(dir)) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir_all(&root)?;
                    fs::create_dir(root.join(dir))?;
                }
                Err(e) => return Err(e),
            }
        }
        let x = Self { root };
        x.check_dirs()?;
        Ok(x)
    }

    /// The session can write in the exchange, so both folders are checked
    /// to be real folders, never links, before each use.
    fn check_dirs(&self) -> io::Result<()> {
        for dir in ["requests", "replies"] {
            if !fs::symlink_metadata(self.root.join(dir))?
                .file_type()
                .is_dir()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("the exchange's {dir} is not a real folder"),
                ));
            }
        }
        Ok(())
    }

    /// The exchange's root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a request's text is.
    pub fn request_path(&self, key: &RequestKey) -> PathBuf {
        self.root.join("requests").join(format!("{key}.txt"))
    }

    /// Where a request's reply is to be written.
    pub fn reply_path(&self, key: &RequestKey) -> PathBuf {
        self.root.join("replies").join(format!("{key}.json"))
    }

    /// Leaves the request for the session: written to a scratch name, made
    /// durable, then renamed into place, so the session never reads half of
    /// it. Writing the same request again is harmless.
    pub fn write_request(&self, key: &RequestKey, text: &str) -> io::Result<()> {
        self.check_dirs()?;
        let path = self.request_path(key);
        let scratch = path.with_extension("txt.partial");
        // Whatever is at the scratch name (a left-over, or a link someone
        // planted) is removed, and a new file is made there: never opened
        // through a link, never truncating another file.
        match fs::remove_file(&scratch) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&scratch)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&scratch, &path)?;
        File::open(self.root.join("requests"))?.sync_all()
    }

    /// What is where the reply to `key` would be.
    pub fn reply(&self, key: &RequestKey) -> io::Result<Found> {
        self.check_dirs()?;
        let path = self.reply_path(key);
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(e) => return Err(e),
        };
        if !meta.file_type().is_file() {
            return Ok(Found::Bad(BadReply::NotAFile));
        }
        if meta.len() > REPLY_LIMIT {
            return Ok(Found::Bad(BadReply::TooLarge));
        }
        // O_NOFOLLOW: a link swapped in after the check is refused, not read.
        // O_NONBLOCK: a pipe swapped in does not hold the open; the file's
        // type is checked again on the open descriptor below.
        let f = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Ok(Found::Bad(BadReply::NotAFile));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(e) => return Err(e),
        };
        if !f.metadata()?.file_type().is_file() {
            return Ok(Found::Bad(BadReply::NotAFile));
        }
        let mut bytes = Vec::new();
        f.take(REPLY_LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > REPLY_LIMIT {
            return Ok(Found::Bad(BadReply::TooLarge));
        }
        let Ok(text) = String::from_utf8(bytes) else {
            return Ok(Found::Bad(BadReply::NotAnObject));
        };
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(_)) => Ok(Found::Reply(text)),
            _ => Ok(Found::Bad(BadReply::NotAnObject)),
        }
    }
}

/// The turn's input: short, and naming the two files by absolute path. The
/// request's text itself stays in the file.
pub fn instruction(exchange: &Exchange, key: &RequestKey) -> String {
    format!(
        "Maintenance request {key}.\n\
         Read the file {request} and do exactly what it asks.\n\
         Then use your Write tool to write your whole answer, one JSON object \
         and nothing else, to {reply}.\n\
         Write no other file, and run no command.",
        request = exchange.request_path(key).display(),
        reply = exchange.reply_path(key).display(),
    )
}
