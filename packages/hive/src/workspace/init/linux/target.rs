//! Inspect a target without following symlinks and recheck its identity before publication.

use std::fs::{self, File, Metadata};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use super::directory::{
    dir_metadata, fd_path, lock_target, open_directory, require_entries, same_directory, same_inode,
};
use super::{invalid_target, io_error};
use crate::diagnostics::{self, Stage};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{current_dir, json_path};
use crate::workspace::config;

pub(super) fn absolute_target(target: &Path) -> Result<PathBuf, HiveError> {
    diagnostics::stage(Stage::Target);
    let input = json_path(target)?;
    if input.trim().is_empty() || input.contains("://") || input.chars().any(char::is_control) {
        return Err(invalid_target("Supply an explicit local directory path."));
    }
    let path = if target.is_absolute() {
        target.to_path_buf()
    } else {
        current_dir()?.join(target)
    };
    crate::local_path::check_workspace_path(&path)?;
    Ok(path)
}

pub(crate) fn inspect_empty_target(target: &Path) -> Result<Value, HiveError> {
    let target = absolute_target(target)?;
    let (parent, original) = inspect(&target)?;
    lock_target(&original).map_err(|error| {
        if matches!(error.code, ErrorCode::ConcurrentChange) {
            HiveError::new(ErrorCode::LockBusy, error.to_string())
        } else {
            error
        }
    })?;
    require_entries(&original, &[])?;

    let stat = check_target_access(&parent, Some(&original))?;
    let filesystem = if filesystem_kind(&parent)? == libc::TMPFS_MAGIC {
        "tmpfs"
    } else {
        "ext-family"
    };
    check_target_path(&target, &parent, &original)?;
    Ok(json!({
        "workspace_root": json_path(&target)?,
        "filesystem": filesystem,
        "available_blocks": stat.f_bavail,
        "block_size_bytes": stat.f_frsize,
        "directory_lock": "acquired",
    }))
}

// Restore may create a missing target. Its staging and final rename both
// require access to the exact parent directory that was inspected.
pub(crate) fn check_target_access(
    parent: &File,
    original: Option<&File>,
) -> Result<libc::statvfs, HiveError> {
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: The parent directory descriptor and output buffer are valid.
    if unsafe { libc::fstatvfs(parent.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io_error(
            "Could not determine available workspace filesystem blocks.",
        ));
    }
    // SAFETY: fstatvfs succeeded.
    let stat = unsafe { stat.assume_init() };
    if stat.f_flag & libc::ST_RDONLY != 0 || stat.f_bavail == 0 {
        return Err(invalid_target(
            "The workspace target requires a writable filesystem with available blocks.",
        ));
    }
    for directory in std::iter::once(parent).chain(original) {
        if rustix::fs::accessat(
            directory,
            ".",
            rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK,
            rustix::fs::AtFlags::EACCESS,
        )
        .is_err()
        {
            return Err(invalid_target(
                "Write and search access is required for the target parent and any existing target.",
            ));
        }
    }
    Ok(stat)
}

pub(super) fn check_target_path(
    target: &Path,
    parent: &File,
    original: &File,
) -> Result<(), HiveError> {
    let changed = || {
        HiveError::new(
            ErrorCode::ConcurrentChange,
            "The workspace target or its parent changed during initialization.",
        )
    };
    let (current_parent, current) = inspect(target).map_err(|_| changed())?;
    if !same_directory(parent, &current_parent)? || !same_directory(original, &current)? {
        return Err(changed());
    }
    // The safe walk pins each component. Confirm that the two names also
    // resolve to those inodes in case they moved during the walk itself.
    let named_parent =
        fs::symlink_metadata(target.parent().expect("inspected target has a parent"))
            .map_err(|_| changed())?;
    let named_target = fs::symlink_metadata(target).map_err(|_| changed())?;
    if !same_inode(&dir_metadata(parent)?, &named_parent)
        || !same_inode(&dir_metadata(original)?, &named_target)
    {
        return Err(changed());
    }
    Ok(())
}

pub(crate) fn inspect_target_parent(target: &Path) -> Result<File, HiveError> {
    target
        .file_name()
        .ok_or_else(|| invalid_target("The workspace target must name an empty directory."))?;
    if config::has_init_stage_component(target)
        || target.components().any(|component| {
            component == Component::ParentDir
                || matches!(component, Component::Normal(name) if name == ".dolt" || name == ".git")
        })
    {
        return Err(invalid_target(
            "The workspace target contains a disallowed path component.",
        ));
    }

    let mut directory = open_directory(Path::new("/"))?;
    let root = dir_metadata(&directory)?;
    require_trusted(&directory, &root, false)?;
    let parent = target.parent().expect("target has a final component");
    let mut path = PathBuf::from("/");
    for component in parent.components() {
        if let Component::Normal(name) = component {
            refuse_workspace_ancestor(&directory)?;
            directory = open_directory(&fd_path(&directory).join(name))?;
            path.push(name);
            let child = dir_metadata(&directory)?;
            // A managed Linux namespace may display a system-owned /tmp
            // mount and its root under the same unmapped UID.
            require_trusted_component(&directory, &path, &child, &root)?;
        }
    }
    refuse_workspace_ancestor(&directory)?;
    require_local_filesystem(&directory)?;
    Ok(directory)
}

