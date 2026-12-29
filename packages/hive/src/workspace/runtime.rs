//! Start, verify and stop the owned Dolt server for a registered workspace.

mod access;
mod files;
mod launch;
mod migration;
mod pending;
mod previous_boot;
mod process;
mod recovery;
pub(crate) mod transfer;

pub(crate) use access::{
    RuntimeTarget, WriterRuntime, with_exclusive_owned_snapshot, with_explicit_reader,
    with_operation_snapshot, with_owned_snapshot, with_owned_target, with_owned_target_then,
    with_writer_runtime,
};
pub(crate) use files::require_local_filesystem;
use files::{
    at, child_dir, clear_intent, create_run, lock_file, read_private, record_launch_intent,
    regular, remove_run, require_current_directory, require_private_dir, require_private_file,
    same_file, sync, write_new,
};
use launch::{path_flag, spawn_configured, verify_server_launch};
use process::{
    exited, owns_listener, owns_store, pidfd, proc_dir, send_signal, stop_child, verify_pidfd,
    wait_for_listener,
};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::num::NonZeroU16;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::cli::{CommonOptions, Format, WorkspaceCommand};
use crate::config_file::ScopedDirectory;
use crate::diagnostics::{self, Stage};
use crate::dolt::{DOLT_VERSION, DoltTarget, Snapshot, is_uuid, parse_port};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::json_path;
use crate::workspace::config::{Candidate, read_explicit, select_workspace};
use crate::workspace::state::{
    Loopback, Server, check_server, find_state, process_evidence, process_start, read_json,
};

const WAIT: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_millis(25);
const DATABASE: &str = "db";

pub(crate) fn run<Resolve>(
    options: &CommonOptions,
    command: &WorkspaceCommand,
    format: &mut Format,
    prepare_pending: impl FnOnce(&[u8], &str, &str) -> Result<Resolve, HiveError>,
) -> Result<Value, HiveError>
where
    Resolve: FnOnce(&mut Snapshot) -> Result<&'static str, HiveError>,
{
    with_registered(
        options,
        format,
        matches!(command, WorkspaceCommand::Stop),
        |workspace, state, check_selection| {
            let migration = match command {
                WorkspaceCommand::MigrateProjectSlugs => Some(migration::PROJECT_SLUGS),
                WorkspaceCommand::MigrateTaskSchemas => Some(migration::TASK_SCHEMAS),
                WorkspaceCommand::MigrateTaskArtifacts => Some(migration::TASK_ARTIFACTS),
                _ => None,
            };
            if let Some(step) = migration {
                return migration::run(step, workspace, state, check_selection);
            }
            migration::require_idle(state)?;
            let root = json_path(&workspace.root.path)?;
            if let WorkspaceCommand::Recover {
                previous_boot,
                dolt_bin,
            } = command
            {
                if *previous_boot {
                    return previous_boot::recover(state, workspace, check_selection);
                }
                return recovery::recover(
                    state,
                    workspace,
                    root,
                    dolt_bin
                        .as_deref()
                        .expect("pending recovery requires --dolt-bin"),
                    check_selection,
                    prepare_pending,
                );
            }

            let id = workspace.workspace_id();
            require_no_launch_intent(state)?;
            let store = recovery::Store::open(&workspace.root)?;
            let server: Option<Server> = read_json(Some(state), "server.json")?;
            match command {
                WorkspaceCommand::Start { dolt_bin, port } => {
                    if server.is_some() {
                        return Err(unverified(
                            "A server record already exists. Check workspace status before starting.",
                        ));
                    }
                    if state.contains(c"pending-request.json")? {
                        return Err(unverified(
                            "A pending request requires recovery before start.",
                        ));
                    }
                    start(
                        state,
                        &store.db,
                        &store.noms,
                        workspace,
                        dolt_bin,
                        parse_port(port)?,
                        check_selection,
                    )
                }
                WorkspaceCommand::Stop => {
                    let server =
                        server.ok_or_else(|| unverified("No owned server is recorded."))?;
                    check_server(&server, id, root)?;
                    // Recheck the supervisor's launch under the workspace lock.
                    if crate::local_path::development()
                        && std::env::var_os("HIVE_DEV_STOP_NONCE")
                            .is_some_and(|expected| expected != OsStr::new(&server.nonce))
                    {
                        return Err(unverified("The development launch changed before stop."));
                    }
                    stop(state, &store, &server, check_selection)
                }
                WorkspaceCommand::Recover { .. }
                | WorkspaceCommand::Status(_)
                | WorkspaceCommand::MigrateProjectSlugs
                | WorkspaceCommand::MigrateTaskSchemas
                | WorkspaceCommand::MigrateTaskArtifacts => unreachable!(),
            }
        },
    )
}

