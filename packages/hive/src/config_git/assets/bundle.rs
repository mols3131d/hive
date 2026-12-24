//! Export and restore a verified asset tree, with stricter limits for handoffs.

use super::{
    AssetObjectReader, AssetRepository, ErrorCode, HiveError, PinnedAssets, execute_asset,
    git_line, is_full_lowercase_oid, isolated_git_command, unavailable_blob,
};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) const ASSET_BACKUP_REF: &str = "refs/heads/inspection";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssetCheckout {
    Local,
    Handoff,
}

pub(crate) fn with_asset_bundle<T>(
    root: &crate::config_file::ScopedDirectory,
    scratch: &Path,
    bundle: &Path,
    complete: impl FnOnce(&str, &Path, &dyn Fn() -> Result<(), HiveError>) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    write_asset_bundle(root, scratch, bundle, AssetCheckout::Local, complete)
}

pub(crate) fn with_handoff_asset_bundle<T>(
    root: &crate::config_file::ScopedDirectory,
    scratch: &Path,
    bundle: &Path,
    complete: impl FnOnce(&str, &Path, &dyn Fn() -> Result<(), HiveError>) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    write_asset_bundle(root, scratch, bundle, AssetCheckout::Handoff, complete)
}

fn write_asset_bundle<T>(
    root: &crate::config_file::ScopedDirectory,
    scratch: &Path,
    bundle: &Path,
    checkout: AssetCheckout,
    complete: impl FnOnce(&str, &Path, &dyn Fn() -> Result<(), HiveError>) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    let repository = AssetRepository::open(root)?;
    let head = execute_asset(
        repository
            .status_command()?
            .args(["rev-parse", "--verify", "HEAD^{commit}"]),
        65,
        None,
    )?;
    let revision = git_line(&head.stdout)
        .and_then(|line| std::str::from_utf8(line).ok())
        .filter(|oid| head.status.success() && is_full_lowercase_oid(oid))
        .ok_or_else(unavailable_blob)?;
    let pinned = PinnedAssets {
        root,
        repository,
        revision,
    };
    let recheck = || pinned.check_status(true);
    recheck()?;

    // Advertise only the selected commit and its ancestry. The isolated
    // repository cannot inherit replace refs, shallow boundaries or remotes.
    let config = pinned
        .repository
        .git_dir
        .read(OsStr::new("config"))?
        .unwrap_or_default();
    let reader =
        AssetObjectReader::new_in(&pinned.repository.objects, &config, revision.len(), scratch)?;
    let head_ref = ASSET_BACKUP_REF;
    let check = |command: &mut Command| {
        let result = execute_asset(command, 64 * 1024, None)?;
        if !result.status.success() {
            return Err(HiveError::new(
                ErrorCode::ObjectUnavailable,
                "Could not create or verify the full assets Git bundle.",
            ));
        }
        Ok(result.stdout)
    };
    check(reader.command()?.args(["update-ref", head_ref, revision]))?;
    check(
        reader
            .command()?
            .args(["bundle", "create"])
            .arg(bundle)
            .arg(head_ref),
    )?;

    let verify = scratch.join("verify-assets.git");
    let object_format = if revision.len() == 64 {
        "sha256"
    } else {
        "sha1"
    };
    check(
        isolated_git_command(scratch)
            .args(["init", "--bare", "--template="])
            .arg(format!("--object-format={object_format}"))
            .arg(&verify),
    )?;
    let command = || isolated_git_command(&verify);
    check(command().args(["bundle", "verify"]).arg(bundle))?;
    let refs = check(command().args(["bundle", "unbundle"]).arg(bundle))?;
    if refs != format!("{revision} {head_ref}\n").as_bytes() {
        return Err(unavailable_blob());
    }
    check(command().args(["update-ref", head_ref, revision]))?;
    check(command().args(["fsck", "--full", "--no-reflogs", revision]))?;
    verify_checkout_tree(command, revision, checkout)?;
    // The artifact contains only the verified bundle; Git's local metadata
    // lives in scratch and will be removed with it.
    complete(revision, &verify, &recheck)
}

