//! Pin an asset repository and verify objects without trusting checkout filters.

pub(super) mod bundle;
#[cfg(test)]
mod tests;

use super::{
    MAX_BLOB_BYTES, disable_status_filters, git_command, git_line, is_full_lowercase_oid,
    is_full_oid, relative_git_path, unavailable_blob,
};
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::{fs::File, io::Read};

use sha2::{Digest, Sha256};

use crate::config_file;
use crate::error::{ErrorCode, HiveError};

pub(crate) fn read_asset_blob(
    root: &crate::config_file::ScopedDirectory,
    revision: &str,
    relative: &Path,
) -> Result<Option<Vec<u8>>, HiveError> {
    let repository = AssetRepository::open(root)?;
    let body = repository.read(revision, relative)?;
    repository.verify_selection(root)?;
    Ok(body)
}

/// Bind current context to the explicitly selected clean asset HEAD.
pub(crate) struct PinnedAssets<'a> {
    root: &'a crate::config_file::ScopedDirectory,
    repository: AssetRepository,
    revision: &'a str,
}

impl<'a> PinnedAssets<'a> {
    pub(crate) fn open(
        root: &'a crate::config_file::ScopedDirectory,
        revision: &'a str,
    ) -> Result<Self, HiveError> {
        if !is_full_lowercase_oid(revision) {
            return Err(HiveError::new(
                ErrorCode::InvalidArgument,
                "Select an exact lowercase asset commit object ID.",
            ));
        }
        let repository = AssetRepository::open(root)?;
        let config = repository
            .git_dir
            .read(OsStr::new("config"))?
            .unwrap_or_default();
        let reader = AssetObjectReader::new(&repository.objects, &config, revision.len())?;
        let git = || reader.command();
        let tree = committed_asset_tree(&git, revision)?;
        verified_asset_object(&git, "tree", &tree, 1024 * 1024)?;
        let pinned = Self {
            root,
            repository,
            revision,
        };
        pinned.recheck()?;
        Ok(pinned)
    }

    pub(crate) fn read_blob(&self, relative: &Path) -> Result<Option<Vec<u8>>, HiveError> {
        self.repository.read(self.revision, relative)
    }

    pub(crate) fn recheck(&self) -> Result<(), HiveError> {
        self.check_status(false)
    }

    fn check_status(&self, include_ignored: bool) -> Result<(), HiveError> {
        self.repository.verify_selection(self.root)?;
        self.repository
            .check_clean(self.revision, include_ignored)?;
        self.repository.verify_selection(self.root)
    }
}

impl AssetRepository {
    fn check_clean(&self, revision: &str, include_ignored: bool) -> Result<(), HiveError> {
        let command = || self.status_command();
        let check_head = || {
            let head = execute_asset(command()?.args(["rev-parse", "--verify", "HEAD"]), 65, None)?;
            if !head.status.success() || git_line(&head.stdout) != Some(revision.as_bytes()) {
                return Err(HiveError::new(
                    ErrorCode::StaleRevision,
                    "The asset tree HEAD differs from the selected commit.",
                ));
            }

            Ok(())
        };
        check_head()?;
        let mut index = command()?;
        index.args(["ls-files", "-v", "-z"]);
        let index = execute_asset(&mut index, 4 * 1024 * 1024, None)?;
        // Lowercase tags mark assume-unchanged entries, and S marks skip-worktree.
        if !index.status.success()
            || index
                .stdout
                .split(|byte| *byte == 0)
                .filter(|entry| !entry.is_empty())
                .any(|entry| !entry.starts_with(b"H "))
        {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "The asset index cannot establish a clean worktree.",
            ));
        }

        let mut status = command()?;
        disable_status_filters(command()?, &mut status)?;
        status.arg("status");
        if include_ignored {
            status.arg("--ignored=matching");
        }
        let result = execute_asset(
            status.args([
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
                "--ignore-submodules=none",
            ]),
            4 * 1024 * 1024,
            None,
        )?;
        if !result.status.success() {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "Could not verify the selected asset worktree.",
            ));
        }
        if !result.stdout.is_empty() {
            return Err(HiveError::new(
                ErrorCode::DirtyConflict,
                "The selected asset worktree has staged, modified, or untracked entries.",
            ));
        }
        check_head()
    }
}