fn with_registered<T>(
    options: &CommonOptions,
    format: &mut Format,
    stopping: bool,
    operation: impl FnOnce(
        &Candidate,
        &ScopedDirectory,
        &dyn Fn() -> Result<(), HiveError>,
    ) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    let workspace = select_workspace(options, format)?.candidate;
    diagnostics::stage(Stage::Runtime);
    let id = workspace.workspace_id();
    let state = find_state(id, &workspace.root.path)?
        .ok_or_else(|| unverified("No active-root registration exists for this workspace."))?;
    require_private_dir(&state)?;
    require_local_filesystem(&state)?;
    // All registrations publish a stable lock. Never recreate a missing
    // inode, which could still be held by a different process.
    let held = lock_file(regular(&state, "lock")?, libc::LOCK_EX)?;

    // Resolve again after taking the lock. A moved path or replaced descriptor
    // must not give a different root or UUID access to this state.
    let check_selection = || -> Result<(), HiveError> {
        if !stopping {
            crate::local_path::check_layout()?;
        }
        let selected = read_explicit(&workspace.root.path)?;
        if !same_file(&held, &regular(&state, "lock")?)?
            || workspace.root.file_identity()? != selected.root.file_identity()?
            || selected.workspace_id() != id
            || selected.policy_revision() != workspace.policy_revision()
            || find_state(id, &workspace.root.path)?
                .ok_or_else(|| unverified("The workspace state directory disappeared."))?
                .file_identity()?
                != state.file_identity()?
        {
            return Err(unverified("The selected workspace or its state changed."));
        }
        transfer::require_active(&state, &workspace)
    };
    check_selection()?;
    operation(&workspace, &state, &check_selection)
}

pub(crate) fn backup(
    options: &CommonOptions,
    destination: &Path,
    include_conversations: bool,
    format: &mut Format,
) -> Result<Value, HiveError> {
    with_registered(
        options,
        format,
        false,
        |workspace, state, check_selection| {
            let store = recovery::Store::open(&workspace.root)?;
            let (db, native, noms) = (&store.db, &store.dolt, &store.noms);
            let check_stopped = || {
                migration::require_idle(state)?;
                check_selection()?;
                check_stopped_store(workspace, state, &store, false)?;
                let selected = read_explicit(&workspace.root.path)?;
                if selected.storage_schema_version() != workspace.storage_schema_version() {
                    return Err(unverified(
                        "The workspace storage schema changed before backup.",
                    ));
                }
                Ok(())
            };
            check_stopped()?;
            crate::workspace::backup::create(
                workspace,
                state,
                db,
                native,
                noms,
                (destination, include_conversations),
                check_stopped,
            )
        },
    )
}

fn check_stopped_store(
    workspace: &Candidate,
    state: &ScopedDirectory,
    store: &recovery::Store,
    allow_migration: bool,
) -> Result<(), HiveError> {
    for dir in [&workspace.root, state, &store.db, &store.dolt, &store.noms] {
        require_current_directory(dir)?;
    }
    if state.contains(c"pending-request.json")?
        || state.contains(c"starting")?
        || state.contains(c"server.json")?
        || store.dolt.contains(c"sql-server.info")?
    {
        return Err(unverified(
            "Offline maintenance requires a stopped workspace with no pending request.",
        ));
    }
    for entry in fs::read_dir(at(state, "")).map_err(io_error)? {
        match entry.map_err(io_error)?.file_name().to_str() {
            Some("lock" | "active-root.json") => {}
            Some(recovery::PROOF) => {
                let proof = regular(state, recovery::PROOF)
                    .map_err(|_| unverified("The retained recovery proof is unsafe."))?;
                require_private_file(&proof)?;
            }
            Some(migration::NAME) if allow_migration => {
                require_private_file(&regular(state, migration::NAME)?)?;
            }
            _ => {
                return Err(unverified(
                    "Unrecognized workspace runtime state requires inspection.",
                ));
            }
        }
    }
    // Offline Dolt commands acquire the store lock themselves. Refuse a running
    // external process before entering maintenance under Hive's lifecycle lock.
    files::lock_store(&store.noms)?;
    Ok(())
}

