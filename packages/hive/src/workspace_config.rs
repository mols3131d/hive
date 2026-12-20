#[derive(Clone, Copy, Default)]
pub(crate) struct ScopeNeeds {
    // Required scopes carry the command's input syntax for overrides.
    pub(crate) area: Option<&'static str>,
    pub(crate) project: Option<&'static str>,
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsStr;
    use std::os::fd::AsRawFd;
    use std::path::{Component, Path, PathBuf};

    use serde::Deserialize;
    use serde_json::{Value, json};

    use crate::cli::{CommonOptions, ConfigScope, ConfigShowArgs, Format};
    use crate::config_file::{
        self, OutputFields, ScopedDirectory, parse_strict_yaml, present, untagged,
    };
    use crate::dolt::{DoltTarget, ScopeRef, is_uuid, is_uuid_v7, verify_scope};
    use crate::error::{ErrorCode, HiveError};
    use crate::local_path::{absolute_env, current_dir, json_path, resolve_path, xdg_base};

    use super::{BOOTSTRAP_LAYOUT, INIT_PENDING, MARKER, has_init_stage_component};

    mod bindings;
    #[cfg(target_os = "linux")]
    pub(crate) mod work_root;

    const USER_CONFIG: &str = "config.yml";
    const DEFAULT_WORKSPACE: &str = "userdata";

    pub(crate) struct Selection {
        pub(crate) candidate: Candidate,
        pub(crate) workspace_source: &'static str,
        pub(crate) output_source: &'static str,
        user: Option<UserSource>,
        binding: Option<bindings::Selected>,
        binding_user: Option<UserSource>,
    }

    impl Selection {
        pub(crate) fn user_config(&self) -> Option<&Path> {
            self.user
                .as_ref()
                .filter(|_| {
                    self.workspace_source == "user"
                        || self.workspace_source == "global"
                        || self.output_source == "user"
                        || self.output_source == "global"
                        || self.binding.as_ref().is_some_and(|selected| {
                            selected.binding.workspace.is_none() && self.binding_user.is_none()
                        })
                })
                .or(self.binding_user.as_ref())
                .map(|source| source.path.as_path())
        }
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct UserFields {
        #[serde(deserialize_with = "untagged")]
        version: Value,
        #[serde(default, deserialize_with = "present")]
        workspace: Option<String>,
        #[serde(default, deserialize_with = "present")]
        output: Option<OutputFields>,
    }

    struct UserSource {
        path: PathBuf,
        workspace: Option<PathBuf>,
        format: Option<Format>,
        source: &'static str,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Descriptor {
        #[serde(deserialize_with = "untagged")]
        version: Value,
        #[serde(deserialize_with = "untagged")]
        workspace_id: String,
        #[serde(deserialize_with = "untagged")]
        schema_version: Value,
        #[serde(deserialize_with = "untagged")]
        policy_revision: String,
        #[serde(default, deserialize_with = "present")]
        bootstrap_layout: Option<String>,
    }

    pub(crate) struct Candidate {
        pub(crate) root: ScopedDirectory,
        descriptor: Descriptor,
    }

    impl Candidate {
        pub(crate) fn workspace_id(&self) -> &str {
            &self.descriptor.workspace_id
        }

        pub(crate) fn policy_revision(&self) -> &str {
            &self.descriptor.policy_revision
        }

        pub(crate) fn storage_schema_version(&self) -> u32 {
            self.descriptor
                .schema_version
                .as_u64()
                .expect("validated storage schema") as u32
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn descriptor_with_schema(&self, storage_schema_version: u32) -> String {
            let mut result = format!(
                "version: 2\nworkspace_id: {}\nschema_version: {storage_schema_version}\npolicy_revision: {}\n",
                self.workspace_id(),
                self.policy_revision(),
            );
            if let Some(layout) = &self.descriptor.bootstrap_layout {
                result.push_str(&format!("bootstrap_layout: {layout}\n"));
            }
            result
        }
    }