/// Restore the exact asset commit into private staging and return its symlink paths.
pub(crate) fn restore_asset_bundle(
    git: impl Fn(&[&str]) -> Result<String, HiveError>,
    checkout_git: impl Fn() -> Command,
    bundle: &str,
    revision: &str,
    checkout: AssetCheckout,
) -> Result<HashSet<PathBuf>, HiveError> {
    let object_format = if revision.len() == 64 {
        "sha256"
    } else {
        "sha1"
    };
    let unverified = |message| HiveError::new(ErrorCode::AuthorityUnverified, message);
    git(&[
        "init",
        "--initial-branch=main",
        "--template=",
        &format!("--object-format={object_format}"),
    ])?;
    git(&["bundle", "verify", bundle])?;
    if git(&["bundle", "unbundle", bundle])? != format!("{revision} {ASSET_BACKUP_REF}\n") {
        return Err(unverified(
            "The asset bundle revision differs from the manifest.",
        ));
    }
    git(&["update-ref", "refs/heads/main", revision])?;
    git(&["fsck", "--full", "--no-reflogs", revision])?;
    if git(&["rev-parse", "--verify", "HEAD^{commit}"])?.trim() != revision {
        return Err(unverified(
            "The restored asset revision differs from the manifest.",
        ));
    }
    let links = verify_checkout_tree(checkout_git, revision, checkout)?;
    git(&["-c", "core.symlinks=true", "reset", "--hard", revision])?;
    if !git(&["status", "--porcelain", "--untracked-files=all"])?.is_empty() {
        return Err(unverified("The restored asset worktree is not clean."));
    }
    Ok(links)
}

const MAX_HANDOFF_PATHS: usize = 2048;
const MAX_HANDOFF_BYTES: u64 = 128 * 1024 * 1024;

fn handoff_limit() -> HiveError {
    HiveError::new(
        ErrorCode::ContextLimit,
        "The asset checkout exceeds the handoff path or byte limit.",
    )
}