// Assets init fixes the Git object format to SHA-1.
pub(crate) const EMPTY_GIT_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub(crate) struct InitialAssetProof {
    commit: String,
    commit_digest: [u8; 32],
    tree_digest: [u8; 32],
}

impl InitialAssetProof {
    /// Pin the loose objects after the isolated runner has verified the initial commit.
    pub(crate) fn capture(git: &File, commit: String) -> Result<Self, HiveError> {
        let commit_digest = git_object_digest(git, &commit)?;
        let tree_digest = git_object_digest(git, EMPTY_GIT_TREE)?;
        Ok(Self {
            commit,
            commit_digest,
            tree_digest,
        })
    }

    pub(crate) fn commit(&self) -> &str {
        &self.commit
    }

    pub(crate) fn verify(&self, git: &File) -> Result<(), HiveError> {
        // The initial commit and empty tree are loose objects. Read their
        // recorded bytes and main reference through the pinned Git directory.
        let refs =
            config_file::open_scoped_directory(git, OsStr::new("refs"), &[OsStr::new("heads")])?
                .ok_or_else(unverified_asset_commit)?;
        if read_git_file(git, "HEAD", 128)? != b"ref: refs/heads/main\n"
            || read_git_file(&refs, "main", 128)? != format!("{}\n", self.commit).as_bytes()
            || git_object_digest(git, &self.commit)? != self.commit_digest
            || git_object_digest(git, EMPTY_GIT_TREE)? != self.tree_digest
        {
            return Err(unverified_asset_commit());
        }
        Ok(())
    }
}

fn git_object_digest(git: &File, commit: &str) -> Result<[u8; 32], HiveError> {
    let (fanout, object) = commit.split_at(2);
    let objects =
        config_file::open_scoped_directory(git, OsStr::new("objects"), &[OsStr::new(fanout)])?
            .ok_or_else(unverified_asset_commit)?;
    let bytes = read_git_file(&objects, object, 16 * 1024)?;
    Ok(Sha256::digest(bytes).into())
}

fn read_git_file(directory: &File, name: &str, limit: u64) -> Result<Vec<u8>, HiveError> {
    let mut bytes = Vec::new();
    config_file::open_regular_child(directory, OsStr::new(name))?
        .ok_or_else(unverified_asset_commit)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unverified_asset_commit())?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err(unverified_asset_commit());
    }
    Ok(bytes)
}

fn unverified_asset_commit() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "The prepared Git asset repository no longer matches its verified initial commit.",
    )
}

struct AssetRepository {
    assets: crate::config_file::ScopedDirectory,
    git_dir: crate::config_file::ScopedDirectory,
    objects: crate::config_file::ScopedDirectory,
}

impl AssetRepository {
    fn open(root: &crate::config_file::ScopedDirectory) -> Result<Self, HiveError> {
        let repository = Self::select_directories(root)?;
        repository.verify_layout()?;
        Ok(repository)
    }

    fn select_directories(root: &crate::config_file::ScopedDirectory) -> Result<Self, HiveError> {
        let assets = root.require_child_directory(OsStr::new("assets"))?;
        Self::select_worktree(assets)
    }

    fn select_worktree(assets: crate::config_file::ScopedDirectory) -> Result<Self, HiveError> {
        let git_dir = assets.require_child_directory(OsStr::new(".git"))?;
        let objects = git_dir.require_child_directory(OsStr::new("objects"))?;
        Ok(Self {
            assets,
            git_dir,
            objects,
        })
    }

    fn status_command(&self) -> Result<Command, HiveError> {
        use std::os::unix::ffi::OsStringExt;

        let mut command = isolated_git_command(Path::new("/"));
        // SAFETY: all callers run and reap the child while both directories are open.
        let git_dir = unsafe { self.git_dir.inherit_directory(&mut command)? };
        let assets = unsafe { self.assets.inherit_directory(&mut command)? };
        for (prefix, path) in [
            (b"--git-dir=".as_slice(), git_dir),
            (b"--work-tree=".as_slice(), assets),
        ] {
            let arg = [prefix, path.as_os_str().as_encoded_bytes()].concat();
            command.arg(std::ffi::OsString::from_vec(arg));
        }
        Ok(command)
    }

