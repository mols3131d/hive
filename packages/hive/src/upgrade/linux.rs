use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use rustix::fs::{Access, FlockOperation, flock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::error::{ErrorCode, HiveError};

const OFFICIAL: &str = "https://github.com/mols3131d/hive-system";
const OFFICIAL_GIT: &str = "https://github.com/mols3131d/hive-system.git";
const MARKER: &str = ".hive-upgrade-pending.json";
const SUPERVISOR: &str = "__hive_upgrade_cargo_supervisor";
type Installs<T> = BTreeMap<String, T>;

#[derive(Deserialize)]
struct CargoTracking {
    installs: Installs<Value>,
}

#[derive(Deserialize)]
struct LegacyTracking {
    v1: Installs<Vec<String>>,
}

#[derive(Deserialize)]
struct Settings {
    version_req: Option<String>,
    features: Vec<String>,
    all_features: bool,
    no_default_features: bool,
    profile: String,
    target: String,
    rustc: String,
}

#[derive(Deserialize, Serialize)]
struct Channel {
    source: String,
    branch: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Snapshot {
    device: u64,
    inode: u64,
    executable_hash: String,
    json_hash: String,
    toml_hash: String,
}

#[derive(Deserialize, Serialize)]
struct Pending {
    channel: Channel,
    commit: String,
    before: Snapshot,
}

struct Installed {
    pending: Pending,
    target: String,
    other_installs: Installs<Value>,
}

pub(super) fn run() -> Result<Value, HiveError> {
    let running = env::current_exe().map_err(|error| io_error("locate the running Hive", error))?;
    let root = running
        .parent()
        .filter(|bin| {
            bin.ends_with("bin") && running.file_name().is_some_and(|name| name == "hive")
        })
        .and_then(Path::parent)
        .filter(|root| root.to_str().is_some())
        .ok_or_else(|| invalid("Run Hive from its tracked Cargo install root's bin/hive."))?;
    let lock = File::open(root).map_err(|error| io_error("open the Cargo install root", error))?;
    match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        Err(rustix::io::Errno::WOULDBLOCK) => {
            return Err(HiveError::new(
                ErrorCode::LockBusy,
                format!("A Hive upgrade holds the lock for {}.", root.display()),
            ));
        }
        Err(error) => return Err(io_error("lock the Cargo install root", error.into())),
    }

    if root.canonicalize().ok().as_deref() != Some(root)
        || !matches!((lock.metadata(), root.metadata()), (Ok(locked), Ok(current))
            if (locked.dev(), locked.ino()) == (current.dev(), current.ino()))
    {
        return Err(invalid("The Cargo install root must be canonical."));
    }
    let cwd =
        env::current_dir().map_err(|error| io_error("resolve the working directory", error))?;
    let selected = path_executable("hive", &cwd).and_then(|path| path.canonicalize().ok());
    if selected.as_deref() != Some(&running) {
        return Err(invalid(
            "The selected PATH hive differs from the running Hive. Check PATH and invoke the intended Cargo-installed hive.",
        ));
    }
    let marker = root.join(MARKER);
    match fs::symlink_metadata(&marker) {
        Ok(_) => return reconcile(root, &marker),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error("inspect the upgrade recovery marker", error)),
    }

    let before = inspect(root)?;
    let process = fs::metadata("/proc/self/exe")
        .map_err(|error| io_error("identify the running Hive", error))?;
    if (process.dev(), process.ino()) != (before.pending.before.device, before.pending.before.inode)
    {
        return Err(invalid(
            "The installed Hive changed after this process started. Invoke the selected PATH hive again.",
        ));
    }
    let cargo = path_executable("cargo", &cwd)
        .ok_or_else(|| invalid("Cargo must be available on PATH."))?;
    let build = private_build_directory()?;
    let build_config = format!("build.build-dir={}", json!(build.path().join("build")));
    let child_lock = rustix::io::fcntl_dupfd_cloexec(&lock, 3)
        .map_err(|error| io_error("prepare the Cargo child lock", error.into()))?;
    write_marker(root, &marker, &before.pending)?;

    let channel = &before.pending.channel;
    let fd = child_lock.as_raw_fd();
    // Keep the supervisor outside the foreground process group so cancellation
    // of Hive and Cargo cannot kill the process responsible for waiting on Cargo.
    let mut command = Command::new("/proc/self/exe");
    command
        .arg(SUPERVISOR)
        .arg(fd.to_string())
        .arg(unsafe { libc::getpgrp() }.to_string())
        .arg(cargo)
        .process_group(0)
        .current_dir(build.path())
        .args(["install", "--locked", "--git", &channel.source])
        .args(["--branch", &channel.branch, "--root"])
        .arg(root)
        .args(["--profile", "release", "--target", &before.target])
        .arg("--target-dir")
        .arg(build.path().join("target"))
        .args(["--config", &build_config, "--bin", "hive", "hive"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    // Only the supervisor inherits the flock across exec. Hive keeps its own
    // reference until verification finishes. Never explicitly unlock either.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let spawned = command.spawn();
    drop(child_lock);
    let child = match spawned {
        Ok(child) => child,
        Err(error) => {
            return unchanged_failure(
                root,
                &marker,
                &before.pending,
                format!("Could not start the Cargo supervisor ({error})."),
            );
        }
    };
    let result = child
        .wait_with_output()
        .map_err(|_| uncertain(root, &before.pending))?;
    let status = result
        .status
        .success()
        .then(|| std::str::from_utf8(&result.stdout).ok())
        .flatten()
        .and_then(|text| text.trim().parse::<i32>().ok())
        .ok_or_else(|| uncertain(root, &before.pending))?;
    if status != 0 {
        return unchanged_failure(
            root,
            &marker,
            &before.pending,
            format!("Cargo exited with status {status}."),
        );
    }

    let after = inspect(root).map_err(|_| uncertain(root, &before.pending))?;
    let old = &before.pending;
    let new = &after.pending;
    if new.channel.source != channel.source
        || new.channel.branch != channel.branch
        || after.target != before.target
        || after.other_installs != before.other_installs
    {
        return Err(uncertain(root, old));
    }
    let outcome = if new.before == old.before && new.commit == old.commit {
        "up_to_date"
    } else if new.commit != old.commit
        && (new.before.device, new.before.inode) != (old.before.device, old.before.inode)
    {
        "updated"
    } else {
        return Err(uncertain(root, old));
    };
    clear_marker(root, &marker, old)?;
    Ok(json!({
        "status": outcome,
        "root": root,
        "source": channel.source,
        "branch": channel.branch,
        "previous_commit": old.commit,
        "commit": new.commit,
    }))
}

// Private re-exec entry point. The inherited descriptor is the supervisor's
// only reference to the installation lock. Mark it close-on-exec again before
// starting Cargo, so compiler wrappers and their descendants cannot retain it.
pub(crate) fn cargo_supervisor() -> Option<ExitCode> {
    let mut args = env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(SUPERVISOR)) {
        return None;
    }
    let run = || -> io::Result<()> {
        let parent = fs::metadata(format!("/proc/{}/exe", unsafe { libc::getppid() }))?;
        let current = fs::metadata("/proc/self/exe")?;
        if (parent.dev(), parent.ino()) != (current.dev(), current.ino()) {
            return Err(io::Error::other(
                "the Cargo supervisor requires a Hive parent",
            ));
        }
        let mut number = || {
            args.next()
                .and_then(|arg| arg.to_str()?.parse::<i32>().ok())
                .ok_or_else(|| io::Error::other("invalid supervisor arguments"))
        };
        let fd = number()?;
        let group = number()?;
        if fd < 3 || group <= 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::other("invalid supervisor lock or process group"));
        }
        let cargo = args
            .next()
            .ok_or_else(|| io::Error::other("missing Cargo executable"))?;
        let child = Command::new(cargo)
            .args(args)
            .process_group(group)
            .stdout(Stdio::from(io::stderr()))
            .spawn();
        let code = match child {
            Ok(mut child) => child
                .wait()?
                .code()
                .ok_or_else(|| io::Error::other("Cargo was interrupted"))?,
            Err(error) => {
                eprintln!("Could not start Cargo ({error}).");
                127
            }
        };
        writeln!(io::stdout().lock(), "{code}")
    };
    Some(match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Cargo supervisor: {error}");
            ExitCode::FAILURE
        }
    })
}

