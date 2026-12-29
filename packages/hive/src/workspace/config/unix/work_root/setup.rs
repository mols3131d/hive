//! Resolve setup input and publish only after checking the launch and locking the work root.

use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::output::{add_project_selection, output_preferences};
use super::portable::{Binding, Portable, Store};
use super::storage::reopen_work_root;
use super::{Effective, WorkRoot, check_separation, workspace_inspection};
use crate::cli::{CommonOptions, ConfigSetupArgs, Format};
use crate::config_file::ScopedDirectory;
use crate::dolt::{
    PROJECT_SLUG_SCHEMA_VERSION, ScopeRef, Snapshot, area_slug_path, is_uuid_v7,
    read_project_selection, resolve_area_path, resolve_project_slug, valid_project_slug,
    verify_scope_at,
};
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{absolute_env, current_dir, namespace, resolve_path};
use crate::workspace::config::unix::UserSource;
use crate::workspace::runtime::{RuntimeTarget, with_exclusive_owned_snapshot};

pub(in crate::workspace::config) fn setup(
    options: &CommonOptions,
    args: &ConfigSetupArgs,
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = (|| {
        let home = absolute_env("HOME");
        let user = output_preferences(options, home.as_deref(), &mut format)?;
        if options.workspace.is_some()
            || (args.workspace_slug.is_none() && args.from_file.is_none())
        {
            return Err(HiveError::new(
                ErrorCode::InvalidArgument,
                "New work roots use XDG settings. Replace path-based setup with --workspace-slug ALIAS --area AREA --project PROJECT or --from-file PATH. Existing selections remain readable.",
            ));
        }
        let root = WorkRoot::discover(options.work_root.as_deref(), home.as_deref())?;
        let context = SetupContext {
            root: &root,
            options,
            user: user.as_ref(),
            format,
            home: home.as_deref(),
        };
        setup_portable(&context, args)
    })();
    (format, result)
}

struct SetupContext<'a> {
    root: &'a WorkRoot,
    options: &'a CommonOptions,
    user: Option<&'a UserSource>,
    format: Format,
    home: Option<&'a Path>,
}

fn resolve_setup_project(
    snapshot: &mut Snapshot,
    binding: &Binding,
    selector: &str,
) -> Result<String, HiveError> {
    if is_uuid_v7(selector) {
        return Ok(selector.to_owned());
    }
    if !valid_project_slug(selector) {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Supply a lowercase kebab-case Project slug or its exact UUIDv7.",
        ));
    }
    let shared = resolve_project_slug(snapshot, selector)?;
    let local = binding.legacy_project_id(selector);
    if let (Some(shared), Some(local)) = (shared.as_deref(), local)
        && shared != local
    {
        return Err(HiveError::new(
            ErrorCode::AmbiguousScope,
            "The committed Project slug and legacy local alias refer to different Projects. Use the exact UUID or remove the conflicting local alias.",
        ));
    }
    shared.or_else(|| local.map(str::to_owned)).ok_or_else(|| {
        let message = if snapshot.storage_schema_version >= PROJECT_SLUG_SCHEMA_VERSION {
            format!("Unknown Project slug or legacy alias. Use {} project list to find the committed slug or exact UUID.", namespace())
        } else {
            format!("Unknown Project alias. Check the selected workspace's projects in {}/scope-bindings.yml or use its exact UUID.", namespace())
        };
        HiveError::new(ErrorCode::NotFound, message)
    })
}