    fn verify_layout(&self) -> Result<(), HiveError> {
        if self.git_dir.contains(c"commondir")? {
            return Err(HiveError::new(
                ErrorCode::InvalidConfig,
                "The assets directory must have a dedicated Git repository.",
            ));
        }
        self.objects.verify_git_objects()
    }

    fn verify_selection(
        &self,
        root: &crate::config_file::ScopedDirectory,
    ) -> Result<(), HiveError> {
        use crate::config_file::ScopedDirectory;

        let changed = || {
            HiveError::new(
                ErrorCode::ConcurrentChange,
                "The selected assets Git repository or object-store layout changed during inspection.",
            )
        };
        self.verify_layout().map_err(|_| changed())?;
        let current_root = ScopedDirectory::open_absolute(&root.path).map_err(|_| changed())?;
        let current = Self::select_directories(&current_root).map_err(|_| changed())?;
        if !root.same_directory(&current_root)? || !self.same_worktree(&current)? {
            return Err(changed());
        }
        Ok(())
    }

    fn same_worktree(&self, current: &Self) -> Result<bool, HiveError> {
        Ok(self.assets.same_directory(&current.assets)?
            && self.git_dir.same_directory(&current.git_dir)?
            && self.objects.same_directory(&current.objects)?)
    }

    fn read(&self, revision: &str, relative: &Path) -> Result<Option<Vec<u8>>, HiveError> {
        validate_asset_blob_selection(revision, relative)?;
        let config = self.git_dir.read(OsStr::new("config"))?.unwrap_or_default();
        let reader = AssetObjectReader::new(&self.objects, &config, revision.len())?;
        read_committed_asset_blob(&|| reader.command(), revision, relative)
    }
}

struct AssetObjectReader<'a> {
    objects: &'a crate::config_file::ScopedDirectory,
    repository: tempfile::TempDir,
}

impl<'a> AssetObjectReader<'a> {
    fn new(
        objects: &'a crate::config_file::ScopedDirectory,
        config: &[u8],
        oid_width: usize,
    ) -> Result<Self, HiveError> {
        Self::new_in(objects, config, oid_width, Path::new("/tmp"))
    }

    fn new_in(
        objects: &'a crate::config_file::ScopedDirectory,
        config: &[u8],
        oid_width: usize,
        scratch: &Path,
    ) -> Result<Self, HiveError> {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let invalid_format = || {
            HiveError::new(
                ErrorCode::InvalidConfig,
                "The assets Git repository has an unsupported object format.",
            )
        };
        let version = asset_config_value(config, "core.repositoryformatversion", Some("int"))?;
        let format = asset_config_value(config, "extensions.objectformat", None)?;
        let format = match (version.as_deref(), format.as_deref()) {
            (None | Some(b"0" | b"1"), None | Some(b"sha1")) => "sha1",
            (Some(b"1"), Some(b"sha256")) => "sha256",
            _ => return Err(invalid_format()),
        };
        if oid_width != if format == "sha256" { 64 } else { 40 } {
            return Err(unavailable_blob());
        }

        // Git's object commands require repository metadata. Only the selected
        // object directory is shared with the source repository.
        let io_error = |_| {
            HiveError::new(
                ErrorCode::IoError,
                "Could not create isolated Git reader metadata.",
            )
        };
        let repository = tempfile::Builder::new()
            .prefix("hive-soul-git-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(scratch)
            .map_err(io_error)?;
        let path = repository.path();
        fs::create_dir(path.join("refs")).map_err(io_error)?;
        fs::write(path.join("HEAD"), b"ref: refs/heads/inspection\n").map_err(io_error)?;
        fs::write(
            path.join("config"),
            format!("[core]\nrepositoryformatversion = 1\nbare = true\n[extensions]\nobjectformat = {format}\n"),
        ).map_err(io_error)?;
        Ok(Self {
            objects,
            repository,
        })
    }

    fn command(&self) -> Result<Command, HiveError> {
        let path = self.repository.path();
        let mut command = isolated_git_command(path);
        command.arg("--git-dir=.");
        // SAFETY: The object directory remains open until all children are reaped.
        let objects = unsafe { self.objects.inherit_directory(&mut command)? };
        command.env("GIT_OBJECT_DIRECTORY", objects);
        Ok(command)
    }
}

fn validate_asset_blob_selection(revision: &str, relative: &Path) -> Result<(), HiveError> {
    if !is_full_oid(revision) {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "A snapshot requires a full Git commit object ID",
        ));
    }
    relative_git_path(relative)?;
    Ok(())
}

