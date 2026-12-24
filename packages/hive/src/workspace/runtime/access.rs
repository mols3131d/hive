//! Authenticate the selected runtime and keep its lifecycle lock through each operation.

use std::fs::File;
use std::num::NonZeroU16;
use std::path::Path;

use super::files::{
    child_dir, lock_file, read_private, regular, require_local_filesystem, require_private_dir,
    same_file,
};
use super::{
    DATABASE, credential_name, migration, process::pidfd, schema_mismatch, transfer, unverified,
    verify_with,
};
use crate::cli::DoltTargetArgs;
use crate::config_file::ScopedDirectory;
use crate::diagnostics::{self, Stage};
use crate::dolt::{DoltTarget, Snapshot, is_database_name, is_uuid, parse_port};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::json_path;
use crate::workspace::config::{Candidate, read_explicit};
use crate::workspace::state::{Server, check_server, find_state, read_json};

/// Optional endpoint assertions for an already selected data workspace.
#[derive(Clone, Copy, Default)]
pub(crate) struct RuntimeTarget<'a> {
    id: Option<&'a str>,
    database: Option<&'a str>,
    port: Option<NonZeroU16>,
}

impl<'a> RuntimeTarget<'a> {
    pub(crate) fn for_workspace(id: &'a str) -> Self {
        Self {
            id: Some(id),
            ..Self::default()
        }
    }

    pub(crate) fn registered(args: &'a DoltTargetArgs) -> Result<Self, HiveError> {
        let id = args.workspace_id.as_deref();
        let database = args.database.as_deref();
        let port = args.port.as_deref().map(parse_port).transpose()?;
        if id.is_some_and(|id| !is_uuid(id)) {
            return Err(HiveError::new(
                ErrorCode::InvalidArgument,
                "The expected workspace ID must be a lowercase UUID.",
            ));
        }
        if database.is_some_and(|database| !is_database_name(database)) {
            return Err(HiveError::new(
                ErrorCode::InvalidArgument,
                "Supply a Dolt database name using letters, digits, underscores, or hyphens.",
            ));
        }
        Ok(Self { id, database, port })
    }
}

impl<'a> From<DoltTarget<'a>> for RuntimeTarget<'a> {
    fn from(target: DoltTarget<'a>) -> Self {
        Self {
            id: Some(target.workspace_id),
            database: Some(target.database),
            port: Some(target.port),
        }
    }
}

/// Lock strength and pending-request visibility travel together for each operation.
#[derive(Clone, Copy)]
enum Access {
    Read,
    InspectOperation,
    Publish,
    Write,
}

impl Access {
    fn lock_mode(self) -> libc::c_int {
        match self {
            Self::Read | Self::InspectOperation => libc::LOCK_SH,
            Self::Publish | Self::Write => libc::LOCK_EX,
        }
    }

    fn allows_pending(self) -> bool {
        matches!(self, Self::InspectOperation | Self::Write)
    }
}

/// The launch record only locates a candidate for a fully specified read.
/// Recheck registration, store, process and endpoint under the lifecycle lock.
pub(crate) fn with_explicit_reader<T>(
    target: DoltTarget<'_>,
    read: impl FnOnce(&mut Snapshot) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    let state = crate::workspace::state::lookup_state(target.workspace_id, None)?;
    let server: Server = read_json(state.as_ref(), "server.json")?
        .ok_or_else(|| unverified("No owned server is recorded."))?;
    let workspace = read_explicit(Path::new(&server.workspace_root))?;
    with_owned_snapshot(&workspace, target, read)
}

/// Hold the existing lifecycle lock and process handle around one authenticated read.
pub(crate) fn with_owned_snapshot<'a, T>(
    workspace: &Candidate,
    target: impl Into<RuntimeTarget<'a>>,
    read: impl FnOnce(&mut Snapshot) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    with_owned_snapshot_inner(
        workspace,
        target.into(),
        Access::Read,
        |snapshot, _, _| read(snapshot),
        Ok,
    )
}

