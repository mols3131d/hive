use std::ffi::CString;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::config_git::{EMPTY_GIT_TREE, InitialAssetProof};
use crate::diagnostics::{self, Stage};
use crate::dolt::{DOLT_VERSION, STORAGE_SCHEMA_VERSION};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{current_dir, json_path};
use crate::{config_file, workspace_config};

mod bootstrap;
mod registration;
pub(crate) use registration::{register_import, reserve_state};
mod tools;
pub(crate) use tools::{Installed, restrict_db_modes};

const POLICY_REVISION: &str = "c66b3c50150e18426485d134de92c6b311dac125";
const PAYLOAD_ENTRIES: [&str; 3] = ["db", "assets", "conversations"];

struct Prepared {
    db: File,
    dolt: File,
    assets: File,
    git: File,
    conversations: File,
    asset_proof: InitialAssetProof,
    registration: Option<registration::FreshRegistration>,
}

impl Prepared {
    fn entries(&self) -> [(&'static str, &File); 3] {
        [
            ("db", &self.db),
            ("assets", &self.assets),
            ("conversations", &self.conversations),
        ]
    }

    fn verify(&self, target: &File) -> Result<(), HiveError> {
        for (name, directory) in self.entries() {
            verify_entry(target, name, directory)?;
        }
        verify_entry(&self.db, ".dolt", &self.dolt)?;
        verify_entry(&self.assets, ".git", &self.git)?;
        workspace_config::verify_bootstrap_layout(target)?;
        self.asset_proof.verify(&self.git)
    }
}

fn absolute_target(target: &Path) -> Result<PathBuf, HiveError> {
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
            "Workspace initialization requires a writable filesystem with available blocks.",
        ));
    }
    for directory in [&parent, &original] {
        if rustix::fs::accessat(
            directory,
            ".",
            rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK,
            rustix::fs::AtFlags::EACCESS,
        )
        .is_err()
        {
            return Err(invalid_target(
                "Workspace initialization requires write and search access to the target and its parent.",
            ));
        }
    }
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