pub(crate) fn read_committed_asset_blob(
    git: &impl Fn() -> Result<Command, HiveError>,
    revision: &str,
    relative: &Path,
) -> Result<Option<Vec<u8>>, HiveError> {
    validate_asset_blob_selection(revision, relative)?;
    let mut oid = committed_asset_tree(git, revision)?;
    let mut path = relative.components().peekable();
    while let Some(component) = path.next() {
        let tree = verified_asset_object(git, "tree", &oid, 1024 * 1024)?;
        let Some(child) = asset_tree_child(
            &tree,
            component.as_os_str().as_encoded_bytes(),
            revision.len() / 2,
            path.peek().is_none(),
        )?
        else {
            return Ok(None);
        };
        oid = child;
    }
    verified_asset_object(git, "blob", &oid, MAX_BLOB_BYTES).map(Some)
}

fn committed_asset_tree(
    git: &impl Fn() -> Result<Command, HiveError>,
    revision: &str,
) -> Result<String, HiveError> {
    let commit = verified_asset_object(git, "commit", &revision.to_ascii_lowercase(), 1024 * 1024)?;
    commit
        .split(|byte| *byte == b'\n')
        .next()
        .and_then(|line| line.strip_prefix(b"tree "))
        .and_then(|oid| std::str::from_utf8(oid).ok())
        .filter(|oid| oid.len() == revision.len() && is_full_oid(oid))
        .map(str::to_ascii_lowercase)
        .ok_or_else(unavailable_blob)
}

fn verified_asset_object(
    git: &impl Fn() -> Result<Command, HiveError>,
    kind: &str,
    oid: &str,
    limit: usize,
) -> Result<Vec<u8>, HiveError> {
    // The batch response identifies the exact object and its type without
    // peeling tags or interpreting a commit as a tree.
    let mut result = execute_asset(
        git()?.arg("cat-file").arg("--batch"),
        limit + 96, // OID, type, decimal size, and line delimiters.
        Some(format!("{oid}\n").as_bytes()),
    )?;
    if !result.status.success() {
        return Err(unavailable_blob());
    }
    let mut response = result.stdout.splitn(2, |byte| *byte == b'\n');
    let header = response.next().ok_or_else(unavailable_blob)?;
    let body = response.next().ok_or_else(unavailable_blob)?;
    let size = header
        .strip_prefix(format!("{oid} {kind} ").as_bytes())
        .and_then(|size| std::str::from_utf8(size).ok())
        .and_then(|size| size.parse::<usize>().ok())
        .ok_or_else(unavailable_blob)?;
    let body = body.strip_suffix(b"\n").ok_or_else(unavailable_blob)?;
    if body.len() != size {
        return Err(unavailable_blob());
    }
    if size > limit {
        return Err(asset_output_too_large());
    }
    let hash = execute_asset(
        git()?.args(["hash-object", "-t", kind, "--stdin", "--no-filters"]),
        65,
        Some(body),
    )?;
    if !hash.status.success() || git_line(&hash.stdout) != Some(oid.as_bytes()) {
        return Err(unavailable_blob());
    }
    let start = header.len() + 1;
    result.stdout.drain(..start);
    result.stdout.pop();
    Ok(result.stdout)
}

fn isolated_git_command(root: &Path) -> Command {
    let mut command = git_command(root);
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    command
}

