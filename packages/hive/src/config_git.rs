//! Inspect local Git configuration and expose Linux asset operations.

#[cfg(target_os = "linux")]
mod assets;
#[cfg(target_os = "linux")]
pub(crate) use assets::{
    EMPTY_GIT_TREE, InitialAssetProof, PinnedAssets,
    bundle::{AssetCheckout, restore_asset_bundle, with_asset_bundle, with_handoff_asset_bundle},
    read_asset_blob, read_committed_asset_blob,
};

use std::env;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::error::{ErrorCode, HiveError};

pub(crate) const MAX_BLOB_BYTES: usize = 128 * 1024;

pub(crate) struct GitWorkspace {
    pub(crate) root: PathBuf,
    pub(crate) revision: Option<String>,
}

fn repository_root(start: &Path) -> Result<Option<PathBuf>, HiveError> {
    let start = canonical_directory(start)?;
    let result = git(&start, ["rev-parse", "--show-toplevel"])?;
    if !result.status.success() {
        let diagnostic = result.stderr.split(|byte| *byte == b'\n').next();
        if diagnostic.is_some_and(|line| {
            line == b"fatal: not a git repository (or any of the parent directories): .git"
                || line
                    .starts_with(b"fatal: not a git repository (or any parent up to mount point ")
                || line == b"fatal: this operation must be run in a work tree"
        }) {
            return Ok(None);
        }
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "Git could not verify the project worktree root",
        ));
    }

    let root = git_directory(&result.stdout)?;
    if !start.starts_with(&root) {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "Git reported a worktree outside the selected directory's ancestry",
        ));
    }
    // core.worktree can point at an ancestor whose own Git directory is different.
    if start != root && worktree_git_dir(&start)? != worktree_git_dir(&root)? {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "The reported worktree root selects a different Git repository",
        ));
    }
    Ok(Some(root))
}

fn worktree_git_dir(path: &Path) -> Result<PathBuf, HiveError> {
    let result = git(path, ["rev-parse", "--absolute-git-dir"])?;
    if !result.status.success() {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "Git could not verify the worktree's repository directory",
        ));
    }
    git_directory(&result.stdout)
}

pub(crate) fn verify_workspace(path: &Path) -> Result<GitWorkspace, HiveError> {
    let root = canonical_directory(path)?;
    if repository_root(&root)?.as_deref() != Some(&root) {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "The workspace path must identify a Git worktree root",
        ));
    }

    let common_dir = git(
        &root,
        ["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    if !common_dir.status.success() {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "Git could not verify the workspace's common repository directory",
        ));
    }
    git_directory(&common_dir.stdout)?;

    let revision = resolve_commit(&root, "HEAD")?;
    if revision.is_none() && !is_unborn(&root)? {
        return Err(HiveError::new(
            ErrorCode::ObjectUnavailable,
            "The workspace HEAD commit is unavailable locally",
        ));
    }
    Ok(GitWorkspace { root, revision })
}

pub(crate) fn is_full_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn is_full_lowercase_oid(oid: &str) -> bool {
    is_full_oid(oid) && !oid.bytes().any(|byte| byte.is_ascii_uppercase())
}

fn resolve_commit(root: &Path, revision: &str) -> Result<Option<String>, HiveError> {
    let expression = format!("{revision}^{{commit}}");
    let result = git(
        root,
        [
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &expression,
        ],
    )?;
    if !result.status.success() {
        return Ok(None);
    }
    let oid = git_line(&result.stdout)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .filter(|oid| is_full_oid(oid))
        .ok_or_else(|| HiveError::new(ErrorCode::IoError, "Git returned an invalid commit ID"))?;
    Ok(Some(oid.to_owned()))
}

fn is_unborn(root: &Path) -> Result<bool, HiveError> {
    let reference = git(root, ["symbolic-ref", "--quiet", "HEAD"])?;
    let Some(name) = git_line(&reference.stdout).and_then(|bytes| std::str::from_utf8(bytes).ok())
    else {
        return Ok(false);
    };
    if !reference.status.success() || !name.starts_with("refs/heads/") {
        return Ok(false);
    }
    let result = git(root, ["show-ref", "--exists", "--", name])?;
    Ok(result.status.code() == Some(2))
}

