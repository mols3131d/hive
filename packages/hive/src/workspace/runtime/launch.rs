//! Prepare and verify the exact configuration inherited by Dolt.

use super::{
    HiveError, ScopedDirectory, at, child_dir, io_error, json_path, read_private, regular,
    require_private_dir, require_private_file, unavailable, unverified, write_new,
};
use serde_json::json;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::num::NonZeroU16;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command};

const SERVER_CONFIG: &str = "server-config.yaml";
const CONFIG_ID: &str = "config-id";
const CONFIG_SEALS: i32 =
    libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;

pub(super) fn prepare(
    db: &Path,
    run: &ScopedDirectory,
    port: NonZeroU16,
) -> Result<File, HiveError> {
    let bytes = server_config(db, &run.path, port)?;
    let config = seal_config(&bytes)?;
    write_new(run, SERVER_CONFIG, &bytes)?;
    let identity = config_identity(config.as_raw_fd(), &config.metadata().map_err(io_error)?);
    write_new(run, CONFIG_ID, identity.as_bytes())?;
    require_private_dir(run)?;
    require_private_file(&regular(run, SERVER_CONFIG)?)?;
    require_private_file(&regular(run, CONFIG_ID)?)?;
    Ok(config)
}

pub(super) fn path_flag(flag: &str, path: &Path) -> OsString {
    let mut arg = OsString::from(flag);
    arg.push(path);
    arg
}

fn server_args(fd: i32) -> [OsString; 4] {
    [
        "sql-server".into(),
        "--config".into(),
        format!("/proc/self/fd/{fd}").into(),
        "--skip-root-user-initialization".into(),
    ]
}

pub(super) fn spawn_configured(mut command: Command, config: &File) -> io::Result<Child> {
    let fd = config.as_raw_fd();
    command.args(server_args(fd));
    // SAFETY: config stays open across spawn. Only the forked child clears
    // close-on-exec, using the async-signal-safe fcntl call.
    unsafe {
        command.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}

pub(super) fn legacy_server_args(db: &Path, run: &Path, port: NonZeroU16) -> [OsString; 9] {
    [
        "sql-server".into(),
        "--skip-root-user-initialization".into(),
        "--host=127.0.0.1".into(),
        format!("--port={port}").into(),
        path_flag("--data-dir=", db),
        path_flag("--doltcfg-dir=", run),
        path_flag("--privilege-file=", &run.join("privileges.db")),
        "--event-scheduler=OFF".into(),
        "--loglevel=error".into(),
    ]
}

fn server_config(db: &Path, run: &Path, port: NonZeroU16) -> Result<Vec<u8>, HiveError> {
    // Dolt expands environment variables before parsing YAML. Double each
    // dollar so paths are literal, and use JSON quoting for YAML scalars.
    let literal = |path: &Path| json_path(path).map(|path| path.replace('$', "$$"));
    let json = serde_json::to_string(&json!({
        "log_level": "error",
        "behavior": { "event_scheduler": "OFF" },
        "listener": { "host": "127.0.0.1", "port": port },
        "data_dir": literal(db)?,
        "cfg_dir": literal(run)?,
        "privilege_file": literal(&run.join("privileges.db"))?,
    }))
    .map_err(|_| unavailable("Could not encode the Dolt launch configuration."))?;
    // JSON emits these characters literally. YAML rejects some of them and
    // interprets NEL, LS and PS as line breaks even inside quoted scalars.
    let mut yaml = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '\u{007f}'..='\u{009f}' | '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}' => {
                write!(yaml, "\\u{:04x}", u32::from(ch)).expect("writing to a String cannot fail");
            }
            _ => yaml.push(ch),
        }
    }
    Ok(yaml.into_bytes())
}

fn seal_config(bytes: &[u8]) -> Result<File, HiveError> {
    // SAFETY: the name is NUL-terminated and the flags permit sealing.
    let fd = unsafe {
        libc::memfd_create(
            c"hive-dolt-config".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd == -1 {
        return Err(io_error(io::Error::last_os_error()));
    }
    // SAFETY: memfd_create returned a fresh descriptor owned by this call.
    let mut file = unsafe { File::from_raw_fd(fd) };
    if fd < 3 {
        return Err(unavailable(
            "Dolt configuration requires a non-stdio descriptor.",
        ));
    }
    file.set_permissions(Permissions::from_mode(0o600))
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    // SAFETY: file owns fd, and these seals freeze its bytes and size.
    if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, CONFIG_SEALS) } == -1 {
        return Err(io_error(io::Error::last_os_error()));
    }
    Ok(file)
}