    pub(crate) fn read_explicit(path: &Path) -> Result<Candidate, HiveError> {
        validate_path(path)?;
        let target = resolve_path(path, &current_dir()?, absolute_env("HOME").as_deref())?;
        read_candidate(&target)
    }

    pub(super) fn show(
        options: &CommonOptions,
        args: &ConfigShowArgs,
    ) -> (Format, Result<Value, HiveError>) {
        let mut format = options.format.unwrap_or_default();
        let result = inspect(options, args, &mut format);
        (format, result)
    }

    fn inspect(
        options: &CommonOptions,
        args: &ConfigShowArgs,
        format: &mut Format,
    ) -> Result<Value, HiveError> {
        let resolved = matches!(args.target.scope, ConfigScope::Resolved);
        let dolt_target = args
            .dolt_target
            .has_any()
            .then(|| DoltTarget::parse(&args.dolt_target))
            .transpose()?;
        if !resolved
            && (options.project.is_some() || args.area.is_some() || args.resource.is_some())
        {
            return Err(HiveError::new(
                ErrorCode::InvalidArgument,
                "Workspace descriptor inspection accepts only workspace and output selection.",
            ));
        }

        let selection = select(options, args, format)?;
        let user_config = selection.user_config().map(json_path).transpose()?;
        let Selection {
            candidate,
            workspace_source,
            output_source,
            binding,
            ..
        } = &selection;
        let binding = binding.as_ref();
        let area = args.area.as_deref();
        let project = options.project.as_ref().map(|id| id.as_str());
        let resource = binding.map(|selected| &selected.binding);
        let bound_area = resource.and_then(|binding| binding.area_id.as_deref());
        let bound_project = resource.and_then(|binding| binding.project_id.as_deref());
        let effective_area = ScopeRef::select(area, bound_area);
        let effective_project = ScopeRef::select(project, bound_project);
        let descriptor = &candidate.descriptor;
        let mut report = json!({
            "scope": if resolved { "resolved" } else { "workspace" },
            "workspace_root": json_path(&candidate.root.path)?,
            "workspace_id": descriptor.workspace_id,
            "policy_revision": descriptor.policy_revision,
            "storage_schema_version": candidate.storage_schema_version(),
            "descriptor": json_path(&candidate.root.path.join(MARKER))?,
            "output_format": format.as_str(),
            "sources": {"workspace": workspace_source, "output_format": output_source},
            "verification": {
                "descriptor": "verified",
                "committed_identity": "unverified",
                "runtime": "unverified"
            }
        });
        if let Some(path) = user_config {
            report["user_config"] = json!(path);
        }
        if let Some(source) = &selection.binding_user
            && selection.user_config() != Some(source.path.as_path())
        {
            report["legacy_binding_config"] = json!(json_path(&source.path)?);
        }
        if resolved {
            report["verification"]["scope_membership"] = json!("unverified");
            if let Some(selected) = binding {
                report["binding"] = json!(json_path(&selected.file)?);
                report["resource_root"] = json!(json_path(&selected.root)?);
                report["resource_id"] = json!(selected.binding.resource_id);
                report["sources"]["resource"] = json!("binding");
            }
            for (scope, field, reference) in [
                ("area", "area_id", effective_area),
                ("project", "project_id", effective_project),
            ] {
                if let Some(reference) = reference {
                    report[field] = json!(reference.id);
                    report["sources"][scope] = json!(reference.source);
                }
            }
        }
        if let Some(target) = dolt_target {
            if target.workspace_id != descriptor.workspace_id {
                return Err(HiveError::new(
                    ErrorCode::AuthorityUnverified,
                    "The expected workspace ID does not match the selected descriptor.",
                )
                .with_input("dolt_target", "cli"));
            }
            let verified = verify_scope(
                target,
                ScopeRef::select(None, resource.map(|binding| binding.resource_id.as_str())),
                effective_area,
                effective_project,
            )?;
            if verified.storage_schema_version != candidate.storage_schema_version() {
                return Err(HiveError::new(
                    ErrorCode::SchemaIncompatible,
                    "The workspace descriptor and committed Dolt storage schema differ.",
                ));
            }
            report["dolt_commit"] = json!(verified.commit);
            report["verification"]["committed_identity"] = json!("verified");
            report["verification"]["scope_membership"] = json!("verified");
            if let Some(area) = verified.inferred_area {
                report["area_id"] = json!(area);
                report["sources"]["area"] = json!("binding");
            }
        }
        Ok(report)
    }

