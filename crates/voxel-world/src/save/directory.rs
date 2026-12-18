//! No-follow checks and parent-relative operations for managed checkpoint trees.

use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use rustix::fs::{self as unix, AtFlags, Mode, OFlags};
#[cfg(not(unix))]
use std::fs;

use super::{RegionStore, SaveError};

/// Preserve inherited player paths and observe hard-link changes during successful cleanup.
#[derive(Default)]
pub(super) struct Cleanup<'a> {
    pub(super) keep: HashSet<PathBuf>,
    pub(super) regions: Option<&'a RegionStore>,
}

/// Keep the failing component and I/O kind when directory-relative syscalls fail.
fn access_error(path: &Path, error: impl Into<io::Error>) -> io::Error {
    let error = error.into();
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

/// Open a regular file without following a last-minute link or blocking on a FIFO.
pub(super) fn open_regular(path: &Path) -> Result<File, SaveError> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(not(unix))]
    Kind::File.present(path)?;
    let file = options
        .open(path)
        .map_err(|error| access_error(path, error))?;
    if !file.metadata()?.is_file() {
        return Err(Kind::File.mismatch(path, false));
    }
    Ok(file)
}

/// Read JSON metadata through the no-follow handle rather than reopening a checked path.
pub(super) fn read_regular(path: &Path) -> Result<Vec<u8>, SaveError> {
    let mut file = open_regular(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Only real directories and regular files belong to the managed layout.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Kind {
    Directory,
    File,
}

impl Kind {
    /// Distinguish a missing entry from a dangling link without opening its target.
    fn inspect(
        self,
        path: &Path,
    ) -> Result<Option<std::fs::Metadata>, SaveError> {
        let metadata = match path.symlink_metadata() {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            },
            Err(error) => {
                return Err(SaveError::Corrupt(format!(
                    "cannot inspect {}: {error}",
                    path.display()
                )));
            },
        };
        // Junctions and other Windows reparse points can also redirect a traversal.
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(self.mismatch(path, true));
            }
        }
        if !(match self {
            Self::Directory => metadata.is_dir(),
            Self::File => metadata.is_file(),
        }) {
            return Err(self.mismatch(path, metadata.is_symlink()));
        }
        Ok(Some(metadata))
    }

    /// Accept an absent optional entry but reject every incorrect type.
    pub(super) fn present(self, path: &Path) -> Result<bool, SaveError> {
        Ok(self.inspect(path)?.is_some())
    }

    /// Report the expected type and the exact component that would redirect the operation.
    fn mismatch(self, path: &Path, link: bool) -> SaveError {
        let expected = if self == Self::Directory {
            "directory"
        } else {
            "regular file"
        };
        let found = if link {
            "symbolic link"
        } else {
            "wrong file type"
        };
        SaveError::Corrupt(format!(
            "expected {expected} at {}, found {found}",
            path.display()
        ))
    }

    /// Require a referenced entry, unlike optional staging and loose-world paths.
    pub(super) fn require(
        self,
        path: &Path,
    ) -> Result<std::fs::Metadata, SaveError> {
        self.inspect(path)?.ok_or_else(|| {
            SaveError::Corrupt(format!("missing {}", path.display()))
        })
    }
}

/// Pin each parent before descending or unlinking, so replacing its name cannot redirect cleanup.
pub(super) struct Directory {
    pub(super) path: PathBuf,
    #[cfg(unix)]
    pub(super) handle: File,
}

