//! Version 1 uses the original manifest as its only file table. A big-endian
//! u32 length, manifest bytes and one flag (optional empty conversation bots
//! directory) precede raw files in path order. Directory and file types and
//! modes are implicit. No general archive extractor or decompressor runs.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use serde::Deserialize;
use tempfile::TempDir;

use super::{MAX_ARCHIVE_BYTES, digest, invalid, io_error};
use crate::config_file::ScopedDirectory;
use crate::config_git::is_full_lowercase_oid;
use crate::dolt::{
    DOLT_VERSION, conversation_archive, is_commit_hash, is_uuid, is_uuid_v7,
    supported_storage_schema,
};
use crate::error::HiveError;
use crate::workspace_backup::{DigestEntry, MAX_FILES, MAX_MANIFEST_BYTES};
use crate::workspace_init::fd_path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format_version: u32,
    workspace_id: String,
    storage_schema_version: u32,
    dolt_version: String,
    dolt_commit: String,
    asset_git_commit: String,
    policy_revision: String,
    #[serde(rename = "created_at_unix_seconds")]
    _created: u64,
    consistency_state: String,
    conversations_included: bool,
    #[serde(default, deserialize_with = "crate::config_file::present")]
    conversations: Option<Conversations>,
    files: Vec<DigestEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Conversations {
    files: Vec<Snapshot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    workspace_id: String,
    bot_id: String,
    bot_slug: String,
    conversation_id: String,
    path: String,
    bytes: u64,
    sha256: String,
}

struct Layout {
    directories: BTreeSet<String>,
    files: BTreeMap<String, DigestEntry>,
    size: usize,
}

impl Layout {
    fn parse(bytes: &[u8], bots: bool) -> Result<Self, HiveError> {
        let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        if !matches!(
            (
                manifest.format_version,
                manifest.conversations_included,
                &manifest.conversations
            ),
            (1, false, None) | (conversation_archive::FORMAT_VERSION, true, Some(_))
        ) || !supported_storage_schema(manifest.storage_schema_version)
            || manifest.dolt_version != DOLT_VERSION
            || manifest.consistency_state != "verified_stopped_committed"
            || !is_uuid(&manifest.workspace_id)
            || !is_commit_hash(&manifest.dolt_commit)
            || !is_full_lowercase_oid(&manifest.asset_git_commit)
            || manifest.policy_revision.len() != 40
            || !is_full_lowercase_oid(&manifest.policy_revision)
            || manifest.files.len() > MAX_FILES
            || (bots && !manifest.conversations_included)
        {
            return Err(invalid());
        }
        let mut layout = Self {
            directories: BTreeSet::from(["dolt".into(), "dolt/oldgen".into()]),
            files: BTreeMap::new(),
            size: 0,
        };
        for entry in manifest.files {
            if entry.path != "assets.bundle" {
                let (base, name) = entry.path.rsplit_once('/').ok_or_else(invalid)?;
                if !matches!(base, "dolt" | "dolt/oldgen")
                    || !(name == "manifest"
                        || is_commit_hash(name.strip_suffix(".darc").unwrap_or(name)))
                {
                    return Err(invalid());
                }
            }
            layout.add(entry)?;
        }
        if !layout.files.contains_key("assets.bundle")
            || !layout.files.contains_key("dolt/manifest")
        {
            return Err(invalid());
        }
        if let Some(section) = manifest.conversations {
            layout.directories.insert("conversations".into());
            if bots {
                layout.directories.insert("conversations/bots".into());
            }
            if section.files.len() > MAX_FILES || (!bots && !section.files.is_empty()) {
                return Err(invalid());
            }
            for entry in section.files {
                let directory = format!("conversations/bots/{}", entry.bot_id);
                if entry.workspace_id != manifest.workspace_id
                    || !is_uuid_v7(&entry.bot_id)
                    || !is_uuid_v7(&entry.conversation_id)
                    || entry.bot_slug.is_empty()
                    || entry.path != format!("{directory}/{}.md", entry.conversation_id)
                {
                    return Err(invalid());
                }
                layout.directories.insert(directory);
                layout.add(DigestEntry {
                    path: entry.path,
                    bytes: entry.bytes,
                    sha256: entry.sha256,
                })?;
            }
        }
        Ok(layout)
    }

    fn add(&mut self, entry: DigestEntry) -> Result<(), HiveError> {
        if entry.bytes == 0
            || entry.bytes > (MAX_ARCHIVE_BYTES - self.size) as u64
            || entry.sha256.len() != 64
            || !is_full_lowercase_oid(&entry.sha256)
        {
            return Err(invalid());
        }
        self.size += entry.bytes as usize;
        if self.files.insert(entry.path.clone(), entry).is_some() {
            return Err(invalid());
        }
        Ok(())
    }