pub(crate) fn with_owned_target<T>(
    workspace: &Candidate,
    target: RuntimeTarget<'_>,
    read: impl FnOnce(&mut Snapshot, DoltTarget<'_>) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    with_owned_target_then(workspace, target, read, Ok)
}

/// Finish a read or publish its prepared result after rechecking the launch.
pub(crate) fn with_owned_target_then<T, U>(
    workspace: &Candidate,
    target: RuntimeTarget<'_>,
    read: impl FnOnce(&mut Snapshot, DoltTarget<'_>) -> Result<T, HiveError>,
    finish: impl FnOnce(T) -> Result<U, HiveError>,
) -> Result<U, HiveError> {
    with_owned_snapshot_inner(
        workspace,
        target,
        Access::Read,
        |snapshot, server, _| {
            read(
                snapshot,
                DoltTarget {
                    workspace_id: &server.workspace_id,
                    database: &server.endpoint.database,
                    port: server.endpoint.port,
                },
            )
        },
        finish,
    )
}

/// Inspection reads committed history even while a pending marker is retained.
pub(crate) fn with_operation_snapshot<'a, T>(
    workspace: &Candidate,
    target: impl Into<RuntimeTarget<'a>>,
    read: impl FnOnce(&mut Snapshot, bool) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    with_owned_snapshot_inner(
        workspace,
        target.into(),
        Access::InspectOperation,
        |snapshot, _, pending| read(snapshot, pending),
        Ok,
    )
}

/// Validate at a committed snapshot, then publish while still holding the
/// lifecycle lock. All runtime and selection checks precede publication.
pub(crate) fn with_exclusive_owned_snapshot<'a, T, U>(
    workspace: &Candidate,
    target: impl Into<RuntimeTarget<'a>>,
    read: impl FnOnce(&mut Snapshot) -> Result<T, HiveError>,
    publish: impl FnOnce(T) -> Result<U, HiveError>,
) -> Result<U, HiveError> {
    with_owned_snapshot_inner(
        workspace,
        target.into(),
        Access::Publish,
        |snapshot, _, _| read(snapshot),
        publish,
    )
}

fn with_owned_snapshot_inner<T, U>(
    workspace: &Candidate,
    target: RuntimeTarget<'_>,
    access: Access,
    read: impl FnOnce(&mut Snapshot, &Server, bool) -> Result<T, HiveError>,
    finish: impl FnOnce(T) -> Result<U, HiveError>,
) -> Result<U, HiveError> {
    with_selected_runtime(workspace, target, access, |runtime, snapshot, pending| {
        let result = read(snapshot, runtime.server, pending);
        runtime.check()?;
        if pending != runtime.has_pending()? {
            return Err(unverified(
                "The pending request state changed during inspection.",
            ));
        }
        finish(result?)
    })
}

pub(crate) fn with_writer_runtime<'a, T>(
    workspace: &Candidate,
    target: impl Into<RuntimeTarget<'a>>,
    write: impl FnOnce(&WriterRuntime<'_>, &mut Snapshot) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    with_selected_runtime(
        workspace,
        target.into(),
        Access::Write,
        |runtime, snapshot, _| write(runtime, snapshot),
    )
}

fn check_selection(
    workspace: &Candidate,
    state: &ScopedDirectory,
    lock: &File,
    access: Access,
) -> Result<bool, HiveError> {
    let id = workspace.workspace_id();
    crate::local_path::check_layout()?;
    migration::require_idle(state)?;
    let selected = read_explicit(&workspace.root.path)?;
    if !same_file(&regular(state, "lock")?, lock)?
        || workspace.root.file_identity()? != selected.root.file_identity()?
        || id != selected.workspace_id()
        || workspace.policy_revision() != selected.policy_revision()
        || workspace.storage_schema_version() != selected.storage_schema_version()
        || find_state(id, &workspace.root.path)?
            .ok_or_else(|| unverified("The workspace state directory disappeared."))?
            .file_identity()?
            != state.file_identity()?
    {
        return Err(unverified("The selected workspace or its state changed."));
    }
    transfer::require_active(state, workspace)?;
    let pending = state.contains(c"pending-request.json")?;
    if state.contains(c"starting")? || (!access.allows_pending() && pending) {
        return Err(unverified(
            "The workspace has an unresolved runtime or write intent.",
        ));
    }
    Ok(pending)
}