pub(super) fn inspect(target: &Path) -> Result<(File, File), HiveError> {
    let directory = inspect_target_parent(target)?;
    let name = target.file_name().expect("inspected target has a name");
    let original = open_directory(&fd_path(&directory).join(name))?;
    verify_target_directory(&directory, &original)?;
    Ok((directory, original))
}

pub(crate) fn verify_target_directory(parent: &File, original: &File) -> Result<(), HiveError> {
    let child = dir_metadata(original)?;
    if child.dev() != dir_metadata(parent)?.dev() {
        return Err(invalid_target(
            "The workspace target must share its parent's filesystem.",
        ));
    }
    // SAFETY: geteuid takes no arguments.
    if child.uid() != unsafe { libc::geteuid() } || child.mode() & 0o022 != 0 {
        return Err(invalid_target(
            "The empty target must be owned by the invoking user and protected from other writers.",
        ));
    }
    Ok(())
}

pub(super) fn require_trusted_component(
    directory: &File,
    path: &Path,
    metadata: &Metadata,
    root: &Metadata,
) -> Result<(), HiveError> {
    let system_tmp = path == Path::new("/tmp")
        && metadata.uid() == root.uid()
        && metadata.dev() != root.dev()
        && metadata.mode() & 0o1000 != 0
        && filesystem_kind(directory)? == libc::TMPFS_MAGIC;
    require_trusted(directory, metadata, system_tmp)
}

fn require_trusted(
    directory: &File,
    metadata: &Metadata,
    system_tmp: bool,
) -> Result<(), HiveError> {
    // SAFETY: geteuid takes no arguments.
    let user = unsafe { libc::geteuid() };
    if metadata.mode() & 0o022 != 0 && metadata.mode() & 0o1000 == 0 {
        return Err(invalid_target(
            "A target path component permits untrusted writes.",
        ));
    }
    if metadata.uid() == user || metadata.uid() == 0 || system_tmp {
        return Ok(());
    }
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: The directory descriptor and output buffer are valid.
    if unsafe { libc::fstatvfs(directory.as_raw_fd(), stat.as_mut_ptr()) } == 0
        // SAFETY: fstatvfs succeeded and initialized the buffer.
        && unsafe { stat.assume_init() }.f_flag & libc::ST_RDONLY != 0
    {
        return Ok(());
    }
    Err(invalid_target(
        "A target path component can be replaced by another user.",
    ))
}

pub(super) fn refuse_workspace_ancestor(directory: &File) -> Result<(), HiveError> {
    let path = fd_path(directory);
    let has = |name| match fs::symlink_metadata(path.join(name)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(io_error("Could not check the workspace target ancestry.")),
    };
    for name in ["hive.yml", config::MARKER] {
        if has(name)? {
            return Err(invalid_target(
                "The workspace target is inside an existing Hive workspace.",
            ));
        }
    }
    match open_directory(&path.join(".dolt")) {
        Ok(dolt) => {
            let dolt = fd_path(&dolt);
            // Dolt also uses ~/.dolt for global settings. Either repository
            // marker is enough to refuse, including a damaged or symlinked one.
            for name in ["repo_state.json", "noms"] {
                match fs::symlink_metadata(dolt.join(name)) {
                    Ok(_) => {
                        return Err(invalid_target(
                            "The workspace target is inside an existing Dolt repository.",
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(_) => {
                        return Err(io_error("Could not inspect the Dolt repository marker."));
                    }
                }
            }
        }
        Err(error) if matches!(error.code, ErrorCode::NotFound) => {}
        Err(error) => return Err(error),
    }
    let git_marker = path.join(".git");
    let git_worktree = match fs::symlink_metadata(&git_marker) {
        // A tooling placeholder may be an empty .git directory.
        Ok(meta) if meta.is_dir() => {
            let git = open_directory(&git_marker)?;
            fs::read_dir(fd_path(&git))
                .and_then(|mut entries| entries.next().transpose())
                .map_err(|_| io_error("Could not inspect the Git marker."))?
                .is_some()
        }
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => return Err(io_error("Could not inspect the Git marker.")),
    };
    if git_worktree || (has("HEAD")? && has("objects")?) {
        return Err(invalid_target(
            "The workspace target is inside an existing Git repository.",
        ));
    }
    Ok(())
}

pub(super) fn require_local_filesystem(directory: &File) -> Result<(), HiveError> {
    if !matches!(
        filesystem_kind(directory)?,
        libc::EXT4_SUPER_MAGIC | libc::TMPFS_MAGIC
    ) {
        return Err(invalid_target(
            "Workspace initialization requires an ext-family filesystem or tmpfs.",
        ));
    }
    Ok(())
}

fn filesystem_kind(directory: &File) -> Result<libc::c_long, HiveError> {
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: The directory descriptor and output buffer are valid.
    if unsafe { libc::fstatfs(directory.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io_error(
            "Could not determine the workspace target filesystem.",
        ));
    }
    // SAFETY: fstatfs succeeded and initialized the buffer.
    Ok(unsafe { stat.assume_init() }.f_type)
}
