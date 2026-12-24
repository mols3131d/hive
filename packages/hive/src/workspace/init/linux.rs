use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use serde_json::{Value, json};

use crate::config_git::InitialAssetProof;
use crate::diagnostics::{self, Stage};
use crate::dolt::{DOLT_VERSION, STORAGE_SCHEMA_VERSION};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::json_path;
use crate::workspace::config;

mod bootstrap;
mod directory;
mod publication;
mod registration;
mod target;
mod tools;

#[cfg(test)]
mod tests;

pub(crate) use directory::{
    fd_path, lock_target, require_entries, same_directory, sync_tree, sync_tree_with_links,
};
use directory::{open_directory, sync_directory, verify_entry};
use publication::publish;
pub(crate) use registration::{register_import, reserve_state};
use target::{absolute_target, check_target_path, inspect};
pub(crate) use target::{
    check_target_access, inspect_empty_target, inspect_target_parent, verify_target_directory,
};
pub(crate) use tools::{Installed, probe_versions, restrict_db_modes};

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
    let stage_name = format!("{}{workspace_id}", config::INIT_STAGE_PREFIX);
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
        let descriptor =
            config::bootstrap_descriptor(&workspace_id, POLICY_REVISION, STORAGE_SCHEMA_VERSION);
        let mut marker = OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .mode(0o600)
            .open(payload.join(config::MARKER))
            .map_err(|_| io_error("Could not create the staged workspace descriptor."))?;
        marker
            .write_all(descriptor.as_bytes())
            .map_err(|_| io_error("Could not write the staged workspace descriptor."))?;
        let mut bytes = Vec::new();
        marker
            .rewind()
            .and_then(|()| marker.read_to_end(&mut bytes))
            .map_err(|_| io_error("Could not read the staged workspace descriptor."))?;
        config::verify_descriptor(&bytes)?;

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
