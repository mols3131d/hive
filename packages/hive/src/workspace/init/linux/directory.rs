//! Descriptor-relative operations shared by initialization, registration and restore.

use std::ffi::CString;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{invalid_target, io_error};
use crate::config_file;
use crate::error::{ErrorCode, HiveError};

pub(super) fn open_directory(path: &Path) -> Result<File, HiveError> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => HiveError::new(
                ErrorCode::NotFound,
                "The target and its parent directories must already exist.",
            ),
            io::ErrorKind::NotADirectory => {
                invalid_target("The target path must contain only real directories.")
            }
            _ => io_error("Could not open a directory for workspace initialization."),
        })
}

pub(crate) fn fd_path(directory: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(directory.as_raw_fd().to_string())
}

pub(super) fn dir_metadata(directory: &File) -> Result<Metadata, HiveError> {
    directory
        .metadata()
        .map_err(|_| io_error("Could not inspect workspace directory ownership."))
}

pub(crate) fn same_directory(left: &File, right: &File) -> Result<bool, HiveError> {
    let left = dir_metadata(left)?;
    let right = dir_metadata(right)?;
    Ok(same_inode(&left, &right))
}

pub(super) fn same_inode(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

pub(crate) fn lock_target(target: &File) -> Result<(), HiveError> {
    // SAFETY: The descriptor stays open through preparation and publication.
    if unsafe { libc::flock(target.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(if error.kind() == io::ErrorKind::WouldBlock {
        HiveError::new(
            ErrorCode::ConcurrentChange,
            "The workspace target is already locked for initialization.",
        )
    } else {
        HiveError::new(
            ErrorCode::IoError,
            format!("Could not lock the workspace target ({error})."),
        )
    })
}

pub(crate) fn require_entries(target: &File, expected: &[&str]) -> Result<(), HiveError> {
    let mut count = 0;
    for entry in fs::read_dir(fd_path(target))
        .map_err(|_| io_error("Could not inspect the workspace target contents."))?
    {
        let entry =
            entry.map_err(|_| io_error("Could not inspect the workspace target contents."))?;
        if !expected
            .iter()
            .any(|name| entry.file_name().as_encoded_bytes() == name.as_bytes())
        {
            return Err(HiveError::new(
                if expected.is_empty() {
                    ErrorCode::AlreadyExists
                } else {
                    ErrorCode::ConcurrentChange
                },
                "The workspace target contains unexpected entries.",
            ));
        }
        count += 1;
    }
    if count != expected.len() {
        return Err(HiveError::new(
            ErrorCode::ConcurrentChange,
            "A published workspace entry was removed.",
        ));
    }
    Ok(())
}

pub(super) fn verify_entry(target: &File, name: &str, expected: &File) -> Result<(), HiveError> {
    let changed = || {
        HiveError::new(
            ErrorCode::ConcurrentChange,
            "A published workspace entry was moved or replaced.",
        )
    };
    let actual = fs::symlink_metadata(fd_path(target).join(name)).map_err(|_| changed())?;
    if !same_inode(&dir_metadata(expected)?, &actual) {
        return Err(changed());
    }
    Ok(())
}

pub(super) fn rename_entry(
    source: &File,
    source_name: &str,
    target: &File,
    target_name: &str,
) -> Result<(), HiveError> {
    let source_name = CString::new(source_name).expect("fixed entry names contain no NUL");
    let target_name = CString::new(target_name).expect("fixed entry names contain no NUL");
    // SAFETY: The descriptors are pinned and the name is a single component.
    if unsafe {
        libc::renameat2(
            source.as_raw_fd(),
            source_name.as_ptr(),
            target.as_raw_fd(),
            target_name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } == 0
    {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(HiveError::new(
        match error.kind() {
            io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound => ErrorCode::ConcurrentChange,
            _ => ErrorCode::IoError,
        },
        format!("Could not publish a verified workspace entry ({error})."),
    ))
}

pub(super) fn sync_directory(directory: &File) -> Result<(), HiveError> {
    directory
        .sync_all()
        .map_err(|_| io_error("Could not sync a workspace directory."))
}

pub(crate) fn sync_tree(directory: &File) -> Result<(), HiveError> {
    sync_tree_with_links(directory, Path::new(""), &std::collections::HashSet::new())
}

pub(crate) fn sync_tree_with_links(
    directory: &File,
    relative: &Path,
    links: &std::collections::HashSet<PathBuf>,
) -> Result<(), HiveError> {
    let sync_error = |_| io_error("Could not sync the verified workspace payload.");
    for entry in fs::read_dir(fd_path(directory)).map_err(sync_error)? {
        let entry = entry.map_err(sync_error)?;
        let file_type = entry.file_type().map_err(sync_error)?;
        let path = relative.join(entry.file_name());
        if file_type.is_dir() {
            let child = open_directory(&entry.path())?;
            sync_tree_with_links(&child, &path, links)?;
        } else if file_type.is_symlink() && links.contains(&path) {
            // The containing directory sync persists the link itself.
            continue;
        } else {
            let file = config_file::open_regular_child(directory, &entry.file_name())?.ok_or_else(
                || {
                    HiveError::new(
                        ErrorCode::ConcurrentChange,
                        "A prepared workspace file disappeared.",
                    )
                },
            )?;
            file.sync_all().map_err(sync_error)?;
        }
    }
    sync_directory(directory)
}
