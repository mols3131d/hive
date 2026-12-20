use serde_json::Value;

use crate::cli::{CommonOptions, DoltTargetArgs, Format};
use crate::error::HiveError;

pub(crate) fn observe(
    options: &CommonOptions,
    target: &DoltTargetArgs,
) -> (Format, Result<Value, HiveError>) {
    #[cfg(unix)]
    {
        let mut format = options.format.unwrap_or_default();
        let result = unix::observe(options, target, &mut format, false);
        (format, result)
    }
    #[cfg(not(unix))]
    {
        let _ = target;
        (
            options.format.unwrap_or_default(),
            Err(HiveError::new(
                crate::error::ErrorCode::NotImplemented,
                "Workspace status is unavailable on this platform.",
            )),
        )
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn diagnose(
    options: &CommonOptions,
    target: &DoltTargetArgs,
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = unix::observe(options, target, &mut format, true);
    (format, result)
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsStr;
    use std::os::unix::fs::MetadataExt;

    use serde_json::{Value, json};

    use crate::cli::{CommonOptions, DoltTargetArgs, Format};
    use crate::config_file::ScopedDirectory;
    use crate::diagnostics::{self, Stage};
    use crate::dolt::{DoltTarget, committed_identity, inspect_workspace_db};
    use crate::error::{ErrorCode, HiveError};
    use crate::local_path::json_path;
    use crate::workspace_config::select_workspace;
    use crate::workspace_state::{
        Server, check_server, find_state, process_evidence, read_json, read_state,
    };

    pub(super) fn observe(
        options: &CommonOptions,
        target: &DoltTargetArgs,
        format: &mut Format,
        doctor: bool,
    ) -> Result<Value, HiveError> {
        let target = target
            .has_any()
            .then(|| DoltTarget::parse(target))
            .transpose()?;
        let selection = select_workspace(options, format)?;
        diagnostics::stage(Stage::Runtime);
        let workspace = &selection.candidate;
        let workspace_id = workspace.workspace_id();
        let root = json_path(&workspace.root.path)?;
        // An absent DB is valid for descriptor-only inspection. An existing
        // DB entry must be a directory reached through the open workspace.
        workspace.root.open_child_directory(OsStr::new("db"))?;
        let state = find_state(workspace_id, &workspace.root.path)?;
        let state = state.as_ref();
        #[cfg(target_os = "linux")]
        let registered = crate::workspace_runtime::transfer::has_active(state, workspace)?;
        #[cfg(not(target_os = "linux"))]
        let registered = {
            use crate::workspace_state::{Registration, check_identity};
            let registration: Option<Registration> = read_json(state, "active-root.json")?;
            if let Some(registration) = &registration {
                check_identity(
                    registration.version,
                    &registration.workspace_id,
                    &registration.workspace_root,
                    workspace_id,
                    root,
                )?;
            }
            registration.is_some()
        };

        let server: Option<Server> = read_json(state, "server.json")?;
        let process = if let Some(server) = &server {
            check_server(server, workspace_id, root)?;
            if !registered {
                return Err(unverified(
                    "The recorded server requires an active-root registration.",
                ));
            }
            process_evidence(server)?
        } else {
            "unrecorded"
        };

        let pending = read_state(state, "pending-request.json")?.is_some();
        if pending {
            diagnostics::pending_observed();
        }
        let migration = state
            .map(|state| state.contains(c"project-slug-migration.json"))
            .transpose()?
            .unwrap_or(false);
        let mut committed = None;
        let mut working_set = None;
        if let Some(target) = target {
            if target.workspace_id != workspace_id {
                return Err(unverified(
                    "The expected workspace ID does not match the descriptor.",
                ));
            }
            if let Some(server) = &server
                && (server.endpoint.database != target.database
                    || server.endpoint.port != target.port)
            {
                return Err(unverified(
                    "The explicit database target differs from the recorded endpoint.",
                ));
            }
            if doctor {
                let (identity, evidence) = inspect_workspace_db(target)?;
                committed = Some(identity);
                working_set = Some(evidence);
            } else {
                committed = Some(committed_identity(target)?);
            }
        }
        if let Some(identity) = &committed
            && identity["storage_schema_version"] != workspace.storage_schema_version()
        {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                "The workspace descriptor and committed Dolt storage schema differ.",
            ));
        }
        // Recheck process identity after the optional connection. The SQL result
        // establishes committed identity at the endpoint, independently of this PID.
        let process = if committed.is_some()
            && let Some(server) = &server
        {
            process_evidence(server)?
        } else {
            process
        };

        let mut report = json!({
            "workspace_root": root,
            "workspace_id": workspace_id,
            "workspace_source": selection.workspace_source,
            "policy_revision": workspace.policy_revision(),
            "storage_schema_version": workspace.storage_schema_version(),
            "active_root": if registered { "matched" } else { "unregistered" },
            "state": if migration { "schema_migration_required" } else if pending { "recovery_required" } else { "unknown" },
            "pending_request": if pending { "recorded" } else { "unrecorded" },
            "runtime": {
                "process": process,
                "endpoint": match (&server, &committed) {
                    (Some(_), Some(_)) => "committed_identity_verified",
                    (Some(_), None) => "recorded",
                    (None, _) => "unrecorded",
                },
                "endpoint_ownership": "unverified",
            },
            "committed_identity": committed,
        });
        if doctor {
            report["sources"] = json!({
                "workspace": selection.workspace_source,
                "output_format": selection.output_source,
            });
            report["descriptor"] = json!(json_path(
                &workspace.root.path.join(crate::workspace_config::MARKER)
            )?);
            if let Some(path) = selection.user_config() {
                report["user_config"] = json!(json_path(path)?);
            }
            report["state_directory"] = state_permissions(state);
            report["working_set"] = working_set
                .unwrap_or_else(|| json!({"unavailable": "authenticated_endpoint_not_supplied"}));
        }
        Ok(report)
    }

    fn state_permissions(state: Option<&ScopedDirectory>) -> Value {
        let Some(state) = state else {
            return json!({"unavailable": "state_directory_missing"});
        };
        let Ok(metadata) = state.directory_file().metadata() else {
            return json!({"unavailable": "state_metadata_unavailable"});
        };
        let mode = metadata.mode() & 0o7777;
        // SAFETY: geteuid takes no arguments.
        let owned = metadata.uid() == unsafe { libc::geteuid() };
        json!({
            "owned_by_caller": owned,
            "mode": format!("{mode:04o}"),
            "private": owned && mode == 0o700,
        })
    }

    fn unverified(message: &'static str) -> HiveError {
        HiveError::new(ErrorCode::AuthorityUnverified, message)
    }
}
