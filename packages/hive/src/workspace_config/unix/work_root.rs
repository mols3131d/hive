use std::ffi::OsStr;
use std::io::{self, IsTerminal, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, mkdirat};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::cli::{ConfigExportArgs, ConfigSetupArgs, DoltTargetArgs};
use crate::config_file::MAX_FILE_BYTES;
use crate::dolt::{
    PROJECT_SLUG_SCHEMA_VERSION, ProjectSelection, Snapshot, area_slug_path,
    read_project_selection, resolve_area_path, resolve_project_slug, valid_project_slug,
    verify_scope_at,
};
use crate::local_path::{development, namespace};
use crate::workspace_runtime::{
    RuntimeTarget, with_exclusive_owned_snapshot, with_owned_snapshot, with_owned_target,
};

use super::{
    Candidate, CommonOptions, ConfigShowArgs, DoltTarget, ErrorCode, Format, HiveError, ScopeRef,
    ScopedDirectory, UserSource, absolute_env, current_dir, invalid, is_uuid_v7, json_path,
    output_source, parse_strict_yaml, read_explicit, read_user, require_version, resolve_path,
    untagged, validate_path,
};
use crate::workspace_config::ScopeNeeds;

mod portable;
use portable::{Binding, Portable, Store};

const FILE: &str = ".local/hive/hive.yml";
const VERSION: u32 = 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    #[serde(deserialize_with = "untagged")]
    version: Value,
    work_root: String,
    workspace: String,
    workspace_id: String,
    area_id: String,
    project_id: String,
}

struct WorkRoot {
    directory: ScopedDirectory,
    source: &'static str,
    settings: Option<Vec<u8>>,
    attachment: Option<Portable>,
}

impl WorkRoot {
    fn open(path: &Path, source: &'static str, store: Option<&Store>) -> Result<Self, HiveError> {
        let open = || {
            validate_path(path)?;
            let directory = ScopedDirectory::open_absolute(path)?;
            let settings = legacy_settings(&directory)?;
            let attachment = if settings.is_none() {
                store
                    .map(|store| store.attachment(&directory))
                    .transpose()?
                    .flatten()
            } else {
                None
            };
            Ok(Self {
                directory,
                source,
                settings,
                attachment,
            })
        };
        open().map_err(|error| work_root_error(error, path, source))
    }

