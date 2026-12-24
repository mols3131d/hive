//! Publish a staged workspace, keeping the descriptor hidden until verification succeeds.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, OpenOptionsExt};

use super::directory::{
    dir_metadata, fd_path, rename_entry, require_entries, sync_directory, sync_tree, verify_entry,
};
use super::{PAYLOAD_ENTRIES, Prepared, io_error};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::config;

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
        config::verify_bootstrap_layout(target)?;
        self.asset_proof.verify(&self.git)
    }
}

pub(super) fn publish(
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
    let pending_name = config::INIT_PENDING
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
    if unsafe { libc::unlinkat(target.as_raw_fd(), config::INIT_PENDING.as_ptr(), 0) } != 0 {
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
    verify_entry(payload, config::MARKER, descriptor)?;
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
            verify_entry(payload, config::MARKER, descriptor)?;
            verify_descriptor_bytes(descriptor, descriptor_bytes)?;
            check_path()?;
        }
        move_entry(payload, target, config::MARKER)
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

pub(super) fn create_publication_sentinel(target: &File, name: &str) -> Result<File, HiveError> {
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

fn move_entry(source: &File, target: &File, name: &str) -> Result<(), HiveError> {
    rename_entry(source, name, target, name)
}