fn start(
    state: &ScopedDirectory,
    db: &ScopedDirectory,
    noms: &ScopedDirectory,
    workspace: &Candidate,
    executable: &Path,
    port: NonZeroU16,
    check_selection: &dyn Fn() -> Result<(), HiveError>,
) -> Result<Value, HiveError> {
    let id = workspace.workspace_id();
    let root = json_path(&workspace.root.path)?;
    if !executable.is_absolute() || port.get() < 1024 {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Specify an absolute Dolt binary and a port between 1024 and 65535.",
        ));
    }
    let executable = executable.canonicalize().map_err(io_error)?;
    let binary = fs::metadata(&executable).map_err(io_error)?;
    if !binary.is_file() {
        return Err(unavailable("The selected Dolt binary is unavailable."));
    }
    // Reserve the requested endpoint while preparing offline. Readiness checks
    // below catch another listener winning the race between release and bind.
    let available = TcpListener::bind(("127.0.0.1", port.get()))
        .map_err(|_| unavailable("The requested loopback port is unavailable."))?;
    let self_pid = i32::try_from(std::process::id())
        .map_err(|_| unavailable("The local PID is outside the supported range."))?;
    let capability = pidfd(self_pid)?;
    send_signal(&capability, 0)?;
    let nonce = token()?;
    let run = create_run(state, &nonce)?;
    let command = || dolt_command(&executable, &run.path);
    let prepare = || -> Result<File, HiveError> {
        let mut version = command();
        version.arg("version").stdout(Stdio::piped());
        let version = run_checked(&mut version, None)?;
        let version = String::from_utf8_lossy(&version);
        if version.trim() != format!("dolt version {DOLT_VERSION}") {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                format!("Workspace lifecycle requires Dolt {DOLT_VERSION}."),
            ));
        }
        let reader = token()?;
        let writer = token()?;
        let reader_user = reader_name(&nonce);
        let writer_user = credential_name("writer", &nonce);
        // This working directory is new and contains no database or server
        // metadata. Embedded SQL cannot attach to the selected workspace here.
        let mut provision = command();
        provision
            .arg(path_flag(
                "--privilege-file=",
                &run.path.join("privileges.db"),
            ))
            .arg("sql");
        let schema_grant = if workspace.storage_schema_version() >= crate::dolt::TASK_SCHEMA_VERSION
        {
            format!("GRANT INSERT ON db.task_schemas TO '{writer_user}'@'127.0.0.1';")
        } else {
            String::new()
        };
        let artifact_grant =
            if workspace.storage_schema_version() >= crate::dolt::TASK_ARTIFACT_VERSION {
                format!("GRANT INSERT ON db.task_artifacts TO '{writer_user}'@'127.0.0.1';")
            } else {
                String::new()
            };
        let sql = format!(
            "CREATE USER '{reader_user}'@'127.0.0.1' IDENTIFIED BY '{reader}';
             CREATE USER '{writer_user}'@'127.0.0.1' IDENTIFIED BY '{writer}';
             GRANT SELECT ON db.* TO '{reader_user}'@'127.0.0.1';
             GRANT SELECT ON db.* TO '{writer_user}'@'127.0.0.1';
             GRANT UPDATE ON db.workspace_counters TO '{writer_user}'@'127.0.0.1';
             GRANT UPDATE, INSERT ON db.issues TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT ON db.issue_updates TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT ON db.operation_receipts TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT, UPDATE ON db.artifacts TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT ON db.artifact_areas TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT ON db.artifact_issues TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT, UPDATE ON db.areas TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT, UPDATE ON db.projects TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT ON db.project_issues TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT, DELETE ON db.issue_dependencies TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT, UPDATE ON db.bots TO '{writer_user}'@'127.0.0.1';
             GRANT INSERT, DELETE ON db.issue_claims TO '{writer_user}'@'127.0.0.1';
             {schema_grant}
             {artifact_grant}
             DROP USER 'root'@'localhost';"
        );
        run_checked(&mut provision, Some(sql.as_bytes()))?;
        for (name, contents) in [
            ("reader-password", reader),
            ("writer-password", writer),
            ("binary-id", format!("{}:{}", binary.dev(), binary.ino())),
        ] {
            write_new(&run, name, contents.as_bytes())?;
        }
        regular(&run, "privileges.db")?
            .sync_all()
            .map_err(io_error)?;
        let config = launch::prepare(&db.path, &run, port)?;
        sync(&run)?;
        check_selection()?;
        record_launch_intent(state, &run, db, &nonce)?;
        Ok(config)
    };
    let config = match prepare() {
        Ok(config) => config,
        Err(error) => {
            if !state.contains(c"starting")? {
                remove_run(&run)?;
            }
            return Err(error);
        }
    };

    drop(available);
    let mut child = match spawn_configured(command(), &config) {
        Ok(child) => child,
        Err(error) => {
            clear_intent(state, &run)?;
            return Err(io_error(error));
        }
    };
    drop(config);
    let pid = i32::try_from(child.id()).map_err(|_| unavailable("Dolt PID is out of range."))?;
    let handle = pidfd(pid)?;
    let ready = (|| -> Result<Value, HiveError> {
        let proc = proc_dir(pid);
        let stat = fs::read_to_string(proc.join("stat")).map_err(io_error)?;
        let (_, start_ticks) = process_start(&stat)
            .ok_or_else(|| unverified("Could not read the launched process start identity."))?;
        let server = Server {
            version: 2,
            workspace_id: id.to_owned(),
            workspace_root: root.to_owned(),
            pid,
            boot_id: boot()?,
            start_ticks,
            nonce,
            endpoint: Loopback {
                port,
                database: DATABASE.to_owned(),
            },
        };
        wait_for_listener(&handle, &proc, port)?;
        let identity = verify(&server, state, &run, noms, &handle)?;
        check_selection()?;
        if identity["storage_schema_version"] != workspace.storage_schema_version() {
            return Err(schema_mismatch());
        }
        let bytes = serde_json::to_vec(&server)
            .map_err(|_| unavailable("Could not encode the server record."))?;
        write_new(&run, "server.json", &bytes)?;
        // A hard link publishes the complete record without replacing a
        // competing file. The intent remains until publication is synced.
        fs::hard_link(at(&run, "server.json"), at(state, "server.json")).map_err(io_error)?;
        sync(state)?;
        fs::remove_file(at(&run, "server.json")).map_err(io_error)?;
        fs::remove_file(at(state, "starting")).map_err(io_error)?;
        sync(state)?;
        Ok(json!({
            "state": "running",
            "workspace_id": id,
            "workspace_root": root,
            "database": DATABASE,
            "port": port,
            "reader_user": reader_name(&server.nonce),
            "reader_password_file": json_path(&run.path.join("reader-password"))?,
            "committed_identity": identity,
            "verification": {
                "active_root": "matched",
                "process": "pid_start_verified",
                "storage": "selected_store_lock_verified",
                "endpoint": "owned_loopback_listener_verified"
            }
        }))
    })();
    if ready.is_err()
        && stop_child(&handle, &mut child).is_ok()
        && !state.contains(c"server.json")?
    {
        clear_intent(state, &run)?;
    }
    ready
}

