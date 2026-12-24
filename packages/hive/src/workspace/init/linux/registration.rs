use super::directory::{
    dir_metadata, fd_path, lock_target, open_directory, rename_entry, require_entries,
    same_directory, same_inode, sync_directory, verify_entry,
};
use super::target::{
    refuse_workspace_ancestor, require_local_filesystem, require_trusted_component,
};
use crate::config_file::{MAX_FILE_BYTES, ScopedDirectory};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{absolute_env, json_path};
use crate::workspace::config::xdg_root;
use crate::workspace::state::Registration;

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

const ACTIVE_ROOT: &str = "active-root.json";
const TEMP_RECORD: &str = "active-root.json.tmp";

pub(super) struct FreshRegistration {
    workspaces: PathBuf,
    record: Registration,
}

impl FreshRegistration {
    pub(super) fn resolve(root: &Path, id: &str) -> Result<Self, HiveError> {
        let state = xdg_root(
            "XDG_STATE_HOME",
            absolute_env("HOME").as_deref(),
            ".local/state",
        )?;
        let registration = Self::new(&state, root, id)?;
        // Reject an unsafe existing namespace before init stages or moves
        // any payload. Publication checks the opened directories again.
        match ScopedDirectory::open_absolute(&state) {
            Ok(namespace) => {
                require_private_directory(namespace.handle())?;
                if let Some(parent) = namespace.open_child_directory(OsStr::new("workspaces"))? {
                    require_private_directory(parent.handle())?;
                }
            }
            Err(error) if matches!(error.code, ErrorCode::NotFound) => {}
            Err(error) => return Err(error),
        }
        Ok(registration)
    }

    pub(super) fn new(state: &Path, root: &Path, id: &str) -> Result<Self, HiveError> {
        let root: PathBuf = root.components().collect();
        let state: PathBuf = state.components().collect();
        let workspaces = state.join("workspaces");
        if workspaces.join(id).starts_with(&root)
            || state.components().any(|part| part == Component::ParentDir)
        {
            return Err(refused(
                "Runtime state requires a path outside the workspace without parent traversal.",
            ));
        }
        Ok(Self {
            workspaces,
            record: Registration {
                version: 2,
                workspace_id: id.to_owned(),
                workspace_root: json_path(&root)?.to_owned(),
            },
        })
    }

    fn encode(&self) -> Result<Vec<u8>, HiveError> {
        let bytes = serde_json::to_vec(&self.record)
            .map_err(|_| refused("Could not encode the active-root registration."))?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(refused(
                "The active-root registration exceeds its size limit.",
            ));
        }

        Ok(bytes)
    }

    pub(super) fn publish(&self, target: &File) -> Result<Published, HiveError> {
        let bytes = self.encode()?;
        let workspaces = open_state_parent(&self.workspaces, Some(target))?;
        let id = &self.record.workspace_id;
        // Exclusive UUID directory creation refuses any previous or partial
        // state, including an empty directory, without touching its lock.
        create_directory(&workspaces, id.as_ref()).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                refused("Runtime state already exists for the fresh workspace ID.")
            } else {
                state_io(error)
            }
        })?;

        (|| {
            let state = open_directory(&fd_path(&workspaces).join(id))?;
            require_private_directory(&state)?;
            let lock = lock(&state)?;
            let mut record = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(fd_path(&state).join(TEMP_RECORD))
                .map_err(state_io)?;
            record.write_all(&bytes).map_err(state_io)?;
            record.sync_all().map_err(state_io)?;
            require_entries(&state, &["lock", TEMP_RECORD])?;
            verify_entry(&state, TEMP_RECORD, &record)?;
            rename_entry(&state, TEMP_RECORD, &state, ACTIVE_ROOT)?;
            sync_directory(&state)?;
            sync_directory(&workspaces)?;
            Ok(Published {
                files: RegistrationFiles {
                    state,
                    lock,
                    record,
                },
                path: self.workspaces.join(id),
                bytes,
            })
        })()
        .map_err(|error: HiveError| {
            HiveError::new(
                error.code,
                format!("{error} Incomplete runtime state for {id} was preserved."),
            )
        })
    }
}

pub(super) struct Published {
    files: RegistrationFiles,
    path: PathBuf,
    bytes: Vec<u8>,
}

impl Published {
    pub(super) fn preserved(&self, error: HiveError) -> HiveError {
        let id = self
            .path
            .file_name()
            .expect("workspace ID component")
            .to_string_lossy();
        HiveError::new(
            error.code,
            format!("{error} Runtime state for {id} was preserved."),
        )
    }

    pub(super) fn verify(&self) -> Result<(), HiveError> {
        let current = ScopedDirectory::open_absolute(&self.path)?;
        self.files.verify(&current, &self.bytes)
    }
}

struct RegistrationFiles {
    state: File,
    lock: File,
    record: File,
}

