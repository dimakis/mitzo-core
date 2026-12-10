//! The directory seam: named devices and the namespace operations a store of
//! generations needs.
//!
//! Like [`StorageDevice`], this is the judge's injection point. Creating,
//! renaming and removing a name are durable only after [`Storage::sync`]
//! returns `Ok`; a power cut may undo any of them that were not synced.

use std::io;

use crate::device::StorageDevice;

/// A directory of named devices.
pub trait Storage {
    /// The device type it hands out.
    type Device: StorageDevice;
    /// Every name present, in no particular order.
    fn list(&mut self) -> io::Result<Vec<String>>;
    /// Create a new, empty device, refusing an existing name.
    fn create(&mut self, name: &str) -> io::Result<Self::Device>;
    /// Open an existing device for reading and writing.
    fn open(&mut self, name: &str) -> io::Result<Self::Device>;
    /// Open an existing device for reading only.
    fn open_read_only(&mut self, name: &str) -> io::Result<Self::Device>;
    /// Rename `from` to `to`, replacing nothing: `to` must not exist.
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;
    /// Remove a name.
    fn remove(&mut self, name: &str) -> io::Result<()>;
    /// Make every earlier create, rename and remove durable.
    fn sync(&mut self) -> io::Result<()>;
}

#[cfg(unix)]
pub use file::FileStorage;

#[cfg(unix)]
mod file {
    use std::fs::File;
    use std::io;
    use std::path::{Path, PathBuf};

    use super::Storage;
    use crate::device::FileDevice;

    /// The production storage: one directory.
    #[derive(Debug, Clone)]
    pub struct FileStorage {
        dir: PathBuf,
    }

    impl FileStorage {
        /// Use `dir`, which must exist.
        pub fn new(dir: impl Into<PathBuf>) -> Self {
            Self { dir: dir.into() }
        }

        /// The directory.
        pub fn dir(&self) -> &Path {
            &self.dir
        }

        fn path(&self, name: &str) -> io::Result<PathBuf> {
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "storage names are single path components",
                ));
            }
            Ok(self.dir.join(name))
        }
    }

    impl Storage for FileStorage {
        type Device = FileDevice;

        fn list(&mut self) -> io::Result<Vec<String>> {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(&self.dir)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    match entry.file_name().into_string() {
                        Ok(n) => names.push(n),
                        // Not one of ours: generation names are ASCII.
                        Err(_) => continue,
                    }
                }
            }
            Ok(names)
        }

        fn create(&mut self, name: &str) -> io::Result<FileDevice> {
            FileDevice::create_new(&self.path(name)?)
        }

        fn open(&mut self, name: &str) -> io::Result<FileDevice> {
            FileDevice::open(&self.path(name)?)
        }

        fn open_read_only(&mut self, name: &str) -> io::Result<FileDevice> {
            FileDevice::open_read_only(&self.path(name)?)
        }

        /// Refuses an existing target atomically: the new name is made with
        /// `link(2)`, which fails with `AlreadyExists` rather than replace,
        /// and only then is the old name removed. A crash between the two
        /// leaves both names on the same file; for a store that means a
        /// committed generation plus a leftover `.tmp`, which open removes.
        fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
            let from = self.path(from)?;
            std::fs::hard_link(&from, self.path(to)?)?;
            std::fs::remove_file(from)
        }

        fn remove(&mut self, name: &str) -> io::Result<()> {
            std::fs::remove_file(self.path(name)?)
        }

        fn sync(&mut self) -> io::Result<()> {
            File::open(&self.dir)?.sync_all()
        }
    }
}