    pub(crate) fn select_workspace(
        options: &CommonOptions,
        format: &mut Format,
    ) -> Result<Selection, HiveError> {
        let args = ConfigShowArgs {
            target: crate::cli::ConfigScopeArgs {
                scope: if options.workspace.is_some() {
                    // Status uses the explicit descriptor without pairing it to Resource scope.
                    ConfigScope::Workspace
                } else {
                    ConfigScope::Resolved
                },
            },
            area: None,
            resource: None,
            verify_runtime: false,
            dolt_target: Default::default(),
        };
        select(options, &args, format)
    }

    fn select(
        options: &CommonOptions,
        args: &ConfigShowArgs,
        format: &mut Format,
    ) -> Result<Selection, HiveError> {
        crate::diagnostics::stage(crate::diagnostics::Stage::Configuration);
        let selected = select_inputs(options, args, format);
        if args.resource.is_none() || options.format.is_some() {
            return selected;
        }
        // Exact Resource lookups retain their selection diagnostics. Apply a
        // readable output preference even when the selected workspace failed.
        let user = read_user(absolute_env("HOME").as_deref());
        if let Ok(Some(user)) = &user
            && let Some(preferred) = user.format
        {
            *format = preferred;
        }
        selected.and_then(|mut selection| {
            let user = user?;
            selection.output_source = output_source(options, user.as_ref());
            selection.user = user;
            Ok(selection)
        })
    }

    fn select_inputs(
        options: &CommonOptions,
        args: &ConfigShowArgs,
        format: &mut Format,
    ) -> Result<Selection, HiveError> {
        let resolved = matches!(args.target.scope, ConfigScope::Resolved);
        let workspace_error = |source, error| {
            if resolved {
                source_error(source, error)
            } else {
                error
            }
        };
        let home = absolute_env("HOME");
        let home = home.as_deref();
        let explicit = options
            .workspace
            .as_deref()
            .map(read_explicit)
            .transpose()
            .map_err(|error| workspace_error("CLI workspace", error))?;

        let area = args.area.as_deref();
        let project = options.project.as_ref().map(|id| id.as_str());
        for (flag, id) in [("--area", area), ("--project", project)] {
            if id.is_some_and(|id| !is_uuid_v7(id)) {
                return Err(HiveError::new(
                    ErrorCode::InvalidArgument,
                    format!("CLI {flag} must be a canonical lowercase UUIDv7."),
                ));
            }
        }
        let resource_root = args
            .resource
            .as_deref()
            .map(|path| bindings::explicit_root(path, home))
            .transpose()?;
        let mut binding = if let Some(root) = &resource_root {
            bindings::select(Some(root), home)?
        } else {
            None
        };

        let mut read_user_for_report = || -> Result<_, HiveError> {
            let user = read_user(home)?;
            if options.format.is_none()
                && let Some(user_format) = user.as_ref().and_then(|source| source.format)
            {
                *format = user_format;
            }
            Ok(user)
        };
        // Implicit lookup errors use the configured format.
        let format_from_user_early = options.format.is_none() && resource_root.is_none();
        let mut user = if format_from_user_early {
            read_user_for_report()?
        } else {
            None
        };

        if resolved && resource_root.is_none() {
            binding = bindings::select(None, home)?;
        }
        let needs_user_workspace = binding.is_none() && explicit.is_none();
        if needs_user_workspace && !format_from_user_early {
            user = read_user_for_report()?;
        }
        // A legacy binding that omits its workspace retains the old default.
        // A new global workspace must not retarget an existing Resource binding.
        let legacy_default = binding
            .as_ref()
            .is_some_and(|item| item.binding.workspace.is_none());
        let mut binding_user =
            if legacy_default && user.as_ref().is_none_or(|source| source.source != "user") {
                read_user_file(&xdg_root("XDG_CONFIG_HOME", home, ".config")?, 2, "user")?
            } else {
                None
            };
        let workspace_user = binding_user.as_ref().or_else(|| {
            user.as_ref()
                .filter(|source| !legacy_default || source.source == "user")
        });
        let user_workspace = workspace_user.and_then(|source| {
            source
                .workspace
                .as_deref()
                .map(|path| (path, source.path.as_path()))
        });

        let (candidate, workspace_source) = if let Some(selected) = binding.as_ref() {
            let source = if explicit.is_some() { "cli" } else { "binding" };
            let (candidate, applies) =
                resolve_bound_workspace(selected, explicit, user_workspace, home)
                    .map_err(|error| source_error("Selected binding", error))?;
            if !applies {
                if resource_root.is_some() {
                    return Err(HiveError::new(
                        ErrorCode::NotFound,
                        "The CLI Resource binding belongs to a different workspace.",
                    ));
                }
                binding = None;
            }
            (candidate, source)
        } else if let Some(candidate) = explicit {
            (candidate, "cli")
        } else if let Some((path, file)) = user_workspace {
            let target = resolve_path(path, config_parent(file), home)?;
            let candidate = read_candidate(&target)
                .map_err(|error| workspace_error("User workspace", error))?;
            (
                candidate,
                workspace_user
                    .expect("workspace came from user configuration")
                    .source,
            )
        } else {
            let path = xdg_root("XDG_DATA_HOME", home, ".local/share")?.join(DEFAULT_WORKSPACE);
            let candidate = read_candidate(&path)
                .map_err(|error| workspace_error("XDG default workspace", error))?;
            (candidate, "xdg-default")
        };

        if binding.is_none() {
            binding_user = None;
        }
        let output_source = output_source(options, user.as_ref());
        Ok(Selection {
            candidate,
            workspace_source,
            output_source,
            user,
            binding,
            binding_user,
        })
    }