impl RegistrationFiles {
    fn verify(&self, current: &ScopedDirectory, bytes: &[u8]) -> Result<(), HiveError> {
        if !same_directory(current.handle(), &self.state)? {
            return Err(refused("The fresh workspace state directory changed."));
        }
        verify_entry(&self.state, "lock", &self.lock)?;
        verify_entry(&self.state, ACTIVE_ROOT, &self.record)?;
        if current.read(OsStr::new(ACTIVE_ROOT))?.as_deref() != Some(bytes) {
            return Err(refused("The fresh active-root registration changed."));
        }
        Ok(())
    }
}

// Publish a receiver's first, blocked registration together with its lock.
// A crash before the no-replace rename leaves the UUID free for a retry.
pub(crate) fn reserve_state(id: &str, bytes: &[u8]) -> Result<(), HiveError> {
    crate::local_path::check_layout()?;
    let path = xdg_root(
        "XDG_STATE_HOME",
        absolute_env("HOME").as_deref(),
        ".local/state",
    )?
    .join("workspaces");
    if !crate::dolt::is_uuid(id) || path.components().any(|part| part == Component::ParentDir) {
        return Err(refused("Invalid receiver state path or workspace ID."));
    }
    let parent = open_state_parent(&path, None)?;
    let (staging, _files) = stage_state(&parent, bytes)?;
    crate::local_path::check_layout()?;
    publish_state(&parent, staging_name(staging.path()), id)
}

// Publish only a fully verified, locked workspace. A failure between the two
// renames leaves an inactive copy without claiming writer authority.
pub(crate) fn register_import(
    source: &Path,
    root: &Path,
    id: &str,
    publish_workspace: impl FnOnce() -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    crate::local_path::check_layout()?;
    let registration = FreshRegistration::resolve(root, id)?;
    if registration.workspaces.starts_with(source) {
        return Err(refused("Development state must be outside the backup."));
    }
    publish_import(&registration, publish_workspace, |parent, name, id| {
        crate::local_path::check_layout()?;
        publish_state(parent, name, id)
    })
}

fn publish_import(
    registration: &FreshRegistration,
    publish_workspace: impl FnOnce() -> Result<(), HiveError>,
    publish_registration: impl FnOnce(&File, &str, &str) -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    let id = &registration.record.workspace_id;
    let bytes = registration.encode()?;
    let path = &registration.workspaces;
    let parent = open_state_parent(path, None)?;
    let (staging, files) = stage_state(&parent, &bytes)?;
    // Serialize concurrent imports of this UUID across different targets.
    lock_target(&parent)?;
    match fs::symlink_metadata(fd_path(&parent).join(id)) {
        Ok(_) => {
            return Err(HiveError::new(
                ErrorCode::AlreadyExists,
                "This workspace already has development runtime state.",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(state_io(error)),
    }
    publish_workspace()?;

    // Once the copy is visible, retain evidence on failure. A TempDir cleanup
    // by name could remove a replacement in a changed state tree.
    let staged = staging.keep();
    let name = staging_name(&staged);
    let verify = |entry: &str| {
        let current = ScopedDirectory::open_absolute(path)?;
        if !same_directory(current.handle(), &parent)? {
            return Err(refused("The development state parent changed."));
        }
        let state = current.require_child_directory(OsStr::new(entry))?;
        files.verify(&state, &bytes)
    };
    let uncertain = |_| {
        HiveError::new(
            ErrorCode::UnknownWriteOutcome,
            "The development copy was published, but its registration could not be confirmed. \
             Check hive-dev workspace status --workspace <target> before retrying.",
        )
    };
    verify(name).map_err(uncertain)?;
    publish_registration(&parent, name, id).map_err(uncertain)?;
    verify(id).map_err(uncertain)
}

fn stage_state(
    parent: &File,
    bytes: &[u8],
) -> Result<(tempfile::TempDir, RegistrationFiles), HiveError> {
    let staging = tempfile::Builder::new()
        .prefix(".hive-receiver-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(fd_path(parent))
        .map_err(state_io)?;
    let state = open_directory(staging.path())?;
    require_private_directory(&state)?;
    let lock = lock(&state)?;
    let mut record = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(staging.path().join(ACTIVE_ROOT))
        .map_err(state_io)?;
    record.write_all(bytes).map_err(state_io)?;
    record.sync_all().map_err(state_io)?;
    sync_directory(&state)?;
    Ok((
        staging,
        RegistrationFiles {
            state,
            lock,
            record,
        },
    ))
}

fn staging_name(staged: &Path) -> &str {
    staged
        .file_name()
        .and_then(OsStr::to_str)
        .expect("ASCII staging name")
}

fn publish_state(parent: &File, name: &str, id: &str) -> Result<(), HiveError> {
    rename_entry(parent, name, parent, id)?;
    sync_directory(parent)
}

fn open_state_parent(path: &Path, target: Option<&File>) -> Result<File, HiveError> {
    let target = target.map(dir_metadata).transpose()?;
    let mut directory = open_directory(Path::new("/"))?;
    let check_ancestry = |directory: &File| {
        refuse_workspace_ancestor(directory).map_err(|error| {
            HiveError::new(
                error.code,
                format!("Unsafe runtime state ancestry. {error}"),
            )
        })
    };
    check_ancestry(&directory)?;
    let root = dir_metadata(&directory)?;
    let mut traversed = PathBuf::from("/");
    let private_start = path.components().count() - 2; // namespace/workspaces
    for (index, component) in path.components().enumerate() {
        let Component::Normal(name) = component else {
            continue;
        };
        let entry = fd_path(&directory).join(name);
        let child = match open_directory(&entry) {
            Err(error) if matches!(error.code, ErrorCode::NotFound) => {
                require_local_filesystem(&directory)?;
                match create_directory(&directory, name) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(state_io(error)),
                }
                open_directory(&entry)?
            }
            result => result?,
        };
        traversed.push(name);
        let metadata = dir_metadata(&child)?;
        if target
            .as_ref()
            .is_some_and(|target| same_inode(&metadata, target))
        {
            return Err(refused("Runtime state must be outside the workspace."));
        }
        require_trusted_component(&child, &traversed, &metadata, &root)?;
        if index >= private_start {
            require_private_directory(&child)?;
        }
        check_ancestry(&child)?;
        // An existing child may have just been created by another init
        // whose sync is still pending. Persist this link before descending.
        sync_directory(&directory)?;
        directory = child;
    }
    require_local_filesystem(&directory)?;
    Ok(directory)
}

fn create_directory(parent: &File, name: &OsStr) -> io::Result<()> {
    DirBuilder::new()
        .mode(0o700)
        .create(fd_path(parent).join(name))
}

fn require_private_directory(directory: &File) -> Result<(), HiveError> {
    let metadata = dir_metadata(directory)?;
    // SAFETY: geteuid takes no arguments.
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o777 != 0o700 {
        return Err(refused(
            "Runtime state requires an owned directory with mode 0700.",
        ));
    }
    Ok(())
}

// Same stable inode, file constraints and nonblocking flock as workspace
// start/stop. The file is never replaced or removed.
fn lock(state: &File) -> Result<File, HiveError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(fd_path(state).join("lock"))
        .map_err(state_io)?;
    let metadata = file.metadata().map_err(state_io)?;
    // SAFETY: geteuid takes no arguments.
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o777 != 0o600
        || metadata.nlink() != 1
    {
        return Err(refused(
            "Runtime state requires a private, unshared file with mode 0600.",
        ));
    }
    // SAFETY: The returned file keeps the descriptor open and locked.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::WouldBlock {
            Err(HiveError::new(
                ErrorCode::LockBusy,
                "The workspace lifecycle lock is busy.",
            ))
        } else {
            Err(state_io(error))
        };
    }
    Ok(file)
}