impl Directory {
    #[cfg(unix)]
    const FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);

    /// Open an already checked root, rejecting a last-minute swap of the directory itself.
    pub(super) fn open(path: &Path) -> Result<Self, SaveError> {
        Kind::Directory.require(path)?;
        #[cfg(unix)]
        let handle = File::from(
            unix::open(path, Self::FLAGS, Mode::empty())
                .map_err(|error| access_error(path, error))?,
        );
        Ok(Self {
            path: path.to_owned(),
            #[cfg(unix)]
            handle,
        })
    }

    /// Enter one component at a time, never following a directory link inherited from a save.
    pub(super) fn child(&self, name: &OsStr) -> Result<Self, SaveError> {
        let path = self.path.join(name);
        Kind::Directory.require(&path)?;
        #[cfg(unix)]
        let handle = File::from(
            unix::openat(&self.handle, name, Self::FLAGS, Mode::empty())
                .map_err(|error| access_error(&path, error))?,
        );
        Ok(Self {
            path,
            #[cfg(unix)]
            handle,
        })
    }

    /// Create a fresh child without accepting an existing link or reusing a racing directory.
    pub(super) fn create(&self, name: &OsStr) -> Result<Self, SaveError> {
        #[cfg(unix)]
        unix::mkdirat(&self.handle, name, Mode::from_raw_mode(0o777))
            .map_err(io::Error::from)?;
        #[cfg(not(unix))]
        fs::create_dir(self.path.join(name))?;
        self.child(name)
    }

    /// Take a directory listing before changing any entries in it.
    pub(super) fn names(&self) -> io::Result<Vec<OsString>> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let mut names = Vec::new();
            for entry in unix::Dir::read_from(&self.handle)
                .map_err(|error| access_error(&self.path, error))?
            {
                let entry =
                    entry.map_err(|error| access_error(&self.path, error))?;
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if name != "." && name != ".." {
                    names.push(name.to_owned());
                }
            }
            Ok(names)
        }
        #[cfg(not(unix))]
        fs::read_dir(&self.path)
            .map_err(|error| access_error(&self.path, error))?
            .map(|entry| {
                entry
                    .map(|entry| entry.file_name())
                    .map_err(|error| access_error(&self.path, error))
            })
            .collect()
    }

    /// Preflight a managed tree, or prune it after preflight while preserving named records.
    /// Only generation roots may contain child directories, so recursion is bounded.
    pub(super) fn visit(
        &self,
        generation: bool,
        cleanup: Option<&Cleanup<'_>>,
    ) -> Result<(), SaveError> {
        for name in self.names()? {
            let path = self.path.join(&name);
            let kind = if generation && (name == "regions" || name == "players")
            {
                self.child(&name)?.visit(false, cleanup)?;
                Kind::Directory
            } else {
                Kind::File.require(&path)?;
                Kind::File
            };
            if let Some(cleanup) = cleanup
                && !cleanup.keep.contains(&path)
            {
                if kind == Kind::File
                    && let Some(regions) = cleanup.regions
                {
                    regions.unlink(self, &name)?;
                } else {
                    self.remove(&name, kind)?;
                }
            }
        }
        Ok(())
    }

    /// Discard an obsolete generation or working copy only after validating its entire tree.
    pub(super) fn discard(
        &self,
        name: &OsStr,
        generation: bool,
        cleanup: &Cleanup<'_>,
    ) -> Result<(), SaveError> {
        let child = self.child(name)?;
        child.visit(generation, None)?;
        child.visit(generation, Some(cleanup))?;
        if !cleanup.keep.contains(&child.path) {
            self.remove(name, Kind::Directory)?;
        }
        Ok(())
    }

    /// Pin a regular child for pre- and post-link file identity checks.
    pub(super) fn file(&self, name: &OsStr) -> Result<File, SaveError> {
        // Preserve a clear type error on known aliases before the no-follow open.
        Kind::File.require(&self.path.join(name))?;
        #[cfg(unix)]
        {
            let flags = OFlags::RDONLY
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC;
            let file = File::from(
                unix::openat(&self.handle, name, flags, Mode::empty())
                    .map_err(|error| {
                        access_error(&self.path.join(name), error)
                    })?,
            );
            if !file.metadata()?.is_file() {
                return Err(Kind::File.mismatch(&self.path.join(name), false));
            }
            Ok(file)
        }
        #[cfg(not(unix))]
        open_regular(&self.path.join(name))
    }

    /// Acquire the exclusive writer lock through this directory without truncating a link.
    pub(super) fn lock(&self) -> Result<File, SaveError> {
        let path = self.path.join("writer.lock");
        Kind::File.present(&path)?;
        #[cfg(unix)]
        let lock = File::from(
            unix::openat(
                &self.handle,
                "writer.lock",
                OFlags::WRONLY
                    | OFlags::CREATE
                    | OFlags::CLOEXEC
                    | OFlags::NOFOLLOW
                    | OFlags::NONBLOCK,
                Mode::from_raw_mode(0o666),
            )
            .map_err(io::Error::from)?,
        );
        #[cfg(not(unix))]
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        if !lock.metadata()?.is_file() {
            return Err(Kind::File.mismatch(&path, false));
        }
        lock.try_lock().map_err(io::Error::from)?;
        Ok(lock)
    }

    /// Link a plain source into a fresh directory without following a substituted source link.
    pub(super) fn link(
        &self,
        name: &OsStr,
        destination: &Self,
    ) -> Result<(), SaveError> {
        Kind::File.require(&self.path.join(name))?;
        #[cfg(unix)]
        unix::linkat(
            &self.handle,
            name,
            &destination.handle,
            name,
            AtFlags::empty(),
        )
        .map_err(io::Error::from)?;
        #[cfg(not(unix))]
        fs::hard_link(self.path.join(name), destination.path.join(name))?;
        Kind::File.require(&destination.path.join(name))?;
        Ok(())
    }

    /// Unlink exactly one checked child. Never let a recursive path lookup choose its parent.
    pub(super) fn remove(
        &self,
        name: &OsStr,
        kind: Kind,
    ) -> Result<(), SaveError> {
        let path = self.path.join(name);
        #[cfg(unix)]
        {
            let stat =
                unix::statat(&self.handle, name, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(io::Error::from)?;
            let actual = unix::FileType::from_raw_mode(stat.st_mode);
            let (expected, flags) = match kind {
                Kind::Directory => {
                    (unix::FileType::Directory, AtFlags::REMOVEDIR)
                },
                Kind::File => (unix::FileType::RegularFile, AtFlags::empty()),
            };
            if actual != expected {
                return Err(
                    kind.mismatch(&path, actual == unix::FileType::Symlink)
                );
            }
            unix::unlinkat(&self.handle, name, flags)
                .map_err(io::Error::from)?;
        }
        #[cfg(not(unix))]
        {
            kind.require(&path)?;
            match kind {
                Kind::Directory => fs::remove_dir(path)?,
                Kind::File => fs::remove_file(path)?,
            }
        }
        Ok(())
    }

    /// Atomically replace JSON using the same pinned parent that will be synced.
    pub(super) fn replace(
        &self,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), SaveError> {
        self.replace_with(name.as_ref(), |file| Ok(file.write_all(bytes)?))
    }

    /// Write to a new inode, so even a hard-linked temporary cannot truncate a saved file.
    pub(super) fn replace_with(
        &self,
        name: &OsStr,
        write: impl FnOnce(&mut File) -> Result<(), SaveError>,
    ) -> Result<(), SaveError> {
        let mut temporary = name.to_owned();
        temporary.push(".tmp");
        Kind::File.present(&self.path.join(name))?;
        if Kind::File.present(&self.path.join(&temporary))? {
            self.remove(&temporary, Kind::File)?;
        }
        #[cfg(unix)]
        let mut file = File::from(
            unix::openat(
                &self.handle,
                &temporary,
                OFlags::WRONLY
                    | OFlags::CREATE
                    | OFlags::EXCL
                    | OFlags::CLOEXEC
                    | OFlags::NOFOLLOW,
                Mode::from_raw_mode(0o666),
            )
            .map_err(io::Error::from)?,
        );
        #[cfg(not(unix))]
        let mut file = File::create_new(self.path.join(&temporary))?;
        write(&mut file)?;
        file.sync_all()?;
        // Do not acknowledge or redirect an in-flight swap of either filename.
        Kind::File.require(&self.path.join(&temporary))?;
        Kind::File.present(&self.path.join(name))?;
        #[cfg(unix)]
        unix::renameat(&self.handle, &temporary, &self.handle, name)
            .map_err(io::Error::from)?;
        #[cfg(not(unix))]
        fs::rename(self.path.join(temporary), self.path.join(name))?;
        Ok(())
    }

    /// Sync the same directory in which the snapshot links were installed.
    pub(super) fn sync(&self) -> io::Result<()> {
        #[cfg(unix)]
        return self.handle.sync_all();
        #[cfg(not(unix))]
        File::open(&self.path)?.sync_all()
    }
}