fn stop(
    state: &ScopedDirectory,
    store: &recovery::Store,
    server: &Server,
    check_selection: &dyn Fn() -> Result<(), HiveError>,
) -> Result<Value, HiveError> {
    if server.endpoint.database != DATABASE {
        return Err(unverified(
            "The recorded database is outside the supported workspace layout.",
        ));
    }
    let run = child_dir(state, &format!("run-{}", server.nonce))?;
    require_private_dir(&run)?;
    // Acquire a kernel process handle before checking mutable procfs entries.
    let handle = pidfd(server.pid)?;
    let capture = verify_with(server, state, &run, &store.noms, &handle, |_, check| {
        let capture = recovery::capture(state, store, server, &run)?;
        check_selection()?;
        require_no_launch_intent(state)?;
        check()?;
        Ok(capture)
    })?;
    send_signal(&handle, libc::SIGTERM)?;
    if !exited(&handle, WAIT)? {
        return Err(unavailable(
            "Dolt exit was not confirmed; runtime state was preserved.",
        ));
    }
    check_selection()?;
    require_no_launch_intent(state)?;
    if read_json::<Server>(Some(state), "server.json")?.as_ref() != Some(server) {
        return Err(unverified(
            "The owned Dolt server record changed during stop.",
        ));
    }
    if let Some(capture) = capture {
        capture.record_exit(state, store, server)?;
    }
    finish_owned_stop(state, &run)?;
    Ok(json!({
        "state": "stopped",
        "workspace_id": server.workspace_id,
        "workspace_root": server.workspace_root,
        "process_exit": "pidfd_verified",
        "pending_request": if state.contains(c"pending-request.json")? { "recorded" } else { "unrecorded" },
    }))
}