fn inspect(root: &Path) -> Result<Installed, HiveError> {
    let (snapshot, json_bytes, toml_bytes) = snapshot(root)?;
    let tracking: CargoTracking = serde_json::from_slice(&json_bytes).map_err(|_| {
        invalid("Could not read supported Cargo install records from .crates2.json.")
    })?;
    let legacy: LegacyTracking = std::str::from_utf8(&toml_bytes)
        .ok()
        .and_then(|text| toml::from_str(text).ok())
        .ok_or_else(|| {
            invalid("Could not read supported Cargo install records from .crates.toml.")
        })?;
    let mut owners = tracking.installs.iter().filter(|(key, value)| {
        key.starts_with("hive ")
            || value["bins"]
                .as_array()
                .is_some_and(|bins| bins.iter().any(|bin| bin == "hive"))
    });
    let Some((key, record)) = owners.next().filter(|_| owners.next().is_none()) else {
        return Err(invalid(
            "Expected exactly one Cargo package record for bin/hive.",
        ));
    };
    if record["bins"] != json!(["hive"])
        || legacy.v1.len() != tracking.installs.len()
        || legacy.v1.iter().any(|(key, bins)| {
            tracking
                .installs
                .get(key)
                .is_none_or(|record| record["bins"] != json!(bins))
        })
    {
        return Err(invalid(
            "Cargo tracking files must agree on a Hive-only binary selection.",
        ));
    }
    let (channel, commit) = channel_from_key(key)?;
    let settings: Settings = serde_json::from_value(record.clone())
        .map_err(|_| invalid("Cargo's tracked Hive build settings are unavailable."))?;
    let tracked_host = settings
        .rustc
        .lines()
        .find_map(|line| line.strip_prefix("host: "));
    if settings.version_req.is_some()
        || !settings.features.is_empty()
        || settings.all_features
        || settings.no_default_features
        || settings.profile != "release"
        || tracked_host != Some(settings.target.as_str())
        || !settings.target.contains("-linux-")
        || !settings
            .target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        return Err(invalid(
            "Tracked settings are incompatible with the standard build. It requires an unrestricted package version, the release profile, default features, and a native Linux target.",
        ));
    }
    let mut other_installs = tracking.installs.clone();
    other_installs.remove(key);
    Ok(Installed {
        pending: Pending {
            channel,
            commit,
            before: snapshot,
        },
        target: settings.target,
        other_installs,
    })
}