    fn resolve_bound_workspace(
        selected: &bindings::Selected,
        explicit: Option<Candidate>,
        user_workspace: Option<(&Path, &Path)>,
        home: Option<&Path>,
    ) -> Result<(Candidate, bool), HiveError> {
        let (path, source) = match selected.binding.workspace.as_deref() {
            Some(path) => (path, selected.file.as_path()),
            None => user_workspace.ok_or_else(|| {
                invalid("A binding without a workspace requires a workspace in user configuration.")
            })?,
        };
        validate_path(path)?;
        let target = resolve_path(path, config_parent(source), home)?;
        let candidate = if let Some(candidate) = explicit {
            if normalized_root(&target) != candidate.root.path {
                return Ok((candidate, false));
            }
            // Verify the matching spelling still traverses only real directories.
            refuse_init_stage(&target)?;
            ScopedDirectory::open_absolute(&target)?;
            candidate
        } else {
            read_candidate(&target)?
        };
        selected.binding.validate_scope()?;
        if selected
            .binding
            .workspace_id
            .as_ref()
            .is_some_and(|id| *id != candidate.descriptor.workspace_id)
        {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                "The binding workspace ID does not match the selected descriptor.",
            ));
        }
        Ok((candidate, true))
    }

    fn source_error(source: &str, error: HiveError) -> HiveError {
        HiveError::new(error.code, format!("{source}: {error}"))
    }

    fn config_parent(path: &Path) -> &Path {
        path.parent().expect("versioned config file has a parent")
    }

    // Compare an untrusted target to the explicit root without inspecting a
    // different workspace. An equal spelling still needs a no-follow traversal.
    fn normalized_root(path: &Path) -> PathBuf {
        let mut root = PathBuf::from("/");
        for component in path.components() {
            match component {
                Component::Normal(name) => root.push(name),
                Component::ParentDir => {
                    root.pop();
                }
                _ => {}
            }
        }
        root
    }

    pub(crate) fn xdg_root(
        variable: &str,
        home: Option<&Path>,
        fallback: &str,
    ) -> Result<PathBuf, HiveError> {
        versioned_xdg_root(variable, home, fallback)
            .ok_or_else(|| invalid("The XDG fallback requires an absolute home directory."))
    }