pub(crate) fn read_blob(
    root: &Path,
    revision: &str,
    relative: &Path,
) -> Result<Option<Vec<u8>>, HiveError> {
    let command = || git_command(root);
    let Some(object) = find_blob(root, revision, relative)? else {
        return Ok(None);
    };
    let size = execute(command().args(["cat-file", "-s", &object]))?;
    let size = size
        .status
        .success()
        .then_some(git_line(&size.stdout))
        .flatten()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|size| size.parse::<usize>().ok())
        .ok_or_else(unavailable_blob)?;
    if size > MAX_BLOB_BYTES {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "The Git configuration source exceeds 128 KiB",
        ));
    }

    let result = execute(command().args(["cat-file", "blob", &object]))?;
    if !result.status.success() || result.stdout.len() != size {
        return Err(unavailable_blob());
    }
    Ok(Some(result.stdout))
}

fn find_blob(root: &Path, revision: &str, relative: &Path) -> Result<Option<String>, HiveError> {
    if !is_full_oid(revision) {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "A snapshot requires a full Git commit object ID",
        ));
    }
    let Some(commit) = resolve_commit(root, revision)? else {
        return Err(unavailable_blob());
    };
    if !commit.eq_ignore_ascii_case(revision) {
        return Err(unavailable_blob());
    }

    let path = relative_git_path(relative)?;
    let result = execute(
        git_command(root)
            .args([
                "--literal-pathspecs",
                "ls-tree",
                "--full-tree",
                "-z",
                &commit,
                "--",
            ])
            .arg(path),
    )?;
    if !result.status.success() {
        return Err(unavailable_blob());
    }
    if result.stdout.is_empty() {
        return Ok(None);
    }
    Ok(Some(tree_blob_oid(&result.stdout, path)?.to_owned()))
}

fn tree_blob_oid<'a>(entry: &'a [u8], path: &OsStr) -> Result<&'a str, HiveError> {
    let mut entry = entry.splitn(2, |byte| *byte == b'\t');
    let (Some(metadata), Some(name)) = (entry.next(), entry.next()) else {
        return Err(unavailable_blob());
    };
    if name.strip_suffix(b"\0") != Some(path.as_encoded_bytes()) {
        return Err(unavailable_blob());
    }
    let oid = metadata
        .strip_prefix(b"100644 blob ")
        .or_else(|| metadata.strip_prefix(b"100755 blob "))
        .ok_or_else(|| {
            HiveError::new(
                ErrorCode::InvalidConfig,
                "The Git configuration source must be a regular file",
            )
        })?;
    std::str::from_utf8(oid)
        .ok()
        .filter(|oid| is_full_oid(oid))
        .ok_or_else(unavailable_blob)
}

fn unavailable_blob() -> HiveError {
    HiveError::new(
        ErrorCode::ObjectUnavailable,
        "A required Git snapshot object is unavailable locally",
    )
}

fn disable_status_filters(mut config: Command, command: &mut Command) -> Result<(), HiveError> {
    let filters = execute(config.args([
        "config",
        "--null",
        "--name-only",
        "--get-regexp",
        r"^filter\..*\.(clean|process|required)$",
    ]))?;
    if !matches!(filters.status.code(), Some(0 | 1)) {
        return Err(HiveError::new(
            ErrorCode::IoError,
            "Git could not inspect worktree filter configuration",
        ));
    }
    // Git status can start external clean filters when stat data is stale.
    for key in filters
        .stdout
        .split(|byte| *byte == 0)
        .filter(|key| !key.is_empty())
    {
        let key = std::str::from_utf8(key).map_err(|_| {
            HiveError::new(
                ErrorCode::IoError,
                "Git returned an invalid worktree filter configuration",
            )
        })?;
        let value = if key.ends_with(".required") {
            "false"
        } else {
            ""
        };
        command.args(["-c", &format!("{key}={value}")]);
    }
    Ok(())
}

fn canonical_directory(path: &Path) -> Result<PathBuf, HiveError> {
    let path = path.canonicalize().map_err(|error| {
        let code = match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
                ErrorCode::InvalidConfig
            }
            _ => ErrorCode::IoError,
        };
        HiveError::new(code, "The selected directory could not be resolved")
    })?;
    if !path.is_dir() {
        return Err(HiveError::new(
            ErrorCode::InvalidConfig,
            "The selected path is not a directory",
        ));
    }
    Ok(path)
}

