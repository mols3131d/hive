//! Retire one unambiguous launch without opening a process handle or resolving writes.

use super::*;
use crate::workspace::init::require_entries;

pub(super) fn recover(
    state: &ScopedDirectory,
    workspace: &Candidate,
    check_selection: &dyn Fn() -> Result<(), HiveError>,
) -> Result<Value, HiveError> {
    diagnostics::stage(Stage::Recovery);
    require_no_request(state)?;
    require_no_launch_intent(state)?;
    let record = state
        .open_regular(OsStr::new("server.json"))?
        .ok_or_else(|| {
            unverified("No server is recorded. Check workspace status before starting.")
        })?;
    require_private_file(&record)?;
    let server: Server = read_json(Some(state), "server.json")?
        .ok_or_else(|| unverified("The server record disappeared."))?;
    check_server(
        &server,
        workspace.workspace_id(),
        json_path(&workspace.root.path)?,
    )?;
    if server.boot_id == boot()? {
        return Err(unverified(
            "The launch is from this boot. Check workspace status and use workspace stop only for a verified server.",
        ));
    }
    if server.endpoint.database != DATABASE || server.endpoint.port.get() < 1024 {
        return Err(unverified(
            "The recorded endpoint is outside the supported workspace layout.",
        ));
    }

    let store = recovery::Store::open(&workspace.root)?;
    let lock = files::lock_store(&store.noms)?;
    // Keep both the store and the recorded endpoint reserved through cleanup.
    let _listener = TcpListener::bind(("127.0.0.1", server.endpoint.port.get())).map_err(|_| {
        unavailable("The recorded loopback port is unavailable. Check for a running server.")
    })?;
    let name = format!("run-{}", server.nonce);
    let run = child_dir(state, &name)?;
    launch::verify_recorded_launch(&store.db.path, &run, server.endpoint.port)?;
    check_native_record(&store.dolt, &server)?;

    // Recheck the registration and evidence after walking the private launch.
    check_selection()?;
    require_no_request(state)?;
    require_private_file(&regular(state, "active-root.json")?)?;
    require_entries(
        state.directory_file(),
        &["lock", "active-root.json", "server.json", &name],
    )
    .map_err(|_| unverified("Unexpected workspace runtime state requires inspection."))?;
    // A reused PID is never a target for a signal, even with a matching name.
    if proc_dir(server.pid).try_exists().map_err(io_error)? {
        return Err(unverified(
            "The recorded PID is in use. Preserve the launch files and inspect the current process.",
        ));
    }
    for dir in [&store.db, &store.dolt, &store.noms, &run] {
        require_current_directory(dir)?;
    }
    if !same_file(&lock, &regular(&store.noms, "LOCK")?)?
        || !same_file(&record, &regular(state, "server.json")?)?
        || read_json::<Server>(Some(state), "server.json")?.as_ref() != Some(&server)
    {
        return Err(unverified(
            "The store lock or server record changed during recovery.",
        ));
    }
    finish_owned_stop(state, &run)?;
    Ok(json!({
        "state": "stopped",
        "workspace_id": server.workspace_id,
        "workspace_root": server.workspace_root,
        "outcome": "previous_boot",
        "pending_request": "unrecorded",
    }))
}

fn require_no_request(state: &ScopedDirectory) -> Result<(), HiveError> {
    if state.contains(c"pending-request.json")? {
        diagnostics::pending_observed();
        return Err(HiveError::new(
            ErrorCode::CommitUncertain,
            "Preserve the pending request. Only a verified stop permits workspace recover --dolt-bin.",
        ));
    }
    if state.contains(c"stopped-request.json")? {
        return Err(unverified(
            "A retained stop proof requires inspection. Preserve the runtime files.",
        ));
    }
    Ok(())
}

fn check_native_record(dolt: &ScopedDirectory, server: &Server) -> Result<(), HiveError> {
    // Dolt 2.7.6 leaves this file after abrupt exit and refreshes it on start.
    // Never modify it or include its private token in a diagnostic.
    if dolt.contains(c"sql-server.info")? {
        let info = read_private(dolt, "sql-server.info")?;
        let prefix = format!("{}:{}:", server.pid, server.endpoint.port);
        if !info.strip_prefix(&prefix).is_some_and(is_uuid) {
            return Err(unverified(
                "The Dolt server metadata conflicts with the recorded launch. Inspect the store before retrying.",
            ));
        }
    }
    Ok(())
}