fn channel_from_key(key: &str) -> Result<(Channel, String), HiveError> {
    let unsupported = || {
        invalid(
            "Expected an official GitHub Hive install with an explicit tracked branch and full commit. Pinned tags, revisions and implicit HEAD are incompatible with upgrade.",
        )
    };
    let (_, spec) = key
        .strip_prefix("hive ")
        .and_then(|key| key.split_once(" (git+"))
        .ok_or_else(unsupported)?;
    let (source_and_branch, commit) = spec
        .strip_suffix(')')
        .and_then(|spec| spec.rsplit_once('#'))
        .ok_or_else(unsupported)?;
    let (source, query) = source_and_branch.split_once('?').ok_or_else(unsupported)?;
    if !matches!(source, OFFICIAL | OFFICIAL_GIT)
        || commit.len() != 40
        || !commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(unsupported());
    }
    let branch = query.strip_prefix("branch=").ok_or_else(unsupported)?;
    // Cargo writes PackageId branch names literally and reads them as URL
    // query values. These characters can change the meaning on that read.
    if !valid_branch(branch) || branch.contains(['+', '%', '&', '#']) {
        return Err(invalid(
            "The tracked branch cannot be replayed unambiguously from Cargo metadata. Upgrade requires a branch name that Cargo tracking can round-trip.",
        ));
    }
    Ok((
        Channel {
            source: source.into(),
            branch: branch.into(),
        },
        commit.into(),
    ))
}

fn valid_branch(branch: &str) -> bool {
    !matches!(branch, "" | "@" | "HEAD")
        && !branch.starts_with('-')
        && !branch.ends_with('.')
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch
            .chars()
            .any(|character| character.is_control() || " ~^:?*[\\\u{fffd}".contains(character))
        && branch
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

fn path_executable(name: &str, cwd: &Path) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).find_map(|entry| {
        let path = cwd.join(entry).join(name);
        (path.is_file() && rustix::fs::access(&path, Access::EXEC_OK).is_ok()).then_some(path)
    })
}

fn private_build_directory() -> Result<tempfile::TempDir, HiveError> {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .map_err(|error| io_error("create the private Cargo build directory", error))
}

fn regular_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    Ok(file)
}

fn snapshot(root: &Path) -> Result<(Snapshot, Vec<u8>, Vec<u8>), HiveError> {
    use std::io::Read;
    let read = || -> io::Result<_> {
        let executable = root.join("bin/hive");
        let mut exe = regular_file(&executable)?;
        rustix::fs::access(&executable, Access::EXEC_OK)?;
        let metadata = exe.metadata()?;
        let mut hash = Sha256::new();
        io::copy(&mut exe, &mut hash)?;
        let mut json = Vec::new();
        let mut toml = Vec::new();
        regular_file(&root.join(".crates2.json"))?.read_to_end(&mut json)?;
        regular_file(&root.join(".crates.toml"))?.read_to_end(&mut toml)?;
        Ok((
            Snapshot {
                device: metadata.dev(),
                inode: metadata.ino(),
                executable_hash: format!("{:x}", hash.finalize()),
                json_hash: format!("{:x}", Sha256::digest(&json)),
                toml_hash: format!("{:x}", Sha256::digest(&toml)),
            },
            json,
            toml,
        ))
    };
    read().map_err(|error| {
        invalid(format!(
            "Could not verify bin/hive and both Cargo tracking files in {} ({error}).",
            root.display()
        ))
    })
}