fn git_directory(stdout: &[u8]) -> Result<PathBuf, HiveError> {
    let path = git_line(stdout)
        .and_then(path_from_bytes)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            HiveError::new(
                ErrorCode::InvalidConfig,
                "Git returned an invalid repository directory",
            )
        })?;
    canonical_directory(path)
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<&Path> {
    use std::os::unix::ffi::OsStrExt;
    Some(Path::new(OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<&Path> {
    std::str::from_utf8(bytes).ok().map(Path::new)
}

fn relative_git_path(relative: &Path) -> Result<&OsStr, HiveError> {
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(invalid_relative_path());
    }
    Ok(relative.as_os_str())
}

fn invalid_relative_path() -> HiveError {
    HiveError::new(
        ErrorCode::InvalidConfig,
        "Git requires a literal path relative to the worktree",
    )
}

fn git_line(bytes: &[u8]) -> Option<&[u8]> {
    bytes.strip_suffix(b"\n").filter(|line| !line.is_empty())
}

fn git<I, S>(root: &Path, args: I) -> Result<Output, HiveError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    execute(git_command(root).args(args))
}

fn git_command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .args([
            "--no-pager",
            "--no-replace-objects",
            "--no-lazy-fetch",
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-C",
        ])
        .arg(root)
        .env("LC_ALL", "C")
        .env("GIT_ALLOW_PROTOCOL", "")
        .stdin(Stdio::null());

    // Keep absolute HOME and XDG paths so Git evaluates native conditional includes.
    // Git can interpret a relative XDG_CONFIG_HOME inside the repository after -C.
    for key in ["HOME", "XDG_CONFIG_HOME"] {
        if env::var_os(key).is_some_and(|path| !Path::new(&path).is_absolute()) {
            command.env_remove(key);
        }
    }
    for key in env::vars_os().map(|(key, _)| key) {
        let name = key.to_string_lossy();
        if name.starts_with("GIT_CONFIG_")
            || name.starts_with("GIT_TRACE")
            || name.starts_with("GIT_TEST_")
            || matches!(
                name.as_ref(),
                "GIT_ALTERNATE_OBJECT_DIRECTORIES"
                    | "GIT_ATTR_SOURCE"
                    | "GIT_CEILING_DIRECTORIES"
                    | "GIT_COMMON_DIR"
                    | "GIT_CONFIG"
                    | "GIT_DIR"
                    | "GIT_DISCOVERY_ACROSS_FILESYSTEM"
                    | "GIT_EXEC_PATH"
                    | "GIT_GLOB_PATHSPECS"
                    | "GIT_GRAFT_FILE"
                    | "GIT_ICASE_PATHSPECS"
                    | "GIT_IMPLICIT_WORK_TREE"
                    | "GIT_INDEX_FILE"
                    | "GIT_LITERAL_PATHSPECS"
                    | "GIT_NOGLOB_PATHSPECS"
                    | "GIT_NO_REPLACE_OBJECTS"
                    | "GIT_OBJECT_DIRECTORY"
                    | "GIT_PREFIX"
                    | "GIT_QUARANTINE_PATH"
                    | "GIT_REDIRECT_STDERR"
                    | "GIT_REDIRECT_STDOUT"
                    | "GIT_REPLACE_REF_BASE"
                    | "GIT_SHALLOW_FILE"
                    | "GIT_WORK_TREE"
            )
        {
            command.env_remove(&key);
        }
    }
    command
        .env("GIT_TRACE2", "0")
        .env("GIT_TRACE2_EVENT", "0")
        .env("GIT_TRACE2_PERF", "0");
    command
}

fn execute(command: &mut Command) -> Result<Output, HiveError> {
    let output = command.output().map_err(|_| {
        HiveError::new(
            ErrorCode::IoError,
            "Could not run native Git for local inspection",
        )
    })?;
    if !output.status.success()
        && output
            .stderr
            .starts_with(b"unknown option: --no-lazy-fetch")
    {
        return Err(HiveError::new(
            ErrorCode::NotImplemented,
            "Local inspection requires native Git with --no-lazy-fetch support",
        ));
    }
    Ok(output)
}
