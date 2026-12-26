//! Directory-relative runtime files, lifecycle locks and durable launch intent.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;

use super::{io_error, unverified};
use crate::config_file::ScopedDirectory;
use crate::error::{ErrorCode, HiveError};

pub(super) fn lock_file(file: File, mode: libc::c_int) -> Result<File, HiveError> {
    acquire(file, mode, "The workspace lifecycle lock is busy.")
}

pub(super) fn lock_store(noms: &ScopedDirectory) -> Result<File, HiveError> {
    acquire(
        regular(noms, "LOCK")?,
        libc::LOCK_EX,
        "The Dolt storage lock is busy. Check for an active database server.",
    )
}

fn acquire(file: File, mode: libc::c_int, busy: &'static str) -> Result<File, HiveError> {
    require_private_file(&file)?;
    // SAFETY: the descriptor belongs to file and remains open while locked.
    if unsafe { libc::flock(file.as_raw_fd(), mode | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::WouldBlock {
            Err(HiveError::new(ErrorCode::LockBusy, busy))
        } else {
            Err(io_error(error))
        };
    }
    Ok(file)
}

pub(super) fn at(directory: &ScopedDirectory, name: &str) -> PathBuf {
    PathBuf::from(format!(
        "/proc/self/fd/{}",
        directory.directory_file().as_raw_fd()
    ))
    .join(name)
}

pub(super) fn child_dir(
    directory: &ScopedDirectory,
    name: &str,
) -> Result<ScopedDirectory, HiveError> {
    directory
        .open_child_directory(OsStr::new(name))?
        .ok_or_else(|| unverified("A required workspace or runtime directory is missing."))
}

pub(super) fn create_run(
    state: &ScopedDirectory,
    nonce: &str,
) -> Result<ScopedDirectory, HiveError> {
    let name = format!("run-{nonce}");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(at(state, &name))
        .map_err(io_error)?;
    child_dir(state, &name)
}

pub(super) fn regular(directory: &ScopedDirectory, name: &str) -> Result<File, HiveError> {
    crate::config_file::open_regular_child(directory.directory_file(), OsStr::new(name))?
        .ok_or_else(|| unverified("A required workspace or runtime file is missing."))
}

pub(super) fn same_file(first: &File, second: &File) -> Result<bool, HiveError> {
    let first = first.metadata().map_err(io_error)?;
    let second = second.metadata().map_err(io_error)?;
    Ok((first.dev(), first.ino()) == (second.dev(), second.ino()))
}

pub(super) fn read_private(directory: &ScopedDirectory, name: &str) -> Result<String, HiveError> {
    let file = regular(directory, name)?;
    require_private_file(&file)?;
    let mut value = String::new();
    file.take(129)
        .read_to_string(&mut value)
        .map_err(io_error)?;
    if value.len() > 128 {
        return Err(unverified(
            "A private runtime record exceeds its size limit.",
        ));
    }
    Ok(value)
}

pub(super) fn write_new(
    directory: &ScopedDirectory,
    name: &str,
    bytes: &[u8],
) -> Result<(), HiveError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(at(directory, name))
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)
}

pub(super) fn sync(directory: &ScopedDirectory) -> Result<(), HiveError> {
    directory.directory_file().sync_all().map_err(io_error)
}

pub(super) fn remove_run(run: &ScopedDirectory) -> Result<(), HiveError> {
    // Only remove the exact child we opened beneath the private state directory.
    require_current_directory(run)?;
    fs::remove_dir_all(&run.path).map_err(io_error)
}

pub(super) fn require_current_directory(directory: &ScopedDirectory) -> Result<(), HiveError> {
    let current = ScopedDirectory::open_absolute(&directory.path)
        .map_err(|_| unverified("A canonical runtime directory is unavailable."))?;
    if current.file_identity()? != directory.file_identity()? {
        return Err(unverified("A canonical runtime directory changed."));
    }
    Ok(())
}

pub(super) fn record_launch_intent(
    state: &ScopedDirectory,
    run: &ScopedDirectory,
    db: &ScopedDirectory,
    nonce: &str,
) -> Result<(), HiveError> {
    for directory in [state, run, db] {
        require_current_directory(directory)?;
    }
    // A killed CLI must leave durable evidence before it can spawn Dolt.
    write_new(state, "starting", nonce.as_bytes())?;
    sync(state)
}

pub(super) fn clear_intent(
    state: &ScopedDirectory,
    run: &ScopedDirectory,
) -> Result<(), HiveError> {
    remove_run(run)?;
    fs::remove_file(at(state, "starting")).map_err(io_error)?;
    sync(state)
}

pub(super) fn require_private_dir(dir: &ScopedDirectory) -> Result<(), HiveError> {
    let file = dir.directory_file().metadata().map_err(io_error)?;
    // SAFETY: geteuid takes no arguments.
    if file.uid() != unsafe { libc::geteuid() } || file.mode() & 0o777 != 0o700 {
        return Err(unverified(
            "Runtime state requires an owned directory with mode 0700.",
        ));
    }
    Ok(())
}

pub(crate) fn require_local_filesystem(dir: &ScopedDirectory) -> Result<(), HiveError> {
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the directory descriptor and output buffer remain valid.
    if unsafe { libc::fstatfs(dir.directory_file().as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io_error(io::Error::last_os_error()));
    }
    // SAFETY: successful fstatfs initialized the buffer.
    let kind = unsafe { stat.assume_init() }.f_type;
    if !matches!(kind, libc::EXT4_SUPER_MAGIC | libc::TMPFS_MAGIC) {
        return Err(unverified(
            "Workspace lifecycle requires an ext-family filesystem or tmpfs.",
        ));
    }
    Ok(())
}

pub(super) fn require_private_file(file: &File) -> Result<(), HiveError> {
    let meta = file.metadata().map_err(io_error)?;
    // SAFETY: geteuid takes no arguments.
    if !meta.is_file()
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o777 != 0o600
        || meta.nlink() != 1
    {
        return Err(unverified(
            "Runtime state requires a private, unshared file with mode 0600.",
        ));
    }
    Ok(())
}
