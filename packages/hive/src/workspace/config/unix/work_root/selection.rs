//! Resolve the workspace and only the Area and Project selectors each caller needs.

use std::path::Path;

use super::portable::Store;
use super::{
    Effective, WorkRoot, check_separation, diagnostic_path, validate_scope_ids, work_root_error,
    workspace_inspection,
};
use crate::cli::CommonOptions;
use crate::config_file::ScopedDirectory;
use crate::dolt::{ScopeRef, Snapshot, is_uuid_v7, verify_scope_at};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{absolute_env, namespace};
use crate::workspace::config::unix::invalid;
use crate::workspace::config::{ScopeNeeds, read_explicit};

impl Effective {
    pub(super) fn select(
        root: &WorkRoot,
        options: &CommonOptions,
        area: Option<&str>,
        needs: ScopeNeeds,
    ) -> Result<Self, HiveError> {
        let (saved_path, saved_id, saved_area, saved_project, binding) =
            if let Some(scope) = &root.attachment {
                let binding = Store::required(absolute_env("HOME").as_deref())?
                    .binding(&scope.workspace_id, true)
                    .map_err(|error| work_root_error(error, &root.directory.path, root.source))?;
                (
                    binding.root.clone(),
                    scope.workspace_id.clone(),
                    scope.area_id.clone(),
                    scope.project_id.clone(),
                    Some(binding),
                )
            } else {
                let saved = root
                    .saved()
                    .map_err(|error| work_root_error(error, &root.directory.path, root.source))?;
                (
                    saved.workspace,
                    saved.workspace_id,
                    saved.area_id,
                    saved.project_id,
                    None,
                )
            };
        let workspace_source = if options.workspace.is_some() {
            "cli"
        } else {
            "work-root"
        };
        let workspace_path = options
            .workspace
            .as_deref()
            .unwrap_or_else(|| Path::new(&saved_path));
        let selection_error = |mut error: HiveError| {
            error.add_hint(&workspace_inspection(workspace_path));
            work_root_error(
                error.with_input("workspace", workspace_source),
                &root.directory.path,
                root.source,
            )
        };
        let workspace = read_explicit(workspace_path).map_err(selection_error)?;
        check_separation(root, &workspace).map_err(selection_error)?;
        let same_workspace = workspace.root.path == Path::new(&saved_path);
        if same_workspace && workspace.workspace_id() != saved_id {
            return Err(selection_error(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "The saved workspace ID differs from the selected descriptor.",
            )));
        }
        if same_workspace && let Some(binding) = &binding {
            binding.verify(&workspace).map_err(selection_error)?;
        }
        if options.workspace.is_none() && !same_workspace {
            return Err(selection_error(invalid(
                "The saved Hive workspace path is not canonical.",
            )));
        }
        let scope = |selector: Option<&str>, explicit: Option<&str>, stored: String, kind| {
            let Some(selector) = selector else {
                return Ok((None, "unused"));
            };
            if let Some(value) = explicit {
                Ok((Some(value.to_owned()), "cli"))
            } else if same_workspace {
                Ok((Some(stored), "work-root"))
            } else {
                let mut error = HiveError::new(
                    ErrorCode::InvalidArgument,
                    format!("Supply {selector} for the explicitly selected workspace. Saved scope belongs to another workspace."),
                ).with_input(kind, "cli");
                error.add_hint(&workspace_inspection(&workspace.root.path));
                Err(work_root_error(error, &root.directory.path, root.source))
            }
        };
        let project = options.project.as_ref().map(|id| id.as_str());
        let (area, area_source) = scope(needs.area, area, saved_area, "area")?;
        let (project, project_source) = scope(needs.project, project, saved_project, "project")?;
        let selected = Self {
            workspace,
            workspace_source,
            work_root: Some(root.directory.path.clone()),
            saved_workspace: same_workspace,
            area,
            area_source,
            project,
            project_source,
            binding: binding.filter(|_| same_workspace),
        };
        validate_scope_ids(
            selected.area.as_deref(),
            selected.project.as_deref(),
            ErrorCode::InvalidArgument,
            "cli",
        )
        .map_err(|mut error| {
            selected.add_inspection(
                &mut error,
                selected
                    .area_ref()
                    .filter(|scope| scope.source == "cli")
                    .map(|scope| scope.id),
                selected
                    .project_ref()
                    .filter(|scope| scope.source == "cli")
                    .map(|scope| scope.id),
            );
            error
        })?;
        Ok(selected)
    }

    pub(crate) fn area_ref(&self) -> Option<ScopeRef<'_>> {
        self.area.as_deref().map(|id| ScopeRef {
            id,
            source: self.area_source,
        })
    }

    pub(crate) fn project_ref(&self) -> Option<ScopeRef<'_>> {
        self.project.as_deref().map(|id| ScopeRef {
            id,
            source: self.project_source,
        })
    }

    pub(crate) fn add_inspection(
        &self,
        error: &mut HiveError,
        cli_area: Option<&str>,
        cli_project: Option<&str>,
    ) {
        let area = cli_area.filter(|id| is_uuid_v7(id));
        let project = cli_project.filter(|id| is_uuid_v7(id));
        let mut overrides = String::new();
        if let Some(area) = area {
            overrides.push_str(&format!(" --area {area}"));
        }
        if let Some(project) = project {
            overrides.push_str(&format!(" --project {project}"));
        }
        let workspace = diagnostic_path(&self.workspace.root.path);
        error.add_hint(&format!(
            "The selected workspace is {workspace} (source {}).",
            self.workspace_source,
        ));
        if let Some(root) = &self.work_root
            && (self.saved_workspace || (area.is_some() && project.is_some()))
        {
            let root = diagnostic_path(root);
            let workspace_override = if self.workspace_source == "cli" {
                format!(" --workspace {workspace}")
            } else {
                String::new()
            };
            error.add_hint(&format!("Inspect the selected inputs with {} config show --scope work-root --work-root {root}{workspace_override}{overrides} --json. Add --verify-runtime to check the registered endpoint.", namespace()));
        } else {
            if let Some(root) = &self.work_root {
                error.add_hint(&format!(
                    "The selected work root is {}.",
                    diagnostic_path(root)
                ));
            }
            error.add_hint(&workspace_inspection(&self.workspace.root.path));
            if !overrides.is_empty() {
                error.add_hint(&format!("The command selected{}.", overrides));
            }
        }
    }

    pub(super) fn verify(&self, snapshot: &mut Snapshot) -> Result<String, HiveError> {
        verify_scope_at(snapshot, None, self.area_ref(), self.project_ref())
            .map(|verified| verified.commit)
    }
}