fn finish_owned_stop(state: &ScopedDirectory, run: &ScopedDirectory) -> Result<(), HiveError> {
    // A failed credential-directory cleanup must not leave a dead server
    // recorded as active. Any pending exit proof has already been synced.
    fs::remove_file(at(state, "server.json")).map_err(io_error)?;
    sync(state)?;
    remove_run(run)
}

fn require_no_launch_intent(state: &ScopedDirectory) -> Result<(), HiveError> {
    if state.contains(c"starting")? {
        return Err(unverified("An interrupted launch requires inspection."));
    }
    Ok(())
}

fn schema_mismatch() -> HiveError {
    HiveError::new(
        ErrorCode::SchemaIncompatible,
        "The workspace descriptor and committed Dolt storage schema differ.",
    )
}

fn verify(
    server: &Server,
    state: &ScopedDirectory,
    run: &ScopedDirectory,
    noms: &ScopedDirectory,
    handle: &OwnedFd,
) -> Result<Value, HiveError> {
    verify_with(server, state, run, noms, handle, |snapshot, check| {
        check()?;
        Ok(snapshot.runtime_identity())
    })
}

fn verify_with<T>(
    server: &Server,
    state: &ScopedDirectory,
    run: &ScopedDirectory,
    noms: &ScopedDirectory,
    handle: &OwnedFd,
    read: impl FnOnce(&mut Snapshot, &dyn Fn() -> Result<(), HiveError>) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    let proc = proc_dir(server.pid);
    let root = Path::new(&server.workspace_root).join(DATABASE);
    let check = || -> Result<(), HiveError> {
        verify_pidfd(handle, server.pid)?;
        if exited(handle, Duration::ZERO)? || process_evidence(server)? != "pid_start_verified" {
            return Err(unverified(
                "The recorded Dolt process identity is unavailable.",
            ));
        }
        let cwd = fs::metadata(proc.join("cwd")).map_err(io_error)?;
        let exe = fs::metadata(proc.join("exe")).map_err(io_error)?;
        let binary_id = read_private(run, "binary-id")?;
        let cmdline = fs::read(proc.join("cmdline")).map_err(io_error)?;
        for dir in [state, run, noms] {
            require_current_directory(dir)?;
        }
        if (cwd.dev(), cwd.ino()) != run.file_identity()?
            || binary_id != format!("{}:{}", exe.dev(), exe.ino())
        {
            return Err(unverified(
                "Dolt executable or canonical working directory changed.",
            ));
        }
        verify_server_launch(&proc, &cmdline, &root, run, server.endpoint.port)?;
        if !owns_store(&proc, noms, server.pid)? {
            return Err(unverified(
                "Dolt does not hold the selected store's exclusive lock.",
            ));
        }
        if !owns_listener(&proc, server.endpoint.port)? {
            return Err(unverified("Dolt does not own the exact loopback listener."));
        }
        Ok(())
    };
    check()?;
    let password = read_private(run, "reader-password")?;
    if !is_uuid(&password) {
        return Err(unverified("The private launch credential is invalid."));
    }
    let target = DoltTarget {
        workspace_id: &server.workspace_id,
        database: DATABASE,
        port: server.endpoint.port,
    };
    let mut snapshot = Snapshot::open_runtime(target, &reader_name(&server.nonce), &password)?;
    check()?;
    read(&mut snapshot, &check)
}

fn boot() -> Result<String, HiveError> {
    read_uuid("/proc/sys/kernel/random/boot_id")
}

pub(crate) fn token() -> Result<String, HiveError> {
    read_uuid("/proc/sys/kernel/random/uuid")
}

fn read_uuid(path: &str) -> Result<String, HiveError> {
    let value = fs::read_to_string(path).map_err(io_error)?;
    let value = value.trim_end();
    if !is_uuid(value) {
        return Err(unavailable("Linux did not provide a canonical UUID."));
    }
    Ok(value.to_owned())
}

