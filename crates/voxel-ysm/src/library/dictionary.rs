//! Reading model dictionaries from a real directory, without following links or opening special files.

use std::fs::File;
use std::io::{self, Read as _};
use std::path::{Component, Path};

#[cfg(unix)]
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};

/// The selected language directory, held open across enumeration and reads on Unix.
pub(super) struct DictionaryFolder {
    #[cfg(unix)]
    directory: File,
    #[cfg(not(unix))]
    directory: std::path::PathBuf,
}

impl DictionaryFolder {
    /// Opens each component relative to its real parent, including in custom language paths.
    pub(super) fn open(root: &Path, dir: &str) -> io::Result<Self> {
        #[cfg(unix)]
        let mut directory = File::open(root)?;
        #[cfg(not(unix))]
        let mut directory = root.to_owned();
        for part in Path::new(dir).components() {
            let Component::Normal(part) = part else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            #[cfg(unix)]
            {
                let flags = OFlags::RDONLY
                    | OFlags::DIRECTORY
                    | OFlags::CLOEXEC
                    | OFlags::NOFOLLOW;
                directory =
                    File::from(openat(&directory, part, flags, Mode::empty())?);
            }
            #[cfg(not(unix))]
            {
                directory.push(part);
                if !directory.symlink_metadata()?.is_dir() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
            }
        }
        Ok(Self { directory })
    }

    /// Lists candidate dictionaries in deterministic order; the open file is checked again before reading.
    pub(super) fn files(&self, dir: &str) -> io::Result<Vec<String>> {
        let mut files = Vec::new();
        #[cfg(unix)]
        for entry in Dir::read_from(&self.directory)? {
            let entry = entry?;
            if let Ok(name) = entry.file_name().to_str()
                && name.ends_with(".json")
            {
                files.push(format!("{dir}/{name}"));
            }
        }
        #[cfg(not(unix))]
        for entry in std::fs::read_dir(&self.directory)?.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_file())
                && let Some(name) = entry.file_name().to_str()
                && name.ends_with(".json")
            {
                files.push(format!("{dir}/{name}"));
            }
        }
        files.sort_unstable();
        Ok(files)
    }

    /// Reads a direct child. On Unix a replaced link or FIFO cannot redirect or block the open.
    pub(super) fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        #[cfg(unix)]
        let mut file = {
            // Skip special entries before opening. The descriptor check also covers replacement during the open.
            let metadata =
                statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW)?;
            if FileType::from_raw_mode(metadata.st_mode)
                != FileType::RegularFile
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let flags = OFlags::RDONLY
                | OFlags::CLOEXEC
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK;
            File::from(openat(&self.directory, name, flags, Mode::empty())?)
        };
        #[cfg(not(unix))]
        let mut file = {
            let path = self.directory.join(name);
            if !path.symlink_metadata()?.is_file() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            File::open(path)?
        };
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}
