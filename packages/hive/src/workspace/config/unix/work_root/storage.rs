//! Reopen pinned roots and publish settings and exported selections without replacing files.

use std::ffi::OsStr;

use serde_json::json;

use super::{Effective, VERSION, WorkRoot, io_error};
use crate::config_file::{MAX_FILE_BYTES, ScopedDirectory};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{development, json_path};
use crate::workspace::config::publication::{self, Failure};
use crate::workspace::config::unix::invalid;

pub(super) fn reopen_work_root(root: &ScopedDirectory) -> Result<ScopedDirectory, HiveError> {
    let changed = || {
        HiveError::new(
            ErrorCode::ConcurrentChange,
            "The work root moved or was replaced during setup.",
        )
    };
    let current = ScopedDirectory::open_absolute(&root.path).map_err(|_| changed())?;
    if !root.same_directory(&current)? {
        return Err(changed());
    }
    Ok(current)
}

pub(super) fn legacy_settings(root: &ScopedDirectory) -> Result<Option<Vec<u8>>, HiveError> {
    if development() {
        return Ok(None);
    }
    root.read_bounded(
        &[
            OsStr::new(".local"),
            OsStr::new("hive"),
            OsStr::new("hive.yml"),
        ],
        MAX_FILE_BYTES,
    )
}

pub(super) fn publish_legacy(root: &WorkRoot, effective: &Effective) -> Result<(), HiveError> {
    // JSON string scalars are valid quoted YAML scalars and escape paths.
    let work_root = json!(json_path(&root.directory.path)?);
    let workspace = json!(json_path(&effective.workspace.root.path)?);
    let data = format!(
        "version: {VERSION}\nwork_root: {work_root}\nworkspace: {workspace}\nworkspace_id: {}\narea_id: {}\nproject_id: {}\n",
        effective.workspace.workspace_id(),
        effective.area.as_deref().expect("setup Area"),
        effective.project.as_deref().expect("setup Project"),
    );
    if data.len() > MAX_FILE_BYTES {
        return Err(invalid(
            "The work-root settings exceed the configuration size limit.",
        ));
    }
    let local = ensure_directory(&root.directory, OsStr::new(".local"))?;
    let hive = ensure_directory(&local, OsStr::new("hive"))?;
    publish_file(&hive, OsStr::new("hive.yml"), data.as_bytes())?;
    for directory in [&local, &root.directory] {
        directory.directory_file().sync_all().map_err(|_| {
            HiveError::new(ErrorCode::UnknownWriteOutcome, "The work-root settings may have been saved. Inspect them with hive config show --scope work-root.")
        })?;
    }
    Ok(())
}

pub(super) fn publish_file(
    parent: &ScopedDirectory,
    name: &OsStr,
    data: &[u8],
) -> Result<(), HiveError> {
    publish_checked(parent, name, data, || Ok(()))
}

pub(super) fn publish_checked(
    parent: &ScopedDirectory,
    name: &OsStr,
    data: &[u8],
    check: impl Fn() -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    publication::install(parent, name, data, &check, std::fs::File::sync_all)
        .map_err(settings_error)?;
    parent.directory_file().sync_all().map_err(|_| {
        HiveError::new(
            ErrorCode::UnknownWriteOutcome,
            "The configuration file may have been saved. Inspect the destination before retrying.",
        )
    })?;
    // A path can acquire a new valid attachment while this caller still holds
    // the old directory inode. Leave the name alone after publication.
    check().map_err(|mut error| {
        if matches!(error.code, ErrorCode::IoError) {
            error.code = ErrorCode::UnknownWriteOutcome;
        }
        error.add_hint("Publication already occurred. After setup exits, inspect the attachment at the current work root. Move it aside only if lookup reports it stale.");
        error
    })
}

pub(super) fn ensure_directory(
    parent: &ScopedDirectory,
    name: &OsStr,
) -> Result<ScopedDirectory, HiveError> {
    publication::ensure_directory(parent, name).map_err(settings_error)
}

fn settings_error(failure: Failure) -> HiveError {
    match failure {
        Failure::Io(error) => io_error(error),
        Failure::UnsafeDirectory => invalid(
            "The work-root settings directory must be owned by the caller and protected from other users' writes.",
        ),
        Failure::DirectoryChanged => HiveError::new(
            ErrorCode::ConcurrentChange,
            "The work-root settings directory changed during setup.",
        ),
        Failure::AlreadyExists => HiveError::new(
            ErrorCode::AlreadyExists,
            "The destination already exists. Existing settings or files are preserved.",
        ),
        Failure::Inspection(error) => error,
    }
}