    fn versioned_xdg_root(variable: &str, home: Option<&Path>, fallback: &str) -> Option<PathBuf> {
        xdg_base(variable, home, fallback).map(|path| path.join("hive/v2"))
    }

    fn read_user(home: Option<&Path>) -> Result<Option<UserSource>, HiveError> {
        let base = xdg_base("XDG_CONFIG_HOME", home, ".config")
            .ok_or_else(|| invalid("The XDG fallback requires an absolute home directory."))?;
        let global = base.join("hive");
        match read_user_file(&global, 1, "global")? {
            Some(config) => Ok(Some(config)),
            None => read_user_file(&global.join("v2"), 2, "user"),
        }
    }

    fn output_source(options: &CommonOptions, user: Option<&UserSource>) -> &'static str {
        if options.format.is_some() {
            "cli"
        } else {
            user.filter(|source| source.format.is_some())
                .map_or("default", |source| source.source)
        }
    }

    fn read_user_file(
        directory: &Path,
        version: u32,
        source: &'static str,
    ) -> Result<Option<UserSource>, HiveError> {
        let path = directory.join(USER_CONFIG);
        let contents = if source == "global" {
            read_global_file(directory, &path)
        } else {
            config_file::read_regular(&path)
        };
        let Some(bytes) = contents.map_err(|error| {
            HiveError::new(
                error.code,
                format!("Could not read user configuration. {error}"),
            )
        })?
        else {
            return Ok(None);
        };
        let fields: UserFields = parse_strict_yaml(&bytes, "User configuration")?;
        require_version(&fields.version, version, "User configuration version")?;
        let workspace = fields.workspace.map(PathBuf::from);
        if let Some(path) = &workspace {
            validate_path(path)?;
        }
        Ok(Some(UserSource {
            path,
            workspace,
            format: config_file::output_format(fields.output)?,
            source,
        }))
    }

    fn read_global_file(directory: &Path, path: &Path) -> Result<Option<Vec<u8>>, HiveError> {
        // Establish absence at the full pathname before applying the new file's
        // stricter traversal rules. Legacy files can still use XDG aliases
        // when there is no new file, and a present new file uses scoped reads.
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(HiveError::new(
                ErrorCode::IoError,
                "Could not inspect the global configuration path.",
            )),
            Ok(_) => ScopedDirectory::open_absolute(directory)?.read(OsStr::new(USER_CONFIG)),
        }
    }

    fn refuse_init_stage(path: &Path) -> Result<(), HiveError> {
        if has_init_stage_component(path) {
            return Err(invalid(
                "Incomplete initialization staging cannot be selected as a workspace.",
            ));
        }
        Ok(())
    }

    fn refuse_incomplete_publication(root: &ScopedDirectory) -> Result<(), HiveError> {
        if root.contains(INIT_PENDING)? {
            return Err(invalid("Workspace initialization is incomplete."));
        }
        Ok(())
    }

    fn read_candidate(path: &Path) -> Result<Candidate, HiveError> {
        refuse_init_stage(path)?;
        let root = ScopedDirectory::open_absolute(path)?;
        refuse_incomplete_publication(&root)?;
        if root.contains(c"hive.yml")? {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                "The workspace cannot contain a legacy hive.yml marker.",
            ));
        }
        let bytes = root
            .read(OsStr::new(MARKER))
            .map_err(|error| {
                HiveError::new(
                    error.code,
                    format!("Could not read the workspace descriptor. {error}"),
                )
            })?
            .ok_or_else(|| {
                HiveError::new(ErrorCode::NotFound, "The workspace descriptor is missing.")
            })?;
        let descriptor = parse_descriptor(&bytes)?;
        if descriptor.bootstrap_layout.is_some() {
            // Init holds the exclusive lock through the descriptor move and
            // directory sync. Re-read under the shared lock.
            root.try_lock_shared()?;
            if root.read(OsStr::new(MARKER))?.as_deref() != Some(bytes.as_slice()) {
                return Err(HiveError::new(
                    ErrorCode::ConcurrentChange,
                    "The workspace descriptor changed during selection.",
                ));
            }
            verify_bootstrap_layout(&root)?;
        }
        // A reader may open the directory before init installs the sentinel,
        // then read the descriptor after it appears. Check again on the same FD.
        refuse_incomplete_publication(&root)?;
        Ok(Candidate { root, descriptor })
    }

    pub(crate) fn verify_bootstrap_layout(root: &impl AsRawFd) -> Result<(), HiveError> {
        let db = OsStr::new("db");
        let dolt = OsStr::new(".dolt");
        let noms = OsStr::new("noms");
        let invalid_layout =
            || invalid("The bootstrap Dolt repository layout is missing or unsafe.");
        let dolt_directory = config_file::open_scoped_directory(root, db, &[dolt])
            .map_err(|_| invalid_layout())?
            .ok_or_else(invalid_layout)?;
        let noms_directory = config_file::open_scoped_directory(&dolt_directory, noms, &[])
            .map_err(|_| invalid_layout())?
            .ok_or_else(invalid_layout)?;
        if !config_file::has_nonempty_regular(&dolt_directory, c"repo_state.json")
            .map_err(|_| invalid_layout())?
            || !config_file::has_nonempty_regular(&noms_directory, c"manifest")
                .map_err(|_| invalid_layout())?
        {
            return Err(invalid_layout());
        }
        let invalid_git =
            || invalid("The bootstrap Git asset repository layout is missing or unsafe.");
        let git =
            config_file::open_scoped_directory(root, OsStr::new("assets"), &[OsStr::new(".git")])
                .map_err(|_| invalid_git())?
                .ok_or_else(invalid_git)?;
        if !config_file::has_nonempty_regular(&git, c"HEAD").map_err(|_| invalid_git())? {
            return Err(invalid_git());
        }
        for name in ["objects", "refs"] {
            config_file::open_scoped_directory(&git, OsStr::new(name), &[])
                .map_err(|_| invalid_git())?
                .ok_or_else(invalid_git)?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub(super) fn verify_descriptor(bytes: &[u8]) -> Result<(), HiveError> {
        parse_descriptor(bytes).map(|_| ())
    }

    fn parse_descriptor(bytes: &[u8]) -> Result<Descriptor, HiveError> {
        let descriptor: Descriptor = parse_strict_yaml(bytes, "Workspace descriptor")?;
        require_version(&descriptor.version, 2, "Workspace descriptor version")?;
        if !descriptor.schema_version.is_i64() && !descriptor.schema_version.is_u64() {
            return Err(invalid(
                "Workspace descriptor schema version must be an integer.",
            ));
        }
        if !descriptor
            .schema_version
            .as_u64()
            .and_then(|version| u32::try_from(version).ok())
            .is_some_and(crate::dolt::supported_storage_schema)
        {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                "Workspace descriptor schema version is unsupported.",
            ));
        }
        if !is_uuid(&descriptor.workspace_id) {
            return Err(invalid(
                "Workspace descriptor identity must be a canonical lowercase UUID.",
            ));
        }
        if descriptor.policy_revision.len() != 40
            || !descriptor
                .policy_revision
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid(
                "Workspace descriptor policy revision must be a lowercase Git commit SHA.",
            ));
        }
        if descriptor
            .bootstrap_layout
            .as_deref()
            .is_some_and(|layout| layout != BOOTSTRAP_LAYOUT)
        {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                "The workspace bootstrap layout is unsupported.",
            ));
        }
        Ok(descriptor)
    }

    fn require_version(value: &Value, expected: u32, field: &str) -> Result<(), HiveError> {
        if !value.is_i64() && !value.is_u64() {
            return Err(invalid(format!("{field} must be an integer.")));
        }
        if value.as_u64() != Some(u64::from(expected)) {
            return Err(HiveError::new(
                ErrorCode::SchemaIncompatible,
                format!("{field} is unsupported."),
            ));
        }
        Ok(())
    }

    fn validate_path(path: &Path) -> Result<(), HiveError> {
        let value = json_path(path)?;
        if value.trim().is_empty() || value.contains("://") || value.chars().any(char::is_control) {
            return Err(invalid("A workspace target must be a nonempty local path."));
        }
        Ok(())
    }

    fn invalid(message: impl Into<String>) -> HiveError {
        HiveError::new(ErrorCode::InvalidConfig, message)
    }
}