    // Check every directory, including empty ones, and reject unlisted data.
    fn inspect(&self, directory: &ScopedDirectory, prefix: &str) -> Result<usize, HiveError> {
        private(directory.directory_file(), 0o700)?;
        let mut count = 0;
        for entry in fs::read_dir(fd_path(directory.directory_file())).map_err(io_error)? {
            let name = entry.map_err(io_error)?.file_name();
            let path = format!("{prefix}{}", name.to_str().ok_or_else(invalid)?);
            if self.directories.contains(&path) {
                let child = directory.require_child_directory(&name)?;
                count += self.inspect(&child, &format!("{path}/"))?;
            } else if path != "manifest.json" && !self.files.contains_key(&path) {
                return Err(invalid());
            }
            count += 1;
        }
        Ok(count)
    }
}

fn private(file: &File, mode: u32) -> Result<(), HiveError> {
    let meta = file.metadata().map_err(io_error)?;
    // SAFETY: geteuid has no preconditions.
    if meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o7777 != mode
        || (meta.is_file() && meta.nlink() != 1)
    {
        return Err(invalid());
    }
    Ok(())
}

fn append(
    root: &ScopedDirectory,
    path: &str,
    limit: usize,
    data: &mut Vec<u8>,
) -> Result<(), HiveError> {
    let mut parts = path.split('/');
    let name = OsStr::new(parts.next_back().ok_or_else(invalid)?);
    let mut parent = None;
    for part in parts {
        parent = Some(
            parent
                .as_ref()
                .unwrap_or(root)
                .require_child_directory(OsStr::new(part))?,
        );
    }
    let file = parent
        .as_ref()
        .unwrap_or(root)
        .open_regular(name)?
        .ok_or_else(invalid)?;
    private(&file, 0o600)?;
    let start = data.len();
    file.take(limit as u64 + 1)
        .read_to_end(data)
        .map_err(io_error)?;
    if data.len() - start > limit {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn pack(path: &Path, data: &mut Vec<u8>) -> Result<(), HiveError> {
    let root = ScopedDirectory::open_absolute(path)?;
    let mut manifest = Vec::new();
    append(&root, "manifest.json", MAX_MANIFEST_BYTES, &mut manifest)?;
    let bots = root
        .open_directory(&[OsStr::new("conversations"), OsStr::new("bots")])?
        .is_some();
    let layout = Layout::parse(&manifest, bots)?;
    if layout.inspect(&root, "")? != layout.directories.len() + layout.files.len() + 1
        || data.len() + 5 + manifest.len() + layout.size > MAX_ARCHIVE_BYTES
    {
        return Err(invalid());
    }
    data.extend_from_slice(&(manifest.len() as u32).to_be_bytes());
    data.extend_from_slice(&manifest);
    data.push(u8::from(bots));
    data.reserve_exact(layout.size);
    for entry in layout.files.values() {
        let start = data.len();
        append(&root, &entry.path, entry.bytes as usize, data)?;
        if data.len() - start != entry.bytes as usize || digest(&data[start..]) != entry.sha256 {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn unpack(data: &[u8]) -> Result<TempDir, HiveError> {
    let (size, data) = data.split_first_chunk::<4>().ok_or_else(invalid)?;
    let length = u32::from_be_bytes(*size) as usize;
    if length > MAX_MANIFEST_BYTES {
        return Err(invalid());
    }
    let (manifest, data) = data.split_at_checked(length).ok_or_else(invalid)?;
    let (&bots @ (0 | 1), mut data) = data.split_first().ok_or_else(invalid)? else {
        return Err(invalid());
    };
    let layout = Layout::parse(manifest, bots == 1)?;
    if data.len() != layout.size {
        return Err(invalid());
    }
    let stage = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(io_error)?;
    for path in &layout.directories {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(stage.path().join(path))
            .map_err(io_error)?;
    }
    let write = |path: &str, content: &[u8]| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(stage.path().join(path))
            .and_then(|mut file| file.write_all(content))
            .map_err(io_error)
    };
    write("manifest.json", manifest)?;
    for entry in layout.files.values() {
        let (bytes, rest) = data.split_at(entry.bytes as usize);
        if digest(bytes) != entry.sha256 {
            return Err(invalid());
        }
        write(&entry.path, bytes)?;
        data = rest;
    }
    Ok(stage)
}