fn asset_config_value(
    config: &[u8],
    key: &str,
    value_type: Option<&str>,
) -> Result<Option<Vec<u8>>, HiveError> {
    let mut command = isolated_git_command(Path::new("/"));
    command.args(["--git-dir=/dev/null", "config", "--file=-", "--no-includes"]);
    if let Some(value_type) = value_type {
        command.args(["--type", value_type]);
    }
    let output = execute_asset(command.args(["--get", key]), 32, Some(config))?;
    match output.status.code() {
        Some(0) if git_line(&output.stdout).is_some() => {
            Ok(git_line(&output.stdout).map(<[u8]>::to_vec))
        }
        Some(1) if output.stdout.is_empty() => Ok(None),
        _ => Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "Could not determine the assets Git repository format.",
        )),
    }
}

struct AssetTreeEntry<'a> {
    mode: &'a [u8],
    name: &'a [u8],
    oid: &'a [u8],
}

impl AssetTreeEntry<'_> {
    fn hex_oid(&self) -> String {
        use std::fmt::Write;

        let mut hex = String::with_capacity(2 * self.oid.len());
        for byte in self.oid {
            write!(hex, "{byte:02x}").expect("writing to a string cannot fail");
        }
        hex
    }
}

fn take_asset_tree_entry<'a>(
    tree: &mut &'a [u8],
    oid_bytes: usize,
) -> Result<AssetTreeEntry<'a>, HiveError> {
    // Each raw tree entry is "<mode> <name>\0" plus a binary object ID.
    let mut parts = tree.splitn(2, |byte| *byte == 0);
    let header = parts.next().ok_or_else(unavailable_blob)?;
    let rest = parts.next().ok_or_else(unavailable_blob)?;
    let mut header = header.splitn(2, |byte| *byte == b' ');
    let mode = header.next().ok_or_else(unavailable_blob)?;
    let name = header.next().ok_or_else(unavailable_blob)?;
    let (oid, rest) = rest
        .split_at_checked(oid_bytes)
        .ok_or_else(unavailable_blob)?;
    *tree = rest;
    Ok(AssetTreeEntry { mode, name, oid })
}

fn asset_tree_child(
    mut tree: &[u8],
    name: &[u8],
    oid_bytes: usize,
    leaf: bool,
) -> Result<Option<String>, HiveError> {
    let mut found = None;
    while !tree.is_empty() {
        let entry = take_asset_tree_entry(&mut tree, oid_bytes)?;
        if entry.name != name {
            continue;
        }
        if found.is_some() {
            return Err(unavailable_blob());
        }
        let matches_path_type = if leaf {
            matches!(entry.mode, b"100644" | b"100755")
        } else {
            entry.mode == b"40000"
        };
        if !matches_path_type {
            return Err(HiveError::new(
                ErrorCode::InvalidConfig,
                "The committed Soul path must use directories and end in a regular file.",
            ));
        }
        found = Some(entry.hex_oid());
    }
    Ok(found)
}

fn execute_asset(
    command: &mut Command,
    limit: usize,
    input: Option<&[u8]>,
) -> Result<Output, HiveError> {
    use std::io::{Read, Write};

    command.stderr(Stdio::null()).stdout(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let io_error = || {
        HiveError::new(
            ErrorCode::IoError,
            "Could not read the assets Git subprocess",
        )
    };
    let mut child = command.spawn().map_err(|_| io_error())?;
    let mut stdout = Vec::new();
    let collected = (|| {
        if let Some(input) = input {
            // These calls either consume all input first or send a single short OID.
            child.stdin.take().expect("piped stdin").write_all(input)?;
        }
        child
            .stdout
            .take()
            .expect("piped stdout")
            .take(limit as u64 + 1)
            .read_to_end(&mut stdout)
    })();
    let overflow = stdout.len() > limit;
    if collected.is_err() || overflow {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| io_error())?;
    collected.map_err(|_| io_error())?;
    if overflow {
        return Err(asset_output_too_large());
    }
    Ok(Output {
        status,
        stdout,
        stderr: Vec::new(),
    })
}

fn asset_output_too_large() -> HiveError {
    HiveError::new(
        ErrorCode::InvalidConfig,
        "Git output for committed asset inspection exceeds its size limit.",
    )
}