#[cfg(unix)]
pub(crate) use unix::{Candidate, read_explicit, select_workspace, xdg_root};

#[cfg(target_os = "linux")]
pub(crate) use unix::verify_bootstrap_layout;
#[cfg(target_os = "linux")]
pub(crate) use unix::work_root::{
    publish_draft, record_output_preferences, resolve_drafts, resolve_records, saved_work_scope,
};

use crate::cli::{
    CommonOptions, ConfigExportArgs, ConfigScope, ConfigSetupArgs, ConfigShowArgs, Format,
};
use crate::error::HiveError;
use serde_json::Value;

pub(crate) fn show(
    options: &CommonOptions,
    args: &ConfigShowArgs,
) -> (Format, Result<Value, HiveError>) {
    if matches!(args.target.scope, ConfigScope::WorkRoot) {
        #[cfg(target_os = "linux")]
        return unix::work_root::show(options, args);
        #[cfg(not(target_os = "linux"))]
        return (
            options.format.unwrap_or_default(),
            Err(work_root_unavailable()),
        );
    }
    #[cfg(unix)]
    {
        unix::show(options, args)
    }
    #[cfg(not(unix))]
    {
        let _ = args;
        (
            options.format.unwrap_or_default(),
            Err(HiveError::new(
                crate::error::ErrorCode::NotImplemented,
                "Workspace descriptor inspection is unavailable on this platform.",
            )),
        )
    }
}

