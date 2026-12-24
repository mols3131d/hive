//! Report and export a selection, adding committed details only for a verified snapshot.

use std::path::Path;

use serde_json::{Value, json};

use super::portable::{Portable, Store};
use super::{Effective, FILE, WorkRoot};
use crate::cli::{CommonOptions, ConfigExportArgs, ConfigShowArgs, DoltTargetArgs, Format};
use crate::dolt::{DoltTarget, ProjectSelection, Snapshot, area_slug_path, read_project_selection};
use crate::error::HiveError;
use crate::local_path::{absolute_env, current_dir, json_path, resolve_path};
use crate::workspace::config::ScopeNeeds;
use crate::workspace::config::unix::{UserSource, output_source, read_user};
use crate::workspace::runtime::{
    RuntimeTarget, with_exclusive_owned_snapshot, with_owned_snapshot, with_owned_target,
};

impl Effective {
    fn portable(&self) -> Portable {
        Portable::new(
            self.workspace.workspace_id().to_owned(),
            self.area.clone().expect("complete work-root Area"),
            self.project.clone().expect("complete work-root Project"),
        )
    }

    pub(super) fn report(
        &self,
        root: &WorkRoot,
        options: &CommonOptions,
        user: Option<&UserSource>,
        format: Format,
        commit: Option<&str>,
    ) -> Result<Value, HiveError> {
        let format_source = output_source(options, user);
        let attached = root.attachment.is_some() || self.binding.is_some();
        let config_path = if attached {
            Store::required(absolute_env("HOME").as_deref())?
                .attachment_path(&root.directory.path)?
        } else {
            root.directory.path.join(FILE)
        };
        let workspace_root_source = if self.workspace_source == "cli" {
            "cli"
        } else if self.binding.is_some() {
            "scope-binding"
        } else {
            self.workspace_source
        };
        let mut report = json!({
            "scope": "work-root",
            "work_root": json_path(&root.directory.path)?,
            "work_root_config": json_path(&config_path)?,
            "workspace_root": json_path(&self.workspace.root.path)?,
            "workspace_id": self.workspace.workspace_id(),
            "policy_revision": self.workspace.policy_revision(),
            "descriptor": json_path(&self.workspace.root.path.join(crate::workspace::config::MARKER))?,
            "area_id": self.area,
            "project_id": self.project,
            "output_format": format.as_str(),
            "sources": {
                "work_root": root.source, "workspace": self.workspace_source,
                "work_root_config": if attached { "xdg-attachment" } else { "legacy-work-root" },
                "workspace_root": workspace_root_source,
                "workspace_id": "descriptor", "area": self.area_source, "project": self.project_source,
                "output_format": format_source
            },
            "verification": {
                "descriptor": "verified",
                "scope_membership": if commit.is_some() { "verified" } else { "unverified" },
            }
        });
        if let Some(commit) = commit {
            report["dolt_commit"] = json!(commit);
        }
        if let Some(binding) = &self.binding {
            report["workspace_alias"] = json!(binding.alias);
            report["project_alias"] = json!(
                self.project
                    .as_deref()
                    .and_then(|id| binding.project_alias(id))
            );
            report["sources"]["workspace_alias"] = json!("scope-binding");
            report["sources"]["project_alias"] = json!("scope-binding");
            report["verification"]["scope_binding"] = json!("descriptor-matched");
        }
        if let Some(user) = user.filter(|_| matches!(format_source, "global" | "user")) {
            report["user_config"] = json!(json_path(&user.path)?);
        }
        Ok(report)
    }
}

pub(super) fn output_preferences(
    options: &CommonOptions,
    home: Option<&Path>,
    format: &mut Format,
) -> Result<Option<UserSource>, HiveError> {
    if options.format.is_some() {
        return Ok(None);
    }
    let user = read_user(home)?;
    if let Some(selected) = user.as_ref().and_then(|user| user.format) {
        *format = selected;
    }
    Ok(user)
}

pub(super) fn add_project_selection(report: &mut Value, project: Option<ProjectSelection>) {
    if let Some(ProjectSelection { name, slug }) = project {
        report["project_name"] = Value::String(name);
        report["project_slug"] = slug.map_or(Value::Null, Value::String);
        report["sources"]["project_name"] = json!("dolt-commit");
        report["sources"]["project_slug"] = json!("dolt-commit");
    }
}

pub(in crate::workspace::config) fn show(
    options: &CommonOptions,
    args: &ConfigShowArgs,
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = (|| {
        let home = absolute_env("HOME");
        let user = output_preferences(options, home.as_deref(), &mut format)?;
        let root = WorkRoot::discover(options.work_root.as_deref(), home.as_deref())?;
        let effective = Effective::select(
            &root,
            options,
            args.area.as_deref(),
            ScopeNeeds {
                area: Some("--area"),
                project: Some("--project"),
            },
        )?;
        let verified_report = |snapshot: &mut Snapshot| -> Result<Value, HiveError> {
            let commit = effective.verify(snapshot)?;
            let mut report =
                effective.report(&root, options, user.as_ref(), format, Some(&commit))?;
            if let Some(project) = effective.project_ref() {
                add_project_selection(&mut report, read_project_selection(snapshot, project.id)?);
            }
            if effective.binding.is_some() {
                report["area_path"] = json!(area_slug_path(
                    snapshot,
                    effective.area_ref().expect("work-root Area").id
                )?);
                report["sources"]["area_path"] = json!("dolt-commit");
            }
            Ok(report)
        };
        if args.verify_runtime {
            let assertions = RuntimeTarget::registered(&args.dolt_target)?;
            return with_owned_target(&effective.workspace, assertions, |snapshot, endpoint| {
                let mut report = verified_report(snapshot)?;
                report["runtime_target"] = json!({
                    "workspace_id": endpoint.workspace_id,
                    "database": endpoint.database,
                    "port": endpoint.port.get(),
                });
                report["sources"]["runtime_target"] = json!("owned-runtime");
                Ok(report)
            });
        }
        if args.dolt_target.has_any() {
            let target = DoltTarget::parse(&args.dolt_target)?;
            return with_owned_snapshot(&effective.workspace, target, verified_report);
        }
        effective.report(&root, options, user.as_ref(), format, None)
    })();
    (format, result)
}

pub(in crate::workspace::config) fn export(
    options: &CommonOptions,
    args: &ConfigExportArgs,
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = (|| {
        let home = absolute_env("HOME");
        output_preferences(options, home.as_deref(), &mut format)?;
        let root = WorkRoot::discover(options.work_root.as_deref(), home.as_deref())?;
        let effective = Effective::select(
            &root,
            options,
            None,
            ScopeNeeds {
                area: Some("--area"),
                project: Some("--project"),
            },
        )?;
        let path = resolve_path(&args.destination, &current_dir()?, home.as_deref())?;
        let assertions = DoltTargetArgs::default();
        let target = RuntimeTarget::registered(&assertions)?;
        with_exclusive_owned_snapshot(
            &effective.workspace,
            target,
            |snapshot| effective.verify(snapshot),
            |commit| {
                let scope = effective.portable();
                let report = json!({
                    "destination": json_path(&path)?,
                    "dolt_commit": commit,
                    "selection": scope,
                });
                scope.export(&path)?;
                Ok(report)
            },
        )
    })();
    (format, result)
}

pub(crate) fn record_output_preferences(
    options: &CommonOptions,
    format: &mut Format,
) -> Result<(), HiveError> {
    output_preferences(options, absolute_env("HOME").as_deref(), format).map(|_| ())
}