fn with_selected_runtime<T>(
    workspace: &Candidate,
    target: RuntimeTarget<'_>,
    access: Access,
    operation: impl FnOnce(&WriterRuntime<'_>, &mut Snapshot, bool) -> Result<T, HiveError>,
) -> Result<T, HiveError> {
    diagnostics::stage(Stage::Runtime);
    let id = workspace.workspace_id();
    let root = json_path(&workspace.root.path)?;
    let state = find_state(id, &workspace.root.path)?
        .ok_or_else(|| unverified("No active-root registration exists for this workspace."))?;
    require_private_dir(&state)?;
    require_local_filesystem(&state)?;
    if !state.contains(c"lock")? {
        return Err(unverified(
            "The existing workspace lifecycle lock is unavailable.",
        ));
    }
    let lock = lock_file(regular(&state, "lock")?, access.lock_mode())?;
    let pending = check_selection(workspace, &state, &lock, access)?;
    if pending {
        diagnostics::pending_observed();
    }
    let server: Server = read_json(Some(&state), "server.json")?
        .ok_or_else(|| unverified("No owned server is recorded."))?;
    check_server(&server, id, root)?;
    if target.id.is_some_and(|expected| expected != id)
        || server.endpoint.database != DATABASE
        || target
            .database
            .is_some_and(|expected| expected != server.endpoint.database)
        || target
            .port
            .is_some_and(|expected| expected != server.endpoint.port)
    {
        return Err(unverified(
            "The explicit target differs from the owned Dolt endpoint.",
        ));
    }
    let db = child_dir(&workspace.root, DATABASE)?;
    let noms = child_dir(&child_dir(&db, ".dolt")?, "noms")?;
    require_local_filesystem(&noms)?;
    drop(regular(&noms, "manifest")?);
    let run = child_dir(&state, &format!("run-{}", server.nonce))?;
    require_private_dir(&run)?;
    let handle = pidfd(server.pid)?;
    verify_with(
        &server,
        &state,
        &run,
        &noms,
        &handle,
        |snapshot, check_process| {
            let check = || {
                check_selection(workspace, &state, &lock, access)?;
                if read_json::<Server>(Some(&state), "server.json")?.as_ref() != Some(&server) {
                    return Err(unverified("The selected Dolt launch changed."));
                }
                check_process()
            };
            if snapshot.storage_schema_version != workspace.storage_schema_version() {
                return Err(schema_mismatch());
            }
            let runtime = WriterRuntime {
                state: &state,
                run: &run,
                server: &server,
                storage_schema_version: workspace.storage_schema_version(),
                check: &check,
            };
            runtime.check()?;
            operation(&runtime, snapshot, pending)
        },
    )
}

pub(crate) struct WriterRuntime<'a> {
    pub(super) state: &'a ScopedDirectory,
    run: &'a ScopedDirectory,
    server: &'a Server,
    storage_schema_version: u32,
    check: &'a dyn Fn() -> Result<(), HiveError>,
}

impl WriterRuntime<'_> {
    pub(crate) fn check(&self) -> Result<(), HiveError> {
        (self.check)()
    }

    pub(crate) fn launch_nonce(&self) -> &str {
        &self.server.nonce
    }

    pub(crate) fn writer_grantee(&self) -> String {
        format!(
            "'{}'@'127.0.0.1'",
            credential_name("writer", &self.server.nonce)
        )
    }

    pub(crate) fn has_pending(&self) -> Result<bool, HiveError> {
        self.state.contains(c"pending-request.json")
    }

    pub(crate) fn open(&self, writer: bool) -> Result<Snapshot, HiveError> {
        self.check()?;
        let role = if writer { "writer" } else { "reader" };
        let password = read_private(self.run, &format!("{role}-password"))?;
        if !is_uuid(&password) {
            return Err(unverified("The private launch credential is invalid."));
        }
        let target = DoltTarget {
            workspace_id: &self.server.workspace_id,
            database: DATABASE,
            port: self.server.endpoint.port,
        };
        let snapshot = Snapshot::open_runtime(
            target,
            &credential_name(role, &self.server.nonce),
            &password,
        )?;
        self.check()?;
        if snapshot.storage_schema_version != self.storage_schema_version {
            return Err(schema_mismatch());
        }
        Ok(snapshot)
    }
}