fn credential_name(role: &str, nonce: &str) -> String {
    let compact = nonce.replace('-', "");
    format!("{role}_{}", &compact[..24])
}

fn reader_name(nonce: &str) -> String {
    credential_name("reader", nonce)
}

fn dolt_command(executable: &Path, directory: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .current_dir(directory)
        .env_clear()
        .env("HOME", directory)
        .env("DOLT_ROOT_PATH", directory)
        .env("DOLT_DISABLE_VERSION_CHECKS", "true")
        .env("DOLT_DISABLE_EVENT_FLUSH", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: umask is async-signal-safe and touches only the child process.
    unsafe {
        command.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
    command
}

fn run_checked(command: &mut Command, input: Option<&[u8]>) -> Result<Vec<u8>, HiveError> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().map_err(io_error)?;
    let deadline = Instant::now() + WAIT;
    let result = (|| -> Result<Vec<u8>, HiveError> {
        if let Some(input) = input {
            child
                .stdin
                .take()
                .ok_or_else(|| unavailable("Dolt stdin is unavailable."))?
                .write_all(input)
                .map_err(io_error)?;
        }
        loop {
            if let Some(exit) = child.try_wait().map_err(io_error)? {
                if !exit.success() {
                    return Err(unavailable(
                        "Dolt rejected an offline runtime preparation step.",
                    ));
                }
                let mut output = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    stdout
                        .take(1024)
                        .read_to_end(&mut output)
                        .map_err(io_error)?;
                }
                return Ok(output);
            }
            if Instant::now() >= deadline {
                return Err(unavailable("Offline Dolt runtime preparation timed out."));
            }
            thread::sleep(RETRY);
        }
    })();
    if result.is_err() {
        // This child was spawned here and has not been handed to another caller.
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn unverified(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::AuthorityUnverified, message)
}

fn unavailable(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::RuntimeUnavailable, message)
}

fn io_error(error: io::Error) -> HiveError {
    HiveError::new(
        ErrorCode::IoError,
        format!("Workspace runtime I/O failed ({:?}).", error.kind()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_server_record_is_removed_even_when_run_cleanup_refuses() {
        let scratch = tempfile::tempdir().unwrap();
        let state = ScopedDirectory::open_absolute(scratch.path()).unwrap();
        let run = create_run(&state, "fixture").unwrap();
        write_new(&state, "server.json", b"synthetic exited server").unwrap();
        let retained = scratch.path().join("retained-run");
        fs::rename(&run.path, &retained).unwrap();
        let replacement = create_run(&state, "fixture").unwrap();

        let error = finish_owned_stop(&state, &run).unwrap_err();

        assert!(matches!(error.code, ErrorCode::AuthorityUnverified));
        assert!(!state.contains(c"server.json").unwrap());
        assert!(retained.is_dir());
        require_current_directory(&replacement).unwrap();
    }

    #[test]
    fn replaced_database_directory_refuses_launch_before_recording_intent() {
        let nonce = token().unwrap();
        let root = std::env::temp_dir().join(format!("hive-runtime-{nonce}"));
        let db_path = root.join("db");
        let state_path = root.join("state");
        fs::create_dir_all(&db_path).unwrap();
        fs::create_dir(&state_path).unwrap();
        let db = ScopedDirectory::open_absolute(&db_path).unwrap();
        let state = ScopedDirectory::open_absolute(&state_path).unwrap();
        let run = create_run(&state, &nonce).unwrap();

        fs::rename(&db_path, root.join("moved")).unwrap();
        fs::create_dir(&db_path).unwrap();
        let refused = record_launch_intent(&state, &run, &db, &nonce);
        let marker_exists = state.contains(c"starting").unwrap();

        fs::remove_dir(&db_path).unwrap();
        fs::rename(root.join("moved"), &db_path).unwrap();
        let accepted = record_launch_intent(&state, &run, &db, &nonce);
        let intent = state.read(OsStr::new("starting")).unwrap();
        fs::remove_dir_all(&root).unwrap();

        assert!(matches!(
            refused.unwrap_err().code,
            ErrorCode::AuthorityUnverified
        ));
        assert!(!marker_exists);
        accepted.unwrap();
        assert_eq!(intent.as_deref(), Some(nonce.as_bytes()));
    }
}