fn config_identity(fd: i32, metadata: &Metadata) -> String {
    format!("{fd}:{}:{}", metadata.dev(), metadata.ino())
}

// After reboot there is no sealed descriptor. Only a configured launch has
// a private copy that independently binds its nonce directory, DB and port.
pub(super) fn verify_recorded_launch(
    db: &Path,
    run: &ScopedDirectory,
    port: NonZeroU16,
) -> Result<(), HiveError> {
    verify_launch_entries(run, "")?;
    let config = regular(run, SERVER_CONFIG).map_err(|_| {
        unverified("Previous-boot recovery requires the original private Dolt configuration.")
    })?;
    require_private_file(&config)?;
    if !matches_config(config, db, run, port)? {
        return Err(unverified(
            "The saved Dolt configuration does not match. Preserve the launch files for inspection.",
        ));
    }
    Ok(())
}

// Cleanup removes the entire tree. Only descend through the two levels of
// private metadata created by Dolt 2.7.6 in the launch's isolated HOME.
fn verify_launch_entries(dir: &ScopedDirectory, parent: &str) -> Result<(), HiveError> {
    let unexpected = || unverified("Unexpected launch files require inspection.");
    require_private_dir(dir)?;
    for entry in fs::read_dir(at(dir, "")).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let filename = entry.file_name();
        let name = filename.to_str().ok_or_else(unexpected)?;
        match (parent, name) {
            ("", ".dolt" | ".doltcfg") | (".dolt", "eventsData") => {
                verify_launch_entries(&child_dir(dir, name)?, name)?;
            }
            ("", SERVER_CONFIG) => {} // The caller checks its exact bytes.
            (
                "",
                CONFIG_ID | "binary-id" | "reader-password" | "writer-password" | "privileges.db",
            ) => {
                require_private_file(&regular(dir, name)?)?;
            }
            (".dolt", "config_global.json") | ("eventsData", "dolt.lock") => {
                require_dolt_file(dir, name)?;
            }
            ("eventsData", name) if is_event_file(name) => require_dolt_file(dir, name)?,
            _ => return Err(unexpected()),
        }
    }
    Ok(())
}