fn setup_portable(context: &SetupContext<'_>, args: &ConfigSetupArgs) -> Result<Value, HiveError> {
    let store = Store::required(context.home)?;
    context.root.check_unconfigured(&store)?;
    let file = args
        .from_file
        .as_ref()
        .map(|path| {
            let full = resolve_path(path, &current_dir()?, context.home)?;
            Portable::read(&full).map_err(|error| error.with_input("from_file", "cli"))
        })
        .transpose()?;
    let binding = match &file {
        Some(scope) => store.binding(&scope.workspace_id, true)?,
        None => store.binding(
            args.workspace_slug
                .as_deref()
                .expect("portable setup selector"),
            false,
        )?,
    };
    let workspace = binding.candidate()?;
    check_separation(context.root, &workspace)?;
    let target = RuntimeTarget::registered(&args.dolt_target)?;
    let project_selector = file
        .as_ref()
        .map(|scope| scope.project_id.as_str())
        .or(context.options.project.as_ref().map(|value| value.as_str()))
        .ok_or_else(|| {
            HiveError::new(
                ErrorCode::InvalidArgument,
                "Supply --project with a Project slug or exact UUID.",
            )
            .with_input("project", "cli")
        })?;
    let area = file
        .as_ref()
        .map(|scope| scope.area_id.as_str())
        .or(args.area.as_deref())
        .ok_or_else(|| {
            HiveError::new(
                ErrorCode::InvalidArgument,
                "Supply --area with a root-relative slug path or exact Area UUID.",
            )
        })?;
    let scope_source = if file.is_some() { "portable" } else { "cli" };
    with_exclusive_owned_snapshot(
        &workspace,
        target,
        |snapshot| {
            let area = if is_uuid_v7(area) {
                area.to_owned()
            } else {
                resolve_area_path(snapshot, area)
                    .map_err(|error| error.with_input("area", scope_source))?
            };
            let area_ref = ScopeRef {
                id: &area,
                source: scope_source,
            };
            let project = resolve_setup_project(snapshot, &binding, project_selector)
                .map_err(|error| error.with_input("project", scope_source))?;
            let project_ref = ScopeRef {
                id: &project,
                source: scope_source,
            };
            let commit = verify_scope_at(snapshot, None, Some(area_ref), Some(project_ref))?.commit;
            let area_path = area_slug_path(snapshot, &area)?;
            let project_selection = read_project_selection(snapshot, &project)?;
            Ok((
                Portable::new(binding.workspace_id.clone(), area, project),
                commit,
                area_path,
                project_selection,
            ))
        },
        |(selection, commit, area_path, project_selection)| context.root.publish_unconfigured(&store, |locked_root| {
            let current_binding = store.binding(&binding.workspace_id, true)?;
            if current_binding != binding {
                return Err(HiveError::new(
                    ErrorCode::ConcurrentChange,
                    format!("The local scope binding changed during setup. Inspect {}/scope-bindings.yml before retrying.", namespace()),
                ));
            }
            // Build the response before saving so an inspection error cannot
            // leave a selection behind.
            let current_workspace = current_binding.candidate()?;
            if !workspace.root.same_directory(&current_workspace.root)?
                || workspace.policy_revision() != current_workspace.policy_revision()
                || workspace.storage_schema_version() != current_workspace.storage_schema_version()
            {
                return Err(HiveError::new(
                    ErrorCode::ConcurrentChange,
                    "The selected data workspace changed during setup.",
                ));
            }
            let effective = Effective {
                workspace: current_workspace,
                workspace_source: "scope-binding",
                work_root: Some(context.root.directory.path.clone()),
                saved_workspace: true,
                area: Some(selection.area_id.clone()),
                area_source: scope_source,
                project: Some(selection.project_id.clone()),
                project_source: scope_source,
                binding: Some(current_binding),
            };
            let mut report = effective.report(
                context.root,
                context.options,
                context.user,
                context.format,
                Some(&commit),
            )?;
            report["area_path"] = json!(area_path);
            report["sources"]["area_path"] = json!("dolt-commit");
            add_project_selection(&mut report, project_selection);
            store.attach(locked_root, &selection)?;
            Ok(report)
        }),
    )
    .map_err(|mut error| {
        error.add_hint(&workspace_inspection(&workspace.root.path));
        error
    })
}

impl WorkRoot {
    fn check_unconfigured(&self, store: &Store) -> Result<(), HiveError> {
        let current = Self::open(&self.directory.path, self.source, Some(store))?;
        if !self.directory.same_directory(&current.directory)? {
            return Err(HiveError::new(
                ErrorCode::ConcurrentChange,
                "The work root changed during setup.",
            ));
        }
        if current.settings.is_some() || current.attachment.is_some() {
            return Err(HiveError::new(
                ErrorCode::AlreadyExists,
                format!(
                    "This work root already has settings. Inspect them with {} config show --scope work-root.",
                    namespace()
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn publish_unconfigured<T>(
        &self,
        store: &Store,
        publish: impl FnOnce(&ScopedDirectory) -> Result<T, HiveError>,
    ) -> Result<T, HiveError> {
        // The workspace lifecycle lock is already held. The directory inode
        // serializes setup across workspace UUIDs and XDG locations.
        // Use a separate open description so dropping it releases the lock.
        let locked = reopen_work_root(&self.directory)?;
        // A data workspace can also be used as an unrelated work root. A
        // candidate may hold a shared initialization lock on that inode.
        // Bound the wait to avoid a cycle between two crossed selections.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // SAFETY: The directory descriptor remains open through publication.
            if unsafe { libc::flock(locked.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted if Instant::now() < deadline => continue,
                io::ErrorKind::WouldBlock if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => {
                    return Err(HiveError::new(
                        ErrorCode::LockBusy,
                        "The canonical work root is busy. Retry setup after the other operation finishes.",
                    ));
                }
                _ => {
                    return Err(HiveError::new(
                        ErrorCode::IoError,
                        "Could not lock the canonical work root for setup.",
                    ));
                }
            }
        }
        reopen_work_root(&locked)?;
        self.check_unconfigured(store)?;
        publish(&locked)
    }
}
