use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::directory::{dir_metadata, fd_path, same_inode};
use super::io_error;
use crate::diagnostics::{self, Stage};
use crate::dolt::DOLT_VERSION;
use crate::error::{ErrorCode, HiveError};

pub(crate) struct Installed<'a> {
    dolt: PathBuf,
    git: PathBuf,
    scratch: &'a File,
    pub(super) home: PathBuf,
}

impl<'a> Installed<'a> {
    pub(crate) fn check(scratch: &'a File) -> Result<Self, HiveError> {
        let installed = Self::locate(scratch)?;
        check_dolt_version(&installed.dolt(&installed.home, &["version"], None)?)?;
        if !installed
            .git(&installed.home, &["--version"])?
            .starts_with("git version ")
        {
            return Err(unrecognized_git_version());
        }
        Ok(installed)
    }

    fn locate(scratch: &'a File) -> Result<Self, HiveError> {
        Ok(Self {
            dolt: installed_path("dolt")?,
            git: installed_path("git")?,
            scratch,
            home: fd_path(scratch),
        })
    }

    fn doctor_versions(&self) -> Result<(String, &'static str), HiveError> {
        let mut command = self.dolt_command(&self.home);
        command.arg("version");
        let dolt = check_dolt_version(&run_version(command, "Dolt")?)?;
        let mut command = self.git_command(&self.home);
        command.arg("--version");
        let stdout = run_version(command, "Git")?;
        let git = stdout
            .trim()
            .strip_prefix("git version ")
            .filter(|version| {
                version.len() <= 64
                    && version.split('.').count() >= 3
                    && version.split('.').all(|part| {
                        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                    })
            })
            .ok_or_else(unrecognized_git_version)?;
        Ok((git.to_owned(), dolt))
    }

    pub(crate) fn query(&self, db: &Path, query: &str) -> Result<Vec<Value>, HiveError> {
        let stdout = self.dolt(db, &["sql", "-r", "json", "-q", query], None)?;
        query_rows(&stdout)
    }

    pub(crate) fn dolt(
        &self,
        cwd: &Path,
        args: &[&str],
        input: Option<File>,
    ) -> Result<String, HiveError> {
        let mut command = self.dolt_command(cwd);
        command.args(args);
        if let Some(input) = input {
            command.stdin(input);
        }
        run(command, "Dolt", args[0])
    }

    pub(crate) fn prepare_dolt_restore(&self) -> Result<(), HiveError> {
        for (key, value) in [("user.name", "Hive"), ("user.email", "backup@hive.invalid")] {
            self.dolt(
                &self.home,
                &["config", "--global", "--add", key, value],
                None,
            )?;
        }
        Ok(())
    }

    pub(crate) fn dolt_binary(&self) -> &Path {
        &self.dolt
    }

    fn dolt_command(&self, cwd: &Path) -> Command {
        let mut command = self.command(&self.dolt, cwd);
        command
            .env("DOLT_ROOT_PATH", &self.home)
            .env("DOLT_DISABLE_VERSION_CHECKS", "true")
            .env("DOLT_DISABLE_EVENT_FLUSH", "true");
        command
    }

    pub(crate) fn git(&self, cwd: &Path, args: &[&str]) -> Result<String, HiveError> {
        let mut command = self.git_command(cwd);
        command.args(args);
        run(command, "Git", args[0])
    }

    pub(crate) fn read_committed_soul(
        &self,
        assets: &Path,
        revision: &str,
        path: &str,
    ) -> Result<Vec<u8>, HiveError> {
        crate::config_git::read_committed_asset_blob(
            &|| Ok(self.git_command(assets)),
            revision,
            Path::new(path),
        )?
        .ok_or_else(|| {
            HiveError::new(
                ErrorCode::NotFound,
                "The selected Queen's Soul is missing from the asset commit.",
            )
        })
    }

    pub(crate) fn git_command(&self, cwd: &Path) -> Command {
        let mut command = self.command(&self.git, cwd);
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_DEFAULT_HASH", "sha1")
            .env("GIT_DEFAULT_REF_FORMAT", "files")
            .env("GIT_AUTHOR_NAME", "Hive")
            .env("GIT_AUTHOR_EMAIL", "bootstrap@hive.invalid")
            .env("GIT_COMMITTER_NAME", "Hive")
            .env("GIT_COMMITTER_EMAIL", "bootstrap@hive.invalid")
            .args(["-c", "core.hooksPath=/dev/null"]);
        command
    }