// The blob sum only bounds checkout when Git cannot expand content. Resolve
// attributes from the pinned tree, including nested rules, before reset.
fn check_handoff_attributes(
    git: &impl Fn() -> Command,
    revision: &str,
    files: &HashSet<&[u8]>,
) -> Result<(), HiveError> {
    use std::io::{Seek, Write};

    if files.is_empty() {
        return Ok(());
    }
    let invalid = || {
        HiveError::new(
            ErrorCode::AuthorityUnverified,
            "Could not verify a handoff asset checkout without content expansion.",
        )
    };
    // An anonymous input file keeps private names out of argv and avoids
    // blocking on a full output pipe while writing a large tree to stdin.
    let mut input = tempfile::tempfile().map_err(|_| invalid())?;
    for name in files {
        input
            .write_all(name)
            .and_then(|_| input.write_all(&[0]))
            .map_err(|_| invalid())?;
    }
    input.rewind().map_err(|_| invalid())?;
    let output = execute_asset(
        git()
            .args(["check-attr", "--source", revision, "-z", "--all", "--stdin"])
            .stdin(input),
        16 * 1024 * 1024,
        None,
    )?;
    if !output.status.success() {
        return Err(invalid());
    }
    let mut fields = output.stdout.split(|b| *b == 0);
    if fields.next_back() != Some(&[][..]) {
        return Err(invalid());
    }
    while fields.next().is_some() {
        let attribute = fields.next().ok_or_else(invalid)?;
        let value = fields.next().ok_or_else(invalid)?;
        if matches!((attribute, value), (b"ident", b"set") | (b"eol", b"crlf"))
            || (attribute == b"working-tree-encoding" && value != b"unset")
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn verify_checkout_tree(
    git: impl Fn() -> Command,
    revision: &str,
    checkout: AssetCheckout,
) -> Result<HashSet<PathBuf>, HiveError> {
    use std::collections::{HashMap, VecDeque};
    use std::os::unix::ffi::OsStrExt;

    let invalid = || {
        HiveError::new(
            ErrorCode::AuthorityUnverified,
            "The asset tree contains an unsupported entry or unsafe symbolic link.",
        )
    };
    let read = |args: &[&str], limit| {
        let output = execute_asset(git().args(args), limit, None).map_err(|_| invalid())?;
        if !output.status.success() {
            return Err(invalid());
        }
        Ok(output.stdout)
    };
    // These are verified Git objects. Use raw path bytes and resolve every link
    // against the tree before checkout, without traversing host paths.
    let listing = match checkout {
        AssetCheckout::Local => read(&["ls-tree", "-r", "-z", revision], 64 * 1024 * 1024)?,
        AssetCheckout::Handoff => read(
            &["ls-tree", "-r", "-z", "-l", revision],
            MAX_HANDOFF_PATHS * (4096 + 128),
        )?,
    };
    let mut remaining = MAX_HANDOFF_BYTES;
    let mut files = HashSet::new();
    let mut directories = HashSet::new();
    let mut links = HashMap::new();
    let mut link_blobs = HashMap::new();
    let mut entries = listing.split(|byte| *byte == 0);
    if entries.next_back() != Some(&[][..]) {
        return Err(invalid());
    }
    for (index, entry) in entries.enumerate() {
        let tab = entry
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(invalid)?;
        let (metadata, name) = (&entry[..tab], &entry[tab + 1..]);
        // Count every checkout path, even when Git stores the blob only once.
        // The long listing pads the decimal size with spaces after the OID.
        let metadata = if checkout == AssetCheckout::Handoff {
            if index >= MAX_HANDOFF_PATHS || name.len() >= 4096 {
                return Err(handoff_limit());
            }
            let (header, size) = std::str::from_utf8(metadata)
                .ok()
                .and_then(|line| line.rsplit_once(' '))
                .ok_or_else(invalid)?;
            let bytes = size.parse::<u64>().map_err(|_| invalid())?;
            remaining = remaining.checked_sub(bytes).ok_or_else(handoff_limit)?;
            header.trim_end().as_bytes()
        } else {
            metadata
        };
        if let Some(oid) = metadata.strip_prefix(b"120000 blob ") {
            let oid = std::str::from_utf8(oid)
                .ok()
                .filter(|oid| oid.len() == revision.len() && is_full_lowercase_oid(oid))
                .ok_or_else(invalid)?;
            if let std::collections::hash_map::Entry::Vacant(entry) = link_blobs.entry(oid) {
                let target = read(&["cat-file", "blob", oid], 4095)?;
                if target.is_empty() || target.starts_with(b"/") || target.contains(&0) {
                    return Err(invalid());
                }
                entry.insert(target);
            }
            links.insert(name, oid);
        } else if metadata.starts_with(b"100644 blob ") || metadata.starts_with(b"100755 blob ") {
            files.insert(name);
        } else {
            return Err(invalid());
        }
        // A Git subtree with no checkout entries does not create a directory.
        let mut parent = name;
        while let Some(slash) = parent.iter().rposition(|byte| *byte == b'/') {
            parent = &parent[..slash];
            if !directories.insert(parent) {
                break;
            }
            if checkout == AssetCheckout::Handoff && directories.len() > MAX_HANDOFF_PATHS {
                return Err(handoff_limit());
            }
        }
    }
    if checkout == AssetCheckout::Handoff {
        check_handoff_attributes(&git, revision, &files)?;
    }

    let mut validated = HashSet::new();
    for name in links.keys() {
        let mut pending: VecDeque<_> = name.split(|byte| *byte == b'/').collect();
        let mut path = Vec::new();
        let mut followed = 0;
        while let Some(part) = pending.pop_front() {
            match part {
                b"" | b"." => continue,
                b".." => {
                    if path.is_empty() {
                        return Err(invalid());
                    }
                    path.truncate(path.iter().rposition(|byte| *byte == b'/').unwrap_or(0));
                }
                _ => {
                    let parent_len = path.len();
                    if parent_len != 0 {
                        path.push(b'/');
                    }
                    path.extend_from_slice(part);
                    if let Some(oid) = links.get(path.as_slice()) {
                        followed += 1;
                        if followed > 40 {
                            return Err(invalid());
                        }
                        path.truncate(parent_len);
                        for part in link_blobs[oid].rsplit(|byte| *byte == b'/') {
                            pending.push_front(part);
                        }
                    } else if !(directories.contains(path.as_slice())
                        || pending.is_empty() && files.contains(path.as_slice()))
                    {
                        return Err(invalid());
                    }
                }
            }
        }
        validated.insert(PathBuf::from(OsStr::from_bytes(name)));
    }
    Ok(validated)
}