#[cfg(not(target_os = "linux"))]
fn work_root_unavailable() -> HiveError {
    HiveError::new(
        crate::error::ErrorCode::NotImplemented,
        "Work-root configuration requires Linux.",
    )
}

pub(crate) fn setup(
    options: &CommonOptions,
    args: &ConfigSetupArgs,
) -> (Format, Result<Value, HiveError>) {
    #[cfg(target_os = "linux")]
    return unix::work_root::setup(options, args);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        (
            options.format.unwrap_or_default(),
            Err(work_root_unavailable()),
        )
    }
}

pub(crate) fn export(
    options: &CommonOptions,
    args: &ConfigExportArgs,
) -> (Format, Result<Value, HiveError>) {
    #[cfg(target_os = "linux")]
    return unix::work_root::export(options, args);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        (
            options.format.unwrap_or_default(),
            Err(work_root_unavailable()),
        )
    }
}

#[cfg(unix)]
pub(crate) const MARKER: &str = "hive-workspace.yml";

#[cfg(unix)]
pub(crate) const INIT_PENDING: &std::ffi::CStr = c".hive-init-publication-incomplete";

#[cfg(unix)]
pub(crate) const BOOTSTRAP_LAYOUT: &str = "dolt-native-v1";

#[cfg(target_os = "linux")]
pub(crate) fn bootstrap_descriptor(
    workspace_id: &str,
    policy_revision: &str,
    storage_schema_version: u32,
) -> String {
    format!(
        "version: 2\nworkspace_id: {workspace_id}\nschema_version: {storage_schema_version}\npolicy_revision: {policy_revision}\nbootstrap_layout: {BOOTSTRAP_LAYOUT}\n"
    )
}

#[cfg(unix)]
pub(crate) const INIT_STAGE_PREFIX: &str = ".hive-init-incomplete-";

#[cfg(unix)]
pub(crate) fn has_init_stage_component(path: &std::path::Path) -> bool {
    path.components().any(|component| {
        matches!(component, std::path::Component::Normal(name)
            if name.as_encoded_bytes().starts_with(INIT_STAGE_PREFIX.as_bytes()))
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn verify_descriptor(bytes: &[u8]) -> Result<(), HiveError> {
    unix::verify_descriptor(bytes)
}