fn is_event_file(name: &str) -> bool {
    name.strip_suffix(".devts").is_some_and(|id| {
        id.len() == 22
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}

// Dolt sets its own file modes inside the private directory.
fn require_dolt_file(dir: &ScopedDirectory, name: &str) -> Result<(), HiveError> {
    let file = regular(dir, name)?.metadata().map_err(io_error)?;
    if file.nlink() != 1 || file.uid() != dir.directory_file().metadata().map_err(io_error)?.uid() {
        return Err(unverified(
            "Shared or foreign Dolt launch files require inspection.",
        ));
    }
    Ok(())
}

pub(super) fn verify_server_launch(
    proc: &Path,
    cmdline: &[u8],
    db: &Path,
    run: &ScopedDirectory,
    port: NonZeroU16,
) -> Result<(), HiveError> {
    let actual = cmdline
        .strip_suffix(&[0])
        .ok_or_else(|| unverified("Dolt launch arguments are unavailable."))?;
    let matches = |args: &[OsString]| {
        actual
            .split(|byte| *byte == 0)
            .skip(1)
            .eq(args.iter().map(|arg| arg.as_bytes()))
    };
    if matches(&legacy_server_args(db, &run.path, port)) {
        return Ok(());
    }
    let identity = read_private(run, CONFIG_ID)?;
    let fd = identity
        .split_once(':')
        .and_then(|(fd, _)| fd.parse::<i32>().ok())
        .filter(|fd| *fd >= 3)
        .ok_or_else(|| unverified("The Dolt launch configuration identity is invalid."))?;
    if !matches(&server_args(fd)) {
        return Err(unverified("Dolt launch arguments changed."));
    }
    let path = proc.join("fd").join(fd.to_string());
    let matches_file = |metadata: &Metadata| {
        metadata.is_file()
            && metadata.nlink() == 0
            && metadata.mode() & 0o777 == 0o600
            && config_identity(fd, metadata) == identity
    };
    if !matches_file(&fs::metadata(&path).map_err(io_error)?) {
        return Err(unverified(
            "The Dolt launch configuration descriptor changed.",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(&path)
        .map_err(io_error)?;
    // SAFETY: file is open for the duration of the call.
    let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
    if !matches_file(&file.metadata().map_err(io_error)?)
        || seals == -1
        || seals & CONFIG_SEALS != CONFIG_SEALS
    {
        return Err(unverified(
            "Dolt's configuration descriptor is not the sealed launch file.",
        ));
    }
    if !matches_config(file, db, run, port)? {
        return Err(unverified(
            "The sealed Dolt launch configuration does not match.",
        ));
    }
    Ok(())
}

fn matches_config(
    file: File,
    db: &Path,
    run: &ScopedDirectory,
    port: NonZeroU16,
) -> Result<bool, HiveError> {
    let expected = server_config(db, &run.path, port)?;
    let mut contents = Vec::new();
    file.take(expected.len() as u64 + 1)
        .read_to_end(&mut contents)
        .map_err(io_error)?;
    Ok(contents == expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::Value;
    use std::process::Stdio;
    #[test]
    fn verifies_exact_configured_and_legacy_launches() {
        let directory = tempfile::Builder::new()
            .prefix("hive-runtime-$HOME-")
            .tempdir()
            .unwrap();
        let root = directory.path();
        let run = ScopedDirectory::open_absolute(root).unwrap();
        let db = root.join("data ${HOME} $$ ' \"\\\n\u{7f}\u{85}\u{2028}\u{2029}");
        let proc = Path::new("/proc/self");
        let port = NonZeroU16::new(3307).unwrap();
        let encode = |args: &[OsString]| {
            let mut cmdline = b"/fixture/dolt\0".to_vec();
            for arg in args {
                cmdline.extend_from_slice(arg.as_bytes());
                cmdline.push(0);
            }
            cmdline
        };
        let legacy = encode(&legacy_server_args(&db, root, port));
        verify_server_launch(proc, &legacy, &db, &run, port).unwrap();
        assert!(
            verify_server_launch(
                proc,
                &[legacy, b"--config=other\0".to_vec()].concat(),
                &db,
                &run,
                port
            )
            .is_err()
        );

        let bytes = server_config(&db, root, port).unwrap();
        let yaml = std::str::from_utf8(&bytes).unwrap();
        assert!(yaml.contains(r"\u007f\u0085\u2028\u2029"));
        let config: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(config["data_dir"], db.to_str().unwrap().replace('$', "$$"));
        assert_eq!(config["behavior"]["event_scheduler"], "OFF");

        let mut sealed = seal_config(&bytes).unwrap();
        let fd = sealed.as_raw_fd();
        let configured = encode(&server_args(fd));
        assert!(verify_server_launch(proc, &configured, &db, &run, port).is_err());
        let identity = config_identity(fd, &sealed.metadata().unwrap());
        write_new(&run, CONFIG_ID, identity.as_bytes()).unwrap();
        write_new(&run, SERVER_CONFIG, &bytes).unwrap();
        verify_server_launch(proc, &configured, &db, &run, port).unwrap();
        assert!(
            verify_server_launch(proc, &configured, &db, &run, NonZeroU16::new(3308).unwrap())
                .is_err()
        );

        fs::rename(root.join(SERVER_CONFIG), root.join("moved-config")).unwrap();
        write_new(&run, SERVER_CONFIG, b"replacement").unwrap();
        verify_server_launch(proc, &configured, &db, &run, port).unwrap();
        assert_eq!(
            sealed.write_all(b"changed").unwrap_err().raw_os_error(),
            Some(libc::EPERM)
        );
        assert_eq!(
            sealed.set_len(0).unwrap_err().raw_os_error(),
            Some(libc::EPERM)
        );

        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "exec /bin/cat \"$3\"", "fixture"])
            .stdout(Stdio::piped());
        let output = spawn_configured(command, &sealed)
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, bytes);

        let replacement = seal_config(&bytes).unwrap();
        let other_fd = replacement.as_raw_fd();
        let original = sealed.metadata().unwrap();
        fs::write(root.join(CONFIG_ID), config_identity(other_fd, &original)).unwrap();
        assert!(
            verify_server_launch(proc, &encode(&server_args(other_fd)), &db, &run, port).is_err()
        );
    }
}