fn write_marker(root: &Path, marker: &Path, pending: &Pending) -> Result<(), HiveError> {
    let mut file = tempfile::NamedTempFile::new_in(root)
        .map_err(|error| io_error("create the upgrade recovery marker", error))?;
    serde_json::to_writer(&mut file, pending).map_err(|_| {
        HiveError::new(
            ErrorCode::IoError,
            "Could not write the upgrade recovery marker.",
        )
    })?;
    file.flush()
        .and_then(|_| file.as_file().sync_all())
        .map_err(|error| io_error("flush the upgrade recovery marker", error))?;
    file.persist_noclobber(marker)
        .map_err(|error| io_error("publish the upgrade recovery marker", error.error))?;
    File::open(root)
        .and_then(|root| root.sync_all())
        .map_err(|_| uncertain(root, pending))
}

fn reconcile(root: &Path, marker: &Path) -> Result<Value, HiveError> {
    let pending: Pending = regular_file(marker)
        .ok()
        .and_then(|file| serde_json::from_reader(file).ok())
        .ok_or_else(|| HiveError::new(ErrorCode::UnknownWriteOutcome, format!(
            "The previous Hive upgrade marker {} is unreadable. Inspect the executable and Cargo tracking in {} manually before attempting recovery.",
            marker.display(), root.display()
        )))?;
    unchanged_failure(
        root,
        marker,
        &pending,
        "The previous upgrade was interrupted.".into(),
    )
}

fn unchanged_failure(
    root: &Path,
    marker: &Path,
    pending: &Pending,
    message: String,
) -> Result<Value, HiveError> {
    if snapshot(root).is_ok_and(|(current, _, _)| current == pending.before) {
        clear_marker(root, marker, pending)?;
        return Err(HiveError::new(
            ErrorCode::IoError,
            format!(
                "{message} Hive and both Cargo tracking files in {} are unchanged.",
                root.display()
            ),
        ));
    }
    Err(uncertain(root, pending))
}

fn clear_marker(root: &Path, marker: &Path, pending: &Pending) -> Result<(), HiveError> {
    fs::remove_file(marker).map_err(|_| uncertain(root, pending))
}

fn uncertain(root: &Path, pending: &Pending) -> HiveError {
    HiveError::new(
        ErrorCode::UnknownWriteOutcome,
        format!(
            "Hive upgrade publication could not be confirmed for root {}, source {}, branch {}, starting at {}. Keep {} in place. Once Cargo has stopped, inspect bin/hive, .crates.toml and .crates2.json in that root. Use Cargo to recover the same branch and root if needed, then remove the marker only after verifying the installation. Avoid retrying the upgrade while the publication is uncertain.",
            root.display(),
            pending.channel.source,
            pending.channel.branch,
            pending.commit,
            root.join(MARKER).display(),
        ),
    )
}

fn invalid(message: impl Into<String>) -> HiveError {
    HiveError::new(ErrorCode::InvalidArgument, message)
}

fn io_error(action: &str, error: io::Error) -> HiveError {
    HiveError::new(ErrorCode::IoError, format!("Could not {action} ({error})."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_build_directory_has_no_group_or_other_access() {
        let build = private_build_directory().unwrap();
        assert_eq!(build.path().metadata().unwrap().mode() & 0o077, 0);
    }

    #[test]
    fn cargo_tracking_accepts_literal_branch_and_refuses_ambiguous_channels() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let key = |source, query: &str| format!("hive 0.0.1-dev (git+{source}{query}#{commit})");
        let (channel, tracked_commit) =
            channel_from_key(&key(OFFICIAL_GIT, "?branch=release/testing")).unwrap();
        assert_eq!(channel.source, OFFICIAL_GIT);
        assert_eq!(channel.branch, "release/testing");
        assert_eq!(tracked_commit, commit);
        for query in [
            "",
            "?tag=v1",
            "?rev=HEAD",
            "?branch=one+two",
            "?branch=one%2Ftwo",
            "?branch=one&rev=HEAD",
            "?branch=one#two",
        ] {
            assert!(
                channel_from_key(&key(OFFICIAL_GIT, query)).is_err(),
                "{query}"
            );
        }
        assert!(
            channel_from_key(&key("https://example.invalid/hive.git", "?branch=main")).is_err()
        );
    }
}
