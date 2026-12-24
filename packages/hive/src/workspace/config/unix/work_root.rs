//! Discover the canonical work root and load its legacy settings or local attachment.

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::{Candidate, invalid, require_version, validate_path};
use crate::config_file::{ScopedDirectory, parse_strict_yaml, untagged};
use crate::dolt::is_uuid_v7;
use crate::error::{ErrorCode, HiveError};
use crate::local_path::{current_dir, development, namespace, resolve_path};

mod output;
mod portable;
mod selection;
mod setup;
mod storage;

pub(crate) use output::record_output_preferences;
pub(in crate::workspace::config) use output::{export, show};
use portable::{Binding, Portable, Store};
pub(crate) use selection::{
    resolve_drafts, resolve_explicit_records, resolve_records, saved_work_scope,
};
pub(in crate::workspace::config) use setup::setup;
use storage::legacy_settings;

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

fn io_error(_: io::Error) -> HiveError {
    HiveError::new(
        ErrorCode::IoError,
        "Could not read setup input or save work-root settings.",
    )
}