fn refused(message: &str) -> HiveError {
    HiveError::new(ErrorCode::AuthorityUnverified, message)
}

fn state_io(error: io::Error) -> HiveError {
    HiveError::new(
        ErrorCode::IoError,
        format!("Workspace registration I/O failed ({:?}).", error.kind()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_refuses_a_replaced_state_parent_after_workspace_publication() {
        check_replaced_parent(false);
    }

    #[test]
    fn import_rechecks_the_state_parent_after_registration_publication() {
        check_replaced_parent(true);
    }

    fn check_replaced_parent(after_rename: bool) {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("copy");
        let id = "01900000-0000-7000-8000-000000000001";
        let registration =
            FreshRegistration::new(&fixture.path().join("state/hive-dev"), &root, id).unwrap();
        let parent = &registration.workspaces;
        let moved = parent.with_file_name("moved");
        let replace = || {
            fs::rename(parent, &moved).unwrap();
            DirBuilder::new().mode(0o700).create(parent).unwrap();
            fs::write(parent.join("unrelated"), "keep").unwrap();
        };
        let error = publish_import(
            &registration,
            || {
                fs::create_dir(&root).unwrap();
                if !after_rename {
                    replace();
                }
                Ok(())
            },
            |directory, name, id| {
                assert!(after_rename, "must not publish into a displaced directory");
                publish_state(directory, name, id)?;
                replace();
                Ok(())
            },
        )
        .unwrap_err();

        assert!(matches!(error.code, ErrorCode::UnknownWriteOutcome));
        assert!(error.to_string().contains("workspace status"));
        assert!(root.is_dir());
        assert_eq!(fs::read(parent.join("unrelated")).unwrap(), b"keep");
        assert!(!parent.join(id).exists());
        assert_eq!(moved.join(id).exists(), after_rename);
        let preserved = fs::read_dir(moved).unwrap().next().unwrap().unwrap().path();
        assert!(preserved.join("lock").is_file());
        assert_eq!(
            fs::read(preserved.join(ACTIVE_ROOT)).unwrap(),
            registration.encode().unwrap()
        );
    }
}