/// Inspect only the saved work scope, retaining the exact directory handle
/// for a later identity check. Missing setup and invalid setup are distinct.
pub(crate) fn saved_work_scope(path: &Path) -> Result<(ScopedDirectory, Effective), HiveError> {
    let home = absolute_env("HOME");
    let root = WorkRoot::discover(Some(path), home.as_deref())?;
    if path != root.directory.path {
        return Err(invalid("Supply the canonical absolute work root."));
    }
    if root.settings.is_none()
        && (root.attachment.is_none() || !Store::required(home.as_deref())?.has_bindings()?)
    {
        return Err(HiveError::new(
            ErrorCode::Blocked,
            "The saved work scope is incomplete.",
        ));
    }
    let selected = Effective::select(
        &root,
        &CommonOptions {
            workspace: None,
            work_root: Some(path.to_owned()),
            project: None,
            format: None,
        },
        None,
        ScopeNeeds {
            area: Some("--area"),
            project: Some("--project"),
        },
    )?;
    Ok((root.directory, selected))
}

pub(crate) fn resolve_records(
    options: &CommonOptions,
    area: Option<&str>,
    needs: ScopeNeeds,
) -> Result<Effective, HiveError> {
    let home = absolute_env("HOME");
    let selected_area = area.filter(|_| needs.area.is_some());
    let selected_project = options
        .project
        .as_ref()
        .map(|id| id.as_str())
        .filter(|_| needs.project.is_some());
    if let Some(workspace) = options.workspace.as_deref()
        && options.work_root.is_none()
        && (needs.area.is_none() || selected_area.is_some())
        && (needs.project.is_none() || selected_project.is_some())
    {
        return resolve_explicit_records(workspace, selected_area, selected_project);
    }
    let root = WorkRoot::discover(options.work_root.as_deref(), home.as_deref())?;
    Effective::select(&root, options, area, needs)
}

pub(crate) fn resolve_explicit_records(
    workspace: &Path,
    selected_area: Option<&str>,
    selected_project: Option<&str>,
) -> Result<Effective, HiveError> {
    validate_scope_ids(
        selected_area,
        selected_project,
        ErrorCode::InvalidArgument,
        "cli",
    )?;
    let workspace = read_explicit(workspace).map_err(|mut error| {
        error.add_hint(&workspace_inspection(workspace));
        error.with_input("workspace", "cli")
    })?;
    Ok(Effective {
        workspace,
        workspace_source: "cli",
        work_root: None,
        saved_workspace: false,
        area: selected_area.map(str::to_owned),
        area_source: "cli",
        project: selected_project.map(str::to_owned),
        project_source: "cli",
        binding: None,
    })
}

/// Drafts always require a connected work root, including when every selector
/// is explicit. Keep the discovered directory open across the operation.
pub(crate) fn resolve_drafts(
    options: &CommonOptions,
    area: Option<&str>,
) -> Result<(ScopedDirectory, Effective), HiveError> {
    let root = WorkRoot::discover(
        options.work_root.as_deref(),
        absolute_env("HOME").as_deref(),
    )?;
    let selected = Effective::select(
        &root,
        options,
        area,
        ScopeNeeds {
            area: Some("--area"),
            project: Some("--project"),
        },
    )?;
    Ok((root.directory, selected))
}