pub(crate) fn probe_versions() -> Result<Value, HiveError> {
    diagnostics::stage(Stage::Tools);
    // Dolt's version command initializes its global config and event
    // directory. Keep them outside any workspace and the user's home/XDG.
    let scratch = tempfile::Builder::new()
        .prefix("hive-doctor-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .map_err(|_| io_error("Could not isolate the local version probes."))?;
    // O_PATH works even if a restrictive umask removed owner access.
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(scratch.path())
        .map_err(|_| io_error("Could not open the isolated version probe directory."))?;
    let original = dir_metadata(&directory)?;
    let versions = (|| {
        fs::set_permissions(fd_path(&directory), fs::Permissions::from_mode(0o700))
            .map_err(|_| io_error("Could not secure the isolated version probe directory."))?;
        tools::Installed::locate(&directory)?.doctor_versions()
    })();
    if !fs::symlink_metadata(scratch.path()).is_ok_and(|current| same_inode(&original, &current)) {
        let _ = scratch.keep();
        return Err(io_error("The isolated version probe directory changed."));
    }
    scratch
        .close()
        .map_err(|_| io_error("Could not remove the isolated version probe directory."))?;
    let (git, dolt) = versions?;
    Ok(json!({"hive": env!("CARGO_PKG_VERSION"), "git": git, "dolt": dolt}))
}

pub(super) fn run(target: &Path, register_runtime: bool) -> Result<Value, HiveError> {
    let target = absolute_target(target)?;
    let target_json = json_path(&target)?;
    let (parent, original) = inspect(&target)?;
    lock_target(&original)?;
    require_entries(&original, &[])?;
    let check_path = || {
        crate::local_path::check_layout()?;
        check_target_path(&target, &parent, &original)
    };
    let workspace_id = new_uuid().map_err(|_| {
        HiveError::new(
            ErrorCode::IoError,
            "Could not generate a workspace identity.",
        )
    })?;
    let registration = register_runtime
        .then(|| registration::FreshRegistration::resolve(&target, &workspace_id))
        .transpose()?;
    let stage_name = format!("{}{workspace_id}", workspace_config::INIT_STAGE_PREFIX);
    let stage_entry = fd_path(&parent).join(&stage_name);
    private_dir(&stage_entry)?;
    let stage = open_directory(&stage_entry)?;
    let scratch = fd_path(&stage).join("scratch");
    let payload = fd_path(&stage).join("workspace");
    let with_stage = |error: HiveError| {
        HiveError::new(
            error.code,
            format!("{error} Incomplete staging under the original parent: {stage_name}."),
        )
    };
    private_dir(&scratch).map_err(with_stage)?;
    let scratch_fd = open_directory(&scratch).map_err(with_stage)?;
    let result = (|| {
        diagnostics::stage(Stage::Tools);
        let tools = tools::Installed::check(&scratch_fd)?;
        diagnostics::stage(Stage::Write);
        private_dir(&payload)?;
        for name in PAYLOAD_ENTRIES {
            private_dir(&payload.join(name))?;
        }
        let db = open_directory(&payload.join("db"))?;
        let assets = open_directory(&payload.join("assets"))?;
        let conversations = open_directory(&payload.join("conversations"))?;
        let (db_commit, dolt) = tools.initialize_db(&fd_path(&db), &workspace_id)?;
        let (asset_commit, git) = tools.initialize_assets(&fd_path(&assets))?;
        let asset_proof = InitialAssetProof::capture(&git, asset_commit)?;
        let prepared = Prepared {
            db,
            dolt,
            assets,
            git,
            conversations,
            asset_proof,
            registration,
        };
        let descriptor = workspace_config::bootstrap_descriptor(
            &workspace_id,
            POLICY_REVISION,
            STORAGE_SCHEMA_VERSION,
        );
        let mut marker = OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .mode(0o600)
            .open(payload.join(workspace_config::MARKER))
            .map_err(|_| io_error("Could not create the staged workspace descriptor."))?;
        marker
            .write_all(descriptor.as_bytes())
            .map_err(|_| io_error("Could not write the staged workspace descriptor."))?;
        let mut bytes = Vec::new();
        marker
            .rewind()
            .and_then(|()| marker.read_to_end(&mut bytes))
            .map_err(|_| io_error("Could not read the staged workspace descriptor."))?;
        workspace_config::verify_descriptor(&bytes)?;

        let payload_fd = open_directory(&payload)?;
        sync_directory(&parent)?;
        publish(
            &payload_fd,
            &original,
            &prepared,
            &marker,
            &bytes,
            check_path,
            |db| {
                tools
                    .verify_initial_db(&fd_path(db), &workspace_id, Some(&db_commit))
                    .map(|_| ())
            },
        )
        .map_err(|error| {
            HiveError::new(
                error.code,
                format!("{error} Any moved entries remain in the original target directory."),
            )
        })?;
        let mut output = json!({
            "workspace_root": target_json,
            "workspace_id": workspace_id,
            "policy_revision": POLICY_REVISION,
            "storage_schema_version": STORAGE_SCHEMA_VERSION,
            "dolt_version": DOLT_VERSION,
            "db_commit": db_commit,
            "asset_commit": prepared.asset_proof.commit(),
        });
        if register_runtime {
            output["active_root"] = json!("matched");
        }
        Ok(output)
    })();

    // Scratch remains available to the engine until the moved database has
    // been verified. Never clean a different directory at the scratch name.
    let scratch_removed = verify_entry(&stage, "scratch", &scratch_fd).is_ok()
        && fs::remove_dir_all(&scratch).is_ok();
    match result {
        Ok(mut output) => {
            if !scratch_removed
                || fs::remove_dir(&payload)
                    .and_then(|()| fs::remove_dir(&stage_entry))
                    .is_err()
            {
                output["staging_directory"] = json!(stage_name);
            }
            Ok(output)
        }
        Err(error)
            if scratch_removed && !payload.exists() && fs::remove_dir(&stage_entry).is_ok() =>
        {
            Err(error)
        }
        Err(error) => Err(with_stage(error)),
    }
}

fn check_target_path(target: &Path, parent: &File, original: &File) -> Result<(), HiveError> {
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

fn publish(
    payload: &File,
    target: &File,
    prepared: &Prepared,
    descriptor: &File,
    descriptor_bytes: &[u8],
    mut check_path: impl FnMut() -> Result<(), HiveError>,
    verify_moved_db: impl FnOnce(&File) -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    check_path()?;
    require_entries(target, &[])?;
    let pending_name = workspace_config::INIT_PENDING
        .to_str()
        .expect("ASCII publication sentinel name");
    let pending = create_publication_sentinel(target, pending_name)?;
    for (name, directory) in prepared.entries() {
        verify_entry(payload, name, directory)?;
        move_entry(payload, target, name)?;
    }

    let [db, assets, conversations] = PAYLOAD_ENTRIES;
    require_entries(target, &[db, assets, conversations, pending_name])?;
    check_path()?;
    verify_entry(target, pending_name, &pending)?;
    // SAFETY: The target FD is pinned and the sentinel name is a single component.
    if unsafe {
        libc::unlinkat(
            target.as_raw_fd(),
            workspace_config::INIT_PENDING.as_ptr(),
            0,
        )
    } != 0
    {
        return Err(io_error(
            "Could not clear the incomplete workspace publication sentinel.",
        ));
    }

    check_path()?;
    prepared.verify(target)?;
    verify_moved_db(&prepared.db)?;
    for (_, directory) in prepared.entries() {
        sync_tree(directory)?;
    }
    sync_directory(target)?;
    descriptor
        .sync_all()
        .map_err(|_| io_error("Could not sync the staged workspace descriptor."))?;
    sync_directory(payload)?;

    // The canonical descriptor remains absent through every verification.
    // The no-clobber move is the readiness event and is never rolled back.
    check_path()?;
    prepared.verify(target)?;
    require_entries(target, &PAYLOAD_ENTRIES)?;
    verify_entry(payload, workspace_config::MARKER, descriptor)?;
    verify_descriptor_bytes(descriptor, descriptor_bytes)?;
    // Both locks stay held through descriptor publication. An interruption
    // after the state write leaves an unselectable root and reserves its UUID.
    let registration = prepared
        .registration
        .as_ref()
        .map(|registration| registration.publish(target))
        .transpose()?;
    (|| {
        check_path()?;
        if let Some(registration) = &registration {
            registration.verify()?;
            prepared.verify(target)?;
            require_entries(target, &PAYLOAD_ENTRIES)?;
            verify_entry(payload, workspace_config::MARKER, descriptor)?;
            verify_descriptor_bytes(descriptor, descriptor_bytes)?;
            check_path()?;
        }
        move_entry(payload, target, workspace_config::MARKER)
    })()
    .map_err(|error| match &registration {
        Some(registration) => registration.preserved(error),
        None => error,
    })?;
    target.sync_all().map_err(|_| {
        HiveError::new(
            ErrorCode::UnknownWriteOutcome,
            "The workspace descriptor was published, but its durability could not be confirmed.",
        )
    })
}

fn sync_directory(directory: &File) -> Result<(), HiveError> {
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

fn verify_descriptor_bytes(descriptor: &File, expected: &[u8]) -> Result<(), HiveError> {
    let mut bytes = vec![0; expected.len()];
    if dir_metadata(descriptor)?.len() == expected.len() as u64
        && descriptor.read_exact_at(&mut bytes, 0).is_ok()
        && bytes == expected
    {
        return Ok(());
    }
    Err(HiveError::new(
        ErrorCode::ConcurrentChange,
        "The published workspace descriptor contents changed.",
    ))
}

fn create_publication_sentinel(target: &File, name: &str) -> Result<File, HiveError> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(fd_path(target).join(name))
        .map_err(|error| {
            HiveError::new(
                if error.kind() == io::ErrorKind::AlreadyExists {
                    ErrorCode::ConcurrentChange
                } else {
                    ErrorCode::IoError
                },
                format!(
                    "Could not create the incomplete workspace publication sentinel ({error})."
                ),
            )
        })
}

fn verify_entry(target: &File, name: &str, expected: &File) -> Result<(), HiveError> {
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

fn move_entry(source: &File, target: &File, name: &str) -> Result<(), HiveError> {
    rename_entry(source, name, target, name)
}

fn rename_entry(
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

pub(crate) fn inspect_target_parent(target: &Path) -> Result<File, HiveError> {
    target
        .file_name()
        .ok_or_else(|| invalid_target("The workspace target must name an empty directory."))?;
    if workspace_config::has_init_stage_component(target)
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

fn inspect(target: &Path) -> Result<(File, File), HiveError> {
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

fn open_directory(path: &Path) -> Result<File, HiveError> {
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

fn dir_metadata(directory: &File) -> Result<Metadata, HiveError> {
    directory
        .metadata()
        .map_err(|_| io_error("Could not inspect workspace directory ownership."))
}

pub(crate) fn same_directory(left: &File, right: &File) -> Result<bool, HiveError> {
    let left = dir_metadata(left)?;
    let right = dir_metadata(right)?;
    Ok(same_inode(&left, &right))
}

fn same_inode(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn require_trusted_component(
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

fn refuse_workspace_ancestor(directory: &File) -> Result<(), HiveError> {
    let path = fd_path(directory);
    let has = |name| match fs::symlink_metadata(path.join(name)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(io_error("Could not check the workspace target ancestry.")),
    };
    for name in ["hive.yml", workspace_config::MARKER] {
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

fn require_local_filesystem(directory: &File) -> Result<(), HiveError> {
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

fn private_dir(path: &Path) -> Result<(), HiveError> {
    DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|_| io_error("Could not create a private workspace staging directory."))
}

fn new_uuid() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

fn invalid_target(message: &str) -> HiveError {
    HiveError::new(ErrorCode::InvalidArgument, message)
}

fn io_error(message: &str) -> HiveError {
    HiveError::new(ErrorCode::IoError, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    const FIXTURE_COMMIT: &str = "0123456789012345678901234567890123456789";
    const FIXTURE_DESCRIPTOR: &str = concat!(
        "version: 2\n",
        "workspace_id: 01900000-0000-7000-8000-000000000001\n",
        "schema_version: 1\n",
        "policy_revision: c66b3c50150e18426485d134de92c6b311dac125\n",
        "bootstrap_layout: dolt-native-v1\n",
    );
    const FIXTURE_ID: &str = "01900000-0000-7000-8000-000000000001";

    struct Publication {
        root: PathBuf,
        parent: PathBuf,
        target: PathBuf,
        payload: PathBuf,
    }

    impl Publication {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("hive-publish-test-{}", new_uuid().unwrap()));
            let parent = root.join("parent");
            let target = parent.join("target");
            let payload = root.join("payload");
            for path in [&root, &parent, &target, &payload] {
                private_dir(path).unwrap();
            }
            for name in PAYLOAD_ENTRIES {
                private_dir(&payload.join(name)).unwrap();
            }
            fs::create_dir_all(payload.join("db/.dolt/noms")).unwrap();
            fs::write(payload.join("db/.dolt/repo_state.json"), b"fixture state").unwrap();
            fs::write(payload.join("db/.dolt/noms/manifest"), b"fixture manifest").unwrap();
            let git = payload.join("assets/.git");
            fs::create_dir_all(git.join("refs/heads")).unwrap();
            fs::create_dir_all(git.join("objects/01")).unwrap();
            fs::write(git.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
            fs::write(git.join("refs/heads/main"), format!("{FIXTURE_COMMIT}\n")).unwrap();
            fs::write(
                git.join("objects/01").join(&FIXTURE_COMMIT[2..]),
                b"fixture object",
            )
            .unwrap();
            fs::create_dir(git.join("objects/4b")).unwrap();
            fs::write(
                git.join("objects/4b").join(&EMPTY_GIT_TREE[2..]),
                b"fixture empty tree",
            )
            .unwrap();
            fs::write(payload.join(workspace_config::MARKER), FIXTURE_DESCRIPTOR).unwrap();
            Self {
                root,
                parent,
                target,
                payload,
            }
        }

        fn publish_with(&self, after_check: impl FnMut(usize)) -> Result<(), HiveError> {
            publish_fixture(&self.target, &self.payload, None, after_check, |_| Ok(()))
        }

        fn state(&self) -> PathBuf {
            self.root.join("xdg/hive")
        }
    }

    fn publish_fixture(
        path: &Path,
        source: &Path,
        state: Option<&Path>,
        mut after_check: impl FnMut(usize),
        verify_db: impl FnOnce(&File) -> Result<(), HiveError>,
    ) -> Result<(), HiveError> {
        let (parent, target) = inspect(path)?;
        lock_target(&target)?;
        let payload = open_directory(source)?;
        let descriptor = OpenOptions::new()
            .read(true)
            .write(true)
            .open(source.join(workspace_config::MARKER))
            .unwrap();
        let db = open_directory(&source.join("db"))?;
        let dolt = open_directory(&source.join("db/.dolt"))?;
        let assets = open_directory(&source.join("assets"))?;
        let git = open_directory(&source.join("assets/.git"))?;
        let conversations = open_directory(&source.join("conversations"))?;
        let asset_proof = InitialAssetProof::capture(&git, FIXTURE_COMMIT.to_owned())?;
        let prepared = Prepared {
            db,
            dolt,
            assets,
            git,
            conversations,
            asset_proof,
            registration: state
                .map(|state| registration::FreshRegistration::new(state, path, FIXTURE_ID))
                .transpose()?,
        };
        let mut checks = 0;
        publish(
            &payload,
            &target,
            &prepared,
            &descriptor,
            FIXTURE_DESCRIPTOR.as_bytes(),
            || {
                check_target_path(path, &parent, &target)?;
                checks += 1;
                after_check(checks);
                Ok(())
            },
            verify_db,
        )
    }

    #[test]
    fn registration_requires_opt_in_and_verified_moved_db() {
        let ordinary = Publication::new();
        ordinary.publish_with(|_| {}).unwrap();
        assert!(!ordinary.root.join("xdg").exists());

        let failed = Publication::new();
        let error = publish_fixture(
            &failed.target,
            &failed.payload,
            Some(&failed.state()),
            |_| {},
            |_| {
                Err(HiveError::new(
                    ErrorCode::AuthorityUnverified,
                    "Wrong moved DB",
                ))
            },
        )
        .unwrap_err();
        assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
        assert!(!failed.root.join("xdg").exists());
        assert_unpublished(&failed.target);
    }

    #[test]
    fn registration_refuses_existing_uuid_state_even_when_empty() {
        for occupied in [false, true] {
            let fixture = Publication::new();
            let workspaces = fixture.state().join("workspaces");
            for path in [
                fixture.root.join("xdg"),
                fixture.state(),
                workspaces.clone(),
            ] {
                private_dir(&path).unwrap();
            }
            let state = workspaces.join(FIXTURE_ID);
            private_dir(&state).unwrap();
            let record = state.join("active-root.json");
            if occupied {
                fs::write(&record, b"prior registration").unwrap();
            }
            let error = publish_fixture(
                &fixture.target,
                &fixture.payload,
                Some(&fixture.state()),
                |_| {},
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
            assert_unpublished(&fixture.target);
            assert!(!state.join("lock").exists());
            if occupied {
                assert_eq!(fs::read(record).unwrap(), b"prior registration");
            } else {
                assert_eq!(fs::read_dir(state).unwrap().count(), 0);
            }
        }
    }

    #[test]
    fn registration_refuses_linked_or_nonprivate_state_directories() {
        for linked in [false, true] {
            let fixture = Publication::new();
            let xdg = fixture.root.join("xdg");
            let other = fixture.root.join("other");
            private_dir(&xdg).unwrap();
            private_dir(&other).unwrap();
            if linked {
                symlink(&other, xdg.join("hive")).unwrap();
            } else {
                fs::create_dir(xdg.join("hive")).unwrap();
                fs::set_permissions(
                    xdg.join("hive"),
                    std::os::unix::fs::PermissionsExt::from_mode(0o755),
                )
                .unwrap();
            }
            let result = publish_fixture(
                &fixture.target,
                &fixture.payload,
                Some(&fixture.state()),
                |_| {},
                |_| Ok(()),
            );
            assert!(result.is_err());
            assert_unpublished(&fixture.target);
            assert!(!fixture.state().join("workspaces").exists());
            assert_eq!(fs::read_dir(other).unwrap().count(), 0);
        }
    }

    #[test]
    fn registration_refuses_state_inside_other_workspace_and_git_assets() {
        for (marker, reason) in [
            (workspace_config::MARKER, "existing Hive workspace"),
            (".git/HEAD", "existing Git repository"),
        ] {
            let fixture = Publication::new();
            let other = fixture.root.join("other");
            private_dir(&other).unwrap();
            if marker == ".git/HEAD" {
                private_dir(&other.join(".git")).unwrap();
            }
            let marker_path = other.join(marker);
            fs::write(&marker_path, b"existing synthetic content").unwrap();
            let xdg = other.join("new-state");
            let error = publish_fixture(
                &fixture.target,
                &fixture.payload,
                Some(&xdg.join("hive")),
                |_| {},
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(matches!(error.code, ErrorCode::InvalidArgument));
            assert!(error.to_string().contains(reason));
            assert_unpublished(&fixture.target);
            assert!(!xdg.exists());
            assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
            assert_eq!(
                fs::read_dir(marker_path.parent().unwrap()).unwrap().count(),
                1
            );
            assert_eq!(
                fs::read(marker_path).unwrap(),
                b"existing synthetic content"
            );
        }
    }

    impl Drop for Publication {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).unwrap();
        }
    }

    #[test]
    fn target_replacement_after_last_prepublication_check_preserves_replacement() {
        let fixture = Publication::new();
        let moved = fixture.parent.join("moved");
        let error = fixture
            .publish_with(|check| {
                if check == 2 {
                    fs::rename(&fixture.target, &moved).unwrap();
                    private_dir(&fixture.target).unwrap();
                    fs::write(
                        fixture.target.join(workspace_config::MARKER),
                        b"replacement",
                    )
                    .unwrap();
                }
            })
            .unwrap_err();
        assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        assert_eq!(
            fs::read(fixture.target.join(workspace_config::MARKER)).unwrap(),
            b"replacement"
        );
        assert_eq!(fs::read_dir(&fixture.target).unwrap().count(), 1);
        assert!(moved.join("db").is_dir());
        assert_unpublished(&moved);
    }

    #[test]
    fn parent_move_before_descriptor_check_leaves_staging_unpublished() {
        let fixture = Publication::new();
        let moved = fixture.root.join("moved");
        let error = fixture
            .publish_with(|check| {
                if check == 1 {
                    fs::rename(&fixture.parent, &moved).unwrap();
                    private_dir(&fixture.parent).unwrap();
                    private_dir(&fixture.target).unwrap();
                }
            })
            .unwrap_err();
        assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
        assert!(moved.join("target/db").is_dir());
        assert!(!moved.join("target").join(workspace_config::MARKER).exists());
        assert_eq!(
            fs::read(fixture.payload.join(workspace_config::MARKER)).unwrap(),
            FIXTURE_DESCRIPTOR.as_bytes()
        );
    }

    #[test]
    fn parent_replacement_after_last_prepublication_check_is_refused() {
        let fixture = Publication::new();
        let moved = fixture.root.join("moved");
        let error = fixture
            .publish_with(|check| {
                if check == 2 {
                    fs::rename(&fixture.parent, &moved).unwrap();
                    private_dir(&fixture.parent).unwrap();
                    private_dir(&fixture.target).unwrap();
                }
            })
            .unwrap_err();
        assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        assert!(fs::read_dir(&fixture.target).unwrap().next().is_none());
        assert_unpublished(&moved.join("target"));
    }

    #[test]
    fn competing_descriptor_is_never_clobbered() {
        let fixture = Publication::new();
        let error = fixture
            .publish_with(|check| {
                if check == 5 {
                    fs::write(fixture.target.join(workspace_config::MARKER), b"competing").unwrap();
                }
            })
            .unwrap_err();
        assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        assert_eq!(
            fs::read(fixture.target.join(workspace_config::MARKER)).unwrap(),
            b"competing"
        );
        assert_eq!(
            fs::read(fixture.payload.join(workspace_config::MARKER)).unwrap(),
            FIXTURE_DESCRIPTOR.as_bytes()
        );
    }

    #[test]
    fn publication_sentinel_creation_never_follows_or_replaces_a_symlink() {
        let fixture = Publication::new();
        let sentinel_name = workspace_config::INIT_PENDING.to_str().unwrap();
        let sentinel = fixture.target.join(sentinel_name);
        let other = fixture.root.join("keep");
        fs::write(&other, b"keep").unwrap();
        symlink(&other, &sentinel).unwrap();
        let target = open_directory(&fixture.target).unwrap();

        let error = create_publication_sentinel(&target, sentinel_name).unwrap_err();
        assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        assert_eq!(fs::read_link(&sentinel).unwrap(), other);
        assert_eq!(fs::read(other).unwrap(), b"keep");
    }

    #[test]
    fn changed_prepared_directory_is_not_published() {
        let fixture = Publication::new();
        let staged_assets = fixture.payload.join("assets");
        let error = fixture
            .publish_with(|check| {
                if check == 1 {
                    fs::rename(&staged_assets, fixture.root.join("original-assets")).unwrap();
                    private_dir(&staged_assets).unwrap();
                    fs::write(staged_assets.join("keep"), b"replacement").unwrap();
                }
            })
            .unwrap_err();
        assert!(matches!(error.code, ErrorCode::ConcurrentChange));
        assert_eq!(
            fs::read(staged_assets.join("keep")).unwrap(),
            b"replacement"
        );
        assert!(!fixture.target.join("assets").exists());
        assert!(!fixture.target.join(workspace_config::MARKER).exists());
    }

    #[test]
    fn missing_replaced_or_changed_git_repo_keeps_descriptor_unpublished() {
        for mode in ["missing", "replaced", "revision", "object", "tree"] {
            let fixture = Publication::new();
            let git = fixture.target.join("assets/.git");
            let error = fixture
                .publish_with(|check| {
                    if check == 3 {
                        if mode == "revision" {
                            fs::write(git.join("refs/heads/main"), b"unexpected revision").unwrap();
                        } else if mode == "object" {
                            fs::write(
                                git.join("objects/01").join(&FIXTURE_COMMIT[2..]),
                                b"replacement object",
                            )
                            .unwrap();
                        } else if mode == "tree" {
                            fs::remove_file(git.join("objects/4b").join(&EMPTY_GIT_TREE[2..]))
                                .unwrap();
                        } else {
                            let original = fixture.root.join("original-git");
                            fs::rename(&git, &original).unwrap();
                            if mode == "replaced" {
                                private_dir(&git).unwrap();
                                fs::write(git.join("keep"), b"replacement").unwrap();
                            }
                        }
                    }
                })
                .unwrap_err();
            if matches!(mode, "revision" | "object" | "tree") {
                assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
            } else {
                assert!(matches!(error.code, ErrorCode::ConcurrentChange));
            }
            assert_unpublished(&fixture.target);
            assert_eq!(
                fs::read(fixture.payload.join(workspace_config::MARKER)).unwrap(),
                FIXTURE_DESCRIPTOR.as_bytes()
            );
            if mode == "replaced" {
                assert_eq!(fs::read(git.join("keep")).unwrap(), b"replacement");
            }
        }
    }

    #[test]
    fn readers_refuse_paused_and_killed_publications() {
        for (pause, mode) in [
            (2, "complete"),
            (2, "killed"),
            (3, "complete"),
            (3, "moved"),
            (3, "replaced"),
            (3, "killed"),
            (5, "killed"),
            (5, "registered-killed"),
            (5, "registered-complete"),
        ] {
            let fixture = Publication::new();
            let ready = fixture.root.join("ready");
            let mut writer = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "workspace_init::linux::tests::publication_witness_child",
                    "--ignored",
                ])
                .env_clear()
                .env("HIVE_TEST_PUBLICATION_ROOT", &fixture.root)
                .env("HIVE_TEST_PUBLICATION_MODE", mode)
                .env("HIVE_TEST_PUBLICATION_PAUSE", pause.to_string())
                .env("XDG_CONFIG_HOME", fixture.root.join("config"))
                .env("XDG_STATE_HOME", fixture.root.join("xdg"))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            if !wait_for(&ready) {
                let _ = writer.kill();
                let output = writer.wait_with_output().unwrap();
                panic!("Writer never reached its final path check: {output:?}");
            }
            let moved = fixture.root.join("moved");
            let moved_target = moved.join("target");
            let observed = if mode == "moved" {
                fs::rename(&fixture.parent, &moved).unwrap();
                private_dir(&fixture.parent).unwrap();
                private_dir(&fixture.target).unwrap();
                fs::write(fixture.target.join("keep"), b"replacement parent").unwrap();
                &moved_target
            } else {
                &fixture.target
            };
            assert!(!observed.join(workspace_config::MARKER).exists());
            let registration = fixture.state().join("workspaces").join(FIXTURE_ID);
            if mode.starts_with("registered-") {
                let record: Value = serde_json::from_slice(
                    &fs::read(registration.join("active-root.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    record,
                    json!({
                        "version": 2, "workspace_id": FIXTURE_ID, "workspace_root": observed,
                    })
                );
                let lock = File::open(registration.join("lock")).unwrap();
                assert_eq!(lock.metadata().unwrap().mode() & 0o777, 0o600);
                assert_eq!(registration.metadata().unwrap().mode() & 0o777, 0o700);
                assert_eq!(
                    registration
                        .join("active-root.json")
                        .metadata()
                        .unwrap()
                        .mode()
                        & 0o777,
                    0o600
                );
                // SAFETY: The descriptor belongs to the open lock file.
                assert_eq!(
                    unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                    -1
                );
                assert_eq!(io::Error::last_os_error().kind(), io::ErrorKind::WouldBlock);
            }
            let pending = observed.join(workspace_config::INIT_PENDING.to_str().unwrap());
            if pause == 2 {
                assert!(pending.is_file());
                assert_incomplete(observed);
            } else {
                assert!(!pending.exists());
                assert_unpublished(observed);
            }

            if matches!(mode, "replaced" | "killed") {
                fs::rename(observed.join("db"), fixture.root.join("original-db")).unwrap();
                fs::create_dir(observed.join("db")).unwrap();
                fs::write(observed.join("db/keep"), b"replacement").unwrap();
            }
            if mode.ends_with("killed") {
                writer.kill().unwrap();
                assert!(!writer.wait().unwrap().success());
                assert!(!observed.join(workspace_config::MARKER).exists());
                if mode == "registered-killed" {
                    assert!(registration.join("active-root.json").is_file());
                }
            } else {
                fs::write(fixture.root.join("release"), b"go").unwrap();
                let output = writer.wait_with_output().unwrap();
                assert!(output.status.success(), "{output:?}");
            }
            if mode.ends_with("complete") {
                let candidate = workspace_config::read_explicit(observed).unwrap();
                assert_eq!(
                    candidate.workspace_id(),
                    "01900000-0000-7000-8000-000000000001"
                );
            } else if pause == 2 {
                assert!(pending.is_file());
                assert_incomplete(observed);
            } else {
                assert!(!pending.exists());
                assert_unpublished(observed);
            }
            if mode == "moved" {
                assert_eq!(
                    fs::read(fixture.target.join("keep")).unwrap(),
                    b"replacement parent"
                );
                assert_eq!(fs::read_dir(&fixture.target).unwrap().count(), 1);
            }
            if matches!(mode, "replaced" | "killed") {
                assert_eq!(fs::read(observed.join("db/keep")).unwrap(), b"replacement");
            }
        }
    }

    fn selection_error(path: &Path) -> HiveError {
        workspace_config::read_explicit(path)
            .err()
            .expect("workspace must be hidden")
    }

    fn assert_unpublished(path: &Path) {
        assert!(!path.join(workspace_config::MARKER).exists());
        assert!(matches!(selection_error(path).code, ErrorCode::NotFound));
    }

    fn assert_incomplete(path: &Path) {
        let error = selection_error(path);
        assert!(matches!(error.code, ErrorCode::InvalidConfig));
        assert_eq!(error.to_string(), "Workspace initialization is incomplete.");
    }

    fn wait_for(path: &Path) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if path.exists() {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    #[ignore = "subprocess witness invoked by the publication test"]
    fn publication_witness_child() {
        let Some(root) = std::env::var_os("HIVE_TEST_PUBLICATION_ROOT").map(PathBuf::from) else {
            return;
        };
        let pause = std::env::var("HIVE_TEST_PUBLICATION_PAUSE")
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mode = std::env::var("HIVE_TEST_PUBLICATION_MODE").unwrap();
        let state = root.join("xdg/hive");
        let result = publish_fixture(
            &root.join("parent/target"),
            &root.join("payload"),
            mode.starts_with("registered-").then_some(state.as_path()),
            |check| {
                if check == pause {
                    fs::write(root.join("ready"), b"writer paused").unwrap();
                    assert!(
                        wait_for(&root.join("release")),
                        "publication witness timed out"
                    );
                }
            },
            |_| Ok(()),
        );
        if matches!(mode.as_str(), "moved" | "replaced") {
            assert!(matches!(
                result.unwrap_err().code,
                ErrorCode::ConcurrentChange
            ));
        } else {
            result.unwrap();
        }
        if mode == "registered-complete" {
            use crate::cli::{CommonOptions, DoltTargetArgs};

            let (_, status) = crate::workspace_status::observe(
                &CommonOptions {
                    work_root: None,
                    workspace: Some(root.join("parent/target")),
                    project: None,

                    format: None,
                },
                &DoltTargetArgs {
                    workspace_id: None,
                    database: None,
                    port: None,
                },
            );
            let status = status.unwrap();
            assert_eq!(status["active_root"], "matched");
            assert_eq!(status["workspace_id"], FIXTURE_ID);
        }
    }

    #[test]
    fn initializers_cannot_lock_the_same_directory_twice() {
        let fixture = Publication::new();
        let first = open_directory(&fixture.target).unwrap();
        let second = open_directory(&fixture.target).unwrap();
        lock_target(&first).unwrap();
        assert!(matches!(
            lock_target(&second).unwrap_err().code,
            ErrorCode::ConcurrentChange
        ));
        // Release the lock explicitly before asserting immediate reacquisition
        // while other tests may be spawning child processes.
        // SAFETY: The first directory still owns its open descriptor.
        assert_eq!(unsafe { libc::flock(first.as_raw_fd(), libc::LOCK_UN) }, 0);
        drop(first);
        lock_target(&second).unwrap();
    }
}