    fn command(&self, executable: &Path, cwd: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .current_dir(cwd)
            .env_clear()
            .env("HOME", &self.home)
            .env("TMPDIR", &self.home)
            .env("XDG_CONFIG_HOME", &self.home)
            .env("XDG_DATA_HOME", &self.home)
            .env("XDG_CACHE_HOME", &self.home)
            .env("XDG_STATE_HOME", &self.home)
            .env("XDG_RUNTIME_DIR", &self.home)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null());

        // SAFETY: The closure calls only async-signal-safe Linux operations
        // between fork and exec. Check for a parent exit before prctl took effect.
        let parent = std::process::id() as libc::pid_t;
        let scratch = self.scratch.as_raw_fd();
        unsafe {
            command.pre_exec(move || {
                libc::umask(0o077);
                // Keep only our scratch directory across exec. CLOEXEC keeps
                // Rust's exec-error pipe usable until exec replaces the child.
                if libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ) != 0
                    || libc::fcntl(scratch, libc::F_SETFD, 0) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        command
    }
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
        Installed::locate(&directory)?.doctor_versions()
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

fn query_rows(stdout: &str) -> Result<Vec<Value>, HiveError> {
    #[derive(serde::Deserialize)]
    struct Rows {
        rows: Vec<Value>,
    }
    // Dolt 2.7.6 prints an empty object when a SELECT returns zero rows.
    if stdout.trim() == "{}" {
        return Ok(Vec::new());
    }
    serde_json::from_str::<Rows>(stdout)
        .map(|result| result.rows)
        .map_err(|_| {
            HiveError::new(
                ErrorCode::AuthorityUnverified,
                "Could not decode the Dolt query result.",
            )
        })
}

fn check_dolt_version(stdout: &str) -> Result<&'static str, HiveError> {
    let version = stdout.trim().strip_prefix("dolt version ").filter(|value| {
        !value.is_empty()
            && value.len() <= 24
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
    });
    if version != Some(DOLT_VERSION) {
        let detected = version.map_or_else(
            || "The executable returned an unrecognized version.".to_owned(),
            |value| format!("Installed version is {value}."),
        );
        return Err(HiveError::new(
            ErrorCode::SchemaIncompatible,
            format!("Hive requires Dolt {DOLT_VERSION}. {detected}"),
        ));
    }
    Ok(DOLT_VERSION)
}

fn run_version(mut command: Command, engine: &str) -> Result<String, HiveError> {
    const LIMIT: usize = 1024;
    const TIMEOUT: Duration = Duration::from_secs(3);
    let failed = |reason| {
        HiveError::new(
            ErrorCode::RuntimeUnavailable,
            format!("{engine} version probe {reason}."),
        )
    };
    let mut disposition = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: The buffer is valid and a null action only reads the disposition.
    if unsafe { libc::sigaction(libc::SIGCHLD, std::ptr::null(), disposition.as_mut_ptr()) } != 0 {
        return Err(failed("could not inspect child reaping"));
    }
    // SAFETY: sigaction initialized the disposition.
    let disposition = unsafe { disposition.assume_init() };
    if disposition.sa_sigaction != libc::SIG_DFL || disposition.sa_flags & libc::SA_NOCLDWAIT != 0 {
        return Err(failed("requires waitable children"));
    }
    let deadline = Instant::now() + TIMEOUT;
    let mut child = command
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| failed("could not start"))?;
    let leader = child.id() as libc::pid_t;
    let mut stdout = child.stdout.take().expect("version stdout is piped");
    let output = (|| {
        let mut output = Vec::new();
        let mut buffer = [0; 256];
        let mut poll_fd = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(failed("timed out"));
            }
            // SAFETY: poll_fd is initialized and stdout owns the live descriptor.
            let ready = unsafe { libc::poll(&mut poll_fd, 1, remaining.as_millis().max(1) as i32) };
            if ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            match ready {
                0 => return Err(failed("timed out")),
                ..0 => return Err(failed("could not read output")),
                _ => {}
            }
            // The pipe has readable bytes or EOF, and there is no other reader.
            let capacity = buffer.len().min(LIMIT + 1 - output.len());
            let count = match stdout.read(&mut buffer[..capacity]) {
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(failed("could not read output")),
            };
            if count == 0 {
                break;
            }
            if output.len() + count > LIMIT {
                return Err(failed("exceeded its output limit"));
            }
            output.extend_from_slice(&buffer[..count]);
        }
        Ok(output)
    })();

    let output = loop {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: The buffer is valid and leader is the PID returned by spawn.
        // WNOWAIT observes exit without releasing the PID that names our group.
        if unsafe {
            libc::waitid(
                libc::P_PID,
                leader as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        } != 0
        {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            // Without waitable-child evidence, do not signal the numeric group.
            return Err(failed("could not verify its child"));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if output.is_err() {
            break output;
        }
        if remaining.is_zero() {
            break Err(failed("timed out"));
        }
        // SAFETY: On success waitid returned a child event or left si_pid zero.
        if unsafe { info.assume_init().si_pid() } != 0 {
            break output;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    };

    // SAFETY: spawn placed this probe in a fresh group named by its leader.
    // The waitable leader remains unreaped, reserving that ID until after killpg.
    let signaled = unsafe { libc::killpg(leader, libc::SIGKILL) };
    if signaled != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failed("could not terminate its process group"));
    }
    let status = child.wait().map_err(|_| failed("could not be reaped"))?;
    let output = output?;
    if !status.success() {
        return Err(failed("failed"));
    }
    String::from_utf8(output).map_err(|_| failed("returned invalid output"))
}