    fn discover(explicit: Option<&Path>, home: Option<&Path>) -> Result<Self, HiveError> {
        let cwd = current_dir()?;
        let store = Store::discover(home);
        if let Some(path) = explicit {
            validate_path(path)?;
            let root = Self::open(&resolve_path(path, &cwd, home)?, "cli", store.as_ref())?;
            if !cwd.starts_with(&root.directory.path) {
                return Err(work_root_error(
                    invalid("The selected work root must contain the invocation directory."),
                    &root.directory.path,
                    root.source,
                ));
            }
            return Ok(root);
        }

        // An independent or linked worktree has its own .git entry. Never
        // follow its contents or inherit a setting outside this boundary.
        let mut git_root = None;
        for ancestor in cwd.ancestors() {
            let directory = ScopedDirectory::open_absolute(ancestor)?;
            if directory.contains(c".git")? {
                git_root = Some(ancestor);
                break;
            }
        }
        for ancestor in cwd.ancestors() {
            let source = match git_root {
                Some(_) => "git-worktree",
                None if ancestor == cwd => "current-directory",
                None => "ancestor",
            };
            // Probe the full name for existence only. A candidate is always
            // opened with the descriptor-relative, no-follow checks.
            if !development() {
                match std::fs::symlink_metadata(ancestor.join(FILE)) {
                    Ok(_) => return Self::open(ancestor, source, store.as_ref()),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                        ) => {}
                    Err(_) => {
                        return Err(work_root_error(
                            HiveError::new(
                                ErrorCode::IoError,
                                "Could not inspect the work-root settings path.",
                            ),
                            ancestor,
                            source,
                        ));
                    }
                }
            }
            if let Some(store) = &store
                && ancestor.to_str().is_some()
                && store
                    .has_attachment(ancestor)
                    .map_err(|error| work_root_error(error, ancestor, source))?
            {
                let root = Self::open(ancestor, source, Some(store))?;
                if root.settings.is_some() || root.attachment.is_some() {
                    return Ok(root);
                }
            }
            if Some(ancestor) == git_root {
                break;
            }
        }
        let (fallback, source) = git_root.map_or((cwd.as_path(), "current-directory"), |root| {
            (root, "git-worktree")
        });
        validate_path(fallback)?;
        Ok(Self {
            directory: ScopedDirectory::open_absolute(fallback)?,
            source,
            settings: None,
            attachment: None,
        })
    }

    fn saved(&self) -> Result<Saved, HiveError> {
        let Some(bytes) = &self.settings else {
            return Err(setup_required(self));
        };
        let config = parse_strict_yaml::<Saved>(bytes, "Work-root configuration")?;
        require_version(&config.version, VERSION, "Work-root configuration version")?;
        if self.directory.path != Path::new(&config.work_root) {
            return Err(invalid(
                "Work-root configuration belongs to a different canonical work root.",
            ));
        }
        let target = Path::new(&config.workspace);
        validate_path(target)?;
        if !target.is_absolute() {
            return Err(invalid(
                "The saved Hive workspace must be a canonical absolute path.",
            ));
        }
        validate_scope_ids(
            Some(&config.area_id),
            Some(&config.project_id),
            ErrorCode::InvalidConfig,
            "work-root",
        )?;
        Ok(config)
    }

    fn check_unconfigured(&self, store: Option<&Store>) -> Result<(), HiveError> {
        let current = Self::open(&self.directory.path, self.source, store)?;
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

    fn publish_unconfigured<T>(
        &self,
        store: Option<&Store>,
        publish: impl FnOnce(&ScopedDirectory) -> Result<T, HiveError>,
    ) -> Result<T, HiveError> {
        // The workspace lifecycle lock is already held. The directory inode
        // serializes both formats across workspace UUIDs and XDG locations.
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

fn reopen_work_root(root: &ScopedDirectory) -> Result<ScopedDirectory, HiveError> {
    let changed = || {
        HiveError::new(
            ErrorCode::ConcurrentChange,
            "The work root moved or was replaced during setup.",
        )
    };
    let current = ScopedDirectory::open_absolute(&root.path).map_err(|_| changed())?;
    if !root.same_directory(&current)? {
        return Err(changed());
    }
    Ok(current)
}

fn legacy_settings(root: &ScopedDirectory) -> Result<Option<Vec<u8>>, HiveError> {
    if development() {
        return Ok(None);
    }
    root.read_bounded(
        &[
            OsStr::new(".local"),
            OsStr::new("hive"),
            OsStr::new("hive.yml"),
        ],
        MAX_FILE_BYTES,
    )
}

fn setup_required(root: &WorkRoot) -> HiveError {
    if development() {
        return invalid(format!(
            "Work-root setup is required in {}. Run hive-dev config setup with --workspace-slug or --from-file.",
            root.directory.path.display(),
        )).with_input("work_root", root.source);
    }
    invalid(format!(
        "Work-root setup is required in {}. Run hive config setup --help for workspace alias, portable file and legacy path options. Use --work-root PATH to select the root explicitly.",
        root.directory.path.display(),
    ))
    .with_input("work_root", root.source)
}

fn validate_scope_ids(
    area: Option<&str>,
    project: Option<&str>,
    code: ErrorCode,
    source: &'static str,
) -> Result<(), HiveError> {
    for (id, kind, label) in [(area, "area", "Area"), (project, "project", "Project")] {
        if id.is_some_and(|id| !is_uuid_v7(id)) {
            return Err(HiveError::new(
                code,
                format!("Select an exact lowercase UUIDv7 {label} ID."),
            )
            .with_input(kind, source));
        }
    }
    Ok(())
}

fn diagnostic_path(path: &Path) -> String {
    if validate_path(path).is_err() {
        return "PATH".into();
    }
    format!(
        "'{}'",
        path.to_str()
            .expect("validated path")
            .replace('\'', "'\\''")
    )
}

fn work_root_error(mut error: HiveError, path: &Path, source: &'static str) -> HiveError {
    error.add_hint(&format!(
        "Inspect the selected work root with {} config show --scope work-root --work-root {} --json.", namespace(),
        diagnostic_path(path),
    ));
    if error.input.is_some() {
        error
    } else {
        error.with_input("work_root", source)
    }
}

fn workspace_inspection(workspace: &Path) -> String {
    let workspace = diagnostic_path(workspace);
    format!(
        "Inspect the selected workspace with {cli} config show --scope workspace --workspace {workspace} --json. Check its registered launch with {cli} workspace status --workspace {workspace} --json.",
        cli = namespace()
    )
}

fn check_separation(root: &WorkRoot, workspace: &Candidate) -> Result<(), HiveError> {
    if root.directory.path.starts_with(&workspace.root.path)
        || workspace.root.path.starts_with(&root.directory.path)
    {
        return Err(invalid(
            "The work root and Hive data workspace must be separate directories.",
        ));
    }
    Ok(())
}

pub(crate) struct Effective {
    pub(crate) workspace: Candidate,
    workspace_source: &'static str,
    work_root: Option<PathBuf>,
    saved_workspace: bool,
    pub(crate) area: Option<String>,
    area_source: &'static str,
    pub(crate) project: Option<String>,
    project_source: &'static str,
    binding: Option<Binding>,
}

impl Effective {
    fn select(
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

    fn verify(&self, snapshot: &mut Snapshot) -> Result<String, HiveError> {
        verify_scope_at(snapshot, None, self.area_ref(), self.project_ref())
            .map(|verified| verified.commit)
    }

    fn portable(&self) -> Portable {
        Portable::new(
            self.workspace.workspace_id().to_owned(),
            self.area.clone().expect("complete work-root Area"),
            self.project.clone().expect("complete work-root Project"),
        )
    }

    fn report(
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
            "descriptor": json_path(&self.workspace.root.path.join(crate::workspace_config::MARKER))?,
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

fn output_preferences(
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

fn add_project_selection(report: &mut Value, project: Option<ProjectSelection>) {
    if let Some(ProjectSelection { name, slug }) = project {
        report["project_name"] = Value::String(name);
        report["project_slug"] = slug.map_or(Value::Null, Value::String);
        report["sources"]["project_name"] = json!("dolt-commit");
        report["sources"]["project_slug"] = json!("dolt-commit");
    }
}

pub(in crate::workspace_config) fn show(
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
        if args.verify_runtime {
            let assertions = RuntimeTarget::registered(&args.dolt_target)?;
            return with_owned_target(&effective.workspace, assertions, |snapshot, endpoint| {
                let commit = effective.verify(snapshot)?;
                let mut report =
                    effective.report(&root, options, user.as_ref(), format, Some(&commit))?;
                if let Some(project) = effective.project_ref() {
                    add_project_selection(
                        &mut report,
                        read_project_selection(snapshot, project.id)?,
                    );
                }
                if effective.binding.is_some() {
                    report["area_path"] = json!(area_slug_path(
                        snapshot,
                        effective.area_ref().expect("work-root Area").id
                    )?);
                    report["sources"]["area_path"] = json!("dolt-commit");
                }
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
            return with_owned_snapshot(&effective.workspace, target, |snapshot| {
                let commit = effective.verify(snapshot)?;
                let mut report =
                    effective.report(&root, options, user.as_ref(), format, Some(&commit))?;
                if let Some(project) = effective.project_ref() {
                    add_project_selection(
                        &mut report,
                        read_project_selection(snapshot, project.id)?,
                    );
                }
                if effective.binding.is_some() {
                    report["area_path"] = json!(area_slug_path(
                        snapshot,
                        effective.area_ref().expect("work-root Area").id
                    )?);
                    report["sources"]["area_path"] = json!("dolt-commit");
                }
                Ok(report)
            });
        }
        effective.report(&root, options, user.as_ref(), format, None)
    })();
    (format, result)
}

pub(in crate::workspace_config) fn setup(
    options: &CommonOptions,
    args: &ConfigSetupArgs,
) -> (Format, Result<Value, HiveError>) {
    let mut format = options.format.unwrap_or_default();
    let result = (|| {
        let home = absolute_env("HOME");
        let user = output_preferences(options, home.as_deref(), &mut format)?;
        let root = WorkRoot::discover(options.work_root.as_deref(), home.as_deref())?;
        let store = Store::discover(home.as_deref());
        root.check_unconfigured(store.as_ref())?;
        if args.workspace_slug.is_some() || args.from_file.is_some() {
            let context = SetupContext {
                root: &root,
                options,
                user: user.as_ref(),
                format,
                home: home.as_deref(),
            };
            return setup_portable(&context, args);
        }
        if development() {
            return Err(invalid(
                "Use --workspace-slug or --from-file for development work roots.",
            ));
        }
        let project = options.project.as_ref().map(|project| project.as_str());
        let (workspace, area, project) =
            match (options.workspace.as_deref(), args.area.as_deref(), project) {
                (Some(workspace), Some(area), Some(project)) => {
                    (workspace.to_owned(), area.to_owned(), project.to_owned())
                }
                _ if format == Format::Text
                    && io::stdin().is_terminal()
                    && io::stderr().is_terminal() =>
                {
                    let user = match user.as_ref() {
                        Some(config) => Some(resolve_default(config, home.as_deref())?),
                        None if options.workspace.is_none() => read_user(home.as_deref())?
                            .as_ref()
                            .map(|config| resolve_default(config, home.as_deref()))
                            .transpose()?,
                        None => None,
                    }
                    .flatten();
                    let workspace = match options.workspace.as_deref() {
                        Some(workspace) => workspace.to_owned(),
                        None => {
                            if let Some(path) = user {
                                eprintln!("Global workspace candidate: {}", json_path(&path)?);
                            }
                            PathBuf::from(prompt("Hive data workspace path")?)
                        }
                    };
                    let area = choose_id(args.area.as_deref(), "Area UUID")?;
                    let project = choose_id(project, "Project UUID")?;
                    (workspace, area, project)
                }
                _ => return Err(setup_required(&root)),
            };
        validate_scope_ids(
            Some(&area),
            Some(&project),
            ErrorCode::InvalidArgument,
            "cli",
        )?;
        let target = setup_target(&args.dolt_target)?;
        let workspace = read_explicit(&workspace)?;
        check_separation(&root, &workspace)?;
        let effective = Effective {
            workspace,
            workspace_source: "cli",
            work_root: Some(root.directory.path.clone()),
            saved_workspace: true,
            area: Some(area),
            area_source: "cli",
            project: Some(project),
            project_source: "cli",
            binding: None,
        };
        with_exclusive_owned_snapshot(
            &effective.workspace,
            target,
            |snapshot| effective.verify(snapshot),
            |commit| {
                root.publish_unconfigured(store.as_ref(), |_| {
                    let report =
                        effective.report(&root, options, user.as_ref(), format, Some(&commit))?;
                    publish(&root, &effective)?;
                    Ok(report)
                })
            },
        )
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
        let message = if snapshot.storage_schema_version == PROJECT_SLUG_SCHEMA_VERSION {
            format!("Unknown Project slug or legacy alias. Use {} project list to find the committed slug or exact UUID.", namespace())
        } else {
            format!("Unknown Project alias. Check the selected workspace's projects in {}/scope-bindings.yml or use its exact UUID.", namespace())
        };
        HiveError::new(ErrorCode::NotFound, message)
    })
}

fn setup_portable(context: &SetupContext<'_>, args: &ConfigSetupArgs) -> Result<Value, HiveError> {
    let store = Store::required(context.home)?;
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
        |(selection, commit, area_path, project_selection)| context.root.publish_unconfigured(Some(&store), |locked_root| {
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

pub(in crate::workspace_config) fn export(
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

fn setup_target(args: &DoltTargetArgs) -> Result<DoltTarget<'_>, HiveError> {
    if args.workspace_id.is_none() || args.database.is_none() || args.port.is_none() {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Config setup requires the running workspace's --workspace-id UUID --database NAME --port PORT.",
        ));
    }
    DoltTarget::parse(args)
}

fn resolve_default(config: &UserSource, home: Option<&Path>) -> Result<Option<PathBuf>, HiveError> {
    config
        .workspace
        .as_deref()
        .map(|path| resolve_path(path, super::config_parent(&config.path), home))
        .transpose()
}

fn choose_id(value: Option<&str>, label: &str) -> Result<String, HiveError> {
    value.map_or_else(|| prompt(label), |value| Ok(value.to_owned()))
}

fn prompt(label: &str) -> Result<String, HiveError> {
    eprint!("{label}: ");
    io::stderr().flush().map_err(io_error)?;
    let mut input = String::new();
    io::stdin().read_line(&mut input).map_err(io_error)?;
    if input.trim().is_empty() {
        return Err(HiveError::new(
            ErrorCode::InvalidArgument,
            "Setup cancelled before saving the work-root settings.",
        ));
    }
    Ok(input.trim().to_owned())
}

fn publish(root: &WorkRoot, effective: &Effective) -> Result<(), HiveError> {
    // JSON string scalars are valid quoted YAML scalars and escape paths.
    let work_root = json!(json_path(&root.directory.path)?);
    let workspace = json!(json_path(&effective.workspace.root.path)?);
    let data = format!(
        "version: {VERSION}\nwork_root: {work_root}\nworkspace: {workspace}\nworkspace_id: {}\narea_id: {}\nproject_id: {}\n",
        effective.workspace.workspace_id(),
        effective.area.as_deref().expect("setup Area"),
        effective.project.as_deref().expect("setup Project"),
    );
    if data.len() > MAX_FILE_BYTES {
        return Err(invalid(
            "The work-root settings exceed the configuration size limit.",
        ));
    }
    let local = ensure_directory(&root.directory, OsStr::new(".local"))?;
    let hive = ensure_directory(&local, OsStr::new("hive"))?;
    publish_file(&hive, OsStr::new("hive.yml"), data.as_bytes())?;
    for directory in [&local, &root.directory] {
        directory.directory_file().sync_all().map_err(|_| {
            HiveError::new(ErrorCode::UnknownWriteOutcome, "The work-root settings may have been saved. Inspect them with hive config show --scope work-root.")
        })?;
    }
    Ok(())
}

fn publish_file(parent: &ScopedDirectory, name: &OsStr, data: &[u8]) -> Result<(), HiveError> {
    publish_checked(parent, name, data, || Ok(()))
}

fn publish_checked(
    parent: &ScopedDirectory,
    name: &OsStr,
    data: &[u8],
    check: impl Fn() -> Result<(), HiveError>,
) -> Result<(), HiveError> {
    let dir = PathBuf::from(format!(
        "/proc/self/fd/{}",
        parent.directory_file().as_raw_fd()
    ));
    let mut staged = tempfile::NamedTempFile::new_in(&dir).map_err(io_error)?;
    staged.write_all(data).map_err(io_error)?;
    staged.as_file().sync_all().map_err(io_error)?;

    let current = ScopedDirectory::open_absolute(&parent.path)?;
    if !parent.same_directory(&current)? {
        return Err(HiveError::new(
            ErrorCode::ConcurrentChange,
            "The work-root settings directory changed during setup.",
        ));
    }
    check()?;
    staged.persist_noclobber(dir.join(name)).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            HiveError::new(
                ErrorCode::AlreadyExists,
                "The destination already exists. Existing settings or files are preserved.",
            )
        } else {
            io_error(error.error)
        }
    })?;
    parent.directory_file().sync_all().map_err(|_| {
        HiveError::new(
            ErrorCode::UnknownWriteOutcome,
            "The configuration file may have been saved. Inspect the destination before retrying.",
        )
    })?;
    // A path can acquire a new valid attachment while this caller still holds
    // the old directory inode. Leave the name alone after publication.
    check().map_err(|mut error| {
        if matches!(error.code, ErrorCode::IoError) {
            error.code = ErrorCode::UnknownWriteOutcome;
        }
        error.add_hint("Publication already occurred. After setup exits, inspect the attachment at the current work root. Move it aside only if lookup reports it stale.");
        error
    })
}

fn ensure_directory(parent: &ScopedDirectory, name: &OsStr) -> Result<ScopedDirectory, HiveError> {
    match mkdirat(parent.directory_file(), name, Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(error) => return Err(io_error(error.into())),
    }
    let owned = parent.require_child_directory(name)?;
    let metadata = owned.directory_file().metadata().map_err(io_error)?;
    // SAFETY: geteuid has no arguments and reads the caller's effective identity.
    let uid = unsafe { libc::geteuid() };
    if metadata.uid() != uid || metadata.mode() & 0o022 != 0 {
        return Err(invalid(
            "The work-root settings directory must be owned by the caller and protected from other users' writes.",
        ));
    }
    Ok(owned)
}

fn io_error(_: io::Error) -> HiveError {
    HiveError::new(
        ErrorCode::IoError,
        "Could not read setup input or save work-root settings.",
    )
}

pub(crate) fn record_output_preferences(
    options: &CommonOptions,
    format: &mut Format,
) -> Result<(), HiveError> {
    output_preferences(options, absolute_env("HOME").as_deref(), format).map(|_| ())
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
        return Ok(Effective {
            workspace,
            workspace_source: "cli",
            work_root: None,
            saved_workspace: false,
            area: selected_area.map(str::to_owned),
            area_source: "cli",
            project: selected_project.map(str::to_owned),
            project_source: "cli",
            binding: None,
        });
    }
    let root = WorkRoot::discover(options.work_root.as_deref(), home.as_deref())?;
    Effective::select(&root, options, area, needs)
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

pub(crate) fn publish_draft(
    root: &ScopedDirectory,
    directories: [&str; 2],
    folder: &str,
    name: &str,
    data: &[u8],
) -> Result<(), HiveError> {
    let local = ensure_directory(root, OsStr::new(directories[0]))?;
    let hive = ensure_directory(&local, OsStr::new(directories[1]))?;
    let directory = ensure_directory(&hive, OsStr::new(folder))?;
    publish_file(&directory, OsStr::new(name), data)?;
    for parent in [&hive, &local, root] {
        parent.directory_file().sync_all().map_err(|_| {
            HiveError::new(
                ErrorCode::UnknownWriteOutcome,
                "The draft may have been saved. Inspect draft status before retrying.",
            )
        })?;
    }
    Ok(())
}
