//! Shared no-clobber writes under an open directory. Callers own the
//! recovery guidance and sync the directory chain after installation.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use rustix::fs::{Mode, mkdirat};

use crate::config_file::ScopedDirectory;
use crate::error::HiveError;

pub(crate) enum Failure {
    Io(io::Error),
    UnsafeDirectory,
    DirectoryChanged,
    AlreadyExists,
    Inspection(HiveError),
}

pub(crate) fn ensure_directory(
    parent: &ScopedDirectory,
    name: &OsStr,
) -> Result<ScopedDirectory, Failure> {
    match mkdirat(parent.directory_file(), name, Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(error) => return Err(Failure::Io(error.into())),
    }
    let owned = parent
        .require_child_directory(name)
        .map_err(Failure::Inspection)?;
    let metadata = owned.directory_file().metadata().map_err(Failure::Io)?;
    // SAFETY: geteuid has no arguments and reads the caller's effective identity.
    let uid = unsafe { libc::geteuid() };
    if metadata.uid() != uid || metadata.mode() & 0o022 != 0 {
        return Err(Failure::UnsafeDirectory);
    }
    Ok(owned)
}

/// Errors here precede publication. On success the new name is visible,
/// even if a subsequent directory sync or identity recheck fails.
pub(crate) fn install(
    parent: &ScopedDirectory,
    name: &OsStr,
    data: &[u8],
    check: impl FnOnce() -> Result<(), HiveError>,
    sync: impl FnOnce(&File) -> io::Result<()>,
) -> Result<(), Failure> {
    let dir = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()));
    let mut staged = tempfile::NamedTempFile::new_in(&dir).map_err(Failure::Io)?;
    staged.write_all(data).map_err(Failure::Io)?;
    sync(staged.as_file()).map_err(Failure::Io)?;

    let current = ScopedDirectory::open_absolute(&parent.path).map_err(Failure::Inspection)?;
    if !parent
        .same_directory(&current)
        .map_err(Failure::Inspection)?
    {
        return Err(Failure::DirectoryChanged);
    }
    check().map_err(Failure::Inspection)?;
    staged.persist_noclobber(dir.join(name)).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            Failure::AlreadyExists
        } else {
            Failure::Io(error.error)
        }
    })?;
    Ok(())
}