fn unrecognized_git_version() -> HiveError {
    HiveError::new(
        ErrorCode::RuntimeUnavailable,
        "The installed Git executable returned an unrecognized version.",
    )
}

// Dolt 2.7.6 explicitly sets broad permissions on some internal files.
// Only touch regular single-link files within the verified private staging tree.
pub(crate) fn restrict_db_modes(db: &Path) -> Result<(), HiveError> {
    fn restrict(directory: &Path) -> io::Result<()> {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o700))?;
                restrict(&entry.path())?;
            } else if meta.is_file() && meta.nlink() == 1 {
                fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o600))?;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected Dolt file",
                ));
            }
        }
        Ok(())
    }
    restrict(db).map_err(|_| io_error("Could not secure the staged Dolt repository."))
}

fn installed_path(name: &str) -> Result<PathBuf, HiveError> {
    let mut found_unusable = false;
    if let Some(path) = env::var_os("PATH") {
        for directory in env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            let entry = directory.join(name);
            match entry.metadata() {
                Ok(meta) if meta.is_file() && meta.permissions().mode() & 0o111 != 0 => {
                    return Ok(entry);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => found_unusable = true,
            }
        }
    }
    let detail = if found_unusable {
        "is present but unusable"
    } else {
        "was not found"
    };
    Err(HiveError::new(
        ErrorCode::RuntimeUnavailable,
        format!("The installed {name} executable {detail} on absolute PATH entries."),
    ))
}

fn run(mut command: Command, engine: &str, step: &str) -> Result<String, HiveError> {
    let output = command.output().map_err(|error| {
        HiveError::new(
            ErrorCode::RuntimeUnavailable,
            format!("Could not execute installed {engine} for {step} ({error})."),
        )
    })?;
    if !output.status.success() {
        return Err(HiveError::new(
            if matches!(step, "version" | "--version") {
                ErrorCode::RuntimeUnavailable
            } else {
                ErrorCode::IoError
            },
            format!("{engine} failed during {step} ({}).", output.status),
        ));
    }
    String::from_utf8(output.stdout).map_err(|_| {
        HiveError::new(
            ErrorCode::IoError,
            format!("{engine} returned invalid output during {step}."),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_query_output_is_distinct_from_empty_rows() {
        assert!(query_rows("{}\n").unwrap().is_empty());
        assert!(query_rows(r#"{"rows":[]}"#).unwrap().is_empty());
        let error = query_rows(r#"{"rows":"private"}"#).unwrap_err();
        assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
        assert!(error.to_string().contains("Dolt query"));
        assert!(!error.to_string().contains("private"));
    }
}
